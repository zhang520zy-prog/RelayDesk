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
pub async fn delete_external_credential(
    state: State<'_, AppState>,
    id: String,
) -> Result<(), String> {
    let items = load(&state)?;
    let kept: Vec<_> = items.into_iter().filter(|c| c.id != id).collect();
    save(&state, &kept)
}
