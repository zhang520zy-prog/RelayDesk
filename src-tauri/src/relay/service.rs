//! 中转站业务编排：登录/账号信息/分组模型/一键应用。
//!
//! 一键应用链路（对应用户流程：点模型 → 自动建 key → 下发全部 agent）：
//! 1. 确保该分组存在 `relaydesk-<group>` 专用令牌（无则静默创建），取完整 sk- key
//! 2. upsert `relay-<group>` 统一供应商（同分组内换模型复用，跨分组各一条目）
//! 3. sync_universal_to_apps 生成/更新 Claude·Codex·Gemini 子供应商
//! 4. 对每个启用应用执行 switch（未激活时）写入 live 配置

use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

use super::client::RelayClient;
use super::credentials::{SavedLogin, SavedLoginInfo};
use super::types::{
    RelayAccount, RelayAccountInfo, RelayAppliedModel, RelayApplyApps, RelayApplyResult,
    RelayCreatedToken, RelayGroup, RelayGroupHealth, RelayGroupModels, RelayGroupToken,
    RelayModelProbe, RelayRechargeHistory, RelayRechargeRecord, RelayToken, RelayTopupAmountOption,
    RelayTopupHistory, RelayTopupInfo, RelayTopupOrder, RelayTopupPaymentMethod, RelayTopupQuote,
    RelayUsageModelRow, RelayUsageModels, RelayUsageQuery, TOKEN_NAME_PREFIX, UNIVERSAL_ID_PREFIX,
};
use crate::app_config::AppType;
use crate::error::AppError;
use crate::provider::{
    ClaudeModelConfig, CodexModelConfig, GeminiModelConfig, GrokRelayModel, UniversalProvider,
};
use crate::services::ProviderService;
use crate::store::AppState;

pub struct RelayService;

#[derive(Debug, Default)]
struct ApplyGate {
    active: AtomicBool,
}

#[derive(Debug)]
struct ApplyPermit<'a> {
    gate: &'a ApplyGate,
}

impl ApplyGate {
    fn try_enter(&self) -> Result<ApplyPermit<'_>, AppError> {
        self.active
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map(|_| ApplyPermit { gate: self })
            .map_err(|_| AppError::Message("relay.busy".to_string()))
    }
}

impl Drop for ApplyPermit<'_> {
    fn drop(&mut self) {
        self.gate.active.store(false, Ordering::Release);
    }
}

fn apply_gate() -> &'static ApplyGate {
    static GATE: OnceLock<ApplyGate> = OnceLock::new();
    GATE.get_or_init(ApplyGate::default)
}

/// relay 层对外用的目标 id：与工具检测/安装的二进制名一致（grok），
/// 与 AppType 内部名（grokbuild）解耦。
fn relay_app_id(app: &AppType) -> &'static str {
    match app {
        AppType::Claude => "claude",
        AppType::Codex => "codex",
        AppType::Gemini => "gemini",
        AppType::GrokBuild => "grok",
        _ => "",
    }
}

fn resolve_apply_targets(
    apps: &RelayApplyApps,
    target_apps: Option<&[String]>,
) -> Result<Vec<AppType>, AppError> {
    let candidates = [
        (AppType::Claude, apps.claude),
        (AppType::Codex, apps.codex),
        (AppType::Gemini, apps.gemini),
        (AppType::GrokBuild, apps.grok),
    ];
    let targets: Vec<AppType> = match target_apps {
        Some(selected) => {
            for target in selected {
                if !candidates
                    .iter()
                    .any(|(app, _)| relay_app_id(app) == target.as_str())
                {
                    return Err(AppError::Message("relay.invalid_target".to_string()));
                }
            }
            candidates
                .into_iter()
                .filter(|(app, enabled)| {
                    *enabled && selected.iter().any(|t| t == relay_app_id(app))
                })
                .map(|(app, _)| app)
                .collect()
        }
        None => candidates
            .into_iter()
            .filter_map(|(app, enabled)| enabled.then_some(app))
            .collect(),
    };
    if targets.is_empty() {
        Err(AppError::Message("relay.no_targets".to_string()))
    } else {
        Ok(targets)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ClaudeWriteSurface {
    Both,
    Cli,
    Desktop,
}

impl ClaudeWriteSurface {
    fn parse(value: Option<&str>) -> Result<Self, AppError> {
        match value.unwrap_or("both") {
            "both" => Ok(Self::Both),
            "cli" => Ok(Self::Cli),
            "desktop" => Ok(Self::Desktop),
            _ => Err(AppError::Message("relay.invalid_target".to_string())),
        }
    }

    fn writes_cli(self) -> bool {
        !matches!(self, Self::Desktop)
    }

    fn writes_desktop(self) -> bool {
        !matches!(self, Self::Cli)
    }
}

fn run_target_plan(
    account: &mut RelayAccount,
    targets: Vec<AppType>,
    group: &str,
    model: &str,
    mut apply: impl FnMut(AppType) -> RelayApplyResult,
) -> Vec<RelayApplyResult> {
    let results: Vec<_> = targets.into_iter().map(&mut apply).collect();
    if results.iter().any(|result| result.ok) {
        account.last_applied = Some(RelayAppliedModel {
            group: group.to_string(),
            model: model.to_string(),
        });
        // 按成功目标端各记一条——不同 app 各自持有自己的"已应用"状态
        for result in results.iter().filter(|r| r.ok) {
            account.applied_models.insert(
                result.app.clone(),
                RelayAppliedModel {
                    group: group.to_string(),
                    model: model.to_string(),
                },
            );
        }
        account.updated_at = now_ts();
    }
    results
}

impl RelayService {
    // ── 账号链路 ────────────────────────────────────────────

    fn set_session(state: &AppState, account: Option<RelayAccount>) -> Result<(), AppError> {
        *state
            .relay_session
            .write()
            .map_err(|_| AppError::Message("relay.session_lock_failed".into()))? = account;
        Ok(())
    }

    /// Only account metadata and local preferences are persisted. The access
    /// token remains in the process session or the separate encrypted vault.
    fn persist_snapshot(
        state: &AppState,
        account: &RelayAccount,
    ) -> Result<RelayAccount, AppError> {
        let mut snapshot = account.clone();
        snapshot.access_token.clear();
        state.db.save_relay_account(&snapshot)?;
        Ok(snapshot)
    }

    /// Commit a metadata/local-preference update only while the same in-memory
    /// credential session is still active. The database deliberately contains
    /// no access token, so this compare-and-swap must happen against the
    /// process session rather than a persisted snapshot.
    fn commit_session_update<F>(
        state: &AppState,
        expected: &RelayAccount,
        update: F,
    ) -> Result<RelayAccount, AppError>
    where
        F: FnOnce(&mut RelayAccount),
    {
        let mut session = state
            .relay_session
            .write()
            .map_err(|_| AppError::Message("relay.session_lock_failed".into()))?;
        let Some(current) = session.as_ref() else {
            return Err(session_expired_error());
        };
        if !same_active_session(current, expected) {
            return Err(session_expired_error());
        }
        let mut candidate = current.clone();
        update(&mut candidate);
        let _ = Self::persist_snapshot(state, &candidate)?;
        *session = Some(candidate.clone());
        Ok(candidate)
    }

    /// 登录：密码 → JWT → 系统访问令牌 → 用户信息 → 落库
    pub async fn login(
        state: &AppState,
        base_url: &str,
        username: &str,
        password: &str,
        remember: bool,
    ) -> Result<RelayAccountInfo, AppError> {
        // Prevent overlapping submissions, without imposing a delay on a
        // user's next manual attempt. Agent test pacing belongs in AGENTS.md.
        let _permit = state
            .relay_auth_gate
            .try_lock()
            .map_err(|_| AppError::Message("relay.busy".into()))?;
        Self::login_session(state, base_url, username, password, remember).await
    }

    async fn login_session(
        state: &AppState,
        base_url: &str,
        username: &str,
        password: &str,
        remember: bool,
    ) -> Result<RelayAccountInfo, AppError> {
        let login = RelayClient::login(base_url, username, password).await?;

        // 换长效系统访问令牌；失败则降级用 15min JWT + 30d session cookie
        // （站点禁用 /api/user/token 时 cookie 是恢复会话的唯一长效凭据）
        let jwt_client = RelayClient::new(base_url, &login.access_token)
            .with_session_cookie(login.session_cookie.as_deref());
        let access_token = jwt_client.system_token().await.unwrap_or_else(|e| {
            // 带原因但绝不落 token 本体——e 只有状态码/形状描述
            log::warn!("获取系统访问令牌失败({e})，降级使用登录会话凭据");
            login.access_token.clone()
        });

        let client = RelayClient::new(base_url, &access_token)
            .with_session_cookie(login.session_cookie.as_deref());
        let (self_user, set_cookies) = client.user_self_full().await.unwrap_or_else(|_| {
            log::warn!("登录后获取用户信息失败");
            (json!({}), Vec::new())
        });

        let account = RelayAccount {
            base_url: client.base_url().to_string(),
            access_token,
            session_cookie: RelayClient::merge_cookie_header(
                &login.session_cookie.clone().unwrap_or_default(),
                &set_cookies,
            ),
            remembered: remember,
            user_id: extract_i64(&self_user, "id"),
            username: extract_str(&self_user, "username").unwrap_or_else(|| username.to_string()),
            quota: extract_i64(&self_user, "quota").unwrap_or(0),
            used_quota: extract_i64(&self_user, "used_quota").unwrap_or(0),
            currency: client.currency_config().await.unwrap_or_default(),
            group: extract_str(&self_user, "group").unwrap_or_default(),
            apply_apps: RelayApplyApps::default(),
            group_targets: Default::default(),
            group_tokens: Default::default(),
            last_applied: None,
            applied_models: HashMap::new(),
            updated_at: now_ts(),
        };
        Self::commit_login(state, account, Some(password))
    }

    /// 访问令牌登录：凭据来自站点"访问令牌"页签发的长效令牌——
    /// 与密码登录同权（令牌只进内存会话与加密 vault），且不受
    /// 站点 session 寿命影响。这是站点禁用 /api/user/token 时
    /// 唯一可获得长效凭据的路径。
    pub async fn login_with_token(
        state: &AppState,
        base_url: &str,
        access_token: &str,
        remember: bool,
    ) -> Result<RelayAccountInfo, AppError> {
        let _permit = state
            .relay_auth_gate
            .try_lock()
            .map_err(|_| AppError::Message("relay.busy".into()))?;
        let access_token = access_token.trim();
        if access_token.is_empty() {
            return Err(AppError::Message("relay.login_failed".to_string()));
        }
        let probe = RelayClient::new(base_url, access_token);
        let (self_user, set_cookies) = probe.user_self_full().await?;
        let session_cookie = RelayClient::session_cookie_header(&set_cookies);
        // 若站点仍支持系统令牌端点则升级；403/不可用时保留所给令牌本体。
        let upgraded = RelayClient::new(base_url, access_token)
            .with_session_cookie(session_cookie.as_deref())
            .system_token()
            .await
            .unwrap_or_else(|_| access_token.to_string());
        let client =
            RelayClient::new(base_url, &upgraded).with_session_cookie(session_cookie.as_deref());
        let account = RelayAccount {
            base_url: client.base_url().to_string(),
            access_token: upgraded,
            session_cookie: session_cookie.unwrap_or_default(),
            remembered: remember,
            user_id: extract_i64(&self_user, "id"),
            username: extract_str(&self_user, "username").unwrap_or_default(),
            quota: extract_i64(&self_user, "quota").unwrap_or(0),
            used_quota: extract_i64(&self_user, "used_quota").unwrap_or(0),
            currency: client.currency_config().await.unwrap_or_default(),
            group: extract_str(&self_user, "group").unwrap_or_default(),
            apply_apps: RelayApplyApps::default(),
            group_targets: Default::default(),
            group_tokens: Default::default(),
            last_applied: None,
            applied_models: HashMap::new(),
            updated_at: now_ts(),
        };
        Self::commit_login(state, account, None)
    }

    /// 登录收尾：保存记住登录（若勾选）→ 持久化本地偏好 → 建立内存会话。
    /// 密码与令牌两条登录路径共用，防止行为漂移。
    fn commit_login(
        state: &AppState,
        mut account: RelayAccount,
        password: Option<&str>,
    ) -> Result<RelayAccountInfo, AppError> {
        // 密码只进 AES-256-GCM vault（明文从不落盘），用于链死后的静默重建；
        // vault 失败不得把一次有效登录变成失败登录。
        if account.remembered && Self::save_remembered(state, &account, password).is_err() {
            log::warn!("无法保存中转站记住登录信息");
            account.remembered = false;
        }
        // remember=false 只表示本次不保存。既有保存记录只能由 forget_login
        // 显式删除——一次未勾选不能意外清掉用户已保存的账号。
        let mut persisted = account.clone();
        persisted.access_token.clear();
        let persisted = state.db.save_relay_login_preserving_local(&persisted)?;
        // Preserve local routing preferences while keeping the freshly issued
        // token exclusively in memory.
        let mut active = account;
        active.apply_apps = persisted.apply_apps;
        active.group_targets = persisted.group_targets;
        active.group_tokens = persisted.group_tokens;
        active.last_applied = persisted.last_applied;
        Self::set_session(state, Some(active.clone()))?;
        Ok(active.to_info())
    }

    /// 新鉴权模型续期：POST /api/user/auth/refresh 用 Refresh Cookie
    /// 换 15min JWT + 轮换后的 Refresh Cookie（Set-Cookie）。
    /// 老版本站点无此路由 → Err，调用方回落旧凭据路径。
    async fn try_refresh_credentials(
        base_url: &str,
        session_cookie: &str,
    ) -> Result<(String, String), AppError> {
        if session_cookie.trim().is_empty() {
            return Err(AppError::Message("no session cookie".into()));
        }
        // 传输失败必须有界重试：服务端在处理 refresh 时即完成轮换，响应丢失
        // （代理抖动/连接中断）客户端就永远拿不到新一代——new-api 的确定性
        // 轮换设计让容错窗口内重放同一代恢复同一后继，立即重试是丢响应场景
        // 下唯一的自救路径。4xx 是确定性拒绝，重试无意义且徒耗限流配额。
        const MAX_ATTEMPTS: u32 = 3;
        for attempt in 1..=MAX_ATTEMPTS {
            let client = RelayClient::new(base_url, "").with_session_cookie(Some(session_cookie));
            let result = client.refresh_session().await;
            let (data, set_cookies) = match result {
                Ok(pair) => pair,
                Err(error) => {
                    let retryable = match &error {
                        AppError::HttpStatus { status, .. } => *status == 429 || *status >= 500,
                        // 非 HTTP 状态错误 = 传输/解码/超时，一律可重试
                        _ => true,
                    };
                    if retryable && attempt < MAX_ATTEMPTS {
                        let backoff_ms = 800 * attempt as u64;
                        log::info!(
                            "[Relay] auth refresh 第 {attempt} 次传输失败，{backoff_ms}ms 后重试: {error}"
                        );
                        tokio::time::sleep(std::time::Duration::from_millis(backoff_ms)).await;
                        continue;
                    }
                    return Err(error);
                }
            };
            let access_token = extract_str(&data, "access_token")
                .filter(|t| !t.is_empty())
                .ok_or_else(|| AppError::Message("refresh missing access_token".into()))?;
            let cookie = RelayClient::merge_cookie_header(session_cookie, &set_cookies);
            return Ok((access_token, cookie));
        }
        unreachable!()
    }

    /// refresh 出的新凭据 CAS 回写内存会话（仅当会话仍是原凭据），
    /// 并持久化快照 + vault——refresh cookie 随每次成功续期向前轮换。
    fn apply_refreshed_credentials(
        state: &AppState,
        expected: &RelayAccount,
        access_token: String,
        session_cookie: String,
    ) {
        let updated = {
            let Ok(mut session) = state.relay_session.write() else {
                return;
            };
            let Some(current) = session.as_mut() else {
                return;
            };
            if current.access_token != expected.access_token {
                return;
            }
            current.access_token = access_token;
            current.session_cookie = session_cookie;
            current.updated_at = now_ts();
            current.clone()
        };
        // 持久化失败必须留痕：内存已换新凭据而 vault/快照仍是旧代，
        // 下次重启会重放死代被服务端撤销会话——无声失败不可排查。
        if let Err(e) = Self::persist_snapshot(state, &updated) {
            log::warn!("[Relay] 轮换凭据快照持久化失败: {e}");
        }
        if updated.remembered {
            if let Err(e) = Self::save_remembered(state, &updated, None) {
                log::warn!("[Relay] 已保存登录凭据轮换失败: {e}");
            }
        }
    }

    /// 把响应里的轮换 Set-Cookie 合并进当前会话与 vault 凭据。
    /// 站点随时可能重发 session cookie——不回写会让 vault 快照在服务端
    /// 轮换后变 stale（表现为"保存的登录凭据被站点拒绝"）。
    fn refresh_session_cookie(state: &AppState, set_cookies: &[String]) {
        if set_cookies.is_empty() {
            return;
        }
        let updated = {
            let Ok(mut session) = state.relay_session.write() else {
                return;
            };
            let Some(account) = session.as_mut() else {
                return;
            };
            let merged = RelayClient::merge_cookie_header(&account.session_cookie, set_cookies);
            if merged == account.session_cookie {
                return;
            }
            account.session_cookie = merged;
            account.clone()
        };
        if let Err(e) = Self::persist_snapshot(state, &updated) {
            log::warn!("[Relay] 会话 cookie 快照持久化失败: {e}");
        }
        if updated.remembered {
            if let Err(e) = Self::save_remembered(state, &updated, None) {
                log::warn!("[Relay] 已保存登录 cookie 更新失败: {e}");
            }
        }
    }

    fn save_remembered(
        state: &AppState,
        account: &RelayAccount,
        password: Option<&str>,
    ) -> Result<(), AppError> {
        let mut saved = SavedLogin::new(
            &account.base_url,
            &account.username,
            account.user_id,
            &account.access_token,
            &account.session_cookie,
            account.updated_at,
        );
        if let Some(password) = password {
            if !password.is_empty() {
                saved.password = password.to_string();
                // 手动登录成功 = 密码有效，熔断清零
                saved.relogin_blocked_until = 0;
            }
        }
        state
            .relay_vault
            .lock()
            .map_err(|_| AppError::Message("relay.saved_login_storage_failed".to_string()))?
            .upsert(saved)
    }

    fn remove_remembered(state: &AppState, account: &RelayAccount) -> Result<(), AppError> {
        state
            .relay_vault
            .lock()
            .map_err(|_| AppError::Message("relay.saved_login_storage_failed".to_string()))?
            .remove_for_user(&account.base_url, &account.username, account.user_id)?;
        Ok(())
    }

    pub(crate) fn saved_logins(state: &AppState) -> Result<Vec<SavedLoginInfo>, AppError> {
        state
            .relay_vault
            .lock()
            .map_err(|_| AppError::Message("relay.saved_login_storage_failed".to_string()))?
            .list()
    }

    /// 链死后的根因自救：用 vault 里的密码静默重建会话。
    /// 令牌链终究会死于客户端无法控制的服务端事件（会话清理/重放撤销/
    /// 跨设备登录/服务端重启）——只要密码不变，掉线对用户就应该不可见。
    /// 熔断语义：密码被确定性拒绝 = 永久熔断（防风控锁定，直至用户手动
    /// 登录覆盖新密码）；传输失败 = 10 分钟冷却（防限流锤击）。
    /// 绝不日志密码本体；返回的新链立即写回 vault。
    async fn try_password_relogin(state: &AppState, saved: &SavedLogin) -> Result<(), AppError> {
        if saved.password.is_empty() {
            return Err(AppError::Message("relay.relogin_no_password".into()));
        }
        let now = chrono::Utc::now().timestamp();
        if now < saved.relogin_blocked_until {
            log::info!("[Relay] 静默重建处于熔断期，跳过");
            return Err(AppError::Message("relay.relogin_blocked".into()));
        }
        log::info!("[Relay] 登录链不可用，尝试用已保存凭据静默重建会话");
        let login =
            match RelayClient::login(&saved.base_url, &saved.username, &saved.password).await {
                Ok(login) => login,
                Err(e) => {
                    let class = classify_relogin_failure(&e);
                    let (until, label) = match class {
                        ReloginFailure::Definitive => (
                            // 密码错/账号被禁：永久熔断——继续尝试只会触发风控锁定
                            now + 100 * 365 * 86_400,
                            "凭据被拒，永久熔断",
                        ),
                        ReloginFailure::Transient => (now + 600, "传输失败，冷却 10 分钟"),
                        ReloginFailure::RiskControl => (
                            // 安全验证挑战是环境状态不是凭据判决——冷却重试，
                            // 绝不用永久熔断废掉"记住密码"
                            now + 1800,
                            "命中安全验证，冷却 30 分钟",
                        ),
                    };
                    let mut updated = saved.clone();
                    updated.relogin_blocked_until = until;
                    if let Ok(vault) = state.relay_vault.lock() {
                        let _ = vault.upsert(updated);
                    }
                    log::warn!("[Relay] 静默重建失败（{label}）");
                    return Err(e);
                }
            };
        // 重建成功：尝试升级长效系统令牌（站点禁用时降级 15min JWT + 轮换链）
        let jwt_client = RelayClient::new(&saved.base_url, &login.access_token)
            .with_session_cookie(login.session_cookie.as_deref());
        let token = jwt_client
            .system_token()
            .await
            .unwrap_or_else(|_| login.access_token.clone());
        let cookie = login.session_cookie.clone().unwrap_or_default();
        let mut updated = saved.clone();
        updated.access_token = token;
        updated.session_cookie = cookie;
        updated.updated_at = now_ts();
        updated.relogin_blocked_until = 0;
        if let Ok(vault) = state.relay_vault.lock() {
            if let Err(e) = vault.upsert(updated) {
                log::warn!("[Relay] 静默重建凭据回写 vault 失败: {e}");
            }
        }
        log::info!("[Relay] 静默重建成功，会话链已换新");
        Ok(())
    }

    /// 激活入口：先走令牌链路径；死亡/待定裁决时用 vault 密码静默重建
    /// 会话并重试一次——链死不再是终态，"记住密码"真正意味着永不重输。
    async fn activate_access_token(
        state: &AppState,
        base_url: &str,
        remembered: bool,
        saved: &SavedLogin,
    ) -> Result<RelayAccountInfo, AppError> {
        let mut current = saved.clone();
        let mut relogin_left = 1;
        loop {
            match Self::activate_once(state, base_url, remembered, &current).await {
                Ok(info) => return Ok(info),
                Err(error) => {
                    let worth_relogin = is_auth_error(&error)
                        || error.to_string() == "relay.session_refresh_pending";
                    if relogin_left == 0 || !worth_relogin {
                        return Err(error);
                    }
                    relogin_left -= 1;
                    if Self::try_password_relogin(state, &current).await.is_err() {
                        return Err(error);
                    }
                    // 重建成功：vault 已是新链，取回重走激活（refresh 会用新 cookie）
                    let fresh = state
                        .relay_vault
                        .lock()
                        .map_err(|_| AppError::Message("relay.saved_login_storage_failed".into()))
                        .and_then(|vault| vault.get(&current.id));
                    match fresh {
                        Ok(Some(fresh)) => current = fresh,
                        _ => return Err(error),
                    }
                }
            }
        }
    }

    async fn activate_once(
        state: &AppState,
        base_url: &str,
        remembered: bool,
        saved: &SavedLogin,
    ) -> Result<RelayAccountInfo, AppError> {
        let access_token = saved.access_token.as_str();
        // 新鉴权模型优先：Refresh Cookie 直接换 15min JWT；
        // 老站点该路由不存在（404）→ 回落存量凭据路径，行为不变。
        let refresh_result = Self::try_refresh_credentials(base_url, &saved.session_cookie).await;
        // refresh 失败分类决定 user_self 裁决的权威等级：
        // 确定性拒绝（401/403）或不支持（404/405/501）时存量凭据路径是唯一
        // 事实来源，user_self 的 401 可以判死；传输失败时 refresh 根本没探测
        // 到链的真实状态，而存量 JWT 15min 早过期——此时 user_self 的 401 是
        // 预期内的必然结果，绝不能当死亡证据（12-25/12-27 两次误杀实锤）。
        let refresh_inconclusive = !matches!(
            &refresh_result,
            Ok(_)
                | Err(AppError::HttpStatus {
                    status: 401 | 403 | 404 | 405 | 501,
                    ..
                })
        );
        let (primary_token, primary_cookie) = match refresh_result {
            Ok(pair) => {
                // refresh 一成功服务端已把 cookie 轮换到新一代——必须立即
                // 持久化：否则后续步骤失败丢代，下次重放旧代会触发
                // "旧代重现即撤销会话"，凭据被服务端永久杀死。
                let mut rolled = saved.clone();
                rolled.access_token = pair.0.clone();
                rolled.session_cookie = pair.1.clone();
                rolled.updated_at = now_ts();
                if let Err(e) = state
                    .relay_vault
                    .lock()
                    .map_err(|_| AppError::Message("relay.saved_login_storage_failed".into()))
                    .and_then(|vault| vault.upsert(rolled))
                {
                    log::warn!("[Relay] refresh 凭据回写 vault 失败: {e}");
                } else {
                    log::info!("[Relay] auth refresh 成功，新凭据已写入 vault");
                }
                pair
            }
            Err(e) => {
                log::info!("[Relay] auth refresh 不可用，回落存量凭据路径: {e}");
                (access_token.to_string(), saved.session_cookie.clone())
            }
        };
        let client = RelayClient::new(base_url, &primary_token)
            .with_session_cookie(Some(primary_cookie.as_str()));
        let (self_user, set_cookies) = match client.user_self_full().await {
            Ok(pair) => pair,
            Err(error) => {
                // refresh 传输失败（未探测到链状态）+ 存量是 JWT（15min 必然
                // 过期）→ user_self 401 不携带任何死亡信息，返回 pending 让
                // 用户/前端稍后重试，链在服务端大概率还活着。
                // 不透明长效令牌（系统令牌/PAT）的 401 仍是权威判死——
                // 那种令牌不会过期，被拒就是真死。
                if refresh_inconclusive
                    && is_auth_error(&error)
                    && jwt_expiry_ts(&primary_token).is_some()
                {
                    log::warn!(
                        "[Relay] refresh 传输失败且存量 JWT 已过期，保留登录链待重试: {error}"
                    );
                    return Err(AppError::Message("relay.session_refresh_pending".into()));
                }
                return Err(error);
            }
        };
        if saved.user_id.is_some() && extract_i64(&self_user, "id") != saved.user_id {
            return Err(session_expired_error());
        }
        if saved.user_id.is_none() {
            let current_username = extract_str(&self_user, "username");
            if !current_username
                .as_deref()
                .is_some_and(|name| name.eq_ignore_ascii_case(&saved.username))
            {
                return Err(session_expired_error());
            }
        }
        // 恢复时再试一次换长效系统令牌——拿到就升级会话与 vault 里的凭据；
        // 拿不到（站点禁用 / 403）也没关系：session cookie 已足以免登。
        let access_token = client.system_token().await.unwrap_or_else(|_| {
            log::warn!("恢复已保存登录时未获取到系统访问令牌，继续使用会话凭据");
            primary_token.clone()
        });
        let mut account = RelayAccount {
            base_url: client.base_url().to_string(),
            access_token,
            // 站点在恢复时可能已轮换 session——存合并后的新快照而非登录时旧值
            session_cookie: RelayClient::merge_cookie_header(&primary_cookie, &set_cookies),
            remembered,
            user_id: extract_i64(&self_user, "id"),
            username: extract_str(&self_user, "username")
                .or_else(|| Some(saved.username.clone()))
                .unwrap_or_default(),
            quota: extract_i64(&self_user, "quota").unwrap_or(0),
            used_quota: extract_i64(&self_user, "used_quota").unwrap_or(0),
            currency: client.currency_config().await.unwrap_or_default(),
            group: extract_str(&self_user, "group").unwrap_or_default(),
            apply_apps: RelayApplyApps::default(),
            group_targets: Default::default(),
            group_tokens: Default::default(),
            last_applied: None,
            applied_models: HashMap::new(),
            updated_at: now_ts(),
        };
        let mut persisted = account.clone();
        persisted.access_token.clear();
        let persisted = state.db.save_relay_login_preserving_local(&persisted)?;
        account.apply_apps = persisted.apply_apps;
        account.group_targets = persisted.group_targets;
        account.group_tokens = persisted.group_tokens;
        account.last_applied = persisted.last_applied;
        account.applied_models = persisted.applied_models;
        account.updated_at = persisted.updated_at;
        // 把 session cookie（及可能升级到的系统令牌）回写 vault——
        // 失败不阻塞本次恢复，下一次成功恢复还会再写。
        if remembered {
            let _ = Self::save_remembered(state, &account, None);
        }
        Self::set_session(state, Some(account.clone()))?;
        Ok(account.to_info())
    }

    /// 返回当前进程会话；重启恢复由 `restore` 完成。
    pub fn account(state: &AppState) -> Result<Option<RelayAccountInfo>, AppError> {
        Ok(state
            .relay_session
            .read()
            .map_err(|_| AppError::Message("relay.session_lock_failed".into()))?
            .clone()
            .map(|a| a.to_info()))
    }

    /// Read only the current in-memory session; never auto-select a saved account.
    pub async fn restore(state: &AppState) -> Result<Option<RelayAccountInfo>, AppError> {
        Self::account(state)
    }

    /// Restore only the account explicitly selected by the user.
    pub async fn restore_saved(
        state: &AppState,
        saved_id: &str,
    ) -> Result<Option<RelayAccountInfo>, AppError> {
        let _permit = state
            .relay_auth_gate
            .try_lock()
            .map_err(|_| AppError::Message("relay.busy".into()))?;
        let saved = state
            .relay_vault
            .lock()
            .map_err(|_| AppError::Message("relay.saved_login_storage_failed".to_string()))?
            .get(saved_id)?;
        let Some(saved) = saved else {
            return Ok(None);
        };
        match Self::activate_access_token(state, &saved.base_url, true, &saved).await {
            Ok(account) => Ok(Some(account)),
            Err(error) if is_auth_error(&error) || error.to_string() == "relay.session_expired" => {
                // 不在首次 401 时物理删除记住登录：服务端抖动/会话边界态
                // 造成的瞬时拒绝不应销毁凭据。凭据真死时用户重登会覆盖同 id 条目。
                log::warn!("已保存的中转站登录凭据被站点拒绝({error})，保留记住登录条目供重试");
                Err(AppError::Message("relay.saved_login_expired".to_string()))
            }
            Err(error) => Err(error),
        }
    }

    /// 机会性静默续期：JWT 临期且有刷新凭据时直接换新，让 15 分钟过期
    /// 对用户不可见。纯择优——失败（网络抖动/凭据已死）不传播，调用方
    /// 继续用现有凭据，生死由响应式链路（refresh_account）权威裁决。
    pub async fn ensure_fresh_session(state: &AppState) {
        let Ok(mut expected) = require_account(state) else {
            return;
        };
        if !session_needs_renewal(&expected, chrono::Utc::now().timestamp()) {
            return;
        }
        // 与登录/恢复互斥，但不等待——并发时一个续期就够了
        let Ok(_permit) = state.relay_auth_gate.try_lock() else {
            return;
        };
        // 拿到闸门后重新确认：可能刚被并发路径换新
        if let Ok(fresh) = require_account(state) {
            expected = fresh;
        }
        if !session_needs_renewal(&expected, chrono::Utc::now().timestamp()) {
            return;
        }
        match Self::try_refresh_credentials(&expected.base_url, &expected.session_cookie).await {
            Ok((jwt, cookie)) => {
                Self::apply_refreshed_credentials(state, &expected, jwt, cookie);
                log::info!("[Relay] 会话凭据到期前静默续期完成");
            }
            Err(error) => {
                log::info!("[Relay] 静默续期不可用（{error}），保持现状交响应式链路裁决");
            }
        }
    }

    /// 权威判死：销毁内存会话。只有所有自救路径（refresh 重试/密码重建）
    /// 都失败后才允许走到这里。
    fn kill_session(state: &AppState, expected: &crate::relay::types::RelayAccount) -> AppError {
        if let Ok(mut session) = state.relay_session.write() {
            if session
                .as_ref()
                .is_some_and(|c| c.access_token == expected.access_token)
            {
                session.take();
            }
        }
        session_expired_error()
    }

    /// 刷新额度与账号信息
    pub async fn refresh_account(state: &AppState) -> Result<RelayAccountInfo, AppError> {
        let expected = require_account(state)?;
        // 新鉴权模型：先续期换新 JWT，避免 15min 到期把会话踢掉；
        // 失败分类留证——瞬时失败（网络/5xx）可重试，其余交由 user_self 判死。
        let refresh_transient = if expected.session_cookie.trim().is_empty() {
            // 无刷新凭据（PAT 登录）：没有续期手段，user_self 的裁决即终审
            false
        } else {
            // 续期必须在 auth 闸门内串行：rotation cookie 是一次性消耗品，
            // 并发续期拿同一代旧 cookie 互相踩踏——服务端旋转后旧代即死，
            // 回写顺序不定的败者把死代写进 vault，下次恢复整条链作废。
            let _permit = state.relay_auth_gate.lock().await;
            // 闸门内重读：等锁期间可能已被并发路径换新——token 变了就直接用新代，
            // 绝不能再拿旧代 cookie 去刷（会顶死刚写回的新链）。
            let current = require_account(state)?;
            if current.access_token != expected.access_token {
                false
            } else {
                match Self::try_refresh_credentials(&expected.base_url, &expected.session_cookie)
                    .await
                {
                    Ok((jwt, cookie)) => {
                        Self::apply_refreshed_credentials(state, &expected, jwt, cookie);
                        false
                    }
                    Err(e) if is_auth_error(&e) => false,
                    Err(e) => !matches!(
                        e,
                        AppError::HttpStatus {
                            status: 404 | 405 | 501,
                            ..
                        }
                    ),
                }
            }
        };
        let expected = require_account(state)?;
        let client = RelayClient::for_account(&expected);
        let user_self_result = client.user_self_full().await;
        let (self_user, set_cookies) = match user_self_result {
            Ok(pair) => pair,
            Err(error) => {
                if !is_auth_error(&error) {
                    return Err(error);
                }
                if refresh_transient {
                    // refresh 瞬时失败 + 凭据被拒：可能只是网络抖动，保活待下次
                    return Err(AppError::Message("relay.session_refresh_pending".into()));
                }
                // 权威判死点前的最后自救：vault 有密码则静默重建会话链——
                // 运行中掉线对用户不可见是"记住密码"的核心承诺。
                let saved = state.relay_vault.lock().ok().and_then(|vault| {
                    vault
                        .get(&crate::relay::credentials::identity(
                            &expected.base_url,
                            &expected.username,
                            expected.user_id,
                        ))
                        .ok()
                        .flatten()
                });
                if let Some(saved) = saved {
                    if Self::try_password_relogin(state, &saved).await.is_ok() {
                        if let Ok(fresh) = require_account(state) {
                            // 重建后的新链已入 vault，但当前内存会话仍是旧凭据——
                            // 用 vault 新链替换后重试一次 user_self。
                            let vault_fresh = state
                                .relay_vault
                                .lock()
                                .ok()
                                .and_then(|vault| vault.get(&saved.id).ok().flatten());
                            if let Some(vault_fresh) = vault_fresh {
                                Self::apply_refreshed_credentials(
                                    state,
                                    &fresh,
                                    vault_fresh.access_token.clone(),
                                    vault_fresh.session_cookie.clone(),
                                );
                                let retry_account = require_account(state)?;
                                let retry_client = RelayClient::for_account(&retry_account);
                                if let Ok(pair) = retry_client.user_self_full().await {
                                    pair
                                } else {
                                    return Err(session_expired_error());
                                }
                            } else {
                                return Err(session_expired_error());
                            }
                        } else {
                            return Err(session_expired_error());
                        }
                    } else {
                        return Err(Self::kill_session(state, &expected));
                    }
                } else {
                    return Err(Self::kill_session(state, &expected));
                }
            }
        };
        Self::refresh_session_cookie(state, &set_cookies);
        let refreshed_user_id = extract_i64(&self_user, "id");
        let refreshed_username = extract_str(&self_user, "username");
        let refreshed_quota = extract_i64(&self_user, "quota");
        let refreshed_used_quota = extract_i64(&self_user, "used_quota");
        let refreshed_group = extract_str(&self_user, "group");
        let refreshed_currency = client.currency_config().await.ok();
        let mut account = expected.clone();
        account.user_id = refreshed_user_id.or(account.user_id);
        if let Some(username) = refreshed_username {
            account.username = username;
        }
        if let Some(quota) = refreshed_quota {
            account.quota = quota;
        }
        if let Some(used_quota) = refreshed_used_quota {
            account.used_quota = used_quota;
        }
        if let Some(group) = refreshed_group {
            account.group = group;
        }
        if let Some(currency) = refreshed_currency {
            account.currency = currency;
        }
        account.updated_at = now_ts();
        let account = Self::commit_session_update(state, &expected, |current| {
            current.user_id = account.user_id;
            current.username = account.username.clone();
            current.quota = account.quota;
            current.used_quota = account.used_quota;
            current.group = account.group.clone();
            current.currency = account.currency.clone();
            current.updated_at = account.updated_at;
        })?;
        Ok(account.to_info())
    }

    pub fn logout(state: &AppState) -> Result<(), AppError> {
        let _permit = state
            .relay_auth_gate
            .try_lock()
            .map_err(|_| AppError::Message("relay.busy".into()))?;
        // Sign out of this session; only forget_login removes remembered accounts.
        Self::set_session(state, None)?;
        state.db.clear_relay_account()?;
        Ok(())
    }

    pub fn forget_login(state: &AppState, saved_id: Option<&str>) -> Result<(), AppError> {
        let _permit = state
            .relay_auth_gate
            .try_lock()
            .map_err(|_| AppError::Message("relay.busy".into()))?;
        if let Some(id) = saved_id {
            state
                .relay_vault
                .lock()
                .map_err(|_| AppError::Message("relay.saved_login_storage_failed".to_string()))?
                .remove(id)?;
        } else if let Some(account) = state
            .relay_session
            .read()
            .map_err(|_| AppError::Message("relay.session_lock_failed".into()))?
            .clone()
        {
            Self::remove_remembered(state, &account)?;
        }
        Ok(())
    }

    /// 设置应用下发目标
    pub fn set_apply_apps(
        state: &AppState,
        apps: RelayApplyApps,
    ) -> Result<RelayAccountInfo, AppError> {
        let mut account = require_account(state)?;
        account.apply_apps = apps;
        account.updated_at = now_ts();
        let account = Self::commit_session_update(state, &account, |current| {
            current.apply_apps = account.apply_apps.clone();
            current.updated_at = account.updated_at;
        })?;
        Ok(account.to_info())
    }

    /// 设置或清除一个分组的本地目标覆盖。
    pub fn set_group_target(
        state: &AppState,
        group: &str,
        target: Option<&str>,
    ) -> Result<RelayAccountInfo, AppError> {
        let group = group.trim();
        if group.is_empty() {
            return Err(AppError::Message("relay.invalid_group".to_string()));
        }
        if target.is_some_and(|target| {
            !matches!(target, "claude" | "codex" | "gemini" | "grok" | "disabled")
        }) {
            return Err(AppError::Message("relay.invalid_target".to_string()));
        }
        let mut account = require_account(state)?;
        match target {
            Some(target) => {
                account
                    .group_targets
                    .insert(group.to_string(), target.to_string());
            }
            None => {
                account.group_targets.remove(group);
            }
        }
        account.updated_at = now_ts();
        let account = Self::commit_session_update(state, &account, |current| {
            current.group_targets = account.group_targets.clone();
            current.updated_at = account.updated_at;
        })?;
        Ok(account.to_info())
    }

    // ── 分组与模型 ──────────────────────────────────────────

    pub async fn groups(state: &AppState) -> Result<Vec<RelayGroup>, AppError> {
        let account = require_account(state)?;
        let client = RelayClient::for_account(&account);
        client
            .groups()
            .await
            .map_err(|error| authenticated_error(state, &account, error))
    }

    /// 分组 → 模型（含倍率/标签），未登录返回空
    pub async fn models(state: &AppState) -> Result<Vec<RelayGroupModels>, AppError> {
        let account = require_account(state)?;
        let client = RelayClient::for_account(&account);
        let groups = match client.groups().await {
            Ok(groups) => groups,
            Err(error) if is_auth_error(&error) => {
                return Err(authenticated_error(state, &account, error));
            }
            Err(_) => Vec::new(),
        };
        let by_group = client
            .models_by_group()
            .await
            .map_err(|error| authenticated_error(state, &account, error))?;

        let ratio_of = |name: &str| groups.iter().find(|g| g.name == name).and_then(|g| g.ratio);
        let mut out: Vec<RelayGroupModels> = by_group
            .into_iter()
            .map(|(group, models)| RelayGroupModels {
                ratio: ratio_of(&group),
                group,
                models,
            })
            .collect();
        out.sort_by(|a, b| a.group.cmp(&b.group));

        // 实拉成功 = 目录权威更新：写 last-good 缓存，并把已物化线路的
        // model_list 对齐到新目录——中转站后台调整分组后不用重启/重 apply。
        crate::services::route_templates::cache_relay_groups(&state.db, &out);
        let state2 = state.clone();
        let groups2 = out.clone();
        if let Err(e) = tauri::async_runtime::spawn_blocking(move || {
            Self::reconcile_group_lanes(&state2, &groups2);
        })
        .await
        {
            log::warn!("[Relay] 分组目录变更同步到物化线路失败: {e}");
        }
        Ok(out)
    }

    /// 分组目录变更自动扩散（在 models() 实拉成功后调用）：
    /// 已物化的 `universal-{group}` 的 claude/codex model_list 跟随新目录，
    /// 变动时 upsert + 重同步子线路（子线路是 current 时 live 自动重写）。
    /// 分组被后台移除时不清空线路清单——缓存目录可能先于分组消失，
    /// 空目录不等于"分组合法清空"，留给下次成功拉取判定。
    fn reconcile_group_lanes(state: &AppState, groups: &[RelayGroupModels]) {
        for g in groups {
            let universal_id = format!("{UNIVERSAL_ID_PREFIX}{}", g.group);
            let mut universal = match state.db.get_universal_provider(&universal_id) {
                Ok(Some(u)) => u,
                _ => continue,
            };
            let ids: Vec<String> = g
                .models
                .iter()
                .map(|m| m.id.trim().to_string())
                .filter(|id| !id.is_empty())
                .collect();
            let mut dirty = false;
            if universal.apps.claude {
                let cfg = universal.models.claude.get_or_insert_with(Default::default);
                if cfg.model_list.as_deref() != Some(ids.as_slice()) {
                    cfg.model_list = Some(ids.clone());
                    dirty = true;
                }
            }
            if universal.apps.codex {
                let cfg = universal.models.codex.get_or_insert_with(Default::default);
                if cfg.model_list.as_deref() != Some(ids.as_slice()) {
                    cfg.model_list = Some(ids.clone());
                    dirty = true;
                }
            }
            if !dirty {
                continue;
            }
            log::info!(
                "[Relay] 分组 {} 模型目录变更（{} 模型），同步到物化线路",
                g.group,
                ids.len()
            );
            if let Err(e) = ProviderService::upsert_universal(state, universal.clone()) {
                log::warn!("[Relay] 分组 {} model_list 更新失败: {e}", g.group);
                continue;
            }
            for app in [
                (universal.apps.claude, AppType::Claude),
                (universal.apps.codex, AppType::Codex),
                (universal.apps.gemini, AppType::Gemini),
                (universal.apps.grok, AppType::GrokBuild),
            ]
            .into_iter()
            .filter_map(|(enabled, app)| enabled.then_some(app))
            {
                let app_name = app.as_str().to_string();
                if let Err(e) = ProviderService::sync_universal_to_app(state, &universal_id, app) {
                    log::warn!("[Relay] 分组 {} 线路重同步失败（{app_name}）: {e}", g.group);
                }
            }
            // 该分组正被 claude 应用且 relay 3p profile 在用时，profile 的
            // inferenceModels 跟着目录更新——桌面端选择器不用重 apply。
            let session_account = state.relay_session.read().ok().and_then(|s| s.clone());
            let applied_here = session_account
                .as_ref()
                .and_then(|a| a.applied_models.get(AppType::Claude.as_str()))
                .is_some_and(|applied| applied.group == g.group);
            if applied_here && universal.apps.claude {
                let key = session_account
                    .as_ref()
                    .and_then(|a| a.group_tokens.get(g.group.as_str()))
                    .filter(|t| !t.key.is_empty())
                    .map(|t| t.key.clone());
                if let (Some(key), true) = (
                    key,
                    crate::claude_desktop_config::relay_gateway_profile_applied(),
                ) {
                    let base = session_account
                        .as_ref()
                        .map(|a| a.base_url.clone())
                        .unwrap_or_default();
                    seed_claude_desktop_gateway(state, &g.group, &ids, &base, &key);
                }
            }
        }
    }

    /// 分组线路健康检查（模型中心每条线路实时状态）。
    /// 浅测：该分组 key 的 `GET /v1/models`——目录能拉回 = 凭证+分组在；
    /// 目录空 = key 无权限/过期或分组无模型（中转站对无权分组就是回空
    /// 列表，不会 401）。深测（deep=true，手动实测才走）：逐模型发真实
    /// 补全请求，抓「目录有但后端渠道死」的模型（unknown provider）。
    /// 无 key 时：浅测直接回 noToken，不动账号状态；deep 建**临时探测令牌**
    /// （rd-probe-* 名），测完无论成败都吊销——探测不应在凭据管理里留痕，
    /// 用户没用过的分组不该因此多一把永久 key（apply 时才真正建）。
    pub async fn check_group_health(
        state: &AppState,
        group: &str,
        deep: bool,
    ) -> Result<RelayGroupHealth, AppError> {
        let account = require_account(state)?;
        let base_url = account.base_url.clone();
        let health = |status: &str,
                      detail: Option<String>,
                      count: Option<usize>,
                      probes: Option<Vec<RelayModelProbe>>| {
            // unreachable 时把原始错误分类成机器可读原因——前端按原因
            // 给「怎么办」而不是一行技术报文。
            let reason = if status == "unreachable" {
                detail.as_deref().map(classify_unreachable)
            } else {
                None
            };
            RelayGroupHealth {
                group: group.to_string(),
                status: status.to_string(),
                detail,
                model_count: count,
                probes,
                probed_at: None,
                reason,
            }
        };
        let client = RelayClient::for_account(&account);
        let (key, ephemeral_id) = match account
            .group_tokens
            .get(group)
            .filter(|t| !t.key.is_empty())
            .map(|t| t.key.clone())
        {
            Some(key) => (key, None),
            None if !deep => {
                return Ok(health("noToken", None, None, None));
            }
            None => {
                // 先清历史残留的探测令牌（上次中断/删除失败的兜底）。
                // 只删超过 5 分钟的——并发进行中的探测不受影响。
                sweep_stale_probe_tokens(&client).await;
                let (id, key) = create_probe_token(state, &client, &account, group).await?;
                (key, Some(id))
            }
        };

        let result = async {
            let catalog =
                match crate::claude_desktop_config::fetch_servable_models(&base_url, &key).await {
                    Ok(ids) => ids,
                    Err(e) => return health("unreachable", Some(e), None, None),
                };
            if catalog.is_empty() {
                return health(
                    "empty",
                    Some("目录为空：key 无权限/已过期，或分组无可用模型".into()),
                    Some(0),
                    None,
                );
            }
            if !deep {
                return health("ok", None, Some(catalog.len()), None);
            }

            // 深测：逐模型真实补全请求（max_tokens=1，成本可忽略）。
            let url = chat_completions_url(&base_url);
            let total = catalog.len();
            let mut set = tokio::task::JoinSet::new();
            for model in catalog {
                let url = url.clone();
                let key = key.clone();
                set.spawn(
                    async move { (model.clone(), probe_one_model(&url, &key, &model).await) },
                );
            }
            let mut probes = Vec::new();
            while let Some(joined) = set.join_next().await {
                // JoinError（panic/取消）：模型不计入 probes——漏测的模型
                // 既不是可用也不该算已测过，分母用 total 防误报全 ok。
                if let Ok((model, outcome)) = joined {
                    probes.push(RelayModelProbe {
                        model,
                        ok: outcome.is_ok(),
                        detail: outcome.err(),
                    });
                }
            }
            probes.sort_by(|a, b| a.model.cmp(&b.model));
            let ok_count = probes.iter().filter(|p| p.ok).count();
            let (status, detail) = if ok_count == total {
                ("ok", None)
            } else if ok_count == 0 {
                ("modelsDead", Some(format!("0/{total} 模型实测可用")))
            } else {
                ("partial", Some(format!("{ok_count}/{total} 模型实测可用")))
            };
            health(status, detail, Some(probes.len()), Some(probes))
        }
        .await;

        // 临时探测令牌用后即焚——凭据管理不应出现探测残迹。
        // 删除失败必须留痕：静默吞错正是 rd-probe-* 残留排查不到的原因。
        if let Some(id) = ephemeral_id {
            if let Err(e) = client.delete_token(id).await {
                log::warn!("[Relay] 探测令牌 {id} 用后删除失败: {e}");
            }
        }
        // 深测结果落 settings 表持久化：浅测 merge 回来，切页重挂乃至
        // 进程重启都不丢实测出的死模型。按 account_key 归属（换账号后旧
        // 结果自然失效）；access_token 轮换、user_id 填充时序均不影响。
        // probed_at 是 Unix 秒（前端 *1000 转 Date）——now_ts() 是毫秒。
        let mut result = result;
        // 浅测确认接入 key 失效（401/403）且用的是缓存 lane key：本地
        // 立即丢弃——否则 ensure_group_token 复用死 key，点「使用」永远
        // 自愈不了（key 在站内被删/禁用后用户无任何恢复路径）。
        if ephemeral_id.is_none()
            && result.status == "unreachable"
            && result.reason.as_deref() == Some("auth")
        {
            let cleared = Self::commit_session_update(state, &account, |current| {
                current.group_tokens.remove(group);
            });
            match cleared {
                Ok(_) => log::info!("[Relay] 分组 {group} 接入 key 失效，已丢弃缓存待重建"),
                Err(e) => log::warn!("[Relay] 丢弃失效 key 失败 {group}: {e}"),
            }
        }
        if result.probes.as_ref().is_some_and(|p| !p.is_empty()) {
            result.probed_at = Some(now_ts() / 1000);
            let key = format!("relay_health.{}.{}", account.account_key(), group);
            if let Ok(json) = serde_json::to_string(&result) {
                if let Err(e) = state.db.set_setting(&key, &json) {
                    log::warn!("[Relay] 探测结果持久化失败 {group}: {e}");
                }
            }
        }
        Ok(result)
    }

    /// 令牌列表（供管理页，掩码 key）。
    /// rd-probe-* 是深测内部临时令牌：超龄残留顺手吊销，未超龄（探测进行中）
    /// 也不展示——凭据管理只呈现用户自己的 key，探测不该在这里留痕。
    pub async fn tokens(state: &AppState) -> Result<Vec<RelayToken>, AppError> {
        let account = require_account(state)?;
        let client = RelayClient::for_account(&account);
        let tokens = client
            .list_tokens()
            .await
            .map_err(|error| authenticated_error(state, &account, error))?;
        let now_secs = now_ts() / 1000;
        let mut visible = Vec::with_capacity(tokens.len());
        for token in tokens {
            if is_stale_probe_token(&token.name, token.created_time, now_secs) {
                if let Err(e) = client.delete_token(token.id).await {
                    log::warn!("[Relay] 残留探测令牌 {} 清除失败: {e}", token.id);
                }
                continue;
            }
            if token.name.starts_with("rd-probe-") {
                continue;
            }
            visible.push(token);
        }
        Ok(visible)
    }

    /// 为第三方应用（CherryStudio、WorkBuddy 等只需 base_url + key 的客户端）
    /// 创建绑定分组的令牌，创建后立即取回完整 key 一次性展示。
    /// 与 ensure_group_token 不同：名字由用户自定义、可多把、不写入 group_tokens 缓存。
    /// 用户面创建令牌：对齐中转站网页版创建窗口（过期/限额/批量/模型限制）。
    /// 批量创建逐个循环（上游一次调用只建一把），count>1 时名称自动追加
    /// 纳秒 hex 后缀防重名——与探测令牌同一命名手法。
    pub async fn create_api_token(
        state: &AppState,
        options: crate::relay::RelayTokenCreateOptions,
    ) -> Result<Vec<RelayCreatedToken>, AppError> {
        let account = require_account(state)?;
        let name = options.name.trim();
        if name.is_empty() || name.chars().count() > 64 {
            return Err(AppError::Message("relay.token_name_invalid".into()));
        }
        let group = options.group.trim().to_string();
        if group.is_empty() {
            return Err(AppError::Message("relay.token_group_invalid".into()));
        }
        let count = options.count.unwrap_or(1).clamp(1, 20);
        let expired_time = options.expired_time.unwrap_or(-1);
        let unlimited = options.unlimited_quota.unwrap_or(true);
        if !unlimited && options.remain_quota.unwrap_or(0) <= 0 {
            return Err(AppError::Message("relay.token_quota_invalid".into()));
        }
        if expired_time != -1 && expired_time <= now_ts() / 1000 {
            return Err(AppError::Message("relay.token_expiry_invalid".into()));
        }
        let model_limits_enabled = options.model_limits_enabled.unwrap_or(false);
        let client = RelayClient::for_account(&account);
        let mut created = Vec::new();
        let mut collected_ids = std::collections::HashSet::new();
        for i in 0..count {
            let final_name = if count > 1 {
                let nanos = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_nanos())
                    .unwrap_or_default();
                format!("{name}-{:x}", nanos.wrapping_add(i as u128))
            } else {
                name.to_string()
            };
            let payload = serde_json::json!({
                "name": final_name,
                "expired_time": expired_time,
                "unlimited_quota": unlimited,
                "remain_quota": if unlimited { 0 } else { options.remain_quota.unwrap_or(0) },
                "model_limits_enabled": model_limits_enabled,
                // 上游 new-api 的 ModelLimits 是逗号分隔 string（不是数组）——发数组会被拒
                "model_limits": if model_limits_enabled { options.model_limits.join(",") } else { String::new() },
                "group": group,
            });
            client
                .create_token(payload)
                .await
                .map_err(|error| authenticated_error(state, &account, error))?;
            // 创建响应不含 id：按 名称+分组 找回，排除已收集的 id——
            // 批量同秒创建时 created_time 并列也能分辨。
            let token_id = client
                .list_tokens()
                .await
                .map_err(|error| authenticated_error(state, &account, error))?
                .into_iter()
                .filter(|t| t.name == final_name && t.group == group)
                .filter(|t| !collected_ids.contains(&t.id))
                .max_by_key(|t| t.created_time)
                .map(|t| t.id)
                .ok_or_else(|| AppError::Message(format!("创建令牌 {final_name} 后未找到")))?;
            collected_ids.insert(token_id);
            let key = client
                .get_token_key(token_id)
                .await
                .map_err(|error| authenticated_error(state, &account, error))?;
            created.push(RelayCreatedToken {
                id: token_id,
                name: final_name,
                group: group.clone(),
                key,
            });
        }
        Ok(created)
    }

    /// 取回某把令牌的完整 key（供复制到第三方应用）。
    pub async fn api_token_key(state: &AppState, id: i64) -> Result<String, AppError> {
        let account = require_account(state)?;
        let client = RelayClient::for_account(&account);
        client
            .get_token_key(id)
            .await
            .map_err(|error| authenticated_error(state, &account, error))
    }

    /// 更新令牌：先 GET 完整对象，再叠加用户改的字段后整体 PUT——
    /// new-api 的更新接口是整对象覆盖，字段缺失会被清零。
    pub async fn update_api_token(
        state: &AppState,
        id: i64,
        patch: crate::relay::RelayTokenUpdate,
    ) -> Result<(), AppError> {
        let account = require_account(state)?;
        if let Some(remain_quota) = patch.remain_quota {
            if remain_quota <= 0 {
                return Err(AppError::Message("relay.token_quota_invalid".into()));
            }
        }
        let client = RelayClient::for_account(&account);
        let mut token = client
            .get_token(id)
            .await
            .map_err(|error| authenticated_error(state, &account, error))?;
        let obj = token
            .as_object_mut()
            .ok_or_else(|| AppError::Message("令牌响应格式异常".to_string()))?;
        if let Some(name) = patch.name {
            let name = name.trim().to_string();
            if name.is_empty() || name.chars().count() > 64 {
                return Err(AppError::Message("relay.token_name_invalid".into()));
            }
            obj.insert("name".into(), Value::String(name));
        }
        if let Some(group) = patch.group {
            obj.insert("group".into(), Value::String(group));
        }
        if let Some(expired_time) = patch.expired_time {
            obj.insert("expired_time".into(), Value::from(expired_time));
        }
        if matches!(patch.unlimited_quota, Some(false)) && patch.remain_quota.is_none() {
            let existing_remain = obj
                .get("remain_quota")
                .and_then(|value| value.as_i64())
                .unwrap_or(0);
            if existing_remain <= 0 {
                return Err(AppError::Message("relay.token_quota_invalid".into()));
            }
        }
        if let Some(unlimited) = patch.unlimited_quota {
            obj.insert("unlimited_quota".into(), Value::Bool(unlimited));
            if unlimited {
                obj.insert("remain_quota".into(), Value::from(0));
            }
        }
        if let Some(remain_quota) = patch.remain_quota {
            obj.insert("remain_quota".into(), Value::from(remain_quota));
        }
        if let Some(enabled) = patch.model_limits_enabled {
            obj.insert("model_limits_enabled".into(), Value::Bool(enabled));
            if !enabled {
                obj.insert("model_limits".into(), Value::String(String::new()));
            }
        }
        if let Some(ref model_limits) = patch.model_limits {
            obj.insert("model_limits".into(), Value::String(model_limits.join(",")));
        }
        if let Some(status) = patch.status {
            obj.insert("status".into(), Value::from(status));
        }
        let effective_limits_enabled = patch
            .model_limits_enabled
            .or_else(|| obj.get("model_limits_enabled").and_then(|v| v.as_bool()))
            .unwrap_or(false);
        let effective_limits = patch
            .model_limits
            .as_ref()
            .map(|items| !items.is_empty())
            .unwrap_or_else(|| {
                obj.get("model_limits")
                    .and_then(|v| v.as_str())
                    .map(|raw| !raw.trim().is_empty())
                    .unwrap_or(false)
            });
        if effective_limits_enabled && !effective_limits {
            return Err(AppError::Message("relay.token_model_limits_invalid".into()));
        }
        client
            .update_token(token)
            .await
            .map_err(|error| authenticated_error(state, &account, error))
    }

    /// 吊销一把令牌（第三方应用接入用）。
    pub async fn delete_api_token(state: &AppState, id: i64) -> Result<(), AppError> {
        let account = require_account(state)?;
        let client = RelayClient::for_account(&account);
        client
            .delete_token(id)
            .await
            .map_err(|error| authenticated_error(state, &account, error))
    }

    /// 将某个 relay 目标切回官方 provider，并清除该目标的 Relay 应用标记。
    /// Claude 是双写面：CLI 与 Desktop 都恢复官方后才算完成。
    pub async fn restore_official(
        state: &AppState,
        target: &str,
    ) -> Result<RelayAccountInfo, AppError> {
        let account = require_account(state)?;
        let proxy_app = match target {
            "claude" => AppType::Claude,
            "codex" => AppType::Codex,
            "gemini" => AppType::Gemini,
            "grok" => AppType::GrokBuild,
            _ => return Err(AppError::Message("relay.invalid_target".into())),
        };
        // 接管中直接切官方会被安全门拦住；先按用户明确动作关闭该端接管，
        // 让代理层先恢复备份，再把当前供应商切到官方。
        if state.db.proxy_takeover_enabled(proxy_app.as_str()) {
            state
                .proxy_service
                .set_takeover_for_app(proxy_app.as_str(), false)
                .await
                .map_err(AppError::Message)?;
        }
        let switches: Vec<(AppType, &'static str)> = match target {
            "claude" => vec![
                (AppType::Claude, "claude-official"),
                (AppType::ClaudeDesktop, "claude-desktop-official"),
            ],
            "codex" => vec![(AppType::Codex, "codex-official")],
            "gemini" => vec![(AppType::Gemini, "gemini-official")],
            "grok" => vec![(AppType::GrokBuild, "grokbuild-official")],
            _ => unreachable!(),
        };
        for (app_type, provider_id) in switches {
            state
                .db
                .ensure_official_seed_by_id(provider_id, app_type.clone())?;
            crate::services::provider::ProviderService::switch(state, app_type, provider_id)?;
        }
        let updated = Self::commit_session_update(state, &account, |current| {
            let removed = current.applied_models.remove(target);
            if let Some(removed) = removed {
                let still_applied_elsewhere = current.applied_models.values().any(|applied| {
                    applied.group == removed.group && applied.model == removed.model
                });
                if !still_applied_elsewhere
                    && current.last_applied.as_ref().is_some_and(|applied| {
                        applied.group == removed.group && applied.model == removed.model
                    })
                {
                    current.last_applied = None;
                }
            }
            current.updated_at = now_ts();
        })?;
        Ok(updated.to_info())
    }

    // ── 钱包、充值与中转站账单 ────────────────────────────────

    pub async fn topup_info(state: &AppState) -> Result<RelayTopupInfo, AppError> {
        let account = require_account(state)?;
        let client = RelayClient::for_account(&account);
        let raw = client
            .topup_info()
            .await
            .map_err(|error| authenticated_error(state, &account, error))?;
        Ok(parse_topup_info(&raw))
    }

    pub async fn topup_quote(
        state: &AppState,
        method: &str,
        amount: f64,
    ) -> Result<RelayTopupQuote, AppError> {
        let account = require_account(state)?;
        let client = RelayClient::for_account(&account);
        let raw = client
            .topup_quote(method, amount)
            .await
            .map_err(|error| authenticated_error(state, &account, error))?;
        Ok(parse_topup_quote(&raw, amount))
    }

    pub async fn create_topup_payment(
        state: &AppState,
        method: &str,
        amount: f64,
        client_request_id: &str,
    ) -> Result<RelayTopupOrder, AppError> {
        static PAYMENT_GATE: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();
        let _permit = PAYMENT_GATE
            .get_or_init(|| tokio::sync::Mutex::new(()))
            .try_lock()
            .map_err(|_| AppError::Message("relay.busy".into()))?;
        if !matches!(method, "wxpay" | "alipay") {
            return Err(AppError::Message("relay.invalid_payment_method".into()));
        }
        let account = require_account(state)?;
        let client = RelayClient::for_account(&account);
        let info = parse_topup_info(&client.topup_info().await?);
        let preset_hit = info.amount_options.iter().any(|a| a.amount == amount);
        // 预设金额之外允许自定义整数金额（与站点网页端"自定义金额"一致），下限取 min_amount
        let custom_ok = amount.fract() == 0.0 && amount >= info.min_amount.unwrap_or(1.0);
        if !info.enabled
            || !info.pay_methods.iter().any(|m| m.id == method && m.enabled)
            || !(preset_hit || custom_ok)
        {
            return Err(AppError::Message("relay.invalid_amount".into()));
        }
        let raw = client
            .create_topup_payment(method, amount, client_request_id)
            .await
            .map_err(|error| authenticated_error(state, &account, error))?;
        let (trade, html) = super::checkout::form(&raw)?;
        let mut order = parse_topup_order(&raw, Some(method), Some(amount), &account.base_url)
            .ok_or_else(|| AppError::Message("relay.topup_response_invalid".to_string()))?;
        order.trade_no = Some(trade);
        order.status = "pending".into();
        order.checkout_url = Some(super::checkout::serve(html)?);
        Ok(order)
    }

    pub async fn topup_history(
        state: &AppState,
        page: u32,
        page_size: u32,
    ) -> Result<RelayTopupHistory, AppError> {
        let account = require_account(state)?;
        let client = RelayClient::for_account(&account);
        let raw = client
            .topup_history(page, page_size)
            .await
            .map_err(|error| authenticated_error(state, &account, error))?;
        Ok(parse_topup_history(&raw))
    }

    /// 兑换码兑换额度（new-api `POST /api/user/topup {key}`）。
    /// 返回兑换到账的配额值——站点响应 data 通常是数字（额度）。
    pub async fn redeem_code(state: &AppState, key: &str) -> Result<Option<f64>, AppError> {
        let key = key.trim();
        if key.is_empty() || key.len() > 128 {
            return Err(AppError::Message("relay.redeem_key_invalid".into()));
        }
        let account = require_account(state)?;
        let client = RelayClient::for_account(&account);
        let raw = client
            .redeem_code(key)
            .await
            .map_err(|error| authenticated_error(state, &account, error))?;
        let credited = payload(&raw)
            .as_f64()
            .or_else(|| payload(&raw).get("quota").and_then(|v| v.as_f64()));
        Ok(credited)
    }

    /// 充值记录 = 到账日志（type=1，与站点"充值记录"同源）∪ 未完结支付订单。
    /// 已支付订单若在日志中出现（内容含单号）则以日志为准去重；日志接口失败
    /// 时退化为仅订单列表，保证页面不至空白。
    pub async fn recharge_history(
        state: &AppState,
        page: u32,
        page_size: u32,
    ) -> Result<RelayRechargeHistory, AppError> {
        let account = require_account(state)?;
        let client = RelayClient::for_account(&account);
        let orders_raw = client
            .topup_history(page, page_size)
            .await
            .map_err(|error| authenticated_error(state, &account, error))?;
        // 充值相关日志分类型拉取：1=到账（支付回调/兑换码）、3=管理员调整、6=退款。
        // 每类取第一页 100 条；个别类型失败降级忽略，保证页面不至空白。
        let mut log_entries: Vec<Value> = Vec::new();
        let mut fetched_counts: Vec<String> = Vec::new();
        for log_type in [1u32, 3, 6] {
            match client.recharge_logs(log_type, 1, 100).await {
                Ok(raw) => {
                    let root = payload(&raw);
                    let items = value_array(root, &["items", "data", "records", "list"]);
                    let count = items.map(|v| v.len()).unwrap_or(0);
                    fetched_counts.push(format!("t{log_type}={count}"));
                    if let Some(items) = items {
                        log_entries.extend(items.iter().cloned());
                    }
                }
                Err(error) => {
                    if is_auth_error(&error) {
                        return Err(authenticated_error(state, &account, error));
                    }
                    fetched_counts.push(format!("t{log_type}=err"));
                    log::warn!("充值日志 type={log_type} 拉取失败，忽略该类来源: {error:?}");
                }
            }
        }
        log::info!("recharge logs fetched: {}", fetched_counts.join(","));
        Ok(merge_recharge_history(&orders_raw, &log_entries))
    }

    pub async fn usage_models(
        state: &AppState,
        query: RelayUsageQuery,
    ) -> Result<RelayUsageModels, AppError> {
        let account = require_account(state)?;
        let client = RelayClient::for_account(&account);
        let raw = client.usage_models(&query).await.map_err(|error| {
            usage_contract_error(state, &account, error, "relay.usage_models_not_ready")
        })?;
        let mut models = parse_usage_models(&raw, &query)
            .ok_or_else(|| AppError::Message("relay.usage_models_not_ready".to_string()))?;
        let detail_query = usage_bucket_query(&models, &query);
        // 脱敏计数日志：只落行数与时间戳范围，不落任何内容字段
        log::info!(
            "usage models parsed: {} models, {} buckets; detail window {}..{}",
            models.items.len(),
            models.buckets.len(),
            detail_query.start,
            detail_query.end
        );
        match tokio::time::timeout(
            // 明细要逐页拉取整个窗口的消费日志（数千行=几十页），
            // 30s 会在翻页中途掐掉 future——没有任何日志留下。
            std::time::Duration::from_secs(150),
            client.usage_details(&detail_query),
        )
        .await
        {
            Ok(Ok(details)) => enrich_usage_details(&mut models, &details),
            Ok(Err(error)) if error.to_string() == "relay.usage_details_incomplete" => {
                models.details_status = "incomplete".into();
            }
            _ => models.details_status = "failed".into(),
        }
        Ok(models)
    }

    // ── 一键应用 ────────────────────────────────────────────

    /// 点击模型 → 建/取分组令牌 → 统一供应商 → 下发全部启用应用
    pub async fn apply_model(
        state: &AppState,
        group: &str,
        model: &str,
        target_apps: Option<&[String]>,
        claude_surface: Option<&str>,
        progress: impl Fn(&str, Option<&str>) + Send + Sync + 'static,
    ) -> Result<Vec<RelayApplyResult>, AppError> {
        let claude_surface = ClaudeWriteSurface::parse(claude_surface)?;
        let _permit = apply_gate().try_enter()?;
        // 应用前先机会性续期：JWT 临期时在这里换新，避免同步链第一跳
        // 就撞 401——mutation 不像查询能静默重取，失败就是用户可见的"应用失败"。
        Self::ensure_fresh_session(state).await;
        let mut account = require_account(state)?;
        resolve_apply_targets(&account.apply_apps, target_apps)?;
        let client = RelayClient::for_account(&account);

        // 1. 确保分组专用令牌，取完整 sk- key
        progress("preparing", None);
        let key = ensure_group_token(state, &client, &mut account, group).await?;
        let prepared_token = account.group_tokens.get(group).cloned();
        let expected = account.clone();
        account = Self::commit_session_update(state, &expected, |current| {
            if let Some(token) = prepared_token {
                current.group_tokens.insert(group.to_string(), token);
            }
        })?;
        let targets = resolve_apply_targets(&account.apply_apps, target_apps)?;

        // 拉全组模型给会话端选择器（Desktop 菜单 / Codex model_catalog_json 一次
        // 给全）；拉取失败时按「目录最后可用缓存 → 上次已存清单 → 单模型」回退，
        // 绝不用一个模型覆盖掉已有清单——应用端不替用户收窄可选项。
        let previous_models: Vec<String> = state
            .db
            .get_universal_provider(&format!("{UNIVERSAL_ID_PREFIX}{group}"))
            .ok()
            .flatten()
            .and_then(|u| u.models.codex)
            .and_then(|c| c.model_list)
            .unwrap_or_default();
        let fetched = match client.models_by_group().await {
            Ok(mut by_group) => by_group
                .remove(group)
                .map(|items| items.into_iter().map(|m| m.id).collect::<Vec<_>>()),
            Err(e) => {
                log::warn!(
                    "[Relay] group model list fetch failed, keeping last known model list: {e}"
                );
                None
            }
        };
        let cached: Vec<String> = crate::services::route_templates::cached_relay_groups(&state.db)
            .into_iter()
            .find(|g| g.group == group)
            .map(|g| g.models.into_iter().map(|m| m.id).collect())
            .unwrap_or_default();
        let group_models = resolve_group_models(fetched, cached, previous_models, model);

        // 2-4. DB 与 live 文件写入放到阻塞线程（switch 内含 fs IO 与代理锁）
        let state2 = state.clone();
        let group_owned = group.to_string();
        let model_owned = model.to_string();
        tauri::async_runtime::spawn_blocking(move || {
            apply_model_blocking(
                &state2,
                &mut account,
                &group_owned,
                &model_owned,
                &key,
                targets,
                group_models,
                claude_surface,
                &progress,
            )
        })
        .await
        .map_err(|e| AppError::Message(format!("应用任务执行失败: {e}")))?
    }

    /// 确保中转分组在指定应用端物化为线路并返回 child_id。
    /// 已物化（universal 存在）→ 仅重新同步，不触网、不重复建令牌；
    /// 未物化 → 确保 `<group>` 令牌（复用 `relaydesk-<group>`）+ 建统一
    /// 供应商（仅启用目标端）→ 同步。不切当前供应商、不写 live config。
    pub async fn ensure_group_lane(
        state: &AppState,
        group: &str,
        app_type: AppType,
    ) -> Result<String, AppError> {
        let universal_id = format!("{UNIVERSAL_ID_PREFIX}{group}");
        // 无论线路是否已物化都先确保令牌：缓存命中零网络成本；key 在站内
        // 被删/禁用（探测确认后本地已丢弃）时此处重建——已物化线路也必须
        // 换上新 key，否则「点使用自愈」对已物化分组是空话。
        let mut account = require_account(state)?;
        let client = RelayClient::for_account(&account);
        let key = ensure_group_token(state, &client, &mut account, group).await?;
        let prepared = account.group_tokens.get(group).cloned();
        let account = Self::commit_session_update(state, &account, |current| {
            if let Some(token) = prepared {
                current.group_tokens.insert(group.to_string(), token);
            }
        })?;

        if let Some(mut existing) = state.db.get_universal_provider(&universal_id)? {
            // 线路已存在：key 轮换（重建）后同步更新，base_url 以账号当前值为准
            let changed = existing.api_key != key || existing.base_url != account.base_url;
            if changed {
                existing.api_key = key.clone();
                existing.base_url = account.base_url.clone();
                ProviderService::upsert_universal(state, existing)?;
            }
        } else {
            let mut universal = UniversalProvider::new(
                universal_id.clone(),
                format!("中转站 · {group}"),
                "newapi".to_string(),
                account.base_url.clone(),
                key,
            );
            // 仅为目标端启用——分组只物化到它被加入的那张卡
            universal.apps.claude = app_type == AppType::Claude;
            universal.apps.codex = app_type == AppType::Codex;
            universal.apps.gemini = app_type == AppType::Gemini;
            universal.apps.grok = app_type == AppType::GrokBuild;
            ProviderService::upsert_universal(state, universal)?;
        }
        ProviderService::sync_universal_to_app(state, &universal_id, app_type)
    }

    /// 修复类功能（如 Codex 生图）在尚未应用任何模型时的凭据来源：
    /// 登录账号 base_url + 确保 `<group>` 分组令牌存在，返回 (base_url, sk- key)。
    /// 与 apply_model 的取 key 路径一致——复用已有 `relaydesk-<group>` 令牌，不重复建。
    pub async fn ensure_repair_credentials(
        state: &AppState,
        group: &str,
    ) -> Result<(String, String), AppError> {
        let mut account = require_account(state)?;
        let client = RelayClient::for_account(&account);
        let key = ensure_group_token(state, &client, &mut account, group).await?;
        let prepared = account.group_tokens.get(group).cloned();
        let account = Self::commit_session_update(state, &account, |current| {
            if let Some(token) = prepared {
                current.group_tokens.insert(group.to_string(), token);
            }
        })?;
        Ok((account.base_url.clone(), key))
    }
}

/// 确保 `relaydesk-<group>` 令牌存在并返回完整 key
async fn ensure_group_token(
    state: &AppState,
    client: &RelayClient,
    account: &mut RelayAccount,
    group: &str,
) -> Result<String, AppError> {
    if let Some(t) = account.group_tokens.get(group) {
        if !t.key.is_empty() {
            return Ok(t.key.clone());
        }
    }

    let name = format!("{TOKEN_NAME_PREFIX}{group}");
    let tokens = client
        .list_tokens()
        .await
        .map_err(|error| authenticated_error(state, account, error))?;
    // 只复用可用状态的令牌：2=禁用/3=过期/4=额度耗尽都不该再取——
    // 否则拿到的还是死 key（0 兜底老版本不返回该字段的场景）。
    let usable = |t: &crate::relay::RelayToken| t.status <= 1;
    let existing = tokens
        .iter()
        .filter(|t| t.name == name && usable(t))
        .max_by_key(|t| t.created_time)
        .map(|t| t.id);

    let token_id = match existing {
        Some(id) => id,
        None => {
            client
                .create_token(RelayClient::default_token_payload(&name, group))
                .await
                .map_err(|error| authenticated_error(state, account, error))?;
            client
                .list_tokens()
                .await
                .map_err(|error| authenticated_error(state, account, error))?
                .iter()
                .filter(|t| t.name == name && usable(t))
                .max_by_key(|t| t.created_time)
                .map(|t| t.id)
                .ok_or_else(|| AppError::Message(format!("创建令牌 {name} 后未找到")))?
        }
    };

    let key = client
        .get_token_key(token_id)
        .await
        .map_err(|error| authenticated_error(state, account, error))?;
    account.group_tokens.insert(
        group.to_string(),
        RelayGroupToken {
            token_id,
            key: key.clone(),
        },
    );
    Ok(key)
}

/// 判定是否为可清扫的过期探测残留：名称必须精确匹配本端命名格式
/// `rd-probe-<hex>`（不误伤用户自命名令牌）；created_time 是 Unix 秒、
/// 超过 5 分钟才算残留——进行中的并发探测绝不被清扫；created_time
/// 解析不到（0）宁可漏删也不能误删。
fn is_stale_probe_token(name: &str, created_time_secs: i64, now_secs: i64) -> bool {
    const MAX_AGE_SECS: i64 = 300;
    let Some(suffix) = name.strip_prefix("rd-probe-") else {
        return false;
    };
    if suffix.is_empty() || !suffix.chars().all(|c| c.is_ascii_hexdigit()) {
        return false;
    }
    created_time_secs > 0 && created_time_secs < now_secs - MAX_AGE_SECS
}

/// 清掉过期的 `rd-probe-*` 残留令牌——正常路径用后已删，这里兜住删除
/// 失败/进程被杀的漏网令牌。
async fn sweep_stale_probe_tokens(client: &RelayClient) {
    let Ok(tokens) = client.list_tokens().await else {
        return;
    };
    let now_secs = now_ts() / 1000;
    for token in tokens
        .iter()
        .filter(|t| is_stale_probe_token(&t.name, t.created_time, now_secs))
    {
        if let Err(e) = client.delete_token(token.id).await {
            log::warn!("[Relay] 残留探测令牌 {} 清除失败: {e}", token.id);
        }
    }
}

/// 临时探测令牌：`rd-probe-<ts>` 名建到目标分组，返回 (token_id, key)。
/// 只用于分组深测——调用方负责用完 `delete_token` 吊销，不留凭据残迹。
async fn create_probe_token(
    state: &AppState,
    client: &RelayClient,
    account: &RelayAccount,
    group: &str,
) -> Result<(i64, String), AppError> {
    // 纳秒级命名：并发两次探测不能同名（否则 id 取 max 拿错令牌，
    // 先建的令牌必然残留、后建的会被别人删掉）。
    let name = format!(
        "rd-probe-{:x}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or_default()
    );
    // 探测令牌与常驻 lane 令牌不同载荷：15 分钟自毁 + 非无限额度兜底。
    // 正常路径用后即时删除；即便删除失败、进程被杀、sweep 漏网，
    // 服务端到期自动失效——中转站控制台不会长期挂着一把可用的裸 key。
    let payload = serde_json::json!({
        "name": name,
        "expired_time": now_ts() / 1000 + 900,
        "unlimited_quota": true,
        "model_limits_enabled": false,
        "group": group,
    });
    client
        .create_token(payload)
        .await
        .map_err(|error| authenticated_error(state, account, error))?;
    let resolved = async {
        let id = client
            .list_tokens()
            .await
            .map_err(|error| authenticated_error(state, account, error))?
            .into_iter()
            .filter(|t| t.name == name && t.group == group)
            .map(|t| t.id)
            .max()
            .ok_or_else(|| AppError::Message("创建探测令牌后未找到".into()))?;
        let key = client
            .get_token_key(id)
            .await
            .map_err(|error| authenticated_error(state, account, error))?;
        Ok::<(i64, String), AppError>((id, key))
    }
    .await;
    let Err(error) = resolved else {
        return resolved;
    };
    // 建成功但取 id/key 失败：unlimited_quota 令牌已在服务端存在，
    // 尽力找回并删除防半成品泄漏；删不干净交给 sweep 兜底。
    if let Ok(tokens) = client.list_tokens().await {
        for t in tokens
            .into_iter()
            .filter(|t| t.name == name && t.group == group)
        {
            let _ = client.delete_token(t.id).await;
        }
    }
    Err(error)
}

/// 由 relay base_url 推导 chat/completions 端点（base 已带 /v1 时不重复补）。
fn chat_completions_url(base_url: &str) -> String {
    let base = base_url.trim().trim_end_matches('/');
    if base.ends_with("/v1") {
        format!("{base}/chat/completions")
    } else {
        format!("{base}/v1/chat/completions")
    }
}

/// 深测单个模型：一次真实补全请求（max_tokens=1）。
/// 中转站把"目录在列但渠道死"报成业务 error 字段（unknown provider /
/// No permission），HTTP 非 2xx 与超时各自归类。
async fn probe_one_model(url: &str, key: &str, model: &str) -> Result<(), String> {
    let resp = crate::proxy::http_client::get()
        .post(url)
        .bearer_auth(key)
        .json(&json!({
            "model": model,
            "max_tokens": 1,
            "messages": [{"role": "user", "content": "hi"}],
        }))
        .timeout(std::time::Duration::from_secs(20))
        .send()
        .await
        .map_err(|e| format!("请求失败: {e}"))?;
    let status = resp.status();
    let body = resp.json::<Value>().await.unwrap_or(Value::Null);
    if let Some(msg) = body
        .get("error")
        .and_then(|e| e.get("message"))
        .and_then(|m| m.as_str())
    {
        return Err(msg.chars().take(160).collect());
    }
    if !status.is_success() {
        return Err(format!("HTTP {status}"));
    }
    Ok(())
}

/// 会话端可选清单：实时拉取 → 目录最后可用缓存 → 上次已存清单 → 单模型。
/// 任一级非空即用（并补上本次应用模型）；绝不把已有清单缩成一个模型——
/// 应用端只负责默认值，可选项交给用户在会话端自己挑。
fn resolve_group_models(
    fetched: Option<Vec<String>>,
    cached: Vec<String>,
    previous: Vec<String>,
    model: &str,
) -> Vec<String> {
    let mut ids = fetched
        .filter(|ids| !ids.is_empty())
        .or_else(|| (!cached.is_empty()).then_some(cached))
        .or_else(|| (!previous.is_empty()).then_some(previous))
        .unwrap_or_default();
    if !ids.iter().any(|id| id == model) {
        ids.push(model.to_string());
    }
    let mut seen = std::collections::HashSet::new();
    ids.retain(|id| !id.trim().is_empty() && seen.insert(id.clone()));
    ids
}

/// 阻塞段：upsert 统一供应商 → 同步 → 逐应用 switch
#[allow(clippy::too_many_arguments)]
fn apply_model_blocking(
    state: &AppState,
    account: &mut RelayAccount,
    group: &str,
    model: &str,
    key: &str,
    targets: Vec<AppType>,
    group_models: Vec<String>,
    claude_surface: ClaudeWriteSurface,
    progress: &(dyn Fn(&str, Option<&str>) + Send + Sync),
) -> Result<Vec<RelayApplyResult>, AppError> {
    let universal_id = format!("{UNIVERSAL_ID_PREFIX}{group}");

    // 复用已有统一供应商的用户自定义（模型档位/推理强度/图标等）
    let mut universal = state
        .db
        .get_universal_provider(&universal_id)?
        .unwrap_or_else(|| {
            UniversalProvider::new(
                universal_id.clone(),
                format!("中转站 · {group}"),
                "newapi".to_string(),
                account.base_url.clone(),
                key.to_string(),
            )
        });
    universal.base_url = account.base_url.clone();
    universal.api_key = key.to_string();
    // 只增不删：本次 apply 的目标端打开对应 app 开关；不在目标里的 app
    // 保持原值——「这次没勾」只是本次不往它写，不等于移除它已应用的线路。
    // 若用 apply_apps 整体覆盖，针对单端的 apply 会把其他端开关写成
    // false，之后 sync_universal_to_apps 会物理删除那端的子线路
    // （「给 codex 应用后 claude 的模型没了」的实锤 bug）。
    universal.apps.claude |= targets.contains(&AppType::Claude);
    universal.apps.codex |= targets.contains(&AppType::Codex);
    universal.apps.gemini |= targets.contains(&AppType::Gemini);
    universal.apps.grok |= targets.contains(&AppType::GrokBuild);

    // Only this request's targets receive the selected model. A targeted retry
    // must not rewrite another app's child on the shared parent.
    if targets.contains(&AppType::Claude) {
        let m = universal
            .models
            .claude
            .get_or_insert_with(ClaudeModelConfig::default);
        m.model = Some(model.to_string());
    }
    if targets.contains(&AppType::Codex) {
        let m = universal
            .models
            .codex
            .get_or_insert_with(CodexModelConfig::default);
        m.model = Some(model.to_string());
        // 组内模型全集进 modelCatalog → 目录文件 → 会话端逐条自选
        // （与 Claude Desktop inferenceModels 全量下发同语义）
        m.model_list = Some(group_models.clone());
    }
    if targets.contains(&AppType::Gemini) {
        let m = universal
            .models
            .gemini
            .get_or_insert_with(GeminiModelConfig::default);
        m.model = Some(model.to_string());
    }
    if targets.contains(&AppType::GrokBuild) {
        let m = universal
            .models
            .grok
            .get_or_insert_with(GrokRelayModel::default);
        m.model = Some(model.to_string());
    }

    ProviderService::upsert_universal(state, universal)?;

    let expected_session = account.clone();
    let results = run_target_plan(account, targets, group, model, |app_type| {
        let app = relay_app_id(&app_type).to_string();
        let write_cli = app_type != AppType::Claude || claude_surface.writes_cli();
        progress("syncing", Some(relay_app_id(&app_type)));
        let attempt = (|| {
            let latest = require_account(state)?;
            if !same_active_session(&latest, &expected_session) {
                return Err(AppError::Message("relay.session_expired".to_string()));
            }
            resolve_apply_targets(&latest.apply_apps, Some(std::slice::from_ref(&app)))?;
            let app_str = app_type.as_str().to_string();
            let child_id = ProviderService::sync_universal_to_app_with_live_projection(
                state,
                &universal_id,
                app_type.clone(),
                write_cli,
            )?;
            let current = crate::settings::get_effective_current_provider(&state.db, &app_type)?;
            if write_cli && current.as_deref() != Some(child_id.as_str()) {
                ProviderService::switch(state, app_type, &child_id)?;
            }
            // R1：应用已接管时把本次 apply 的分组 provider 置顶入队——
            // 队列非空时代理请求只走队首，不入队的切组对接管流量不生效。
            if state.db.proxy_takeover_enabled(&app_str) {
                if let Err(e) = state.db.promote_failover_queue_front(&app_str, &child_id) {
                    log::warn!("[Relay] apply enqueue {child_id} to failover front failed: {e}");
                }
            }
            Ok::<String, AppError>(child_id)
        })();

        match attempt {
            Ok(child_id) => {
                let mut surface_ok = true;
                if app == "claude" {
                    if write_cli {
                        // 复刻 cc-switch 的"跳过登录"门卡并补强：primaryApiKey 同时写
                        // ~/.claude/config.json（cc-switch 旧位置）与 ~/.claude.json
                        // （新版 Claude Code 的实际读取点），再加 hasCompletedOnboarding。
                        // 均为增量写入，保留用户其它字段；失败不阻断应用结果。
                        if let Err(e) = crate::claude_plugin::write_claude_config() {
                            log::warn!("[Relay] claude config.json seed failed: {e}");
                        }
                        if let Err(e) = crate::claude_mcp::set_primary_api_key() {
                            log::warn!("[Relay] claude .claude.json key seed failed: {e}");
                        }
                        if let Err(e) = crate::claude_mcp::set_has_completed_onboarding() {
                            log::warn!("[Relay] claude onboarding-skip seed failed: {e}");
                        }
                    }
                    if claude_surface.writes_desktop() {
                        surface_ok = seed_claude_desktop_gateway(
                            state,
                            group,
                            &group_models,
                            &expected_session.base_url,
                            key,
                        );
                    }
                }
                RelayApplyResult {
                    app,
                    ok: surface_ok,
                    provider_id: surface_ok.then_some(child_id),
                    error: (!surface_ok).then(|| "relay.sync_failed".to_string()),
                }
            }
            Err(_) => {
                log::warn!("RelayDesk 同步 {app} 失败");
                RelayApplyResult {
                    app,
                    ok: false,
                    provider_id: None,
                    error: Some("relay.sync_failed".to_string()),
                }
            }
        }
    });

    let any_success = results.iter().any(|result| result.ok);
    let applied = account.last_applied.clone();
    let applied_models = account.applied_models.clone();
    RelayService::commit_session_update(state, &expected_session, move |current| {
        if any_success {
            current.last_applied = applied;
            current.applied_models = applied_models;
            current.updated_at = now_ts();
        }
    })?;

    Ok(results)
}

// ── 工具 ────────────────────────────────────────────────────

/// Claude Desktop 3P 网关模式：写 deploymentMode=3p + configLibrary profile，
/// inferenceGatewayBaseUrl 直指中转站——这是 cc-switch 让 Claude.app 免登录的
/// 真正机制（1p 模式才走 Anthropic 账号门）。全新安装的桌面端因此开箱即用。
/// 不合规模型名仅记 warn，绝不阻断 CLI 的 apply 结果。
fn seed_claude_desktop_gateway(
    state: &AppState,
    group: &str,
    models: &[String],
    base_url: &str,
    key: &str,
) -> bool {
    // cc-switch 等价行为：/v1/models 按 key 返回真正可服务集合——pricing 里的
    // 模型名上游可能路由不通（Kiro 组的 haiku-4.5），写入必炸 Desktop 校验。
    // spawn_blocking 线程没有 tokio 上下文，必须用 tauri 的 runtime block_on。
    let servable = tauri::async_runtime::block_on(
        crate::claude_desktop_config::fetch_servable_models(base_url, key),
    )
    .map_err(|e| log::warn!("[Relay] desktop servable-model fetch failed: {e}"))
    .ok();
    let (models, dropped) =
        crate::claude_desktop_config::filter_servable_models(models, servable.as_deref());
    if !dropped.is_empty() {
        log::warn!(
            "[Relay] desktop profile dropped unservable models: {}",
            dropped.join(", ")
        );
    }
    match crate::claude_desktop_config::apply_relay_gateway(
        &state.db,
        &format!("中转站 · {group}"),
        &models,
        base_url,
        key,
    ) {
        Ok(()) => {
            log::info!(
                "[Relay] claude desktop 3p gateway profile written ({} models)",
                models.len()
            );
            true
        }
        Err(e) => {
            log::warn!("[Relay] claude desktop profile write failed: {e}");
            false
        }
    }
}

fn require_account(state: &AppState) -> Result<RelayAccount, AppError> {
    state
        .relay_session
        .read()
        .map_err(|_| AppError::Message("relay.session_lock_failed".into()))?
        .clone()
        .filter(|a| !a.access_token.is_empty())
        .ok_or_else(|| {
            AppError::localized(
                "relay.not_logged_in",
                "未登录中转站，请先登录",
                "Not logged in to the relay instance.",
            )
        })
}

fn session_expired_error() -> AppError {
    AppError::Message("relay.session_expired".to_string())
}

/// 到期前多少秒触发机会性续期。JWT 服务端 TTL 15min，后台巡检 60s 一轮，
/// margin 必须大于巡检周期，令牌才能保证在到期前被换掉。
const SESSION_RENEW_MARGIN_SECS: i64 = 240;

/// 解析 JWT payload 的 exp（秒级 unix）。非三段式/无 exp 的令牌
/// （系统访问令牌、PAT）返回 None——那些是长效凭据，不需要续期。
fn jwt_expiry_ts(token: &str) -> Option<i64> {
    use base64::Engine;
    let payload = token.split('.').nth(1)?;
    let decoded = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(payload)
        .ok()?;
    let value: Value = serde_json::from_slice(&decoded).ok()?;
    value.get("exp")?.as_i64()
}

/// JWT 在 margin 秒内到期（或已到期）且有刷新凭据 => 值得机会性续期。
fn session_needs_renewal(account: &RelayAccount, now_secs: i64) -> bool {
    if account.session_cookie.trim().is_empty() || account.access_token.is_empty() {
        return false;
    }
    match jwt_expiry_ts(&account.access_token) {
        Some(exp) => exp - now_secs < SESSION_RENEW_MARGIN_SECS,
        // 非 JWT 形态 = 长效凭据（系统令牌/PAT），无需续期
        None => false,
    }
}

fn same_active_session(left: &RelayAccount, right: &RelayAccount) -> bool {
    if left.base_url != right.base_url || left.access_token.is_empty() {
        return false;
    }
    match (left.user_id, right.user_id) {
        (Some(left_id), Some(right_id)) => {
            left_id == right_id && left.access_token == right.access_token
        }
        (None, None) => left.username == right.username && left.access_token == right.access_token,
        _ => false,
    }
}

fn is_auth_error(error: &AppError) -> bool {
    matches!(
        error,
        AppError::HttpStatus {
            status: 401 | 403,
            ..
        }
    )
}

/// 静默重建登录失败的熔断分类。两个方向都不能错：
/// 把风控/人机验证挑战当凭据死亡 = 永久废掉"记住密码"（挑战是环境状态，
/// 用户在浏览器侧通过后即解除）；把真密码错误当瞬时失败 = 每 10 分钟
/// 一次的自动重试持续锤击登录端点，反而触发风控锁定账号。
#[derive(Debug, PartialEq, Eq)]
enum ReloginFailure {
    /// 凭据被确定性拒绝（密码错误/账号禁用封禁）：永久熔断直至手动登录覆盖。
    Definitive,
    /// 传输失败/5xx/未知：10 分钟冷却。
    Transient,
    /// 风控/人机验证挑战：环境性阻断，30 分钟冷却，绝不永久熔断。
    RiskControl,
}

fn classify_relogin_failure(error: &AppError) -> ReloginFailure {
    let text = match error {
        AppError::HttpStatus { body, .. } => body.clone(),
        AppError::Message(msg) => msg.clone(),
        _ => String::new(),
    };
    let lower = text.to_lowercase();
    // 验证挑战优先于一切状态码判决：403/401 都可能只是验证前置。
    if text.contains("安全验证")
        || text.contains("人机验证")
        || text.contains("风控")
        || lower.contains("captcha")
        || lower.contains("turnstile")
        || lower.contains("verification required")
    {
        return ReloginFailure::RiskControl;
    }
    // 确定性凭据拒绝。new-api 各分支形态不一：HTTP 401/403 报文、
    // 或 HTTP 200 + {"success":false,"message":"用户名或密码错误"}（
    // 经信封解包后只是 AppError::Message）——必须按消息内容识别，
    // 否则错误密码永远走不到永久熔断。
    if text.contains("密码")
        || text.contains("用户名")
        || text.contains("用户不存在")
        || text.contains("禁用")
        || text.contains("封禁")
        || lower.contains("password")
        || lower.contains("credential")
        || lower.contains("banned")
        || lower.contains("disabled")
    {
        return ReloginFailure::Definitive;
    }
    // 无报文细节的裸 401/403：登录端点上几乎总是凭据判决。
    if is_auth_error(error) {
        return ReloginFailure::Definitive;
    }
    ReloginFailure::Transient
}

/// Clear only the credential session that actually received 401/403. A newer
/// same-user login is protected by the DAO's exact-session comparison.
/// 带刷新凭据的会话：单次 401（新模型 15min JWT 到期是常态）不立即销毁——
/// 返回 refresh_pending 交 refresh_account 权威探测判死/救活。
fn authenticated_error(state: &AppState, expected: &RelayAccount, error: AppError) -> AppError {
    if !is_auth_error(&error) {
        return error;
    }
    if !expected.session_cookie.is_empty() {
        return AppError::Message("relay.session_refresh_pending".to_string());
    }
    // 无刷新凭据（PAT/纯令牌会话）：403 = scope 不足，非会话死亡，原样上抛；
    // 401 = 凭据确死，销毁会话。
    if let AppError::HttpStatus { status: 403, .. } = &error {
        return error;
    }
    if let Ok(mut session) = state.relay_session.write() {
        if session
            .as_ref()
            .is_some_and(|current| current.access_token == expected.access_token)
        {
            session.take();
        }
    }
    session_expired_error()
}

fn usage_contract_error(
    state: &AppState,
    expected: &RelayAccount,
    error: AppError,
    unavailable_key: &str,
) -> AppError {
    if is_auth_error(&error) {
        return authenticated_error(state, expected, error);
    }
    if matches!(
        error,
        AppError::HttpStatus {
            status: 404 | 405 | 501,
            ..
        }
    ) {
        return AppError::Message(unavailable_key.to_string());
    }
    error
}

fn payload(value: &Value) -> &Value {
    value.get("data").unwrap_or(value)
}

fn value_string(value: &Value, keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|key| {
        value.get(*key).and_then(|item| {
            item.as_str()
                .map(str::to_string)
                .or_else(|| item.as_i64().map(|n| n.to_string()))
        })
    })
}

fn value_f64(value: &Value, keys: &[&str]) -> Option<f64> {
    keys.iter().find_map(|key| {
        value.get(*key).and_then(|item| {
            item.as_f64()
                .or_else(|| item.as_i64().map(|n| n as f64))
                .or_else(|| item.as_str().and_then(|s| s.parse::<f64>().ok()))
        })
    })
}

fn value_i64(value: &Value, keys: &[&str]) -> Option<i64> {
    value_f64(value, keys).map(|number| number as i64)
}

fn value_bool(value: &Value, keys: &[&str]) -> Option<bool> {
    keys.iter().find_map(|key| {
        value.get(*key).and_then(|item| {
            item.as_bool()
                .or_else(|| match item.as_str()?.to_ascii_lowercase().as_str() {
                    "true" | "1" | "yes" => Some(true),
                    "false" | "0" | "no" => Some(false),
                    _ => None,
                })
        })
    })
}

fn value_array<'a>(value: &'a Value, keys: &[&str]) -> Option<&'a Vec<Value>> {
    keys.iter()
        .find_map(|key| value.get(*key).and_then(Value::as_array))
}

fn parse_topup_info(raw: &Value) -> RelayTopupInfo {
    let root = payload(raw);
    let amount_values = value_array(root, &["amount_options", "amounts", "fixed_amounts"])
        .cloned()
        .unwrap_or_default();
    let amount_options = amount_values
        .iter()
        .filter_map(|item| {
            if let Some(amount) = item.as_f64() {
                return Some(RelayTopupAmountOption {
                    amount,
                    label: None,
                    credit_amount: None,
                    discount: None,
                    currency: None,
                    currency_symbol: None,
                });
            }
            Some(RelayTopupAmountOption {
                amount: value_f64(item, &["amount", "value", "pay_amount"])?,
                label: value_string(item, &["label", "name", "title"]),
                credit_amount: value_f64(item, &["credit_amount", "quota", "credit"]),
                discount: value_f64(item, &["discount", "rate", "discount_rate"]),
                currency: value_string(item, &["currency", "currency_code"]),
                currency_symbol: value_string(item, &["currency_symbol", "symbol"]),
            })
        })
        .collect::<Vec<_>>();

    let method_values = value_array(root, &["pay_methods", "methods", "payment_methods"])
        .cloned()
        .unwrap_or_default();
    let mut pay_methods = Vec::new();
    for item in &method_values {
        if let Some(id) = item.as_str() {
            pay_methods.push(RelayTopupPaymentMethod {
                id: id.to_string(),
                label: Some(id.to_string()),
                enabled: true,
                description: None,
            });
            continue;
        }
        if let Some(id) = value_string(item, &["id", "type", "method", "value"]) {
            pay_methods.push(RelayTopupPaymentMethod {
                id,
                label: value_string(item, &["label", "name", "title"]),
                enabled: value_bool(item, &["enabled", "available", "active"]).unwrap_or(true),
                description: value_string(item, &["description", "desc"]),
            });
        }
    }
    let enabled = value_bool(
        root,
        &["enable_online_topup", "enabled", "online", "topup_enabled"],
    )
    .unwrap_or(!amount_options.is_empty() || !pay_methods.is_empty());
    RelayTopupInfo {
        enabled,
        currency: value_string(root, &["currency", "currency_code"]),
        currency_symbol: value_string(root, &["currency_symbol", "symbol"]),
        amount_options,
        pay_methods,
        min_amount: value_f64(root, &["min_amount", "minimum", "min_topup"]),
        message: value_string(root, &["message", "notice", "reason"]),
    }
}

fn parse_topup_quote(raw: &Value, requested_amount: f64) -> RelayTopupQuote {
    let root = payload(raw);
    let nested = root.get("data").unwrap_or(root);
    RelayTopupQuote {
        amount: value_f64(root, &["amount", "requested_amount"]).unwrap_or(requested_amount),
        pay_amount: nested
            .as_str()
            .and_then(|value| value.parse::<f64>().ok())
            .filter(|n| n.is_finite() && *n >= 0.0)
            .or_else(|| value_f64(nested, &["pay_amount", "actual_amount", "amount"])),
        credit_amount: value_f64(nested, &["credit_amount", "quota", "credit"]),
        currency: value_string(nested, &["currency", "currency_code"]),
        currency_symbol: value_string(nested, &["currency_symbol", "symbol"]),
        expires_at: value_string(nested, &["expires_at", "expire_at", "valid_until"]),
    }
}

fn normalize_topup_status(value: Option<String>) -> String {
    let status = value
        .unwrap_or_else(|| "unknown".to_string())
        .to_ascii_lowercase();
    match status.as_str() {
        "success" => "credited".to_string(),
        "created" | "pending" | "paid" | "crediting" | "credited" | "failed" | "expired"
        | "cancelled" | "canceled" | "refunded" => {
            if status == "canceled" {
                "cancelled".to_string()
            } else {
                status
            }
        }
        _ => "unknown".to_string(),
    }
}

fn safe_checkout_url(raw: Option<String>, base_url: &str) -> Option<String> {
    let raw = raw?;
    let url = url::Url::parse(raw.trim()).ok()?;
    if url.scheme() != "https" {
        return None;
    }
    let base_host = url::Url::parse(base_url)
        .ok()?
        .host_str()?
        .to_ascii_lowercase();
    let checkout_host = url.host_str()?.to_ascii_lowercase();
    // Until the relay publishes an explicit payment-host allowlist, only same
    // origin links are surfaced to the renderer.
    (checkout_host == base_host).then_some(url.to_string())
}

fn parse_topup_order(
    raw: &Value,
    method: Option<&str>,
    requested_amount: Option<f64>,
    base_url: &str,
) -> Option<RelayTopupOrder> {
    let root = payload(raw);
    let nested = root.get("data").unwrap_or(root);
    let checkout_raw = value_string(nested, &["checkout_url", "payment_url", "url", "pay_link"])
        .or_else(|| value_string(root, &["checkout_url", "payment_url", "url", "pay_link"]));
    Some(RelayTopupOrder {
        order_id: value_string(nested, &["order_id", "id"]),
        trade_no: value_string(nested, &["trade_no", "tradeNo", "order_no"]),
        created_at: value_string(
            nested,
            &["create_time", "created_at", "createdAt", "created_time"],
        ),
        paid_at: value_string(nested, &["paid_at", "paidAt"]),
        credited_at: value_string(nested, &["credited_at", "creditedAt"]),
        amount: value_f64(nested, &["amount", "requested_amount"]).or(requested_amount),
        pay_amount: value_f64(nested, &["money", "pay_amount", "actual_amount"]),
        credit_amount: value_f64(nested, &["credit_amount", "quota", "credit"]),
        currency: value_string(nested, &["currency", "currency_code"]),
        currency_symbol: value_string(nested, &["currency_symbol", "symbol"]),
        method: method
            .map(str::to_string)
            .or_else(|| value_string(nested, &["method", "payment_method"])),
        status: normalize_topup_status(value_string(nested, &["status", "state"])),
        checkout_url: safe_checkout_url(checkout_raw, base_url),
        checkout_method: value_string(nested, &["checkout_method", "payment_type"]),
        expires_at: value_string(nested, &["expires_at", "expire_at", "valid_until"]),
    })
}

fn parse_topup_history(raw: &Value) -> RelayTopupHistory {
    let root = payload(raw);
    let items = value_array(root, &["items", "data", "records", "list"])
        .map(|entries| {
            entries
                .iter()
                .filter_map(|entry| parse_topup_order(entry, None, None, ""))
                .collect()
        })
        .unwrap_or_default();
    RelayTopupHistory {
        total: value_i64(root, &["total", "count"]).map(|n| n.max(0) as u64),
        is_complete: value_bool(root, &["is_complete", "complete"]),
        next_cursor: value_string(root, &["next_cursor", "next", "cursor"]),
        items,
    }
}

fn parse_time_ms(raw: &Value) -> Option<i64> {
    match raw {
        Value::Number(n) => n
            .as_i64()
            .map(|v| if v < 1_000_000_000_000 { v * 1000 } else { v }),
        Value::String(s) => {
            let s = s.trim();
            if let Ok(v) = s.parse::<i64>() {
                return Some(if v < 1_000_000_000_000 { v * 1000 } else { v });
            }
            chrono::DateTime::parse_from_rfc3339(s)
                .ok()
                .map(|d| d.timestamp_millis())
        }
        _ => None,
    }
}

/// 从到账日志内容推断支付方式关键词；识别不出返回 None，原文放进 note。
fn recharge_method_from_content(content: &str) -> Option<String> {
    let lower = content.to_lowercase();
    for (needles, method) in [
        (["微信", "wechat", "wxpay"].as_slice(), "wxpay"),
        (["支付宝", "alipay"].as_slice(), "alipay"),
        (["兑换码", "redemption", "redeem"].as_slice(), "redeem"),
        (["管理员", "admin", "manual"].as_slice(), "admin"),
    ] {
        if needles.iter().any(|n| lower.contains(n)) {
            return Some(method.to_string());
        }
    }
    None
}

fn merge_recharge_history(orders_raw: &Value, log_items: &[Value]) -> RelayRechargeHistory {
    let orders = parse_topup_history(orders_raw).items;

    // 日志 content 中出现的订单号 → 该订单已由到账日志覆盖，剔除订单行防重复。
    let mut items: Vec<RelayRechargeRecord> = Vec::new();
    for entry in log_items {
        // 只保留充值相关日志：1=到账、3=管理员调整、6=退款；过滤无额度变化的
        // 管理操作（配额为 0 且非 type1 的条目与充值无关）。
        let log_type = entry.get("type").and_then(Value::as_i64).unwrap_or(-1);
        let quota = entry.get("quota").and_then(Value::as_f64).unwrap_or(0.0);
        let keep = match log_type {
            1 | 6 => true,
            3 => quota != 0.0,
            _ => false,
        };
        if !keep {
            continue;
        }
        let content = value_string(entry, &["content", "note", "message"]).unwrap_or_default();
        let id = value_string(entry, &["id", "log_id"]).unwrap_or_else(|| "log".to_string());
        items.push(RelayRechargeRecord {
            ref_id: id,
            source: "log".to_string(),
            created_at_ms: entry.get("created_at").and_then(parse_time_ms),
            pay_amount: None,
            credit_amount: entry.get("quota").and_then(Value::as_f64),
            currency: None,
            currency_symbol: None,
            method: recharge_method_from_content(&content),
            status: if log_type == 6 {
                "refunded".to_string()
            } else {
                "credited".to_string()
            },
            note: if content.is_empty() {
                None
            } else {
                Some(content)
            },
            expires_at_ms: None,
        });
    }
    // 站点不返回 expires_at 时，待付订单按创建时间 + 30 分钟为支付时限；
    // 超时的僵尸待付单在展示层标为已过期。
    const DEFAULT_ORDER_EXPIRY_MS: i64 = 30 * 60 * 1000;
    let now_ms = chrono::Utc::now().timestamp_millis();
    for order in orders {
        let ref_id = order
            .trade_no
            .clone()
            .or(order.order_id.clone())
            .unwrap_or_default();
        if log_items.iter().any(|entry| {
            value_string(entry, &["content", "note", "message"])
                .map(|c| !ref_id.is_empty() && c.contains(&ref_id))
                .unwrap_or(false)
        }) {
            continue;
        }
        let created_ms = order
            .created_at
            .as_ref()
            .and_then(|s| parse_time_ms(&Value::String(s.clone())));
        let expires_ms = order
            .expires_at
            .as_ref()
            .and_then(|s| parse_time_ms(&Value::String(s.clone())))
            .or_else(|| created_ms.map(|c| c + DEFAULT_ORDER_EXPIRY_MS));
        let status = if matches!(order.status.as_str(), "pending" | "created")
            && expires_ms.is_some_and(|e| now_ms > e)
        {
            "expired".to_string()
        } else {
            order.status
        };
        items.push(RelayRechargeRecord {
            ref_id,
            source: "order".to_string(),
            created_at_ms: created_ms,
            pay_amount: order.pay_amount.or(order.amount),
            credit_amount: order.credit_amount,
            currency: order.currency,
            currency_symbol: order.currency_symbol,
            method: order.method,
            status,
            note: None,
            expires_at_ms: expires_ms,
        });
    }
    items.sort_by(|a, b| {
        b.created_at_ms
            .unwrap_or(0)
            .cmp(&a.created_at_ms.unwrap_or(0))
    });
    RelayRechargeHistory {
        total: Some(items.len() as u64),
        items,
    }
}

/// /api/data/self returns server billing buckets, not request logs.
/// Missing token splits, client attribution and coverage remain unknown.
fn parse_usage_models(raw: &Value, query: &RelayUsageQuery) -> Option<RelayUsageModels> {
    let rows = payload(raw).as_array()?;
    let mut groups = std::collections::BTreeMap::<(String, Option<String>), (i64, i64, i64)>::new();
    for row in rows {
        let model = row.get("model_name")?.as_str()?.trim();
        if model.is_empty() || row.get("created_at")?.as_i64().is_none() {
            return None;
        }
        let count = row.get("count")?.as_i64()?;
        let tokens = row.get("token_used")?.as_i64()?;
        let quota = row.get("quota")?.as_i64()?;
        if count < 0 || tokens < 0 || quota < 0 {
            return None;
        }
        let group = ["use_group", "group", "group_name"]
            .iter()
            .filter_map(|key| row.get(*key).and_then(Value::as_str))
            .map(str::trim)
            .find(|s| !s.is_empty())
            .map(str::to_owned);
        let sum = groups.entry((model.to_string(), group)).or_default();
        sum.0 = sum.0.checked_add(count)?;
        sum.1 = sum.1.checked_add(tokens)?;
        sum.2 = sum.2.checked_add(quota)?;
    }
    let items = groups
        .into_iter()
        .map(
            |((model, group), (count, tokens, quota))| RelayUsageModelRow {
                detail_request_count: None,
                details_reconciled: None,
                model_id: model.clone(),
                display_name: model,
                group,
                request_count: Some(count),
                total_tokens: Some(tokens),
                charged_quota: Some(quota),
                billing_model: None,
                token_alias_masked: None,
                input_tokens: None,
                output_tokens: None,
                cache_read_tokens: None,
                cache_write_tokens: None,
                charged_amount: None,
                currency: None,
                currency_symbol: None,
                success_count: None,
                failed_count: None,
                success_rate: None,
                source: None,
            },
        )
        .collect::<Vec<_>>();
    Some(RelayUsageModels {
        buckets: rows
            .iter()
            .map(|row| super::types::RelayUsageBucket {
                timestamp: row["created_at"].as_i64().unwrap(),
                model_id: row["model_name"].as_str().unwrap().trim().to_string(),
                request_count: row["count"].as_i64().unwrap(),
                total_tokens: row["token_used"].as_i64().unwrap(),
                charged_quota: row["quota"].as_i64().unwrap(),
            })
            .collect(),
        details_status: "unreconciled".into(),
        total: Some(items.len() as u64),
        items,
        is_complete: false,
        as_of: None,
        timezone: query.timezone.clone(),
        next_cursor: None,
        unavailable_fields: [
            "input_tokens",
            "output_tokens",
            "cache_read_tokens",
            "cache_write_tokens",
            "success_rate",
            "source",
            "coverage",
        ]
        .into_iter()
        .map(str::to_string)
        .collect(),
    })
}

// Analytics filters bucket timestamps, while logs filter request timestamps.
// Match the actual returned bucket window instead of including requests from
// an excluded partial first hour.
fn usage_bucket_query(models: &RelayUsageModels, query: &RelayUsageQuery) -> RelayUsageQuery {
    let mut detail = query.clone();
    let Some(first) = models.buckets.iter().map(|bucket| bucket.timestamp).min() else {
        return detail;
    };
    // 站点版本差异：created_at 可能是秒或毫秒——超过 2001-09-09 的
    // 秒值实为毫秒，归一化为秒，否则 rfc3339 转换会得到数万年后的
    // 非法日期，进而让 usage_path 的 start>=end 校验静默失败。
    let secs = if first > 1_000_000_000_000 {
        first / 1000
    } else {
        first
    };
    let parse = |s: &str| chrono::DateTime::parse_from_rfc3339(s).map(|t| t.timestamp());
    let (Ok(query_start), Ok(query_end)) = (parse(&query.start), parse(&query.end)) else {
        return detail;
    };
    // 只在起点收窄后仍构成合法窗口时才收窄（start<end 且不超 usage_path
    // 的 32 天上限）；否则保持原查询窗口，保证明细请求一定可发。
    let start = secs.max(query_start);
    if start < query_end && query_end - start <= 32 * 86400 {
        if let Some(time) = chrono::DateTime::from_timestamp(start, 0) {
            detail.start = time.to_rfc3339();
        }
    }
    detail
}

fn enrich_usage_details(models: &mut RelayUsageModels, raw: &Value) {
    let Some(logs) = raw.as_array() else {
        log::info!("usage details enrich skipped: response not an array");
        return;
    };
    let total_logs = logs.len();
    // 分页重复防护：只对带 id 的行去重——部分站点版本日志行没有 id 字段，
    // 不能因此整批丢弃明细（那是真实消耗数据缺数据的直接原因）。
    let mut ids = std::collections::HashSet::new();
    let logs: Vec<&Value> = logs
        .iter()
        .filter(|row| match row.get("id").and_then(Value::as_i64) {
            Some(id) => ids.insert(id),
            None => true,
        })
        .collect();
    fn log_group(r: &Value) -> Option<&str> {
        ["group", "use_group", "group_name"]
            .iter()
            .filter_map(|key| r.get(*key).and_then(Value::as_str))
            .map(str::trim)
            .find(|s| !s.is_empty())
    }
    for model in &mut models.items {
        let target_model = model.model_id.to_ascii_lowercase();
        let name_matches = |r: &&&Value| {
            r.get("model_name")
                .or_else(|| r.get("model"))
                .and_then(Value::as_str)
                .map(|s| s.trim().eq_ignore_ascii_case(&target_model))
                .unwrap_or(false)
        };
        let mut rows: Vec<_> = logs
            .iter()
            .filter(|r| {
                name_matches(r)
                    && model
                        .group
                        .as_ref()
                        .is_none_or(|g| log_group(r) == Some(g.as_str()))
            })
            .collect();
        // 站点版本差异：日志行可能不携带分组字段（log_group=None）或与聚合
        // 分组命名不同——严格匹配落空时退回仅按模型名匹配，宁可合并同模型
        // 跨组明细也不让整列数据消失。
        if rows.is_empty() && model.group.is_some() {
            rows = logs.iter().filter(name_matches).collect();
        }
        if rows.is_empty() {
            continue;
        }
        model.detail_request_count = Some(rows.len() as i64);
        // 容错求和：单行缺字段不拖累整列——至少一行有值就出数；
        // 所有行都缺才视为不可用（保持 None → 前端显示 —）。
        // 字段名兼容站点版本差异：prompt_tokens/input_tokens、
        // completion_tokens/output_tokens 任一命中即取值。
        let sum = |fields: &[&str]| {
            rows.iter().fold((0i64, false), |(n, seen), r| {
                match fields
                    .iter()
                    .find_map(|f| r.get(*f).and_then(Value::as_i64))
                    .filter(|v| *v >= 0)
                {
                    Some(v) => (n.saturating_add(v), true),
                    None => (n, seen),
                }
            })
        };
        let (input, input_seen) = sum(&["prompt_tokens", "input_tokens"]);
        let (output, output_seen) = sum(&["completion_tokens", "output_tokens"]);
        if !(input_seen && output_seen) {
            continue;
        }
        let quota_sum = sum(&["quota"]).0;
        model.details_reconciled = Some(
            model.detail_request_count == model.request_count
                && model.charged_quota == Some(quota_sum)
                && input.checked_add(output) == model.total_tokens,
        );
        model.input_tokens = Some(input);
        model.output_tokens = Some(output);
        let others: Option<Vec<Value>> = rows
            .iter()
            .map(|r| serde_json::from_str(r.get("other")?.as_str()?).ok())
            .collect();
        if let Some(others) = others {
            model.cache_read_tokens = others
                .iter()
                .try_fold(0i64, |n, r| n.checked_add(r.get("cache_tokens")?.as_i64()?));
            model.cache_write_tokens = others.iter().try_fold(0i64, |n, r| {
                let value = match (
                    r.get("cache_creation_tokens_5m"),
                    r.get("cache_creation_tokens_1h"),
                ) {
                    (Some(a), Some(b)) => a.as_i64()?.checked_add(b.as_i64()?)?,
                    _ => r.get("cache_creation_tokens")?.as_i64()?,
                };
                n.checked_add(value)
            });
        }
        // 分组取日志中出现次数最多的非空组——多组混用时显示主导组，
        // 而不是因为"不止一个"就整列留空。
        let mut group_counts: std::collections::HashMap<&str, usize> =
            std::collections::HashMap::new();
        for r in &rows {
            if let Some(g) = log_group(r).filter(|g| !g.is_empty()) {
                *group_counts.entry(g).or_insert(0) += 1;
            }
        }
        if let Some((group, _)) = group_counts.iter().max_by_key(|(_, n)| *n) {
            model.group = Some((*group).to_string());
        }
    }
    // 只记录聚合计数，不落任何行内容（诊断安全）
    let enriched = models
        .items
        .iter()
        .filter(|row| row.input_tokens.is_some())
        .count();
    let matched_rows: usize = models
        .items
        .iter()
        .filter_map(|row| row.detail_request_count.map(|n| n as usize))
        .sum();
    log::info!(
        "usage details enrich: {} logs -> {}/{} models with token split, {} rows unmatched",
        total_logs,
        enriched,
        models.items.len(),
        logs.len().saturating_sub(matched_rows)
    );
    if models
        .items
        .iter()
        .all(|row| row.details_reconciled == Some(true))
    {
        models.details_status = "matched".into();
    }
    models
        .unavailable_fields
        .retain(|field| match field.as_str() {
            "input_tokens" => models.items.iter().any(|row| row.input_tokens.is_none()),
            "output_tokens" => models.items.iter().any(|row| row.output_tokens.is_none()),
            "cache_read_tokens" => models
                .items
                .iter()
                .any(|row| row.cache_read_tokens.is_none()),
            "cache_write_tokens" => models
                .items
                .iter()
                .any(|row| row.cache_write_tokens.is_none()),
            _ => true,
        });
}

fn now_ts() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// 把浅测失败的原始报文分类成机器可读原因——前端按原因给可行动建议。
/// 顺序敏感：HTTP 状态优先于网络层关键字。
pub(crate) fn classify_unreachable(detail: &str) -> String {
    let d = detail.to_ascii_lowercase();
    if d.contains("http 401") || d.contains("http 403") {
        return "auth".into();
    }
    if d.contains("http 429") {
        return "rateLimit".into();
    }
    if d.contains("http 5") {
        return "server".into();
    }
    if d.contains("timed out") || d.contains("timeout") || d.contains("deadline") {
        return "timeout".into();
    }
    "network".into()
}

fn extract_str(v: &serde_json::Value, key: &str) -> Option<String> {
    v.get(key)
        .and_then(|x| x.as_str())
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn extract_i64(v: &serde_json::Value, key: &str) -> Option<i64> {
    v.get(key).and_then(|x| {
        x.as_i64()
            .or_else(|| x.as_f64().map(|n| n as i64))
            .or_else(|| x.as_str().and_then(|s| s.parse().ok()))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_config::{McpApps, McpServer};
    use crate::database::Database;
    use crate::provider::UniversalProvider;
    use crate::services::McpService;
    use serial_test::serial;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    fn account_with_apps(apply_apps: RelayApplyApps) -> RelayAccount {
        RelayAccount {
            base_url: "https://relay.invalid".to_string(),
            access_token: "test-access-token".to_string(),
            session_cookie: String::new(),
            remembered: true,
            user_id: Some(7),
            username: "tester".to_string(),
            quota: 0,
            used_quota: 0,
            currency: Default::default(),
            group: "default".to_string(),
            apply_apps,
            group_targets: Default::default(),
            group_tokens: Default::default(),
            last_applied: Some(RelayAppliedModel {
                group: "old-group".to_string(),
                model: "old-model".to_string(),
            }),
            applied_models: HashMap::new(),
            updated_at: 1,
        }
    }

    fn result(app: &str, ok: bool) -> RelayApplyResult {
        RelayApplyResult {
            app: app.to_string(),
            ok,
            provider_id: ok.then(|| format!("provider-{app}")),
            error: (!ok).then(|| "relay.sync_failed".to_string()),
        }
    }

    #[test]
    fn account_does_not_restore_an_unremembered_session_after_restart() {
        let db = Arc::new(Database::memory().unwrap());
        let mut account = account_with_apps(RelayApplyApps::default());
        account.remembered = false;
        db.save_relay_account(&account).unwrap();

        let state = AppState::new(db);
        assert!(RelayService::account(&state).unwrap().is_none());
    }

    #[test]
    fn persisted_relay_account_never_serializes_the_long_lived_access_token() {
        let account = account_with_apps(RelayApplyApps::default());
        let json = serde_json::to_string(&account).unwrap();
        assert!(!json.contains("test-access-token"));
        assert!(!json.contains("access_token"));
    }

    #[test]
    fn resolve_group_models_prefers_fetched() {
        let result = resolve_group_models(
            Some(vec!["a".into(), "b".into()]),
            vec!["c".into()],
            vec!["d".into()],
            "e",
        );
        assert_eq!(result, vec!["a", "b", "e"]);
    }

    #[test]
    fn resolve_group_models_falls_back_to_cached_when_fetch_empty() {
        let result = resolve_group_models(Some(vec![]), vec!["c".into()], vec!["d".into()], "e");
        assert_eq!(result, vec!["c", "e"]);
    }

    #[test]
    fn resolve_group_models_falls_back_to_cached_when_fetch_none() {
        let result = resolve_group_models(None, vec!["c".into()], vec!["d".into()], "e");
        assert_eq!(result, vec!["c", "e"]);
    }

    #[test]
    fn resolve_group_models_falls_back_to_previous_when_cached_empty() {
        let result = resolve_group_models(None, vec![], vec!["d".into()], "e");
        assert_eq!(result, vec!["d", "e"]);
    }

    #[test]
    fn resolve_group_models_returns_model_only_when_all_empty() {
        let result = resolve_group_models(None, vec![], vec![], "e");
        assert_eq!(result, vec!["e"]);
    }

    #[test]
    fn resolve_group_models_does_not_duplicate_model() {
        let result = resolve_group_models(Some(vec!["a".into(), "e".into()]), vec![], vec![], "e");
        assert_eq!(result, vec!["a", "e"]);
    }

    #[test]
    fn resolve_group_models_deduplicates_and_strips_empty() {
        let result = resolve_group_models(
            Some(vec![
                "a".into(),
                "".into(),
                "a".into(),
                "  ".into(),
                "b".into(),
            ]),
            vec![],
            vec![],
            "c",
        );
        assert_eq!(result, vec!["a", "b", "c"]);
    }

    #[test]
    fn no_targets_rejects_before_running_any_target() {
        let apps = RelayApplyApps {
            claude: false,
            codex: false,
            gemini: false,
            grok: false,
        };
        let calls = AtomicUsize::new(0);

        let targets = resolve_apply_targets(&apps, None);
        if let Ok(ref targets) = targets {
            for _ in targets {
                calls.fetch_add(1, Ordering::SeqCst);
            }
        }

        assert_eq!(targets.unwrap_err().to_string(), "relay.no_targets");
        assert_eq!(calls.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn apply_gate_rejects_overlapping_apply() {
        let gate = ApplyGate::default();
        let first = gate.try_enter().expect("first apply acquires the gate");

        assert_eq!(gate.try_enter().unwrap_err().to_string(), "relay.busy");

        drop(first);
        assert!(gate.try_enter().is_ok());
    }

    #[test]
    fn all_success_updates_last_applied() {
        let apps = RelayApplyApps::default();
        let mut account = account_with_apps(apps.clone());
        let targets = resolve_apply_targets(&apps, None).unwrap();

        let results = run_target_plan(&mut account, targets, "paid", "gpt-next", |app| {
            result(app.as_str(), true)
        });

        assert_eq!(results.len(), 3);
        assert!(results.iter().all(|item| item.ok));
        let applied = account.last_applied.unwrap();
        assert_eq!(applied.group, "paid");
        assert_eq!(applied.model, "gpt-next");
    }

    #[test]
    fn applying_to_one_app_preserves_other_apps_applied_models() {
        // 用户场景：claude 应用模型 A 后，再给 codex 应用模型 B——
        // claude 的「已应用」不能被 codex 的应用顶掉（不同 live 文件，天然共存）
        let mut account = account_with_apps(RelayApplyApps::default());
        run_target_plan(
            &mut account,
            vec![AppType::Claude],
            "paid",
            "claude-pro",
            |app| result(app.as_str(), true),
        );
        run_target_plan(
            &mut account,
            vec![AppType::Codex],
            "paid",
            "gpt-next",
            |app| result(app.as_str(), true),
        );

        assert_eq!(
            account.applied_models["claude"].model, "claude-pro",
            "claude 的已应用记录必须保留"
        );
        assert_eq!(account.applied_models["codex"].model, "gpt-next");
        assert!(!account.applied_models.contains_key("gemini"));
    }

    #[test]
    fn failed_apply_does_not_touch_app_applied_model() {
        let mut account = account_with_apps(RelayApplyApps::default());
        run_target_plan(
            &mut account,
            vec![AppType::Claude],
            "paid",
            "claude-pro",
            |app| result(app.as_str(), true),
        );
        run_target_plan(
            &mut account,
            vec![AppType::Claude],
            "paid",
            "broken",
            |app| result(app.as_str(), false),
        );
        assert_eq!(account.applied_models["claude"].model, "claude-pro");
    }

    #[test]
    fn partial_success_keeps_individual_failures_and_updates_last_applied() {
        let apps = RelayApplyApps::default();
        let mut account = account_with_apps(apps.clone());
        let targets = resolve_apply_targets(&apps, None).unwrap();

        let results = run_target_plan(&mut account, targets, "paid", "gpt-next", |app| {
            result(app.as_str(), app != AppType::Codex)
        });

        assert_eq!(results.iter().filter(|item| item.ok).count(), 2);
        assert_eq!(
            results
                .iter()
                .find(|item| item.app == "codex")
                .and_then(|item| item.error.as_deref()),
            Some("relay.sync_failed")
        );
        assert_eq!(account.last_applied.unwrap().model, "gpt-next");
    }

    #[test]
    fn all_failures_preserve_previous_last_applied() {
        let apps = RelayApplyApps::default();
        let mut account = account_with_apps(apps.clone());
        let previous = account.last_applied.clone();
        let targets = resolve_apply_targets(&apps, None).unwrap();

        let results = run_target_plan(&mut account, targets, "paid", "gpt-next", |app| {
            result(app.as_str(), false)
        });

        assert!(results.iter().all(|item| !item.ok));
        assert_eq!(
            account
                .last_applied
                .as_ref()
                .map(|item| (&item.group, &item.model)),
            previous.as_ref().map(|item| (&item.group, &item.model))
        );
    }

    #[test]
    fn targeted_retry_runs_only_enabled_tool_and_preserves_preferences() {
        let apps = RelayApplyApps {
            claude: true,
            codex: true,
            gemini: false,
            grok: false,
        };
        let mut account = account_with_apps(apps.clone());
        let targets = resolve_apply_targets(&apps, Some(&["codex".to_string()])).unwrap();
        let mut called = Vec::new();

        let results = run_target_plan(&mut account, targets, "paid", "gpt-next", |app| {
            called.push(app.as_str().to_string());
            result(app.as_str(), true)
        });

        assert_eq!(called, vec!["codex"]);
        assert_eq!(results.len(), 1);
        assert_eq!(
            (
                account.apply_apps.claude,
                account.apply_apps.codex,
                account.apply_apps.gemini,
            ),
            (apps.claude, apps.codex, apps.gemini)
        );
    }

    #[test]
    fn targeted_retry_does_not_enable_a_disabled_tool() {
        let apps = RelayApplyApps {
            claude: true,
            codex: false,
            gemini: true,
            grok: false,
        };

        assert_eq!(
            resolve_apply_targets(&apps, Some(&["codex".to_string()]))
                .unwrap_err()
                .to_string(),
            "relay.no_targets"
        );
    }

    #[test]
    fn target_subset_intersects_with_enabled_and_rejects_unknown() {
        let apps = RelayApplyApps {
            claude: true,
            codex: true,
            gemini: true,
            grok: false,
        };
        // 多目标子集：只同步列出的启用目标
        let targets =
            resolve_apply_targets(&apps, Some(&["claude".to_string(), "gemini".to_string()]))
                .unwrap();
        assert_eq!(
            targets.iter().map(|t| t.as_str()).collect::<Vec<_>>(),
            vec!["claude", "gemini"]
        );
        // 子集中含禁用目标 → 该目标被跳过
        let apps = RelayApplyApps {
            claude: false,
            codex: true,
            gemini: true,
            grok: false,
        };
        let targets =
            resolve_apply_targets(&apps, Some(&["claude".to_string(), "codex".to_string()]))
                .unwrap();
        assert_eq!(
            targets.iter().map(|t| t.as_str()).collect::<Vec<_>>(),
            vec!["codex"]
        );
        // 未知目标名 → invalid_target
        assert_eq!(
            resolve_apply_targets(&apps, Some(&["nonexistent".to_string()]))
                .unwrap_err()
                .to_string(),
            "relay.invalid_target"
        );
    }

    #[tokio::test]
    async fn token_update_merges_full_upstream_object_and_sends_quota_limits() {
        use axum::{
            routing::{get, put},
            Json, Router,
        };
        use std::sync::Mutex;

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let bodies = Arc::new(Mutex::new(Vec::<Value>::new()));
        let captured = bodies.clone();
        let router = Router::new()
            .route(
                "/api/token/11",
                get(|| async {
                    Json(json!({
                        "success": true,
                        "data": {
                            "id": 11,
                            "user_id": 7,
                            "key": "sk-existing",
                            "status": 1,
                            "name": "CherryStudio",
                            "created_time": 1735689600,
                            "accessed_time": 1735689600,
                            "expired_time": -1,
                            "remain_quota": 0,
                            "unlimited_quota": true,
                            "model_limits_enabled": false,
                            "model_limits": "",
                            "used_quota": 42,
                            "group": "standard"
                        }
                    }))
                }),
            )
            .route(
                "/api/token/",
                put(move |Json(body): Json<Value>| {
                    let captured = captured.clone();
                    async move {
                        captured.lock().unwrap().push(body);
                        Json(json!({"success": true, "data": null}))
                    }
                }),
            );
        let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });

        let state = AppState::new(Arc::new(Database::memory().unwrap()));
        let mut account = account_with_apps(RelayApplyApps::default());
        account.base_url = base;
        RelayService::set_session(&state, Some(account)).unwrap();

        RelayService::update_api_token(
            &state,
            11,
            crate::relay::RelayTokenUpdate {
                name: Some("Renamed".to_string()),
                group: Some("standard".to_string()),
                expired_time: Some(-1),
                unlimited_quota: Some(false),
                remain_quota: Some(1_750_000),
                model_limits_enabled: Some(true),
                model_limits: Some(vec![
                    "claude-sonnet-4".to_string(),
                    "claude-opus-4".to_string(),
                ]),
                status: Some(1),
            },
        )
        .await
        .unwrap();

        let sent = bodies.lock().unwrap();
        assert_eq!(sent.len(), 1);
        let body = &sent[0];
        assert_eq!(body["name"], "Renamed");
        assert_eq!(body["remain_quota"], 1_750_000);
        assert_eq!(body["unlimited_quota"], false);
        assert_eq!(body["model_limits_enabled"], true);
        assert_eq!(body["model_limits"], "claude-sonnet-4,claude-opus-4");
        // 服务端 PUT 是整对象覆盖：未编辑的上游字段必须从 GET 结果原样保留。
        assert_eq!(body["key"], "sk-existing");
        assert_eq!(body["used_quota"], 42);
        server.abort();
    }

    #[tokio::test]
    async fn token_update_rejects_nonpositive_quota_before_touching_server() {
        let state = AppState::new(Arc::new(Database::memory().unwrap()));
        RelayService::set_session(&state, Some(account_with_apps(RelayApplyApps::default())))
            .unwrap();
        let error = RelayService::update_api_token(
            &state,
            11,
            crate::relay::RelayTokenUpdate {
                name: None,
                group: None,
                expired_time: None,
                unlimited_quota: None,
                remain_quota: Some(0),
                model_limits_enabled: None,
                model_limits: None,
                status: None,
            },
        )
        .await
        .unwrap_err();
        assert_eq!(error.to_string(), "relay.token_quota_invalid");
    }

    #[tokio::test]
    async fn manual_login_can_retry_immediately_after_failure_even_with_old_timestamp() {
        use axum::{routing::post, Json, Router};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let handler_calls = calls.clone();
        let router = Router::new().route(
            "/api/user/login",
            post(move || {
                let calls = handler_calls.clone();
                async move {
                    calls.fetch_add(1, Ordering::SeqCst);
                    Json(json!({"success": false, "message": "synthetic login rejected"}))
                }
            }),
        );
        let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let state = AppState::new(std::sync::Arc::new(
            crate::database::Database::memory().unwrap(),
        ));
        state
            .db
            .set_setting("relay_last_login_attempt_ms", &u64::MAX.to_string())
            .unwrap();
        for _ in 0..2 {
            let error = RelayService::login(
                &state,
                &format!("http://{address}"),
                "fixture-user",
                "fixture-password",
                false,
            )
            .await
            .unwrap_err();
            assert_eq!(error.to_string(), "synthetic login rejected");
        }
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        server.abort();
    }

    #[tokio::test]
    async fn legacy_remembered_accounts_never_restore_or_expose_saved_login() {
        let state = AppState::new(std::sync::Arc::new(
            crate::database::Database::memory().unwrap(),
        ));
        let mut account = account_with_apps(RelayApplyApps::default());
        account.remembered = true;
        state.db.save_relay_account(&account).unwrap();
        assert!(RelayService::restore(&state).await.unwrap().is_none());
        assert!(RelayService::restore_saved(&state, "missing")
            .await
            .unwrap()
            .is_none());
    }

    async fn saved_login_fixture(
        status: axum::http::StatusCode,
    ) -> (String, tokio::task::JoinHandle<()>) {
        use axum::{
            routing::{get, post},
            Json, Router,
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let router = Router::new()
            .route("/api/user/login", post(|| async {
                Json(json!({"success":true,"data":{"access_token":"synthetic-session"}}))
            }))
            .route("/api/user/token", get(|| async {
                Json(json!({"success":true,"data":"synthetic-persistent-token"}))
            }))
            .route("/api/user/self", get(move || async move {
                (status, Json(json!({"success":true,"data":{"id":7,"username":"tester","quota":42,"used_quota":3}})))
            }))
            .route("/api/status", get(|| async { Json(json!({"success":true,"data":{"quota_per_unit":500000}})) }));
        let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        (base, server)
    }

    #[tokio::test]
    async fn saved_session_survives_restart_but_requires_explicit_selection() {
        let (base, server) = saved_login_fixture(axum::http::StatusCode::OK).await;
        let dir = tempfile::tempdir().unwrap();
        let mut state = AppState::new(Arc::new(Database::memory().unwrap()));
        state.relay_vault = Arc::new(std::sync::Mutex::new(
            super::super::credentials::VaultStore::new(dir.path()),
        ));
        let logged_in = RelayService::login(&state, &base, "tester", "synthetic-password", true)
            .await
            .unwrap();
        assert!(logged_in.remembered);
        // Drop both the session and its vault handle; a fresh app opens the disk files.
        drop(state);
        let mut restarted = AppState::new(Arc::new(Database::memory().unwrap()));
        restarted.relay_vault = Arc::new(std::sync::Mutex::new(
            super::super::credentials::VaultStore::new(dir.path()),
        ));
        assert!(RelayService::restore(&restarted).await.unwrap().is_none());
        let saved = RelayService::saved_logins(&restarted).unwrap();
        assert_eq!(saved.len(), 1);
        let restored = RelayService::restore_saved(&restarted, &saved[0].id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(restored.quota, 42);
        assert!(restored.remembered);
        assert!(!serde_json::to_string(&restored)
            .unwrap()
            .contains("synthetic-persistent-token"));
        RelayService::logout(&restarted).unwrap();
        assert_eq!(RelayService::saved_logins(&restarted).unwrap().len(), 1);
        assert!(RelayService::account(&restarted).unwrap().is_none());
        RelayService::forget_login(&restarted, Some(&saved[0].id)).unwrap();
        assert!(RelayService::saved_logins(&restarted).unwrap().is_empty());
        server.abort();
    }

    #[tokio::test]
    async fn saved_session_expiry_keeps_entry_for_manual_retry() {
        let (base, server) = saved_login_fixture(axum::http::StatusCode::UNAUTHORIZED).await;
        let state = AppState::new(Arc::new(Database::memory().unwrap()));
        let mut account = account_with_apps(RelayApplyApps::default());
        account.base_url = base;
        RelayService::save_remembered(&state, &account, None).unwrap();
        let id = RelayService::saved_logins(&state).unwrap()[0].id.clone();
        let error = RelayService::restore_saved(&state, &id).await.unwrap_err();
        assert_eq!(error.to_string(), "relay.saved_login_expired");
        // 401 不再物理删除条目：重试/覆盖由用户决定
        assert_eq!(RelayService::saved_logins(&state).unwrap().len(), 1);
        assert!(RelayService::account(&state).unwrap().is_none());
        server.abort();
    }

    #[tokio::test]
    async fn unremembered_login_preserves_existing_saved_account() {
        let (base, server) = saved_login_fixture(axum::http::StatusCode::OK).await;
        let dir = tempfile::tempdir().unwrap();
        let mut state = AppState::new(Arc::new(Database::memory().unwrap()));
        state.relay_vault = Arc::new(std::sync::Mutex::new(
            super::super::credentials::VaultStore::new(dir.path()),
        ));
        // 已有一条保存记录；再次登录未勾选“记住账号”不得删除它。
        RelayService::login(&state, &base, "tester", "synthetic-password", true)
            .await
            .unwrap();
        assert_eq!(RelayService::saved_logins(&state).unwrap().len(), 1);
        let unremembered =
            RelayService::login(&state, &base, "tester", "synthetic-password", false)
                .await
                .unwrap();
        assert!(!unremembered.remembered);
        assert_eq!(
            RelayService::saved_logins(&state).unwrap().len(),
            1,
            "remember=false must not delete the existing saved record"
        );
        server.abort();
    }

    /// mock：user_self 同时签发新 session cookie（模拟站点轮换）；
    /// /api/user/token 403（站点禁用长效令牌端点）。
    async fn rotating_cookie_fixture() -> (String, tokio::task::JoinHandle<()>) {
        use axum::{
            routing::{get, post},
            Json, Router,
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let router = Router::new()
            .route("/api/user/login", post(|| async {
                Json(json!({"success":true,"data":{"access_token":"synthetic-session"}}))
            }))
            .route("/api/user/token", get(|| async {
                (
                    axum::http::StatusCode::FORBIDDEN,
                    Json(json!({"success":false,"message":"insufficient privileges"})),
                )
            }))
            .route("/api/user/self", get(|| async {
                (
                    axum::http::StatusCode::OK,
                    [("set-cookie", "session=rotated-id; Path=/; HttpOnly")],
                    Json(json!({"success":true,"data":{"id":7,"username":"tester","quota":42,"used_quota":3}})),
                )
            }))
            .route("/api/status", get(|| async { Json(json!({"success":true,"data":{"quota_per_unit":500000}})) }));
        let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        (base, server)
    }

    /// 新鉴权模型 mock：refresh 换新 JWT + 轮换 cookie；
    /// user_self 按 refresh_status 返回（新模型下走 Bearer JWT）。
    async fn refresh_model_fixture(
        refresh_status: axum::http::StatusCode,
        self_status: axum::http::StatusCode,
    ) -> (String, tokio::task::JoinHandle<()>) {
        use axum::{
            routing::{get, post},
            Json, Router,
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let router = Router::new()
            .route("/api/user/auth/refresh", post(move || async move {
                (
                    refresh_status,
                    [("set-cookie", "session=rotated-refresh; Path=/api/user/auth; HttpOnly")],
                    Json(json!({"success":true,"data":{"access_token":"fresh-jwt","session":{"sid":"s1"}}})),
                )
            }))
            .route("/api/user/token", get(|| async {
                (
                    axum::http::StatusCode::FORBIDDEN,
                    Json(json!({"success":false,"message":"insufficient privileges"})),
                )
            }))
            .route("/api/user/self", get(move || async move {
                (self_status, Json(json!({"success":true,"data":{"id":7,"username":"tester","quota":42,"used_quota":3}})))
            }))
            .route("/api/status", get(|| async { Json(json!({"success":true,"data":{"quota_per_unit":500000}})) }));
        let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        (base, server)
    }

    #[tokio::test]
    async fn restore_uses_refresh_endpoint_and_rolls_cookie_forward() {
        let (base, server) =
            refresh_model_fixture(axum::http::StatusCode::OK, axum::http::StatusCode::OK).await;
        let state = AppState::new(Arc::new(Database::memory().unwrap()));
        let mut account = account_with_apps(RelayApplyApps::default());
        account.base_url = base.clone();
        account.access_token = "stale-jwt".into();
        account.session_cookie = "session=old-refresh; hint=1".into();
        account.remembered = true;
        RelayService::save_remembered(&state, &account, None).unwrap();
        let id = RelayService::saved_logins(&state).unwrap()[0].id.clone();
        let restored = RelayService::restore_saved(&state, &id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(restored.username, "tester");
        let saved = state.relay_vault.lock().unwrap().get(&id).unwrap().unwrap();
        // refresh 直接产出新 JWT；轮换 cookie 已合并进 vault
        assert_eq!(saved.access_token, "fresh-jwt");
        assert!(saved.session_cookie.contains("session=rotated-refresh"));
        assert!(saved.session_cookie.contains("hint=1"));
        server.abort();
    }

    #[tokio::test]
    async fn restore_persists_rotated_cookie_before_later_steps_can_fail() {
        // refresh 成功（服务端已发出新一代 cookie），user_self 随后 500：
        // 恢复整体失败，但 vault 必须已写入轮换后的凭据——否则下次重放旧代
        // cookie 会触发服务端"旧代重现即撤销"，凭据被永久杀死。
        let (base, server) = refresh_model_fixture(
            axum::http::StatusCode::OK,
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
        )
        .await;
        let state = AppState::new(Arc::new(Database::memory().unwrap()));
        let mut account = account_with_apps(RelayApplyApps::default());
        account.base_url = base.clone();
        account.access_token = "stale-jwt".into();
        account.session_cookie = "session=old-refresh; hint=1".into();
        account.remembered = true;
        RelayService::save_remembered(&state, &account, None).unwrap();
        let id = RelayService::saved_logins(&state).unwrap()[0].id.clone();

        let err = RelayService::restore_saved(&state, &id).await.unwrap_err();
        assert!(!err.to_string().is_empty());
        let saved = state.relay_vault.lock().unwrap().get(&id).unwrap().unwrap();
        assert_eq!(saved.access_token, "fresh-jwt");
        assert!(saved.session_cookie.contains("session=rotated-refresh"));
        assert!(saved.session_cookie.contains("hint=1"));
        server.abort();
    }

    /// refresh 传输层失败（5xx/网络）后有界重试：第一次 500、第二次成功——
    /// 确定性轮换让重放安全，重试是丢响应场景的唯一自救路径。
    #[tokio::test]
    async fn refresh_retries_transient_failure_and_recovers() {
        use axum::{routing::post, Json, Router};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let calls = Arc::new(AtomicUsize::new(0));
        let handler_calls = calls.clone();
        let router = Router::new().route(
            "/api/user/auth/refresh",
            post(move || {
                let calls = handler_calls.clone();
                async move {
                    let n = calls.fetch_add(1, Ordering::SeqCst);
                    if n == 0 {
                        return (
                            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                            [("set-cookie", "session=should-not-use; Path=/")],
                            Json(json!({"success":false})),
                        );
                    }
                    (
                        axum::http::StatusCode::OK,
                        [(
                            "set-cookie",
                            "session=recovered-gen; Path=/api/user/auth; HttpOnly",
                        )],
                        Json(json!({"success":true,"data":{"access_token":"recovered-jwt"}})),
                    )
                }
            }),
        );
        let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let (token, cookie) =
            RelayService::try_refresh_credentials(&base, "session=old-gen; hint=1")
                .await
                .unwrap();
        assert_eq!(token, "recovered-jwt");
        assert!(cookie.contains("session=recovered-gen"));
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        server.abort();
    }

    /// 12-25/12-27 实锤场景回归：refresh 传输失败（未探测到链状态）+ 存量 JWT
    /// 已过期 → user_self 401 不得判死，必须返回 pending 保留链。
    #[tokio::test]
    async fn restore_with_transient_refresh_failure_never_judges_death() {
        let (base, server) = refresh_model_fixture(
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            axum::http::StatusCode::UNAUTHORIZED,
        )
        .await;
        let state = AppState::new(Arc::new(Database::memory().unwrap()));
        let mut account = account_with_apps(RelayApplyApps::default());
        account.base_url = base.clone();
        account.access_token = jwt_with_exp(1_000_000_000); // 早已过期
        account.session_cookie = "session=old-refresh; hint=1".into();
        account.remembered = true;
        RelayService::save_remembered(&state, &account, None).unwrap();
        let id = RelayService::saved_logins(&state).unwrap()[0].id.clone();
        let err = RelayService::restore_saved(&state, &id).await.unwrap_err();
        assert_eq!(err.to_string(), "relay.session_refresh_pending");
        // 链未被判死：vault 条目仍在，凭据未被覆盖
        let saved = state.relay_vault.lock().unwrap().get(&id).unwrap().unwrap();
        assert!(saved.session_cookie.contains("session=old-refresh"));
        server.abort();
    }

    /// refresh 确定性 401 + user_self 401：链真死，判死路径不变。
    #[tokio::test]
    async fn restore_with_definitive_refresh_rejection_still_judges_death() {
        let (base, server) = refresh_model_fixture(
            axum::http::StatusCode::UNAUTHORIZED,
            axum::http::StatusCode::UNAUTHORIZED,
        )
        .await;
        let state = AppState::new(Arc::new(Database::memory().unwrap()));
        let mut account = account_with_apps(RelayApplyApps::default());
        account.base_url = base.clone();
        account.access_token = jwt_with_exp(1_000_000_000);
        account.session_cookie = "session=dead-refresh; hint=1".into();
        account.remembered = true;
        RelayService::save_remembered(&state, &account, None).unwrap();
        let id = RelayService::saved_logins(&state).unwrap()[0].id.clone();
        let err = RelayService::restore_saved(&state, &id).await.unwrap_err();
        assert_eq!(err.to_string(), "relay.saved_login_expired");
        server.abort();
    }

    /// mock：refresh 确定性 401（链死）+ 登录端点按密码成败发放新链。
    async fn relogin_fixture(
        password_ok: std::sync::Arc<std::sync::atomic::AtomicBool>,
    ) -> (String, tokio::task::JoinHandle<()>, Arc<AtomicUsize>) {
        relogin_fixture_rejecting(password_ok, "status401").await
    }

    /// `reject_mode` 决定密码不符时登录端点的拒绝形态：
    /// - `status401`：HTTP 401 + success:false（fixture 原始形态）
    /// - `envelope200`：HTTP 200 + {"success":false,"message":"用户名或密码错误"}，
    ///   new-api 部分分支的真实错误密码响应——经信封解包后不含状态码
    /// - `verify403`：HTTP 403 + 需要安全验证（风控/人机验证挑战前置）
    async fn relogin_fixture_rejecting(
        password_ok: std::sync::Arc<std::sync::atomic::AtomicBool>,
        reject_mode: &'static str,
    ) -> (String, tokio::task::JoinHandle<()>, Arc<AtomicUsize>) {
        use axum::{
            routing::{get, post},
            Json, Router,
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let login_calls = Arc::new(AtomicUsize::new(0));
        let calls = login_calls.clone();
        let pw = password_ok.clone();
        let router = Router::new()
            .route("/api/user/auth/refresh", post(|| async {
                (
                    axum::http::StatusCode::UNAUTHORIZED,
                    Json(json!({"success":false,"message":"session revoked"})),
                )
            }))
            .route("/api/user/login", post(move |body: Json<Value>| {
                let calls = calls.clone();
                let pw = pw.clone();
                async move {
                    calls.fetch_add(1, Ordering::SeqCst);
                    let good = body.get("password").and_then(Value::as_str) == Some("vault-password")
                        && pw.load(Ordering::SeqCst);
                    if good {
                        return (
                            axum::http::StatusCode::OK,
                            [("set-cookie", "session=rebuilt-chain; Path=/; HttpOnly")],
                            Json(json!({"success":true,"data":{"access_token":"rebuilt-jwt"}})),
                        );
                    }
                    match reject_mode {
                        "envelope200" => (
                            axum::http::StatusCode::OK,
                            [("set-cookie", "session=none; Path=/")],
                            Json(json!({"success":false,"message":"用户名或密码错误，请重新输入"})),
                        ),
                        "verify403" => (
                            axum::http::StatusCode::FORBIDDEN,
                            [("set-cookie", "session=none; Path=/")],
                            Json(json!({"success":false,"message":"需要安全验证"})),
                        ),
                        _ => (
                            axum::http::StatusCode::UNAUTHORIZED,
                            [("set-cookie", "session=none; Path=/")],
                            Json(json!({"success":false,"message":"wrong password"})),
                        ),
                    }
                }
            }))
            .route("/api/user/token", get(|| async {
                (
                    axum::http::StatusCode::FORBIDDEN,
                    Json(json!({"success":false,"message":"insufficient privileges"})),
                )
            }))
            .route("/api/user/self", get(|headers: axum::http::HeaderMap| async move {
                // 只认重建后的新 JWT；旧凭据一律 401（链已死）
                let bearer = headers
                    .get("authorization")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("");
                if bearer.contains("rebuilt-jwt") {
                    (
                        axum::http::StatusCode::OK,
                        Json(json!({"success":true,"data":{"id":7,"username":"tester","quota":42,"used_quota":3}})),
                    )
                } else {
                    (
                        axum::http::StatusCode::UNAUTHORIZED,
                        Json(json!({"success":false,"message":"not logged in"})),
                    )
                }
            }))
            .route("/api/status", get(|| async { Json(json!({"success":true,"data":{"quota_per_unit":500000}})) }));
        let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        (base, server, login_calls)
    }

    fn vault_entry_with_password(base: &str) -> RelayAccount {
        let mut account = account_with_apps(RelayApplyApps::default());
        account.base_url = base.to_string();
        account.access_token = jwt_with_exp(1_000_000_000);
        account.session_cookie = "session=dead-refresh; hint=1".into();
        account.remembered = true;
        account
    }

    /// 根因修复验收：链死（refresh 401）+ vault 有密码 → 静默重建，
    /// restore 直接成功——用户永不重输密码。
    #[tokio::test]
    async fn dead_chain_silently_rebuilds_with_vault_password() {
        let pw = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
        let (base, server, login_calls) = relogin_fixture(pw).await;
        let state = AppState::new(Arc::new(Database::memory().unwrap()));
        let account = vault_entry_with_password(&base);
        RelayService::save_remembered(&state, &account, Some("vault-password")).unwrap();
        let id = RelayService::saved_logins(&state).unwrap()[0].id.clone();
        let restored = RelayService::restore_saved(&state, &id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(restored.username, "tester");
        assert_eq!(login_calls.load(Ordering::SeqCst), 1);
        let saved = state.relay_vault.lock().unwrap().get(&id).unwrap().unwrap();
        assert!(saved.session_cookie.contains("session=rebuilt-chain"));
        assert_eq!(saved.password, "vault-password");
        server.abort();
    }

    /// 密码错误：静默重建被永久熔断——死亡裁决照旧，且第二次恢复
    /// 不再打登录端点（防风控锁定）。
    #[tokio::test]
    async fn wrong_password_permanently_fuses_relogin() {
        let pw = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (base, server, login_calls) = relogin_fixture(pw).await;
        let state = AppState::new(Arc::new(Database::memory().unwrap()));
        let account = vault_entry_with_password(&base);
        RelayService::save_remembered(&state, &account, Some("vault-password")).unwrap();
        let id = RelayService::saved_logins(&state).unwrap()[0].id.clone();
        let err = RelayService::restore_saved(&state, &id).await.unwrap_err();
        assert_eq!(err.to_string(), "relay.saved_login_expired");
        assert_eq!(login_calls.load(Ordering::SeqCst), 1);
        // 第二次：熔断期内不得再请求登录端点
        let err = RelayService::restore_saved(&state, &id).await.unwrap_err();
        assert_eq!(err.to_string(), "relay.saved_login_expired");
        assert_eq!(login_calls.load(Ordering::SeqCst), 1);
        server.abort();
    }

    /// 风控/人机验证挑战（HTTP 403 需要安全验证）不是凭据死亡判决：
    /// 只能短时冷却，绝不永久熔断——否则一次验证前置就永久废掉"记住密码"。
    /// 真实案例：2026-12-29 shenlanqaq 对 system_token 返回 403 需要安全验证。
    #[tokio::test]
    async fn risk_control_challenge_never_permanently_fuses() {
        let pw = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (base, server, login_calls) = relogin_fixture_rejecting(pw, "verify403").await;
        let state = AppState::new(Arc::new(Database::memory().unwrap()));
        let account = vault_entry_with_password(&base);
        RelayService::save_remembered(&state, &account, Some("vault-password")).unwrap();
        let id = RelayService::saved_logins(&state).unwrap()[0].id.clone();
        let err = RelayService::restore_saved(&state, &id).await.unwrap_err();
        assert_eq!(err.to_string(), "relay.saved_login_expired");
        assert_eq!(login_calls.load(Ordering::SeqCst), 1);
        let saved = state.relay_vault.lock().unwrap().get(&id).unwrap().unwrap();
        let now = chrono::Utc::now().timestamp();
        // 短时冷却（≤30 分钟余量），而非 100 年永久熔断
        assert!(
            saved.relogin_blocked_until > now && saved.relogin_blocked_until < now + 86400,
            "风控挑战必须是短时冷却，实际 blocked_until={}",
            saved.relogin_blocked_until
        );
        server.abort();
    }

    /// new-api 部分分支的错误密码响应是 HTTP 200 + {"success":false}——
    /// 信封解包后没有状态码，但消息即凭据判决：必须永久熔断，
    /// 否则每 10 分钟一次的自动重试会持续锤击登录端点触发风控。
    #[tokio::test]
    async fn envelope_wrong_password_permanently_fuses() {
        let pw = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (base, server, login_calls) = relogin_fixture_rejecting(pw, "envelope200").await;
        let state = AppState::new(Arc::new(Database::memory().unwrap()));
        let account = vault_entry_with_password(&base);
        RelayService::save_remembered(&state, &account, Some("vault-password")).unwrap();
        let id = RelayService::saved_logins(&state).unwrap()[0].id.clone();
        let err = RelayService::restore_saved(&state, &id).await.unwrap_err();
        assert_eq!(err.to_string(), "relay.saved_login_expired");
        assert_eq!(login_calls.load(Ordering::SeqCst), 1);
        // 熔断后第二次不再打登录端点
        let err = RelayService::restore_saved(&state, &id).await.unwrap_err();
        assert_eq!(err.to_string(), "relay.saved_login_expired");
        assert_eq!(login_calls.load(Ordering::SeqCst), 1);
        let saved = state.relay_vault.lock().unwrap().get(&id).unwrap().unwrap();
        let now = chrono::Utc::now().timestamp();
        assert!(
            saved.relogin_blocked_until > now + 365 * 86_400,
            "错误密码必须永久熔断，实际 blocked_until={}",
            saved.relogin_blocked_until
        );
        server.abort();
    }

    /// 轮换写回不得抹掉密码：无密码的 save_remembered 写入后，
    /// vault 中密码与熔断状态原样保留。
    #[tokio::test]
    async fn rotation_writeback_preserves_vault_password() {
        let state = AppState::new(Arc::new(Database::memory().unwrap()));
        let account = vault_entry_with_password("http://127.0.0.1:1");
        RelayService::save_remembered(&state, &account, Some("vault-password")).unwrap();
        // 模拟例行轮换写回（不携带密码）
        RelayService::save_remembered(&state, &account, None).unwrap();
        let id = RelayService::saved_logins(&state).unwrap()[0].id.clone();
        let saved = state.relay_vault.lock().unwrap().get(&id).unwrap().unwrap();
        assert_eq!(saved.password, "vault-password");
    }

    fn jwt_with_exp(exp: i64) -> String {
        use base64::Engine;
        let enc = base64::engine::general_purpose::URL_SAFE_NO_PAD;
        let header = enc.encode(r#"{"alg":"HS256","typ":"JWT"}"#);
        let payload = enc.encode(format!(r#"{{"exp":{exp},"sub":"u"}}"#));
        format!("{header}.{payload}.sig")
    }

    #[test]
    fn jwt_expiry_ts_reads_exp_and_ignores_opaque_tokens() {
        let token = jwt_with_exp(1_700_000_000);
        assert_eq!(jwt_expiry_ts(&token), Some(1_700_000_000));
        assert_eq!(jwt_expiry_ts("sk-opaque-pat"), None);
        assert_eq!(jwt_expiry_ts(""), None);
        assert_eq!(jwt_expiry_ts("a.b.c"), None);
    }

    #[test]
    fn session_needs_renewal_only_for_expiring_jwt_with_cookie() {
        let now = chrono::Utc::now().timestamp();
        let mut account = account_with_apps(RelayApplyApps::default());
        account.session_cookie = "session=refresh".into();
        // 新鲜 JWT：不续
        account.access_token = jwt_with_exp(now + 900);
        assert!(!session_needs_renewal(&account, now));
        // 临期 JWT（margin 内）：续
        account.access_token = jwt_with_exp(now + 60);
        assert!(session_needs_renewal(&account, now));
        // 已过期：续
        account.access_token = jwt_with_exp(now - 5);
        assert!(session_needs_renewal(&account, now));
        // 无刷新凭据：不续（没有续期手段）
        account.session_cookie.clear();
        assert!(!session_needs_renewal(&account, now));
        // 长效不透明令牌（系统令牌/PAT）：不续
        account.session_cookie = "session=refresh".into();
        account.access_token = "opaque-system-token".into();
        assert!(!session_needs_renewal(&account, now));
    }

    #[tokio::test]
    async fn ensure_fresh_session_silently_renews_expiring_jwt() {
        let (base, server) =
            refresh_model_fixture(axum::http::StatusCode::OK, axum::http::StatusCode::OK).await;
        let state = AppState::new(Arc::new(Database::memory().unwrap()));
        let mut account = account_with_apps(RelayApplyApps::default());
        account.base_url = base.clone();
        account.access_token = jwt_with_exp(chrono::Utc::now().timestamp() + 30);
        account.session_cookie = "session=old-refresh".into();
        RelayService::set_session(&state, Some(account)).unwrap();
        RelayService::ensure_fresh_session(&state).await;
        let session = state.relay_session.read().unwrap().clone().unwrap();
        assert_eq!(session.access_token, "fresh-jwt");
        assert!(session.session_cookie.contains("session=rotated-refresh"));
        server.abort();
    }

    #[tokio::test]
    async fn ensure_fresh_session_leaves_fresh_or_opaque_tokens_untouched() {
        let (base, server) =
            refresh_model_fixture(axum::http::StatusCode::OK, axum::http::StatusCode::OK).await;
        let state = AppState::new(Arc::new(Database::memory().unwrap()));
        let mut account = account_with_apps(RelayApplyApps::default());
        account.base_url = base.clone();
        account.session_cookie = "session=old-refresh".into();
        // 新鲜 JWT：原样保留（不应产生任何续期请求）
        let fresh = jwt_with_exp(chrono::Utc::now().timestamp() + 900);
        account.access_token = fresh.clone();
        RelayService::set_session(&state, Some(account.clone())).unwrap();
        RelayService::ensure_fresh_session(&state).await;
        assert_eq!(
            state
                .relay_session
                .read()
                .unwrap()
                .clone()
                .unwrap()
                .access_token,
            fresh
        );
        // 不透明长效令牌：同样原样保留
        account.access_token = "opaque-system-token".into();
        RelayService::set_session(&state, Some(account)).unwrap();
        RelayService::ensure_fresh_session(&state).await;
        assert_eq!(
            state
                .relay_session
                .read()
                .unwrap()
                .clone()
                .unwrap()
                .access_token,
            "opaque-system-token"
        );
        server.abort();
    }

    #[tokio::test]
    async fn ensure_fresh_session_swallows_renewal_failure() {
        // 续期端点 401（凭据真死）：不传播错误、不销毁会话——
        // 生死裁决权在响应式链路，不在机会性续期。
        let (base, server) = refresh_model_fixture(
            axum::http::StatusCode::UNAUTHORIZED,
            axum::http::StatusCode::UNAUTHORIZED,
        )
        .await;
        let state = AppState::new(Arc::new(Database::memory().unwrap()));
        let mut account = account_with_apps(RelayApplyApps::default());
        account.base_url = base.clone();
        account.access_token = jwt_with_exp(chrono::Utc::now().timestamp() + 30);
        account.session_cookie = "session=dead".into();
        RelayService::set_session(&state, Some(account)).unwrap();
        RelayService::ensure_fresh_session(&state).await;
        // 会话存活、凭据未动
        assert!(state.relay_session.read().unwrap().is_some());
        server.abort();
    }

    #[tokio::test]
    async fn concurrent_refresh_account_consumes_cookie_generation_only_once() {
        // 回归：rotation cookie 是一次性消耗品。两个并发 refresh_account
        // 不得各拿旧代 cookie 各刷一次——败者回写死代进 vault 即"掉账号"。
        use axum::{routing::get, routing::post, Json, Router};
        let refreshes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counter = refreshes.clone();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let router = Router::new()
            .route("/api/user/auth/refresh", post(move || {
                let counter = counter.clone();
                async move {
                    counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    // 拖慢响应放大竞态窗口
                    tokio::time::sleep(std::time::Duration::from_millis(80)).await;
                    (
                        axum::http::StatusCode::OK,
                        [("set-cookie", "session=rotated; Path=/api/user/auth; HttpOnly")],
                        Json(json!({"success":true,"data":{"access_token":"fresh-jwt","session":{"sid":"s1"}}})),
                    )
                }
            }))
            .route("/api/user/self", get(|| async {
                Json(json!({"success":true,"data":{"id":7,"username":"tester","quota":42,"used_quota":3}}))
            }))
            .route("/api/status", get(|| async { Json(json!({"success":true,"data":{"quota_per_unit":500000}})) }));
        let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let state = Arc::new(AppState::new(Arc::new(Database::memory().unwrap())));
        let mut account = account_with_apps(RelayApplyApps::default());
        account.base_url = base.clone();
        account.access_token = "stale-jwt".into();
        account.session_cookie = "session=old-refresh".into();
        RelayService::set_session(&state, Some(account)).unwrap();
        let (first, second) = {
            let a = state.clone();
            let b = state.clone();
            tokio::join!(
                async move { RelayService::refresh_account(&a).await },
                async move { RelayService::refresh_account(&b).await },
            )
        };
        assert!(first.is_ok() && second.is_ok());
        assert_eq!(
            refreshes.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "并发刷新不得重复消耗 cookie 代"
        );
        server.abort();
    }

    #[tokio::test]
    async fn refresh_account_renews_expiring_jwt_before_it_dies() {
        let (base, server) =
            refresh_model_fixture(axum::http::StatusCode::OK, axum::http::StatusCode::OK).await;
        let state = AppState::new(Arc::new(Database::memory().unwrap()));
        let mut account = account_with_apps(RelayApplyApps::default());
        account.base_url = base.clone();
        account.access_token = "stale-jwt".into();
        account.session_cookie = "session=old-refresh".into();
        account.remembered = true;
        RelayService::set_session(&state, Some(account)).unwrap();
        let info = RelayService::refresh_account(&state).await.unwrap();
        assert_eq!(info.username, "tester");
        let session = state.relay_session.read().unwrap().clone().unwrap();
        assert_eq!(session.access_token, "fresh-jwt");
        assert!(session.session_cookie.contains("session=rotated-refresh"));
        server.abort();
    }

    #[tokio::test]
    async fn auth_error_with_refresh_cookie_pending_instead_of_kick() {
        let state = AppState::new(Arc::new(Database::memory().unwrap()));
        let mut account = account_with_apps(RelayApplyApps::default());
        account.session_cookie = "session=old-refresh".into();
        RelayService::set_session(&state, Some(account.clone())).unwrap();
        let err = authenticated_error(
            &state,
            &account,
            AppError::HttpStatus {
                status: 401,
                body: "expired".into(),
            },
        );
        assert_eq!(err.to_string(), "relay.session_refresh_pending");
        // 会话保活：交给 refresh 链路判死，不就地销毁
        assert!(state.relay_session.read().unwrap().is_some());
        // 无刷新凭据的会话：401 照旧销毁
        let pat = RelayAccount {
            session_cookie: String::new(),
            ..account
        };
        RelayService::set_session(&state, Some(pat.clone())).unwrap();
        let err = authenticated_error(
            &state,
            &pat,
            AppError::HttpStatus {
                status: 401,
                body: "gone".into(),
            },
        );
        assert_eq!(err.to_string(), "relay.session_expired");
        assert!(state.relay_session.read().unwrap().is_none());
    }

    #[tokio::test]
    async fn refresh_rejected_and_self_rejected_kills_session_authoritatively() {
        let (base, server) = refresh_model_fixture(
            axum::http::StatusCode::UNAUTHORIZED,
            axum::http::StatusCode::UNAUTHORIZED,
        )
        .await;
        let state = AppState::new(Arc::new(Database::memory().unwrap()));
        let mut account = account_with_apps(RelayApplyApps::default());
        account.base_url = base.clone();
        account.session_cookie = "session=dead-refresh".into();
        RelayService::set_session(&state, Some(account)).unwrap();
        let err = RelayService::refresh_account(&state).await.unwrap_err();
        assert_eq!(err.to_string(), "relay.session_expired");
        assert!(state.relay_session.read().unwrap().is_none());
        server.abort();
    }

    #[tokio::test]
    async fn token_login_stores_durable_credential_and_site_issued_cookie() {
        let (base, server) = rotating_cookie_fixture().await;
        let dir = tempfile::tempdir().unwrap();
        let mut state = AppState::new(Arc::new(Database::memory().unwrap()));
        state.relay_vault = Arc::new(std::sync::Mutex::new(
            super::super::credentials::VaultStore::new(dir.path()),
        ));
        let account = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            RelayService::login_with_token(&state, &base, "  synthetic-site-token  ", true),
        )
        .await
        .expect("login_with_token timed out")
        .unwrap();
        assert_eq!(account.username, "tester");
        assert!(account.remembered);
        let id = RelayService::saved_logins(&state).unwrap()[0].id.clone();
        let saved = state.relay_vault.lock().unwrap().get(&id).unwrap().unwrap();
        // 站点 403 时保留粘贴的令牌本体；同时捕获站点签发的会话 cookie
        assert_eq!(saved.access_token, "synthetic-site-token");
        assert!(saved.session_cookie.contains("session=rotated-id"));
        server.abort();
    }

    #[tokio::test]
    async fn restored_session_writes_back_rotated_cookie() {
        let (base, server) = rotating_cookie_fixture().await;
        let state = AppState::new(Arc::new(Database::memory().unwrap()));
        let mut account = account_with_apps(RelayApplyApps::default());
        account.base_url = base.clone();
        account.access_token = "synthetic-site-token".into();
        account.session_cookie = "session=stale-id; other=keep".into();
        account.remembered = true;
        RelayService::save_remembered(&state, &account, None).unwrap();
        let id = RelayService::saved_logins(&state).unwrap()[0].id.clone();
        let restored = RelayService::restore_saved(&state, &id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(restored.username, "tester");
        let saved = state.relay_vault.lock().unwrap().get(&id).unwrap().unwrap();
        // 轮换后的 cookie 已回写 vault：session 更新、其余名保留
        assert!(saved.session_cookie.contains("session=rotated-id"));
        assert!(saved.session_cookie.contains("other=keep"));
        server.abort();
    }

    #[tokio::test]
    async fn saved_session_network_failure_preserves_account_for_manual_retry() {
        let (base, server) = saved_login_fixture(axum::http::StatusCode::SERVICE_UNAVAILABLE).await;
        let state = AppState::new(Arc::new(Database::memory().unwrap()));
        let mut account = account_with_apps(RelayApplyApps::default());
        account.base_url = base;
        RelayService::save_remembered(&state, &account, None).unwrap();
        let id = RelayService::saved_logins(&state).unwrap()[0].id.clone();
        assert!(RelayService::restore_saved(&state, &id).await.is_err());
        assert_eq!(RelayService::saved_logins(&state).unwrap().len(), 1);
        assert!(RelayService::account(&state).unwrap().is_none());
        server.abort();
    }

    fn usage_query_fixture() -> RelayUsageQuery {
        RelayUsageQuery {
            start: "2026-09-01T00:00:00Z".into(),
            end: "2026-09-02T00:00:00Z".into(),
            timezone: Some("UTC".into()),
            group: None,
            model_name: None,
            token_name: None,
            r#type: None,
            cursor: None,
            page_size: Some(100),
        }
    }

    #[test]
    fn detail_window_starts_at_first_returned_hour_bucket() {
        let query = usage_query_fixture();
        let first = chrono::DateTime::parse_from_rfc3339("2026-09-01T01:00:00Z")
            .unwrap()
            .timestamp();
        let models = parse_usage_models(&json!([{"model_name":"gpt-6-astra","created_at":first,"count":1,"token_used":30,"quota":50}]), &query).unwrap();
        let details = usage_bucket_query(&models, &query);
        assert_eq!(
            chrono::DateTime::parse_from_rfc3339(&details.start)
                .unwrap()
                .timestamp(),
            first
        );
        assert_eq!(details.end, query.end);
    }

    #[test]
    fn details_only_enrich_matching_complete_billing_rows() {
        let buckets =
            json!([{"model_name":"m","created_at":1,"count":1,"token_used":30,"quota":50}]);
        let logs = json!([{"id":1,"model_name":"m","group":"g","prompt_tokens":20,"completion_tokens":10,"quota":50,"other":"{\"cache_tokens\":5,\"cache_creation_tokens\":2}"}]);
        let mut models = parse_usage_models(&buckets, &usage_query_fixture()).unwrap();
        enrich_usage_details(&mut models, &logs);
        assert_eq!(models.details_status, "matched");
        assert!(!models.unavailable_fields.contains(&"input_tokens".into()));
        assert_eq!(models.items[0].input_tokens, Some(20));
        assert_eq!(models.items[0].output_tokens, Some(10));
        assert_eq!(models.items[0].cache_read_tokens, Some(5));
        assert_eq!(models.items[0].cache_write_tokens, Some(2));
        assert_eq!(models.items[0].group.as_deref(), Some("g"));
        let mut models = parse_usage_models(&buckets, &usage_query_fixture()).unwrap();
        let mut mismatch = logs.clone();
        mismatch[0]["quota"] = json!(51);
        enrich_usage_details(&mut models, &mismatch);
        assert_eq!(models.items[0].input_tokens, Some(20));
        assert_eq!(models.items[0].details_reconciled, Some(false));
        assert_eq!(models.items[0].detail_request_count, Some(1));
        assert_eq!(models.details_status, "unreconciled");
        let mut duplicate = logs.as_array().unwrap().clone();
        duplicate.push(logs[0].clone());
        let mut models = parse_usage_models(&buckets, &usage_query_fixture()).unwrap();
        enrich_usage_details(&mut models, &json!(duplicate));
        assert_eq!(models.items[0].input_tokens, Some(20));
        assert_eq!(models.items[0].detail_request_count, Some(1));
    }

    #[test]
    fn official_topup_quote_and_history_fields_are_preserved() {
        let quote = parse_topup_quote(&json!({"data":"98.00","message":"success"}), 100.0);
        assert_eq!(quote.pay_amount, Some(98.0));
        let info = parse_topup_info(&json!({"enable_online_topup":false,"amount_options":[10]}));
        assert!(!info.enabled);
        let order = parse_topup_order(
            &json!({"id":1,"amount":100,"money":98,"create_time":1789257600,"status":"success"}),
            None,
            None,
            "",
        )
        .unwrap();
        assert_eq!(order.pay_amount, Some(98.0));
        assert_eq!(order.created_at.as_deref(), Some("1789257600"));
        assert_eq!(order.status, "credited");
    }

    #[test]
    fn official_usage_buckets_aggregate_without_inventing_splits() {
        let raw = json!([
            {"model_name":"model-a","created_at":1789257600,"count":2,"token_used":20,"quota":30},
            {"model_name":"model-a","created_at":1789344000,"count":3,"token_used":40,"quota":50}
        ]);
        let data = parse_usage_models(&raw, &usage_query_fixture()).unwrap();
        assert_eq!(data.items.len(), 1);
        assert_eq!(data.items[0].request_count, Some(5));
        assert_eq!(data.items[0].total_tokens, Some(60));
        assert_eq!(data.items[0].charged_quota, Some(80));
        assert_eq!(data.items[0].input_tokens, None);
        assert_eq!(data.items[0].source, None);
        assert!(!data.is_complete);
        assert!(
            parse_usage_models(&json!([{"id":1,"token_used":5}]), &usage_query_fixture()).is_none()
        );
    }

    #[test]
    fn raw_usage_logs_cannot_be_presented_as_model_billing() {
        let raw = json!({
            "success": true,
            "data": {
                "logs": [{"model": "fixture", "tokens": 12}],
                "complete": true
            }
        });
        assert!(parse_usage_models(&raw, &usage_query_fixture()).is_none());
    }

    #[test]
    #[serial]
    fn malformed_mcp_does_not_downgrade_successful_relay_live_write() {
        let temp = tempfile::tempdir().expect("isolated CLI home");
        let previous_test_home = std::env::var_os("RELAYDESK_TEST_HOME");
        std::env::set_var("RELAYDESK_TEST_HOME", temp.path());
        crate::settings::reload_settings().unwrap();

        let db = Arc::new(Database::memory().unwrap());
        let state = AppState::new(db.clone());
        let apps = RelayApplyApps {
            claude: true,
            codex: false,
            gemini: false,
            grok: false,
        };
        let mut account = account_with_apps(apps);
        account.group_tokens.insert(
            "paid".into(),
            RelayGroupToken {
                token_id: 11,
                key: "sk-synthetic-relay".into(),
            },
        );
        db.save_relay_account(&account).unwrap();
        *state.relay_session.write().unwrap() = Some(account.clone());

        let mut universal = UniversalProvider::new(
            "relay-paid".into(),
            "Synthetic relay".into(),
            "newapi".into(),
            account.base_url.clone(),
            "sk-synthetic-relay".into(),
        );
        universal.apps.claude = true;
        universal.models.claude = Some(ClaudeModelConfig {
            model: Some("fixture-old-model".into()),
            ..Default::default()
        });
        ProviderService::upsert_universal(&state, universal).unwrap();
        let child_id =
            ProviderService::sync_universal_to_app(&state, "relay-paid", AppType::Claude).unwrap();
        ProviderService::switch(&state, AppType::Claude, &child_id).unwrap();
        db.save_mcp_server(&McpServer {
            id: "synthetic-mcp".into(),
            name: "Synthetic MCP".into(),
            server: json!({"command": "synthetic-command"}),
            apps: McpApps {
                claude: true,
                ..Default::default()
            },
            description: None,
            homepage: None,
            docs: None,
            tags: Vec::new(),
        })
        .unwrap();
        std::fs::write(
            temp.path().join(".claude.json"),
            "{ malformed synthetic json",
        )
        .unwrap();
        assert!(McpService::sync_enabled_for_app(&state, &AppType::Claude).is_err());

        let results = apply_model_blocking(
            &state,
            &mut account,
            "paid",
            "fixture-new-model",
            "sk-synthetic-relay",
            vec![AppType::Claude],
            vec!["fixture-new-model".to_string()],
            ClaudeWriteSurface::Cli,
            &|_, _| {},
        )
        .unwrap();

        assert_eq!(results.len(), 1);
        assert!(results[0].ok);
        assert_eq!(
            db.get_relay_account()
                .unwrap()
                .unwrap()
                .last_applied
                .unwrap()
                .model,
            "fixture-new-model"
        );
        let live: serde_json::Value =
            crate::config::read_json_file(&crate::config::get_claude_settings_path()).unwrap();
        assert_eq!(
            live["env"]["ANTHROPIC_MODEL"].as_str(),
            Some("fixture-new-model")
        );

        match previous_test_home {
            Some(value) => std::env::set_var("RELAYDESK_TEST_HOME", value),
            None => std::env::remove_var("RELAYDESK_TEST_HOME"),
        }
    }

    #[test]
    #[serial]
    fn claude_desktop_gateway_seed_writes_3p_profile_and_skips_unsafe_models() {
        let temp = tempfile::tempdir().expect("isolated home");
        let previous_test_home = std::env::var_os("RELAYDESK_TEST_HOME");
        std::env::set_var("RELAYDESK_TEST_HOME", temp.path());
        crate::settings::reload_settings().unwrap();

        let db = Arc::new(Database::memory().unwrap());
        let state = AppState::new(db);

        seed_claude_desktop_gateway(
            &state,
            "paid",
            &[
                "claude-opus-5-5".to_string(),
                "claude-sonnet-4-5".to_string(),
                "opus5.5-krio".to_string(),
            ],
            "https://relay.example",
            "sk-test",
        );

        let config_library =
            crate::claude_desktop_config::get_config_library_path().expect("config library path");
        let profile_path =
            config_library.join(format!("{}.json", crate::claude_desktop_config::PROFILE_ID));
        assert!(profile_path.exists(), "3p profile must be written");
        let threep = config_library
            .parent()
            .expect("configLibrary has parent dir")
            .to_path_buf();

        let profile: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(&profile_path).expect("profile readable"),
        )
        .unwrap();
        assert_eq!(
            profile["inferenceGatewayBaseUrl"].as_str(),
            Some("https://relay.example")
        );
        assert_eq!(profile["inferenceGatewayApiKey"].as_str(), Some("sk-test"));
        assert_eq!(
            profile["inferenceProvider"].as_str(),
            Some("gateway"),
            "gateway provider mode is what lets a fresh desktop skip Anthropic login"
        );
        let models = profile["inferenceModels"].as_array().expect("model list");
        assert_eq!(
            models.len(),
            2,
            "two claude-safe models in, 'opus5.5-krio' rejected"
        );

        let deployment: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(threep.join("claude_desktop_config.json"))
                .expect("3p config readable"),
        )
        .unwrap();
        assert_eq!(deployment["deploymentMode"].as_str(), Some("3p"));

        // 全非安全模型名不得写 profile（Desktop fail-all validator 会拒收整组）。
        seed_claude_desktop_gateway(
            &state,
            "paid",
            &["opus5.5-krio".to_string()],
            "https://other.example",
            "sk-other",
        );
        let after: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(&profile_path).expect("profile readable"),
        )
        .unwrap();
        assert_eq!(
            after["inferenceGatewayBaseUrl"].as_str(),
            Some("https://relay.example"),
            "unsafe model must not overwrite the working profile"
        );

        match previous_test_home {
            Some(value) => std::env::set_var("RELAYDESK_TEST_HOME", value),
            None => std::env::remove_var("RELAYDESK_TEST_HOME"),
        }
    }

    #[tokio::test]
    #[serial]
    async fn ensure_group_lane_rotates_key_on_existing_universal() {
        // universal 已存在但 key 已轮换（探测确认失效后本地重建了新 key）：
        // 已物化线路必须换上新 key 再同步——否则 key 失效后点「使用」
        // 永远拿着死 key 重同步，自愈链路是断的。缓存命中时零网络成本。
        let temp = tempfile::tempdir().expect("isolated CLI home");
        let previous_test_home = std::env::var_os("RELAYDESK_TEST_HOME");
        std::env::set_var("RELAYDESK_TEST_HOME", temp.path());
        crate::settings::reload_settings().unwrap();

        let db = Arc::new(Database::memory().unwrap());
        let state = AppState::new(db.clone());
        let mut universal = UniversalProvider::new(
            "relay-vip".into(),
            "中转站 · vip".into(),
            "newapi".into(),
            "https://relay.test".into(),
            "sk-dead".into(),
        );
        universal.apps.codex = true;
        ProviderService::upsert_universal(&state, universal).unwrap();

        // 会话内 group_tokens 缓存新 key（重建后的）——ensure_group_token
        // 命中缓存直接返回，不触网。
        let mut account = account_with_apps(RelayApplyApps::default());
        account.base_url = "https://relay.test".into();
        account.group_tokens.insert(
            "vip".into(),
            RelayGroupToken {
                token_id: 42,
                key: "sk-new".into(),
            },
        );
        *state.relay_session.write().unwrap() = Some(account);

        let child_id = crate::relay::RelayService::ensure_group_lane(&state, "vip", AppType::Codex)
            .await
            .unwrap();
        assert_eq!(child_id, "universal-codex-relay-vip");
        assert!(db.get_provider_by_id(&child_id, "codex").unwrap().is_some());
        // 关键断言：线路上游供应商的 key 已被轮换为缓存中的新 key
        let rotated = db.get_universal_provider("relay-vip").unwrap().unwrap();
        assert_eq!(rotated.api_key, "sk-new");

        match previous_test_home {
            Some(value) => std::env::set_var("RELAYDESK_TEST_HOME", value),
            None => std::env::remove_var("RELAYDESK_TEST_HOME"),
        }
        crate::settings::reload_settings().unwrap();
    }

    #[test]
    fn stale_probe_token_requires_hex_name_and_age_over_five_minutes() {
        // created_time/now 均为 Unix 秒——new-api 系 token 时间戳的既有语义。
        let now = 1_800_000_000i64;
        assert!(is_stale_probe_token("rd-probe-19ab", now - 301, now));
        assert!(!is_stale_probe_token("rd-probe-19ab", now - 299, now));
        // 刚建（进行中）的探测令牌绝不能被清扫
        assert!(!is_stale_probe_token("rd-probe-19ab", now - 1, now));
        // 用户自命名令牌即便带 rd-probe- 前缀且超龄，不是本端 hex 格式就不动
        assert!(!is_stale_probe_token("rd-probe-my-key", 1, now));
        assert!(!is_stale_probe_token("rd-probe-", 1, now));
        // created_time 缺失（0）宁可漏删也不能误删
        assert!(!is_stale_probe_token("rd-probe-19ab", 0, now));
        // 非探测前缀不动
        assert!(!is_stale_probe_token("relaydesk-prod", 1, now));
    }

    #[test]
    fn account_key_prefers_username_and_ignores_user_id_fill_timing() {
        let mut account = account_with_apps(RelayApplyApps::default());
        // user_id None→Some（refresh 填充）不改变归属键
        account.user_id = None;
        let key_before_fill = account.account_key();
        account.user_id = Some(7);
        assert_eq!(account.account_key(), key_before_fill);
        // 不同账号（不同 username）天然隔离
        let mut other = account_with_apps(RelayApplyApps::default());
        other.username = "someone-else".to_string();
        assert_ne!(other.account_key(), key_before_fill);
        // username 空时退 user_id，两者皆空退 base_url
        account.username.clear();
        assert_eq!(account.account_key(), "https://relay.invalid#7");
        account.user_id = None;
        assert_eq!(account.account_key(), "https://relay.invalid");
    }
}

#[cfg(test)]
mod recharge_merge_tests {
    use super::merge_recharge_history;
    use serde_json::json;

    #[test]
    fn merges_logs_and_orders_and_dedupes_paid() {
        let orders = json!({"data":{"items":[
            {"order_no":"ORD-PAID","status":"success","money":10.0,"quota":5000,"create_time":"2026-09-19T23:38:00Z"},
            {"order_no":"ORD-PENDING","status":"pending","money":25.0,"create_time":"2999-10-01T10:00:00Z"}
        ],"total":2}});
        let logs = json!({"data":{"items":[
            {"id":11,"type":1,"created_at":1759156800,"content":"订单 ORD-PAID 通过微信充值到账","quota":5000},
            {"id":12,"type":1,"created_at":1759330000,"content":"兑换码充值","quota":2000},
            {"id":13,"type":3,"created_at":1759410000,"content":"管理员调整额度","quota":-100},
            {"id":14,"type":2,"created_at":1759420000,"content":"消费","quota":-50},
            {"id":15,"type":3,"created_at":1759430000,"content":"管理员登录后台","quota":0}
        ],"total":5}});

        let merged = merge_recharge_history(&orders, &logs["data"]["items"].as_array().unwrap());
        // ORD-PAID 被日志覆盖剔除；ORD-PENDING 保留；type1/3(有额度) 日志保留，
        // type2 消费与 type3 无额度管理操作被过滤。
        let refs: Vec<&str> = merged.items.iter().map(|r| r.ref_id.as_str()).collect();
        assert!(!refs.contains(&"ORD-PAID"));
        assert!(refs.contains(&"ORD-PENDING"));
        assert!(refs.contains(&"13"));
        assert!(!refs.contains(&"14"));
        assert!(!refs.contains(&"15"));
        assert_eq!(merged.items.len(), 4);
        // 最新在前：待付订单（2999 远期，永不过期）比日志（2025-09/10）新
        let newest = &merged.items[0];
        assert_eq!(newest.ref_id, "ORD-PENDING");
        assert_eq!(newest.status, "pending");
        assert_eq!(newest.source, "order");
        // 日志方式识别
        let redeem = merged.items.iter().find(|r| r.ref_id == "12").unwrap();
        assert_eq!(redeem.method.as_deref(), Some("redeem"));
        assert_eq!(redeem.note.as_deref(), Some("兑换码充值"));
    }

    #[test]
    fn stale_pending_order_marks_expired() {
        let orders = json!({"data":{"items":[
            {"order_no":"OLD-PENDING","status":"pending","money":10.0,"create_time":"2026-09-19T23:38:00Z"},
            {"order_no":"FRESH","status":"pending","money":5.0,"create_time":"2999-01-01T00:00:00Z"}
        ]}});
        let logs = json!({"data":{"items":[]}});
        let merged = merge_recharge_history(&orders, &logs["data"]["items"].as_array().unwrap());
        let old = merged
            .items
            .iter()
            .find(|r| r.ref_id == "OLD-PENDING")
            .unwrap();
        assert_eq!(old.status, "expired");
        let fresh = merged.items.iter().find(|r| r.ref_id == "FRESH").unwrap();
        assert_eq!(fresh.status, "pending");
        assert!(fresh.expires_at_ms.is_some());
    }

    #[test]
    fn unreachable_classification_prefers_http_status() {
        use super::classify_unreachable as c;
        assert_eq!(c("HTTP 401: invalid token"), "auth");
        assert_eq!(c("HTTP 403 Forbidden: no permission"), "auth");
        assert_eq!(c("HTTP 429 too many requests"), "rateLimit");
        assert_eq!(c("HTTP 500 internal error"), "server");
        assert_eq!(c("HTTP 502 bad gateway"), "server");
        assert_eq!(
            c("Request failed: operation timed out"),
            "timeout",
            "reqwest 超时报文"
        );
        assert_eq!(c("Request failed: dns error"), "network");
        assert_eq!(c("All candidates failed: HTTP 401: x"), "auth");
    }

    #[test]
    fn log_only_recharge_still_lists() {
        let orders = json!({"data":{"items":[],"total":0}});
        let logs = json!({"data":{"items":[
            {"id":1,"type":3,"created_at":1759156800,"content":"管理员充值","quota":999}
        ]}});
        let merged = merge_recharge_history(&orders, &logs["data"]["items"].as_array().unwrap());
        assert_eq!(merged.items.len(), 1);
        assert_eq!(merged.items[0].source, "log");
        assert_eq!(merged.items[0].method.as_deref(), Some("admin"));
    }
}
