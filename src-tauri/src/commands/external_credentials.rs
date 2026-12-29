//! 外部接入凭据命令
//!
//! 通用凭据页除"在中转站新建 Key"外，还允许登记来自其它中转服务的
//! 已有 Key（Base URL + Key + 名称）。这些条目不经过本站 /api/token，
//! 仅本地保存用于展示与复制，存于 settings KV `external_credentials`。

use crate::store::AppState;
use serde::{Deserialize, Serialize};
use tauri::State;

const KEY: &str = "external_credentials";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExternalCredential {
    pub id: String,
    pub name: String,
    pub base_url: String,
    pub key: String,
    /// 以下字段仅作本机记录展示，无法在外部站点生效
    #[serde(default)]
    pub group: Option<String>,
    #[serde(default)]
    pub expired_time: Option<i64>,
    #[serde(default)]
    pub unlimited_quota: bool,
    #[serde(default)]
    pub remain_quota: Option<f64>,
    pub created_at: i64,
}

fn load(state: &AppState) -> Result<Vec<ExternalCredential>, String> {
    match state.db.get_setting(KEY).ok().flatten() {
        Some(raw) => serde_json::from_str(&raw).map_err(|e| e.to_string()),
        None => Ok(Vec::new()),
    }
}

fn save(state: &AppState, items: &[ExternalCredential]) -> Result<(), String> {
    let raw = serde_json::to_string(items).map_err(|e| e.to_string())?;
    state.db.set_setting(KEY, &raw).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn list_external_credentials(
    state: State<'_, AppState>,
) -> Result<Vec<ExternalCredential>, String> {
    load(&state)
}

#[tauri::command]
pub async fn add_external_credential(
    state: State<'_, AppState>,
    name: String,
    base_url: String,
    key: String,
    group: Option<String>,
    expired_time: Option<i64>,
    unlimited_quota: Option<bool>,
    remain_quota: Option<f64>,
) -> Result<ExternalCredential, String> {
    let name = name.trim().to_string();
    let base_url = base_url.trim().trim_end_matches('/').to_string();
    let key = key.trim().to_string();
    if name.is_empty() || base_url.is_empty() || key.is_empty() {
        return Err("name/base_url/key required".to_string());
    }
    let mut items = load(&state)?;
    let item = ExternalCredential {
        id: uuid::Uuid::new_v4().to_string(),
        name,
        base_url,
        key,
        group: group.and_then(|g| {
            let g = g.trim().to_string();
            if g.is_empty() {
                None
            } else {
                Some(g)
            }
        }),
        expired_time,
        unlimited_quota: unlimited_quota.unwrap_or(true),
        remain_quota,
        created_at: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or_default(),
    };
    items.push(item.clone());
    save(&state, &items)?;
    Ok(item)
}

#[tauri::command]
pub async fn update_external_credential(
    state: State<'_, AppState>,
    credential: ExternalCredential,
) -> Result<(), String> {
    let mut updated = credential;
    updated.name = updated.name.trim().to_string();
    updated.base_url = updated.base_url.trim().trim_end_matches('/').to_string();
    updated.key = updated.key.trim().to_string();
    if updated.name.is_empty() || updated.base_url.is_empty() || updated.key.is_empty() {
        return Err("name/base_url/key required".to_string());
    }
    let mut items = load(&state)?;
    match items.iter_mut().find(|c| c.id == updated.id) {
        Some(slot) => *slot = updated,
        None => return Err("not found".to_string()),
    }
    save(&state, &items)
}

#[tauri::command]
pub async fn delete_external_credential(
    state: State<'_, AppState>,
    id: String,
) -> Result<(), String> {
    let items = load(&state)?;
    let kept: Vec<_> = items.into_iter().filter(|c| c.id != id).collect();
    save(&state, &kept)
}
