use std::str::FromStr;
use tauri::{Emitter, State};

use crate::app_config::AppType;
use crate::services::subscription::SubscriptionQuota;
use crate::store::AppState;

/// 查询官方订阅额度
///
/// 读取 CLI 工具已有的 OAuth 凭据并调用官方 API 获取使用额度。
/// `Ok`（成功或确定性失败）写入 `UsageCache`、通知托盘刷新并 emit
/// `usage-cache-updated`，让前端 React Query 与托盘共享同一份最新数据；失败
/// 快照写入后 `format_subscription_summary` 会通过 `success=false` 守卫返回
/// `None`，托盘 suffix 自然消失，避免长期滞留旧配额数字。
/// `Err`（瞬时传输失败）不写快照、不 emit：保留上一份托盘快照，与前端
/// react-query reject 保留上次 data 的语义一致（emit 失败快照会经
/// `useUsageCacheBridge` 盲写回 query 缓存，抹掉本该保留的旧值）。
#[tauri::command]
pub async fn get_subscription_quota(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    tool: String,
) -> Result<SubscriptionQuota, String> {
    let inner = crate::services::subscription::get_subscription_quota(&tool).await;
    if let Ok(snapshot) = &inner {
        if let Ok(app_type) = AppType::from_str(&tool) {
            let payload = serde_json::json!({
                "kind": "subscription",
                "appType": app_type.as_str(),
                "data": snapshot,
            });
            if let Err(e) = app.emit("usage-cache-updated", payload) {
                log::error!("emit usage-cache-updated (subscription) 失败: {e}");
            }
            state
                .usage_cache
                .put_subscription(app_type, snapshot.clone());
            crate::tray::schedule_tray_refresh(&app);
        }
    }
    inner
}

/// 列出登记的订阅账号（不含凭据）
#[tauri::command]
pub async fn list_subscription_accounts(
    state: State<'_, AppState>,
) -> Result<Vec<crate::database::SubscriptionAccount>, String> {
    state
        .db
        .list_subscription_accounts()
        .map_err(|e| e.to_string())
}

/// 登记订阅账号。`credential` 为 JSON：
/// {"access_token": "...", "refresh_token"?: "...", "account_id"?: "..."}
#[tauri::command]
pub async fn add_subscription_account(
    state: State<'_, AppState>,
    tool: String,
    label: String,
    credential: String,
) -> Result<String, String> {
    if !matches!(tool.as_str(), "claude" | "codex" | "gemini") {
        return Err(format!("unsupported tool: {tool}"));
    }
    if label.trim().is_empty() {
        return Err("label is required".to_string());
    }
    serde_json::from_str::<serde_json::Value>(&credential)
        .map_err(|e| format!("credential must be JSON: {e}"))?;
    state
        .db
        .add_subscription_account(&tool, label.trim(), &credential)
        .map_err(|e| e.to_string())
}

/// 删除订阅账号
#[tauri::command]
pub async fn remove_subscription_account(
    state: State<'_, AppState>,
    id: String,
) -> Result<(), String> {
    state
        .db
        .remove_subscription_account(&id)
        .map_err(|e| e.to_string())
}

/// 查询某个登记账号的额度（多账号面板用）
#[tauri::command]
pub async fn get_account_quota(
    state: State<'_, AppState>,
    id: String,
) -> Result<SubscriptionQuota, String> {
    let Some((tool, credential)) = state
        .db
        .get_subscription_account_credential(&id)
        .map_err(|e| e.to_string())?
    else {
        return Err("account not found or disabled".to_string());
    };
    crate::services::subscription::get_account_quota(&tool, &credential).await
}
