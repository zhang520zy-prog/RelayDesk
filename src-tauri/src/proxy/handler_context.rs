//! 请求上下文模块
//!
//! 提供请求生命周期的上下文管理，封装通用初始化逻辑

use crate::app_config::AppType;
use crate::provider::Provider;
use crate::proxy::{
    extract_session_id,
    forwarder::RequestForwarder,
    server::ProxyState,
    types::{AppProxyConfig, CopilotOptimizerConfig, OptimizerConfig, RectifierConfig},
    ProxyError,
};
use axum::http::HeaderMap;
use std::time::Instant;

/// 流式超时配置
#[derive(Debug, Clone, Copy)]
pub struct StreamingTimeoutConfig {
    /// 首字节超时（秒），0 表示禁用
    pub first_byte_timeout: u64,
    /// 静默期超时（秒），0 表示禁用
    pub idle_timeout: u64,
}

/// 请求上下文
///
/// 贯穿整个请求生命周期，包含：
/// - 计时信息
/// - 应用级代理配置（per-app）
/// - 选中的 Provider 列表（用于故障转移）
/// - 请求模型名称
/// - 日志标签
/// - Session ID（用于日志关联）
pub struct RequestContext {
    /// 请求开始时间
    pub start_time: Instant,
    /// 应用级代理配置（per-app，包含重试次数和超时配置）
    pub app_config: AppProxyConfig,
    /// 选中的 Provider（故障转移链的第一个）
    pub provider: Provider,
    /// 完整的候选列表（用于故障转移；§6.3 携带计划状态）
    candidates: Vec<(Provider, crate::proxy::provider_router::CandidateState)>,
    /// 请求开始时的"当前供应商"（用于判断是否需要同步 UI/托盘）
    ///
    /// 这里使用本地 settings 的设备级 current provider。
    /// 代理模式下如果实际使用的 provider 与此不一致，会触发切换以确保 UI 始终准确。
    pub current_provider_id: String,
    /// 请求中的模型名称
    pub request_model: String,
    /// 实际发往上游的模型名（路由接管/模型映射后的真值，forward 成功后回填）。
    ///
    /// usage 归因的兜底顺序：上游响应回显 → outbound_model → request_model。
    /// 不能直接用 request_model 兜底：接管场景下它是映射前的客户端别名。
    pub outbound_model: Option<String>,
    /// 日志标签（如 "Claude"、"Codex"、"Gemini"）
    pub tag: &'static str,
    /// 应用类型字符串（如 "claude"、"codex"、"gemini"）
    pub app_type_str: &'static str,
    /// 应用类型（预留，目前通过 app_type_str 使用）
    #[allow(dead_code)]
    pub app_type: AppType,
    /// Session ID（从客户端请求提取或新生成）
    pub session_id: String,
    /// Session ID 是否由客户端提供。生成的 UUID 不能作为上游缓存 key，否则每个请求都会换 key。
    pub session_client_provided: bool,
    /// §7 亲和会话键（conversation_key 预算结果）
    pub conv_key: Option<String>,
    /// 整流器配置
    pub rectifier_config: RectifierConfig,
    /// 优化器配置
    pub optimizer_config: OptimizerConfig,
    /// Copilot 优化器配置
    pub copilot_optimizer_config: CopilotOptimizerConfig,
    /// §3.6 T5：路由组的规则决策说明（落进 proxy_request_logs.route_why）
    pub route_why: Option<String>,
    /// U10：客户端请求体声明的推理强度（reasoning.effort / reasoning_effort），
    /// 无任何尝试实发值时的兜底显示口径。
    pub reasoning_effort: Option<String>,
    /// 本请求唯一 ID（生成于 ctx 创建时），用于 proxy_attempt_logs 关联
    pub request_id: String,
    /// 转发循环逐次尝试记录（设计稿 4.3），请求结束时批量落库。
    /// Arc 共享给 RequestForwarder，尝试在转发循环内写入。
    pub attempt_records: std::sync::Arc<std::sync::Mutex<Vec<AttemptRecord>>>,
}

/// 一次转发尝试的记录（proxy_attempt_logs 行）
#[derive(Debug, Clone)]
pub struct AttemptRecord {
    pub attempt_no: u32,
    pub provider_id: String,
    pub model: String,
    pub started_at: i64,
    /// success / failure
    pub outcome: &'static str,
    pub status_code: Option<u16>,
    pub error_class: Option<String>,
    pub error_summary: Option<String>,
    pub first_token_ms: Option<u64>,
    pub latency_ms: u64,
    /// U10：该次尝试实际发出的推理强度（请求体 reasoning.effort 经成员
    /// 指定档拟合后的真值）；未携带/未到达转换点为 None。
    pub reasoning_effort: Option<String>,
}

impl RequestContext {
    /// 创建请求上下文
    ///
    /// # Arguments
    /// * `state` - 代理服务器状态
    /// * `body` - 请求体 JSON
    /// * `headers` - 请求头（用于提取 Session ID）
    /// * `app_type` - 应用类型
    /// * `tag` - 日志标签
    /// * `app_type_str` - 应用类型字符串
    /// * `request_model_hint` - 模型名兜底来源（Gemini 模型在 URI 而非 body），
    ///   仅当 body.model 缺失时使用；须在选择 Provider 前给出，路由分组按它过滤
    ///
    /// # Errors
    /// 返回 `ProxyError` 如果 Provider 选择失败
    pub async fn new(
        state: &ProxyState,
        body: &serde_json::Value,
        headers: &HeaderMap,
        app_type: AppType,
        tag: &'static str,
        app_type_str: &'static str,
        request_model_hint: Option<&str>,
    ) -> Result<Self, ProxyError> {
        let start_time = Instant::now();

        // 从数据库读取应用级代理配置（per-app）
        let mut app_config = state
            .db
            .get_proxy_config_for_app(app_type_str)
            .await
            .map_err(|e| ProxyError::DatabaseError(e.to_string()))?;

        // R1：auto_failover_enabled 列已废弃，装载时覆写为派生值
        // （接管 && 未暂停 && 队列真实线路 ≥2），下游所有消费点零改动
        app_config.auto_failover_enabled = state.db.failover_active(app_type_str);

        // 从数据库读取整流器配置
        let rectifier_config = state.db.get_rectifier_config().unwrap_or_default();
        let optimizer_config = state.db.get_optimizer_config().unwrap_or_default();
        let copilot_optimizer_config = state.db.get_copilot_optimizer_config().unwrap_or_default();

        let current_provider_id =
            crate::settings::get_current_provider(&app_type).unwrap_or_default();

        // 从请求体提取模型名称（Gemini 等模型在 URI 的走 hint 兜底）
        let request_model = body
            .get("model")
            .and_then(|m| m.as_str())
            .or(request_model_hint)
            .unwrap_or("unknown")
            .to_string();

        // 提取 Session ID
        let session_result = extract_session_id(headers, body, app_type_str);
        let session_id = session_result.session_id.clone();

        log::debug!(
            "[{}] Session ID: {} (from {:?}, client_provided: {})",
            tag,
            session_id,
            session_result.source,
            session_result.client_provided
        );

        // 使用共享的 ProviderRouter 选择 Provider（熔断器状态跨请求保持）
        // 注意：只在这里调用一次，结果传递给 forwarder，避免重复消耗 HalfOpen 名额
        // sticky 策略只对客户端真实会话键生效（生成的 UUID 无跨请求意义）
        let client_session = session_result
            .client_provided
            .then_some(session_id.as_str());
        // §7.1 亲和会话键：客户端键 > prompt_cache_key > 内容指纹
        let conv_key = crate::proxy::affinity::conversation_key(app_type_str, client_session, body);
        let within_turn = crate::proxy::affinity::is_within_turn(app_type_str, body);
        // 路由分组按请求模型过滤；"unknown"=无模型请求不过滤
        let routing_model = (request_model != "unknown").then_some(request_model.as_str());
        // R4：每轮开始时问一次决策服务（意图 + 推理强度），失败/超时/
        // 不确信静默落到原路由；同轮后续请求沿用本轮判断
        let decider_cfg = crate::services::decider::config_of(&state.db, app_type_str);
        let scope = decider_cfg
            .as_ref()
            .map(|_| {
                crate::services::route_pool::pools_of(&state.db, app_type_str)
                    .iter()
                    .fold(
                        crate::services::decider::DecideScope::default(),
                        |mut sc, pool| {
                            for r in crate::services::route_pool::pool_rules(pool) {
                                if let Some(i) = r.intent {
                                    if !i.is_empty() && !sc.intents.contains(&i) {
                                        sc.intents.push(i);
                                    }
                                }
                            }
                            sc.want_effort = sc.want_effort
                                || crate::services::route_pool::pool_members(pool)
                                    .iter()
                                    .any(|m| m.effort.as_deref() == Some("auto"));
                            sc
                        },
                    )
            })
            .unwrap_or_default();
        let verdict = if let Some(cfg) = &decider_cfg {
            crate::services::decider::decide(
                &state.db,
                app_type_str,
                conv_key.as_deref(),
                within_turn,
                &scope,
                body,
            )
            .await
            .map(|v| (v, cfg.label().to_string()))
        } else {
            None
        };
        let decision_note = verdict
            .as_ref()
            .map(|(v, label)| crate::services::decider::verdict_note(label, v));
        let plan = state
            .provider_router
            .plan(&crate::proxy::provider_router::RouteRequest {
                app_type: app_type_str,
                session_key: client_session,
                request_model: routing_model,
                conv_key: conv_key.clone(),
                within_turn,
                body: Some(body),
                verdict: verdict.map(|(v, _)| v),
            })
            .await
            .map_err(|e| match e {
                crate::error::AppError::AllProvidersCircuitOpen => {
                    ProxyError::AllProvidersCircuitOpen
                }
                crate::error::AppError::NoProvidersConfigured => ProxyError::NoProvidersConfigured,
                _ => ProxyError::DatabaseError(e.to_string()),
            })?;

        let crate::proxy::provider_router::RoutePlan {
            candidates,
            route_why,
        } = plan;
        // R4：决策说明作为 why 前缀进入最近请求展示
        let route_why = match (decision_note, route_why) {
            (Some(note), Some(why)) => Some(format!("{note} → {why}")),
            (Some(note), None) => Some(note),
            (None, why) => why,
        };
        let provider = candidates
            .first()
            .map(|(p, _)| p.clone())
            .ok_or(ProxyError::NoAvailableProvider)?;

        log::debug!(
            "[{}] Provider: {}, model: {}, failover chain: {} providers, session: {}",
            tag,
            provider.name,
            request_model,
            candidates.len(),
            session_id
        );

        // U10：客户端声明的推理强度兜底值；实发值以尝试记录为准
        // （成员指定档会在转发时把 reasoning.effort 拟合改写）。
        let reasoning_effort = body
            .get("reasoning")
            .and_then(|r| r.get("effort"))
            .and_then(|e| e.as_str())
            .or_else(|| body.get("reasoning_effort").and_then(|e| e.as_str()))
            .map(str::to_string);

        Ok(Self {
            start_time,
            app_config,
            provider,
            candidates,
            current_provider_id,
            request_model,
            outbound_model: None,
            tag,
            app_type_str,
            app_type,
            session_id,
            session_client_provided: session_result.client_provided,
            conv_key: conv_key.clone(),
            route_why,
            reasoning_effort,
            rectifier_config,
            optimizer_config,
            copilot_optimizer_config,
            request_id: uuid::Uuid::new_v4().to_string(),
            attempt_records: std::sync::Arc::new(std::sync::Mutex::new(Vec::new())),
        })
    }

    /// 当前已发生的转发尝试次数（供 request_logs.attempts 落库）
    pub fn attempt_count(&self) -> u32 {
        self.attempt_records
            .lock()
            .map(|records| records.len() as u32)
            .unwrap_or(0)
    }

    /// U10：最近一次尝试实际发出的推理强度；无尝试实发值时回退到客户端
    /// 请求体声明的 reasoning.effort（失败请求同样算数——尝试记录含失败行）。
    pub fn emitted_reasoning_effort(&self) -> Option<String> {
        self.attempt_records
            .lock()
            .ok()
            .and_then(|records| {
                records
                    .iter()
                    .rev()
                    .find_map(|r| r.reasoning_effort.clone())
            })
            .or_else(|| self.reasoning_effort.clone())
    }

    /// 创建 RequestForwarder
    ///
    /// 使用共享的 ProviderRouter，确保熔断器状态跨请求保持
    ///
    /// 配置生效规则：
    /// - 故障转移开启：超时配置正常生效（0 表示禁用超时）
    /// - 故障转移关闭：超时配置不生效（全部传入 0）
    pub fn create_forwarder(&self, state: &ProxyState) -> RequestForwarder {
        let (non_streaming_timeout, first_byte_timeout, idle_timeout) =
            if self.app_config.auto_failover_enabled {
                // 故障转移开启：使用配置的值（0 = 禁用超时）
                (
                    self.app_config.non_streaming_timeout as u64,
                    self.app_config.streaming_first_byte_timeout as u64,
                    self.app_config.streaming_idle_timeout as u64,
                )
            } else {
                // 故障转移关闭：不切换线路，但首包超时仍按配置生效——
                // 上游无响应时按 240s 一类配置值失败，而不是把整个请求
                // 预算（~600s）耗在一条死线路上。长流空闲/整请求超时
                // 保持禁用（无后路可换，不误杀长响应）。
                log::debug!(
                    "[{}] Failover disabled, only first-byte timeout applies",
                    self.tag
                );
                (0, self.app_config.streaming_first_byte_timeout as u64, 0)
            };

        // 故障转移关闭时仅尝试 1 个 provider，与「不超时 + 不切换」语义一致。
        // §5.5：max_retries 语义为「最多尝试几条线路」，0 = 全部候选；
        // 因此关闭故障转移传 1，不是 0。
        let max_retries = if self.app_config.auto_failover_enabled {
            self.app_config.max_retries
        } else {
            1
        };

        RequestForwarder::new(
            state.provider_router.clone(),
            non_streaming_timeout,
            state.status.clone(),
            state.current_providers.clone(),
            state.gemini_shadow.clone(),
            state.codex_chat_history.clone(),
            state.failover_manager.clone(),
            state.app_handle.clone(),
            self.current_provider_id.clone(),
            self.session_id.clone(),
            self.session_client_provided,
            self.conv_key.clone(),
            first_byte_timeout,
            idle_timeout,
            self.rectifier_config.clone(),
            self.optimizer_config.clone(),
            self.copilot_optimizer_config.clone(),
            max_retries,
            self.request_id.clone(),
            self.attempt_records.clone(),
            state.db.clone(),
        )
    }

    /// §6.3：选路计划候选（携带 Ready/Probe 状态，转发循环据此决定尝试超时）
    pub fn get_candidates(&self) -> Vec<(Provider, crate::proxy::provider_router::CandidateState)> {
        self.candidates.clone()
    }

    /// 计算请求延迟（毫秒）
    #[inline]
    pub fn latency_ms(&self) -> u64 {
        self.start_time.elapsed().as_millis() as u64
    }

    /// 获取流式超时配置
    ///
    /// 配置生效规则：
    /// - 故障转移开启：返回配置的值（0 表示禁用超时检查）
    /// - 故障转移关闭：返回 0（禁用超时检查）
    #[inline]
    pub fn streaming_timeout_config(&self) -> StreamingTimeoutConfig {
        if self.app_config.auto_failover_enabled {
            // 故障转移开启：使用配置的值（0 = 禁用超时）
            StreamingTimeoutConfig {
                first_byte_timeout: self.app_config.streaming_first_byte_timeout as u64,
                idle_timeout: self.app_config.streaming_idle_timeout as u64,
            }
        } else {
            // 故障转移关闭：首包超时仍按配置生效（见 create_forwarder），
            // 空闲超时保持禁用。
            StreamingTimeoutConfig {
                first_byte_timeout: self.app_config.streaming_first_byte_timeout as u64,
                idle_timeout: 0,
            }
        }
    }
}

/// Pull the Gemini model name out of an API path.
///
/// Accepts forms like `/v1beta/models/gemini-pro:generateContent`,
/// `/v1/models/gemini-1.5-flash`, `gemini/v1beta/models/<model>:streamGenerateContent`.
/// Returns `None` when no `models/<name>` segment is present.
pub(crate) fn extract_gemini_model_from_path(endpoint: &str) -> Option<String> {
    let segments: Vec<&str> = endpoint.split('/').collect();
    segments
        .iter()
        .position(|s| *s == "models")
        .and_then(|i| segments.get(i + 1).copied())
        // 防御性裁剪：即便调用方传入带 ? 或 :action 的字符串，也只保留 model id 本身
        .map(|s| s.split('?').next().unwrap_or(s))
        .map(|s| s.split(':').next().unwrap_or(s))
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
}

#[cfg(test)]
mod tests {
    use super::extract_gemini_model_from_path;

    #[test]
    fn extract_model_with_action() {
        assert_eq!(
            extract_gemini_model_from_path("/v1beta/models/gemini-pro:generateContent").as_deref(),
            Some("gemini-pro"),
        );
    }

    #[test]
    fn extract_model_with_dotted_version() {
        assert_eq!(
            extract_gemini_model_from_path("/v1beta/models/gemini-1.5-flash:streamGenerateContent")
                .as_deref(),
            Some("gemini-1.5-flash"),
        );
    }

    #[test]
    fn extract_model_without_action() {
        assert_eq!(
            extract_gemini_model_from_path("/v1/models/gemini-1.5-pro").as_deref(),
            Some("gemini-1.5-pro"),
        );
    }

    #[test]
    fn extract_model_with_proxy_prefix() {
        assert_eq!(
            extract_gemini_model_from_path("/gemini/v1beta/models/gemini-2.0-flash:countTokens")
                .as_deref(),
            Some("gemini-2.0-flash"),
        );
    }

    #[test]
    fn extract_model_with_query_string() {
        assert_eq!(
            extract_gemini_model_from_path("/v1beta/models/gemini-pro:generateContent?key=abc")
                .as_deref(),
            Some("gemini-pro"),
        );
    }

    #[test]
    fn extract_model_missing_segment() {
        assert_eq!(extract_gemini_model_from_path("/v1beta/operations"), None);
    }

    #[test]
    fn extract_model_trailing_models_segment() {
        // `/v1beta/models` (list endpoint) has no following segment → None.
        assert_eq!(extract_gemini_model_from_path("/v1beta/models"), None);
    }

    #[test]
    fn extract_model_get_with_query_only() {
        // GET /v1beta/models/<id>?key=... 无 action verb，仅靠 ':' 拆分会把 query 带进 model 名。
        // 修复后应该把 query 剥掉。
        assert_eq!(
            extract_gemini_model_from_path("/v1beta/models/gemini-pro?key=abc").as_deref(),
            Some("gemini-pro"),
        );
    }

    #[test]
    fn extract_model_get_with_proxy_prefix_and_query() {
        assert_eq!(
            extract_gemini_model_from_path("/gemini/v1beta/models/gemini-2.0-flash?key=abc")
                .as_deref(),
            Some("gemini-2.0-flash"),
        );
    }
}
