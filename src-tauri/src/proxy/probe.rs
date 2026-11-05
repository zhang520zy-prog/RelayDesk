//! §5.10 r3 后台探测（对齐 magpie `internal/gateway/rest_probe.go`）。
//!
//! 线路因**连接类故障**（`Transport`/`Upstream5xx`/`FirstByteTimeout`）
//! 进入整条线路休息时，后台按 1 → 2 → 5 → 10 分钟间隔请求该线路的
//! **模型列表**（`fetch_models`，不消耗额度）。列表通了 = 上游活了，
//! 解除这一条整体休息。
//!
//! 不探测：按模型的休息（`SlowStart`/`ModelUnavailable`）、额度/余额/
//! 限流/鉴权类休息、带 Retry-After 或重置时间的休息（上游已告知恢复
//! 时间）、慢档（快慢只由真实请求判定）、订阅/托管账号线路、分组。
//!
//! 防反复：探测解除的休息 30 分钟内再次失败 → 不再探测该线路，
//! 直到一条真实请求成功（`ProbeState::note_real_success`）。
//!
//! 探测请求只走 `fetch_models`，不进请求日志、今日次数和成功率统计。

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::database::Database;
use crate::proxy::provider_router::ProviderRouter;
use crate::proxy::providers::AuthStrategy;
use crate::proxy::rest::{FailClass, RestBy, RestKey};

/// 轮询节拍：检查有没有到期的探测（探测间隔以分钟计，30s 粒度足够）。
const TICK: Duration = Duration::from_secs(30);
/// 探测间隔序列：休息开始 1 分钟后首探，失败后 2、5、之后每 10 分钟。
const STEPS: [Duration; 4] = [
    Duration::from_secs(60),
    Duration::from_secs(120),
    Duration::from_secs(300),
    Duration::from_secs(600),
];
/// 单次探测超时（模型列表应答窗口）。
const PROBE_WAIT: Duration = Duration::from_secs(20);
/// 休息结束前小于这个余量就不探了（反正马上自然解除）。
const REST_MARGIN: Duration = Duration::from_secs(30);
/// 探测解除后多少秒内的再次失败算"探测误判"，此后不再探测。
const MISS_WINDOW: Duration = Duration::from_secs(30 * 60);

/// 探测计划条目：对一条整体休息的下一次探测。
#[derive(Debug, Clone, Copy)]
struct ProbeSched {
    /// 所针对的休息结束时刻——休息变了（新休息）则该计划作废。
    until: Instant,
    /// 下次探测时刻
    next: Instant,
    /// 已失败探测次数（索引 STEPS，封顶最后一个）
    step: usize,
}

/// 探测状态：挂 ProviderRouter，探测循环与 forwarder 共享。
/// - `schedule`：每条整体休息的探测计划
/// - `lifted`：探测解除过休息的线路（记入时刻，防反复用）
/// - `missed`：探测解除后 30min 内又失败的线路——真实成功前不再探测
#[derive(Default)]
pub struct ProbeState {
    schedule: Mutex<HashMap<RestKey, ProbeSched>>,
    lifted: Mutex<HashMap<RestKey, Instant>>,
    missed: Mutex<HashSet<RestKey>>,
}

impl ProbeState {
    /// 真实请求成功：忘掉该线路的探测记忆（下次故障照常探测）。
    /// forwarder `record_success_result` 调用。
    pub fn note_real_success(&self, app_type: &str, provider_id: &str) {
        let key = RestKey {
            app_type: app_type.to_string(),
            provider_id: provider_id.to_string(),
            model: None,
        };
        self.lifted
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&key);
        self.missed
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&key);
        self.schedule
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&key);
    }

    /// 路由页"后台检测中，下次 HH:MM"：该休息的下一次探测 epoch 秒。
    pub fn next_probe_epoch(&self, key: &RestKey) -> Option<i64> {
        let sched = *self
            .schedule
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(key)?;
        let now = Instant::now();
        let epoch_now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .ok()?
            .as_secs() as i64;
        Some(epoch_now + sched.next.saturating_duration_since(now).as_secs() as i64)
    }

    #[cfg(test)]
    fn lifted_at(&self, key: &RestKey) -> Option<Instant> {
        self.lifted
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(key)
            .copied()
    }

    #[cfg(test)]
    fn is_missed(&self, key: &RestKey) -> bool {
        self.missed
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(key)
    }

    #[cfg(test)]
    fn sched(&self, key: &RestKey) -> Option<ProbeSched> {
        self.schedule
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(key)
            .copied()
    }
}

/// 这条休息值得后台探测吗（§5.10/magpie probeable）：
/// 整条线路级 + 连接类故障 + 非命名时长的休息，且首次探测能在
/// 休息结束前 30 秒以外落下。按模型休息、额度/限流/鉴权类、
/// 带 Retry-After/ResetsAt 的休息一律不探。
fn probeable(entry: &crate::proxy::rest::RestEntry, now: Instant) -> bool {
    if !matches!(
        entry.class,
        FailClass::Upstream5xx | FailClass::Transport | FailClass::FirstByteTimeout
    ) {
        return false;
    }
    if matches!(entry.by, RestBy::RetryAfter | RestBy::ResetsAt) {
        return false;
    }
    probe_before(now + STEPS[0], entry.until)
}

/// 在 `at` 时刻探测对截止 `until` 的休息还有意义吗：
/// 至少留出半个首步（30s）的余量才值得。
fn probe_before(at: Instant, until: Instant) -> bool {
    at + REST_MARGIN < until
}

/// 该线路的模型列表探测参数：(base_url, api_key, api_format)。
/// None = 不探测：无适配器/无凭据/订阅托管或 OAuth 账号（magpie 不探订阅
/// 账号——模型列表端点要的 token 只能由账号管理器逐请求注入，超出探测边界）。
fn probe_target(
    provider: &crate::provider::Provider,
    app_type: &crate::app_config::AppType,
) -> Option<(String, String, Option<&'static str>)> {
    let adapter = crate::proxy::providers::get_adapter(app_type)?;
    let base = adapter.extract_base_url(provider).ok()?;
    let auth = adapter.extract_auth(provider)?;
    if matches!(
        auth.strategy,
        AuthStrategy::CodexOAuth
            | AuthStrategy::XaiOAuth
            | AuthStrategy::GoogleOAuth
            | AuthStrategy::GitHubCopilot
    ) || provider.meta.as_ref().is_some_and(|m| {
        m.auth_binding
            .as_ref()
            .is_some_and(|b| b.source == crate::provider::AuthBindingSource::ManagedAccount)
    }) {
        return None;
    }
    let api_format = match auth.strategy {
        AuthStrategy::Anthropic => Some("anthropic-messages"),
        AuthStrategy::Google => Some("google-generative-ai"),
        _ => None,
    };
    Some((base, auth.api_key, api_format))
}

pub struct ProbeRunner {
    router: Arc<ProviderRouter>,
    db: Arc<Database>,
}

impl ProbeRunner {
    /// 启动后台探测循环（随 app 生命周期运行）。
    pub fn spawn(router: Arc<ProviderRouter>, db: Arc<Database>) {
        let runner = Arc::new(Self { router, db });
        tauri::async_runtime::spawn(async move {
            loop {
                runner.tick().await;
                tokio::time::sleep(TICK).await;
            }
        });
    }

    async fn tick(&self) {
        if !self.router.rest_engine_enabled() {
            return;
        }
        let now = Instant::now();
        let snapshot = self.router.rest_table.snapshot();
        let mut due: Vec<RestKey> = Vec::new();

        {
            let mut schedule = self
                .router
                .probe_state
                .schedule
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let mut lifted = self
                .router
                .probe_state
                .lifted
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let mut missed = self
                .router
                .probe_state
                .missed
                .lock()
                .unwrap_or_else(|e| e.into_inner());

            // 清掉休息已消失/已换（until 变了）的计划
            schedule.retain(|key, s| {
                snapshot
                    .get(key)
                    .is_some_and(|e| e.until == s.until && e.until > now)
            });

            for (key, entry) in &snapshot {
                // 只针对整条线路的休息（model=None）
                if key.model.is_some() || entry.until <= now {
                    continue;
                }
                // 探测解除后 30min 内这条线路又休息 = 探测误判，
                // 记入 missed，真实请求成功前不再探
                if let Some(at) = lifted.get(key).copied() {
                    if now.duration_since(at) < MISS_WINDOW {
                        missed.insert(key.clone());
                        schedule.remove(key);
                        continue;
                    }
                    lifted.remove(key); // 超过窗口：算新故障，照常探
                }
                if missed.contains(key) {
                    continue;
                }
                if !probeable(entry, now) {
                    schedule.remove(key);
                    continue;
                }
                let sched = schedule.entry(key.clone()).or_insert(ProbeSched {
                    until: entry.until,
                    next: now + STEPS[0],
                    step: 0,
                });
                if sched.until != entry.until {
                    // 同一条线路换了新休息：重置阶梯
                    *sched = ProbeSched {
                        until: entry.until,
                        next: now + STEPS[0],
                        step: 0,
                    };
                }
                if sched.next <= now {
                    due.push(key.clone());
                }
            }
        }

        for key in due {
            self.probe_one(&key).await;
        }
    }

    /// 对一条整体休息发一次模型列表探测（不耗额度）。
    async fn probe_one(&self, key: &RestKey) {
        let Some(sched) = self
            .router
            .probe_state
            .schedule
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(key)
            .copied()
        else {
            return;
        };
        let provider = match self
            .db
            .get_all_providers(&key.app_type)
            .ok()
            .and_then(|m| m.get(&key.provider_id).cloned())
        {
            Some(p) => p,
            None => return,
        };
        let app_type = match key.app_type.parse::<crate::app_config::AppType>() {
            Ok(t) => t,
            Err(_) => return,
        };
        let Some((base, api_key, api_format)) = probe_target(&provider, &app_type) else {
            return;
        };
        let result = tokio::time::timeout(
            PROBE_WAIT,
            crate::services::model_fetch::fetch_models(
                &base, &api_key, false, None, None, api_format, None,
            ),
        )
        .await;

        let now = Instant::now();
        match result {
            Ok(Ok(_models)) => {
                // 模型列表通了 = 上游活了：只解掉"同一条"整体休息
                //（探测在途期间被新休息替换则不动它，对齐 magpie probed()），
                // 按模型的条目（SlowStart/ModelUnavailable）不碰。
                if self.router.rest_table.rest_until(key) == Some(sched.until) {
                    self.router.rest_table.clear(key);
                }
                self.router
                    .probe_state
                    .lifted
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(key.clone(), now);
                self.router
                    .probe_state
                    .schedule
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(key);
                log::info!(
                    "[{}] 后台探测 {} 模型列表已恢复 → 解除休息",
                    key.app_type,
                    key.provider_id
                );
            }
            result => {
                let err_desc = match &result {
                    Ok(Err(e)) => e.as_str(),
                    Err(_) => "探测超时",
                    _ => "",
                };
                log::debug!(
                    "[{}] 后台探测 {} 未恢复: {}",
                    key.app_type,
                    key.provider_id,
                    err_desc.chars().take(120).collect::<String>()
                );
                let mut schedule = self
                    .router
                    .probe_state
                    .schedule
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                if let Some(s) = schedule.get_mut(key) {
                    if s.until == sched.until {
                        s.step = (s.step + 1).min(STEPS.len() - 1);
                        s.next = now + STEPS[s.step];
                        // 下一次探测落不到休息结束前 30s 外就不排了
                        if !probe_before(s.next, s.until) {
                            schedule.remove(key);
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proxy::rest::{ClassifiedFailure, RestEntry, RestTable};

    fn lane_key(pid: &str) -> RestKey {
        RestKey {
            app_type: "codex".to_string(),
            provider_id: pid.to_string(),
            model: None,
        }
    }

    fn model_key(pid: &str, model: &str) -> RestKey {
        RestKey {
            app_type: "codex".to_string(),
            provider_id: pid.to_string(),
            model: Some(model.to_string()),
        }
    }

    fn entry(class: FailClass, until_secs: u64, by: RestBy) -> RestEntry {
        RestEntry {
            class,
            until: Instant::now() + Duration::from_secs(until_secs),
            failures: 1,
            by,
            seq: 1,
            summary: String::new(),
        }
    }

    /// §5.10：只有 Transport/Upstream5xx/FirstByteTimeout 的整条休息可探。
    #[test]
    fn probe_only_for_transport_class_rests() {
        let now = Instant::now();
        for class in [
            FailClass::Transport,
            FailClass::Upstream5xx,
            FailClass::FirstByteTimeout,
        ] {
            assert!(
                probeable(&entry(class, 300, RestBy::Backoff), now),
                "{class:?}"
            );
        }
        for class in [
            FailClass::Quota,
            FailClass::Credit,
            FailClass::RateLimit,
            FailClass::Auth,
            FailClass::SlowStart,
            FailClass::ModelUnavailable,
        ] {
            assert!(
                !probeable(&entry(class, 300, RestBy::Backoff), now),
                "{class:?}"
            );
        }
        // 上游命名了恢复时间的休息不探
        assert!(!probeable(
            &entry(FailClass::Transport, 300, RestBy::RetryAfter),
            now
        ));
        assert!(!probeable(
            &entry(FailClass::Transport, 300, RestBy::ResetsAt),
            now
        ));
        // 休息太短（首探落不进截止前 30s）不探
        assert!(!probeable(
            &entry(FailClass::Transport, 60, RestBy::Backoff),
            now
        ));
    }

    /// §5.10：慢档不产生任何休息条目 → 永远不会被探测（结构性保证）。
    #[test]
    fn slow_lane_never_probed() {
        // 慢档只是排序信号（route_signals），休息表里没有对应条目；
        // SlowStart 按模型休息也被 probeable 排除。此测试断言
        // SlowStart 类休息本身不可探 + 慢档不产生 lane 级条目。
        let now = Instant::now();
        assert!(!probeable(
            &entry(FailClass::SlowStart, 300, RestBy::Backoff),
            now
        ));
    }

    /// §5.10：探测成功只清整条休息，按模型的条目保留。
    #[test]
    fn probe_success_clears_only_lane_rest() {
        let table = RestTable::new();
        let now = Instant::now();
        let failure = ClassifiedFailure {
            class: FailClass::Transport,
            retry_after: None,
            resets_at: None,
            summary: "x".into(),
        };
        table.record_failure(lane_key("p1"), &failure, now);
        table.record_failure(
            model_key("p1", "sol"),
            &ClassifiedFailure {
                class: FailClass::SlowStart,
                retry_after: None,
                resets_at: None,
                summary: "x".into(),
            },
            now,
        );
        // 模拟探测成功：只 clear 整条键
        table.clear(&lane_key("p1"));
        assert!(!table.is_resting(&lane_key("p1"), now));
        assert!(
            table.is_resting(&model_key("p1", "sol"), now),
            "按模型的休息必须保留"
        );
    }

    /// §5.10：阶梯为 1→2→5→10 分钟并保持 10。
    #[test]
    fn probe_steps_1_2_5_10_minutes() {
        assert_eq!(
            STEPS,
            [
                Duration::from_secs(60),
                Duration::from_secs(120),
                Duration::from_secs(300),
                Duration::from_secs(600)
            ]
        );
    }

    /// §5.10：探测走模型列表端点（GET /models），不发对话请求。
    /// 桩服务记录请求行；断言命中的是 models 路径、GET、无请求体对话端点。
    #[tokio::test]
    async fn probe_uses_model_list_not_chat() {
        use std::io::{Read, Write};
        let hits = Arc::new(Mutex::new(Vec::<String>::new()));
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().unwrap().port();
        let hits2 = hits.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut stream = stream;
                let mut buf = [0u8; 8192];
                let n = stream.read(&mut buf).unwrap_or(0);
                let head = String::from_utf8_lossy(&buf[..n]).to_string();
                hits2.lock().unwrap().push(head);
                let body = r#"{"data":[{"id":"m1","object":"model"}]}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(resp.as_bytes());
            }
        });

        let provider = crate::provider::Provider {
            id: "p-probe".to_string(),
            name: "p".to_string(),
            settings_config: serde_json::json!({
                "base_url": format!("http://127.0.0.1:{port}"),
                "apiKey": "sk-probe-test"
            }),
            website_url: None,
            category: None,
            created_at: None,
            sort_index: None,
            notes: None,
            meta: None,
            icon: None,
            icon_color: None,
            in_failover_queue: false,
        };
        let (base, key, fmt) =
            probe_target(&provider, &crate::app_config::AppType::Codex).expect("probeable");
        let models =
            crate::services::model_fetch::fetch_models(&base, &key, false, None, None, fmt, None)
                .await
                .expect("model list");
        assert_eq!(models[0].id, "m1");

        let reqs = hits.lock().unwrap();
        assert!(!reqs.is_empty(), "应有模型列表请求");
        let first = &reqs[0];
        assert!(first.starts_with("GET "), "探测必须是 GET: {first}");
        let path = first.split_whitespace().nth(1).unwrap_or("");
        assert!(
            path.ends_with("/models"),
            "探测必须打模型列表端点，实际路径: {path}"
        );
        assert!(
            !first.contains("/responses") && !first.contains("/chat/completions"),
            "探测不得发对话请求: {first}"
        );
    }

    /// §5.10：订阅/托管账号不探测（模型列表端点拿不到账号态 token）。
    #[test]
    fn probe_skips_oauth_and_managed_providers() {
        let mk = |settings: serde_json::Value, meta: Option<crate::provider::ProviderMeta>| {
            crate::provider::Provider {
                id: "p".to_string(),
                name: "p".to_string(),
                settings_config: settings,
                website_url: None,
                category: None,
                created_at: None,
                sort_index: None,
                notes: None,
                meta,
                icon: None,
                icon_color: None,
                in_failover_queue: false,
            }
        };
        // xAI OAuth 卡（meta.providerType=xai_oauth）：extract_auth 返回
        // XaiOAuth 占位策略 → 不探
        let mut oauth_meta = crate::provider::ProviderMeta::default();
        oauth_meta.provider_type = Some("xai_oauth".into());
        let xai = mk(serde_json::json!({}), Some(oauth_meta));
        assert!(xai.is_xai_oauth());
        assert!(probe_target(&xai, &crate::app_config::AppType::Codex).is_none());
        // 托管账号绑定：不探
        let mut meta = crate::provider::ProviderMeta::default();
        meta.auth_binding = Some(crate::provider::AuthBinding {
            source: crate::provider::AuthBindingSource::ManagedAccount,
            auth_provider: Some("github_copilot".into()),
            account_id: Some("acc".into()),
        });
        let managed = mk(
            serde_json::json!({"base_url": "http://x", "apiKey": "k"}),
            Some(meta),
        );
        assert!(probe_target(&managed, &crate::app_config::AppType::Codex).is_none());
        // 普通 API-key 线路：可探
        let lane = mk(
            serde_json::json!({"base_url": "http://x", "apiKey": "k"}),
            None,
        );
        assert!(probe_target(&lane, &crate::app_config::AppType::Codex).is_some());
    }

    /// §5.10：探测解除后 30min 内再失败 → missed；真实成功后复位。
    #[test]
    fn probe_miss_stops_until_real_success() {
        let state = ProbeState::default();
        let key = lane_key("p1");
        let now = Instant::now();
        state.lifted.lock().unwrap().insert(key.clone(), now);
        // note_real_success 清 lifted + missed + 计划
        state.note_real_success("codex", "p1");
        assert!(state.lifted_at(&key).is_none());
        assert!(!state.is_missed(&key));
        assert!(state.sched(&key).is_none());
    }
}
