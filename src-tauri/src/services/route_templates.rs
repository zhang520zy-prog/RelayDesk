//! §3.5 T3 一键模板（对齐 magpie `provider/grouptemplate.go` 的模板装配
//! 思路，数据源换成线路模型目录）：
//!
//! - 模板不写死模型名：按每条线路实际提供的模型 + T1 强弱分类装配；
//! - 强模型成员取"该模型最便宜的那条线路"（同一模型多条线路都有时
//!   选有效价最低者）；组内成员 {lane, model}（§3.1 T0 形态）。
//!
//! R2：自动组不再入库——rd/auto/<model> 等价于裸模型名，由选路层按
//! 线路目录现算"提供该模型的线路"。这里只保留目录采集与 last-good
//! 缓存（目录拉取失败时用最近一次成功的目录，不完整不丢数据）。

use serde_json::json;
use std::collections::{BTreeMap, HashMap};

use crate::database::Database;
use crate::error::AppError;
use crate::provider::Provider;
use crate::proxy::route_rules::RouteRule;
use crate::relay::RelayGroupModels;
use crate::services::model_strength::{classify, rate_relay_model, RatedModel};
use crate::services::route_pool::PoolMember;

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
// 旧别名与目录缓存（R2：自动组派生化）
// ============================================================================

/// 遗留自动组标记键（settings_config.poolAuto）——v24 迁移按它清库；
/// update_route_pool 编辑路径继续清它（用户改过即成普通组）。
pub const POOL_AUTO_KEY: &str = "poolAuto";
/// 旧别名 `rd/auto/<model>` 的前缀——等价于裸模型 `<model>`，永久可用。
pub const AUTO_NAME_PREFIX: &str = "auto/";

/// 自动组判定：分组且 settings_config.poolAuto 带成组模型标记。
/// v24 迁移后库里不应再有；读取处保留判定做防御。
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

/// 最近一次成功的中转站模型目录（请求路径只读这份——选路时绝不做实时
/// 拉取；目录拉取失败就用缓存，R2 req3 last-good 语义）。
pub const RELAY_MODELS_CACHE_KEY: &str = "relay_models_cache";

pub fn cache_relay_groups(db: &Database, groups: &[RelayGroupModels]) {
    match serde_json::to_string(groups) {
        Ok(text) => {
            if let Err(e) = db.set_setting(RELAY_MODELS_CACHE_KEY, &text) {
                log::warn!("中转站模型目录缓存写入失败: {e}");
            }
        }
        Err(e) => log::warn!("中转站模型目录序列化失败: {e}"),
    }
}

/// 上次成功的中转站目录；从未成功过返回空。
pub fn cached_relay_groups(db: &Database) -> Vec<RelayGroupModels> {
    db.get_setting(RELAY_MODELS_CACHE_KEY)
        .ok()
        .flatten()
        .and_then(|text| serde_json::from_str::<Vec<RelayGroupModels>>(&text).ok())
        .unwrap_or_default()
}

/// R2：一条线路"提供"的模型集合（未归一的原样 id）：
/// 中继线路 = 其分组目录；其余 = modelCatalog 条目 ∪ 线路固定上游模型
///（settings.model、env 里的 *_MODEL、codex/grokbuild 上游模型）。
/// 目录未知 → 空集合：匹配按严格提供判定，未知 ≠ 提供。
pub fn offered_model_ids(
    app_type: &str,
    lane: &Provider,
    relay_groups: &HashMap<String, &RelayGroupModels>,
) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    if let Some(group) = relay_group_of(app_type, &lane.id) {
        if let Some(gm) = relay_groups.get(group.as_str()) {
            out.extend(gm.models.iter().map(|m| m.id.trim().to_string()));
        }
    }
    if let Some(entries) = lane
        .settings_config
        .get("modelCatalog")
        .and_then(|c| c.get("models"))
        .and_then(|m| m.as_array())
    {
        out.extend(entries.iter().filter_map(|e| {
            e.get("model")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        }));
    }
    if let Some(m) = lane
        .settings_config
        .get("model")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        out.push(m.to_string());
    }
    if let Some(env) = lane.settings_config.get("env").and_then(|v| v.as_object()) {
        out.extend(env.iter().filter_map(|(k, v)| {
            if !k.contains("MODEL") {
                return None;
            }
            v.as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        }));
    }
    if matches!(app_type, "codex" | "grokbuild") {
        if let Some(m) = crate::proxy::providers::codex_provider_upstream_model(lane) {
            out.push(m);
        }
    }
    out.sort();
    out.dedup();
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::relay::RelayModelInfo;
    use crate::services::route_pool;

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

    // ---- 目录缓存 / 提供模型集合（R2） ----

    #[test]
    fn relay_groups_cache_roundtrip() {
        let db = Database::memory().unwrap();
        assert!(cached_relay_groups(&db).is_empty());
        let groups = vec![grp("vip", vec![rm("gpt-6-sol", Some(40.0), &["vision"])])];
        cache_relay_groups(&db, &groups);
        let back = cached_relay_groups(&db);
        assert_eq!(back.len(), 1);
        assert_eq!(back[0].group, "vip");
        assert_eq!(back[0].models[0].id, "gpt-6-sol");
        assert_eq!(back[0].models[0].model_ratio, Some(40.0));
    }

    #[test]
    fn offered_models_cover_catalog_relay_and_fixed() {
        let relay = grp("vip", vec![rm("gpt-6-sol", None, &[])]);
        let map: HashMap<String, &RelayGroupModels> =
            [("vip".to_string(), &relay)].into_iter().collect();

        // 中继线路 → 分组目录
        let lane_r = lane("universal-codex-relay-vip");
        assert_eq!(
            offered_model_ids("codex", &lane_r, &map),
            vec!["gpt-6-sol".to_string()]
        );
        // 目录缺失的中继分组 → 空（未知 ≠ 提供）
        assert!(offered_model_ids("codex", &lane("universal-codex-relay-na"), &map).is_empty());

        // 普通线路 → modelCatalog ∪ settings.model ∪ env.*MODEL
        let mut lane_c = lane("claude-lane");
        lane_c.settings_config = json!({
            "modelCatalog": {"models": [{"model": "claude-x"}, {"model": ""}]},
            "env": {"ANTHROPIC_MODEL": "claude-a", "ANTHROPIC_DEFAULT_HAIKU_MODEL": "claude-h", "OTHER": "no"}
        });
        assert_eq!(
            offered_model_ids("claude", &lane_c, &map),
            vec![
                "claude-a".to_string(),
                "claude-h".to_string(),
                "claude-x".to_string()
            ]
        );

        // codex 线路 → settings.model（上游模型）
        let mut lane_x = lane("codex-lane");
        lane_x.settings_config = json!({"model": "gpt-6-astra"});
        assert_eq!(
            offered_model_ids("codex", &lane_x, &map),
            vec!["gpt-6-astra".to_string()]
        );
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
}
