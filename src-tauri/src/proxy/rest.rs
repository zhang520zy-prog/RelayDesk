//! 休息引擎（设计稿 §5.1–5.4）
//!
//! 失败的线路按失败类别休息一段时间，期间不再每个请求都白等一次超时。
//! 状态只在内存里：丢失休息记录的代价只是多一次探测，不写磁盘。
//!
//! 分工（§5.3）：
//! - 熔断器（保留）：只管连续建连失败（连不上 / TLS 握手失败）
//! - 休息表（本模块）：其他所有带原因的失败
//! - 限流排序（原沉底并入）：限流过的线路休息结束后仍排在队尾，按进入休息的先后排队

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::RwLock;
use std::time::{Duration, Instant};

use crate::provider::Provider;
use crate::proxy::error::ProxyError;

// ============================================================================
// 类型
// ============================================================================

/// 失败类别（§5.2 表，按顺序匹配先中先得）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailClass {
    /// 请求本身的问题（400/413/422/上下文超长）——不休息，换线路也没用
    RequestFault,
    /// 401/403 且非官方 Codex 账号 —— 30 分钟
    Auth,
    /// 402/余额不足 —— 30 分钟
    Credit,
    /// 额度/套餐用尽 —— 有重置时间休到那时（≤8 天），否则 15 分钟
    Quota,
    /// 429/频率限制 —— Retry-After 优先，否则 1 分钟翻倍最长 30 分钟
    RateLimit,
    /// 404/模型不可用 —— 1 分钟翻倍最长 10 分钟（第 5 阶段改按模型粒度）
    ModelUnavailable,
    /// 流式首包超时 —— 1 分钟翻倍最长 10 分钟
    FirstByteTimeout,
    /// 建连/TLS/发送/空闲超时 —— 1 分钟翻倍最长 10 分钟
    Transport,
    /// 500/502/503/504/408 —— 1 分钟翻倍最长 10 分钟
    Upstream5xx,
    /// r2/§5.9：成功但首字节超慢档阈值，同线路+模型 30min 内第 2 次
    /// —— 只休息该模型，5 分钟翻倍最长 30 分钟
    SlowStart,
}

impl FailClass {
    /// 给界面看的一句话标签（不含密钥与请求内容）
    pub fn label(self) -> &'static str {
        match self {
            Self::RequestFault => "请求内容问题",
            Self::Auth => "鉴权失败",
            Self::Credit => "余额不足",
            Self::Quota => "额度用尽",
            Self::RateLimit => "触发限流",
            Self::ModelUnavailable => "模型不可用",
            Self::FirstByteTimeout => "首包超时",
            Self::Transport => "连接失败",
            Self::Upstream5xx => "上游错误",
            Self::SlowStart => "响应过慢",
        }
    }

    /// §5.2 类别名：写入 proxy_attempt_logs.error_class（第 2 轮 L6），
    /// 也是休息表启动重建时的解析值。
    pub fn name(self) -> &'static str {
        match self {
            Self::RequestFault => "RequestFault",
            Self::Auth => "Auth",
            Self::Credit => "Credit",
            Self::Quota => "Quota",
            Self::RateLimit => "RateLimit",
            Self::ModelUnavailable => "ModelUnavailable",
            Self::FirstByteTimeout => "FirstByteTimeout",
            Self::Transport => "Transport",
            Self::Upstream5xx => "Upstream5xx",
            Self::SlowStart => "SlowStart",
        }
    }

    /// name() 的逆：重建时把存储字符串解回类别（未知值 None）。
    pub fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "RequestFault" => Self::RequestFault,
            "Auth" => Self::Auth,
            "Credit" => Self::Credit,
            "Quota" => Self::Quota,
            "RateLimit" => Self::RateLimit,
            "ModelUnavailable" => Self::ModelUnavailable,
            "FirstByteTimeout" => Self::FirstByteTimeout,
            // L6 之前的存量粗分类：首包超时统一归入 FirstByteTimeout
            "Transport" => Self::Transport,
            "Upstream5xx" => Self::Upstream5xx,
            "SlowStart" => Self::SlowStart,
            "timeout" | "first_byte_timeout" => Self::FirstByteTimeout,
            "transport" | "connect" | "tls" | "send" => Self::Transport,
            "upstream_http" | "upstream_5xx" => Self::Upstream5xx,
            "rate_limit" => Self::RateLimit,
            "auth" => Self::Auth,
            "quota" => Self::Quota,
            "credit" => Self::Credit,
            "model_unavailable" => Self::ModelUnavailable,
            _ => return None,
        })
    }
}

/// 休息时长来源
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RestBy {
    /// 上游 Retry-After 头
    RetryAfter,
    /// 额度重置时间点
    ResetsAt,
    /// 指数退避
    Backoff,
    /// 固定时长
    Fixed,
}

/// 休息键：整条线路休息（model=None）或仅某模型休息（Some，§5.9/§9.1）
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RestKey {
    pub app_type: String,
    pub provider_id: String,
    pub model: Option<String>,
}

#[derive(Debug, Clone)]
pub struct RestEntry {
    pub class: FailClass,
    pub until: Instant,
    /// 同类连续失败次数，用于翻倍
    pub failures: u32,
    pub by: RestBy,
    /// 进入休息的全局序号，限流线路排序用
    pub seq: u64,
    /// 给界面看的一句话原因（不含密钥和请求内容）
    pub summary: String,
}

/// 给前端看的休息状态视图
#[derive(Debug, Clone)]
pub struct RestView {
    pub class: FailClass,
    /// 休息截止的 epoch 秒
    pub until_epoch: i64,
    pub summary: String,
}

/// 分类结果（classify_failure 输出，record_failure 输入）
#[derive(Debug)]
pub struct ClassifiedFailure {
    pub class: FailClass,
    /// RateLimit 专用：上游 Retry-After
    pub retry_after: Option<Duration>,
    /// Quota 专用：解析出的重置时间点（预留，未接入解析时 None → 15 分钟）
    pub resets_at: Option<Instant>,
    pub summary: String,
}

// ============================================================================
// 休息表
// ============================================================================

pub struct RestTable {
    inner: RwLock<HashMap<RestKey, RestEntry>>,
    /// §5.9 慢启动计数：key -> (30min 窗内慢启动次数, 最近一次时间)
    slow_counts: RwLock<HashMap<RestKey, (u32, Instant)>>,
    /// U12：同线路+同模型连续首包超时计数，≥2 次升级按模型休息
    first_byte_counts: RwLock<HashMap<RestKey, u32>>,
    seq: AtomicU64,
}

/// RateLimit 的遗忘窗口：上次休息结束后 30 分钟内再犯才累加翻倍
/// SlowStart：5 分钟起翻倍，最长 30 分钟（§5.9）
const SLOW_BASE: Duration = Duration::from_secs(300);
const SLOW_MAX_REST: Duration = Duration::from_secs(30 * 60);
/// 慢启动遗忘窗：距上次慢启动 >30 分钟计数清零（§5.9）
const SLOW_FORGET_WINDOW: Duration = Duration::from_secs(30 * 60);

const RATE_FORGET_WINDOW: Duration = Duration::from_secs(30 * 60);
const RATE_MAX_REST: Duration = Duration::from_secs(30 * 60);
const BACKOFF_BASE: Duration = Duration::from_secs(60);
const BACKOFF_MAX: Duration = Duration::from_secs(10 * 60);
const FIXED_AUTH_CREDIT: Duration = Duration::from_secs(30 * 60);
const FIXED_QUOTA: Duration = Duration::from_secs(15 * 60);
const QUOTA_MAX_REST: Duration = Duration::from_secs(8 * 24 * 3600);

impl Default for RestTable {
    fn default() -> Self {
        Self::new()
    }
}

impl RestTable {
    pub fn new() -> Self {
        Self {
            inner: RwLock::new(HashMap::new()),
            slow_counts: RwLock::new(HashMap::new()),
            first_byte_counts: RwLock::new(HashMap::new()),
            seq: AtomicU64::new(0),
        }
    }

    /// 记一次失败：写/更新休息条目，返回新条目。
    /// RequestFault 不写表（请求自身问题，换线路无意义）。
    pub fn record_failure(
        &self,
        key: RestKey,
        failure: &ClassifiedFailure,
        now: Instant,
    ) -> Option<RestEntry> {
        if failure.class == FailClass::RequestFault {
            return None;
        }
        let mut map = self.inner.write().unwrap_or_else(|e| e.into_inner());
        let prev = map.get(&key);
        let (failures, until, by) = compute_rest(failure, prev, now);
        let seq = self.seq.fetch_add(1, Ordering::Relaxed) + 1;
        let entry = RestEntry {
            class: failure.class,
            until,
            failures,
            by,
            seq,
            summary: failure.summary.clone(),
        };
        map.insert(key, entry.clone());
        Some(entry)
    }

    /// 「立即重试」：清除该线路下全部休息条目（整条与各模型作用域）
    /// 及其慢启动计数（简报 S1-3）。
    pub fn clear_provider(&self, app_type: &str, provider_id: &str) {
        self.inner
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|k, _| !(k.app_type == app_type && k.provider_id == provider_id));
        self.slow_counts
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|k, _| !(k.app_type == app_type && k.provider_id == provider_id));
        self.first_byte_counts
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|k, _| !(k.app_type == app_type && k.provider_id == provider_id));
    }

    /// U12：记一次同线路+模型的首包超时，返回连续次数。
    pub fn note_first_byte_timeout(&self, key: &RestKey) -> u32 {
        let mut map = self
            .first_byte_counts
            .write()
            .unwrap_or_else(|e| e.into_inner());
        let entry = map.entry(key.clone()).or_insert(0);
        *entry += 1;
        *entry
    }

    /// 该线路+模型成功应答后清零连续首包超时计数。
    pub fn clear_first_byte_count(&self, key: &RestKey) {
        self.first_byte_counts
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .remove(key);
    }

    /// 线路成功应答：清零其全部连续首包超时计数（一次成功即打断连续）。
    pub fn clear_first_byte_counts(&self, app_type: &str, provider_id: &str) {
        self.first_byte_counts
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|k, _| !(k.app_type == app_type && k.provider_id == provider_id));
    }

    /// 成功或「立即重试」：清除休息记录
    pub fn clear(&self, key: &RestKey) {
        self.inner
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .remove(key);
    }

    /// 查看休息状态（未过期才返回）
    pub fn view(&self, key: &RestKey, now: Instant) -> Option<RestView> {
        let map = self.inner.read().unwrap_or_else(|e| e.into_inner());
        let entry = map.get(key)?;
        if entry.until <= now {
            return None;
        }
        let until_epoch = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0)
            + (entry.until - now).as_secs() as i64;
        Some(RestView {
            class: entry.class,
            until_epoch,
            summary: entry.summary.clone(),
        })
    }

    /// 线路是否正在休息
    pub fn is_resting(&self, key: &RestKey, now: Instant) -> bool {
        self.inner
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(key)
            .is_some_and(|e| e.until > now)
    }

    /// 休息截止时间（供 probeOne 排序取最早者）
    pub fn rest_until(&self, key: &RestKey) -> Option<Instant> {
        self.inner
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(key)
            .map(|e| e.until)
    }

    /// 限流排序 seq：曾经进入过 RateLimit 休息的线路返回其序号。
    /// 休息已过期也保留序号——「曾被限流、现已恢复」的线路仍排后。
    pub fn rate_seq(&self, key: &RestKey) -> Option<u64> {
        self.inner
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(key)
            .filter(|e| e.class == FailClass::RateLimit)
            .map(|e| e.seq)
    }

    /// §5.9 慢启动计数：记录一次"成功但慢"的首字节，返回 30min 窗内次数。
    /// 超过遗忘窗自动清零重计。
    pub fn note_slow_start(&self, key: &RestKey, now: Instant) -> u32 {
        let mut map = self.slow_counts.write().unwrap_or_else(|e| e.into_inner());
        let entry = map.entry(key.clone()).or_insert((0, now));
        if now.duration_since(entry.1) > SLOW_FORGET_WINDOW {
            entry.0 = 0;
        }
        entry.0 += 1;
        entry.1 = now;
        entry.0
    }

    /// 成功且不慢的请求清零计数（不清除已有 SlowStart 休息）。
    pub fn clear_slow_count(&self, key: &RestKey) {
        self.slow_counts
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .remove(key);
    }

    pub fn slow_count(&self, key: &RestKey) -> u32 {
        self.slow_counts
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(key)
            .map(|(n, _)| *n)
            .unwrap_or(0)
    }

    /// §5.1 r2 启动重建：把"started_at_epoch 时发生的一次 class 失败"折算回
    /// 休息条目。已过期的跳过（调用方先按 30 分钟窗过滤）。
    /// `age` 为失败距现在的时长，用于把 epoch 时间换算成 Instant。
    pub fn rebuild_failure(&self, key: RestKey, class: FailClass, age: Duration, now: Instant) {
        // 与 record_failure 一致：RequestFault 是客户端自身请求问题，
        // 不代表线路健康状况，永不入休息表——否则重建路径会击中
        // compute_rest 的 unreachable! 直接 panic（启动即崩）。
        if class == FailClass::RequestFault {
            return;
        }
        let failure = ClassifiedFailure {
            class,
            retry_after: None,
            resets_at: None,
            summary: String::new(),
        };
        let at = now.checked_sub(age).unwrap_or(now);
        // 重建按"该类第 1 次失败"计算时长；真实第 n 次的翻倍信息无法从单行恢复，
        // 取保守的首次时长（§5.1：重建的是"它还在休"这件事，不是精确翻倍）。
        let mut map = self.inner.write().unwrap_or_else(|e| e.into_inner());
        let (failures, until, by) = compute_rest(&failure, None, at);
        if until <= now {
            return; // 已过期
        }
        let seq = self.seq.fetch_add(1, Ordering::Relaxed) + 1;
        map.insert(
            key,
            RestEntry {
                class,
                until,
                failures,
                by,
                seq,
                summary: String::new(),
            },
        );
    }

    /// §5.9 慢启动计数重建：直接写入计数与最近时间。
    pub fn rebuild_slow_count(&self, key: RestKey, count: u32, age: Duration, now: Instant) {
        if count == 0 || age > SLOW_FORGET_WINDOW {
            return;
        }
        let at = now.checked_sub(age).unwrap_or(now);
        self.slow_counts
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .insert(key, (count, at));
    }

    /// 全部条目快照（管线排序用，避免逐条加锁）
    pub fn snapshot(&self) -> HashMap<RestKey, RestEntry> {
        self.inner.read().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

/// 按类别算休息时长与次数
fn compute_rest(
    failure: &ClassifiedFailure,
    prev: Option<&RestEntry>,
    now: Instant,
) -> (u32, Instant, RestBy) {
    match failure.class {
        FailClass::RequestFault => unreachable!("RequestFault 不入表"),
        FailClass::Auth | FailClass::Credit => (1, now + FIXED_AUTH_CREDIT, RestBy::Fixed),
        FailClass::Quota => {
            if let Some(resets_at) = failure.resets_at {
                let capped = std::cmp::min(resets_at, now + QUOTA_MAX_REST);
                (1, capped, RestBy::ResetsAt)
            } else {
                (1, now + FIXED_QUOTA, RestBy::Fixed)
            }
        }
        FailClass::RateLimit => {
            if let Some(retry_after) = failure.retry_after {
                return (1, now + retry_after, RestBy::RetryAfter);
            }
            // 上次休息结束后 30 分钟内再犯才累加翻倍，否则重新从 1 分钟算
            let continue_streak = prev
                .filter(|p| p.class == FailClass::RateLimit)
                .is_some_and(|p| now < p.until + RATE_FORGET_WINDOW);
            let failures = if continue_streak {
                prev.map(|p| p.failures).unwrap_or(0) + 1
            } else {
                1
            };
            let dur = BACKOFF_BASE
                .saturating_mul(1u32 << failures.saturating_sub(1).min(10))
                .min(RATE_MAX_REST);
            (failures, now + dur, RestBy::Backoff)
        }
        // §5.9 SlowStart：5 分钟起翻倍，最长 30 分钟
        FailClass::SlowStart => {
            let failures = prev
                .filter(|p| p.class == FailClass::SlowStart)
                .map(|p| p.failures + 1)
                .unwrap_or(1);
            let dur = SLOW_BASE
                .saturating_mul(1u32 << failures.saturating_sub(1).min(10))
                .min(SLOW_MAX_REST);
            (failures, now + dur, RestBy::Backoff)
        }
        FailClass::ModelUnavailable
        | FailClass::FirstByteTimeout
        | FailClass::Transport
        | FailClass::Upstream5xx => {
            let failures = prev
                .filter(|p| p.class == failure.class)
                .map(|p| p.failures + 1)
                .unwrap_or(1);
            let dur = BACKOFF_BASE
                .saturating_mul(1u32 << failures.saturating_sub(1).min(10))
                .min(BACKOFF_MAX);
            (failures, now + dur, RestBy::Backoff)
        }
    }
}

// ============================================================================
// 失败分类（§5.2 表驱动）
// ============================================================================

/// 关键词表（照搬 magpie routing.go 通用部分，厂商特有写法按真实流量后补）
const KW_CONTEXT_TOO_LONG: &[&str] = &[
    "context length",
    "context_length",
    "too long",
    "超出上下文",
    "maximum context",
    "exceeds the context",
    "context window",
];
const KW_CREDIT: &[&str] = &[
    "insufficient balance",
    "insufficient_balance",
    "insufficient credit",
    "余额不足",
    "欠费",
    "请充值",
    "recharge",
];
const KW_QUOTA: &[&str] = &[
    "quota",
    "usage limit",
    "额度",
    "套餐",
    "限额",
    "monthly",
    "daily limit",
];
/// 配额判定排除词：含这些词的是频率限制不是额度
const KW_RATE_LIMIT: &[&str] = &[
    "rate limit",
    "rate_limit",
    "ratelimit",
    "too many",
    "频率",
    "rpm",
    "tpm",
    "per minute",
    "每分钟",
    "requests per",
];
const KW_MODEL_UNAVAILABLE: &[&str] = &[
    "model not found",
    "model_not_found",
    "无可用渠道",
    "no available channel",
    "model does not exist",
    "not supported",
    "does not exist",
];

fn body_contains_any(body: &str, keywords: &[&str]) -> bool {
    let lower = body.to_lowercase();
    keywords.iter().any(|kw| lower.contains(kw))
}

/// 把 ProxyError 分类为休息类别。与 `categorize_proxy_error`（能否换线路）
/// 是两回事：本函数只决定休息多久。
pub fn classify_failure(error: &ProxyError, provider: &Provider) -> ClassifiedFailure {
    let (status, body, retry_after) = match error {
        ProxyError::UpstreamError {
            status,
            body,
            retry_after,
        } => (Some(*status), body.clone(), *retry_after),
        _ => (None, None, None),
    };
    let haystack = format!("{error} {}", body.unwrap_or_default());
    let summary = error.to_string().chars().take(180).collect::<String>();

    let class = classify_inner(status, &haystack, error, provider);
    ClassifiedFailure {
        class,
        retry_after: if class == FailClass::RateLimit {
            retry_after
        } else {
            None
        },
        resets_at: None,
        summary,
    }
}

fn classify_inner(
    status: Option<u16>,
    haystack: &str,
    error: &ProxyError,
    provider: &Provider,
) -> FailClass {
    // 按 §5.2 表顺序匹配，先中先得
    if matches!(status, Some(400 | 413 | 422)) || body_contains_any(haystack, KW_CONTEXT_TOO_LONG) {
        return FailClass::RequestFault;
    }
    if matches!(status, Some(401 | 403)) {
        // 官方 Codex 账号沿用现有规则（不换线路），不在休息表维度特判
        let _ = provider;
        return FailClass::Auth;
    }
    if matches!(status, Some(402)) || body_contains_any(haystack, KW_CREDIT) {
        return FailClass::Credit;
    }
    if body_contains_any(haystack, KW_QUOTA) && !body_contains_any(haystack, KW_RATE_LIMIT) {
        return FailClass::Quota;
    }
    if matches!(status, Some(429)) || body_contains_any(haystack, KW_RATE_LIMIT) {
        return FailClass::RateLimit;
    }
    if matches!(status, Some(404)) || body_contains_any(haystack, KW_MODEL_UNAVAILABLE) {
        return FailClass::ModelUnavailable;
    }
    match error {
        ProxyError::Timeout(_) | ProxyError::StreamIdleTimeout(_) => {
            return FailClass::FirstByteTimeout
        }
        ProxyError::ForwardFailed { .. } | ProxyError::ProviderUnhealthy(_) => {
            return FailClass::Transport
        }
        _ => {}
    }
    if matches!(status, Some(500 | 502 | 503 | 504 | 408)) {
        return FailClass::Upstream5xx;
    }
    // 未匹配的兜底：按上游错误处理，给一次短休息
    FailClass::Upstream5xx
}

// ============================================================================
// Retry-After 解析（§5.2：秒数与 HTTP 日期，上限 1 小时）
// ============================================================================

const RETRY_AFTER_MAX: Duration = Duration::from_secs(3600);

/// 从响应头解析 retry-after。支持秒数与 HTTP-date 两种格式，上限 1 小时。
pub fn parse_retry_after(headers: &http::HeaderMap) -> Option<Duration> {
    let raw = headers.get("retry-after")?.to_str().ok()?.trim();
    if raw.is_empty() {
        return None;
    }
    let dur = if let Ok(secs) = raw.parse::<u64>() {
        Duration::from_secs(secs)
    } else {
        // HTTP-date：RFC 1123 / RFC 850 / asctime
        let parsed = httpdate::parse_http_date(raw).ok()?;
        let now = std::time::SystemTime::now();
        parsed.duration_since(now).unwrap_or(Duration::ZERO)
    };
    if dur.is_zero() {
        return None;
    }
    Some(dur.min(RETRY_AFTER_MAX))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proxy::TransportKind;
    use serde_json::json;

    fn test_provider() -> Provider {
        Provider {
            id: "p1".to_string(),
            name: "P1".to_string(),
            settings_config: json!({}),
            website_url: None,
            category: None,
            created_at: None,
            sort_index: None,
            notes: None,
            meta: None,
            icon: None,
            icon_color: None,
            in_failover_queue: false,
        }
    }

    fn key(id: &str) -> RestKey {
        RestKey {
            app_type: "codex".to_string(),
            provider_id: id.to_string(),
            model: None,
        }
    }

    fn failure(class: FailClass, retry_after: Option<Duration>) -> ClassifiedFailure {
        ClassifiedFailure {
            class,
            retry_after,
            resets_at: None,
            summary: class.label().to_string(),
        }
    }

    fn upstream(status: u16, body: &str) -> ProxyError {
        ProxyError::UpstreamError {
            status,
            body: Some(body.to_string()),
            retry_after: None,
        }
    }

    // ---- classify_failure_table：错误样本 → 期望类别（§5.7）----
    #[test]
    fn classify_failure_table() {
        let p = test_provider();
        let cases: Vec<(ProxyError, FailClass)> = vec![
            (upstream(400, "bad request"), FailClass::RequestFault),
            (
                upstream(413, "request entity too large"),
                FailClass::RequestFault,
            ),
            (
                upstream(400, "context length exceeded for this model"),
                FailClass::RequestFault,
            ),
            (upstream(401, "invalid api key"), FailClass::Auth),
            (upstream(403, "forbidden"), FailClass::Auth),
            (
                upstream(402, "insufficient balance, please recharge"),
                FailClass::Credit,
            ),
            (upstream(429, "insufficient balance"), FailClass::Credit), // 先中先得：余额词优先于 429
            (upstream(429, "monthly quota exceeded"), FailClass::Quota), // quota 词且不含 rpm 词
            (
                upstream(429, "rate limit exceeded, 60 RPM"),
                FailClass::RateLimit,
            ),
            (upstream(429, "too many requests"), FailClass::RateLimit),
            (
                upstream(500, "usage limit reached per minute"),
                FailClass::RateLimit,
            ), // 含每分钟 → RateLimit 而非 Quota
            (
                upstream(404, "model not found"),
                FailClass::ModelUnavailable,
            ),
            (upstream(503, "无可用渠道"), FailClass::ModelUnavailable),
            (
                ProxyError::Timeout("流式响应首包超时: 240s".to_string()),
                FailClass::FirstByteTimeout,
            ),
            (
                ProxyError::ForwardFailed {
                    kind: TransportKind::Send,
                    message: "连接失败".to_string(),
                },
                FailClass::Transport,
            ),
            (upstream(500, "internal error"), FailClass::Upstream5xx),
            (upstream(502, "bad gateway"), FailClass::Upstream5xx),
            (upstream(504, "gateway timeout"), FailClass::Upstream5xx),
        ];
        for (err, expected) in cases {
            let got = classify_failure(&err, &p).class;
            assert_eq!(got, expected, "样本 {err} 应分到 {expected:?}");
        }
    }

    #[test]
    fn rate_rest_prefers_retry_after() {
        let table = RestTable::new();
        let mut err = upstream(429, "rate limited");
        if let ProxyError::UpstreamError { retry_after, .. } = &mut err {
            *retry_after = Some(Duration::from_secs(120));
        }
        let failure = classify_failure(&err, &test_provider());
        let entry = table
            .record_failure(key("a"), &failure, Instant::now())
            .unwrap();
        assert_eq!(entry.by, RestBy::RetryAfter);
        let remaining = entry.until - Instant::now();
        assert!(
            remaining > Duration::from_secs(115) && remaining <= Duration::from_secs(120),
            "应休息 ~120 秒: {remaining:?}"
        );
    }

    #[test]
    fn rate_rest_doubles_within_forget_window() {
        let table = RestTable::new();
        let f = failure(FailClass::RateLimit, None);
        let t0 = Instant::now();

        // 第一次：1 分钟
        let e1 = table.record_failure(key("a"), &f, t0).unwrap();
        assert_eq!(e1.failures, 1);
        assert_eq!(e1.until - t0, Duration::from_secs(60));

        // 休息结束后 30 分钟内再犯：翻倍为 2 分钟
        let t1 = t0 + Duration::from_secs(60) + Duration::from_secs(10);
        let e2 = table.record_failure(key("a"), &f, t1).unwrap();
        assert_eq!(e2.failures, 2);
        assert_eq!(e2.until - t1, Duration::from_secs(120));

        // 超过遗忘窗口（休息结束 >30 分钟）：重新从 1 分钟算
        let t2 = t1 + Duration::from_secs(120) + Duration::from_secs(31 * 60);
        let e3 = table.record_failure(key("a"), &f, t2).unwrap();
        assert_eq!(e3.failures, 1);
        assert_eq!(e3.until - t2, Duration::from_secs(60));
    }

    #[test]
    fn request_fault_does_not_rest_or_trip() {
        let table = RestTable::new();
        let err = upstream(413, "too large");
        let failure = classify_failure(&err, &test_provider());
        let entry = table.record_failure(key("a"), &failure, Instant::now());
        assert!(entry.is_none(), "RequestFault 不写休息表");
        assert!(!table.is_resting(&key("a"), Instant::now()));
    }

    #[test]
    fn backoff_classes_double_and_cap() {
        let table = RestTable::new();
        let f = failure(FailClass::Transport, None);
        let t0 = Instant::now();
        let e1 = table.record_failure(key("a"), &f, t0).unwrap();
        assert_eq!(e1.until - t0, Duration::from_secs(60));
        let e2 = table.record_failure(key("a"), &f, t0).unwrap();
        assert_eq!(e2.until - t0, Duration::from_secs(120));
        // 连续多次后封顶 10 分钟
        let mut e = e2;
        for _ in 0..10 {
            e = table.record_failure(key("a"), &f, t0).unwrap();
        }
        assert!(e.until - t0 <= BACKOFF_MAX);
    }

    #[test]
    fn clear_and_view() {
        let table = RestTable::new();
        let f = failure(FailClass::RateLimit, Some(Duration::from_secs(300)));
        table.record_failure(key("a"), &f, Instant::now());
        let view = table.view(&key("a"), Instant::now()).unwrap();
        assert_eq!(view.class, FailClass::RateLimit);
        table.clear(&key("a"));
        assert!(table.view(&key("a"), Instant::now()).is_none());
        assert!(!table.is_resting(&key("a"), Instant::now()));
    }

    #[test]
    fn rate_seq_survives_expiry_for_tail_ordering() {
        let table = RestTable::new();
        let f = failure(FailClass::RateLimit, Some(Duration::from_secs(1)));
        let e = table.record_failure(key("a"), &f, Instant::now()).unwrap();
        // 休息已过期，但 seq 仍可取到（限流排序依据）
        let later = e.until + Duration::from_secs(1);
        assert!(!table.is_resting(&key("a"), later));
        assert_eq!(table.rate_seq(&key("a")), Some(e.seq));
    }

    #[test]
    fn parse_retry_after_seconds_and_date() {
        let mut headers = http::HeaderMap::new();
        headers.insert("retry-after", "120".parse().unwrap());
        assert_eq!(parse_retry_after(&headers), Some(Duration::from_secs(120)));
        // 超上限按 1 小时截断
        headers.insert("retry-after", "99999".parse().unwrap());
        assert_eq!(parse_retry_after(&headers), Some(Duration::from_secs(3600)));
        // HTTP 日期
        let future = std::time::SystemTime::now() + Duration::from_secs(90);
        headers.insert(
            "retry-after",
            httpdate::fmt_http_date(future).parse().unwrap(),
        );
        let d = parse_retry_after(&headers).unwrap();
        assert!(d > Duration::from_secs(80) && d <= Duration::from_secs(90));
        // 无头/空值/零秒 → None
        assert_eq!(parse_retry_after(&http::HeaderMap::new()), None);
        headers.insert("retry-after", "0".parse().unwrap());
        assert_eq!(parse_retry_after(&headers), None);
    }

    fn slow_failure() -> ClassifiedFailure {
        ClassifiedFailure {
            class: FailClass::SlowStart,
            retry_after: None,
            resets_at: None,
            summary: "首字节 95s".into(),
        }
    }
    fn mkey(model: &str) -> RestKey {
        RestKey {
            app_type: "codex".into(),
            provider_id: "p1".into(),
            model: Some(model.into()),
        }
    }

    // §5.9-1 第一次慢启动只计数不休息
    #[test]
    fn slow_start_first_only_counts() {
        let t = RestTable::new();
        let now = Instant::now();
        assert_eq!(t.note_slow_start(&mkey("sol"), now), 1);
        assert!(!t.is_resting(&mkey("sol"), now));
    }

    // §5.9-2 30min 内第二次 → 模型粒度休息 5min
    #[test]
    fn slow_start_second_rests_model_5min() {
        let t = RestTable::new();
        let now = Instant::now();
        t.note_slow_start(&mkey("sol"), now);
        assert_eq!(t.note_slow_start(&mkey("sol"), now), 2);
        let e = t.record_failure(mkey("sol"), &slow_failure(), now).unwrap();
        assert!(e.until - now >= Duration::from_secs(290));
        assert!(e.until - now <= Duration::from_secs(310));
    }

    // §5.9-3 重复慢启动 5→10→20 翻倍，封顶 30min
    #[test]
    fn slow_start_rest_doubles_and_caps() {
        let t = RestTable::new();
        let mut now = Instant::now();
        let f = slow_failure();
        let e1 = t.record_failure(mkey("sol"), &f, now).unwrap();
        assert!(e1.until - now <= Duration::from_secs(310));
        now = e1.until + Duration::from_secs(1);
        let e2 = t.record_failure(mkey("sol"), &f, now).unwrap();
        assert!(e2.until - now >= Duration::from_secs(590));
        now = e2.until + Duration::from_secs(1);
        let e3 = t.record_failure(mkey("sol"), &f, now).unwrap();
        assert!(e3.until - now >= Duration::from_secs(1190));
        // 多次翻倍后封顶 30min：连续记录 N 次，每次 until-now ≤ 1800s
        let mut last = e3.until - now;
        for _ in 0..8 {
            now = now + last + Duration::from_secs(1);
            let e = t.record_failure(mkey("sol"), &f, now).unwrap();
            last = e.until - now;
            assert!(last <= Duration::from_secs(1800), "封顶 30min，得 {last:?}");
        }
    }

    // §5.9-4 成功不慢的请求清计数，但不清已有休息
    #[test]
    fn slow_start_success_resets_count_keeps_rest() {
        let t = RestTable::new();
        let now = Instant::now();
        t.note_slow_start(&mkey("sol"), now);
        t.note_slow_start(&mkey("sol"), now);
        t.record_failure(mkey("sol"), &slow_failure(), now);
        t.clear_slow_count(&mkey("sol"));
        assert_eq!(t.slow_count(&mkey("sol")), 0);
        assert!(t.is_resting(&mkey("sol"), now), "清计数不应清已有休息");
    }

    // §5.9-5 模型粒度：sol 休息不影响 luna
    #[test]
    fn slow_start_rest_is_model_scoped() {
        let t = RestTable::new();
        let now = Instant::now();
        t.record_failure(mkey("sol"), &slow_failure(), now);
        assert!(t.is_resting(&mkey("sol"), now));
        assert!(!t.is_resting(&mkey("luna"), now));
        assert!(!t.is_resting(
            &RestKey {
                app_type: "codex".into(),
                provider_id: "p1".into(),
                model: None
            },
            now
        ));
    }

    // §5.9-6 30min 遗忘窗外重计为 1
    #[test]
    fn slow_start_count_forgets_after_window() {
        let t = RestTable::new();
        let now = Instant::now();
        t.note_slow_start(&mkey("sol"), now);
        let later = now + Duration::from_secs(1900);
        assert_eq!(t.note_slow_start(&mkey("sol"), later), 1);
    }

    // 回归：RequestFault 重建不得 panic——客户端自身请求问题不入休息表。
    // 曾因此击中 compute_rest 的 unreachable!，重启即崩（tokio worker panic）。
    #[test]
    fn rebuild_failure_skips_request_fault_without_panic() {
        let t = RestTable::new();
        let now = Instant::now();
        t.rebuild_failure(
            mkey("sol"),
            FailClass::RequestFault,
            Duration::from_secs(60),
            now,
        );
        assert!(!t.is_resting(&mkey("sol"), now));
    }

    // §5.1 r2 重建：30min 前失败重建仍休息；31min 前的被调用方窗口排除后无记录
    #[test]
    fn rebuild_failure_from_epoch() {
        let t = RestTable::new();
        let now = Instant::now();
        t.rebuild_failure(
            mkey("sol"),
            FailClass::SlowStart,
            Duration::from_secs(60),
            now,
        );
        assert!(t.is_resting(&mkey("sol"), now));
        // 25min 前的限流（1min 起步）重建后应已过期或即将过期——
        // 记录存在但 view 可能已过期；以"不 panic 且尊重 until"为判据
        t.rebuild_failure(
            RestKey {
                app_type: "codex".into(),
                provider_id: "p2".into(),
                model: None,
            },
            FailClass::RateLimit,
            Duration::from_secs(1500),
            now,
        );
    }
}
