use std::collections::{HashMap, HashSet};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::store::AppState;

const CACHE_KEY: &str = "relaydesk_tool_registry_v1";
const REFRESHED_AT_KEY: &str = "relaydesk_tool_registry_refreshed_at_v1";
const ATTEMPTED_AT_KEY: &str = "relaydesk_tool_registry_attempted_at_v1";
const REFRESH_INTERVAL_SECONDS: u64 = 24 * 60 * 60;
const RETRY_INTERVAL_SECONDS: u64 = 60 * 60;
const REGISTRY_URL: Option<&str> = option_env!("RELAYDESK_TOOL_REGISTRY_URL");

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopToolDefinition {
    pub app_name: String,
    pub display_name: String,
    #[serde(default)]
    pub reads_cli_config: bool,
    /// macOS 身份核验：Some 时目录命中还须 CFBundleIdentifier 一致才认账——
    /// 同名第三方壳（比如非官方"Claude.app"）不会被误检误启。
    #[serde(default)]
    pub bundle_id: Option<String>,
    /// 桌面端自身有账号门控（如 Claude.app 不登录进不去主界面）：应用配置
    /// 只对其内嵌 Code 会话生效，无官方账号的用户应走 CLI。
    #[serde(default)]
    pub requires_login: bool,
    /// Windows 检测线索：常见安装目录名、卸载注册表 DisplayName 子串、MSIX 包名
    /// 共用同一名称做大小写不敏感匹配。为空表示该桌面端无 Windows 版本。
    #[serde(default)]
    pub windows_names: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolDefinition {
    pub display_name: String,
    pub installer_source: String,
    pub docs_url: String,
    /// 桌面端官方下载页（无桌面端或"仅 CLI 已足够"的工具为 None）。
    #[serde(default)]
    pub desktop_url: Option<String>,
    #[serde(default)]
    pub desktop_apps: Vec<DesktopToolDefinition>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ToolRegistry {
    pub version: u32,
    pub tools: HashMap<String, ToolDefinition>,
}

pub fn builtin_registry() -> ToolRegistry {
    ToolRegistry {
        version: 1,
        tools: HashMap::from([
            (
                "claude".to_string(),
                ToolDefinition {
                    display_name: "Claude Code".to_string(),
                    installer_source: "Anthropic official installer · npm fallback".to_string(),
                    docs_url: "https://code.claude.com/docs/en/setup".to_string(),
                    desktop_url: Some("https://claude.ai/download".to_string()),
                    desktop_apps: vec![DesktopToolDefinition {
                        app_name: "Claude.app".to_string(),
                        display_name: "Claude desktop".to_string(),
                        // 实测验证（v2.2553.1）：桌面端内嵌 Claude Code 会话以
                        // settingSources:["user"] 启动，user 源即
                        // ~/.claude/settings.json——正是 relay 写入的目标文件。
                        reads_cli_config: true,
                        bundle_id: Some("com.anthropic.claudefordesktop".to_string()),
                        // 1p 模式才需 Anthropic 账号；RelayDesk apply 会写 3p 网关
                        // profile（deploymentMode=3p + inferenceGateway*）直通中转站，
                        // 全新安装的桌面端免登录即用。
                        requires_login: false,
                        // Windows 版可能为 Store/MSIX（Claude_*）或经典安装包；
                        // 检测覆盖 Appx、卸载登记名 "Claude" 与安装目录 %LOCALAPPDATA%\AnthropicClaude。
                        windows_names: vec!["Claude".to_string(), "AnthropicClaude".to_string()],
                    }],
                },
            ),
            (
                "codex".to_string(),
                ToolDefinition {
                    display_name: "OpenAI Codex".to_string(),
                    installer_source: "npm · @openai/codex".to_string(),
                    docs_url: "https://developers.openai.com/codex/cli/".to_string(),
                    desktop_url: Some("https://chatgpt.com/download".to_string()),
                    desktop_apps: vec![
                        DesktopToolDefinition {
                            app_name: "ChatGPT.app".to_string(),
                            display_name: "ChatGPT (Codex)".to_string(),
                            reads_cli_config: true,
                            bundle_id: Some("com.openai.codex".to_string()),
                            // ChatGPT 桌面端同样账号门控（OpenAI 登录）。
                            requires_login: true,
                            // Windows 版为 Store MSIX（OpenAI.ChatGPT-Desktop），
                            // 卸载表与 Appx 查询均按 "ChatGPT" 子串命中。
                            windows_names: vec!["ChatGPT".to_string()],
                        },
                        DesktopToolDefinition {
                            app_name: "Codex.app".to_string(),
                            display_name: "Codex (legacy name)".to_string(),
                            reads_cli_config: true,
                            bundle_id: Some("com.openai.codex".to_string()),
                            requires_login: true,
                            windows_names: vec!["Codex".to_string()],
                        },
                    ],
                },
            ),
            (
                "gemini".to_string(),
                ToolDefinition {
                    display_name: "Gemini CLI".to_string(),
                    installer_source: "npm · @google/gemini-cli".to_string(),
                    docs_url: "https://geminicli.com/docs/get-started/installation/".to_string(),
                    // Google 官方桌面端：macOS(Apple Silicon, Sequoia+) 与
                    // Windows 10/11 (x64+ARM64)。不读 CLI 配置，仅检测+下载入口。
                    desktop_url: Some("https://gemini.google/desktop".to_string()),
                    desktop_apps: vec![DesktopToolDefinition {
                        app_name: "Gemini.app".to_string(),
                        display_name: "Gemini desktop".to_string(),
                        reads_cli_config: false,
                        bundle_id: None,
                        requires_login: true,
                        // Windows 版卸载登记/包名按 "Gemini" 子串命中。
                        windows_names: vec!["Gemini".to_string()],
                    }],
                },
            ),
            (
                "grok".to_string(),
                ToolDefinition {
                    display_name: "Grok Build".to_string(),
                    installer_source: "xAI official installer · npm fallback".to_string(),
                    docs_url: "https://docs.x.ai/docs/grok-code-fast-1".to_string(),
                    // Grok.app 是独立消费端，不读 ~/.grok/config.toml
                    desktop_url: Some("https://grok.com/download".to_string()),
                    desktop_apps: vec![DesktopToolDefinition {
                        app_name: "Grok.app".to_string(),
                        display_name: "Grok desktop".to_string(),
                        reads_cli_config: false,
                        bundle_id: None,
                        requires_login: true,
                        windows_names: vec!["Grok".to_string()],
                    }],
                },
            ),
            (
                "devin".to_string(),
                ToolDefinition {
                    display_name: "Devin".to_string(),
                    installer_source: "Devin official installer · npm fallback".to_string(),
                    docs_url: "https://docs.devin.ai/cli".to_string(),
                    // Devin Desktop（原 Windsurf）：macOS/Windows/Linux 公开下载。
                    // 走自家账号体系，不读 CLI 配置。
                    desktop_url: Some("https://devin.ai/download".to_string()),
                    desktop_apps: vec![
                        DesktopToolDefinition {
                            app_name: "Devin.app".to_string(),
                            display_name: "Devin Desktop".to_string(),
                            reads_cli_config: false,
                            bundle_id: None,
                            requires_login: true,
                            // Windows 安装登记名可能仍是旧名 Windsurf。
                            windows_names: vec!["Devin".to_string(), "Windsurf".to_string()],
                        },
                        DesktopToolDefinition {
                            app_name: "Windsurf.app".to_string(),
                            display_name: "Windsurf (旧名)".to_string(),
                            reads_cli_config: false,
                            bundle_id: None,
                            requires_login: true,
                            windows_names: vec![],
                        },
                    ],
                },
            ),
        ]),
    }
}

pub fn cached_registry(state: &AppState) -> ToolRegistry {
    state
        .db
        .get_setting(CACHE_KEY)
        .ok()
        .flatten()
        .and_then(|value| serde_json::from_str::<ToolRegistry>(&value).ok())
        .filter(validate_registry)
        .unwrap_or_else(builtin_registry)
}

pub async fn refresh_registry_if_due(state: &AppState) -> ToolRegistry {
    let cached = cached_registry(state);
    let Some(url) = REGISTRY_URL else {
        return cached;
    };
    let now = unix_timestamp();
    let refreshed_at = state
        .db
        .get_setting(REFRESHED_AT_KEY)
        .ok()
        .flatten()
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(0);
    if now.saturating_sub(refreshed_at) < REFRESH_INTERVAL_SECONDS {
        return cached;
    }
    let attempted_at = state
        .db
        .get_setting(ATTEMPTED_AT_KEY)
        .ok()
        .flatten()
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(0);
    if now.saturating_sub(attempted_at) < RETRY_INTERVAL_SECONDS {
        return cached;
    }
    let _ = state.db.set_setting(ATTEMPTED_AT_KEY, &now.to_string());
    let response = match reqwest::Client::new()
        .get(url)
        .timeout(std::time::Duration::from_secs(5))
        .send()
        .await
    {
        Ok(response) if response.status().is_success() => response,
        _ => return cached,
    };
    let registry = match response.json::<ToolRegistry>().await {
        Ok(registry) if validate_registry(&registry) => registry,
        _ => return cached,
    };
    if let Ok(value) = serde_json::to_string(&registry) {
        let _ = state.db.set_setting(CACHE_KEY, &value);
        let _ = state.db.set_setting(REFRESHED_AT_KEY, &now.to_string());
    }
    registry
}

fn validate_registry(registry: &ToolRegistry) -> bool {
    // 远端注册表只能在此白名单内增减工具：3 个核心 apply 目标必须在场，
    // 未知工具 id 一律拒绝（防止远端下发任意可执行探测名）。
    if registry.version != 1 || registry.tools.len() > 10 {
        return false;
    }
    let required: HashSet<&str> = ["claude", "codex", "gemini"].into_iter().collect();
    let allowed: HashSet<&str> = [
        "claude", "codex", "gemini", "grok", "devin", "opencode", "openclaw", "hermes", "pi",
    ]
    .into_iter()
    .collect();
    let keys: HashSet<&str> = registry.tools.keys().map(String::as_str).collect();
    if !required.is_subset(&keys) || !keys.is_subset(&allowed) {
        return false;
    }
    registry.tools.values().all(|tool| {
        !tool.display_name.trim().is_empty()
            && !tool.installer_source.trim().is_empty()
            && tool.installer_source.len() <= 200
            && is_https_url(&tool.docs_url)
            && tool
                .desktop_url
                .as_deref()
                .map(is_https_url)
                .unwrap_or(true)
            && tool.desktop_apps.len() <= 4
            && tool.desktop_apps.iter().all(|desktop| {
                !desktop.display_name.trim().is_empty()
                    && valid_app_name(&desktop.app_name)
                    && desktop.windows_names.len() <= 8
                    && desktop
                        .windows_names
                        .iter()
                        .all(|name| valid_windows_name(name))
            })
    })
}

fn is_https_url(value: &str) -> bool {
    value.starts_with("https://") && value.len() <= 300
}

fn valid_app_name(value: &str) -> bool {
    value.ends_with(".app")
        && value.len() <= 100
        && !value.contains('/')
        && !value.contains('\\')
        && !value.contains("..")
}

/// Windows 检测名只允许纯显示名/包名片段：禁止路径分隔符与通配符注入，
/// 使其可安全拼进目录路径、DisplayName 子串匹配与 Appx `-Name` 过滤。
fn valid_windows_name(value: &str) -> bool {
    !value.trim().is_empty()
        && value.len() <= 60
        && !value.contains('/')
        && !value.contains('\\')
        && !value.contains("..")
        && !value.contains('*')
        && !value.contains('\'')
        && !value.contains('"')
}

fn unix_timestamp() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_registry_tracks_current_codex_desktop_name() {
        let registry = builtin_registry();
        let codex = &registry.tools["codex"];
        assert_eq!(codex.desktop_apps[0].app_name, "ChatGPT.app");
        assert!(codex.desktop_apps[0].reads_cli_config);
        // Claude.app 已实测：内嵌 Claude Code 会话读 ~/.claude/settings.json
        assert!(registry.tools["claude"].desktop_apps[0].reads_cli_config);
        assert!(!registry.tools["gemini"].desktop_apps[0].reads_cli_config);
    }

    #[test]
    fn validation_rejects_untrusted_paths_and_incomplete_catalogs() {
        let mut registry = builtin_registry();
        registry.tools.get_mut("claude").unwrap().desktop_apps[0].app_name =
            "../Claude.app".to_string();
        assert!(!validate_registry(&registry));
        let mut registry = builtin_registry();
        registry.tools.remove("gemini");
        assert!(!validate_registry(&registry));
    }

    #[test]
    fn validation_rejects_unsafe_windows_names() {
        for bad in ["Claude**", "..\\x", "a/b", "x'y", "x\"y", "", "   "] {
            let mut registry = builtin_registry();
            registry.tools.get_mut("claude").unwrap().desktop_apps[0].windows_names =
                vec![bad.to_string()];
            assert!(!validate_registry(&registry), "accepted {bad:?}");
        }
        assert!(validate_registry(&builtin_registry()));
    }

    #[test]
    fn install_preview_comes_from_the_backend_command_builder() {
        let command = crate::commands::tool_install_command_preview("claude").unwrap();
        #[cfg(not(target_os = "windows"))]
        {
            assert!(command.contains("https://claude.ai/install.sh"));
            assert!(command.contains("@anthropic-ai/claude-code@latest"));
        }
        #[cfg(target_os = "windows")]
        assert!(command.contains("@anthropic-ai/claude-code@latest"));
    }
}
