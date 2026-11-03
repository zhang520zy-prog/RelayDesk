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

const POOL_STRATEGIES: &[&str] = &[
    "order", "usage", "sticky", "rotate", "weight", "fast", "smart",
];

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
    provider
        .settings_config
        .get("poolStrategy")
        .and_then(|v| v.as_str())
        .unwrap_or("order")
        .to_string()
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
        )
        .is_err());
        assert!(
            update_route_pool(&db, "claude", &pool_a.id, None, Some(&["g1".into()]), None,)
                .is_err()
        );
        assert!(update_route_pool(&db, "claude", &pool_a.id, None, None, Some("bogus"),).is_err());
        // 非分组 id 不能走分组更新/删除
        db.save_provider("claude", &lane("plain")).unwrap();
        assert!(update_route_pool(&db, "claude", "plain", None, None, None).is_err());
        assert!(delete_route_pool(&db, "claude", "plain").is_err());
    }
}
