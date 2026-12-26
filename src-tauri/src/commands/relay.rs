//! 中转站（new-api）相关 Tauri 命令。

use tauri::{AppHandle, Emitter, State};
use tauri_plugin_opener::OpenerExt;

use crate::error::AppError;
use crate::relay::{
    restart::{self, RelayRestartCapability, RelayRestartProgress, RelayRestartResult},
    tool_registry::{self, DesktopToolDefinition, ToolRegistry},
    RelayAccountInfo, RelayApplyApps, RelayApplyProgress, RelayApplyResult, RelayCreatedToken,
    RelayGroup, RelayGroupHealth, RelayGroupModels, RelayService, RelayToken, RelayTopupInfo,
    RelayTopupOrder, RelayTopupQuote, RelayUsageModels, RelayUsageQuery,
};
use crate::store::AppState;

/// 登录中转站（用户名/邮箱 + 密码）→ 自动换取长效系统访问令牌并落库
#[tauri::command]
pub async fn relay_login(
    state: State<'_, AppState>,
    base_url: String,
    username: String,
    password: String,
    remember: Option<bool>,
) -> Result<RelayAccountInfo, String> {
    RelayService::login(
        state.inner(),
        &base_url,
        &username,
        &password,
        remember.unwrap_or(false),
    )
    .await
    .map_err(|e| safe_relay_error(&e, true))
}

/// 访问令牌登录：站点"访问令牌"页签发的长效凭据（站点禁用
/// /api/user/token 或频繁轮换 session 时唯一的免登路径）。
#[tauri::command]
pub async fn relay_login_token(
    state: State<'_, AppState>,
    base_url: String,
    access_token: String,
    remember: Option<bool>,
) -> Result<RelayAccountInfo, String> {
    RelayService::login_with_token(
        state.inner(),
        &base_url,
        &access_token,
        remember.unwrap_or(false),
    )
    .await
    .map_err(|e| safe_relay_error(&e, true))
}

/// 返回当前进程会话；记住的账号必须由用户选择后显式恢复。
#[tauri::command]
pub async fn relay_get_account(
    state: State<'_, AppState>,
) -> Result<Option<RelayAccountInfo>, String> {
    RelayService::restore(state.inner())
        .await
        .map_err(|e| safe_relay_error(&e, false))
}

#[tauri::command]
pub fn relay_list_saved_logins(
    state: State<'_, AppState>,
) -> Result<Vec<crate::relay::credentials::SavedLoginInfo>, String> {
    RelayService::saved_logins(state.inner()).map_err(|e| safe_relay_error(&e, false))
}

#[tauri::command]
pub async fn relay_login_saved(
    state: State<'_, AppState>,
    saved_id: String,
) -> Result<Option<RelayAccountInfo>, String> {
    RelayService::restore_saved(state.inner(), &saved_id)
        .await
        .map_err(|e| safe_relay_error(&e, false))
}

#[tauri::command]
pub fn relay_forget_login(
    state: State<'_, AppState>,
    saved_id: Option<String>,
) -> Result<(), String> {
    RelayService::forget_login(state.inner(), saved_id.as_deref())
        .map_err(|e| safe_relay_error(&e, false))
}

/// 联网刷新额度/账号信息
#[tauri::command]
pub async fn relay_refresh_account(state: State<'_, AppState>) -> Result<RelayAccountInfo, String> {
    RelayService::refresh_account(state.inner())
        .await
        .map_err(|e| safe_relay_error(&e, false))
}

#[tauri::command]
pub async fn relay_get_topup_info(state: State<'_, AppState>) -> Result<RelayTopupInfo, String> {
    RelayService::topup_info(state.inner())
        .await
        .map_err(|e| safe_relay_error(&e, false))
}

fn official_topup_url(base_url: &str) -> Result<String, String> {
    let base = url::Url::parse(base_url.trim_end_matches('/'))
        .map_err(|_| "relay.invalid_url".to_string())?;
    if base.scheme() != "https"
        || base.host_str().is_none()
        || !base.username().is_empty()
        || base.password().is_some()
    {
        return Err("relay.invalid_url".to_string());
    }
    let route = if base.host_str() == Some("yjapi.manqiaotechnology.com") {
        "/958c19c404a5/wallet"
    } else {
        "/wallet"
    };
    base.join(route)
        .map(|url| url.to_string())
        .map_err(|_| "relay.invalid_url".to_string())
}

/// Open the relay's own wallet page. Renderer code cannot supply an arbitrary
/// URL; HTTPS and the currently logged-in relay host are enforced here.
#[tauri::command]
pub async fn relay_open_official_topup(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<bool, String> {
    let account = RelayService::account(state.inner())
        .map_err(|e| safe_relay_error(&e, false))?
        .ok_or_else(|| "relay.not_logged_in".to_string())?;
    let url = official_topup_url(&account.base_url)?;
    app.opener()
        .open_url(&url, None::<String>)
        .map_err(|_| "relay.topup_open_failed".to_string())?;
    Ok(true)
}

#[tauri::command]
pub async fn relay_calculate_topup_amount(
    state: State<'_, AppState>,
    method: String,
    amount: f64,
) -> Result<RelayTopupQuote, String> {
    if !amount.is_finite() || amount <= 0.0 {
        return Err("relay.invalid_amount".to_string());
    }
    RelayService::topup_quote(state.inner(), &method, amount)
        .await
        .map_err(|e| safe_relay_error(&e, false))
}

#[tauri::command]
pub async fn relay_create_topup_payment(
    app: AppHandle,
    state: State<'_, AppState>,
    method: String,
    amount: f64,
    client_request_id: String,
) -> Result<RelayTopupOrder, String> {
    if !amount.is_finite() || amount <= 0.0 || client_request_id.trim().is_empty() {
        return Err("relay.invalid_amount".to_string());
    }
    let mut order =
        RelayService::create_topup_payment(state.inner(), &method, amount, &client_request_id)
            .await
            .map_err(|e| safe_relay_error(&e, false))?;
    let url = order.checkout_url.take().ok_or("relay.checkout_invalid")?;
    use tauri_plugin_opener::OpenerExt;
    app.opener()
        .open_url(url, None::<&str>)
        .map_err(|_| "relay.checkout_open_failed".to_string())?;
    Ok(order)
}

/// 兑换码兑换额度：与站点网页端"兑换额度"同源（new-api `/api/user/topup {key}`）。
/// 返回兑换到账的配额值（站点未返回时为 null）。
#[tauri::command]
pub async fn relay_redeem_code(
    state: State<'_, AppState>,
    key: String,
) -> Result<Option<f64>, String> {
    RelayService::redeem_code(state.inner(), &key)
        .await
        .map_err(|e| safe_relay_error(&e, false))
}

/// 与站点网页端"充值记录"同源：到账日志 + 未完结支付订单。
#[tauri::command]
pub async fn relay_list_recharge_history(
    state: State<'_, AppState>,
    page: Option<u32>,
    page_size: Option<u32>,
) -> Result<crate::relay::RelayRechargeHistory, String> {
    RelayService::recharge_history(
        state.inner(),
        page.unwrap_or(1).max(1),
        page_size.unwrap_or(20).clamp(1, 100),
    )
    .await
    .map_err(|e| safe_relay_error(&e, false))
}

#[tauri::command]
pub async fn relay_get_usage_models(
    state: State<'_, AppState>,
    query: RelayUsageQuery,
) -> Result<RelayUsageModels, String> {
    RelayService::usage_models(state.inner(), query)
        .await
        .map_err(|e| safe_relay_error(&e, false))
}

/// 退出当前会话并清除重启资格票据；已记住账号由 relay_forget_login 单独删除。
#[tauri::command]
pub fn relay_logout(state: State<'_, AppState>) -> Result<bool, String> {
    restart::clear_restart_tickets();
    RelayService::logout(state.inner())
        .map(|_| true)
        .map_err(|e| safe_relay_error(&e, false))
}

/// 用户可用分组（含倍率）
#[tauri::command]
pub async fn relay_list_groups(state: State<'_, AppState>) -> Result<Vec<RelayGroup>, String> {
    let groups = RelayService::groups(state.inner())
        .await
        .map_err(|e| safe_relay_error(&e, false))?;
    // §8.1 分组倍率落 settings，供 smart 选路离线使用
    crate::proxy::route_signals::RouteSignals::persist_group_ratios(&state.db, &groups);
    Ok(groups)
}

/// 按分组聚合的可用模型（含倍率/能力标签）
#[tauri::command]
pub async fn relay_list_models(
    state: State<'_, AppState>,
) -> Result<Vec<RelayGroupModels>, String> {
    RelayService::models(state.inner())
        .await
        .map_err(|e| safe_relay_error(&e, false))
}

/// 分组线路健康检查：浅测目录拉取；deep=true 再逐模型真实探测。
#[tauri::command]
pub async fn relay_check_group_health(
    state: State<'_, AppState>,
    group: String,
    deep: Option<bool>,
) -> Result<RelayGroupHealth, String> {
    RelayService::check_group_health(state.inner(), &group, deep.unwrap_or(false))
        .await
        .map_err(|e| safe_relay_error(&e, false))
}

/// 全部已有分组令牌的线路批量浅测（模型中心加载/刷新时跑）。
#[tauri::command]
pub async fn relay_check_groups_health(
    state: State<'_, AppState>,
) -> Result<Vec<RelayGroupHealth>, String> {
    let state = state.inner();
    // 覆盖所有目录分组（含从未建 key 的）——无 key 分组返回 noToken，
    // UI 才能如实显示"这条用不了"，而不是整行无状态让用户猜。
    let account = state.relay_session.read().ok().and_then(|s| s.clone());
    let mut groups = account
        .as_ref()
        .map(|account| {
            account
                .group_tokens
                .iter()
                .filter(|(_, t)| !t.key.is_empty())
                .map(|(g, _)| g.clone())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    {
        let mut seen: std::collections::HashSet<String> = groups.iter().cloned().collect();
        for g in crate::services::route_templates::cached_relay_groups(&state.db) {
            if seen.insert(g.group.clone()) {
                groups.push(g.group);
            }
        }
    }
    let mut set = tokio::task::JoinSet::new();
    for group in groups {
        let state = state.clone();
        set.spawn(async move {
            RelayService::check_group_health(&state, &group, false)
                .await
                .unwrap_or_else(|e| {
                    let detail = e.to_string();
                    RelayGroupHealth {
                        reason: Some(crate::relay::classify_unreachable(&detail)),
                        group,
                        status: "unreachable".into(),
                        detail: Some(detail),
                        model_count: None,
                        probes: None,
                        probed_at: None,
                    }
                })
        });
    }
    let mut out = Vec::new();
    while let Some(joined) = set.join_next().await {
        if let Ok(health) = joined {
            out.push(health);
        }
    }
    // 深测结果比浅测更可信——把 settings 表持久化的逐模型实测 merge 回来，
    // 页面重挂/浅测刷新/进程重启都不会把实测出的死模型洗回"凭证正常"。
    if let Some(account) = account.as_ref() {
        let owner = account.account_key();
        for h in &mut out {
            let key = format!("relay_health.{owner}.{}", h.group);
            let stored: Option<RelayGroupHealth> = state
                .db
                .get_setting(&key)
                .ok()
                .flatten()
                .and_then(|json| serde_json::from_str(&json).ok());
            let Some(stored) = stored else { continue };
            let Some(probes) = stored.probes.as_ref().filter(|p| !p.is_empty()) else {
                continue;
            };
            h.probes = Some(probes.clone());
            h.probed_at = stored.probed_at;
            // 深测结果覆盖浅测状态的两个方向：noToken→ok（无 key 分组实测
            // 全过——临时令牌已端到端验证可用，徽标不该停在"未实测"）；
            // ok/noToken→modelsDead/partial（实测出的死模型不被浅测洗白）。
            let upgrade = matches!(
                (h.status.as_str(), stored.status.as_str()),
                ("ok" | "noToken", "modelsDead" | "partial") | ("noToken", "ok")
            );
            if upgrade {
                h.status = stored.status.clone();
                h.detail = stored.detail.clone();
            }
        }
    }
    out.sort_by(|a, b| a.group.cmp(&b.group));
    Ok(out)
}

/// 一键应用：为分组确保专用令牌 → 下发到指定/全部启用应用并生效
#[tauri::command]
pub async fn relay_apply_model(
    app: AppHandle,
    state: State<'_, AppState>,
    group: String,
    model: String,
    request_id: Option<String>,
    target_apps: Option<Vec<String>>,
    claude_surface: Option<String>,
) -> Result<Vec<RelayApplyResult>, String> {
    let request_id = request_id.unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    let ticket_operation = request_id.clone();
    let requested_targets = target_apps.clone();
    let outcome = RelayService::apply_model(
        state.inner(),
        &group,
        &model,
        target_apps.as_deref(),
        claude_surface.as_deref(),
        move |stage, target| {
            let _ = app.emit(
                "relay-apply-progress",
                RelayApplyProgress {
                    request_id: request_id.clone(),
                    stage: stage.to_string(),
                    app: target.map(str::to_string),
                },
            );
        },
    )
    .await
    .map_err(|e| safe_relay_error(&e, false));
    // 重启资格与本次真实结果绑定：成功目标签发短期票据；
    // 失败目标立即吊销既有资格（重试失败不得沿用旧成功）。
    match &outcome {
        Ok(results) => {
            for result in results {
                if result.ok {
                    restart::issue_restart_ticket(&ticket_operation, &result.app);
                } else {
                    restart::revoke_restart_tickets(&result.app);
                }
            }
        }
        Err(_) => {
            if let Some(targets) = requested_targets {
                for app in targets {
                    restart::revoke_restart_tickets(&app);
                }
            }
        }
    }
    outcome
}

/// 目标工具的本机安装情况
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RelayTargetInstall {
    app: String,
    cli_path: Option<String>,
    desktop_app: Option<String>,
    desktop_name: Option<String>,
    desktop_reads_cli_config: Option<bool>,
    /// 桌面端自身账号门控（如 Claude.app 需 Anthropic 登录才进主界面）——
    /// 前端据此前置提示"无账号请走 CLI"，避免"装了却不能用"的落差。
    desktop_requires_login: Option<bool>,
    /// 全部桌面候选的显示名（含未安装的），前端据此决定是否渲染桌面端行
    desktop_candidates: Vec<String>,
    /// 桌面端官方下载页；None 表示该工具不提供桌面端入口
    desktop_url: Option<String>,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RelayToolInstallPlan {
    app: String,
    source: String,
    command: String,
    docs_url: String,
}

/// 环境页可部署/可检测的工具：前 4 个是可写入中转站配置的 apply 目标，
/// devin 只可检测+安装（配置由其自身账号体系管理，不接中转站）。
const RELAY_TARGET_APPS: [&str; 5] = ["claude", "codex", "gemini", "grok", "devin"];

#[tauri::command]
pub async fn relay_detect_target_installations(
    state: State<'_, AppState>,
) -> Result<Vec<RelayTargetInstall>, String> {
    let registry = tool_registry::refresh_registry_if_due(state.inner()).await;
    let installs = tauri::async_runtime::spawn_blocking(move || {
        RELAY_TARGET_APPS
            .iter()
            .map(|app| {
                let desktop = find_desktop_app(app, &registry);
                let definition = registry.tools.get(*app);
                RelayTargetInstall {
                    app: app.to_string(),
                    cli_path: crate::commands::locate_tool_executable(app)
                        .map(|p| p.to_string_lossy().to_string()),
                    desktop_app: desktop
                        .as_ref()
                        .map(|(path, _)| path.to_string_lossy().to_string()),
                    desktop_name: desktop
                        .as_ref()
                        .map(|(_, definition)| definition.display_name.clone()),
                    desktop_reads_cli_config: desktop
                        .as_ref()
                        .map(|(_, definition)| definition.reads_cli_config),
                    desktop_requires_login: desktop
                        .as_ref()
                        .map(|(_, definition)| definition.requires_login),
                    // 有官方下载页或已检测到桌面端时才暴露候选，避免渲染无关行
                    desktop_candidates: definition
                        .filter(|d| d.desktop_url.is_some() || desktop.is_some())
                        .map(|d| {
                            d.desktop_apps
                                .iter()
                                .map(|desktop| desktop.display_name.clone())
                                .collect()
                        })
                        .unwrap_or_default(),
                    desktop_url: definition.and_then(|d| d.desktop_url.clone()),
                }
            })
            .collect::<Vec<_>>()
    })
    .await
    .map_err(|e| format!("relay.detect_failed: {e}"))?;
    Ok(installs)
}

/// 打开目标工具桌面端的官方下载页。URL 只来自工具注册表，renderer 不能传任意地址。
#[tauri::command]
pub async fn relay_open_desktop_download(
    state: State<'_, AppState>,
    handle: AppHandle,
    app: String,
) -> Result<(), String> {
    if !RELAY_TARGET_APPS.contains(&app.as_str()) {
        return Err("relay.invalid_target".to_string());
    }
    let registry = tool_registry::cached_registry(state.inner());
    let url = registry
        .tools
        .get(&app)
        .and_then(|definition| definition.desktop_url.as_deref())
        .ok_or("relay.no_desktop".to_string())?;
    tauri_plugin_opener::OpenerExt::opener(&handle)
        .open_url(url, None::<&str>)
        .map_err(|_| "relay.open_failed".to_string())
}

#[tauri::command]
pub async fn relay_get_tool_install_plan(
    state: State<'_, AppState>,
    app: String,
) -> Result<RelayToolInstallPlan, String> {
    if !RELAY_TARGET_APPS.contains(&app.as_str()) {
        return Err("relay.invalid_target".to_string());
    }
    let registry = tool_registry::refresh_registry_if_due(state.inner()).await;
    let definition = registry
        .tools
        .get(&app)
        .ok_or("relay.invalid_target".to_string())?;
    let command = crate::commands::tool_install_command_preview(&app)
        .ok_or("relay.install_unsupported".to_string())?;
    Ok(RelayToolInstallPlan {
        app,
        source: definition.installer_source.clone(),
        command,
        docs_url: definition.docs_url.clone(),
    })
}

/// 应用成功后拉起目标工具：desktop = 打开桌面 App，cli = 在终端窗口中运行 CLI
#[tauri::command]
pub async fn relay_launch_target(
    state: State<'_, AppState>,
    app: String,
    mode: String,
) -> Result<(), String> {
    if !RELAY_TARGET_APPS.contains(&app.as_str()) {
        return Err("relay.invalid_target".to_string());
    }
    let registry = tool_registry::cached_registry(state.inner());
    tauri::async_runtime::spawn_blocking(move || match mode.as_str() {
        "desktop" => launch_desktop_app(&app, &registry),
        "cli" => launch_target_cli(&app),
        _ => Err("relay.invalid_target".to_string()),
    })
    .await
    .map_err(|e| format!("relay.launch_failed: {e}"))?
}

/// 各目标工具的真实重启能力（本地检测；不受 renderer 参数影响）
#[tauri::command]
pub async fn relay_get_restart_capabilities(
    state: State<'_, AppState>,
) -> Result<Vec<RelayRestartCapability>, String> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let registry = tool_registry::cached_registry(&state);
        let ops = restart::platform_ops();
        restart::capabilities_with(&registry, ops.as_ref())
    })
    .await
    .map_err(|e| format!("relay.detect_failed: {e}"))
}

/// 重启确切实例：检测身份 → 校验重启票据 → 请求正常退出 → 等待退出 → 重新启动同一目标。
///
/// renderer 只回传 `app`、后端签发的 `targetId` 与本次 `operationId`；
/// 路径/PID/bundle id 一律由后端从本地受信任 allowlist 重新解析。
#[tauri::command]
pub async fn relay_restart_target(
    handle: AppHandle,
    state: State<'_, AppState>,
    app: String,
    target_id: String,
    operation_id: String,
) -> Result<RelayRestartResult, String> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let registry = tool_registry::cached_registry(&state);
        let ops = restart::platform_ops();
        let emit_handle = handle.clone();
        let emit_operation = operation_id.clone();
        let emit_target = app.clone();
        let emit = move |stage: &str| {
            let _ = emit_handle.emit(
                restart::RESTART_PROGRESS_EVENT,
                RelayRestartProgress {
                    operation_id: emit_operation.clone(),
                    app: emit_target.clone(),
                    stage: stage.to_string(),
                },
            );
        };
        restart::run_restart(
            &registry,
            ops.as_ref(),
            restart::RestartTiming::default(),
            &app,
            &target_id,
            &operation_id,
            &emit,
        )
    })
    .await
    .map_err(|e| format!("relay.restart_failed: {e}"))?
}

#[cfg(target_os = "macos")]
fn find_desktop_app(
    app: &str,
    registry: &ToolRegistry,
) -> Option<(std::path::PathBuf, DesktopToolDefinition)> {
    let home = dirs::home_dir()?;
    let definition = registry.tools.get(app)?;
    for desktop in &definition.desktop_apps {
        for base in [
            std::path::PathBuf::from("/Applications"),
            home.join("Applications"),
        ] {
            let candidate = base.join(&desktop.app_name);
            if !candidate.is_dir() {
                continue;
            }
            // 目录名命中只是线索：声明了 bundle id 的桌面端必须核验
            // CFBundleIdentifier，同名第三方壳不算已安装、更不能被拉起。
            if let Some(expected) = &desktop.bundle_id {
                let actual =
                    crate::relay::restart::read_info_plist_string(&candidate, "CFBundleIdentifier");
                if actual.as_deref() != Some(expected.as_str()) {
                    log::warn!(
                        "[Desktop] {app}: {} 目录命中但 bundle id 不符（{:?} ≠ {expected}），跳过",
                        candidate.display(),
                        actual
                    );
                    continue;
                }
            }
            return Some((candidate, desktop.clone()));
        }
    }
    None
}

/// Windows 桌面端探测：依次尝试常见安装目录 → 卸载注册表 DisplayName 子串 →
/// MSIX/Store 包（Get-AppxPackage）。任一命中即返回；启动阶段会优先把
/// MSIX 路径解析成 shell:AppsFolder AppId，经典安装版再解析真实 exe。
#[cfg(target_os = "windows")]
fn find_desktop_app(
    app: &str,
    registry: &ToolRegistry,
) -> Option<(std::path::PathBuf, DesktopToolDefinition)> {
    let definition = registry.tools.get(app)?;
    for desktop in &definition.desktop_apps {
        for name in &desktop.windows_names {
            if let Some(path) = find_windows_desktop_dir(name)
                .or_else(|| find_windows_uninstall_entry(name))
                .or_else(|| find_windows_msix_package(name))
            {
                return Some((path, desktop.clone()));
            }
        }
    }
    None
}

/// %LOCALAPPDATA%\Programs\<name>、%LOCALAPPDATA%\<name>、Program Files 下的目录。
#[cfg(target_os = "windows")]
fn find_windows_desktop_dir(name: &str) -> Option<std::path::PathBuf> {
    let mut bases: Vec<std::path::PathBuf> = Vec::new();
    if let Some(local) = dirs::data_local_dir() {
        bases.push(local.join("Programs"));
        bases.push(local);
    }
    for var in ["ProgramFiles", "ProgramFiles(x86)"] {
        if let Ok(dir) = std::env::var(var) {
            bases.push(std::path::PathBuf::from(dir));
        }
    }
    bases
        .into_iter()
        .map(|base| base.join(name))
        .find(|candidate| candidate.is_dir())
}

/// 卸载注册表扫描：HKCU/HKLM 的 Uninstall 子键里 DisplayName 含 name 即视为已装。
/// 命中时优先返回 InstallLocation，其次 DisplayIcon（可能是 exe 路径）。
#[cfg(target_os = "windows")]
fn windows_uninstall_entry_is_cli(display: &str) -> bool {
    let lower = display.to_ascii_lowercase();
    [
        "claude code",
        "claudecode",
        "openai codex",
        "codex cli",
        "gemini cli",
        "grok build",
    ]
    .iter()
    .any(|marker| lower.contains(marker))
}

#[cfg(target_os = "windows")]
fn find_windows_uninstall_entry(name: &str) -> Option<std::path::PathBuf> {
    use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
    let needle = name.to_ascii_lowercase();
    for (hive, subkey) in [
        (
            HKEY_CURRENT_USER,
            r"Software\Microsoft\Windows\CurrentVersion\Uninstall",
        ),
        (
            HKEY_LOCAL_MACHINE,
            r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall",
        ),
        (
            HKEY_LOCAL_MACHINE,
            r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall",
        ),
    ] {
        let Ok(uninstall) = winreg::RegKey::predef(hive).open_subkey(subkey) else {
            continue;
        };
        for entry in uninstall.enum_keys().flatten() {
            let Ok(key) = uninstall.open_subkey(&entry) else {
                continue;
            };
            let display = key
                .get_value::<String, _>("DisplayName")
                .unwrap_or_default();
            let display_lower = display.to_ascii_lowercase();
            if !display_lower.contains(&needle) || windows_uninstall_entry_is_cli(&display) {
                continue;
            }
            for field in ["InstallLocation", "DisplayIcon"] {
                if let Ok(value) = key.get_value::<String, _>(field) {
                    let trimmed = value.trim().trim_matches('"').to_string();
                    if !trimmed.is_empty() {
                        return Some(std::path::PathBuf::from(trimmed));
                    }
                }
            }
            // 卸载项命中但无路径字段：仍认为已安装，用显示名占位。
            return Some(std::path::PathBuf::from(&display));
        }
    }
    None
}

/// Store/MSIX 应用（如 ChatGPT 桌面端）不出现在经典安装目录；用 Appx 查询兜底。
/// windows_names 已过滤通配符/引号，`-Name '*name*'` 是子串匹配的安全用法。
#[cfg(target_os = "windows")]
fn find_windows_msix_package(name: &str) -> Option<std::path::PathBuf> {
    crate::relay::windows_desktop::find_msix_install_location_by_name(name)
}

#[cfg(target_os = "windows")]
fn is_windowsapps_msix_path(path: &std::path::Path) -> bool {
    path.components().any(|component| {
        component
            .as_os_str()
            .to_string_lossy()
            .eq_ignore_ascii_case("windowsapps")
    })
}

/// 经典安装版桌面端：从安装目录/卸载表路径解析真正的 exe。
#[cfg(target_os = "windows")]
fn resolve_windows_desktop_executable(
    path: &std::path::Path,
    desktop: &DesktopToolDefinition,
) -> Option<std::path::PathBuf> {
    if path.is_file() && path.extension().and_then(|ext| ext.to_str()) == Some("exe") {
        return Some(path.to_path_buf());
    }
    if !path.is_dir() {
        return None;
    }
    let mut names: Vec<String> = desktop.windows_names.clone();
    names.push(desktop.app_name.trim_end_matches(".app").to_string());
    names.push(desktop.display_name.clone());
    names.sort();
    names.dedup();
    for name in &names {
        for candidate_name in [name.to_string(), name.replace(' ', "")] {
            let candidate = path.join(format!("{candidate_name}.exe"));
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    // 最后兜底：根目录只有一个业务 exe 时使用它；卸载器/更新器不参与。
    let exes: Vec<std::path::PathBuf> = std::fs::read_dir(path)
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .filter(|candidate| {
            candidate.is_file()
                && candidate.extension().and_then(|ext| ext.to_str()) == Some("exe")
                && candidate
                    .file_name()
                    .and_then(|name| name.to_str())
                    .map(|name| {
                        let lower = name.to_ascii_lowercase();
                        !lower.contains("uninstall")
                            && !lower.contains("update")
                            && !lower.contains("squirrel")
                    })
                    .unwrap_or(false)
        })
        .collect();
    (exes.len() == 1).then(|| exes[0].clone())
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn find_desktop_app(
    _app: &str,
    _registry: &ToolRegistry,
) -> Option<(std::path::PathBuf, DesktopToolDefinition)> {
    None
}

#[cfg(target_os = "macos")]
fn launch_desktop_app(app: &str, registry: &ToolRegistry) -> Result<(), String> {
    let (path, _) = find_desktop_app(app, registry).ok_or("relay.desktop_not_found".to_string())?;
    log::info!("[Launch] {app} desktop -> {}", path.display());
    std::process::Command::new("open")
        .arg(&path)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("relay.launch_failed: {e}"))
}

#[cfg(target_os = "windows")]
fn launch_desktop_app(app: &str, registry: &ToolRegistry) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    let (path, desktop) =
        find_desktop_app(app, registry).ok_or("relay.desktop_not_found".to_string())?;

    // Store/MSIX：必须通过 shell:AppsFolder\<PackageFamily!App> 激活；
    // 直接运行 WindowsApps 里的 exe 可能因包激活上下文失败。
    for name in &desktop.windows_names {
        if let Some(app_id) = crate::relay::windows_desktop::find_msix_start_app_id_by_name(name) {
            log::info!("[Launch] {app} desktop msix -> {app_id}");
            return crate::relay::windows_desktop::launch_msix_app(&app_id);
        }
    }

    // 经典安装版：从安装目录/卸载表路径解析真实 exe 后直接拉起。
    // WindowsApps 下的 MSIX exe 不能绕过包激活上下文直接执行；找不到
    // AppId 时宁可诚实报 desktop_not_found，也不制造“进程 spawn 但应用失败”。
    if !is_windowsapps_msix_path(&path) {
        if let Some(exe) = resolve_windows_desktop_executable(&path, &desktop) {
            log::info!("[Launch] {app} desktop exe -> {}", exe.display());
            return std::process::Command::new(exe)
                .creation_flags(0x08000000) // CREATE_NO_WINDOW
                .spawn()
                .map(|_| ())
                .map_err(|e| format!("relay.launch_failed: {e}"));
        }
    }
    log::warn!(
        "[Launch] {app} desktop detected but no launchable exe/app id: {}",
        path.display()
    );
    Err("relay.desktop_not_found".to_string())
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn launch_desktop_app(_app: &str, _registry: &ToolRegistry) -> Result<(), String> {
    Err("relay.desktop_not_found".to_string())
}

#[cfg(target_os = "macos")]
fn launch_target_cli(app: &str) -> Result<(), String> {
    let path =
        crate::commands::locate_tool_executable(app).ok_or("relay.cli_not_found".to_string())?;
    log::info!("[Launch] {app} cli -> {}", path.display());
    let script = format!(
        "tell application \"Terminal\" to do script \"{}\"",
        path.to_string_lossy()
            .replace('\\', "\\\\")
            .replace('"', "\\\"")
    );
    std::process::Command::new("osascript")
        .args(["-e", &script])
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("relay.launch_failed: {e}"))
}

#[cfg(target_os = "windows")]
fn launch_target_cli(app: &str) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    let path =
        crate::commands::locate_tool_executable(app).ok_or("relay.cli_not_found".to_string())?;
    log::info!("[Launch] {app} cli -> {}", path.display());
    // 外层 cmd 只负责 start 转交，其自身控制台会闪——CREATE_NO_WINDOW 抑制；
    // start 出来的目标终端窗口不受影响
    std::process::Command::new("cmd")
        .args(["/c", "start", "", "cmd", "/k"])
        .arg(&path)
        .creation_flags(0x08000000) // CREATE_NO_WINDOW
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("relay.launch_failed: {e}"))
}

#[cfg(all(unix, not(target_os = "macos")))]
fn launch_target_cli(app: &str) -> Result<(), String> {
    let path =
        crate::commands::locate_tool_executable(app).ok_or("relay.cli_not_found".to_string())?;
    let path = path.to_string_lossy().to_string();
    let terminals: [(&str, &[&str]); 5] = [
        ("gnome-terminal", &["--", "bash", "-c"]),
        ("konsole", &["-e", "bash", "-c"]),
        ("xterm", &["-e", "bash", "-c"]),
        ("alacritty", &["-e", "bash", "-c"]),
        ("kitty", &["bash", "-c"]),
    ];
    for (term, args) in terminals {
        if std::process::Command::new("which")
            .arg(term)
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
        {
            let cmd = format!("{path}; exec bash");
            return std::process::Command::new(term)
                .args(args)
                .arg(&cmd)
                .spawn()
                .map(|_| ())
                .map_err(|e| format!("relay.launch_failed: {e}"));
        }
    }
    Err("relay.no_terminal".to_string())
}

/// 设置"应用到哪些 agent"。grok 缺省按 false——新增目标不自动开。
#[tauri::command]
pub fn relay_set_apply_apps(
    state: State<'_, AppState>,
    claude: bool,
    codex: bool,
    gemini: bool,
    grok: Option<bool>,
) -> Result<RelayAccountInfo, String> {
    RelayService::set_apply_apps(
        state.inner(),
        RelayApplyApps {
            claude,
            codex,
            gemini,
            grok: grok.unwrap_or(false),
        },
    )
    .map_err(|e| safe_relay_error(&e, false))
}

/// 设置或清除一个分组的本地目标覆盖；target 为 null 时恢复自动建议。
#[tauri::command]
pub fn relay_set_group_target(
    state: State<'_, AppState>,
    group: String,
    target: Option<String>,
) -> Result<RelayAccountInfo, String> {
    RelayService::set_group_target(state.inner(), &group, target.as_deref())
        .map_err(|e| safe_relay_error(&e, false))
}

/// 将 relay 目标切回官方配置，并清除该目标的应用中标记。
#[tauri::command]
pub async fn relay_restore_official(
    state: State<'_, AppState>,
    target: String,
) -> Result<RelayAccountInfo, String> {
    RelayService::restore_official(state.inner(), &target)
        .await
        .map_err(|e| safe_relay_error(&e, false))
}

/// 令牌列表（管理用，key 为掩码）
#[tauri::command]
pub async fn relay_list_tokens(state: State<'_, AppState>) -> Result<Vec<RelayToken>, String> {
    RelayService::tokens(state.inner())
        .await
        .map_err(|e| safe_relay_error(&e, false))
}

/// 为仅需 base_url + key 的第三方应用创建绑定分组的令牌；完整 key 仅此一次返回。
/// 对齐中转站网页版创建窗口：过期时间/额度限额/批量数量/模型限制；
/// 批量时返回全部创建结果（逐把循环创建）。
#[tauri::command]
pub async fn relay_create_api_token(
    state: State<'_, AppState>,
    options: crate::relay::RelayTokenCreateOptions,
) -> Result<Vec<RelayCreatedToken>, String> {
    RelayService::create_api_token(state.inner(), options)
        .await
        .map_err(|e| safe_relay_error(&e, false))
}

/// 更新令牌（名称/分组/有效期/无限额度/启停）。patch 中 None 字段保持原值。
#[tauri::command]
pub async fn relay_update_api_token(
    state: State<'_, AppState>,
    id: i64,
    patch: crate::relay::RelayTokenUpdate,
) -> Result<(), String> {
    RelayService::update_api_token(state.inner(), id, patch)
        .await
        .map_err(|e| safe_relay_error(&e, false))
}

/// 取回某把令牌的完整 key（列表只回掩码，复制时按需取全量）。
#[tauri::command]
pub async fn relay_get_api_token_key(
    state: State<'_, AppState>,
    id: i64,
) -> Result<String, String> {
    RelayService::api_token_key(state.inner(), id)
        .await
        .map_err(|e| safe_relay_error(&e, false))
}

/// 吊销第三方应用令牌。
#[tauri::command]
pub async fn relay_delete_api_token(state: State<'_, AppState>, id: i64) -> Result<(), String> {
    RelayService::delete_api_token(state.inner(), id)
        .await
        .map_err(|e| safe_relay_error(&e, false))
}

fn safe_relay_error(error: &AppError, login: bool) -> String {
    let mapped = map_relay_error(error, login);
    let detail = match error {
        AppError::Message(m) => m.clone(),
        AppError::HttpStatus { status, body } => format!("HTTP {status}: {body}"),
        other => format!("{other:?}"),
    };
    let detail = detail.chars().take(160).collect::<String>();
    log::warn!("relay error mapped to {mapped}: {detail}");
    mapped
}

fn map_relay_error(error: &AppError, login: bool) -> String {
    match error {
        AppError::Localized { key, .. } => (*key).to_string(),
        AppError::Message(message) if message.starts_with("relay.") => message.clone(),
        AppError::HttpStatus { status: 429, .. } => "relay.rate_limited".to_string(),
        AppError::HttpStatus {
            status: 404 | 405 | 410,
            ..
        } => "relay.endpoint_unavailable".to_string(),
        AppError::HttpStatus { status, .. } if *status >= 500 => "relay.network".to_string(),
        AppError::HttpStatus {
            status: 401 | 403, ..
        } if !login => "relay.session_expired".to_string(),
        AppError::HttpStatus {
            status: 401 | 403, ..
        } if login => "relay.invalid_credentials".to_string(),
        AppError::Message(message)
            if message.contains("网络请求失败") || message.contains("读取响应失败") =>
        {
            "relay.network".to_string()
        }
        AppError::Message(message)
            if login
                && (message.contains("用户名或密码错误")
                    || message.contains("账号或密码错误")
                    || message.contains("密码错误")
                    || message.contains("用户不存在")
                    || message.contains("已被禁用")
                    || {
                        let lower = message.to_ascii_lowercase();
                        lower.contains("invalid credentials")
                            || lower.contains("password is incorrect")
                            || lower.contains("has been banned")
                            || lower.contains("user not found")
                    }) =>
        {
            "relay.invalid_credentials".to_string()
        }
        _ if login => "relay.login_failed".to_string(),
        _ => "relay.sync_failed".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn login_route_and_protocol_failures_are_not_password_errors() {
        for status in [404, 405, 410] {
            let error = AppError::HttpStatus {
                status,
                body: "<html>private upstream detail</html>".into(),
            };
            assert_eq!(safe_relay_error(&error, true), "relay.endpoint_unavailable");
        }
        assert_eq!(
            safe_relay_error(&AppError::Message("登录响应缺少 access_token".into()), true),
            "relay.login_failed"
        );
        assert_eq!(
            safe_relay_error(
                &AppError::Message("用户名或密码错误，或用户被禁用".into()),
                true
            ),
            "relay.invalid_credentials"
        );
        assert_eq!(
            safe_relay_error(
                &AppError::HttpStatus {
                    status: 403,
                    body: "private WAF detail".into()
                },
                true
            ),
            "relay.invalid_credentials"
        );
    }

    #[test]
    fn relay_errors_exposed_to_renderer_never_include_server_details() {
        let raw = AppError::HttpStatus {
            status: 401,
            body: "Authorization: Bearer secret-session".to_string(),
        };
        assert_eq!(safe_relay_error(&raw, false), "relay.session_expired");
        assert_eq!(safe_relay_error(&raw, true), "relay.invalid_credentials");

        let raw = AppError::Message("网络请求失败: sk-secret".to_string());
        assert_eq!(safe_relay_error(&raw, false), "relay.network");

        let throttled = AppError::HttpStatus {
            status: 429,
            body: "retry with accessToken=secret".to_string(),
        };
        assert_eq!(safe_relay_error(&throttled, true), "relay.rate_limited");

        let unavailable = AppError::HttpStatus {
            status: 503,
            body: "upstream Authorization secret".to_string(),
        };
        assert_eq!(safe_relay_error(&unavailable, true), "relay.network");
    }

    #[test]
    fn official_topup_url_is_https_same_origin_path() {
        assert_eq!(
            official_topup_url("https://www.shenlanqaq.com/").unwrap(),
            "https://www.shenlanqaq.com/wallet"
        );
        assert_eq!(
            official_topup_url("https://relay.example.test/").unwrap(),
            "https://relay.example.test/wallet"
        );
        assert_eq!(
            official_topup_url("https://yjapi.manqiaotechnology.com/").unwrap(),
            "https://yjapi.manqiaotechnology.com/958c19c404a5/wallet"
        );
        assert_eq!(
            official_topup_url("http://relay.example.test"),
            Err("relay.invalid_url".into())
        );
        assert_eq!(
            official_topup_url("https://relay.example.test.evil"),
            Ok("https://relay.example.test.evil/wallet".into())
        );
    }
}
