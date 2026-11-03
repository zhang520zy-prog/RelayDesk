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

/// 队列为空时，把该应用全部可故障转移的供应商自动入队。
/// 顺序 = 供应商 sort_index（当前供应商提到首位）。返回实际入队的 provider id 序。
fn seed_queue_if_empty(
    db: &crate::database::Database,
    app_type: &str,
) -> Result<Vec<String>, String> {
    let all_providers = db.get_all_providers(app_type).map_err(|e| e.to_string())?;
    let queue_nonempty = db
        .get_failover_queue(app_type)
        .map_err(|e| e.to_string())?
        .iter()
        .any(|item| {
            all_providers
                .get(&item.provider_id)
                .is_some_and(|provider| {
                    crate::proxy::provider_router::provider_supports_failover(app_type, provider)
                })
        });
    if queue_nonempty {
        return Ok(Vec::new());
    }

    let app_enum = crate::app_config::AppType::from_str(app_type)
        .map_err(|e| format!("无效的应用类型: {e}"))?;
    let current_id = crate::settings::get_effective_current_provider(db, &app_enum)
        .map_err(|e| e.to_string())?;

    let mut providers: Vec<_> = all_providers
        .values()
        .filter(|provider| {
            crate::proxy::provider_router::provider_supports_failover(app_type, provider)
        })
        .collect();
    providers.sort_by_key(|p| (p.sort_index.unwrap_or(usize::MAX), p.id.clone()));
    let mut candidates: Vec<String> = providers.into_iter().map(|p| p.id.clone()).collect();

    if let Some(current) = &current_id {
        if let Some(pos) = candidates.iter().position(|id| id == current) {
            candidates.remove(pos);
            candidates.insert(0, current.clone());
        }
    }
    if candidates.is_empty() {
        return Err("该应用没有可加入故障转移的供应商，请先添加供应商".to_string());
    }

    for provider_id in &candidates {
        db.add_to_failover_queue(app_type, provider_id)
            .map_err(|e| e.to_string())?;
    }
    // add 不写 sort_index——显式按候选顺序落位，保证 P1=当前供应商
    db.reorder_failover_queue(app_type, &candidates)
        .map_err(|e| e.to_string())?;
    Ok(candidates)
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
    use super::{
        require_failover_app, require_failover_provider, seed_queue_if_empty,
        sync_codex_account_lanes,
    };
    use crate::database::Database;
    use crate::provider::{AuthBinding, AuthBindingSource, Provider, ProviderMeta};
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

/// 获取应用的路由策略（order/usage/sticky/rotate/weight/fast，默认 order）
#[tauri::command]
pub async fn get_routing_strategy(
    state: tauri::State<'_, AppState>,
    app_type: String,
) -> Result<String, String> {
    require_failover_app(&app_type)?;
    Ok(state
        .db
        .get_setting(&format!("routing_strategy:{app_type}"))
        .ok()
        .flatten()
        .unwrap_or_else(|| "order".to_string()))
}

/// 设置应用的路由策略：
/// order=队列顺序, usage=当天用量最少优先, sticky=会话钉住命中的供应商,
/// rotate=每请求轮转首选, weight=按 routing_weight:{id} 权重轮转, fast=近24h延迟最低优先
#[tauri::command]
pub async fn set_routing_strategy(
    state: tauri::State<'_, AppState>,
    app_type: String,
    strategy: String,
) -> Result<(), String> {
    require_failover_app(&app_type)?;
    if !matches!(
        strategy.as_str(),
        "order" | "usage" | "sticky" | "rotate" | "weight" | "fast"
    ) {
        return Err(format!("未知路由策略: {strategy}"));
    }
    state
        .db
        .set_setting(&format!("routing_strategy:{app_type}"), &strategy)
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

/// 获取应用的 429 沉底开关（默认 off）
#[tauri::command]
pub async fn get_routing_sink(
    state: tauri::State<'_, AppState>,
    app_type: String,
) -> Result<bool, String> {
    require_failover_app(&app_type)?;
    Ok(state
        .db
        .get_setting(&format!("routing_sink:{app_type}"))
        .ok()
        .flatten()
        .as_deref()
        == Some("on"))
}

/// 设置应用的 429 沉底开关：on=限流命中的 provider 沉到队尾一段时间
#[tauri::command]
pub async fn set_routing_sink(
    state: tauri::State<'_, AppState>,
    app_type: String,
    enabled: bool,
) -> Result<(), String> {
    require_failover_app(&app_type)?;
    state
        .db
        .set_setting(
            &format!("routing_sink:{app_type}"),
            if enabled { "on" } else { "off" },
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
        router.unrest_provider(&provider_id).await;
    }
    Ok(())
}

/// 当前仍在沉底期内的 provider id 列表
#[tauri::command]
pub async fn list_sunk_providers(state: tauri::State<'_, AppState>) -> Result<Vec<String>, String> {
    Ok(match state.proxy_service.provider_router().await {
        Some(router) => router.sunk_provider_ids().await,
        None => Vec::new(),
    })
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RoutingViewRow {
    pub provider_id: String,
    pub provider_name: String,
    /// closed / half_open / open；代理未运行时为 none
    pub circuit: String,
    pub sunk: bool,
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
    /// 该线路最后一次实际处理请求的时间戳（秒）；从未服务过为 None
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_used_at: Option<i64>,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RoutingView {
    pub strategy: String,
    pub sink_enabled: bool,
    pub failover_enabled: bool,
    /// 路由策略实际生效：故障转移开启且队列 ≥2 家
    pub strategy_active: bool,
    pub candidates: Vec<RoutingViewRow>,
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

    let failover_enabled = state
        .db
        .get_proxy_config_for_app(&app_type)
        .await
        .map(|c| c.auto_failover_enabled)
        .unwrap_or(false);

    // codex：读视图时补物化新登录账号的线路，新账号自动出现在候选里
    if failover_enabled && app_type == "codex" {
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
    let sink_enabled = state
        .db
        .get_setting(&format!("routing_sink:{app_type}"))
        .ok()
        .flatten()
        .as_deref()
        == Some("on");

    let current_id = crate::app_config::AppType::from_str(&app_type)
        .ok()
        .and_then(|app| {
            crate::settings::get_effective_current_provider(&state.db, &app)
                .ok()
                .flatten()
        })
        .or_else(|| state.db.get_current_provider(&app_type).ok().flatten());

    // 候选：故障转移开=队列顺序；关=仅当前 provider
    let rows: Vec<(String, String)> = if failover_enabled {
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
    let success: std::collections::HashMap<String, f32> = stats
        .iter()
        .filter(|s| s.request_count > 0)
        .map(|s| (s.provider_id.clone(), s.success_rate))
        .collect();

    let router = state.proxy_service.provider_router().await;
    let sunk: std::collections::HashSet<String> = match &router {
        Some(r) => r.sunk_provider_ids().await.into_iter().collect(),
        None => Default::default(),
    };

    // 分组行的成员名解析需要整表
    let all_providers = state.db.get_all_providers(&app_type).unwrap_or_default();

    let mut candidates = Vec::with_capacity(rows.len());
    for (pid, name) in rows {
        let (pool_members, pool_models, pool_strategy) = match all_providers.get(&pid) {
            Some(p) if p.is_route_pool() => (
                crate::services::route_pool::pool_member_ids(p)
                    .into_iter()
                    .filter_map(|mid| {
                        all_providers.get(&mid).map(|m| {
                            crate::services::route_pool::RoutePoolMemberView {
                                id: m.id.clone(),
                                name: m.name.clone(),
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
            sunk: sunk.contains(&pid),
            today_requests: counts.get(&pid).copied().unwrap_or(0),
            avg_latency_ms: latency.get(&pid).copied(),
            success_rate: success.get(&pid).copied(),
            weight,
            provider_id: pid.clone(),
            provider_name: name,
            pool_members,
            pool_models,
            pool_strategy,
            last_used_at: last_used.get(&pid).copied(),
        });
    }

    Ok(RoutingView {
        strategy,
        sink_enabled,
        failover_enabled,
        strategy_active: failover_enabled && candidates.len() >= 2,
        candidates,
    })
}

/// 获取指定应用的自动故障转移开关状态（从 proxy_config 表读取）
#[tauri::command]
pub async fn get_auto_failover_enabled(
    state: tauri::State<'_, AppState>,
    app_type: String,
) -> Result<bool, String> {
    require_failover_app(&app_type)?;
    state
        .db
        .get_proxy_config_for_app(&app_type)
        .await
        .map(|config| config.auto_failover_enabled)
        .map_err(|e| e.to_string())
}

/// 设置指定应用的自动故障转移开关状态（写入 proxy_config 表）
///
/// 注意：关闭故障转移时不会清除队列，队列内容会保留供下次开启时使用
#[tauri::command]
pub async fn set_auto_failover_enabled(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    app_type: String,
    enabled: bool,
) -> Result<(), String> {
    require_failover_app(&app_type)?;
    log::info!(
        "[Failover] Setting auto_failover_enabled: app_type='{app_type}', enabled={enabled}"
    );

    // 读取当前配置
    let mut config = state
        .db
        .get_proxy_config_for_app(&app_type)
        .await
        .map_err(|e| e.to_string())?;

    if enabled && !config.enabled {
        return Err("需要先启用该应用的代理接管，再开启故障转移".to_string());
    }

    // codex：先把托管 ChatGPT 账号物化为线路 provider，让随后的
    // 播种/入队能看见它们
    if enabled && app_type == "codex" {
        let codex_state = app.state::<crate::commands::codex_oauth::CodexOAuthState>();
        if let Err(e) = sync_codex_account_lanes(&state.db, &codex_state.0, true).await {
            log::warn!("[Failover] codex account lane sync failed: {e}");
        }
    }

    // 队列为空时把全部可转移供应商自动入队（当前供应商排首位），
    // 避免"必须先手动加队列才能开启"的死锁
    let mut auto_added_provider_ids: Vec<String> = Vec::new();
    let p1_provider_id = if enabled {
        let all_providers = state
            .db
            .get_all_providers(&app_type)
            .map_err(|e| e.to_string())?;
        let mut queue = state
            .db
            .get_failover_queue(&app_type)
            .map_err(|e| e.to_string())?
            .into_iter()
            .filter(|item| {
                all_providers
                    .get(&item.provider_id)
                    .is_some_and(|provider| {
                        crate::proxy::provider_router::provider_supports_failover(
                            &app_type, provider,
                        )
                    })
            })
            .collect::<Vec<_>>();

        if queue.is_empty() {
            auto_added_provider_ids = seed_queue_if_empty(&state.db, &app_type)?;

            queue = state
                .db
                .get_failover_queue(&app_type)
                .map_err(|e| e.to_string())?
                .into_iter()
                .filter(|item| {
                    all_providers
                        .get(&item.provider_id)
                        .is_some_and(|provider| {
                            crate::proxy::provider_router::provider_supports_failover(
                                &app_type, provider,
                            )
                        })
                })
                .collect();
        }

        queue
            .first()
            .map(|item| item.provider_id.clone())
            .ok_or_else(|| "故障转移队列为空，无法开启故障转移".to_string())?
    } else {
        String::new()
    };

    // 开启前先切到 P1。只有切换成功后才写入 auto_failover_enabled=true，
    // 避免 P1 不可切换（例如 official provider）时留下“开关已开但目标未切”的脏状态。
    if enabled {
        if let Err(e) = state
            .proxy_service
            .switch_proxy_target(&app_type, &p1_provider_id)
            .await
        {
            for provider_id in &auto_added_provider_ids {
                let _ = state.db.remove_from_failover_queue(&app_type, provider_id);
            }
            return Err(e);
        }
    }

    // 更新 auto_failover_enabled 字段
    config.auto_failover_enabled = enabled;

    // 写回数据库
    state
        .db
        .update_proxy_config_for_app(config)
        .await
        .map_err(|e| e.to_string())?;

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

#[tauri::command]
pub async fn update_route_pool(
    state: tauri::State<'_, AppState>,
    app_type: String,
    pool_id: String,
    name: Option<String>,
    member_ids: Option<Vec<String>>,
    strategy: Option<String>,
    models: Option<Vec<String>>,
) -> Result<crate::provider::Provider, String> {
    require_failover_app(&app_type)?;
    crate::services::route_pool::update_route_pool(
        &state.db,
        &app_type,
        &pool_id,
        name.as_deref(),
        member_ids.as_deref(),
        strategy.as_deref(),
        models.as_deref(),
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
    let mut member_ids = crate::services::route_pool::pool_member_ids(&pool);
    if !member_ids.iter().any(|id| id == &lane_id) {
        member_ids.push(lane_id);
    }
    crate::services::route_pool::update_route_pool(
        &state.db,
        &app_type,
        &pool_id,
        None,
        Some(&member_ids),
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
