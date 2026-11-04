//! 全局 HTTP 客户端模块
//!
//! 提供支持全局代理配置的 HTTP 客户端。
//! 所有需要发送 HTTP 请求的模块都应使用此模块提供的客户端。

use once_cell::sync::OnceCell;
use reqwest::Client;
use std::env;
use std::net::IpAddr;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::RwLock;
use std::time::Duration;

/// 全局 HTTP 客户端实例
static GLOBAL_CLIENT: OnceCell<RwLock<Client>> = OnceCell::new();

/// 当前代理 URL（用于日志和状态查询）
static CURRENT_PROXY_URL: OnceCell<RwLock<Option<String>>> = OnceCell::new();

/// 当前代理是否来自系统自动检测（而非用户显式配置）。
/// 自动检测的代理可信度低于显式配置——它可能只是本机某个恰好监听中的
/// 代理工具，抽风时会让所有上游请求在同一跳上集体超时。
static PROXY_AUTO_DETECTED: OnceCell<RwLock<bool>> = OnceCell::new();

/// 连续传输层失败计数（上游返回了任何 HTTP 状态即清零——说明代理通路健康）
static TRANSPORT_FAIL_STREAK: AtomicU32 = AtomicU32::new(0);

/// 自动代理是否已被降级为直连
static AUTO_PROXY_DEMOTED: AtomicBool = AtomicBool::new(false);

/// 连续传输层失败达到该阈值后，自动检测的代理降级为直连。
/// 取 3：覆盖「队列里全部 lane 在同一死路上各超时一次」的典型场景，
/// 又对偶发抖动足够宽容（§5.6：从 2 恢复到 3，配合降级前双探测）。
const AUTO_DEMOTE_THRESHOLD: u32 = 3;

/// 降级前双探测的单项超时（§5.6：5 秒内）
const PROBE_TIMEOUT: Duration = Duration::from_secs(5);
/// 探测目标的兜底主机（上游地址解析失败时用）：
/// §5.6 要求探测「直连目标主机」——即本次失败请求的上游地址，
/// 由调用方从 provider.base_url 解析后传入。
const PROBE_HOST_FALLBACK: &str = "api.anthropic.com";
const PROBE_PORT_FALLBACK: u16 = 443;
/// 探测任务并发守卫：阈值达成只放一路验证
static PROBE_IN_FLIGHT: AtomicBool = AtomicBool::new(false);

/// RelayDesk 代理服务器当前监听的端口
static RELAYDESK_PROXY_PORT: OnceCell<RwLock<u16>> = OnceCell::new();

/// 设置 RelayDesk 代理服务器的监听端口
///
/// 应在代理服务器启动时调用，以便系统代理检测能正确识别自己的端口
pub fn set_proxy_port(port: u16) {
    if let Some(lock) = RELAYDESK_PROXY_PORT.get() {
        if let Ok(mut current_port) = lock.write() {
            *current_port = port;
            log::debug!("[GlobalProxy] Updated RelayDesk proxy port to {port}");
        }
    } else {
        let _ = RELAYDESK_PROXY_PORT.set(RwLock::new(port));
        log::debug!("[GlobalProxy] Initialized RelayDesk proxy port to {port}");
    }
}

/// 获取 RelayDesk 代理服务器的监听端口
pub(crate) fn get_proxy_port() -> u16 {
    RELAYDESK_PROXY_PORT
        .get()
        .and_then(|lock| lock.read().ok())
        .map(|port| *port)
        .unwrap_or(15721) // 默认端口作为回退
}

/// 初始化全局 HTTP 客户端
///
/// 应在应用启动时调用一次。
///
/// # Arguments
/// * `proxy_url` - 代理 URL，如 `http://127.0.0.1:7890` 或 `socks5://127.0.0.1:1080`
///   传入 None 或空字符串表示直连
pub fn init(proxy_url: Option<&str>) -> Result<(), String> {
    let effective_url = proxy_url.filter(|s| !s.trim().is_empty());
    let client = build_client(effective_url)?;

    // 尝试初始化全局客户端，如果已存在则记录警告并使用 apply_proxy 更新
    if GLOBAL_CLIENT.set(RwLock::new(client.clone())).is_err() {
        log::warn!(
            "[GlobalProxy] [GP-003] Already initialized, updating instead: {}",
            effective_url
                .map(mask_url)
                .unwrap_or_else(|| "direct connection".to_string())
        );
        // 已初始化，改用 apply_proxy 更新
        return apply_proxy(proxy_url);
    }

    // 初始化代理 URL 记录
    let _ = CURRENT_PROXY_URL.set(RwLock::new(effective_url.map(|s| s.to_string())));

    log::info!(
        "[GlobalProxy] Initialized: {}",
        effective_url
            .map(mask_url)
            .unwrap_or_else(|| "direct connection".to_string())
    );

    Ok(())
}

/// 验证代理配置（不应用）
///
/// 只验证代理 URL 是否有效，不实际更新全局客户端。
/// 用于在持久化之前验证配置的有效性。
///
/// # Arguments
/// * `proxy_url` - 代理 URL，None 或空字符串表示直连
///
/// # Returns
/// 验证成功返回 Ok(())，失败返回错误信息
pub fn validate_proxy(proxy_url: Option<&str>) -> Result<(), String> {
    let effective_url = proxy_url.filter(|s| !s.trim().is_empty());
    // 只调用 build_client 来验证，但不应用
    build_client(effective_url)?;
    Ok(())
}

/// 应用代理配置（假设已验证）
///
/// 直接应用代理配置到全局客户端，不做额外验证。
/// 应在 validate_proxy 成功后调用。
///
/// # Arguments
/// * `proxy_url` - 代理 URL，None 或空字符串表示直连
pub fn apply_proxy(proxy_url: Option<&str>) -> Result<(), String> {
    let effective_url = proxy_url.filter(|s| !s.trim().is_empty());
    // 用户显式动作（设置或清空）：此后代理来源不再算自动检测，
    // 不参与传输层失败自动降级。
    set_proxy_auto_detected(false);
    let new_client = build_client(effective_url)?;

    // 更新客户端
    if let Some(lock) = GLOBAL_CLIENT.get() {
        let mut client = lock.write().map_err(|e| {
            log::error!("[GlobalProxy] [GP-001] Failed to acquire write lock: {e}");
            "Failed to update proxy: lock poisoned".to_string()
        })?;
        *client = new_client;
    } else {
        // 如果还没初始化，则初始化
        return init(proxy_url);
    }

    // 更新代理 URL 记录
    if let Some(lock) = CURRENT_PROXY_URL.get() {
        let mut url = lock.write().map_err(|e| {
            log::error!("[GlobalProxy] [GP-002] Failed to acquire URL write lock: {e}");
            "Failed to update proxy URL record: lock poisoned".to_string()
        })?;
        *url = effective_url.map(|s| s.to_string());
    }

    log::info!(
        "[GlobalProxy] Applied: {}",
        effective_url
            .map(mask_url)
            .unwrap_or_else(|| "direct connection".to_string())
    );

    Ok(())
}

/// 更新代理配置（热更新）
///
/// 可在运行时调用以更改代理设置，无需重启应用。
/// 注意：此函数同时验证和应用，如果需要先验证后持久化再应用，
/// 请使用 validate_proxy + apply_proxy 组合。
///
/// # Arguments
/// * `proxy_url` - 新的代理 URL，None 或空字符串表示直连
#[allow(dead_code)]
pub fn update_proxy(proxy_url: Option<&str>) -> Result<(), String> {
    let effective_url = proxy_url.filter(|s| !s.trim().is_empty());
    let new_client = build_client(effective_url)?;

    // 更新客户端
    if let Some(lock) = GLOBAL_CLIENT.get() {
        let mut client = lock.write().map_err(|e| {
            log::error!("[GlobalProxy] [GP-001] Failed to acquire write lock: {e}");
            "Failed to update proxy: lock poisoned".to_string()
        })?;
        *client = new_client;
    } else {
        // 如果还没初始化，则初始化
        return init(proxy_url);
    }

    // 更新代理 URL 记录
    if let Some(lock) = CURRENT_PROXY_URL.get() {
        let mut url = lock.write().map_err(|e| {
            log::error!("[GlobalProxy] [GP-002] Failed to acquire URL write lock: {e}");
            "Failed to update proxy URL record: lock poisoned".to_string()
        })?;
        *url = effective_url.map(|s| s.to_string());
    }

    log::info!(
        "[GlobalProxy] Updated: {}",
        effective_url
            .map(mask_url)
            .unwrap_or_else(|| "direct connection".to_string())
    );

    Ok(())
}

/// 获取全局 HTTP 客户端
///
/// 返回配置了代理的客户端（如果已配置代理），否则返回跟随系统代理的客户端。
pub fn get() -> Client {
    GLOBAL_CLIENT
        .get()
        .and_then(|lock| lock.read().ok())
        .map(|c| c.clone())
        .unwrap_or_else(|| {
            log::warn!("[GlobalProxy] [GP-004] Client not initialized, using fallback");
            build_client(None).unwrap_or_default()
        })
}

/// 获取当前代理 URL
///
/// 返回当前配置的代理 URL，None 表示直连。
pub fn get_current_proxy_url() -> Option<String> {
    CURRENT_PROXY_URL
        .get()
        .and_then(|lock| lock.read().ok())
        .and_then(|url| url.clone())
}

/// 检查是否正在使用代理
#[allow(dead_code)]
pub fn is_proxy_enabled() -> bool {
    get_current_proxy_url().is_some()
}

/// 标记当前代理来源：true = 系统自动检测；false = 用户显式配置。
/// 只有自动检测的代理才会被传输层失败降级——显式配置永远尊重用户选择。
pub fn set_proxy_auto_detected(auto: bool) {
    if let Some(lock) = PROXY_AUTO_DETECTED.get() {
        if let Ok(mut flag) = lock.write() {
            *flag = auto;
        }
    } else {
        let _ = PROXY_AUTO_DETECTED.set(RwLock::new(auto));
    }
    if auto {
        AUTO_PROXY_DEMOTED.store(false, Ordering::Relaxed);
    }
}

/// 当前生效代理是否为自动检测来源
fn is_auto_detected_proxy_active() -> bool {
    get_current_proxy_url().is_some()
        && PROXY_AUTO_DETECTED
            .get()
            .and_then(|l| l.read().ok())
            .map(|f| *f)
            .unwrap_or(false)
}

/// 上游返回了任意 HTTP 响应（哪怕 4xx/5xx）——代理通路健康，清零计数。
pub fn note_upstream_responded() {
    TRANSPORT_FAIL_STREAK.store(0, Ordering::Relaxed);
}

/// 传输层失败（连接超时/建连失败/首包超时——上游一个字节都没回）。
/// 连续失败达阈值且当前代理是自动检测来源时，降级为直连：
/// 这类代理往往只是本机某个恰好监听中的工具，抽风时整组 lane
/// 会堵死在同一跳，换 lane 毫无意义——死的不是上游，是代理跳。
///
/// §5.6：达到阈值后先双探测（直连 TCP+TLS、经代理 CONNECT 同一主机，
/// 各 5s 内），只有「直连通、经代理不通」才降级，其他情况计数清零。
/// `probe_target`：本次失败请求的上游 (host, port)，探测直连/代理到该主机的
/// 连通性。None 时用兜底主机（无法从 provider 解析出地址的情况）。
pub fn note_transport_failure(probe_target: Option<(String, u16)>) {
    if !is_auto_detected_proxy_active() {
        return;
    }
    let streak = TRANSPORT_FAIL_STREAK.fetch_add(1, Ordering::Relaxed) + 1;
    if streak < AUTO_DEMOTE_THRESHOLD {
        return;
    }
    // 并发守卫：探测在途时不再放第二路
    if PROBE_IN_FLIGHT.swap(true, Ordering::AcqRel) {
        return;
    }
    let verify = move || -> (bool, bool) {
        #[cfg(test)]
        if let Some(v) = test_probe_verdict() {
            return v;
        }
        demote_probe_verdict(probe_target)
    };
    // 有 tokio runtime 就后台跑（生产路径），无 runtime（单测）同步跑
    if let Ok(rt) = tokio::runtime::Handle::try_current() {
        rt.spawn_blocking(move || {
            let (direct_ok, proxy_ok) = verify();
            apply_demote_verdict(direct_ok, proxy_ok);
            PROBE_IN_FLIGHT.store(false, Ordering::Release);
        });
    } else {
        let (direct_ok, proxy_ok) = verify();
        apply_demote_verdict(direct_ok, proxy_ok);
        PROBE_IN_FLIGHT.store(false, Ordering::Release);
    }
}

/// 测试注入的探测结果（避免单测触碰真实网络）
#[cfg(test)]
static TEST_PROBE_VERDICT: std::sync::Mutex<Option<(bool, bool)>> = std::sync::Mutex::new(None);
#[cfg(test)]
fn test_probe_verdict() -> Option<(bool, bool)> {
    *TEST_PROBE_VERDICT.lock().unwrap()
}
#[cfg(test)]
fn set_test_probe_verdict(v: Option<(bool, bool)>) {
    *TEST_PROBE_VERDICT.lock().unwrap() = v;
}

/// 双探测：并行执行「直连 TCP+TLS 握手」和「经代理 CONNECT」，各 ≤5s。
fn demote_probe_verdict(probe_target: Option<(String, u16)>) -> (bool, bool) {
    let (host, port) =
        probe_target.unwrap_or_else(|| (PROBE_HOST_FALLBACK.to_string(), PROBE_PORT_FALLBACK));
    let proxy_url = get_current_proxy_url().unwrap_or_default();
    let host2 = host.clone();
    let direct = std::thread::spawn(move || probe_direct_tls(&host, port));
    let via_proxy = std::thread::spawn(move || probe_via_proxy(&proxy_url, &host2, port));
    let direct_ok = direct.join().unwrap_or(false);
    let proxy_ok = via_proxy.join().unwrap_or(false);
    (direct_ok, proxy_ok)
}

fn apply_demote_verdict(direct_ok: bool, proxy_ok: bool) {
    if direct_ok && !proxy_ok {
        demote_auto_proxy_to_direct();
    } else {
        TRANSPORT_FAIL_STREAK.store(0, Ordering::Relaxed);
        log::info!(
            "[GlobalProxy] 降级探测未确认代理故障（直连={direct_ok} 代理={proxy_ok}），计数清零"
        );
    }
}

/// 直连探测：对目标主机做 TCP 连接 + TLS 握手，全程 ≤5s。
fn probe_direct_tls(host: &str, port: u16) -> bool {
    use std::net::{TcpStream, ToSocketAddrs};
    let Some(addr) = (host, port)
        .to_socket_addrs()
        .ok()
        .and_then(|mut a| a.next())
    else {
        return false;
    };
    let Ok(mut stream) = TcpStream::connect_timeout(&addr, PROBE_TIMEOUT) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(PROBE_TIMEOUT));
    let _ = stream.set_write_timeout(Some(PROBE_TIMEOUT));
    let mut root_store = rustls::RootCertStore::empty();
    root_store.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let native = rustls_native_certs::load_native_certs();
    root_store.add_parsable_certificates(native.certs);
    let config = std::sync::Arc::new(
        rustls::ClientConfig::builder()
            .with_root_certificates(root_store)
            .with_no_client_auth(),
    );
    let Ok(server_name) = rustls::pki_types::ServerName::try_from(host.to_string()) else {
        return false;
    };
    let Ok(mut conn) = rustls::ClientConnection::new(config, server_name) else {
        return false;
    };
    // 完成握手即算通；超时/证书错误都算不通
    while conn.is_handshaking() {
        if conn.complete_io(&mut stream).is_err() {
            return false;
        }
    }
    true
}

/// 经代理探测：对同一主机发 CONNECT（http 代理）或 socks5 CONNECT，
/// 只验证隧道建立（≤5s），不完成上游 TLS。
fn probe_via_proxy(proxy_url: &str, host: &str, port: u16) -> bool {
    use std::net::ToSocketAddrs;
    let Some((scheme, rest)) = proxy_url.split_once("://") else {
        return false;
    };
    let authority = rest.trim_end_matches('/').split('/').next().unwrap_or("");
    // 剥离可能的 user:pass@
    let authority = authority.rsplit('@').next().unwrap_or(authority);
    let Some((phost, pport)) = authority.split_once(':') else {
        return false;
    };
    let Ok(pport) = pport.parse::<u16>() else {
        return false;
    };
    let Ok(mut stream) = std::net::TcpStream::connect_timeout(
        &match (phost, pport).to_socket_addrs() {
            Ok(mut a) => match a.next() {
                Some(a) => a,
                None => return false,
            },
            Err(_) => return false,
        },
        PROBE_TIMEOUT,
    ) else {
        return false;
    };
    use std::io::{Read, Write};
    let _ = stream.set_read_timeout(Some(PROBE_TIMEOUT));
    let _ = stream.set_write_timeout(Some(PROBE_TIMEOUT));
    match scheme {
        "http" | "https" => {
            let req = format!("CONNECT {host}:{port} HTTP/1.1\r\nHost: {host}:{port}\r\n\r\n");
            if stream.write_all(req.as_bytes()).is_err() {
                return false;
            }
            let mut buf = [0u8; 256];
            let Ok(n) = stream.read(&mut buf) else {
                return false;
            };
            let head = String::from_utf8_lossy(&buf[..n]);
            head.starts_with("HTTP/")
                && head
                    .split_whitespace()
                    .nth(1)
                    .is_some_and(|s| s.starts_with('2'))
        }
        "socks5" => {
            // greeting: VER=5, NMETHODS=1, NO-AUTH
            if stream.write_all(&[0x05, 0x01, 0x00]).is_err() {
                return false;
            }
            let mut buf = [0u8; 8];
            if stream.read_exact(&mut buf[..2]).is_err() || buf[0] != 0x05 {
                return false;
            }
            // CONNECT 请求：域名形式
            let hlen = host.len() as u8;
            let mut req = vec![0x05, 0x01, 0x00, 0x03, hlen];
            req.extend_from_slice(host.as_bytes());
            req.extend_from_slice(&port.to_be_bytes());
            if stream.write_all(&req).is_err() {
                return false;
            }
            // 响应：VER REP RSV ATYP ... 至少 4 字节头
            let mut head = [0u8; 4];
            if stream.read_exact(&mut head).is_err() {
                return false;
            }
            head[0] == 0x05 && head[1] == 0x00
        }
        _ => false,
    }
}

fn demote_auto_proxy_to_direct() {
    if AUTO_PROXY_DEMOTED.swap(true, Ordering::Relaxed) {
        return;
    }
    let demoted = get_current_proxy_url().unwrap_or_default();
    match base_builder().no_proxy().build() {
        Ok(client) => {
            if let Some(lock) = GLOBAL_CLIENT.get() {
                if let Ok(mut guard) = lock.write() {
                    *guard = client;
                }
            }
            if let Some(lock) = CURRENT_PROXY_URL.get() {
                if let Ok(mut guard) = lock.write() {
                    *guard = None;
                }
            }
            log::warn!(
                "[GlobalProxy] 自动检测的代理 {} 连续 {AUTO_DEMOTE_THRESHOLD} 次传输层失败，已降级为直连（冷却期持久化，重启不重新踩坑）",
                mask_url(&demoted)
            );
        }
        Err(e) => log::error!("[GlobalProxy] 降级为直连失败: {e}"),
    }
}

/// 自动检测的代理是否已被降级为直连（供状态查询/诊断展示）
pub fn auto_proxy_demoted() -> bool {
    AUTO_PROXY_DEMOTED.load(Ordering::Relaxed)
}

/// 「恢复使用代理」：清降级标记、失败计数与在途探测守卫。
/// 调用方负责随后 apply_proxy 重建客户端。
pub fn clear_demote_state() {
    TRANSPORT_FAIL_STREAK.store(0, Ordering::Relaxed);
    AUTO_PROXY_DEMOTED.store(false, Ordering::Relaxed);
    PROBE_IN_FLIGHT.store(false, Ordering::Relaxed);
}

/// 共享的客户端构造参数（超时/连接池/手动解压）。
/// `build_client`（跟随/指定代理）与降级直连路径共用。
fn base_builder() -> reqwest::ClientBuilder {
    Client::builder()
        .timeout(Duration::from_secs(600))
        .connect_timeout(Duration::from_secs(30))
        .pool_max_idle_per_host(10)
        .tcp_keepalive(Duration::from_secs(60))
        // 禁用 reqwest 自动解压：防止 reqwest 覆盖客户端原始 accept-encoding header。
        // 响应解压由 response_processor 根据 content-encoding 手动处理。
        .no_gzip()
        .no_brotli()
        .no_deflate()
        .no_zstd()
}

/// 构建 HTTP 客户端
fn build_client(proxy_url: Option<&str>) -> Result<Client, String> {
    let mut builder = base_builder();

    // 有代理地址则使用代理，否则跟随系统代理
    if let Some(url) = proxy_url {
        // 先验证 URL 格式和 scheme
        let parsed = url::Url::parse(url)
            .map_err(|e| format!("Invalid proxy URL '{}': {}", mask_url(url), e))?;

        let scheme = parsed.scheme();
        if !["http", "https", "socks5", "socks5h"].contains(&scheme) {
            return Err(format!(
                "Invalid proxy scheme '{}' in URL '{}'. Supported: http, https, socks5, socks5h",
                scheme,
                mask_url(url)
            ));
        }

        let proxy = reqwest::Proxy::all(url)
            .map_err(|e| format!("Invalid proxy URL '{}': {}", mask_url(url), e))?;
        builder = builder.proxy(proxy);
        log::debug!("[GlobalProxy] Proxy configured: {}", mask_url(url));
    } else {
        // 未设置全局代理时，让 reqwest 自动检测系统代理（环境变量）
        // 若系统代理指向本机，禁用系统代理避免自环
        if system_proxy_points_to_loopback() {
            builder = builder.no_proxy();
            log::warn!(
                "[GlobalProxy] System proxy points to localhost, bypassing to avoid recursion"
            );
        } else {
            log::debug!("[GlobalProxy] Following system proxy (no explicit proxy configured)");
        }
    }

    builder
        .build()
        .map_err(|e| format!("Failed to build HTTP client: {e}"))
}

fn system_proxy_points_to_loopback() -> bool {
    const KEYS: [&str; 6] = [
        "HTTP_PROXY",
        "http_proxy",
        "HTTPS_PROXY",
        "https_proxy",
        "ALL_PROXY",
        "all_proxy",
    ];

    KEYS.iter()
        .filter_map(|key| env::var(key).ok())
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .any(|value| proxy_points_to_loopback(&value))
}

fn proxy_points_to_loopback(value: &str) -> bool {
    fn host_is_loopback(host: &str) -> bool {
        if host.eq_ignore_ascii_case("localhost") {
            return true;
        }
        host.parse::<IpAddr>()
            .map(|ip| ip.is_loopback())
            .unwrap_or(false)
    }

    // 检查是否指向 RelayDesk 自己的代理端口
    // 只有指向自己的代理才需要跳过，避免递归
    fn is_relaydesk_proxy_port(port: Option<u16>) -> bool {
        let relaydesk_port = get_proxy_port();
        port == Some(relaydesk_port)
    }

    if let Ok(parsed) = url::Url::parse(value) {
        if let Some(host) = parsed.host_str() {
            // 只有当主机是 loopback 且端口是 RelayDesk 的端口时才返回 true
            return host_is_loopback(host) && is_relaydesk_proxy_port(parsed.port());
        }
        return false;
    }

    let with_scheme = format!("http://{value}");
    if let Ok(parsed) = url::Url::parse(&with_scheme) {
        if let Some(host) = parsed.host_str() {
            return host_is_loopback(host) && is_relaydesk_proxy_port(parsed.port());
        }
    }

    false
}

/// 隐藏 URL 中的敏感信息（用于日志）
pub fn mask_url(url: &str) -> String {
    if let Ok(parsed) = url::Url::parse(url) {
        // 隐藏用户名和密码，保留 scheme、host 和端口
        let host = parsed.host_str().unwrap_or("?");
        match parsed.port() {
            Some(port) => format!("{}://{}:{}", parsed.scheme(), host, port),
            None => format!("{}://{}", parsed.scheme(), host),
        }
    } else {
        // URL 解析失败，返回部分内容。截断点回退到最近的字符边界，
        // 避免在多字节 UTF-8 字符中间切割导致 panic。
        if url.len() > 20 {
            let cut = (0..=20)
                .rev()
                .find(|&i| url.is_char_boundary(i))
                .unwrap_or(0);
            format!("{}...", &url[..cut])
        } else {
            url.to_string()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Mutex, OnceLock};

    fn env_lock() -> &'static Mutex<()> {
        static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
        LOCK.get_or_init(|| Mutex::new(()))
    }

    #[test]
    fn test_mask_url() {
        assert_eq!(mask_url("http://127.0.0.1:7890"), "http://127.0.0.1:7890");
        assert_eq!(
            mask_url("http://user:pass@127.0.0.1:7890"),
            "http://127.0.0.1:7890"
        );
        assert_eq!(
            mask_url("socks5://admin:secret@proxy.example.com:1080"),
            "socks5://proxy.example.com:1080"
        );
        // 无端口的 URL 不应显示 ":?"
        assert_eq!(
            mask_url("http://proxy.example.com"),
            "http://proxy.example.com"
        );
        assert_eq!(
            mask_url("https://user:pass@proxy.example.com"),
            "https://proxy.example.com"
        );
    }

    #[test]
    fn test_mask_url_does_not_panic_on_multibyte_boundary() {
        // 一个无法被 Url::parse 解析、且在字节 20 处正好切在多字节字符中间的字符串。
        // 回归 https://github.com/zhang520zy-prog/RelayDesk 的 mask_url 越界 panic。
        let bad = "这是一个无效的代理地址不能解析";
        assert!(bad.len() > 20 && !bad.is_char_boundary(20));
        let masked = mask_url(bad);
        assert!(masked.ends_with("..."));
    }

    #[test]
    fn test_build_client_direct() {
        let result = build_client(None);
        assert!(result.is_ok());
    }

    #[test]
    fn test_build_client_with_http_proxy() {
        let result = build_client(Some("http://127.0.0.1:7890"));
        assert!(result.is_ok());
    }

    #[test]
    fn test_build_client_with_socks5_proxy() {
        let result = build_client(Some("socks5://127.0.0.1:1080"));
        assert!(result.is_ok());
    }

    #[test]
    fn test_build_client_invalid_url() {
        // reqwest::Proxy::all 对某些无效 URL 不会立即报错
        // 使用明确无效的 scheme 来触发错误
        let result = build_client(Some("invalid-scheme://127.0.0.1:7890"));
        assert!(result.is_err(), "Should reject invalid proxy scheme");
    }

    #[test]
    fn test_proxy_points_to_loopback() {
        // 设置 RelayDesk 代理端口为 15721（默认值）
        set_proxy_port(15721);

        // 只有指向 RelayDesk 自己端口的 loopback 地址才返回 true
        assert!(proxy_points_to_loopback("http://127.0.0.1:15721"));
        assert!(proxy_points_to_loopback("socks5://localhost:15721"));
        assert!(proxy_points_to_loopback("127.0.0.1:15721"));

        // 其他 loopback 端口不应该被跳过（允许使用其他本地代理工具）
        assert!(!proxy_points_to_loopback("http://127.0.0.1:7890"));
        assert!(!proxy_points_to_loopback("socks5://localhost:1080"));

        // 非 loopback 地址不应该被跳过
        assert!(!proxy_points_to_loopback("http://192.168.1.10:7890"));
        assert!(!proxy_points_to_loopback("http://192.168.1.10:15721"));
    }

    #[test]
    fn test_system_proxy_points_to_loopback() {
        let _guard = env_lock().lock().unwrap();

        // 设置 RelayDesk 代理端口
        set_proxy_port(15721);

        let keys = [
            "HTTP_PROXY",
            "http_proxy",
            "HTTPS_PROXY",
            "https_proxy",
            "ALL_PROXY",
            "all_proxy",
        ];

        for key in &keys {
            std::env::remove_var(key);
        }

        // 指向 RelayDesk 端口的代理应该被跳过
        std::env::set_var("HTTP_PROXY", "http://127.0.0.1:15721");
        assert!(system_proxy_points_to_loopback());

        // 指向其他端口的本地代理不应该被跳过
        std::env::set_var("HTTP_PROXY", "http://127.0.0.1:7890");
        assert!(!system_proxy_points_to_loopback());

        // 非 loopback 地址不应该被跳过
        std::env::set_var("HTTP_PROXY", "http://10.0.0.2:7890");
        assert!(!system_proxy_points_to_loopback());

        for key in &keys {
            std::env::remove_var(key);
        }
    }

    /// 复位所有代理降级相关的全局状态（OnceCell 静态量在进程内持久，
    /// 测试间必须显式清理，避免互相污染）。
    fn reset_demote_state() {
        TRANSPORT_FAIL_STREAK.store(0, Ordering::Relaxed);
        AUTO_PROXY_DEMOTED.store(false, Ordering::Relaxed);
        PROBE_IN_FLIGHT.store(false, Ordering::Relaxed);
        set_test_probe_verdict(None);
        if let Some(lock) = PROXY_AUTO_DETECTED.get() {
            *lock.write().unwrap() = false;
        }
        if let Some(lock) = CURRENT_PROXY_URL.get() {
            *lock.write().unwrap() = None;
        }
    }

    fn force_proxy_url(url: Option<&str>) {
        match CURRENT_PROXY_URL.get() {
            Some(lock) => *lock.write().unwrap() = url.map(str::to_string),
            None => {
                let _ = CURRENT_PROXY_URL.set(RwLock::new(url.map(str::to_string)));
            }
        }
    }

    fn force_auto_flag(auto: bool) {
        match PROXY_AUTO_DETECTED.get() {
            Some(lock) => *lock.write().unwrap() = auto,
            None => {
                let _ = PROXY_AUTO_DETECTED.set(RwLock::new(auto));
            }
        }
    }

    #[test]
    fn auto_detected_proxy_demotes_after_threshold() {
        let _guard = env_lock().lock().unwrap();
        reset_demote_state();
        force_proxy_url(Some("http://127.0.0.1:1082"));
        force_auto_flag(true);

        // 探测确认「直连通、代理断」才降级
        set_test_probe_verdict(Some((true, false)));
        for _ in 0..AUTO_DEMOTE_THRESHOLD {
            note_transport_failure(None);
        }
        assert!(auto_proxy_demoted());
        assert_eq!(get_current_proxy_url(), None, "降级后应变为直连");
        reset_demote_state();
    }

    #[test]
    fn demote_requires_direct_probe_success() {
        let _guard = env_lock().lock().unwrap();
        reset_demote_state();
        force_proxy_url(Some("http://127.0.0.1:1082"));
        force_auto_flag(true);

        // 直连也不通（内网强制代理场景）→ 不降级，计数清零
        set_test_probe_verdict(Some((false, false)));
        for _ in 0..AUTO_DEMOTE_THRESHOLD {
            note_transport_failure(None);
        }
        assert!(!auto_proxy_demoted(), "直连探测失败时不应降级");
        assert_eq!(
            get_current_proxy_url().as_deref(),
            Some("http://127.0.0.1:1082")
        );

        // 探测发现代理其实还能用 → 不降级，计数清零
        set_test_probe_verdict(Some((true, true)));
        for _ in 0..AUTO_DEMOTE_THRESHOLD {
            note_transport_failure(None);
        }
        assert!(!auto_proxy_demoted(), "代理可达时不应降级");
        reset_demote_state();
    }

    #[test]
    fn upstream_response_resets_transport_streak() {
        let _guard = env_lock().lock().unwrap();
        reset_demote_state();
        force_proxy_url(Some("http://127.0.0.1:1082"));
        force_auto_flag(true);

        for _ in 0..AUTO_DEMOTE_THRESHOLD - 1 {
            note_transport_failure(None);
        }
        note_upstream_responded();
        for _ in 0..AUTO_DEMOTE_THRESHOLD - 1 {
            note_transport_failure(None);
        }
        assert!(!auto_proxy_demoted(), "中途有上游应答应重置计数");
        assert_eq!(
            get_current_proxy_url().as_deref(),
            Some("http://127.0.0.1:1082")
        );
        reset_demote_state();
    }

    #[test]
    fn explicit_proxy_never_demotes() {
        let _guard = env_lock().lock().unwrap();
        reset_demote_state();
        force_proxy_url(Some("http://127.0.0.1:1082"));
        force_auto_flag(false);

        for _ in 0..10 {
            note_transport_failure(None);
        }
        assert!(!auto_proxy_demoted());
        assert_eq!(
            get_current_proxy_url().as_deref(),
            Some("http://127.0.0.1:1082")
        );
        reset_demote_state();
    }

    #[test]
    fn no_proxy_at_all_never_demotes() {
        let _guard = env_lock().lock().unwrap();
        reset_demote_state();
        force_proxy_url(None);
        force_auto_flag(true);

        for _ in 0..10 {
            note_transport_failure(None);
        }
        assert!(!auto_proxy_demoted());
        reset_demote_state();
    }
}
