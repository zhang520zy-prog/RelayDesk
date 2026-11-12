//! 故障转移队列命令
//!
//! 管理代理模式下的故障转移队列（基于 providers 表的 in_failover_queue 字段）

use crate::database::FailoverQueueItem;
use crate::provider::Provider;
use crate::store::AppState;
use std::str::FromStr;
use tauri::{Emitter, Manager};

fn require_failover_app(app_type: &str) -> Result<(), String> {
    let app = crate::app_config::AppType::from_str(app_type)
        .map_err(|error| format!("无效的应用类型: {error}"))?;
    if !app.supports_local_proxy() {
        return Err(format!("{} 不支持故障转移", app.as_str()));
    }
    Ok(())
}

/// 为每个托管 ChatGPT 账号物化一条"账号线路" provider（meta 绑定
/// account_id，请求时由 CodexOAuthManager 注入该账号 token），并在
/// 故障转移已开时把缺失线路补入队尾。幂等：按 account_id 绑定查重。
/// 返回新物化的 provider id 列表。
async fn sync_codex_account_lanes(
    db: &crate::database::Database,
    manager: &crate::proxy::providers::codex_oauth_auth::CodexOAuthManager,
    failover_on: bool,
) -> Result<Vec<String>, String> {
    let accounts = manager.get_status().await.accounts;
    if accounts.is_empty() {
        return Ok(Vec::new());
    }
    let providers = db.get_all_providers("codex").map_err(|e| e.to_string())?;
    let mut created = Vec::new();
    for account in accounts {
        let exists = providers.values().any(|provider| {
            provider
                .meta
                .as_ref()
                .and_then(|meta| meta.managed_account_id_for("codex_oauth"))
                .is_some_and(|bound| bound == account.id)
        });
        if exists {
            continue;
        }
        let mut lane = Provider::with_id(
            format!("codex-acct-{}", account.id),
            format!("ChatGPT · {}", account.login),
            serde_json::json!({ "auth": {}, "config": "" }),
            None,
        );
        lane.category = Some("official".to_string());
        lane.meta = Some(crate::provider::ProviderMeta {
            provider_type: Some("codex_oauth".to_string()),
            auth_binding: Some(crate::provider::AuthBinding {
                source: crate::provider::AuthBindingSource::ManagedAccount,
                auth_provider: Some("codex_oauth".to_string()),
                account_id: Some(account.id.clone()),
            }),
            ..Default::default()
        });
        db.save_provider("codex", &lane)
            .map_err(|e| e.to_string())?;
        if failover_on {
            if let Err(e) = db.add_to_failover_queue("codex", &lane.id) {
                log::warn!(
                    "[Failover] account lane {id} enqueue failed: {e}",
                    id = lane.id
                );
            }
        }
        created.push(lane.id);
    }
    Ok(created)
}

fn require_failover_provider(
    db: &crate::database::Database,
    app_type: &str,
    provider_id: &str,
) -> Result<Provider, String> {
    let provider = db
        .get_provider_by_id(provider_id, app_type)
        .map_err(|error| error.to_string())?
        .ok_or_else(|| format!("供应商不存在: {provider_id}"))?;
    if !crate::proxy::provider_router::provider_supports_failover(app_type, &provider) {
        return Err("Codex Official 账号卡不支持自动故障转移".to_string());
    }
    Ok(provider)
}

#[cfg(test)]
mod tests {
    use super::{require_failover_app, require_failover_provider, sync_codex_account_lanes};
    use crate::database::Database;
    use crate::provider::{AuthBinding, AuthBindingSource, Provider, ProviderMeta};
    use crate::proxy::provider_router::seed_queue_if_empty;
    use crate::proxy::providers::codex_oauth_auth::CodexOAuthManager;
    use serde_json::json;

    fn basic_provider(id: &str, sort_index: usize) -> Provider {
        let mut p = Provider::with_id(
            id.to_string(),
            id.to_string(),
            json!({ "auth": { "key": "sk" }, "config": "" }),
            None,
        );
        p.sort_index = Some(sort_index);
        p
    }

    #[test]
    fn failover_rejects_apps_without_a_proxy_data_plane() {
        assert!(require_failover_app("claude").is_ok());
        assert!(require_failover_app("pi").is_err());
    }

    #[test]
    fn failover_accepts_bound_codex_account_lane_rejects_ambient_card() {
        let db = Database::memory().expect("memory db");
        // 绑定具体托管账号的卡：稳定身份，可作为队列线路
        let mut bound = Provider::with_id(
            "acct-lane-a".to_string(),
            "ChatGPT · alice".to_string(),
            json!({ "auth": {}, "config": "" }),
            None,
        );
        bound.category = Some("official".to_string());
        bound.meta = Some(ProviderMeta {
            provider_type: Some("codex_oauth".to_string()),
            auth_binding: Some(AuthBinding {
                source: AuthBindingSource::ManagedAccount,
                auth_provider: Some("codex_oauth".to_string()),
                account_id: Some("account-a".to_string()),
            }),
            ..Default::default()
        });
        db.save_provider("codex", &bound).expect("save bound");
        assert!(require_failover_provider(&db, "codex", &bound.id).is_ok());

        // 未绑定的官方卡：跟随 CLI 当前登录、身份动态，仍拒绝
        let mut ambient = Provider::with_id(
            crate::database::CODEX_OFFICIAL_PROVIDER_ID.to_string(),
            "OpenAI Official".to_string(),
            json!({ "auth": {}, "config": "" }),
            None,
        );
        ambient.category = Some("official".to_string());
        db.save_provider("codex", &ambient).expect("save ambient");
        assert!(require_failover_provider(&db, "codex", &ambient.id).is_err());
    }

    #[test]
    fn seed_enrolls_all_capable_providers_with_current_first() {
        let db = Database::memory().expect("memory db");
        db.save_provider("claude", &basic_provider("b", 0))
            .expect("save b");
        db.save_provider("claude", &basic_provider("a", 1))
            .expect("save a");
        db.save_provider("claude", &basic_provider("c", 2))
            .expect("save c");
        db.set_current_provider("claude", "c").expect("set current");

        let seeded = seed_queue_if_empty(&db, "claude").expect("seed");

        assert_eq!(seeded, vec!["c", "b", "a"]);
        let queue = db.get_failover_queue("claude").expect("queue");
        let order: Vec<String> = queue.iter().map(|i| i.provider_id.clone()).collect();
        assert_eq!(order, vec!["c", "b", "a"]);
    }

    #[test]
    fn seed_is_noop_when_queue_already_has_members() {
        let db = Database::memory().expect("memory db");
        db.save_provider("claude", &basic_provider("b", 0))
            .expect("save b");
        db.add_to_failover_queue("claude", "b").expect("enqueue b");
        db.save_provider("claude", &basic_provider("a", 1))
            .expect("save a");

        let seeded = seed_queue_if_empty(&db, "claude").expect("seed");

        assert!(seeded.is_empty());
        assert!(!db.is_in_failover_queue("claude", "a").unwrap());
    }

    #[test]
    fn promote_enqueues_new_provider_at_front() {
        let db = Database::memory().expect("memory db");
        db.save_provider("claude", &basic_provider("a", 0))
            .expect("save a");
        db.save_provider("claude", &basic_provider("b", 1))
            .expect("save b");
        db.add_to_failover_queue("claude", "a").expect("enqueue a");
        db.reorder_failover_queue("claude", &["a".to_string()])
            .expect("order");
        db.save_provider("claude", &basic_provider("relay-standard", 2))
            .expect("save relay-standard");

        db.promote_failover_queue_front("claude", "relay-standard")
            .expect("promote");

        let order: Vec<String> = db
            .get_failover_queue("claude")
            .expect("queue")
            .iter()
            .map(|i| i.provider_id.clone())
            .collect();
        assert_eq!(order, vec!["relay-standard", "a"]);
        assert!(!db.is_in_failover_queue("claude", "b").unwrap());
    }

    #[tokio::test]
    async fn sync_materializes_account_lanes_and_enqueues_idempotently() {
        let db = Database::memory().expect("memory db");
        let temp = tempfile::tempdir().unwrap();
        let manager = CodexOAuthManager::new(temp.path().to_path_buf());
        manager
            .add_test_account_with_access_token("acct-a", "tok", None)
            .await
            .expect("seed account");

        let created = sync_codex_account_lanes(&db, &manager, true)
            .await
            .expect("sync lanes");
        assert_eq!(created, vec!["codex-acct-acct-a".to_string()]);

        let lane = db
            .get_provider_by_id("codex-acct-acct-a", "codex")
            .expect("lane row")
            .expect("lane exists");
        assert_eq!(lane.name, "ChatGPT · acct-a@example.test");
        assert_eq!(
            lane.meta
                .as_ref()
                .and_then(|m| m.managed_account_id_for("codex_oauth")),
            Some("acct-a".to_string())
        );
        assert!(db
            .is_in_failover_queue("codex", "codex-acct-acct-a")
            .expect("queue check"));

        // 幂等：再次同步不再创建，也不重复入队
        let again = sync_codex_account_lanes(&db, &manager, true)
            .await
            .expect("second sync");
        assert!(again.is_empty());
        assert_eq!(db.get_failover_queue("codex").unwrap().len(), 1);
    }

    #[tokio::test]
    async fn sync_lanes_skips_enqueue_when_failover_off() {
        let db = Database::memory().expect("memory db");
        let temp = tempfile::tempdir().unwrap();
        let manager = CodexOAuthManager::new(temp.path().to_path_buf());
        manager
            .add_test_account_with_access_token("acct-b", "tok", None)
            .await
            .expect("seed account");

        let created = sync_codex_account_lanes(&db, &manager, false)
            .await
            .expect("sync lanes");
        assert_eq!(created.len(), 1);
        assert!(!db
            .is_in_failover_queue("codex", "codex-acct-acct-b")
            .expect("queue check"));
    }

    #[test]
    fn promote_moves_existing_member_to_front() {
        let db = Database::memory().expect("memory db");
        db.save_provider("claude", &basic_provider("a", 0))
            .expect("save a");
        db.save_provider("claude", &basic_provider("b", 1))
            .expect("save b");
        db.add_to_failover_queue("claude", "a").expect("enqueue a");
        db.add_to_failover_queue("claude", "b").expect("enqueue b");
        db.reorder_failover_queue("claude", &["a".to_string(), "b".to_string()])
            .expect("order");

        db.promote_failover_queue_front("claude", "b")
            .expect("promote");

        let order: Vec<String> = db
            .get_failover_queue("claude")
            .expect("queue")
            .iter()
            .map(|i| i.provider_id.clone())
            .collect();
        assert_eq!(order, vec!["b", "a"]);
    }
}

/// 获取故障转移队列
#[tauri::command]
pub async fn get_failover_queue(
    state: tauri::State<'_, AppState>,
    app_type: String,
) -> Result<Vec<FailoverQueueItem>, String> {
    require_failover_app(&app_type)?;
    let queue = state
        .db
        .get_failover_queue(&app_type)
        .map_err(|e| e.to_string())?;
    if app_type != "codex" {
        return Ok(queue);
    }
    let providers = state
        .db
        .get_all_providers(&app_type)
        .map_err(|e| e.to_string())?;
    Ok(queue
        .into_iter()
        .filter(|item| {
            providers.get(&item.provider_id).is_some_and(|provider| {
                crate::proxy::provider_router::provider_supports_failover(&app_type, provider)
            })
        })
        .collect())
}

/// 获取可添加到故障转移队列的供应商（不在队列中的）
#[tauri::command]
pub async fn get_available_providers_for_failover(
    state: tauri::State<'_, AppState>,
    app_type: String,
) -> Result<Vec<Provider>, String> {
    require_failover_app(&app_type)?;
    let providers = state
        .db
        .get_available_providers_for_failover(&app_type)
        .map_err(|e| e.to_string())?;
    Ok(providers
        .into_iter()
        .filter(|provider| {
            crate::proxy::provider_router::provider_supports_failover(&app_type, provider)
        })
        .collect())
}

/// 添加供应商到故障转移队列
#[tauri::command]
pub async fn add_to_failover_queue(
    state: tauri::State<'_, AppState>,
    app_type: String,
    provider_id: String,
) -> Result<(), String> {
    require_failover_app(&app_type)?;
    require_failover_provider(&state.db, &app_type, &provider_id)?;
    state
        .db
        .add_to_failover_queue(&app_type, &provider_id)
        .map_err(|e| e.to_string())
}

/// 从故障转移队列移除供应商
#[tauri::command]
pub async fn remove_from_failover_queue(
    state: tauri::State<'_, AppState>,
    app_type: String,
    provider_id: String,
) -> Result<(), String> {
    require_failover_app(&app_type)?;
    state
        .db
        .remove_from_failover_queue(&app_type, &provider_id)
        .map_err(|e| e.to_string())
}

/// 获取应用的路由策略（order/usage/rotate/weight/fast，默认 order）。
/// §7.4：存量的 "sticky" 值读取时归一为 "order"（会话钉住已由亲和层接管）。
#[tauri::command]
pub async fn get_routing_strategy(
    state: tauri::State<'_, AppState>,
    app_type: String,
) -> Result<String, String> {
    require_failover_app(&app_type)?;
    let raw = state
        .db
        .get_setting(&format!("routing_strategy:{app_type}"))
        .ok()
        .flatten()
        .unwrap_or_else(|| "smart".to_string());
    // §8.4/D5：sticky/fast/usage 归一为 smart
    Ok(match raw.as_str() {
        "sticky" | "fast" | "usage" => "smart".to_string(),
        other => other.to_string(),
    })
}

/// 设置应用的路由策略：
/// order=队列顺序, usage=当天用量最少优先,
/// rotate=每请求轮转首选, weight=按 routing_weight:{id} 权重轮转, fast=近24h延迟最低优先
#[tauri::command]
pub async fn set_routing_strategy(
    state: tauri::State<'_, AppState>,
    app_type: String,
    strategy: String,
) -> Result<(), String> {
    require_failover_app(&app_type)?;
    if !matches!(strategy.as_str(), "smart" | "order" | "rotate" | "weight") {
        return Err(format!("未知路由策略: {strategy}"));
    }
    state
        .db
        .set_setting(&format!("routing_strategy:{app_type}"), &strategy)
        .map_err(|e| e.to_string())?;
    // §8.4 用户显式改过策略后，迁移不再把 order 升级成 smart
    state
        .db
        .set_setting(&format!("routing_strategy_user_set:{app_type}"), "1")
        .map_err(|e| e.to_string())
}

/// 获取 provider 的路由权重（weight 策略用，默认 1，0=沉底不参与首选）
#[tauri::command]
pub async fn get_routing_weight(
    state: tauri::State<'_, AppState>,
    provider_id: String,
) -> Result<u32, String> {
    Ok(state
        .db
        .get_setting(&format!("routing_weight:{provider_id}"))
        .ok()
        .flatten()
        .and_then(|v| v.parse::<u32>().ok())
        .unwrap_or(1))
}

/// 设置 provider 的路由权重
#[tauri::command]
pub async fn set_routing_weight(
    state: tauri::State<'_, AppState>,
    provider_id: String,
    weight: u32,
) -> Result<(), String> {
    if weight > 16 {
        return Err(format!("路由权重上限为 16: {weight}"));
    }
    state
        .db
        .set_setting(
            &format!("routing_weight:{provider_id}"),
            &weight.to_string(),
        )
        .map_err(|e| e.to_string())
}

/// 手动解除 provider 的沉底状态（沉底期满前 "Try now"）
#[tauri::command]
pub async fn unrest_provider(
    state: tauri::State<'_, AppState>,
    provider_id: String,
) -> Result<(), String> {
    if let Some(router) = state.proxy_service.provider_router().await {
        // 传入的是分组 id 时解除其全部成员的沉底——沉底键是成员线路 id，
        // 分组自身 id 永远不会出现在沉底表里。命令不带 app_type，
        // 跨应用找一次分组行（provider id 全局唯一）。
        let proxy_apps: Vec<String> = crate::app_config::AppType::all()
            .filter(|app| app.supports_local_proxy())
            .map(|app| app.as_str().to_string())
            .collect();
        let member_ids = crate::app_config::AppType::all()
            .filter(|app| app.supports_local_proxy())
            .find_map(|app| {
                state
                    .db
                    .get_provider_by_id(&provider_id, app.as_str())
                    .ok()
                    .flatten()
                    .filter(|p| p.is_route_pool())
                    .map(|p| crate::services::route_pool::pool_member_ids(&p))
            });
        // 休息键带 app_type：跨应用全清一遍（unrest 语义=该线路立即重试）
        let ids: Vec<String> = member_ids.unwrap_or_default();
        for app in &proxy_apps {
            for id in &ids {
                router.unrest_provider(app, id).await;
            }
            router.unrest_provider(app, &provider_id).await;
        }
    }
    Ok(())
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RoutingViewRow {
    pub provider_id: String,
    pub provider_name: String,
    /// closed / half_open / open；代理未运行时为 none
    pub circuit: String,
    /// 休息截止 epoch 秒（None=未休息）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rest_until_epoch: Option<i64>,
    /// 休息原因标签（Auth/RateLimit/Transport 等的界面文案键）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rest_class: Option<String>,
    /// §5.10 r3 后台探测的下一次探测时刻（epoch 秒）；不在探测计划中为 None
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub probe_next_epoch: Option<i64>,
    pub today_requests: i64,
    pub avg_latency_ms: Option<u64>,
    /// 近 24h 成功率（0.0-1.0）；无请求记录时为 None，前端显 "—" 不误导
    pub success_rate: Option<f32>,
    pub weight: u32,
    pub is_current: bool,
    /// 路由分组行：成员线路名列表（非分组为空数组）
    #[serde(default)]
    pub pool_members: Vec<crate::services::route_pool::RoutePoolMemberView>,
    /// 路由分组行：模型过滤模式（非分组为空数组）
    #[serde(default)]
    pub pool_models: Vec<String>,
    /// 分组内策略（非分组为 None）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pool_strategy: Option<String>,
    /// §8.5 首字节衰减平均（ms）；无测量值为 None
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first_byte_ms: Option<u64>,
    /// §8.5 分组倍率（relay 分组线路）；无读数为 None
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group_ratio: Option<f64>,
    /// §5.9/§8.2 慢档标记：首字节超绝对阈值或 3× 同模型最快
    #[serde(default)]
    pub slow: bool,
    /// 该线路最后一次实际处理请求的时间戳（秒）；从未服务过为 None
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_used_at: Option<i64>,
    /// 正在服务请求中（"回答中"徽标）
    pub in_flight: bool,
    /// 分组行专属：正在服务的成员线路名（供"回答中：xxx"显示）
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub in_flight_names: Vec<String>,
}

/// 最近一条代理请求的路由回放行（"这条请求走了谁"）
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecentRequestView {
    pub provider_id: String,
    /// 已解析为显示名；provider 已删时回退 id
    pub provider_name: String,
    /// 客户端请求的模型名
    pub request_model: Option<String>,
    /// 实际发往上游的模型名（经线路改写）
    pub upstream_model: Option<String>,
    pub status_code: i64,
    pub error_message: Option<String>,
    pub duration_ms: Option<i64>,
    pub created_at: i64,
    /// §3.6 T5：命中的分组规则/同轮沿用说明（"为什么用这个模型"）
    pub route_why: Option<String>,
    /// U10：实际发出的推理强度（历史行 None）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<String>,
}

/// U10：路由页「当前」行的最近一次实发尝试（失败也算）。
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LatestAttemptView {
    pub provider_id: String,
    /// 实际发往上游的模型名
    pub model: String,
    /// 实际发出的推理强度（未携带为 None）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<String>,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RoutingView {
    pub strategy: String,
    /// R1：自动切换是否生效（派生：接管 && 未暂停 && 队列真实线路 ≥2）
    pub failover_enabled: bool,
    /// R1：该应用是否已被 RelayDesk 接管（未接管时前端只显示一行说明）
    #[serde(default)]
    pub taken_over: bool,
    /// R1：「高级 → 暂停自动切换」用户开关状态
    #[serde(default)]
    pub failover_paused: bool,
    /// R1：队列里启用的真实线路数（分组/不支持转移的不计）——
    /// 「自动切换中 · N 条线路」「只有一条线路」的统一口径
    #[serde(default)]
    pub enabled_lanes: usize,
    /// 路由策略实际生效：故障转移开启且有效线路 ≥2 条
    pub strategy_active: bool,
    pub candidates: Vec<RoutingViewRow>,
    /// 最近几条代理请求回放（倒序）
    pub recent_requests: Vec<RecentRequestView>,
    /// U10：最近一次实发尝试（含失败）；无尝试记录为 None
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_attempt: Option<LatestAttemptView>,
    /// 自动检测代理被降级绕过的冷却截止 epoch 秒（未降级为 None）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_proxy_bypass_until: Option<i64>,
}

/// 路由实况视图：候选顺序 + 每行熔断/沉底/用量/延迟/权重。
/// 顺序取 DAO 队列（配置事实），不调 select_providers——避免推进 rotate 游标。
#[tauri::command]
pub async fn get_routing_view(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    app_type: String,
) -> Result<RoutingView, String> {
    require_failover_app(&app_type)?;

    let taken_over = state
        .db
        .get_proxy_config_for_app(&app_type)
        .await
        .map(|c| c.enabled)
        .unwrap_or(false);
    // R1：路由开关派生——接管 && 未暂停 && 队列真实线路 ≥2
    let failover_enabled = state.db.failover_active(&app_type);
    let failover_paused = state.db.failover_paused(&app_type);
    let enabled_lanes = state.db.enabled_lanes(&app_type).len();

    // codex：读视图时补物化新登录账号的线路，新账号自动出现在候选里；
    // R1 门槛=已接管（物化是凑线路机制，与当前切换是否激活无关）
    if taken_over && app_type == "codex" {
        let codex_state = app.state::<crate::commands::codex_oauth::CodexOAuthState>();
        if let Err(e) = sync_codex_account_lanes(&state.db, &codex_state.0, true).await {
            log::warn!("[RoutingView] codex account lane sync failed: {e}");
        }
    }

    let strategy = state
        .db
        .get_setting(&format!("routing_strategy:{app_type}"))
        .ok()
        .flatten()
        .unwrap_or_else(|| "order".to_string());
    let current_id = crate::app_config::AppType::from_str(&app_type)
        .ok()
        .and_then(|app| {
            crate::settings::get_effective_current_provider(&state.db, &app)
                .ok()
                .flatten()
        })
        .or_else(|| state.db.get_current_provider(&app_type).ok().flatten());

    // R1 候选：已接管=队列顺序（队列管理就是启用机制，暂停/单线路时
    // 也必须可见可管）；未接管=仅当前 provider
    let rows: Vec<(String, String)> = if taken_over {
        state
            .db
            .get_failover_queue(&app_type)
            .map_err(|e| e.to_string())?
            .into_iter()
            .map(|item| (item.provider_id, item.provider_name))
            .collect()
    } else {
        match current_id
            .as_deref()
            .map(|id| state.db.get_provider_by_id(id, &app_type))
            .transpose()
            .map_err(|e| e.to_string())?
            .flatten()
        {
            Some(p) => vec![(p.id, p.name)],
            None => Vec::new(),
        }
    };

    let counts = state
        .db
        .get_provider_request_counts_today(&app_type)
        .unwrap_or_default();
    let last_used = state
        .db
        .get_provider_last_used(&app_type)
        .unwrap_or_default();
    let now = chrono::Utc::now().timestamp();
    let stats = state
        .db
        .get_provider_stats(Some(now - 86_400), Some(now), Some(&app_type), None, None)
        .unwrap_or_default();
    let latency: std::collections::HashMap<String, u64> = stats
        .iter()
        .map(|s| (s.provider_id.clone(), s.avg_latency_ms))
        .collect();
    let mut success: std::collections::HashMap<String, f32> = stats
        .iter()
        .filter(|s| s.request_count > 0)
        .map(|s| (s.provider_id.clone(), s.success_rate))
        .collect();
    // §8.5 优先用尝试表口径（逐次上游尝试，含被切换掉的失败）
    if let Ok(attempt_rates) = state.db.attempt_success_rates(&app_type, now - 86_400) {
        if !attempt_rates.is_empty() {
            for (pid, rate) in attempt_rates {
                success.insert(pid, rate as f32 * 100.0);
            }
        }
    }

    let router = state.proxy_service.provider_router().await;
    if let Some(r) = &router {
        r.ensure_signals_rebuilt(&app_type);
    }
    let resting: std::collections::HashMap<String, crate::proxy::rest::RestView> = match &router {
        Some(r) => r.resting_provider_views(&app_type).into_iter().collect(),
        None => Default::default(),
    };

    // 分组行的成员名解析需要整表
    let all_providers = state.db.get_all_providers(&app_type).unwrap_or_default();

    let mut candidates = Vec::with_capacity(rows.len());
    for (pid, name) in rows {
        let (pool_members, pool_models, pool_strategy) = match all_providers.get(&pid) {
            Some(p) if p.is_route_pool() => (
                crate::services::route_pool::pool_members(p)
                    .into_iter()
                    .filter_map(|m| {
                        all_providers.get(&m.lane).map(|lane| {
                            crate::services::route_pool::RoutePoolMemberView {
                                id: lane.id.clone(),
                                name: lane.name.clone(),
                                model: m.model,
                                effort: m.effort,
                            }
                        })
                    })
                    .collect(),
                crate::services::route_pool::pool_models(p),
                Some(crate::services::route_pool::pool_strategy(p)),
            ),
            _ => (Vec::new(), Vec::new(), None),
        };
        let circuit = match &router {
            Some(r) => match r
                .get_circuit_breaker_stats(&pid, &app_type)
                .await
                .map(|s| s.state)
            {
                Some(crate::proxy::circuit_breaker::CircuitState::Open) => "open",
                Some(crate::proxy::circuit_breaker::CircuitState::HalfOpen) => "half_open",
                _ => "closed",
            },
            None => "none",
        };
        let weight = state
            .db
            .get_setting(&format!("routing_weight:{pid}"))
            .ok()
            .flatten()
            .and_then(|v| v.parse::<u32>().ok())
            .unwrap_or(1);
        candidates.push(RoutingViewRow {
            is_current: current_id.as_deref() == Some(pid.as_str()),
            circuit: circuit.to_string(),
            rest_until_epoch: resting.get(&pid).map(|v| v.until_epoch),
            rest_class: resting.get(&pid).map(|v| format!("{:?}", v.class)),
            // §5.10 r3：该线路的模型列表探测排程（仅休息中的连接类故障有）
            probe_next_epoch: router.as_ref().and_then(|r| {
                r.probe_state
                    .next_probe_epoch(&crate::proxy::rest::RestKey {
                        app_type: app_type.clone(),
                        provider_id: pid.clone(),
                        model: None,
                    })
            }),
            today_requests: counts.get(&pid).copied().unwrap_or(0),
            avg_latency_ms: latency.get(&pid).copied(),
            // get_provider_stats 返回 0–100 百分数；视图契约是 0–1 小数（前端 *100 显示）
            success_rate: success.get(&pid).map(|s| s / 100.0),
            weight,
            provider_id: pid.clone(),
            // U1：自动组界面统一显示 rd/auto/<model>（与注入目录名一致）
            provider_name: if all_providers
                .get(&pid)
                .is_some_and(crate::services::route_templates::is_auto_pool)
            {
                format!("rd/{name}")
            } else {
                name
            },
            pool_members,
            pool_models,
            pool_strategy,
            // r2/§8.5：首字节按"本次查看的模型"显示——
            // 取该应用最近一次尝试的模型作为查看口径
            first_byte_ms: router
                .as_ref()
                .and_then(|r| {
                    r.route_signals.first_byte_avg(
                        &pid,
                        state
                            .db
                            .latest_attempt_model(&app_type)
                            .as_deref()
                            .unwrap_or(""),
                    )
                })
                .map(|v| v.round() as u64),
            slow: router
                .as_ref()
                .and_then(|r| {
                    let model = state.db.latest_attempt_model(&app_type)?;
                    let avg = r.route_signals.first_byte_avg(&pid, &model)?;
                    let fastest = r
                        .route_signals
                        .fastest_avg_for_model(&model, std::iter::empty());
                    Some(crate::proxy::route_signals::is_slow(avg, fastest))
                })
                .unwrap_or(false),
            group_ratio: crate::proxy::route_signals::RouteSignals::group_ratio(&state.db, &pid),
            last_used_at: last_used.get(&pid).copied(),
            in_flight: false,
            in_flight_names: Vec::new(),
        });
    }

    // 在途标记：普通行查自身 id；分组行查成员 id 集合并附服务成员名
    let in_flight_ids = match &router {
        Some(r) => r.in_flight_ids(&app_type),
        None => Default::default(),
    };
    for row in &mut candidates {
        if row.pool_strategy.is_some() {
            row.in_flight_names = row
                .pool_members
                .iter()
                .filter(|m| in_flight_ids.contains(&m.id))
                .map(|m| m.name.clone())
                .collect();
            row.in_flight = !row.in_flight_names.is_empty();
        } else {
            row.in_flight = in_flight_ids.contains(&row.provider_id);
        }
    }

    // 分组行的实况聚合：请求日志按实际服务的成员线路 id 记录，
    // 分组自身 id 永远没有日志——不聚合的话分组行永远是死读数
    // （今日 0 次 / 无最近用时 / 无延迟成功率）。
    for row in &mut candidates {
        if row.pool_strategy.is_none() {
            continue;
        }
        let member_ids: Vec<&str> = row.pool_members.iter().map(|m| m.id.as_str()).collect();
        if member_ids.is_empty() {
            continue;
        }
        row.today_requests = member_ids
            .iter()
            .map(|id| counts.get(*id).copied().unwrap_or(0))
            .sum();
        row.last_used_at = member_ids
            .iter()
            .filter_map(|id| last_used.get(*id).copied())
            .max();
        // 延迟/成功率按成员请求数加权
        let mut lat_weighted = 0u64;
        let mut lat_n = 0u64;
        let mut ok_weighted = 0f64;
        let mut ok_n = 0u64;
        for id in &member_ids {
            if let Some(s) = stats.iter().find(|s| s.provider_id == *id) {
                let n = s.request_count;
                lat_weighted = lat_weighted.saturating_add(s.avg_latency_ms.saturating_mul(n));
                lat_n += n;
                if n > 0 {
                    ok_weighted += s.success_rate as f64 * n as f64;
                    ok_n += n;
                }
            }
        }
        // 注意：除法必须放进 then 闭包里——then_some 会无条件先求值参数，
        // lat_n==0（成员尚无请求记录）时会在 then_some 里先除零崩溃
        row.avg_latency_ms = (lat_n > 0).then(|| lat_weighted / lat_n);
        // 与上行同口径：成员 success_rate 是 0–100，归一化到 0–1
        row.success_rate = (ok_n > 0).then(|| (ok_weighted / ok_n as f64 / 100.0) as f32);
        // 熔断聚合：全部成员断开才算整组断开；任一成员降级则显示半开
        if let Some(r) = &router {
            let mut open = 0usize;
            let mut half = 0usize;
            for id in &member_ids {
                match r
                    .get_circuit_breaker_stats(id, &app_type)
                    .await
                    .map(|s| s.state)
                {
                    Some(crate::proxy::circuit_breaker::CircuitState::Open) => open += 1,
                    Some(crate::proxy::circuit_breaker::CircuitState::HalfOpen) => half += 1,
                    _ => {}
                }
            }
            row.circuit = if open == member_ids.len() {
                "open"
            } else if open + half > 0 {
                "half_open"
            } else {
                "closed"
            }
            .to_string();
        }
        // 休息按成员判定：任一成员在休息即显示其最早恢复的休息视图
        if let Some(view) = member_ids
            .iter()
            .filter_map(|id| resting.get(*id))
            .min_by_key(|v| v.until_epoch)
        {
            row.rest_until_epoch = Some(view.until_epoch);
            row.rest_class = Some(format!("{:?}", view.class));
        }
    }

    // 「策略生效」按展开后的有效线路数判定：队列一格若是分组，
    // 贡献的是它的成员数而不是 1——否则"队列=[三分组]"会误报未生效。
    let effective_lanes: usize = candidates
        .iter()
        .map(|row| {
            if row.pool_strategy.is_some() {
                row.pool_members.len()
            } else if all_providers.contains_key(&row.provider_id) {
                1
            } else {
                // provider 已删除的失效队列项不算线路
                0
            }
        })
        .sum();

    let recent_requests = state
        .db
        .get_recent_request_logs(&app_type, 8)
        .unwrap_or_default()
        .into_iter()
        .map(|log| {
            let provider_name = all_providers
                .get(&log.provider_id)
                .map(|p| p.name.clone())
                .unwrap_or_else(|| log.provider_id.clone());
            RecentRequestView {
                provider_id: log.provider_id,
                provider_name,
                request_model: log.request_model,
                upstream_model: log.upstream_model,
                status_code: log.status_code,
                error_message: log.error_message,
                duration_ms: log.duration_ms,
                created_at: log.created_at,
                route_why: log.route_why,
                reasoning_effort: log.reasoning_effort,
            }
        })
        .collect();

    // U10：「当前」行取最近一次实发尝试（proxy_attempt_logs，失败也算）
    let latest_attempt =
        state
            .db
            .latest_attempt_status(&app_type)
            .map(|(provider_id, model, reasoning_effort)| LatestAttemptView {
                provider_id,
                model,
                reasoning_effort,
            });

    let auto_proxy_bypass_until = state
        .db
        .get_setting(crate::proxy::provider_router::ProviderRouter::AUTO_PROXY_BYPASS_KEY)
        .ok()
        .flatten()
        .and_then(|v| v.parse::<i64>().ok())
        .filter(|until| {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
            *until > now
        });

    Ok(RoutingView {
        strategy,
        failover_enabled,
        taken_over,
        failover_paused,
        enabled_lanes,
        strategy_active: failover_enabled && effective_lanes >= 2,
        candidates,
        recent_requests,
        latest_attempt,
        auto_proxy_bypass_until,
    })
}

/// 「恢复使用代理」：清冷却期与降级状态，重新检测系统代理并应用。
/// 用户显式配置了全局代理时不动（恢复按钮只针对自动检测降级）。
#[tauri::command]
pub async fn restore_auto_proxy(state: tauri::State<'_, AppState>) -> Result<(), String> {
    let _ = state.db.set_setting(
        crate::proxy::provider_router::ProviderRouter::AUTO_PROXY_BYPASS_KEY,
        "",
    );
    crate::proxy::http_client::clear_demote_state();

    if state.db.get_global_proxy_url().ok().flatten().is_some() {
        // 显式配置优先：应用它并标记非自动检测
        let url = state.db.get_global_proxy_url().ok().flatten();
        crate::proxy::http_client::set_proxy_auto_detected(false);
        crate::proxy::http_client::apply_proxy(url.as_deref())?;
        return Ok(());
    }

    let detected = crate::commands::env_doctor::detect_system_proxy();
    let own = format!(":{}", crate::proxy::http_client::get_proxy_port());
    let url = detected.filter(|u| !u.ends_with(&own));
    crate::proxy::http_client::set_proxy_auto_detected(url.is_some());
    crate::proxy::http_client::apply_proxy(url.as_deref())?;
    Ok(())
}

/// 获取指定应用的自动切换状态——R1 起返回派生值
/// （接管 && 未暂停 && 队列真实线路 ≥2），不再回读废弃列
#[tauri::command]
pub async fn get_auto_failover_enabled(
    state: tauri::State<'_, AppState>,
    app_type: String,
) -> Result<bool, String> {
    require_failover_app(&app_type)?;
    Ok(state.db.failover_active(&app_type))
}

/// R1：兼容旧调用的薄壳——
/// `enabled=true` 等价「接管入口」：一键接管 + 队列播种 + 切 P1 + 解除暂停；
/// `enabled=false` 等价「暂停自动切换」：暂停标志置位（不动接管、不清队列）。
#[tauri::command]
pub async fn set_auto_failover_enabled(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    app_type: String,
    enabled: bool,
) -> Result<(), String> {
    require_failover_app(&app_type)?;
    log::info!(
        "[Failover] set_auto_failover_enabled(R1语义): app_type='{app_type}', enabled={enabled}"
    );

    // codex：先把托管 ChatGPT 账号物化为线路 provider，让随后的
    // 播种/入队能看见它们
    if enabled && app_type == "codex" {
        let codex_state = app.state::<crate::commands::codex_oauth::CodexOAuthState>();
        if let Err(e) = sync_codex_account_lanes(&state.db, &codex_state.0, true).await {
            log::warn!("[Failover] codex account lane sync failed: {e}");
        }
    }

    let p1_provider_id = if enabled {
        state
            .proxy_service
            .enable_failover_for_app(&app_type)
            .await?
    } else {
        let mut config = state
            .db
            .get_proxy_config_for_app(&app_type)
            .await
            .map_err(|e| e.to_string())?;
        config.auto_failover_enabled = false;
        state
            .db
            .update_proxy_config_for_app(config)
            .await
            .map_err(|e| e.to_string())?;
        state
            .db
            .set_failover_paused(&app_type, true)
            .map_err(|e| e.to_string())?;
        String::new()
    };

    if enabled {
        // 发射 provider-switched 事件（让前端刷新当前供应商）
        let event_data = serde_json::json!({
            "appType": app_type,
            "providerId": p1_provider_id,
            "source": "failoverEnabled"
        });
        let _ = app.emit("provider-switched", event_data);
    }

    // 刷新托盘菜单，确保状态同步
    if let Ok(new_menu) = crate::tray::create_tray_menu(&app, &state) {
        if let Some(tray) = app.tray_by_id(crate::tray::TRAY_ID) {
            let _ = tray.set_menu(Some(new_menu));
        }
    }

    Ok(())
}

/// 「高级 → 暂停自动切换」：仅置暂停标志，不动接管、不清队列、不改写应用配置。
#[tauri::command]
pub async fn set_failover_paused(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    app_type: String,
    paused: bool,
) -> Result<(), String> {
    require_failover_app(&app_type)?;
    state
        .db
        .set_failover_paused(&app_type, paused)
        .map_err(|e| e.to_string())?;
    let _ = app.emit(
        "proxy-flags-changed",
        serde_json::json!({ "appType": app_type, "failoverPaused": paused }),
    );
    Ok(())
}

// ---------- 路由分组（RoutePool）：用户自圈线路组成的分组线路 ----------

/// 列出某应用端的全部路由分组（成员名已解析）
#[tauri::command]
pub async fn list_route_pools(
    state: tauri::State<'_, AppState>,
    app_type: String,
) -> Result<Vec<crate::services::route_pool::RoutePoolView>, String> {
    require_failover_app(&app_type)?;
    crate::services::route_pool::list_route_pools(&state.db, &app_type).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn create_route_pool(
    state: tauri::State<'_, AppState>,
    app_type: String,
    name: String,
) -> Result<crate::provider::Provider, String> {
    require_failover_app(&app_type)?;
    crate::services::route_pool::create_route_pool(&state.db, &app_type, &name)
        .map_err(|e| e.to_string())
}

/// 分组成员参数（§3.1 T0）：裸线路 id（旧格式）或
/// {"lane","model"?,"effort"?} 对象，两种形态前端可混传。
#[derive(Debug, serde::Deserialize)]
#[serde(untagged)]
pub enum PoolMemberArg {
    Lane(String),
    Spec {
        lane: String,
        #[serde(default)]
        model: Option<String>,
        #[serde(default)]
        effort: Option<String>,
    },
}

impl From<PoolMemberArg> for crate::services::route_pool::PoolMember {
    fn from(arg: PoolMemberArg) -> Self {
        match arg {
            PoolMemberArg::Lane(lane) => Self {
                lane,
                ..Default::default()
            },
            PoolMemberArg::Spec {
                lane,
                model,
                effort,
            } => Self {
                lane,
                model,
                effort,
            },
        }
    }
}

// Tauri 命令签名即是 IPC API——具名参数无法并入结构体不改前端协议
#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub async fn update_route_pool(
    state: tauri::State<'_, AppState>,
    app_type: String,
    pool_id: String,
    name: Option<String>,
    members: Option<Vec<PoolMemberArg>>,
    strategy: Option<String>,
    models: Option<Vec<String>>,
    rules: Option<Vec<crate::proxy::route_rules::RouteRule>>,
) -> Result<crate::provider::Provider, String> {
    require_failover_app(&app_type)?;
    let member_specs: Option<Vec<crate::services::route_pool::PoolMember>> =
        members.map(|list| list.into_iter().map(Into::into).collect());
    crate::services::route_pool::update_route_pool(
        &state.db,
        &app_type,
        &pool_id,
        name.as_deref(),
        member_specs.as_deref(),
        strategy.as_deref(),
        models.as_deref(),
        rules.as_deref(),
    )
    .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn delete_route_pool(
    state: tauri::State<'_, AppState>,
    app_type: String,
    pool_id: String,
) -> Result<(), String> {
    require_failover_app(&app_type)?;
    crate::services::route_pool::delete_route_pool(&state.db, &app_type, &pool_id)
        .map_err(|e| e.to_string())
}

// ============================================================================
// §3.5 T3：一键模板与自动成组
// ============================================================================

const AUTO_GROUPS_SETTING: &str = "route_auto_groups";

/// "自动创建路由组"开关（M2 默认开）：按应用存 settings 表。
fn auto_groups_enabled(db: &crate::database::Database, app_type: &str) -> bool {
    db.get_setting(&format!("{AUTO_GROUPS_SETTING}:{app_type}"))
        .ok()
        .flatten()
        .map(|v| v != "0")
        .unwrap_or(true)
}

/// 线路模型目录采集：中转站分组模型（失败降级为空——未登录/网络抖动
/// 不阻塞模板预览）+ modelCatalog 线路。
/// 返回 (catalogs, catalog_complete)：catalog_complete=false 表示中转站
/// 目录拉取失败且队列确有中继线路——自动组同步据此跳过 reconcile，
/// 残缺目录不得触发建/改/删（session_refresh_pending 期间曾整批误删）。
async fn lane_catalogs(
    state: &AppState,
    app_type: &str,
) -> Result<(Vec<crate::services::route_templates::LaneCatalog>, bool), String> {
    let relay_result = crate::relay::RelayService::models(state).await;
    let relay_ok = relay_result.is_ok();
    let relay_groups = relay_result.unwrap_or_else(|e| {
        log::warn!("[route-templates] 中转站模型目录不可用，降级为非中继线路: {e}");
        Vec::new()
    });
    let catalogs =
        crate::services::route_templates::collect_lane_catalogs(&state.db, app_type, &relay_groups)
            .map_err(|e| e.to_string())?;
    // 完整性只在队列含中转线路时才依赖拉取结果——纯非中继队列不受失败影响
    let uses_relay = catalogs
        .iter()
        .any(|c| crate::services::route_templates::relay_group_of(app_type, &c.lane_id).is_some());
    Ok((catalogs, relay_ok || !uses_relay))
}

/// §3.5 三张模板卡片：预览/成员/规则/置灰原因。
#[tauri::command]
pub async fn list_route_templates(
    state: tauri::State<'_, AppState>,
    app_type: String,
) -> Result<Vec<crate::services::route_templates::TemplateSpec>, String> {
    require_failover_app(&app_type)?;
    let (catalogs, _) = lane_catalogs(&state, &app_type).await?;
    Ok(crate::services::route_templates::build_templates(&catalogs))
}

/// 按模板一键成组：同名分组已存在则更新成员与规则（幂等）。
#[tauri::command]
pub async fn apply_route_template(
    state: tauri::State<'_, AppState>,
    app_type: String,
    kind: String,
) -> Result<crate::services::route_pool::RoutePoolView, String> {
    require_failover_app(&app_type)?;
    let (catalogs, _) = lane_catalogs(&state, &app_type).await?;
    let specs = crate::services::route_templates::build_templates(&catalogs);
    let spec = specs
        .into_iter()
        .find(|s| s.kind == kind)
        .ok_or_else(|| format!("未知模板: {kind}"))?;
    if let Some(reason) = &spec.disabled {
        return Err(reason.clone());
    }

    let all = state
        .db
        .get_all_providers(&app_type)
        .map_err(|e| e.to_string())?;
    let existing = all
        .values()
        .find(|p| p.is_route_pool() && p.name == spec.name)
        .map(|p| p.id.clone());
    let pool_id = match existing {
        Some(id) => id,
        None => {
            crate::services::route_pool::create_route_pool(&state.db, &app_type, &spec.name)
                .map_err(|e| e.to_string())?
                .id
        }
    };
    crate::services::route_pool::update_route_pool(
        &state.db,
        &app_type,
        &pool_id,
        None,
        Some(&spec.member_specs),
        Some("order"),
        None,
        Some(&spec.rules),
    )
    .map_err(|e| e.to_string())?;

    crate::services::route_pool::list_route_pools(&state.db, &app_type)
        .map_err(|e| e.to_string())?
        .into_iter()
        .find(|v| v.id == pool_id)
        .ok_or_else(|| "路由分组不存在".to_string())
}

/// §3.7.4 成员编辑器的模型下拉数据：队列线路各自可提供的模型 id
///（中转线路=其分组目录，其他线路=modelCatalog；编外线路返回空表）。
#[tauri::command]
pub async fn list_lane_models(
    state: tauri::State<'_, AppState>,
    app_type: String,
) -> Result<Vec<serde_json::Value>, String> {
    require_failover_app(&app_type)?;
    let (catalogs, _) = lane_catalogs(&state, &app_type).await?;
    Ok(catalogs
        .iter()
        .map(|c| {
            serde_json::json!({
                "id": c.lane_id,
                "name": c.lane_name,
                "models": c.models.iter().map(|m| m.id.clone()).collect::<Vec<_>>(),
            })
        })
        .collect())
}

/// §3.5 M2：同步自动组 rd/auto/<model>（路由页加载时调用）。
/// 开关关闭时清掉全部自动组并返回。
#[tauri::command]
pub async fn sync_auto_groups(
    state: tauri::State<'_, AppState>,
    app_type: String,
) -> Result<serde_json::Value, String> {
    require_failover_app(&app_type)?;
    if !auto_groups_enabled(&state.db, &app_type) {
        // 关闭：删掉仍是自动标记的分组
        let all = state
            .db
            .get_all_providers(&app_type)
            .map_err(|e| e.to_string())?;
        for pool in all.values().filter(|p| p.is_route_pool()) {
            if pool
                .settings_config
                .get(crate::services::route_templates::POOL_AUTO_KEY)
                .is_some()
            {
                crate::services::route_pool::delete_route_pool(&state.db, &app_type, &pool.id)
                    .map_err(|e| e.to_string())?;
            }
        }
        return Ok(serde_json::json!({"created": [], "updated": [], "removed": []}));
    }
    let (catalogs, catalog_complete) = lane_catalogs(&state, &app_type).await?;
    if !catalog_complete {
        log::warn!("[route-templates] 中转站目录不完整，跳过自动组同步（保留现状）");
    }
    let (created, updated, removed) = crate::services::route_templates::reconcile_auto_groups(
        &state.db,
        &app_type,
        &catalogs,
        catalog_complete,
    )
    .map_err(|e| e.to_string())?;
    if !catalog_complete {
        return Ok(serde_json::json!({
            "created": created,
            "updated": updated,
            "removed": removed,
            "catalogDegraded": true,
        }));
    }
    Ok(serde_json::json!({
        "created": created,
        "updated": updated,
        "removed": removed,
    }))
}

/// "自动创建路由组"开关读写（M2 默认开）。
#[tauri::command]
pub async fn get_auto_groups_enabled(
    state: tauri::State<'_, AppState>,
    app_type: String,
) -> Result<bool, String> {
    require_failover_app(&app_type)?;
    Ok(auto_groups_enabled(&state.db, &app_type))
}

#[tauri::command]
pub async fn set_auto_groups_enabled(
    state: tauri::State<'_, AppState>,
    app_type: String,
    enabled: bool,
) -> Result<(), String> {
    require_failover_app(&app_type)?;
    state
        .db
        .set_setting(
            &format!("{AUTO_GROUPS_SETTING}:{app_type}"),
            if enabled { "1" } else { "0" },
        )
        .map_err(|e| e.to_string())
}

/// 把中转站分组物化为该端线路并加入路由分组（幂等：已物化只同步；
/// 不切当前供应商、不写 live config）
#[tauri::command]
pub async fn add_relay_group_to_pool(
    state: tauri::State<'_, AppState>,
    app_type: String,
    pool_id: String,
    group: String,
) -> Result<crate::services::route_pool::RoutePoolView, String> {
    require_failover_app(&app_type)?;
    let app = crate::app_config::AppType::from_str(&app_type).map_err(|e| e.to_string())?;
    let lane_id = crate::relay::RelayService::ensure_group_lane(&state, &group, app)
        .await
        .map_err(|e| e.to_string())?;

    // 追加成员（幂等去重靠 sanitize_members 的顺序去重语义）
    let pool = state
        .db
        .get_provider_by_id(&pool_id, &app_type)
        .map_err(|e| e.to_string())?
        .filter(|p| p.is_route_pool())
        .ok_or_else(|| "路由分组不存在".to_string())?;
    let mut members = crate::services::route_pool::pool_members(&pool);
    if !members.iter().any(|m| m.lane == lane_id) {
        members.push(crate::services::route_pool::PoolMember {
            lane: lane_id,
            ..Default::default()
        });
    }
    crate::services::route_pool::update_route_pool(
        &state.db,
        &app_type,
        &pool_id,
        None,
        Some(&members),
        None,
        None,
        None,
    )
    .map_err(|e| e.to_string())?;

    crate::services::route_pool::list_route_pools(&state.db, &app_type)
        .map_err(|e| e.to_string())?
        .into_iter()
        .find(|v| v.id == pool_id)
        .ok_or_else(|| "路由分组不存在".to_string())
}
