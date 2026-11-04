//! 按应用的代理默认配置——单一来源。
//!
//! schema 初始写入、`dao/proxy.rs` 的行初始化与兜底结构全部从这里取值，
//! 不再各处手抄一份字面量（设计稿 4.2 节；D2：codex 240s，其余 120s）。

/// 整个请求从进入到放弃的时间预算（秒）。5.5 节：沿用现有
/// `non_streaming_timeout` 的数值，不新增配置项。
pub const REQUEST_BUDGET_SECS: u64 = 600;

/// Codex 流式首包超时（秒）：实测 ~8.6MB 上下文摄取后上游首包 228.5s，
/// 240s 留余量；第 4 阶段有尝试表数据后再复核。
pub const CODEX_FIRST_BYTE_TIMEOUT: i64 = 240;
/// 其余应用流式首包超时（秒）。
pub const GENERIC_FIRST_BYTE_TIMEOUT: i64 = 120;

/// `proxy_config` 每应用初始行默认值。
#[derive(Debug, Clone, PartialEq)]
pub struct AppProxyDefaults {
    pub max_retries: i64,
    pub first_byte_timeout: i64,
    pub idle_timeout: i64,
    pub non_streaming_timeout: i64,
    pub circuit_failure_threshold: i64,
    pub circuit_success_threshold: i64,
    pub circuit_timeout_seconds: i64,
    pub circuit_error_rate_threshold: f64,
    pub circuit_min_requests: i64,
}

/// 返回某应用的行级默认值；未知应用按通用档。
/// 与历史 per-app 字面量一致，仅首包超时按 D2 收敛。
pub fn app_proxy_defaults(app_type: &str) -> AppProxyDefaults {
    let (retries, fb, idle, cb_fail, cb_succ, cb_timeout, cb_rate, cb_min) = match app_type {
        "claude" => (
            6,
            GENERIC_FIRST_BYTE_TIMEOUT,
            180,
            8,
            3,
            90,
            0.7,
            15,
        ),
        "codex" => (
            3,
            CODEX_FIRST_BYTE_TIMEOUT,
            120,
            4,
            2,
            60,
            0.6,
            10,
        ),
        "gemini" => (
            5,
            GENERIC_FIRST_BYTE_TIMEOUT,
            120,
            4,
            2,
            60,
            0.6,
            10,
        ),
        "grokbuild" => (
            3,
            GENERIC_FIRST_BYTE_TIMEOUT,
            120,
            4,
            2,
            60,
            0.6,
            10,
        ),
        _ => (
            3,
            GENERIC_FIRST_BYTE_TIMEOUT,
            120,
            4,
            2,
            60,
            0.6,
            10,
        ),
    };
    AppProxyDefaults {
        max_retries: retries,
        first_byte_timeout: fb,
        idle_timeout: idle,
        non_streaming_timeout: REQUEST_BUDGET_SECS as i64,
        circuit_failure_threshold: cb_fail,
        circuit_success_threshold: cb_succ,
        circuit_timeout_seconds: cb_timeout,
        circuit_error_rate_threshold: cb_rate,
        circuit_min_requests: cb_min,
    }
}

/// proxy_config 需要初始化行的应用列表。
pub const PROXY_APP_TYPES: [&str; 4] = ["claude", "codex", "gemini", "grokbuild"];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn d2_values() {
        assert_eq!(app_proxy_defaults("codex").first_byte_timeout, 240);
        for app in ["claude", "gemini", "grokbuild", "anything-else"] {
            assert_eq!(app_proxy_defaults(app).first_byte_timeout, 120, "{app}");
        }
        // 未动的字段保持历史值
        assert_eq!(app_proxy_defaults("claude").max_retries, 6);
        assert_eq!(app_proxy_defaults("claude").idle_timeout, 180);
        assert_eq!(app_proxy_defaults("gemini").max_retries, 5);
        assert_eq!(app_proxy_defaults("codex").non_streaming_timeout, 600);
    }
}
