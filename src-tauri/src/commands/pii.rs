//! PII 脱敏模式命令
//!
//! 全局开关存于 settings KV `pii_mode`: off(默认)|mask|warn|block。

use crate::proxy::pii_mask::PiiMode;
use crate::store::AppState;
use serde::Serialize;
use tauri::State;

const KEY: &str = "pii_mode";

#[tauri::command]
pub async fn get_pii_mode(state: State<'_, AppState>) -> Result<String, String> {
    let v = state
        .db
        .get_setting(KEY)
        .ok()
        .flatten()
        .unwrap_or_else(|| "off".to_string());
    Ok(v)
}

#[tauri::command]
pub async fn set_pii_mode(state: State<'_, AppState>, mode: String) -> Result<(), String> {
    let normalized = PiiMode::from_setting(Some(mode.as_str()));
    state
        .db
        .set_setting(KEY, normalized.as_str())
        .map_err(|e| e.to_string())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PiiStats {
    pub mode: String,
    pub total_masked: u64,
}

#[tauri::command]
pub async fn get_pii_stats(state: State<'_, AppState>) -> Result<PiiStats, String> {
    let mode = state
        .db
        .get_setting(KEY)
        .ok()
        .flatten()
        .unwrap_or_else(|| "off".to_string());
    Ok(PiiStats {
        mode,
        total_masked: crate::proxy::pii_mask::total_hits(),
    })
}
