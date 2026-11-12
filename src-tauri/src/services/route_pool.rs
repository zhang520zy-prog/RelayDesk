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

/// §3.1 T0 分组成员：线路 id + 可选指定模型/推理强度。
/// `poolMembers` 旧格式 `["id"]` 读取时视为 `model`/`effort` 均为 None
/// （沿用客户端请求的模型与推理强度）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PoolMember {
    pub lane: String,
    pub model: Option<String>,
    pub effort: Option<String>,
}

/// 成员的运行时载体：expand_pool 把它打进成员 provider 克隆的
/// settings_config 该键下（仅内存，不写库）——排序口径与转发改写共用。
pub const ROUTE_MEMBER_KEY: &str = "routeMember";

#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RoutePoolMemberView {
    pub id: String,
    pub name: String,
    /// 成员指定模型（None=沿用客户端请求模型）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// 成员指定推理强度（None=沿用客户端请求值）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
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
    /// §3.3 规则列表（按声明顺序评估）
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rules: Vec<crate::proxy::route_rules::RouteRule>,
    /// §3.5 自动成组标记（rd/auto/<model> 自动生成、用户未改过）
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub auto: bool,
    pub in_queue: bool,
}

fn new_pool_id(app_type: &str) -> String {
    let suffix = uuid::Uuid::new_v4().simple().to_string();
    format!("{POOL_ID_PREFIX}{app_type}-{}", &suffix[..8])
}

/// 分组 settings_config 结构：{"poolMembers":[provider_id...], "poolStrategy":"order"}
/// 成员可以是字符串（旧格式/未指定模型）或 {"lane","model"?,"effort"?}（§3.1 T0）。
pub fn pool_members(provider: &Provider) -> Vec<PoolMember> {
    provider
        .settings_config
        .get("poolMembers")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| {
                    // 旧格式：裸字符串 = 仅线路
                    if let Some(id) = v.as_str() {
                        return Some(PoolMember {
                            lane: id.to_string(),
                            ..Default::default()
                        });
                    }
                    let lane = v.get("lane")?.as_str()?.trim().to_string();
                    if lane.is_empty() {
                        return None;
                    }
                    Some(PoolMember {
                        lane,
                        model: v
                            .get("model")
                            .and_then(|m| m.as_str())
                            .map(|s| s.trim().to_string())
                            .filter(|s| !s.is_empty()),
                        effort: v
                            .get("effort")
                            .and_then(|m| m.as_str())
                            .map(|s| s.trim().to_lowercase())
                            .filter(|s| !s.is_empty()),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// 成员线路 id 列表（按声明顺序）。
pub fn pool_member_ids(provider: &Provider) -> Vec<String> {
    pool_members(provider).into_iter().map(|m| m.lane).collect()
}

/// 成员 provider 克隆上打的运行时成员指定模型（转发时改写的目标模型）。
/// None = 该候选是普通线路或成员未指定模型。
pub fn member_model_override(provider: &Provider) -> Option<String> {
    provider
        .settings_config
        .get(ROUTE_MEMBER_KEY)
        .and_then(|v| v.get("model"))
        .and_then(|m| m.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// 成员 provider 克隆上的运行时成员指定推理强度。
pub fn member_effort_override(provider: &Provider) -> Option<String> {
    provider
        .settings_config
        .get(ROUTE_MEMBER_KEY)
        .and_then(|v| v.get("effort"))
        .and_then(|m| m.as_str())
        .map(|s| s.trim().to_lowercase())
        .filter(|s| !s.is_empty())
}

/// 把成员的 model/effort 指定打进 provider 克隆（expand_pool 调用）。
/// 成员两项皆空时清除残留戳（provider 克隆应干净，防御性）。
pub fn stamp_member_override(member: &mut Provider, spec: &PoolMember) {
    if spec.model.is_none() && spec.effort.is_none() {
        member
            .settings_config
            .as_object_mut()
            .map(|o| o.remove(ROUTE_MEMBER_KEY));
        return;
    }
    let mut stamp = serde_json::Map::new();
    if let Some(m) = &spec.model {
        stamp.insert("model".to_string(), json!(m));
    }
    if let Some(e) = &spec.effort {
        stamp.insert("effort".to_string(), json!(e));
    }
    member.settings_config[ROUTE_MEMBER_KEY] = serde_json::Value::Object(stamp);
}

// ---- 推理强度就近映射（magpie catalog.NearestEffort/fitEffort 的移植）----

/// 档位由弱到强的标准序（对齐 magpie EffortRank）。
const EFFORT_RANK: &[&str] = &[
    "none", "minimal", "low", "medium", "high", "xhigh", "max", "ultra",
];
/// 厂商自有叫法 → 标准档（对齐 magpie EffortAliases）。
fn effort_alias(name: &str) -> Option<&'static str> {
    match name {
        "light" => Some("low"),
        "extra_high" => Some("xhigh"),
        _ => None,
    }
}

/// 档位序（规则引擎做 ≥/≤ 比较共用此序）。
pub(crate) fn effort_rank(name: &str) -> Option<usize> {
    let name = name.trim().to_lowercase();
    let canonical = effort_alias(&name).unwrap_or(name.as_str());
    EFFORT_RANK.iter().position(|r| *r == canonical)
}

/// 把期望档位拟合到模型自身声明的最近档（并列取更高档）。
/// levels 为空（模型未声明档位）或期望档位无法识别 → 原样返回 want。
/// magpie fitEffort 的 ultra→max 语义同样在此处理。
pub fn nearest_effort(want: &str, levels: &[String]) -> String {
    let want = want.trim().to_lowercase();
    if want.is_empty() {
        return want;
    }
    // ultra 不是任何 API 的档位：按 max 拟合
    let want_eff = if want == "ultra" {
        "max"
    } else {
        want.as_str()
    };
    let levels_eff: Vec<&str> = levels
        .iter()
        .map(|l| l.as_str())
        .filter(|l| *l != "ultra")
        .collect();
    let Some(at) = effort_rank(want_eff) else {
        return want;
    };
    if levels_eff.is_empty() {
        return want.to_string();
    }
    if levels_eff.contains(&want_eff) {
        return want_eff.to_string();
    }
    let mut best = want_eff.to_string();
    let mut dist = EFFORT_RANK.len();
    for level in &levels_eff {
        let Some(i) = effort_rank(level) else {
            continue;
        };
        if *level == "none" {
            continue;
        }
        let d = i.abs_diff(at);
        if d < dist || (d == dist && i > at) {
            best = level.to_string();
            dist = d;
        }
    }
    best
}

/// §3.3 T2：分组规则列表（settings_config.poolRules，按声明顺序评估）。
/// 条目 = RouteRule（use_lane/use_model + 条件 AND）。
pub fn pool_rules(provider: &Provider) -> Vec<crate::proxy::route_rules::RouteRule> {
    provider
        .settings_config
        .get("poolRules")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| {
                    serde_json::from_value::<crate::proxy::route_rules::RouteRule>(v.clone()).ok()
                })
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
    let meta = ProviderMeta {
        provider_type: Some(POOL_PROVIDER_TYPE.to_string()),
        ..Default::default()
    };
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

/// 校验并清洗成员列表：线路必须存在、属于同一应用端、不是分组；
/// 按 lane 保持传入顺序去重；model/effort 去空白、effort 归一小写、空串归 None。
fn sanitize_members(
    db: &Database,
    app_type: &str,
    members: &[PoolMember],
) -> Result<Vec<PoolMember>, AppError> {
    let all = db.get_all_providers(app_type)?;
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::with_capacity(members.len());
    for member in members {
        let lane = member.lane.trim();
        if lane.is_empty() {
            continue;
        }
        let Some(lane_provider) = all.get(lane) else {
            return Err(AppError::Message(format!("成员线路不存在: {lane}")));
        };
        if lane_provider.is_route_pool() {
            return Err(AppError::Message("分组不能嵌套分组".to_string()));
        }
        if seen.insert(lane.to_string()) {
            out.push(PoolMember {
                lane: lane.to_string(),
                model: member
                    .model
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string),
                effort: member
                    .effort
                    .as_deref()
                    .map(|s| s.trim().to_lowercase())
                    .filter(|s| !s.is_empty()),
            });
        }
    }
    Ok(out)
}

/// 成员序列化：model/effort 皆空→裸字符串（旧格式）；任一指定→对象。
pub(crate) fn member_to_json(member: &PoolMember) -> serde_json::Value {
    if member.model.is_none() && member.effort.is_none() {
        return json!(member.lane);
    }
    let mut obj = serde_json::Map::new();
    obj.insert("lane".to_string(), json!(member.lane));
    if let Some(m) = &member.model {
        obj.insert("model".to_string(), json!(m));
    }
    if let Some(e) = &member.effort {
        obj.insert("effort".to_string(), json!(e));
    }
    serde_json::Value::Object(obj)
}

/// 规则写前消毒：use_lane 非空且至少设一个条件才保留（§3.3 空规则
/// 不命中任何东西，落盘只会变成噪音）；use_model 存小写。
pub fn sanitize_rules(
    rules: &[crate::proxy::route_rules::RouteRule],
) -> Vec<crate::proxy::route_rules::RouteRule> {
    rules
        .iter()
        .filter(|r| !r.use_lane.trim().is_empty())
        .filter(|r| {
            r.compact
                || r.images
                || r.effort.is_some()
                || r.effort_max.is_some()
                || r.tokens.is_some()
                || r.intent.as_deref().is_some_and(|i| !i.trim().is_empty())
        })
        .cloned()
        .map(|mut r| {
            r.use_lane = r.use_lane.trim().to_string();
            r.intent = r
                .intent
                .map(|i| i.trim().to_string())
                .filter(|i| !i.is_empty());
            r.use_model = r
                .use_model
                .map(|m| m.trim().to_string())
                .filter(|m| !m.is_empty());
            r.effort = r
                .effort
                .map(|e| e.trim().to_lowercase())
                .filter(|e| !e.is_empty());
            r.effort_max = r
                .effort_max
                .map(|e| e.trim().to_lowercase())
                .filter(|e| !e.is_empty());
            r
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
pub fn update_route_pool(
    db: &Database,
    app_type: &str,
    pool_id: &str,
    name: Option<&str>,
    members: Option<&[PoolMember]>,
    strategy: Option<&str>,
    models: Option<&[String]>,
    rules: Option<&[crate::proxy::route_rules::RouteRule]>,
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
    if let Some(members) = members {
        let clean = sanitize_members(db, app_type, members)?;
        pool.settings_config["poolMembers"] =
            json!(clean.iter().map(member_to_json).collect::<Vec<_>>());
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
    if let Some(rules) = rules {
        pool.settings_config["poolRules"] = json!(sanitize_rules(rules));
    }
    // §3.5 T3：用户改过就变成普通组——update_route_pool 是用户编辑
    // 路径，清掉自动标记
    crate::services::route_templates::clear_auto_flag(&mut pool.settings_config);
    db.save_provider(app_type, &pool)?;
    // R2 req7：分组没有"加入队列"概念——启用即按模型匹配生效，
    // 队列只剩真实线路。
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

/// R4：该应用下用户创建的全部分组（Provider 行，供意图条件收集）。
pub fn pools_of(db: &Database, app_type: &str) -> Vec<Provider> {
    db.get_all_providers(app_type)
        .map(|all| all.into_values().filter(|p| p.is_route_pool()).collect())
        .unwrap_or_default()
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
            members: pool_members(p)
                .into_iter()
                .filter_map(|m| {
                    all.get(&m.lane).map(|lane| RoutePoolMemberView {
                        id: lane.id.clone(),
                        name: lane.name.clone(),
                        model: m.model,
                        effort: m.effort,
                    })
                })
                .collect(),
            rules: pool_rules(p),
            auto: p
                .settings_config
                .get(crate::services::route_templates::POOL_AUTO_KEY)
                .is_some(),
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

    fn pm(id: &str) -> PoolMember {
        PoolMember {
            lane: id.to_string(),
            ..Default::default()
        }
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
            Some(&[pm("a"), pm("b"), pm("a")]), // 重复成员去重
            Some("rotate"),
            None,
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
            Some(&[pm(&pool_b.id)]),
            None,
            None,
            None,
        )
        .is_err());
        assert!(update_route_pool(
            &db,
            "claude",
            &pool_a.id,
            None,
            Some(&[pm("g1")]),
            None,
            None,
            None,
        )
        .is_err());
        assert!(update_route_pool(
            &db,
            "claude",
            &pool_a.id,
            None,
            None,
            Some("bogus"),
            None,
            None,
        )
        .is_err());
        // 非分组 id 不能走分组更新/删除
        db.save_provider("claude", &lane("plain")).unwrap();
        assert!(update_route_pool(&db, "claude", "plain", None, None, None, None, None).is_err());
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
            None,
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
            None,
        )
        .unwrap();
        assert!(!pool_matches_model(&updated, Some("haiku")));
        let cleared =
            update_route_pool(&db, "claude", &pool.id, None, None, None, Some(&[]), None).unwrap();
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

    // ---- §3.1 T0：成员 {lane, model?, effort?} ----

    /// 旧格式裸字符串读为 model/effort 皆 None；对象格式读全字段；
    /// 混排数组两种都认（读路径的兼容语义）。
    #[test]
    fn pool_members_parse_mixed_forms() {
        let mut p = lane("x");
        p.settings_config = json!({
            "poolMembers": [
                "lane-a",
                {"lane": "lane-b", "model": "gpt-6.1-sol", "effort": "XHigh"},
                {"lane": "lane-c", "effort": "low"},
                {"lane": "  "},
                {"model": "no-lane"},
                42
            ]
        });
        let members = pool_members(&p);
        assert_eq!(members.len(), 3);
        assert_eq!(members[0], pm("lane-a"));
        assert_eq!(
            members[1],
            PoolMember {
                lane: "lane-b".into(),
                model: Some("gpt-6.1-sol".into()),
                effort: Some("xhigh".into()), // 归一小写
            }
        );
        assert_eq!(
            members[2],
            PoolMember {
                lane: "lane-c".into(),
                model: None,
                effort: Some("low".into()),
            }
        );
    }

    /// 写入格式：未指定 model/effort 的成员存裸字符串（旧格式，
    /// 数据迁移最小化）；指定了任意一项存对象；读取能完整还原。
    #[test]
    fn member_model_effort_roundtrip() {
        let db = Database::memory().unwrap();
        db.save_provider("claude", &lane("a")).unwrap();
        db.save_provider("claude", &lane("b")).unwrap();
        let pool = create_route_pool(&db, "claude", "P").unwrap();

        let updated = update_route_pool(
            &db,
            "claude",
            &pool.id,
            None,
            Some(&[
                pm("a"),
                PoolMember {
                    lane: "b".into(),
                    model: Some(" claude-sonnet-4-5 ".into()),
                    effort: Some(" HIGH ".into()),
                },
            ]),
            None,
            None,
            None,
        )
        .unwrap();
        let stored = &updated.settings_config["poolMembers"];
        assert_eq!(stored[0], json!("a"), "未指定成员应保持旧格式");
        assert_eq!(
            stored[1],
            json!({"lane": "b", "model": "claude-sonnet-4-5", "effort": "high"}),
            "指定成员存对象，model trim、effort 小写"
        );
        let members = pool_members(&updated);
        assert_eq!(members[1].model.as_deref(), Some("claude-sonnet-4-5"));
        assert_eq!(members[1].effort.as_deref(), Some("high"));
    }

    /// 成员戳：model/effort 打进克隆的 settings_config[routeMember]，
    /// 空 spec 清除残留。
    #[test]
    fn member_override_stamp_roundtrip() {
        let mut member = lane("m");
        stamp_member_override(
            &mut member,
            &PoolMember {
                lane: "m".into(),
                model: Some("gpt-6.1-sol".into()),
                effort: Some("xhigh".into()),
            },
        );
        assert_eq!(
            member_model_override(&member).as_deref(),
            Some("gpt-6.1-sol")
        );
        assert_eq!(member_effort_override(&member).as_deref(), Some("xhigh"));

        stamp_member_override(&mut member, &pm("m"));
        assert_eq!(member_model_override(&member), None);
        assert_eq!(member_effort_override(&member), None);
    }

    /// 档位就近映射（magpie fitEffort/NearestEffort 语义）：
    /// 已知档直接命中、档位表外值取最近档（并列取高）、ultra→max、
    /// 未知 want 原样返回、空表原样透传。
    #[test]
    fn nearest_effort_fits_model_levels() {
        let lv = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        // 精确命中
        assert_eq!(nearest_effort("high", &lv(&["low", "high"])), "high");
        // 最近档：xhigh 对 [low, high] → high
        assert_eq!(nearest_effort("xhigh", &lv(&["low", "high"])), "high");
        // 并列取高：medium 对 [low, high]（等距 1）→ high
        assert_eq!(nearest_effort("medium", &lv(&["low", "high"])), "high");
        // ultra → max 拟合：对 [low, max] → max
        assert_eq!(nearest_effort("ultra", &lv(&["low", "max"])), "max");
        // levels 里出现 ultra 也不会被选中（ultra 非法 API 档）
        assert_eq!(nearest_effort("ultra", &lv(&["low", "ultra"])), "low");
        // 模型只认 high|max（glm-5.2 形态）：low → high
        assert_eq!(nearest_effort("low", &lv(&["high", "max"])), "high");
        // 未知 want 原样返回（magpie: 无法识别的档按原值发）
        assert_eq!(nearest_effort("custom", &lv(&["low"])), "custom");
        // 空档位表原样透传
        assert_eq!(nearest_effort("xhigh", &[]), "xhigh");
        // 厂商别称：extra_high = xhigh
        assert_eq!(
            nearest_effort("extra_high", &lv(&["low", "xhigh"])),
            "xhigh"
        );
        // none 档不参与拟合
        assert_eq!(nearest_effort("low", &lv(&["none", "high"])), "high");
    }
}
