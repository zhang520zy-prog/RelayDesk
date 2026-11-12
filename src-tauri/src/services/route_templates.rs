//! §3.5 T3 一键模板与自动成组（对齐 magpie `provider/grouptemplate.go`
//! 的模板装配思路，数据源换成线路模型目录）：
//!
//! - 模板不写死模型名：按每条线路实际提供的模型 + T1 强弱分类装配；
//! - 强模型成员取"该模型最便宜的那条线路"（同一模型多条线路都有时
//!   选有效价最低者）；组内成员 {lane, model}（§3.1 T0 形态）；
//! - 自动成组 rd/auto/<model>：≥2 条队列线路提供同一模型即建/同步，
//!   用户改过的组（poolAuto 标记被 update_route_pool 清除）不再动它。

use serde_json::json;
use std::collections::{BTreeMap, HashMap};

use crate::database::Database;
use crate::error::AppError;
use crate::provider::Provider;
use crate::proxy::route_rules::RouteRule;
use crate::relay::RelayGroupModels;
use crate::services::model_strength::{classify, rate_relay_model, RatedModel};
use crate::services::route_pool::{self, PoolMember};

/// 一条线路的模型目录视图（强弱分类的输入单元）。
#[derive(Debug, Clone)]
pub struct LaneCatalog {
    pub lane_id: String,
    pub lane_name: String,
    /// 队列序（自动组成员按队列顺序）
    pub queue_pos: usize,
    pub models: Vec<RatedModel>,
}

/// 一张模板卡片（§3.7.3）：预览 + 成员 + 规则 + 置灰原因。
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TemplateSpec {
    /// "smart" | "thrifty" | "steady"
    pub kind: &'static str,
    /// 生成分组名（rd/<name> 直接可用）
    pub name: String,
    /// 卡片预览，如 "gpt-6.1-sol → gpt-5.6-luna"
    pub preview: String,
    /// 规则摘要（界面展示用）
    pub rules_summary: String,
    /// 成员视图（lane/model/effort——卡片展示 + 前端回传均可用）
    pub members: Vec<serde_json::Value>,
    /// 成员内部形态（apply 用；不序列化）
    #[serde(skip)]
    pub member_specs: Vec<PoolMember>,
    pub rules: Vec<RouteRule>,
    /// 置灰原因（None=可添加）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disabled: Option<String>,
}

fn member_views(specs: &[PoolMember], catalogs: &[LaneCatalog]) -> Vec<serde_json::Value> {
    specs
        .iter()
        .map(|m| {
            let lane_name = catalogs
                .iter()
                .find(|l| l.lane_id == m.lane)
                .map(|l| l.lane_name.clone())
                .unwrap_or_else(|| m.lane.clone());
            json!({
                "lane": m.lane,
                "laneName": lane_name,
                "model": m.model,
                "effort": m.effort,
            })
        })
        .collect()
}

const NAME_SMART: &str = "难题给强模型";
const NAME_THRIFTY: &str = "便宜优先";
const NAME_STEADY: &str = "永不卡住";

// ============================================================================
// 线路模型目录采集
// ============================================================================

/// 线路 id → 中转站分组名（`universal-{app}-relay-{group}`，含 -kN 多 key 尾缀）。
pub(crate) fn relay_group_of(app_type: &str, lane_id: &str) -> Option<String> {
    let prefix = format!("universal-{app_type}-relay-");
    let rest = lane_id.strip_prefix(&prefix)?;
    // 多 key 派生线路 -kN：同一分组的另一把 key
    let base = rest
        .rsplit_once("-k")
        .filter(|(_, tail)| tail.chars().all(|c| c.is_ascii_digit()) && !tail.is_empty())
        .map(|(b, _)| b)
        .unwrap_or(rest);
    if base.is_empty() {
        return None;
    }
    Some(base.to_string())
}

/// modelCatalog 条目 → RatedModel（无价，能力标签由条目字段推导）。
fn catalog_entry_rated(entry: &serde_json::Value) -> Option<RatedModel> {
    let id = entry.get("model").and_then(|v| v.as_str())?.trim();
    if id.is_empty() {
        return None;
    }
    let mut tags: Vec<String> = entry
        .get("tags")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|t| t.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    // 图像能力：supportsImage/vision/modalities 字段任一声明
    let vision_declared = entry
        .get("supportsImage")
        .or_else(|| entry.get("vision"))
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
        || entry
            .get("modalities")
            .and_then(|v| v.as_array())
            .is_some_and(|arr| {
                arr.iter()
                    .any(|m| m.as_str().is_some_and(|s| s.eq_ignore_ascii_case("image")))
            });
    if vision_declared && !tags.iter().any(|t| t.eq_ignore_ascii_case("vision")) {
        tags.push("vision".to_string());
    }
    // 推理能力：reasoningLevels 非空
    let reasoning = entry
        .get("reasoningLevels")
        .and_then(|v| v.as_array())
        .is_some_and(|arr| !arr.is_empty());
    if reasoning && !tags.iter().any(|t| t.eq_ignore_ascii_case("reasoning")) {
        tags.push("reasoning".to_string());
    }
    Some(RatedModel {
        id: id.to_string(),
        eff_out: None,
        tags,
        released: None,
    })
}

/// 采集队列线路的模型目录（按队列顺序）：
/// - 中转站线路 → 其分组的 RelayModelInfo（倍率/标签齐）；
/// - 其他线路 → settings_config.modelCatalog.models 条目（无价走名字兜底）。
pub fn collect_lane_catalogs(
    db: &Database,
    app_type: &str,
    relay_groups: &[RelayGroupModels],
) -> Result<Vec<LaneCatalog>, AppError> {
    let all = db.get_all_providers(app_type)?;
    let queue = db.get_failover_queue(app_type)?;
    let group_models: HashMap<&str, &RelayGroupModels> =
        relay_groups.iter().map(|g| (g.group.as_str(), g)).collect();
    let mut out = Vec::new();
    for (pos, item) in queue.iter().enumerate() {
        let Some(lane) = all.get(&item.provider_id) else {
            continue;
        };
        if lane.is_route_pool() {
            continue;
        }
        let mut models: Vec<RatedModel> = Vec::new();
        if let Some(group) = relay_group_of(app_type, &lane.id) {
            if let Some(gm) = group_models.get(group.as_str()) {
                models = gm.models.iter().map(rate_relay_model).collect();
            }
        }
        if models.is_empty() {
            if let Some(entries) = lane
                .settings_config
                .get("modelCatalog")
                .and_then(|c| c.get("models"))
                .and_then(|m| m.as_array())
            {
                models = entries.iter().filter_map(catalog_entry_rated).collect();
            }
        }
        out.push(LaneCatalog {
            lane_id: lane.id.clone(),
            lane_name: lane.name.clone(),
            queue_pos: pos,
            models,
        });
    }
    Ok(out)
}

// ============================================================================
// 模板装配
// ============================================================================

/// (lane, model) 对：每模型的每线路副本各自一行（同一模型不同线路
/// 有效价可不同——倍率含分组倍率）。
struct Offer<'a> {
    lane: &'a LaneCatalog,
    model: &'a RatedModel,
}

/// 每模型的代表有效价（多条线路提供同一模型时取最低——强弱判断看
/// 最便宜的获取渠道；成员选线时同口径选便宜线路）。
fn model_index<'a>(catalogs: &'a [LaneCatalog]) -> Vec<(String, Option<f64>, Vec<Offer<'a>>)> {
    let mut by_model: BTreeMap<String, Vec<Offer<'a>>> = BTreeMap::new();
    for lane in catalogs {
        for m in &lane.models {
            if !crate::services::model_strength::is_chat_model(&m.id) {
                continue;
            }
            by_model
                .entry(m.id.clone())
                .or_default()
                .push(Offer { lane, model: m });
        }
    }
    by_model
        .into_iter()
        .map(|(id, offers)| {
            // 模型代表价 = 各线路副本里最低的有效价（最便宜获取渠道）
            let eff = offers
                .iter()
                .filter_map(|o| o.model.eff_out)
                .min_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            (id, eff, offers)
        })
        .collect()
}

/// 选"提供该模型的最便宜线路"（无价的按队列序）。
fn cheapest_lane<'o, 'a>(offers: &'o [Offer<'a>]) -> &'o LaneCatalog {
    offers
        .iter()
        .min_by(|a, b| {
            a.model
                .eff_out
                .unwrap_or(f64::INFINITY)
                .partial_cmp(&b.model.eff_out.unwrap_or(f64::INFINITY))
                .unwrap_or(std::cmp::Ordering::Equal)
                .then(a.lane.queue_pos.cmp(&b.lane.queue_pos))
        })
        .map(|o| o.lane)
        .expect("offers non-empty")
}

/// §3.5 三张模板卡片的装配（输入为队列线路目录；不可装配时给置灰原因）。
pub fn build_templates(catalogs: &[LaneCatalog]) -> Vec<TemplateSpec> {
    // 全目录强弱分类（模型代表价 = 最便宜渠道）
    let index = model_index(catalogs);
    let rated_models: Vec<RatedModel> = index
        .iter()
        .map(|(id, eff, offers)| {
            // 能力标签取任一声明了该标签的副本（分组间能力声明可能不齐）
            let mut tags: Vec<String> = Vec::new();
            for o in offers {
                for t in &o.model.tags {
                    if !tags.contains(t) {
                        tags.push(t.clone());
                    }
                }
            }
            RatedModel {
                id: id.clone(),
                eff_out: *eff,
                tags,
                released: offers.iter().filter_map(|o| o.model.released).max(),
            }
        })
        .collect();
    let strength = classify(rated_models.clone());
    let lane_of_model = |model: &str| -> Option<&LaneCatalog> {
        index
            .iter()
            .find(|(id, _, _)| id == model)
            .map(|(_, _, offers)| cheapest_lane(offers))
    };
    let model_tags = |model: &str| -> Vec<String> {
        rated_models
            .iter()
            .find(|m| m.id == model)
            .map(|m| m.tags.clone())
            .unwrap_or_default()
    };

    let mut specs = Vec::new();

    // ---- 难题给强模型（smart-split，M1 无意图版）----
    {
        let mut spec = TemplateSpec {
            kind: "smart",
            name: NAME_SMART.to_string(),
            preview: String::new(),
            rules_summary: "压缩、低推理强度用便宜模型，其余用强模型".to_string(),
            members: Vec::new(),
            member_specs: Vec::new(),
            rules: Vec::new(),
            disabled: None,
        };
        match (strength.strong.first(), strength.cheap.first()) {
            (Some(s), Some(c)) => {
                let (sl, cl) = (lane_of_model(s), lane_of_model(c));
                if let (Some(sl), Some(cl)) = (sl, cl) {
                    spec.preview = format!("{s} → {c}");
                    spec.member_specs = vec![
                        PoolMember {
                            lane: sl.lane_id.clone(),
                            model: Some(s.clone()),
                            ..Default::default()
                        },
                        PoolMember {
                            lane: cl.lane_id.clone(),
                            model: Some(c.clone()),
                            ..Default::default()
                        },
                    ];
                    spec.rules = vec![
                        RouteRule {
                            use_lane: cl.lane_id.clone(),
                            use_model: Some(c.clone()),
                            compact: true,
                            ..Default::default()
                        },
                        RouteRule {
                            use_lane: cl.lane_id.clone(),
                            use_model: Some(c.clone()),
                            effort_max: Some("medium".to_string()),
                            ..Default::default()
                        },
                    ];
                    // 带图且只有强模型能看图 → 强模型（§3.5 M1）
                    let strong_sees = model_tags(s)
                        .iter()
                        .any(|t| t.eq_ignore_ascii_case("vision"));
                    let cheap_sees = model_tags(c)
                        .iter()
                        .any(|t| t.eq_ignore_ascii_case("vision"));
                    if strong_sees && !cheap_sees {
                        spec.rules.push(RouteRule {
                            use_lane: sl.lane_id.clone(),
                            use_model: Some(s.clone()),
                            images: true,
                            ..Default::default()
                        });
                    }
                    spec.members = member_views(&spec.member_specs, catalogs);
                }
            }
            (Some(s), None) => {
                spec.disabled = Some(format!("没有比 {s} 便宜的模型可用来处理简单任务"));
            }
            (None, _) => {
                spec.disabled = Some("没有可用的对话模型".to_string());
            }
        }
        specs.push(spec);
    }

    // ---- 便宜优先（thrifty）----
    {
        let mut spec = TemplateSpec {
            kind: "thrifty",
            name: NAME_THRIFTY.to_string(),
            preview: String::new(),
            rules_summary: "推理强度 high 及以上直接用强模型，其余按顺序".to_string(),
            members: Vec::new(),
            member_specs: Vec::new(),
            rules: Vec::new(),
            disabled: None,
        };
        match (strength.cheap.first(), strength.strong.first()) {
            (Some(c), Some(s)) => {
                // 第二便宜成员：另一条线路的便宜模型（同模型另线或下一个便宜模型）
                let c1 = lane_of_model(c);
                let mut c2: Option<(&LaneCatalog, &String)> = None;
                for cand in &strength.cheap {
                    if let Some(l) = lane_of_model(cand) {
                        if Some(l.lane_id.as_str()) != c1.map(|x| x.lane_id.as_str()) {
                            c2 = Some((l, cand));
                            break;
                        }
                    }
                }
                if let (Some(cl), Some(sl)) = (c1, lane_of_model(s)) {
                    let mut preview = vec![c.clone()];
                    spec.member_specs = vec![PoolMember {
                        lane: cl.lane_id.clone(),
                        model: Some(c.clone()),
                        ..Default::default()
                    }];
                    if let Some((l2, m2)) = c2 {
                        spec.member_specs.push(PoolMember {
                            lane: l2.lane_id.clone(),
                            model: Some(m2.clone()),
                            ..Default::default()
                        });
                        preview.push(m2.clone());
                    }
                    spec.member_specs.push(PoolMember {
                        lane: sl.lane_id.clone(),
                        model: Some(s.clone()),
                        ..Default::default()
                    });
                    preview.push(s.clone());
                    spec.preview = preview.join(" → ");
                    spec.members = member_views(&spec.member_specs, catalogs);
                    spec.rules = vec![RouteRule {
                        use_lane: sl.lane_id.clone(),
                        use_model: Some(s.clone()),
                        effort: Some("high".to_string()),
                        ..Default::default()
                    }];
                }
            }
            (None, Some(s)) => {
                spec.disabled = Some(format!("没有比 {s} 便宜的模型可用来处理简单任务"));
            }
            _ => {
                spec.disabled = Some("没有可用的对话模型".to_string());
            }
        }
        specs.push(spec);
    }

    // ---- 永不卡住（steady）：每线路最强模型，≤3 条 ----
    {
        let mut spec = TemplateSpec {
            kind: "steady",
            name: NAME_STEADY.to_string(),
            preview: String::new(),
            rules_summary: "无规则：按顺序故障转移".to_string(),
            members: Vec::new(),
            member_specs: Vec::new(),
            rules: Vec::new(),
            disabled: None,
        };
        let usable: Vec<&LaneCatalog> = catalogs
            .iter()
            .filter(|l| !l.models.is_empty())
            .take(3)
            .collect();
        if usable.len() < 2 {
            spec.disabled = Some(format!("需要两条以上线路：目前只有 {} 条", usable.len()));
        } else {
            let mut names = Vec::new();
            for lane in usable {
                let st = classify(lane.models.clone());
                if let Some(top) = st.strong.first() {
                    spec.member_specs.push(PoolMember {
                        lane: lane.lane_id.clone(),
                        model: Some(top.clone()),
                        ..Default::default()
                    });
                    names.push(format!("{}·{}", lane.lane_name, top));
                }
            }
            spec.preview = names.join(" → ");
            spec.members = member_views(&spec.member_specs, catalogs);
        }
        specs.push(spec);
    }

    specs
}

// ============================================================================
// 自动成组 rd/auto/<model>
// ============================================================================

/// 自动组标记键：settings_config.poolAuto = 成组模型 id。
pub const POOL_AUTO_KEY: &str = "poolAuto";
pub const AUTO_NAME_PREFIX: &str = "auto/";

/// 计算应有的自动组：同一模型由 ≥2 条队列线路提供 → (model, lanes按队列序)。
/// 模型名以各线路目录里的原样为准（大小写以首个提供者为准）。
pub fn auto_group_models(catalogs: &[LaneCatalog]) -> Vec<(String, Vec<String>)> {
    let mut by_model: BTreeMap<String, Vec<&LaneCatalog>> = BTreeMap::new();
    let mut canon: HashMap<String, String> = HashMap::new();
    for lane in catalogs {
        for m in &lane.models {
            if !crate::services::model_strength::is_chat_model(&m.id) {
                continue;
            }
            let key = m.id.to_lowercase();
            canon.entry(key.clone()).or_insert_with(|| m.id.clone());
            let entry = by_model.entry(key).or_default();
            if !entry.iter().any(|l| l.lane_id == lane.lane_id) {
                entry.push(lane);
            }
        }
    }
    by_model
        .into_iter()
        .filter(|(_, lanes)| lanes.len() >= 2)
        .map(|(key, mut lanes)| {
            lanes.sort_by_key(|l| l.queue_pos);
            (
                canon.remove(&key).unwrap_or(key),
                lanes.into_iter().map(|l| l.lane_id.clone()).collect(),
            )
        })
        .collect()
}

/// (created, updated, removed) 分组名列表
pub type ReconcileOut = (Vec<String>, Vec<String>, Vec<String>);

/// 同步自动组：建/更新仍"自动"的分组；清理成员不足 2 的自动组。
/// 用户改过（poolAuto 被 update_route_pool 清除）的分组不再动它。
/// `catalog_complete=false`（中转站目录拉取失败且队列含中继线路）时
/// 整体跳过：残缺目录不可信，不建不删不改，保留现状。
pub fn reconcile_auto_groups(
    db: &Database,
    app_type: &str,
    catalogs: &[LaneCatalog],
    catalog_complete: bool,
) -> Result<ReconcileOut, AppError> {
    if !catalog_complete {
        return Ok((Vec::new(), Vec::new(), Vec::new()));
    }
    let wanted = auto_group_models(catalogs);
    let all = db.get_all_providers(app_type)?;
    let existing: Vec<&Provider> = all.values().filter(|p| p.is_route_pool()).collect();

    let mut created = Vec::new();
    let mut updated = Vec::new();
    let mut removed = Vec::new();

    for (model, lanes) in &wanted {
        let name = format!("{AUTO_NAME_PREFIX}{model}");
        let members: Vec<PoolMember> = lanes
            .iter()
            .map(|lane| PoolMember {
                lane: lane.clone(),
                model: Some(model.clone()),
                ..Default::default()
            })
            .collect();
        if let Some(pool) = existing.iter().find(|p| p.name == name) {
            let is_auto = is_auto_pool(pool)
                && pool
                    .settings_config
                    .get(POOL_AUTO_KEY)
                    .and_then(|v| v.as_str())
                    .is_some_and(|m| m == model);
            if !is_auto {
                continue; // 用户自建同名组——不动
            }
            let current = route_pool::pool_members(pool);
            if current != members {
                let mut p = (*pool).clone();
                p.settings_config["poolMembers"] = json!(members
                    .iter()
                    .map(route_pool::member_to_json)
                    .collect::<Vec<_>>());
                db.save_provider(app_type, &p)?;
                updated.push(name.clone());
            }
        } else {
            let mut pool = route_pool::create_route_pool(db, app_type, &name)?;
            pool.settings_config[POOL_AUTO_KEY] = json!(model);
            pool.settings_config["poolMembers"] = json!(members
                .iter()
                .map(route_pool::member_to_json)
                .collect::<Vec<_>>());
            db.save_provider(app_type, &pool)?;
            // U1：自动组只服务 rd/auto/<model> 目录注入，不进故障转移队列
            created.push(name.clone());
        }
    }

    // 清理：仍是自动组但模型已不再被 ≥2 线路提供；另外把所有仍在
    // 队列里的自动组移出（U1：自动组只服务 rd/auto/<model> 目录注入，
    // 历史上曾被入队的由 v22 迁移统一清理，这里做防御兜底）。
    let wanted_names: std::collections::HashSet<String> = wanted
        .iter()
        .map(|(m, _)| format!("{AUTO_NAME_PREFIX}{m}"))
        .collect();
    for pool in existing {
        let auto_model = pool
            .settings_config
            .get(POOL_AUTO_KEY)
            .and_then(|v| v.as_str())
            .map(str::to_string);
        if let Some(m) = auto_model {
            if pool.in_failover_queue {
                db.remove_from_failover_queue(app_type, &pool.id)?;
            }
            if !wanted_names.contains(&pool.name) {
                route_pool::delete_route_pool(db, app_type, &pool.id)?;
                removed.push(format!("{AUTO_NAME_PREFIX}{m}"));
            }
        }
    }
    Ok((created, updated, removed))
}

/// 自动组判定：分组且 settings_config.poolAuto 带成组模型标记。
pub fn is_auto_pool(p: &Provider) -> bool {
    p.is_route_pool()
        && p.settings_config
            .get(POOL_AUTO_KEY)
            .and_then(|v| v.as_str())
            .is_some()
}

/// update_route_pool 用户路径清除自动组标记（"用户改过就变成普通组"）。
pub fn clear_auto_flag(settings: &mut serde_json::Value) {
    if let Some(obj) = settings.as_object_mut() {
        obj.remove(POOL_AUTO_KEY);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::relay::RelayModelInfo;

    fn rm(id: &str, ratio: Option<f64>, tags: &[&str]) -> RelayModelInfo {
        RelayModelInfo {
            id: id.to_string(),
            description: None,
            tags: tags.iter().map(|s| s.to_string()).collect(),
            model_ratio: ratio,
            group_ratio: Some(1.0),
            model_price: None,
            quota_type: None,
            completion_ratio: Some(1.0),
        }
    }

    fn grp(name: &str, models: Vec<RelayModelInfo>) -> RelayGroupModels {
        RelayGroupModels {
            group: name.to_string(),
            ratio: Some(1.0),
            models,
        }
    }

    fn rated(id: &str, eff: Option<f64>, tags: &[&str]) -> RatedModel {
        RatedModel {
            id: id.to_string(),
            eff_out: eff,
            tags: tags.iter().map(|s| s.to_string()).collect(),
            released: None,
        }
    }

    fn lane(id: &str) -> Provider {
        Provider::with_id(id.to_string(), format!("Lane {id}"), json!({}), None)
    }

    fn catalog(lane_id: &str, pos: usize, models: Vec<RatedModel>) -> LaneCatalog {
        LaneCatalog {
            lane_id: lane_id.to_string(),
            lane_name: format!("Lane {lane_id}"),
            queue_pos: pos,
            models,
        }
    }

    // ---- 线路 id → 分组名 ----

    #[test]
    fn relay_group_of_strips_k_suffix() {
        assert_eq!(
            relay_group_of("codex", "universal-codex-relay-vip"),
            Some("vip".to_string())
        );
        assert_eq!(
            relay_group_of("codex", "universal-codex-relay-vip-k2"),
            Some("vip".to_string())
        );
        // "-k" 后非纯数字不算多 key 尾缀
        assert_eq!(
            relay_group_of("codex", "universal-codex-relay-vip-kx"),
            Some("vip-kx".to_string())
        );
        assert_eq!(relay_group_of("codex", "other-lane"), None);
        assert_eq!(relay_group_of("claude", "universal-codex-relay-vip"), None);
    }

    // ---- modelCatalog 条目能力标签 ----

    #[test]
    fn catalog_entry_derives_tags() {
        let e =
            json!({"model": "gpt-6-x", "supportsImage": true, "reasoningLevels": ["low","high"]});
        let m = catalog_entry_rated(&e).unwrap();
        assert!(m.tags.iter().any(|t| t == "vision"));
        assert!(m.tags.iter().any(|t| t == "reasoning"));
        assert!(catalog_entry_rated(&json!({"model": ""})).is_none());
        assert!(catalog_entry_rated(&json!({"name": "x"})).is_none());
    }

    // ---- 目录采集 ----

    #[test]
    fn collect_lane_catalogs_queue_order_and_relay_models() {
        let db = Database::memory().unwrap();
        let a = lane("universal-codex-relay-a");
        let mut b = lane("custom-lane");
        b.settings_config = json!({"modelCatalog": {"models": [{"model": "custom-m"}]}});
        // 路由分组在队列里也不算线路
        let pool = route_pool::create_route_pool(&db, "codex", "grp").unwrap();
        db.save_provider("codex", &b).unwrap();
        db.save_provider("codex", &a).unwrap();
        db.add_to_failover_queue("codex", &b.id).unwrap();
        db.add_to_failover_queue("codex", &a.id).unwrap();
        db.add_to_failover_queue("codex", &pool.id).unwrap();

        let groups = vec![grp("a", vec![rm("gpt-6-sol", Some(40.0), &["vision"])])];
        let cats = collect_lane_catalogs(&db, "codex", &groups).unwrap();
        assert_eq!(cats.len(), 2); // pool 被跳过
        assert_eq!(cats[0].lane_id, "custom-lane");
        assert_eq!(cats[0].models[0].id, "custom-m");
        assert_eq!(cats[1].lane_id, "universal-codex-relay-a");
        assert_eq!(cats[1].models[0].id, "gpt-6-sol");
        assert_eq!(cats[1].models[0].eff_out, Some(40.0));
    }

    // ---- 自动成组候选 ----

    #[test]
    fn auto_group_models_needs_two_lanes() {
        let cats = vec![
            catalog(
                "l1",
                0,
                vec![
                    rated("gpt-6-sol", Some(40.0), &[]),
                    rated("solo-model", None, &[]),
                    rated("tts-1", None, &[]), // 非对话
                ],
            ),
            catalog(
                "l2",
                1,
                vec![
                    rated("GPT-6-Sol", Some(38.0), &[]),
                    rated("tts-1", None, &[]),
                ],
            ),
        ];
        let wanted = auto_group_models(&cats);
        assert_eq!(wanted.len(), 1);
        // 大小写归一：以首个提供者写法为准
        assert_eq!(wanted[0].0, "gpt-6-sol");
        assert_eq!(wanted[0].1, vec!["l1", "l2"]);
    }

    // ---- 模板装配 ----

    fn two_lane_catalogs() -> Vec<LaneCatalog> {
        vec![
            catalog(
                "l1",
                0,
                vec![
                    rated("gpt-6-sol", Some(40.0), &["vision", "reasoning"]),
                    rated("gpt-6-mini", Some(5.0), &[]),
                ],
            ),
            catalog(
                "l2",
                1,
                vec![
                    rated("gpt-6-sol", Some(40.0), &["vision", "reasoning"]),
                    rated("gpt-6-mini", Some(5.0), &[]),
                ],
            ),
        ]
    }

    #[test]
    fn build_templates_assembles_three_cards() {
        let specs = build_templates(&two_lane_catalogs());
        assert_eq!(specs.len(), 3);

        let smart = &specs[0];
        assert_eq!(smart.kind, "smart");
        assert!(smart.disabled.is_none(), "{:?}", smart.disabled);
        // 强模型第一成员、便宜模型第二成员
        assert_eq!(smart.member_specs[0].model.as_deref(), Some("gpt-6-sol"));
        assert_eq!(smart.member_specs[1].model.as_deref(), Some("gpt-6-mini"));
        // 规则：压缩→便宜、低强度→便宜；强模型独有 vision → 图片→强
        assert!(smart.rules.iter().any(|r| r.compact));
        assert!(smart
            .rules
            .iter()
            .any(|r| r.effort_max.as_deref() == Some("medium")));
        assert!(smart.rules.iter().any(|r| r.images));
        // 成员视图带线路名，可直接展示
        assert_eq!(smart.members.len(), 2);
        assert_eq!(smart.members[0]["lane"], json!("l1"));

        let thrifty = &specs[1];
        assert_eq!(thrifty.kind, "thrifty");
        assert!(thrifty.disabled.is_none());
        assert_eq!(thrifty.member_specs[0].model.as_deref(), Some("gpt-6-mini"));
        assert_eq!(
            thrifty.member_specs.last().unwrap().model.as_deref(),
            Some("gpt-6-sol")
        );
        assert!(thrifty
            .rules
            .iter()
            .any(|r| r.effort.as_deref() == Some("high")));

        let steady = &specs[2];
        assert_eq!(steady.kind, "steady");
        assert!(steady.disabled.is_none());
        assert_eq!(steady.member_specs.len(), 2); // 两线路各取最强
        assert!(steady
            .member_specs
            .iter()
            .all(|m| m.model.as_deref() == Some("gpt-6-sol")));
    }

    #[test]
    fn build_templates_disabled_reasons() {
        // 单线路 → steady 置灰
        let cats = vec![catalog(
            "l1",
            0,
            vec![
                rated("gpt-6-sol", Some(40.0), &[]),
                rated("gpt-6-mini", Some(5.0), &[]),
            ],
        )];
        let specs = build_templates(&cats);
        let steady = specs.iter().find(|s| s.kind == "steady").unwrap();
        assert!(steady.disabled.as_deref().unwrap().contains("两条以上线路"));

        // 无便宜模型 → smart/thrifty 置灰并点名
        let cats = vec![
            catalog("l1", 0, vec![rated("gpt-6-sol", Some(40.0), &[])]),
            catalog("l2", 1, vec![rated("gpt-6-sol", Some(40.0), &[])]),
        ];
        let specs = build_templates(&cats);
        for kind in ["smart", "thrifty"] {
            let s = specs.iter().find(|s| s.kind == kind).unwrap();
            assert!(
                s.disabled.as_deref().unwrap().contains("gpt-6-sol"),
                "{kind}: {:?}",
                s.disabled
            );
        }
        // 空目录 → 全置灰
        let specs = build_templates(&[]);
        assert!(specs.iter().all(|s| s.disabled.is_some()));
    }

    // ---- 自动组落库 ----

    #[test]
    fn reconcile_creates_updates_and_idempotent() {
        let db = Database::memory().unwrap();
        for id in ["l1", "l2", "l3"] {
            db.save_provider("codex", &lane(id)).unwrap();
            db.add_to_failover_queue("codex", id).unwrap();
        }
        let cats = vec![
            catalog("l1", 0, vec![rated("gpt-6-sol", None, &[])]),
            catalog("l2", 1, vec![rated("gpt-6-sol", None, &[])]),
        ];
        let (created, updated, removed) = reconcile_auto_groups(&db, "codex", &cats, true).unwrap();
        assert_eq!(created, vec!["auto/gpt-6-sol"]);
        assert!(updated.is_empty() && removed.is_empty());

        // U1：自动组不入队（仅目录注入用）+ 成员 model 指定 + auto 标记
        let pools = route_pool::list_route_pools(&db, "codex").unwrap();
        let p = pools.iter().find(|p| p.name == "auto/gpt-6-sol").unwrap();
        assert!(p.auto && !p.in_queue);
        assert_eq!(p.members.len(), 2);
        assert_eq!(p.members[0].model.as_deref(), Some("gpt-6-sol"));

        // 幂等：再跑一遍 nothing created
        let (c2, u2, r2) = reconcile_auto_groups(&db, "codex", &cats, true).unwrap();
        assert!(c2.is_empty() && u2.is_empty() && r2.is_empty());

        // 模型新增第三条线路 → 成员更新
        let cats3 = vec![
            catalog("l1", 0, vec![rated("gpt-6-sol", None, &[])]),
            catalog("l2", 1, vec![rated("gpt-6-sol", None, &[])]),
            catalog("l3", 2, vec![rated("gpt-6-sol", None, &[])]),
        ];
        let (_, u3, _) = reconcile_auto_groups(&db, "codex", &cats3, true).unwrap();
        assert_eq!(u3, vec!["auto/gpt-6-sol"]);
        let pools = route_pool::list_route_pools(&db, "codex").unwrap();
        let p = pools.iter().find(|p| p.name == "auto/gpt-6-sol").unwrap();
        assert_eq!(p.members.len(), 3);
    }

    /// U1：reconcile 创建的自动组永远不进故障转移队列；
    /// 已在队列里的存量自动组被移出，用户分组不动。
    #[test]
    fn auto_groups_never_enqueued() {
        let db = Database::memory().unwrap();
        for id in ["l1", "l2"] {
            db.save_provider("codex", &lane(id)).unwrap();
            db.add_to_failover_queue("codex", id).unwrap();
        }
        let cats = vec![
            catalog("l1", 0, vec![rated("m1", None, &[])]),
            catalog("l2", 1, vec![rated("m1", None, &[])]),
        ];
        reconcile_auto_groups(&db, "codex", &cats, true).unwrap();
        let queue = db.get_failover_queue("codex").unwrap();
        assert_eq!(queue.len(), 2, "队列只剩两条真实线路: {queue:?}");
        assert!(queue.iter().all(|i| !i.provider_name.starts_with("auto/")));

        // 存量在队列的自动组：reconcile 兜底移出，用户组不受影响
        let pools = route_pool::list_route_pools(&db, "codex").unwrap();
        let auto = pools.iter().find(|p| p.auto).unwrap();
        db.add_to_failover_queue("codex", &auto.id).unwrap();
        let user_pool = route_pool::create_route_pool(&db, "codex", "分组 1").unwrap();
        db.add_to_failover_queue("codex", &user_pool.id).unwrap();

        reconcile_auto_groups(&db, "codex", &cats, true).unwrap();
        let queue = db.get_failover_queue("codex").unwrap();
        let ids: Vec<_> = queue.iter().map(|i| i.provider_id.as_str()).collect();
        assert!(
            !ids.contains(&auto.id.as_str()),
            "自动组应被移出队列: {ids:?}"
        );
        assert!(
            ids.contains(&user_pool.id.as_str()),
            "用户分组留在队列: {ids:?}"
        );
        assert_eq!(queue.len(), 3);
    }

    #[test]
    fn reconcile_removes_stale_and_keeps_user_edited() {
        let db = Database::memory().unwrap();
        for id in ["l1", "l2"] {
            db.save_provider("codex", &lane(id)).unwrap();
            db.add_to_failover_queue("codex", id).unwrap();
        }
        let cats = vec![
            catalog("l1", 0, vec![rated("m1", None, &[])]),
            catalog("l2", 1, vec![rated("m1", None, &[])]),
        ];
        reconcile_auto_groups(&db, "codex", &cats, true).unwrap();

        // 用户编辑 → 自动标记清除 → 不再被 reconcile 管理
        let pools = route_pool::list_route_pools(&db, "codex").unwrap();
        let pid = pools[0].id.clone();
        route_pool::update_route_pool(&db, "codex", &pid, None, None, Some("rotate"), None, None)
            .unwrap();
        let pools = route_pool::list_route_pools(&db, "codex").unwrap();
        assert!(!pools[0].auto, "用户编辑后 auto 标记应清除");

        // 模型消失：自动组已变普通组 → 不被删
        let (c, u, r) = reconcile_auto_groups(&db, "codex", &[], true).unwrap();
        assert!(c.is_empty() && u.is_empty() && r.is_empty());
        assert_eq!(route_pool::list_route_pools(&db, "codex").unwrap().len(), 1);

        // 纯自动组（未编辑）在模型消失时被删
        let cats = vec![
            catalog("l1", 0, vec![rated("m2", None, &[])]),
            catalog("l2", 1, vec![rated("m2", None, &[])]),
        ];
        reconcile_auto_groups(&db, "codex", &cats, true).unwrap();
        let (_, _, r) = reconcile_auto_groups(&db, "codex", &[], true).unwrap();
        assert_eq!(r, vec!["auto/m2"]);
        assert_eq!(route_pool::list_route_pools(&db, "codex").unwrap().len(), 1);
    }

    #[test]
    fn reconcile_keeps_user_same_name_pool() {
        let db = Database::memory().unwrap();
        for id in ["l1", "l2"] {
            db.save_provider("codex", &lane(id)).unwrap();
            db.add_to_failover_queue("codex", id).unwrap();
        }
        // 用户自建同名分组（无 poolAuto 标记）→ reconcile 不覆盖
        let pool = route_pool::create_route_pool(&db, "codex", "auto/m1").unwrap();
        let cats = vec![
            catalog("l1", 0, vec![rated("m1", None, &[])]),
            catalog("l2", 1, vec![rated("m1", None, &[])]),
        ];
        let (c, u, _) = reconcile_auto_groups(&db, "codex", &cats, true).unwrap();
        assert!(c.is_empty() && u.is_empty());
        let pools = route_pool::list_route_pools(&db, "codex").unwrap();
        let p = pools.iter().find(|p| p.id == pool.id).unwrap();
        assert!(p.members.is_empty() && !p.auto);
    }

    /// 复验回归：中转站目录拉取失败（catalog_complete=false）时 reconcile
    /// 整体跳过——自动组不删不建不改（session_refresh_pending 期间空目录
    /// 曾把全部自动组误删）。
    #[test]
    fn degraded_catalog_preserves_existing_auto_groups() {
        let db = Database::memory().unwrap();
        for id in ["l1", "l2"] {
            db.save_provider("codex", &lane(id)).unwrap();
            db.add_to_failover_queue("codex", id).unwrap();
        }
        let cats = vec![
            catalog("l1", 0, vec![rated("m1", None, &[])]),
            catalog("l2", 1, vec![rated("m1", None, &[])]),
        ];
        reconcile_auto_groups(&db, "codex", &cats, true).unwrap();
        assert_eq!(route_pool::list_route_pools(&db, "codex").unwrap().len(), 1);

        // 目录降级为空 + incomplete → 完全 no-op
        let (c, u, r) = reconcile_auto_groups(&db, "codex", &[], false).unwrap();
        assert!(c.is_empty() && u.is_empty() && r.is_empty());
        let pools = route_pool::list_route_pools(&db, "codex").unwrap();
        assert_eq!(pools.len(), 1, "自动组必须在目录降级期间存活");
        assert_eq!(pools[0].name, "auto/m1");
    }
}
