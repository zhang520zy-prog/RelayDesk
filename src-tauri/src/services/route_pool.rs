//! 路由分组（RoutePool）：用户自由圈选同一应用端下的线路组成一个分组，
//! 分组本身是一条"虚拟线路"（providers 表一行，meta.provider_type=
//! "route_pool"），进故障转移队列占一格；被路由器选中时展开为成员线路，
//! 成员各自的熔断/沉底/统计独立。成员不允许再是分组（不嵌套，防循环）。

use crate::database::Database;
use crate::error::AppError;
use crate::provider::{Provider, ProviderMeta};
use serde_json::json;

pub const POOL_PROVIDER_TYPE: &str = "route_pool";
pub const POOL_ID_PREFIX: &str = "pool-";

// D5：分组策略与应用级一致，只允许 smart/order/rotate/weight；
// 存量 fast/usage/sticky 读取时归一为 smart（见 pool_strategy）。
const POOL_STRATEGIES: &[&str] = &["smart", "order", "rotate", "weight"];

#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RoutePoolMemberView {
    pub id: String,
    pub name: String,
}

#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RoutePoolView {
    pub id: String,
    pub name: String,
    pub strategy: String,
    pub members: Vec<RoutePoolMemberView>,
    /// 模型匹配模式（glob `*`，大小写不敏感）。空列表=承接所有模型。
    pub models: Vec<String>,
    pub in_queue: bool,
}

fn new_pool_id(app_type: &str) -> String {
    let suffix = uuid::Uuid::new_v4().simple().to_string();
    format!("{POOL_ID_PREFIX}{app_type}-{}", &suffix[..8])
}

/// 分组 settings_config 结构：{"poolMembers":[provider_id...], "poolStrategy":"order"}
pub fn pool_member_ids(provider: &Provider) -> Vec<String> {
    provider
        .settings_config
        .get("poolMembers")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

pub fn pool_strategy(provider: &Provider) -> String {
    let raw = provider
        .settings_config
        .get("poolStrategy")
        .and_then(|v| v.as_str())
        .unwrap_or("order");
    // 存量废弃策略归一为 smart（与应用级 migrate/normalize 同策略）
    match raw {
        "smart" | "order" | "rotate" | "weight" => raw.to_string(),
        "usage" | "fast" | "sticky" => "smart".to_string(),
        _ => "order".to_string(),
    }
}

/// 分组的模型匹配模式列表（settings_config.poolModels）。
/// 已存小写形式；空列表=不限模型。
pub fn pool_models(provider: &Provider) -> Vec<String> {
    provider
        .settings_config
        .get("poolModels")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(|s| s.trim().to_lowercase()))
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

/// 分组是否承接该请求模型：
/// - 未配置模型模式 → 承接所有请求（向后兼容，也是默认形态）
/// - 请求不带模型名（模型列表等只读端点）→ 所有分组都承接，
///   否则纯分组队列会把 /v1/models 这类端点饿死
/// - 带模型名 → 任一 glob 模式命中即承接（`*` 通配，大小写不敏感）
pub fn pool_matches_model(provider: &Provider, request_model: Option<&str>) -> bool {
    let patterns = pool_models(provider);
    if patterns.is_empty() {
        return true;
    }
    let Some(model) = request_model.map(str::trim).filter(|m| !m.is_empty()) else {
        return true;
    };
    let model = model.to_lowercase();
    patterns.iter().any(|p| glob_match(p, &model))
}

/// `*` 通配的锚定 glob 匹配（无 `*` 即精确匹配）。双方须已小写化。
fn glob_match(pattern: &str, text: &str) -> bool {
    let (p, t) = (pattern.as_bytes(), text.as_bytes());
    let (mut pi, mut ti) = (0usize, 0usize);
    let mut star: Option<usize> = None;
    let mut star_t = 0usize;
    while ti < t.len() {
        if pi < p.len() && p[pi] == t[ti] {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == b'*' {
            star = Some(pi);
            pi += 1;
            star_t = ti;
        } else if let Some(s) = star {
            pi = s + 1;
            star_t += 1;
            ti = star_t;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == b'*' {
        pi += 1;
    }
    pi == p.len()
}

/// 清洗模型模式：trim、转小写、去空、按序去重。
fn sanitize_models(models: &[String]) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    models
        .iter()
        .map(|m| m.trim().to_lowercase())
        .filter(|m| !m.is_empty())
        .filter(|m| seen.insert(m.clone()))
        .collect()
}

pub fn create_route_pool(db: &Database, app_type: &str, name: &str) -> Result<Provider, AppError> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err(AppError::Message("分组名不能为空".to_string()));
    }
    let mut meta = ProviderMeta::default();
    meta.provider_type = Some(POOL_PROVIDER_TYPE.to_string());
    let provider = Provider {
        id: new_pool_id(app_type),
        name: trimmed.to_string(),
        settings_config: json!({"poolMembers": [], "poolStrategy": "order"}),
        website_url: None,
        category: None,
        created_at: Some(chrono::Utc::now().timestamp_millis()),
        sort_index: None,
        notes: None,
        meta: Some(meta),
        icon: None,
        icon_color: None,
        in_failover_queue: false,
    };
    db.save_provider(app_type, &provider)?;
    Ok(provider)
}

/// 校验并清洗成员列表：必须存在、属于同一应用端、不是分组自身；保持传入顺序去重。
fn sanitize_members(
    db: &Database,
    app_type: &str,
    member_ids: &[String],
) -> Result<Vec<String>, AppError> {
    let all = db.get_all_providers(app_type)?;
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::with_capacity(member_ids.len());
    for id in member_ids {
        let Some(member) = all.get(id) else {
            return Err(AppError::Message(format!("成员线路不存在: {id}")));
        };
        if member.is_route_pool() {
            return Err(AppError::Message("分组不能嵌套分组".to_string()));
        }
        if seen.insert(id.clone()) {
            out.push(id.clone());
        }
    }
    Ok(out)
}

pub fn update_route_pool(
    db: &Database,
    app_type: &str,
    pool_id: &str,
    name: Option<&str>,
    member_ids: Option<&[String]>,
    strategy: Option<&str>,
    models: Option<&[String]>,
) -> Result<Provider, AppError> {
    let mut pool = db
        .get_provider_by_id(pool_id, app_type)?
        .filter(|p| p.is_route_pool())
        .ok_or_else(|| AppError::Message("路由分组不存在".to_string()))?;

    if let Some(name) = name {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return Err(AppError::Message("分组名不能为空".to_string()));
        }
        pool.name = trimmed.to_string();
    }
    if let Some(ids) = member_ids {
        let clean = sanitize_members(db, app_type, ids)?;
        pool.settings_config["poolMembers"] = json!(clean);
    }
    if let Some(strategy) = strategy {
        if !POOL_STRATEGIES.contains(&strategy) {
            return Err(AppError::Message(format!("未知分组策略: {strategy}")));
        }
        pool.settings_config["poolStrategy"] = json!(strategy);
    }
    if let Some(models) = models {
        pool.settings_config["poolModels"] = json!(sanitize_models(models));
    }
    db.save_provider(app_type, &pool)?;

    // 有成员即入队：分组加了人却不入队=保存了个寂寞，用户无法感知生效。
    // add_to_failover_queue 幂等（已在队列的只置标志位）。
    if !pool_member_ids(&pool).is_empty() && !pool.in_failover_queue {
        db.add_to_failover_queue(app_type, &pool.id)?;
    }
    Ok(pool)
}

pub fn delete_route_pool(db: &Database, app_type: &str, pool_id: &str) -> Result<(), AppError> {
    let pool = db
        .get_provider_by_id(pool_id, app_type)?
        .filter(|p| p.is_route_pool())
        .ok_or_else(|| AppError::Message("路由分组不存在".to_string()))?;
    // 分组只是容器，成员线路不受影响；providers 行删除后队列自然清掉
    db.delete_provider(app_type, &pool.id)
}

pub fn list_route_pools(db: &Database, app_type: &str) -> Result<Vec<RoutePoolView>, AppError> {
    let all = db.get_all_providers(app_type)?;
    let mut pools: Vec<RoutePoolView> = all
        .values()
        .filter(|p| p.is_route_pool())
        .map(|p| RoutePoolView {
            id: p.id.clone(),
            name: p.name.clone(),
            strategy: pool_strategy(p),
            models: pool_models(p),
            members: pool_member_ids(p)
                .into_iter()
                .filter_map(|id| {
                    all.get(&id).map(|m| RoutePoolMemberView {
                        id: m.id.clone(),
                        name: m.name.clone(),
                    })
                })
                .collect(),
            in_queue: p.in_failover_queue,
        })
        .collect();
    pools.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(pools)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn lane(id: &str) -> Provider {
        Provider::with_id(id.to_string(), format!("Lane {id}"), json!({}), None)
    }

    #[test]
    fn create_update_list_delete_pool_roundtrip() {
        let db = Database::memory().unwrap();
        db.save_provider("claude", &lane("a")).unwrap();
        db.save_provider("claude", &lane("b")).unwrap();

        let pool = create_route_pool(&db, "claude", "省钱组").unwrap();
        assert!(pool.id.starts_with("pool-claude-"));

        let updated = update_route_pool(
            &db,
            "claude",
            &pool.id,
            None,
            Some(&["a".into(), "b".into(), "a".into()]), // 重复成员去重
            Some("rotate"),
            None,
        )
        .unwrap();
        assert_eq!(pool_member_ids(&updated), vec!["a", "b"]);
        assert_eq!(pool_strategy(&updated), "rotate");

        let pools = list_route_pools(&db, "claude").unwrap();
        assert_eq!(pools.len(), 1);
        assert_eq!(pools[0].members.len(), 2);

        delete_route_pool(&db, "claude", &pool.id).unwrap();
        assert!(list_route_pools(&db, "claude").unwrap().is_empty());
        // 成员线路不受影响
        assert!(db.get_provider_by_id("a", "claude").unwrap().is_some());
    }

    /// D5：存量 fast/usage/sticky 分组策略读取时归一为 smart。
    #[test]
    fn legacy_pool_strategy_normalizes_to_smart() {
        for legacy in ["fast", "usage", "sticky"] {
            let mut p = lane("x");
            p.settings_config = json!({"poolStrategy": legacy});
            assert_eq!(pool_strategy(&p), "smart", "{legacy} 应归一为 smart");
        }
        for valid in ["smart", "order", "rotate", "weight"] {
            let mut p = lane("x");
            p.settings_config = json!({"poolStrategy": valid});
            assert_eq!(pool_strategy(&p), valid);
        }
    }

    #[test]
    fn update_rejects_nested_pool_and_foreign_members() {
        let db = Database::memory().unwrap();
        db.save_provider("claude", &lane("a")).unwrap();
        let pool_a = create_route_pool(&db, "claude", "A").unwrap();
        let pool_b = create_route_pool(&db, "claude", "B").unwrap();
        // gemini 端线路不能进 claude 组
        db.save_provider("gemini", &lane("g1")).unwrap();

        assert!(update_route_pool(
            &db,
            "claude",
            &pool_a.id,
            None,
            Some(&[pool_b.id.clone()]),
            None,
            None,
        )
        .is_err());
        assert!(update_route_pool(
            &db,
            "claude",
            &pool_a.id,
            None,
            Some(&["g1".into()]),
            None,
            None,
        )
        .is_err());
        assert!(
            update_route_pool(&db, "claude", &pool_a.id, None, None, Some("bogus"), None,).is_err()
        );
        // 非分组 id 不能走分组更新/删除
        db.save_provider("claude", &lane("plain")).unwrap();
        assert!(update_route_pool(&db, "claude", "plain", None, None, None, None).is_err());
        assert!(delete_route_pool(&db, "claude", "plain").is_err());
    }

    #[test]
    fn pool_models_sanitized_and_matched() {
        let db = Database::memory().unwrap();
        let pool = create_route_pool(&db, "claude", "M").unwrap();

        let updated = update_route_pool(
            &db,
            "claude",
            &pool.id,
            None,
            None,
            None,
            Some(&[
                "  Claude-Sonnet* ".into(),
                "gpt-5".into(),
                "claude-sonnet*".into(), // 大小写归一后重复 → 去重
                "   ".into(),            // 纯空白 → 丢弃
            ]),
        )
        .unwrap();
        assert_eq!(pool_models(&updated), vec!["claude-sonnet*", "gpt-5"]);

        assert!(pool_matches_model(&updated, Some("claude-sonnet-4-5")));
        assert!(pool_matches_model(&updated, Some("CLAUDE-SONNET-4-5")));
        assert!(pool_matches_model(&updated, Some("gpt-5")));
        assert!(!pool_matches_model(&updated, Some("gpt-5-codex"))); // 无通配=精确
        assert!(!pool_matches_model(&updated, Some("claude-haiku")));
        // 不带模型的请求（模型列表等只读端点）所有分组都承接
        assert!(pool_matches_model(&updated, None));
        assert!(pool_matches_model(&updated, Some("  ")));
    }

    #[test]
    fn empty_model_list_matches_everything() {
        let db = Database::memory().unwrap();
        let pool = create_route_pool(&db, "claude", "M").unwrap();
        assert!(pool_models(&pool).is_empty());
        assert!(pool_matches_model(&pool, Some("claude-haiku")));
        assert!(pool_matches_model(&pool, None));

        // 显式清空 = 回到承接所有模型
        let updated = update_route_pool(
            &db,
            "claude",
            &pool.id,
            None,
            None,
            None,
            Some(&["sonnet".into()]),
        )
        .unwrap();
        assert!(!pool_matches_model(&updated, Some("haiku")));
        let cleared =
            update_route_pool(&db, "claude", &pool.id, None, None, None, Some(&[])).unwrap();
        assert!(pool_matches_model(&cleared, Some("haiku")));
    }

    #[test]
    fn glob_match_semantics() {
        assert!(glob_match("*", "anything"));
        assert!(glob_match("sonnet", "sonnet"));
        assert!(!glob_match("sonnet", "claude-sonnet"));
        assert!(glob_match("sonnet*", "sonnet-4-5"));
        assert!(glob_match("*sonnet*", "claude-sonnet-4-5"));
        assert!(glob_match("claude-*-4-5", "claude-sonnet-4-5"));
        assert!(!glob_match("claude-*-4-5", "claude-sonnet-4-6"));
        assert!(glob_match("gpt-*-codex", "gpt-5-codex"));
        assert!(!glob_match("gpt-*-codex", "gpt-5"));
        assert!(glob_match("a**b", "axb")); // 连续通配
        assert!(!glob_match("abc", "abcd"));
    }
}
