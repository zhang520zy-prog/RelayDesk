//! 供应商路由器模块
//!
//! 负责选择和管理代理目标供应商，实现智能故障转移

use crate::app_config::AppType;
use crate::database::Database;
use crate::error::AppError;
use crate::provider::Provider;
use crate::proxy::circuit_breaker::{AllowResult, CircuitBreaker, CircuitBreakerConfig};
use std::collections::{HashMap, HashSet};
use std::str::FromStr;
use std::sync::Arc;
use std::time::Instant;
use tokio::sync::RwLock;

/// §6.1 选路计划的候选状态：Ready = 正常候选；Probe = 休息中、
/// 作为唯一探测线路保留在队尾（§5.4 probeOne）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CandidateState {
    Ready,
    Probe,
}

/// §6.1 选路计划：候选按顺序携带状态，转发循环据此决定尝试超时。
#[derive(Debug)]
pub struct RoutePlan {
    pub candidates: Vec<(Provider, CandidateState)>,
    /// §3.6 T5 决策记录：命中的规则/同轮沿用（最近请求回放展示"为什么用这个模型"）。
    /// 无规则命中或不是分组请求时为 None。
    pub route_why: Option<String>,
}

impl RoutePlan {
    pub fn providers(&self) -> Vec<Provider> {
        self.candidates.iter().map(|(p, _)| p.clone()).collect()
    }
}

/// §6.1 选路请求输入。
pub struct RouteRequest<'a> {
    pub app_type: &'a str,
    /// 客户端提供的会话键（priority-1 亲和来源；生成 UUID 不传）
    pub session_key: Option<&'a str>,
    pub request_model: Option<&'a str>,
    /// §7.1 预算的会话键（handler_context 计算）
    pub conv_key: Option<String>,
    /// §7.2 同一轮内（请求末条为工具结果）
    pub within_turn: bool,
    /// §3.3 T2：原始请求体（规则条件评估——压缩/图片/推理强度/体大小）
    pub body: Option<&'a serde_json::Value>,
    /// R4：决策服务对本轮的判断（handler_context 在 plan 前问一次）
    pub verdict: Option<crate::services::decider::Verdict>,
}

/// §6.1 队列格：一条线路或一个分组（成员已按分组策略排好序）。
enum RouteSlot {
    Lane(Box<Provider>),
    Pool(Vec<Provider>),
}

impl RouteSlot {
    fn head(&self) -> &Provider {
        match self {
            RouteSlot::Lane(p) => p,
            RouteSlot::Pool(members) => &members[0],
        }
    }
    fn into_providers(self) -> Vec<Provider> {
        match self {
            RouteSlot::Lane(p) => vec![*p],
            RouteSlot::Pool(members) => members,
        }
    }
}
/// weight 策略的权重上限（防止误填天文数字把展开列表撑爆）
const MAX_WEIGHT: usize = 16;

/// Codex Official requests carry the selected account's native Authorization
/// header. Reusing that request against another account card would cross the
/// account boundary, so these cards must never participate in provider retry.
pub(crate) fn provider_supports_failover(app_type: &str, provider: &Provider) -> bool {
    if app_type != AppType::Codex.as_str()
        || !crate::proxy::providers::is_codex_official_provider(provider)
    {
        return true;
    }
    // 绑定具体托管账号的 codex OAuth 卡是稳定线路（account_id 固定身份，
    // 每请求由 CodexOAuthManager 注入该账号的 token）；未绑定的"官方"卡
    // 跟随 CLI 当前登录、身份动态，在队列里没有固定身份，仍排除。
    provider
        .meta
        .as_ref()
        .and_then(|meta| meta.managed_account_id_for("codex_oauth"))
        .is_some_and(|account_id| !account_id.trim().is_empty())
}

/// 队列为空时，把该应用全部可故障转移的供应商自动入队。
/// 顺序 = 供应商 sort_index（当前供应商提到首位）。返回实际入队的 provider id 序。
pub(crate) fn seed_queue_if_empty(
    db: &crate::database::Database,
    app_type: &str,
) -> Result<Vec<String>, String> {
    let all_providers = db.get_all_providers(app_type).map_err(|e| e.to_string())?;
    let queue_nonempty = db
        .get_failover_queue(app_type)
        .map_err(|e| e.to_string())?
        .iter()
        .any(|item| {
            all_providers
                .get(&item.provider_id)
                .is_some_and(|provider| provider_supports_failover(app_type, provider))
        });
    if queue_nonempty {
        return Ok(Vec::new());
    }

    let app_enum = AppType::from_str(app_type).map_err(|e| format!("无效的应用类型: {e}"))?;
    let current_id = crate::settings::get_effective_current_provider(db, &app_enum)
        .map_err(|e| e.to_string())?;

    let mut providers: Vec<_> = all_providers
        .values()
        .filter(|provider| {
            // R2：队列只剩真实线路——分组不入队（按模型匹配生效）
            !provider.is_route_pool() && provider_supports_failover(app_type, provider)
        })
        .collect();
    providers.sort_by_key(|p| (p.sort_index.unwrap_or(usize::MAX), p.id.clone()));
    let mut candidates: Vec<String> = providers.into_iter().map(|p| p.id.clone()).collect();

    if let Some(current) = &current_id {
        if let Some(pos) = candidates.iter().position(|id| id == current) {
            candidates.remove(pos);
            candidates.insert(0, current.clone());
        }
    }
    if candidates.is_empty() {
        return Err("该应用没有可加入故障转移的供应商，请先添加供应商".to_string());
    }

    for provider_id in &candidates {
        db.add_to_failover_queue(app_type, provider_id)
            .map_err(|e| e.to_string())?;
    }
    // add 不写 sort_index——显式按候选顺序落位，保证 P1=当前供应商
    db.reorder_failover_queue(app_type, &candidates)
        .map_err(|e| e.to_string())?;
    Ok(candidates)
}

/// 在途请求标记：Drop 时自动解除。用 std::sync::Mutex 而非 tokio RwLock——
/// Drop 里不能 await，而临界区只做 HashMap 操作，纳秒级。
pub struct InFlightGuard {
    map: Arc<std::sync::Mutex<HashMap<String, HashSet<String>>>>,
    app_type: String,
    provider_id: String,
}

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        if let Ok(mut m) = self.map.lock() {
            if let Some(set) = m.get_mut(&self.app_type) {
                set.remove(&self.provider_id);
                if set.is_empty() {
                    m.remove(&self.app_type);
                }
            }
        }
    }
}

/// 供应商路由器
pub struct ProviderRouter {
    /// 数据库连接
    db: Arc<Database>,
    /// 正在服务请求中的线路：app_type -> provider_id 集合
    in_flight: Arc<std::sync::Mutex<HashMap<String, HashSet<String>>>>,
    /// 熔断器管理器 - key 格式: "app_type:provider_id"
    circuit_breakers: Arc<RwLock<HashMap<String, Arc<CircuitBreaker>>>>,
    /// §7 亲和层：会话键 → 上次命中的线路（LRU + affinity.json 持久化）
    pub affinity: crate::proxy::affinity::AffinityStore,
    /// §8.1 路由信号：首字节衰减平均（内存）+ 分组倍率/余额/额度读数
    pub route_signals: crate::proxy::route_signals::RouteSignals,
    /// §8.3 weight 平滑加权轮询的 current_weight 状态：app -> (pid -> current)
    weight_current: Arc<std::sync::Mutex<HashMap<String, HashMap<String, i64>>>>,
    /// §8.3 最近一次 weight 首选（亲和改道时转移扣减到实际回答者）
    last_weight_pick: Arc<std::sync::Mutex<HashMap<String, (String, i64)>>>,
    /// §8.1 首字节信号启动重建标记（每应用一次）
    signals_rebuilt: Arc<std::sync::Mutex<HashSet<String>>>,
    /// rotate/weight 策略的轮转游标：app_type -> 已流转次数
    rotate_cursors: Arc<RwLock<HashMap<String, usize>>>,
    /// 休息表（§5.1）：失败线路按类别休息，内存态不写盘
    pub rest_table: crate::proxy::rest::RestTable,
    /// §5.10 r3 探测状态：休息线路的模型列表探测计划/解除记忆
    pub probe_state: crate::proxy::probe::ProbeState,
    /// §3.3 T2 规则引擎的回合决策记忆（一轮内沿用判断 + input token 下限）
    pub turn_rules: crate::proxy::route_rules::TurnRuleStore,
    /// smart 策略读取的额度快照（托管订阅账号按 account_id 查）；
    /// None 时 smart 策略退化为队列原序
    usage_cache: Option<Arc<crate::services::usage_cache::UsageCache>>,
}

impl ProviderRouter {
    /// 创建新的供应商路由器
    pub fn new(db: Arc<Database>) -> Self {
        let router = Self {
            db,
            circuit_breakers: Arc::new(RwLock::new(HashMap::new())),
            affinity: crate::proxy::affinity::AffinityStore::new(
                crate::proxy::affinity::AffinityStore::default_path(),
            ),
            route_signals: crate::proxy::route_signals::RouteSignals::new(),
            weight_current: Arc::new(std::sync::Mutex::new(HashMap::new())),
            last_weight_pick: Arc::new(std::sync::Mutex::new(HashMap::new())),
            signals_rebuilt: Arc::new(std::sync::Mutex::new(HashSet::new())),
            rotate_cursors: Arc::new(RwLock::new(HashMap::new())),
            rest_table: crate::proxy::rest::RestTable::new(),
            probe_state: crate::proxy::probe::ProbeState::default(),
            turn_rules: crate::proxy::route_rules::TurnRuleStore::default(),
            usage_cache: None,
            in_flight: Arc::new(std::sync::Mutex::new(HashMap::new())),
        };
        router.migrate_routing_strategies();
        router
    }

    /// 标记某线路正在服务请求（返回 RAII guard，drop 自动解除）。
    /// 挂在 ForwardResult 上随响应流存活——流式期间"正在回答"持续显示。
    pub fn mark_in_flight(&self, app_type: &str, provider_id: &str) -> InFlightGuard {
        if let Ok(mut m) = self.in_flight.lock() {
            m.entry(app_type.to_string())
                .or_default()
                .insert(provider_id.to_string());
        }
        InFlightGuard {
            map: self.in_flight.clone(),
            app_type: app_type.to_string(),
            provider_id: provider_id.to_string(),
        }
    }

    /// 某应用当前在途的线路 id 集合（路由视图"回答中"徽标数据源）
    pub fn in_flight_ids(&self, app_type: &str) -> HashSet<String> {
        self.in_flight
            .lock()
            .ok()
            .and_then(|m| m.get(app_type).cloned())
            .unwrap_or_default()
    }

    /// 接入额度快照缓存（smart 策略的额度信号来源）
    pub fn with_usage_cache(
        mut self,
        usage_cache: Arc<crate::services::usage_cache::UsageCache>,
    ) -> Self {
        self.usage_cache = Some(usage_cache);
        self
    }

    /// 选择可用的供应商（支持故障转移）
    ///
    /// 返回按优先级排序的可用供应商列表：
    /// - 故障转移关闭时：仅返回当前供应商
    /// - 故障转移开启时：仅使用故障转移队列，按队列顺序依次尝试（P1 → P2 → ...）
    ///
    /// `session_key`：sticky 策略使用的会话标识（由请求侧 extract_session_id 得到），
    ///   其他策略可传 None。
    /// `request_model`：请求体/URI 中的模型名，供路由分组的模型过滤；
    ///   无模型名的请求（模型列表等端点）传 None，分组不做过滤。
    /// 特殊语义：`rd/<分组名>` 别名直通——请求模型名即路由目标，直接展开
    ///   该分组成员，跳过队列顺序与当前供应商（模型名=路由，客户端选模型
    ///   即选分组，不再需要先「应用」某条线路）。
    pub async fn select_providers(
        &self,
        app_type: &str,
        session_key: Option<&str>,
        request_model: Option<&str>,
    ) -> Result<Vec<Provider>, AppError> {
        self.plan(&RouteRequest {
            app_type,
            session_key,
            request_model,
            conv_key: session_key.map(|k| format!("sess:{k}")),
            within_turn: false,
            body: None,
            verdict: None,
        })
        .await
        .map(|plan| plan.providers())
    }

    /// §6.1 统一选路管线：resolve_entry → load_slots → expand_slots →
    /// drop_hard_failures → （第3阶段亲和）→ rest.order。
    /// `rd/` 别名作为 Entry::Alias 走同一管线（单格分组槽）。
    pub async fn plan(&self, req: &RouteRequest<'_>) -> Result<RoutePlan, AppError> {
        let RouteRequest {
            app_type,
            request_model,
            ..
        } = *req;

        let mut slots: Vec<RouteSlot> = Vec::new();
        let mut total_providers = 0usize;
        let mut circuit_open_count = 0usize;
        // §3.6 T5：分组规则命中的可读说明（expand_pool 写入）
        let mut route_why: Option<String> = None;
        // U12：被排除的线路/分组及原因（写进决策记录）
        let mut excluded: Vec<String> = Vec::new();
        // R2：rd/auto/<model> 旧别名 ≡ 裸模型 <model>（自动组已派生化，
        // 别名永久可用）；先按全名找用户分组，找不到按裸模型走选路。
        let mut effective_model = request_model;
        // ---- resolve_entry: rd/<别名> 直通分组（大小写不敏感名或 id），
        // 跳过模型模式过滤；找不到或成员全熔断时如实报错。
        if let Some(alias) = request_model
            .map(str::trim)
            .and_then(|m| m.strip_prefix("rd/"))
            .map(str::trim)
            .filter(|a| !a.is_empty())
        {
            let all_providers = self.db.get_all_providers(app_type)?;
            let alias_lower = alias.to_lowercase();
            // rd/<组>：整组别名（大小写不敏感名或 id）
            let mut pool = all_providers.values().find(|provider| {
                provider.is_route_pool()
                    && (provider.name.trim().eq_ignore_ascii_case(alias)
                        || provider.name.trim().to_lowercase() == alias_lower
                        || provider.id == alias)
            });
            // rd/<组>/<模型>：钉组+钉模型（会话端组内模型自选，magpie
            // group/model 语义）——最长组名前缀命中，剩余段即钉住的模型；
            // 组名大小写不敏感、id 同口径
            let mut pinned_model: Option<&str> = None;
            if pool.is_none() {
                let mut best_len = 0usize;
                for candidate in all_providers.values().filter(|p| p.is_route_pool()) {
                    for key in [
                        candidate.name.trim().to_lowercase(),
                        candidate.id.to_lowercase(),
                    ] {
                        let Some(rest) = alias_lower
                            .strip_prefix(key.as_str())
                            .and_then(|r| r.strip_prefix('/'))
                        else {
                            continue;
                        };
                        if !rest.is_empty() && key.len() > best_len {
                            best_len = key.len();
                            pinned_model = Some(&alias[key.len() + 1..]);
                            pool = Some(candidate);
                        }
                    }
                }
            }
            if let Some(pool) = pool {
                // 钉模型别名：全管线按钉住的模型评估（成员过滤/池模型模式/
                // 出站改写同口径），整组别名照旧不按模型过滤
                let eff_req;
                let req = if let Some(m) = pinned_model {
                    eff_req = RouteRequest {
                        app_type,
                        session_key: req.session_key,
                        request_model: Some(m),
                        conv_key: req.conv_key.clone(),
                        within_turn: req.within_turn,
                        body: req.body,
                        verdict: req.verdict.clone(),
                    };
                    &eff_req
                } else {
                    req
                };
                let mut members = self
                    .expand_pool(
                        app_type,
                        pool,
                        &all_providers,
                        // rd/<组> 整组别名不按模型过滤（req.request_model
                        // 仍是别名本体，须先滤掉）
                        req.request_model.filter(|m| !m.starts_with("rd/")),
                        &mut std::collections::HashSet::new(),
                        &mut total_providers,
                        &mut circuit_open_count,
                        req,
                        &mut route_why,
                        &mut excluded,
                    )
                    .await;
                // 钉模型别名 + 未盖戳成员：补打钉选模型戳——上游收到的
                // 是用户会话端选的那个模型，不是 rd/ 别名或线路默认模型
                if let Some(m) = pinned_model {
                    for member in members.iter_mut() {
                        if crate::services::route_pool::member_model_override(member).is_none() {
                            crate::services::route_pool::stamp_member_override(
                                member,
                                &crate::services::route_pool::PoolMember {
                                    lane: member.id.clone(),
                                    model: Some(m.to_string()),
                                    effort: crate::services::route_pool::member_effort_override(
                                        member,
                                    ),
                                },
                            );
                        }
                    }
                }
                if members.is_empty() {
                    if total_providers > 0 && circuit_open_count == total_providers {
                        log::warn!(
                            "[{app_type}] rd/ 别名 {alias:?} 分组 {} 成员全部熔断",
                            pool.id
                        );
                        return Err(AppError::AllProvidersCircuitOpen);
                    }
                    log::warn!(
                        "[{app_type}] rd/ 别名 {alias:?} 分组 {} 无可用成员",
                        pool.id
                    );
                    return Err(AppError::NoProvidersConfigured);
                }
                slots.push(RouteSlot::Pool(members));
                return self.finish_plan(req, slots, route_why, excluded).await;
            }
            if let Some(auto) = alias
                .strip_prefix(crate::services::route_templates::AUTO_NAME_PREFIX)
                .map(str::trim)
                .filter(|a| !a.is_empty())
            {
                // rd/auto/<model>：按裸模型 <model> 继续走下方管线
                effective_model = Some(auto);
            } else {
                log::warn!("[{app_type}] rd/ 别名 {alias:?} 未匹配到任何路由分组");
                return Err(AppError::NoProvidersConfigured);
            }
        }
        // 裸模型等价视图：rd/auto/X 之后全管线按 X 评估（模型过滤/休息键/规则）
        let eff_req;
        let req = if effective_model != request_model {
            eff_req = RouteRequest {
                app_type,
                session_key: req.session_key,
                request_model: effective_model,
                conv_key: req.conv_key.clone(),
                within_turn: req.within_turn,
                body: req.body,
                verdict: req.verdict.clone(),
            };
            &eff_req
        } else {
            req
        };

        let current_id = AppType::from_str(app_type)
            .ok()
            .and_then(|app_enum| {
                crate::settings::get_effective_current_provider(&self.db, &app_enum)
                    .ok()
                    .flatten()
            })
            .or_else(|| self.db.get_current_provider(app_type).ok().flatten());
        let current_provider = current_id
            .as_deref()
            .map(|id| self.db.get_provider_by_id(id, app_type))
            .transpose()?
            .flatten();

        // R1：路由状态派生——已接管 && 未暂停 && 队列真实线路 ≥2 才自动切换；
        // 不再读已废弃的 auto_failover_enabled 列
        let taken_over = self.db.proxy_takeover_enabled(app_type);
        let failover_paused = self.db.failover_paused(app_type);
        let enabled_lanes = self.db.enabled_lanes(app_type);
        let auto_failover_enabled = taken_over && !failover_paused && enabled_lanes.len() >= 2;

        if current_provider
            .as_ref()
            .is_some_and(|provider| !provider_supports_failover(app_type, provider))
        {
            // A selected Codex Official account is an explicit account choice.
            // Keep it as a single route unconditionally — regardless of the
            // derived failover state; retrying would reuse its inbound token
            // for another card.
            total_providers = 1;
            slots.push(RouteSlot::Lane(Box::new(
                current_provider.expect("checked above"),
            )));
        } else if taken_over && !failover_paused {
            // R2（对齐 magpie GroupFor）：已接管+未暂停时，裸模型名先找用户
            // 分组（成员指定模型归一命中，或未指定且线路目录提供），命中即
            // 整组接管该请求；其次用派生自动组（所有提供该模型的启用线路，
            // 按队列序）；都没有再走队列/单线路径。
            let all_providers = self.db.get_all_providers(app_type)?;
            let mut matched = false;
            if let Some(model) = req.request_model {
                let relay_groups = crate::services::route_templates::cached_relay_groups(&self.db);
                let relay_map: std::collections::HashMap<String, &crate::relay::RelayGroupModels> =
                    relay_groups.iter().map(|g| (g.group.clone(), g)).collect();
                if let Some(pool) =
                    Self::find_pool_for_model(app_type, model, &all_providers, &relay_map)
                {
                    let pool_name = pool.name.clone();
                    let mut ids = std::collections::HashSet::new();
                    let members = self
                        .expand_pool(
                            app_type,
                            pool,
                            &all_providers,
                            req.request_model,
                            &mut ids,
                            &mut total_providers,
                            &mut circuit_open_count,
                            req,
                            &mut route_why,
                            &mut excluded,
                        )
                        .await;
                    if members.is_empty() {
                        excluded.push(format!("分组「{pool_name}」成员暂不可用"));
                    } else {
                        let base = format!("模型 {model} 命中分组「{pool_name}」");
                        route_why = Some(match route_why.take() {
                            Some(w) => format!("{base}；{w}"),
                            None => base,
                        });
                        slots.push(RouteSlot::Pool(members));
                        matched = true;
                    }
                }
                // 派生自动组：≥2 条启用线路才存在"在线路间切换"的对象；
                // 单线路径照旧（它本来就只有那一条可走）。
                if !matched && enabled_lanes.len() >= 2 {
                    let norm = crate::services::model_norm::normalize_model(model);
                    let mut offering: Vec<Provider> = Vec::new();
                    let mut offering_ids = std::collections::HashSet::new();
                    for lane in &enabled_lanes {
                        let offers = crate::services::route_templates::offered_model_ids(
                            app_type, lane, &relay_map,
                        )
                        .iter()
                        .any(|id| crate::services::model_norm::normalize_model(id) == norm);
                        if !offers || !offering_ids.insert(lane.id.clone()) {
                            continue;
                        }
                        total_providers += 1;
                        let circuit_key = format!("{app_type}:{}", lane.id);
                        let breaker = self.get_or_create_circuit_breaker(&circuit_key).await;
                        if breaker.is_available().await {
                            offering.push(lane.clone());
                        } else {
                            circuit_open_count += 1;
                            excluded.push(format!("{}（熔断中）", lane.name));
                        }
                    }
                    if !offering.is_empty() {
                        route_why =
                            Some(format!("无分组提供 {model}，{} 条线路提供", offering.len()));
                        slots.push(RouteSlot::Pool(offering));
                        matched = true;
                    }
                }
            }
            if !matched && auto_failover_enabled {
                // 故障转移开启：队列格按序展开（Lane 格 / Pool 格）
                // 使用 DAO 返回的排序结果，确保和前端展示一致
                let ordered_ids: Vec<String> = self
                    .db
                    .get_failover_queue(app_type)?
                    .into_iter()
                    .map(|item| item.provider_id)
                    .collect();

                let mut selected_ids = std::collections::HashSet::new();
                for provider_id in ordered_ids {
                    let Some(provider) = all_providers.get(&provider_id).cloned() else {
                        continue;
                    };
                    if provider.is_route_pool() {
                        let members = self
                            .expand_pool(
                                app_type,
                                &provider,
                                &all_providers,
                                req.request_model,
                                &mut selected_ids,
                                &mut total_providers,
                                &mut circuit_open_count,
                                req,
                                &mut route_why,
                                &mut excluded,
                            )
                            .await;
                        if !members.is_empty() {
                            slots.push(RouteSlot::Pool(members));
                        }
                        continue;
                    }
                    if !provider_supports_failover(app_type, &provider) {
                        excluded.push(format!("{}（不支持故障转移）", provider.name));
                        continue;
                    }
                    if !selected_ids.insert(provider.id.clone()) {
                        continue;
                    }
                    total_providers += 1;

                    let circuit_key = format!("{app_type}:{}", provider.id);
                    let breaker = self.get_or_create_circuit_breaker(&circuit_key).await;

                    if breaker.is_available().await {
                        slots.push(RouteSlot::Lane(Box::new(provider)));
                    } else {
                        circuit_open_count += 1;
                        excluded.push(format!("{}（熔断中）", provider.name));
                    }
                }

                // 队列是空的（或所有成员都被过滤掉）：退化为当前供应商，
                // 而不是让"开关开了但队列空"这个可达状态灭掉全部请求。
                if total_providers == 0 {
                    self.push_current_slot(
                        app_type,
                        current_provider.as_ref(),
                        &all_providers,
                        req,
                        &mut slots,
                        &mut total_providers,
                        &mut circuit_open_count,
                        &mut route_why,
                        &mut excluded,
                    )
                    .await;
                }
            }
            if !matched && !auto_failover_enabled {
                // 已接管+未暂停+恰好 1 条启用线路 → 固定走那一条（magpie
                // 单 key 语义）；走不动时回退当前供应商。
                let mut single_routed = false;
                if enabled_lanes.len() == 1 {
                    for item in self.db.get_failover_queue(app_type)? {
                        let Some(provider) = all_providers.get(&item.provider_id).cloned() else {
                            continue;
                        };
                        if provider.is_route_pool() {
                            let mut ids = std::collections::HashSet::new();
                            let members = self
                                .expand_pool(
                                    app_type,
                                    &provider,
                                    &all_providers,
                                    req.request_model,
                                    &mut ids,
                                    &mut total_providers,
                                    &mut circuit_open_count,
                                    req,
                                    &mut route_why,
                                    &mut excluded,
                                )
                                .await;
                            if !members.is_empty() {
                                slots.push(RouteSlot::Pool(members));
                                single_routed = true;
                            }
                        } else if provider_supports_failover(app_type, &provider) {
                            total_providers += 1;
                            slots.push(RouteSlot::Lane(Box::new(provider)));
                            single_routed = true;
                        }
                    }
                    if single_routed && route_why.is_none() {
                        route_why = Some("仅 1 条启用线路，自动切换关闭".to_string());
                    }
                }
                if !single_routed {
                    self.push_current_slot(
                        app_type,
                        current_provider.as_ref(),
                        &all_providers,
                        req,
                        &mut slots,
                        &mut total_providers,
                        &mut circuit_open_count,
                        &mut route_why,
                        &mut excluded,
                    )
                    .await;
                }
            }
        } else {
            // 未接管（不顺带启用任何东西）或已暂停（冻结在用户所选线路）：
            // 仅当前供应商，跳过熔断器检查。
            let all_providers = self.db.get_all_providers(app_type)?;
            self.push_current_slot(
                app_type,
                current_provider.as_ref(),
                &all_providers,
                req,
                &mut slots,
                &mut total_providers,
                &mut circuit_open_count,
                &mut route_why,
                &mut excluded,
            )
            .await;
        }

        let candidate_total: usize = slots
            .iter()
            .map(|s| match s {
                RouteSlot::Lane(_) => 1,
                RouteSlot::Pool(m) => m.len(),
            })
            .sum();
        if candidate_total == 0 {
            if total_providers > 0 && circuit_open_count == total_providers {
                log::warn!("[{app_type}] [FO-004] 所有供应商均已熔断");
                return Err(AppError::AllProvidersCircuitOpen);
            } else {
                log::warn!("[{app_type}] [FO-005] 未配置供应商");
                return Err(AppError::NoProvidersConfigured);
            }
        }

        self.finish_plan(req, slots, route_why, excluded).await
    }

    /// §6.1 管线尾段：应用级策略只给**队列格**排序（分组格作为整体参与，
    /// 内部顺序不再被打乱）→ 展开 → 休息排序/probeOne/限流排序。
    /// U12：`excluded` 收集被过滤/休息的线路原因，并入 route_why。
    async fn finish_plan(
        &self,
        req: &RouteRequest<'_>,
        mut slots: Vec<RouteSlot>,
        route_why: Option<String>,
        mut excluded: Vec<String>,
    ) -> Result<RoutePlan, AppError> {
        let app_type = req.app_type;
        self.ensure_signals_rebuilt(app_type);
        // 路由策略：只给队列格排序（§6.2）。对每个格取其 head 成员
        // 参与现有排序实现，再把格按 head 新序重排——分组内部顺序不变。
        let strategy = self
            .db
            .get_setting(&format!("routing_strategy:{app_type}"))
            .ok()
            .flatten()
            .unwrap_or_else(|| self.default_strategy().to_string());
        // §8.4/D5：sticky/fast/usage 迁移为 smart；未识别值回 order
        let strategy = self.normalize_strategy(&strategy);
        if slots.len() > 1 {
            let mut heads: Vec<Provider> = slots.iter().map(|s| s.head().clone()).collect();
            match strategy.as_str() {
                "rotate" => self.apply_rotate(app_type, &mut heads).await,
                "weight" => self.apply_weight(app_type, &mut heads).await,
                "smart" => {
                    self.apply_smart(app_type, &mut heads, req.request_model)
                        .await
                }
                _ => {}
            }
            let rank: HashMap<String, usize> = heads
                .iter()
                .enumerate()
                .map(|(i, p)| (p.id.clone(), i))
                .collect();
            slots.sort_by_key(|s| {
                rank.get(s.head().id.as_str())
                    .copied()
                    .unwrap_or(usize::MAX)
            });
        }

        // 展开为候选列表（组内顺序保持分组策略给出的结果）
        let mut result: Vec<Provider> =
            slots.into_iter().flat_map(|s| s.into_providers()).collect();

        // 限流排序先于亲和（S1-4）：曾被限流的线路沉底，亲和再把粘住的
        // 会话提回头——否则亲和的排序会被限流沉底覆盖，粘住的会话被移走。
        if self.rest_engine_enabled() && strategy != "rotate" && strategy != "weight" {
            self.apply_rate_limit_ordering(app_type, &mut result);
        }

        // §7 亲和层：同一会话尽量留原线路，与策略无关
        self.apply_affinity(req, &mut result);

        // 休息排序 + probeOne（§5.4，默认开启；限流排序已在亲和前执行；
        // 内部开关 routing_rest_engine=off 时整体退回旧行为）
        let candidates = if self.rest_engine_enabled() {
            let (cands, rest_excluded) = self
                .apply_rest_ordering(app_type, result, req.request_model)
                .await;
            excluded.extend(rest_excluded);
            cands
        } else {
            result
                .into_iter()
                .map(|p| (p, CandidateState::Ready))
                .collect()
        };

        // U12：被排除的线路/分组及原因并入决策记录（去重保序）。
        let route_why = if excluded.is_empty() {
            route_why
        } else {
            let mut seen = std::collections::HashSet::new();
            excluded.retain(|e| seen.insert(e.clone()));
            let suffix = format!("其余线路：{}", excluded.join("、"));
            match route_why {
                Some(why) => Some(format!("{why}；{suffix}")),
                None => Some(suffix),
            }
        };

        Ok(RoutePlan {
            candidates,
            route_why,
        })
    }

    /// 展开路由分组：成员线路（同端、非分组）按成员校验（存在/failover
    /// 支持/熔断器/与已选去重）后按分组自身策略排序返回（组内顺序
    /// 从此固定，应用级策略只能整体移动该格）。
    /// 分组配了模型模式且请求模型不匹配时整组跳过（该格作废）。
    /// U12：被排除的分组/成员把原因写进 `excluded`（决策记录展示）。
    #[allow(clippy::too_many_arguments)]
    async fn expand_pool(
        &self,
        app_type: &str,
        pool: &Provider,
        all_providers: &indexmap::IndexMap<String, Provider>,
        request_model: Option<&str>,
        selected_ids: &mut std::collections::HashSet<String>,
        total_providers: &mut usize,
        circuit_open_count: &mut usize,
        req: &RouteRequest<'_>,
        // §3.6 T5：规则命中时写入可读决策说明
        route_why: &mut Option<String>,
        excluded: &mut Vec<String>,
    ) -> Vec<Provider> {
        if !crate::services::route_pool::pool_matches_model(pool, request_model) {
            log::debug!(
                "[{app_type}] 路由分组 {} 跳过：模型 {:?} 不在其模型模式内",
                pool.id,
                request_model
            );
            excluded.push(format!(
                "{}（不提供 {}）",
                pool.name,
                request_model.unwrap_or("该模型")
            ));
            return Vec::new();
        }
        let mut members: Vec<Provider> = Vec::new();
        for mut spec in crate::services::route_pool::pool_members(pool) {
            let Some(mut member) = all_providers.get(&spec.lane).cloned() else {
                continue;
            };
            // 会话端选了具体模型（裸名或 rd/<组>/<模型>）：盖着别的模型
            // 戳的成员不参与——它会把请求静默改写成另一个模型。未盖戳成
            // 员=跟随请求透传，上游不支持时由故障转移兜底（目录判定只
            // 用于分组选择，不当成员级门槛）。request_model=None=
            // rd/<组> 整组别名，全成员入列（显式组选择语义）。
            if let Some(model) = request_model {
                if let Some(fixed) = spec.model.as_deref() {
                    if !crate::services::model_norm::same_model(fixed, model) {
                        excluded.push(format!("{}（成员模型 {fixed} ≠ {model}）", member.name));
                        continue;
                    }
                }
            }
            // R4：成员「自动」推理档 = 决策服务对本轮的强度判断；未配置/
            // 未判断到时回落为跟随请求（None）
            if spec.effort.as_deref() == Some("auto") {
                spec.effort = req.verdict.as_ref().and_then(|v| v.effort.clone());
            }
            if member.is_route_pool() {
                continue;
            }
            if !provider_supports_failover(app_type, &member) {
                excluded.push(format!("{}（不支持故障转移）", member.name));
                continue;
            }
            if !selected_ids.insert(member.id.clone()) {
                continue;
            }
            *total_providers += 1;
            let circuit_key = format!("{app_type}:{}", member.id);
            let breaker = self.get_or_create_circuit_breaker(&circuit_key).await;
            if breaker.is_available().await {
                // §3.1 T0：成员指定的 model/effort 打进克隆——排序口径
                //（effective_outbound_model）与转发改写共用此标记
                crate::services::route_pool::stamp_member_override(&mut member, &spec);
                members.push(member);
            } else {
                *circuit_open_count += 1;
                excluded.push(format!("{}（熔断中）", member.name));
            }
        }
        if members.len() > 1 {
            self.apply_pool_strategy(app_type, pool, &mut members, request_model)
                .await;
        }
        // §3.3 T2：规则只在用户一轮开始时判断一次，命中成员提到第一位，
        // 其余成员保持策略序在后方故障转移；同轮工具回传沿用记忆。
        if !members.is_empty() {
            if let Some(body) = req.body {
                let rules = crate::services::route_pool::pool_rules(pool);
                if !rules.is_empty() {
                    let mut facts = crate::proxy::route_rules::facts_of(
                        body,
                        req.conv_key
                            .as_deref()
                            .map(|k| self.turn_rules.last_input(k))
                            .unwrap_or(0),
                    );
                    // R4：意图条件事实来自决策服务对本轮的判断
                    facts.intent = req.verdict.as_ref().and_then(|v| v.intent.clone());
                    if let Some(dec) = self.turn_rules.decide(
                        &pool.id,
                        req.conv_key.as_deref(),
                        req.within_turn,
                        &rules,
                        &members,
                        &facts,
                    ) {
                        *route_why = Some(Self::describe_decision(pool, &rules, &dec, &members));
                        if dec.member_idx > 0 {
                            let m = members.remove(dec.member_idx);
                            members.insert(0, m);
                        }
                        log::debug!(
                            "[{app_type}] 路由规则命中: pool={} rule={:?} → {} {}{}",
                            pool.id,
                            dec.rule,
                            dec.member_key.0,
                            dec.member_key.1.as_deref().unwrap_or(""),
                            if dec.reused {
                                "（沿用本轮判断）"
                            } else {
                                ""
                            }
                        );
                    }
                }
            }
        }
        members
    }

    /// §3.3 T2 token 下限：上游结算的 input_tokens 回写会话键，
    /// 下轮规则评估取 max(体÷4, 该值)。
    pub fn note_turn_input(&self, conv_key: &str, input_tokens: u64) {
        self.turn_rules.note_input(conv_key, input_tokens);
    }

    /// 回退槽：当前供应商（Lane 一格；若它本身是分组则展开为 Pool 格）。
    /// 跳过熔断器检查——未接管/暂停/队列空时用户选的就是它。
    #[allow(clippy::too_many_arguments)]
    async fn push_current_slot(
        &self,
        app_type: &str,
        current: Option<&Provider>,
        all_providers: &indexmap::IndexMap<String, Provider>,
        req: &RouteRequest<'_>,
        slots: &mut Vec<RouteSlot>,
        total_providers: &mut usize,
        circuit_open_count: &mut usize,
        route_why: &mut Option<String>,
        excluded: &mut Vec<String>,
    ) {
        let Some(current) = current else {
            return;
        };
        if current.is_route_pool() {
            let mut ids = std::collections::HashSet::new();
            let members = self
                .expand_pool(
                    app_type,
                    current,
                    all_providers,
                    req.request_model,
                    &mut ids,
                    total_providers,
                    circuit_open_count,
                    req,
                    route_why,
                    excluded,
                )
                .await;
            if !members.is_empty() {
                slots.push(RouteSlot::Pool(members));
            }
        } else {
            *total_providers = 1;
            slots.push(RouteSlot::Lane(Box::new(current.clone())));
        }
    }

    /// R2（对齐 magpie GroupFor）：裸模型 → 命中的用户分组。
    /// 命中条件：分组模型模式（poolModels glob）放行 + 至少一个成员提供
    /// 该模型——成员指定模型归一后相等，或未指定且该线路目录提供它。
    /// 多个分组命中时按分组名序取靠前（与列表展示同序）；自动组
    ///（poolAuto 标记）不参与——它已派生化。
    fn find_pool_for_model<'a>(
        app_type: &str,
        model: &str,
        all_providers: &'a indexmap::IndexMap<String, Provider>,
        relay_map: &std::collections::HashMap<String, &crate::relay::RelayGroupModels>,
    ) -> Option<&'a Provider> {
        let norm = crate::services::model_norm::normalize_model(model);
        let same = |id: &str| crate::services::model_norm::normalize_model(id) == norm;
        let mut pools: Vec<&Provider> = all_providers
            .values()
            .filter(|p| p.is_route_pool() && !crate::services::route_templates::is_auto_pool(p))
            .collect();
        pools.sort_by(|a, b| a.name.cmp(&b.name));
        pools.into_iter().find(|pool| {
            if !crate::services::route_pool::pool_matches_model(pool, Some(model)) {
                return false;
            }
            crate::services::route_pool::pool_members(pool)
                .iter()
                .any(|m| match &m.model {
                    Some(fixed) => crate::services::model_norm::same_model(fixed, model),
                    None => all_providers.get(&m.lane).is_some_and(|lane| {
                        crate::services::route_templates::offered_model_ids(
                            app_type, lane, relay_map,
                        )
                        .iter()
                        .any(|id| same(id))
                    }),
                })
        })
    }

    /// §3.6 T5：把规则决策转成一句可读说明（最近请求回放
    /// 「为什么用这个模型」）。规则条件用中文词，成员为「线路·模型」。
    fn describe_decision(
        pool: &Provider,
        rules: &[crate::proxy::route_rules::RouteRule],
        dec: &crate::proxy::route_rules::RuleDecision,
        members: &[Provider],
    ) -> String {
        let member_desc = {
            let name = members
                .get(dec.member_idx)
                .map(|m| m.name.as_str())
                .unwrap_or(dec.member_key.0.as_str());
            match &dec.member_key.1 {
                Some(model) => format!("{name}·{model}"),
                None => name.to_string(),
            }
        };
        if dec.reused {
            return format!("组「{}」同轮回传·沿用本轮判断→{}", pool.name, member_desc);
        }
        let cond = dec
            .rule
            .and_then(|i| rules.get(i))
            .map(Self::describe_rule_cond)
            .unwrap_or_default();
        if cond.is_empty() {
            format!("组「{}」→{}", pool.name, member_desc)
        } else {
            format!("组「{}」规则:{}→{}", pool.name, cond, member_desc)
        }
    }

    /// 规则条件的可读词（多条件 AND 用 + 连接）。
    fn describe_rule_cond(r: &crate::proxy::route_rules::RouteRule) -> String {
        let mut parts: Vec<String> = Vec::new();
        if r.compact {
            parts.push("压缩".to_string());
        }
        if r.images {
            parts.push("带图".to_string());
        }
        if let Some(e) = &r.effort {
            parts.push(if e == "on" {
                "带推理强度".to_string()
            } else {
                format!("推理≥{e}")
            });
        }
        if let Some(e) = &r.effort_max {
            parts.push(format!("推理≤{e}"));
        }
        if let Some(t) = r.tokens {
            parts.push(format!("上下文≥{}k", t / 1000));
        }
        parts.join("+")
    }

    /// 分组内策略：成员子列表独立排序；rotate/weight 游标按分组隔离
    ///（游标 key 加 pool 前缀，不与应用级共用）。
    async fn apply_pool_strategy(
        &self,
        app_type: &str,
        pool: &Provider,
        members: &mut Vec<Provider>,
        model: Option<&str>,
    ) {
        let pool_key = format!("{app_type}:pool:{}", pool.id);
        match crate::services::route_pool::pool_strategy(pool).as_str() {
            // pool_strategy() 已把存量 usage/fast/sticky 归一为 smart
            "rotate" => self.apply_rotate(&pool_key, members).await,
            "weight" => self.apply_weight(&pool_key, members).await,
            "smart" => self.apply_smart(app_type, members, model).await,
            _ => {}
        }
    }

    /// §8.2 smart 策略：先按余量分三档（耗尽沉底、偏低靠后），
    /// 同档内依次比较：Codex 官方最大窗口重置时间 → 分组倍率（10%桶）→
    /// 首字节衰减平均（20%桶）→ 队列原序。
    /// 档0且无首字节测量值的线路每 20 个请求被探测一次（提到第一位）。
    /// 无信号读数的线路视为档0+中性比较键，不受惩罚。
    async fn apply_smart(
        &self,
        app_type: &str,
        providers: &mut Vec<Provider>,
        model: Option<&str>,
    ) {
        if providers.len() < 2 {
            return;
        }
        use crate::proxy::route_signals::{first_byte_faster, is_slow, ratio_cheaper, SmartBand};
        let model_key = model.unwrap_or("").to_string();
        let sigs: Vec<_> = providers
            .iter()
            .map(|p| self.lane_signals(app_type, p, model))
            .collect();

        // §8.2 r2 第二层：速度分档（按本次请求的模型取真实测量值）。
        // D3：rd/ 别名下各成员实发模型不同——每条线路只和同模型的
        // 候选比快慢（最快参照 = 同实发模型候选的最快读数）。
        let emodels: Vec<String> = providers
            .iter()
            .map(|p| super::providers::effective_outbound_model(app_type, p, &model_key))
            .collect();
        let speed_tier = |i: usize| -> u8 {
            match sigs[i].first_byte_ms {
                Some(avg) => {
                    let fastest = emodels
                        .iter()
                        .zip(sigs.iter())
                        .filter(|(m, _)| **m == emodels[i])
                        .filter_map(|(_, s)| s.first_byte_ms)
                        .reduce(f64::min);
                    if is_slow(avg, fastest) {
                        2 // 慢档
                    } else {
                        0 // 快档
                    }
                }
                None => 1, // 未知档
            }
        };

        let mut indexed: Vec<usize> = (0..providers.len()).collect();
        indexed.sort_by(|&i, &j| {
            let (a, b) = (&sigs[i], &sigs[j]);
            a.band
                .rank()
                .cmp(&b.band.rank())
                // 第二层：速度档 快→未知→慢
                .then_with(|| speed_tier(i).cmp(&speed_tier(j)))
                // 第三层-1：Codex 官方最大窗口重置早的优先；同小时重置比较下一级窗口
                .then_with(|| match (a.codex_windows, b.codex_windows) {
                    (Some((x, _)), Some((y, _))) => {
                        let c = (x / 3600).cmp(&(y / 3600));
                        if c != std::cmp::Ordering::Equal {
                            return c;
                        }
                        let na = a.codex_windows.and_then(|(_, n)| n).unwrap_or(i64::MAX);
                        let nb = b.codex_windows.and_then(|(_, n)| n).unwrap_or(i64::MAX);
                        na.cmp(&nb)
                    }
                    (Some(_), None) => std::cmp::Ordering::Less,
                    (None, Some(_)) => std::cmp::Ordering::Greater,
                    (None, None) => std::cmp::Ordering::Equal,
                })
                // 第三层-2：分组倍率相差不到 10% 视为相同；无读数视为中性
                .then_with(|| match (a.group_ratio, b.group_ratio) {
                    (Some(x), Some(y)) => {
                        if ratio_cheaper(x, y) {
                            std::cmp::Ordering::Less
                        } else if ratio_cheaper(y, x) {
                            std::cmp::Ordering::Greater
                        } else {
                            std::cmp::Ordering::Equal
                        }
                    }
                    _ => std::cmp::Ordering::Equal,
                })
                // 第三层-3：首字节衰减平均（只用真实请求测量——§5.10 r3
                // 后台探测走模型列表，不产生速度样本），相差不到 20% 视为相同
                .then_with(|| match (a.first_byte_ms, b.first_byte_ms) {
                    (Some(x), Some(y)) => {
                        if first_byte_faster(x, y) {
                            std::cmp::Ordering::Less
                        } else if first_byte_faster(y, x) {
                            std::cmp::Ordering::Greater
                        } else {
                            std::cmp::Ordering::Equal
                        }
                    }
                    _ => std::cmp::Ordering::Equal,
                })
        });
        let result: Vec<Provider> = indexed.iter().map(|&i| providers[i].clone()).collect();
        *providers = result;

        // §8.2 探测：每 20 个请求把一条"档0且无测量值"的线路提到第一位一次
        if self.route_signals.should_explore(app_type) {
            let sigs: Vec<_> = providers
                .iter()
                .map(|p| self.lane_signals(app_type, p, model))
                .collect();
            if let Some(pos) = sigs
                .iter()
                .position(|s| s.band == SmartBand::HasMargin && s.first_byte_ms.is_none())
            {
                if pos > 0 {
                    let p = providers.remove(pos);
                    providers.insert(0, p);
                }
            }
        }
    }

    /// §8.4 默认策略：`routing_smart_default=off` 内部开关关闭时回 order。
    fn default_strategy(&self) -> &'static str {
        match self
            .db
            .get_setting("routing_smart_default")
            .ok()
            .flatten()
            .as_deref()
        {
            Some("off") => "order",
            _ => "smart",
        }
    }

    /// §8.4/D5：sticky/fast/usage 迁移为 smart；未知值回 order。
    fn normalize_strategy(&self, strategy: &str) -> String {
        match strategy {
            "sticky" | "fast" | "usage" => "smart".to_string(),
            "smart" | "order" | "rotate" | "weight" => strategy.to_string(),
            _ => self.default_strategy().to_string(),
        }
    }

    /// §8.4 一次性迁移（flag: routing_strategy_migrated_v2:{app}）：
    /// - 缺省 → smart
    /// - "order" 且没有 user_set 标记 → smart
    /// - sticky/fast/usage → smart
    /// - 其余保留 + 补 user_set=1（非缺省即用户选择）
    /// - 迁移前备份原值到 routing_strategy_backup:{app}；删除 routing_sink:{app}
    /// - routing_smart_default=off 时整段跳过（§10.1 回退开关）
    fn migrate_routing_strategies(&self) {
        if self.default_strategy() == "order" {
            return;
        }
        use crate::app_config::AppType;
        for app in AppType::all().filter(|a| a.supports_local_proxy()) {
            let app = app.as_str();
            if self
                .db
                .get_setting(&format!("routing_strategy_migrated_v2:{app}"))
                .ok()
                .flatten()
                .is_some()
            {
                continue;
            }
            let key = format!("routing_strategy:{app}");
            let old = self.db.get_setting(&key).ok().flatten();
            if let Some(v) = &old {
                let _ = self
                    .db
                    .set_setting(&format!("routing_strategy_backup:{app}"), v);
            }
            let user_set = self
                .db
                .get_setting(&format!("routing_strategy_user_set:{app}"))
                .ok()
                .flatten()
                .is_some();
            let migrated = match old.as_deref() {
                None => Some("smart".to_string()),
                Some("order") if !user_set => Some("smart".to_string()),
                Some("sticky") | Some("fast") | Some("usage") => Some("smart".to_string()),
                Some(v @ ("smart" | "rotate" | "weight")) => {
                    let _ = self
                        .db
                        .set_setting(&format!("routing_strategy_user_set:{app}"), "1");
                    Some(v.to_string())
                }
                Some(_) => None,
            };
            if let Some(v) = migrated {
                let _ = self.db.set_setting(&key, &v);
            }
            let _ = self.db.delete_setting(&format!("routing_sink:{app}"));
            let _ = self
                .db
                .set_setting(&format!("routing_strategy_migrated_v2:{app}"), "1");
        }
    }

    /// §8.1 每应用一次：用近 24h 尝试记录重建首字节衰减平均。
    pub(crate) fn ensure_signals_rebuilt(&self, app_type: &str) {
        {
            let rebuilt = self
                .signals_rebuilt
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if rebuilt.contains(app_type) {
                return;
            }
        }
        let now_epoch = chrono::Utc::now().timestamp();
        let since = now_epoch - 86_400;
        // §8.1 r2：尝试表（含首包超时样本）+ 请求日志 attempts=1 兜底合并
        let mut rows = self
            .db
            .attempt_first_byte_samples(app_type, since)
            .unwrap_or_default();
        if let Ok(extra) = self.db.request_log_first_byte_samples(app_type, since) {
            rows.extend(
                extra
                    .into_iter()
                    .map(|(_rid, pid, m, ms, ts)| (pid, m, ms, ts)),
            );
        }
        self.route_signals.rebuild_first_byte(&rows);

        // §5.1 r2：用最近 30 分钟的最后一次尝试重建休息表与慢启动计数。
        // 休息键与写入侧一致：ModelUnavailable/SlowStart 按模型粒度，其余按线路。
        let rest_since = now_epoch - 1800;
        if let Ok(attempts) = self.db.attempt_rest_rebuild_rows(app_type, rest_since) {
            use crate::proxy::rest::{FailClass, RestKey};
            use std::time::{Duration, Instant};
            let now = Instant::now();
            // 按 (lane, model-scope) 取最后一次尝试；键 = (provider_id, model_scope)
            type LastAttempt =
                std::collections::HashMap<(String, Option<String>), (String, Option<String>, i64)>;
            let mut last: LastAttempt = std::collections::HashMap::new();
            for (pid, model, outcome, eclass, started) in &attempts {
                let scope = match eclass.as_deref().and_then(FailClass::parse) {
                    Some(FailClass::ModelUnavailable) | Some(FailClass::SlowStart) => {
                        Some(model.clone())
                    }
                    _ => None,
                };
                last.insert(
                    (pid.clone(), scope),
                    (outcome.clone(), eclass.clone(), *started),
                );
            }
            for ((pid, scope), (outcome, eclass, started)) in last {
                let class = match eclass.as_deref().and_then(FailClass::parse) {
                    Some(c) => c,
                    None => continue,
                };
                if outcome != "failure" {
                    continue;
                }
                let age = Duration::from_secs((now_epoch - started).max(0) as u64);
                self.rest_table.rebuild_failure(
                    RestKey {
                        app_type: app_type.to_string(),
                        provider_id: pid,
                        model: scope,
                    },
                    class,
                    age,
                    now,
                );
            }
            // 慢启动计数重建：窗口内成功、但首字节满足慢档条件的样本数。
            // 第 4 轮 D1：慢档只剩相对条件——最快参照用刚重建的首字节
            // 信号（同模型全量最快均值）。
            let samples = self
                .db
                .attempt_first_byte_samples(app_type, rest_since)
                .unwrap_or_default();
            for (pid, model, ms, started) in samples {
                let fastest = self
                    .route_signals
                    .fastest_avg_for_model(&model, std::iter::empty());
                if crate::proxy::route_signals::is_slow(ms as f64, fastest) {
                    let key = RestKey {
                        app_type: app_type.to_string(),
                        provider_id: pid,
                        model: Some(model),
                    };
                    let age = Duration::from_secs((now_epoch - started).max(0) as u64);
                    let cur = self.rest_table.slow_count(&key);
                    self.rest_table.rebuild_slow_count(key, cur + 1, age, now);
                }
            }
        }
        self.signals_rebuilt
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(app_type.to_string());
    }

    /// §8.1 单线路信号快照（r2：首字节按 线路+模型 取）
    fn lane_signals(
        &self,
        app_type: &str,
        provider: &Provider,
        model: Option<&str>,
    ) -> crate::proxy::route_signals::LaneSignals {
        use crate::proxy::route_signals::{RouteSignals, SmartBand};
        let mut band = SmartBand::HasMargin;
        let mut codex_windows = None;
        if super::providers::is_codex_official_provider(provider) {
            if let Some(cache) = &self.usage_cache {
                if let Some((b, w)) = RouteSignals::codex_official_signal(cache, provider) {
                    band = b;
                    codex_windows = Some(w);
                }
            }
        } else if let Some(cache) = &self.usage_cache {
            band = RouteSignals::balance_band(cache, app_type, &provider.id);
        }
        crate::proxy::route_signals::LaneSignals {
            // D3：按"这条线路实际会发出的模型"取信号（rd/ 别名 → 上游模型）
            first_byte_ms: self.route_signals.first_byte_avg(
                &provider.id,
                &super::providers::effective_outbound_model(
                    app_type,
                    provider,
                    model.unwrap_or(""),
                ),
            ),
            group_ratio: RouteSignals::group_ratio(&self.db, &provider.id),
            band,
            codex_windows,
        }
    }

    /// rotate 策略：每次请求整体左移一位，轮转首选。
    async fn apply_rotate(&self, app_type: &str, providers: &mut [Provider]) {
        if providers.len() < 2 {
            return;
        }
        let n = self.next_rotate_cursor(app_type).await % providers.len();
        providers.rotate_left(n);
    }

    /// §8.3 weight：平滑加权轮询（NGINX 算法）。
    /// 每条线路 current += weight，current 最大的提首选并 -= 总权重；
    /// 休息中的线路不参与本轮；其余保持队列原序作故障转移候选。
    /// 本轮首选记入 last_weight_pick（亲和改道时把扣除转移给实际回答者）。
    async fn apply_weight(&self, app_type: &str, providers: &mut Vec<Provider>) {
        if providers.len() < 2 {
            return;
        }
        let weights: Vec<i64> = providers
            .iter()
            .map(|p| {
                self.read_setting(&format!("routing_weight:{}", p.id))
                    .and_then(|v| v.parse::<i64>().ok())
                    .unwrap_or(1)
                    .clamp(0, MAX_WEIGHT as i64)
            })
            .collect();
        let total: i64 = weights.iter().sum();
        if total <= 0 {
            return;
        }
        let mut state = self
            .weight_current
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let currents = state.entry(app_type.to_string()).or_default();
        let ids: HashSet<String> = providers.iter().map(|p| p.id.clone()).collect();
        currents.retain(|pid, _| ids.contains(pid));

        let mut best: Option<usize> = None;
        let mut best_current = i64::MIN;
        for (i, p) in providers.iter().enumerate() {
            if self.is_resting(app_type, &p.id) {
                continue;
            }
            let cur = currents.entry(p.id.clone()).or_insert(0);
            *cur += weights[i];
            if *cur > best_current {
                best_current = *cur;
                best = Some(i);
            }
        }
        let Some(winner) = best else {
            return;
        };
        if let Some(cur) = currents.get_mut(&providers[winner].id) {
            *cur -= total;
        }
        drop(state);
        self.last_weight_pick
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(app_type.to_string(), (providers[winner].id.clone(), total));
        if winner > 0 {
            let p = providers.remove(winner);
            providers.insert(0, p);
        }
    }

    /// §8.3 亲和把请求钉到非首选线路时，本轮扣除转移到实际回答者：
    /// SWRR 胜方退回 total，被钉住的线路承担扣除。
    fn weight_transfer_pick(&self, app_type: &str, pinned_id: &str) {
        let last = self
            .last_weight_pick
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(app_type)
            .cloned();
        let Some((pick, total)) = last else { return };
        if pick == pinned_id {
            return;
        }
        let mut state = self
            .weight_current
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(currents) = state.get_mut(app_type) {
            if let Some(c) = currents.get_mut(&pick) {
                *c += total;
            }
            if let Some(c) = currents.get_mut(pinned_id) {
                *c -= total;
            }
        }
        self.last_weight_pick
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(app_type.to_string(), (pinned_id.to_string(), total));
    }

    /// §7 亲和层：命中会话记录时把该线路提至队首（与策略无关）。
    /// - 记录中的线路已不在候选（队列/模型约束）→ 删除记录
    /// - 在线但休息中 → 不粘，保留记录
    /// - 同一轮内（工具结果）总是粘住；跨轮需上轮缓存 ≥1024 token 且在冷却窗内
    fn apply_affinity(&self, req: &RouteRequest<'_>, candidates: &mut Vec<Provider>) {
        let Some(key) = req.conv_key.as_deref() else {
            return;
        };
        let Some(rec) = self.affinity.get(key) else {
            return;
        };
        let Some(pos) = candidates.iter().position(|p| p.id == rec.provider_id) else {
            self.affinity.remove(key);
            return;
        };
        if self.is_resting(req.app_type, &rec.provider_id) {
            return;
        }
        if !req.within_turn {
            // r2/§7.2：被粘线路在本模型上处于慢档、或刚记了一次慢启动——
            // 本次不粘并删除记录，交给 smart 重新选。同一轮内仍粘住（上面已放行）。
            // D3：rd/ 别名下按被钉线路的实发模型判定，最快参照只取同模型候选。
            let req_model = req.request_model.unwrap_or("");
            let pinned_model = super::providers::effective_outbound_model(
                req.app_type,
                &candidates[pos],
                req_model,
            );
            let slow_key = crate::proxy::rest::RestKey {
                app_type: req.app_type.to_string(),
                provider_id: rec.provider_id.clone(),
                model: Some(pinned_model.clone()),
            };
            let mut fastest: Option<f64> = None;
            for p in candidates.iter() {
                let m = super::providers::effective_outbound_model(req.app_type, p, req_model);
                if m != pinned_model {
                    continue;
                }
                if let Some(avg) = self.route_signals.first_byte_avg(&p.id, &m) {
                    fastest = Some(fastest.map_or(avg, |f: f64| f.min(avg)));
                }
            }
            let pinned_slow = self.rest_table.slow_count(&slow_key) > 0
                || self
                    .route_signals
                    .first_byte_avg(&rec.provider_id, &pinned_model)
                    .is_some_and(|avg| crate::proxy::route_signals::is_slow(avg, fastest));
            if pinned_slow {
                self.affinity.remove(key);
                return;
            }
            // taken_over（换线接管）无视缓存门槛粘一轮
            if !rec.taken_over {
                let cooldown = if super::providers::is_codex_official_provider(&candidates[pos]) {
                    crate::proxy::affinity::CODEX_OFFICIAL_COOLDOWN
                } else {
                    crate::proxy::affinity::DEFAULT_COOLDOWN
                };
                if !(rec.last_cache_tokens >= crate::proxy::affinity::MIN_CACHE_TOKENS
                    && rec.last_at.elapsed() < cooldown)
                {
                    return;
                }
            }
        }
        let taken_over = rec.taken_over;
        let pinned = candidates.remove(pos);
        let pinned_id = pinned.id.clone();
        candidates.insert(0, pinned);
        if taken_over {
            // 标记只管一轮：本轮用它粘住后即消费
            self.affinity.consume_takeover(key);
        }
        self.weight_transfer_pick(req.app_type, &pinned_id);
    }

    /// 休息排序（§5.4）：返回带状态的候选列表。
    /// ready 在前保持顺序（CandidateState::Ready）；休息中的候选只保留
    /// until 最早的一条作为探测线路（CandidateState::Probe）。
    /// 限流排序：曾被限流的 ready 线路按 seq 排到未限流过的 ready 之后
    /// （rotate/weight 策略下不启用，与 magpie 一致）。
    /// ready 为空且只有一条候选时，照常尝试这一条（标记 Probe）。
    /// 返回（候选列表, 被休息排除的线路原因）。休息线路中仅 until
    /// 最早的一条保留为 Probe 候选，其余剔除并把原因带出（U12）。
    async fn apply_rest_ordering(
        &self,
        app_type: &str,
        providers: Vec<Provider>,
        model: Option<&str>,
    ) -> (Vec<(Provider, CandidateState)>, Vec<String>) {
        use crate::proxy::rest::RestKey;
        let snap = self.rest_table.snapshot();
        if snap.is_empty() {
            return (
                providers
                    .into_iter()
                    .map(|p| (p, CandidateState::Ready))
                    .collect(),
                Vec::new(),
            );
        }
        // §5.9：休息对本次请求生效 = 整条线路在休（model=None）
        // 或该线路+本模型在休（model=Some）
        let lane_key = |p: &Provider| RestKey {
            app_type: app_type.to_string(),
            provider_id: p.id.clone(),
            model: None,
        };
        let model_key = |p: &Provider| RestKey {
            app_type: app_type.to_string(),
            provider_id: p.id.clone(),
            // D3：休息键用线路实发模型（rd/ 别名 → 该成员的上游模型）
            model: model.map(|m| super::providers::effective_outbound_model(app_type, p, m)),
        };
        let resting_until = |p: &Provider, now: Instant| -> Option<Instant> {
            let a = snap.get(&lane_key(p)).map(|e| e.until);
            let b = snap.get(&model_key(p)).map(|e| e.until);
            [a, b].into_iter().flatten().filter(|u| *u > now).max()
        };
        let now = Instant::now();
        if providers.len() <= 1 {
            return (
                providers
                    .into_iter()
                    .map(|p| {
                        let state = if resting_until(&p, now).is_some() {
                            CandidateState::Probe
                        } else {
                            CandidateState::Ready
                        };
                        (p, state)
                    })
                    .collect(),
                Vec::new(),
            );
        }
        let mut ready = Vec::with_capacity(providers.len());
        let mut resting: Vec<(Provider, Instant)> = Vec::new();
        for p in providers.into_iter() {
            match resting_until(&p, now) {
                Some(until) => resting.push((p, until)),
                None => ready.push((p, CandidateState::Ready)),
            }
        }
        // resting 只保留 until 最早的一条（并列取排在前面的）放在 ready 后做探测；
        // 其余剔除并把「休息至 HH:MM」写进排除原因（U12）。
        if !resting.is_empty() {
            let soonest_idx = resting
                .iter()
                .enumerate()
                .min_by_key(|(idx, (_, until))| (*until, *idx))
                .map(|(idx, _)| idx)
                .unwrap_or(0);
            ready.push((resting.swap_remove(soonest_idx).0, CandidateState::Probe));
        }
        let excluded = resting
            .into_iter()
            .map(|(p, until)| {
                let wall = std::time::SystemTime::now() + until.saturating_duration_since(now);
                let hhmm = chrono::DateTime::<chrono::Local>::from(wall).format("%H:%M");
                format!("{}（休息至 {hhmm}）", p.name)
            })
            .collect();
        (ready, excluded)
    }

    /// 限流排序（§5.4）：曾被限流（含已恢复）的线路排后，seq 越大越靠后。
    /// S1-4：在亲和之前执行——亲和随后把粘住的会话提回头。
    fn apply_rate_limit_ordering(&self, app_type: &str, providers: &mut [Provider]) {
        use crate::proxy::rest::{FailClass, RestKey};
        let snap = self.rest_table.snapshot();
        providers.sort_by_key(|p| {
            snap.get(&RestKey {
                app_type: app_type.to_string(),
                provider_id: p.id.clone(),
                model: None,
            })
            .filter(|e| e.class == FailClass::RateLimit)
            .map(|e| e.seq)
            .unwrap_or(0)
        });
    }

    async fn next_rotate_cursor(&self, app_type: &str) -> usize {
        let mut map = self.rotate_cursors.write().await;
        let cursor = map.entry(app_type.to_string()).or_insert(0);
        *cursor = cursor.wrapping_add(1);
        *cursor - 1
    }

    /// 手动解除休息（UI "立即重试"）。前端命令名不变。
    /// S1-3：清该线路下全部休息条目（整条 + 各模型作用域）与慢启动计数。
    pub async fn unrest_provider(&self, app_type: &str, provider_id: &str) {
        self.rest_table.clear_provider(app_type, provider_id);
    }

    /// 休息引擎内部开关（不在界面显示）：`settings.routing_rest_engine=off`
    /// 时跳过休息排序与休息记录，退回旧行为。默认 on。
    pub fn rest_engine_enabled(&self) -> bool {
        self.db
            .get_setting("routing_rest_engine")
            .ok()
            .flatten()
            .as_deref()
            != Some("off")
    }

    /// 该线路当前是否在休息（§5.5 探测线路超时判定用）
    pub fn is_resting(&self, app_type: &str, provider_id: &str) -> bool {
        let key = crate::proxy::rest::RestKey {
            app_type: app_type.to_string(),
            provider_id: provider_id.to_string(),
            model: None,
        };
        self.rest_table.view(&key, Instant::now()).is_some()
    }

    /// 当前仍在休息的线路视图（UI "休息至 HH:MM（原因）"）。
    pub fn resting_provider_views(
        &self,
        app_type: &str,
    ) -> Vec<(String, crate::proxy::rest::RestView)> {
        let now = Instant::now();
        self.rest_table
            .snapshot()
            .into_iter()
            .filter(|(key, _)| key.app_type == app_type)
            .filter_map(|(key, _)| {
                self.rest_table
                    .view(&key, now)
                    .map(|v| (key.provider_id, v))
            })
            .collect()
    }

    /// 读 settings KV（供 forwarder 读 pii_mode 等轻量配置）。
    pub(crate) fn read_setting(&self, key: &str) -> Option<String> {
        self.db.get_setting(key).ok().flatten()
    }

    /// 「自动检测代理已降级直连」的冷却期时长（秒）。
    /// 冷却内重启跳过系统代理检测直接直连；到期后重新检测（代理可能已自愈）。
    /// 自动代理降级冷却期：30 分钟（§5.6，由设计稿 4.3 修订，原为 1 小时）
    pub const AUTO_PROXY_BYPASS_SECS: i64 = 30 * 60;
    pub const AUTO_PROXY_BYPASS_KEY: &'static str = "auto_proxy_bypass_until";

    /// 持久化自动代理降级冷却截止时间（epoch 秒）。内存态降级标记重启即丢，
    /// 落盘让下次启动直接绕开坏代理跳，而不是再付一整轮传输层失败的学费。
    pub fn mark_auto_proxy_bypass(&self) {
        let until = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0)
            + Self::AUTO_PROXY_BYPASS_SECS;
        if let Err(e) = self
            .db
            .set_setting(Self::AUTO_PROXY_BYPASS_KEY, &until.to_string())
        {
            log::warn!("[GlobalProxy] 降级冷却期落盘失败: {e}");
        }
    }

    /// 记录会话 → provider 钉住关系（forwarder 在请求成功后调用）。    /// 请求执行前获取熔断器“放行许可”
    ///
    /// - Closed：直接放行
    /// - Open：超时到达后切到 HalfOpen 并放行一次探测
    /// - HalfOpen：按限流规则放行探测
    ///
    /// 注意：调用方必须在请求结束后通过 `record_result()` 释放 HalfOpen 名额，
    /// 否则会导致该 Provider 长时间无法进入探测状态。
    pub async fn allow_provider_request(&self, provider_id: &str, app_type: &str) -> AllowResult {
        let circuit_key = format!("{app_type}:{provider_id}");
        let breaker = self.get_or_create_circuit_breaker(&circuit_key).await;
        breaker.allow_request().await
    }

    /// 记录供应商请求结果
    pub async fn record_result(
        &self,
        provider_id: &str,
        app_type: &str,
        used_half_open_permit: bool,
        success: bool,
        error_msg: Option<String>,
    ) -> Result<(), AppError> {
        // 1. 按应用独立获取熔断器配置
        let failure_threshold = match self.db.get_proxy_config_for_app(app_type).await {
            Ok(app_config) => app_config.circuit_failure_threshold,
            Err(_) => 5, // 默认值
        };

        // 2. 更新熔断器状态
        let circuit_key = format!("{app_type}:{provider_id}");
        let breaker = self.get_or_create_circuit_breaker(&circuit_key).await;

        if success {
            breaker.record_success(used_half_open_permit).await;
        } else {
            breaker.record_failure(used_half_open_permit).await;
        }

        // 3. 更新数据库健康状态（使用配置的阈值）
        self.db
            .update_provider_health_with_threshold(
                provider_id,
                app_type,
                success,
                error_msg.clone(),
                failure_threshold,
            )
            .await?;

        Ok(())
    }

    /// 重置熔断器（手动恢复）
    pub async fn reset_circuit_breaker(&self, circuit_key: &str) {
        let breakers = self.circuit_breakers.read().await;
        if let Some(breaker) = breakers.get(circuit_key) {
            breaker.reset().await;
        }
    }

    /// 重置指定供应商的熔断器
    pub async fn reset_provider_breaker(&self, provider_id: &str, app_type: &str) {
        let circuit_key = format!("{app_type}:{provider_id}");
        self.reset_circuit_breaker(&circuit_key).await;
    }

    /// 仅释放 HalfOpen permit，不影响健康统计（neutral 接口）
    ///
    /// 用于整流器等场景：请求结果不应计入 Provider 健康度，
    /// 但仍需释放占用的探测名额，避免 HalfOpen 状态卡死
    pub async fn release_permit_neutral(
        &self,
        provider_id: &str,
        app_type: &str,
        used_half_open_permit: bool,
    ) {
        if !used_half_open_permit {
            return;
        }
        let circuit_key = format!("{app_type}:{provider_id}");
        let breaker = self.get_or_create_circuit_breaker(&circuit_key).await;
        breaker.release_half_open_permit();
    }

    /// 更新所有熔断器的配置（热更新）
    pub async fn update_all_configs(&self, config: CircuitBreakerConfig) {
        let breakers = self.circuit_breakers.read().await;
        for breaker in breakers.values() {
            breaker.update_config(config.clone()).await;
        }
    }

    /// 更新指定应用已创建熔断器的配置（热更新）
    pub async fn update_app_configs(&self, app_type: &str, config: CircuitBreakerConfig) {
        let prefix = format!("{app_type}:");
        let breakers = self.circuit_breakers.read().await;
        for (key, breaker) in breakers.iter() {
            if key.starts_with(&prefix) {
                breaker.update_config(config.clone()).await;
            }
        }
    }

    /// 获取熔断器状态（路由实况视图使用）
    pub async fn get_circuit_breaker_stats(
        &self,
        provider_id: &str,
        app_type: &str,
    ) -> Option<crate::proxy::circuit_breaker::CircuitBreakerStats> {
        let circuit_key = format!("{app_type}:{provider_id}");
        let breakers = self.circuit_breakers.read().await;

        if let Some(breaker) = breakers.get(&circuit_key) {
            Some(breaker.get_stats().await)
        } else {
            None
        }
    }

    /// 获取或创建熔断器
    async fn get_or_create_circuit_breaker(&self, key: &str) -> Arc<CircuitBreaker> {
        // 先尝试读锁获取
        {
            let breakers = self.circuit_breakers.read().await;
            if let Some(breaker) = breakers.get(key) {
                return breaker.clone();
            }
        }

        // 如果不存在，获取写锁创建
        let mut breakers = self.circuit_breakers.write().await;

        // 双重检查，防止竞争条件
        if let Some(breaker) = breakers.get(key) {
            return breaker.clone();
        }

        // 从 key 中提取 app_type (格式: "app_type:provider_id")
        let app_type = key.split(':').next().unwrap_or("claude");

        // 按应用独立读取熔断器配置
        let config = match self.db.get_proxy_config_for_app(app_type).await {
            Ok(app_config) => crate::proxy::circuit_breaker::CircuitBreakerConfig {
                failure_threshold: app_config.circuit_failure_threshold,
                success_threshold: app_config.circuit_success_threshold,
                timeout_seconds: app_config.circuit_timeout_seconds as u64,
                error_rate_threshold: app_config.circuit_error_rate_threshold,
                min_requests: app_config.circuit_min_requests,
            },
            Err(_) => crate::proxy::circuit_breaker::CircuitBreakerConfig::default(),
        };

        let breaker = Arc::new(CircuitBreaker::new(config));
        breakers.insert(key.to_string(), breaker.clone());

        breaker
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::Database;
    use crate::provider::{AuthBinding, AuthBindingSource, ProviderMeta};
    use crate::services::subscription::{CredentialStatus, QuotaTier, SubscriptionQuota};
    use crate::services::usage_cache::UsageCache;
    use serde_json::json;
    use serial_test::serial;
    use std::env;
    use tempfile::TempDir;

    fn managed_codex_official(id: &str, account_id: &str) -> Provider {
        let mut provider = ambient_codex_official(id);
        provider.meta.as_mut().expect("meta").auth_binding = Some(AuthBinding {
            source: AuthBindingSource::ManagedAccount,
            auth_provider: Some("codex_oauth".to_string()),
            account_id: Some(account_id.to_string()),
        });
        provider
    }

    /// 未绑定具体账号的环境卡（跟随 CLI 当前登录，身份动态）
    fn ambient_codex_official(id: &str) -> Provider {
        let mut provider = Provider::with_id(
            id.to_string(),
            "OpenAI Official".to_string(),
            json!({ "auth": {}, "config": "" }),
            None,
        );
        provider.category = Some("official".to_string());
        provider.meta = Some(ProviderMeta {
            provider_type: Some("codex_oauth".to_string()),
            auth_binding: None,
            ..Default::default()
        });
        provider
    }

    struct TempHome {
        #[allow(dead_code)]
        dir: TempDir,
        original_home: Option<String>,
        original_userprofile: Option<String>,
        original_test_home: Option<String>,
    }

    impl TempHome {
        fn new() -> Self {
            let dir = TempDir::new().expect("failed to create temp home");
            let original_home = env::var("HOME").ok();
            let original_userprofile = env::var("USERPROFILE").ok();
            let original_test_home = env::var("RELAYDESK_TEST_HOME").ok();

            env::set_var("HOME", dir.path());
            env::set_var("USERPROFILE", dir.path());
            env::set_var("RELAYDESK_TEST_HOME", dir.path());
            crate::settings::reload_settings().expect("reload settings");

            Self {
                dir,
                original_home,
                original_userprofile,
                original_test_home,
            }
        }
    }

    impl Drop for TempHome {
        fn drop(&mut self) {
            match &self.original_home {
                Some(value) => env::set_var("HOME", value),
                None => env::remove_var("HOME"),
            }

            match &self.original_userprofile {
                Some(value) => env::set_var("USERPROFILE", value),
                None => env::remove_var("USERPROFILE"),
            }

            match &self.original_test_home {
                Some(value) => env::set_var("RELAYDESK_TEST_HOME", value),
                None => env::remove_var("RELAYDESK_TEST_HOME"),
            }
        }
    }

    #[tokio::test]
    #[serial]
    async fn test_provider_router_creation() {
        let _home = TempHome::new();
        let db = Arc::new(Database::memory().unwrap());
        let router = ProviderRouter::new(db);

        let breaker = router.get_or_create_circuit_breaker("claude:test").await;
        assert!(breaker.allow_request().await.allowed);
    }

    #[tokio::test]
    #[serial]
    async fn test_auto_proxy_bypass_persisted_in_future() {
        let _home = TempHome::new();
        let db = Arc::new(Database::memory().unwrap());
        let router = ProviderRouter::new(db.clone());

        router.mark_auto_proxy_bypass();

        let stored = db
            .get_setting(ProviderRouter::AUTO_PROXY_BYPASS_KEY)
            .unwrap()
            .expect("bypass key persisted");
        let until: i64 = stored.parse().expect("epoch seconds");
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        assert!(until > now, "bypass deadline must be in the future");
        assert!(
            until <= now + ProviderRouter::AUTO_PROXY_BYPASS_SECS,
            "bypass deadline exceeds cooldown"
        );
    }

    #[tokio::test]
    #[serial]
    async fn test_failover_disabled_uses_current_provider() {
        let _home = TempHome::new();
        let db = Arc::new(Database::memory().unwrap());

        let provider_a =
            Provider::with_id("a".to_string(), "Provider A".to_string(), json!({}), None);
        let provider_b =
            Provider::with_id("b".to_string(), "Provider B".to_string(), json!({}), None);

        db.save_provider("claude", &provider_a).unwrap();
        db.save_provider("claude", &provider_b).unwrap();
        db.set_current_provider("claude", "a").unwrap();
        db.add_to_failover_queue("claude", "b").unwrap();

        let router = ProviderRouter::new(db.clone());
        let providers = router.select_providers("claude", None, None).await.unwrap();

        assert_eq!(providers.len(), 1);
        assert_eq!(providers[0].id, "a");
    }

    #[tokio::test]
    #[serial]
    async fn test_failover_enabled_uses_queue_order_ignoring_current() {
        let _home = TempHome::new();
        let db = Arc::new(Database::memory().unwrap());

        // 设置 sort_index 来控制顺序：b=1, a=2
        let mut provider_a =
            Provider::with_id("a".to_string(), "Provider A".to_string(), json!({}), None);
        provider_a.sort_index = Some(2);
        let mut provider_b =
            Provider::with_id("b".to_string(), "Provider B".to_string(), json!({}), None);
        provider_b.sort_index = Some(1);

        db.save_provider("claude", &provider_a).unwrap();
        db.save_provider("claude", &provider_b).unwrap();
        db.set_current_provider("claude", "a").unwrap();

        db.add_to_failover_queue("claude", "b").unwrap();
        db.add_to_failover_queue("claude", "a").unwrap();

        // 启用自动故障转移（使用新的 proxy_config API）
        let mut config = db.get_proxy_config_for_app("claude").await.unwrap();
        config.enabled = true; // R1：派生开关要求接管态
        config.auto_failover_enabled = true;
        db.update_proxy_config_for_app(config).await.unwrap();

        let router = ProviderRouter::new(db.clone());
        let providers = router.select_providers("claude", None, None).await.unwrap();

        assert_eq!(providers.len(), 2);
        // 故障转移开启时：仅按队列顺序选择（忽略当前供应商）
        assert_eq!(providers[0].id, "b");
        assert_eq!(providers[1].id, "a");
    }

    #[tokio::test]
    #[serial]
    async fn test_failover_enabled_uses_queue_only_even_if_current_not_in_queue() {
        let _home = TempHome::new();
        let db = Arc::new(Database::memory().unwrap());

        let provider_a =
            Provider::with_id("a".to_string(), "Provider A".to_string(), json!({}), None);
        let mut provider_b =
            Provider::with_id("b".to_string(), "Provider B".to_string(), json!({}), None);
        provider_b.sort_index = Some(1);

        db.save_provider("claude", &provider_a).unwrap();
        db.save_provider("claude", &provider_b).unwrap();
        db.set_current_provider("claude", "a").unwrap();

        // 只把 b 加入故障转移队列（模拟“当前供应商不在队列里”的常见配置）
        db.add_to_failover_queue("claude", "b").unwrap();

        let mut config = db.get_proxy_config_for_app("claude").await.unwrap();
        config.enabled = true; // R1：派生开关要求接管态
        config.auto_failover_enabled = true;
        db.update_proxy_config_for_app(config).await.unwrap();

        let router = ProviderRouter::new(db.clone());
        let providers = router.select_providers("claude", None, None).await.unwrap();

        assert_eq!(providers.len(), 1);
        assert_eq!(providers[0].id, "b");
    }

    #[tokio::test]
    #[serial]
    async fn codex_official_current_stays_single_route_when_failover_is_stale() {
        let _home = TempHome::new();
        let db = Arc::new(Database::memory().unwrap());
        let official = ambient_codex_official("official-a");
        let fallback = Provider::with_id(
            "fallback".to_string(),
            "Fallback".to_string(),
            json!({}),
            None,
        );
        db.save_provider("codex", &official).unwrap();
        db.save_provider("codex", &fallback).unwrap();
        db.set_current_provider("codex", &official.id).unwrap();
        db.add_to_failover_queue("codex", &fallback.id).unwrap();

        let mut config = db.get_proxy_config_for_app("codex").await.unwrap();
        config.enabled = true; // R1：派生开关要求接管态
        config.auto_failover_enabled = true;
        db.update_proxy_config_for_app(config).await.unwrap();

        let providers = ProviderRouter::new(db)
            .select_providers("codex", None, None)
            .await
            .unwrap();
        assert_eq!(providers.len(), 1);
        assert_eq!(providers[0].id, official.id);
    }

    #[tokio::test]
    #[serial]
    async fn stale_codex_official_queue_entries_are_not_retry_targets() {
        let _home = TempHome::new();
        let db = Arc::new(Database::memory().unwrap());
        let current = Provider::with_id(
            "third-party".to_string(),
            "Third Party".to_string(),
            json!({}),
            None,
        );
        let official = ambient_codex_official("official-a");
        let fallback = Provider::with_id(
            "fallback".to_string(),
            "Fallback".to_string(),
            json!({}),
            None,
        );
        db.save_provider("codex", &current).unwrap();
        db.save_provider("codex", &official).unwrap();
        db.save_provider("codex", &fallback).unwrap();
        db.set_current_provider("codex", &current.id).unwrap();
        db.add_to_failover_queue("codex", &official.id).unwrap();
        db.add_to_failover_queue("codex", &fallback.id).unwrap();

        let mut config = db.get_proxy_config_for_app("codex").await.unwrap();
        config.enabled = true; // R1：派生开关要求接管态
        config.auto_failover_enabled = true;
        db.update_proxy_config_for_app(config).await.unwrap();

        let providers = ProviderRouter::new(db)
            .select_providers("codex", None, None)
            .await
            .unwrap();
        assert_eq!(
            providers
                .iter()
                .map(|provider| provider.id.as_str())
                .collect::<Vec<_>>(),
            vec!["fallback"]
        );
    }

    #[tokio::test]
    #[serial]
    async fn test_select_providers_does_not_consume_half_open_permit() {
        let _home = TempHome::new();
        let db = Arc::new(Database::memory().unwrap());

        db.update_circuit_breaker_config(&CircuitBreakerConfig {
            failure_threshold: 1,
            timeout_seconds: 0,
            ..Default::default()
        })
        .await
        .unwrap();

        let provider_a =
            Provider::with_id("a".to_string(), "Provider A".to_string(), json!({}), None);
        let provider_b =
            Provider::with_id("b".to_string(), "Provider B".to_string(), json!({}), None);

        db.save_provider("claude", &provider_a).unwrap();
        db.save_provider("claude", &provider_b).unwrap();

        db.add_to_failover_queue("claude", "a").unwrap();
        db.add_to_failover_queue("claude", "b").unwrap();

        // 启用自动故障转移（使用新的 proxy_config API）
        let mut config = db.get_proxy_config_for_app("claude").await.unwrap();
        config.enabled = true; // R1：派生开关要求接管态
        config.auto_failover_enabled = true;
        db.update_proxy_config_for_app(config).await.unwrap();

        let router = ProviderRouter::new(db.clone());

        router
            .record_result("b", "claude", false, false, Some("fail".to_string()))
            .await
            .unwrap();

        let providers = router.select_providers("claude", None, None).await.unwrap();
        assert_eq!(providers.len(), 2);

        assert!(router.allow_provider_request("b", "claude").await.allowed);
    }

    #[tokio::test]
    #[serial]
    async fn test_release_permit_neutral_frees_half_open_slot() {
        let _home = TempHome::new();
        let db = Arc::new(Database::memory().unwrap());

        // 配置熔断器：1 次失败即熔断，0 秒超时立即进入 HalfOpen
        db.update_circuit_breaker_config(&CircuitBreakerConfig {
            failure_threshold: 1,
            timeout_seconds: 0,
            ..Default::default()
        })
        .await
        .unwrap();

        let provider_a =
            Provider::with_id("a".to_string(), "Provider A".to_string(), json!({}), None);
        db.save_provider("claude", &provider_a).unwrap();
        db.add_to_failover_queue("claude", "a").unwrap();

        // 启用自动故障转移
        let mut config = db.get_proxy_config_for_app("claude").await.unwrap();
        config.enabled = true; // R1：派生开关要求接管态
        config.auto_failover_enabled = true;
        db.update_proxy_config_for_app(config).await.unwrap();

        let router = ProviderRouter::new(db.clone());

        // 触发熔断：1 次失败
        router
            .record_result("a", "claude", false, false, Some("fail".to_string()))
            .await
            .unwrap();

        // 第一次请求：获取 HalfOpen 探测名额
        let first = router.allow_provider_request("a", "claude").await;
        assert!(first.allowed);
        assert!(first.used_half_open_permit);

        // 第二次请求应被拒绝（名额已被占用）
        let second = router.allow_provider_request("a", "claude").await;
        assert!(!second.allowed);

        // 使用 release_permit_neutral 释放名额（不影响健康统计）
        router
            .release_permit_neutral("a", "claude", first.used_half_open_permit)
            .await;

        // 第三次请求应被允许（名额已释放）
        let third = router.allow_provider_request("a", "claude").await;
        assert!(third.allowed);
        assert!(third.used_half_open_permit);
    }

    #[tokio::test]
    #[serial]
    /// §7.4 sticky 已并入亲和层：旧 "sticky" 策略值按 order 处理；
    /// 会话钉住由 affinity 记录实现，且与应用级策略无关（用 rotate 验证）。
    async fn affinity_applies_under_any_strategy() {
        let _home = TempHome::new();
        let db = Arc::new(Database::memory().unwrap());

        let provider_a =
            Provider::with_id("a".to_string(), "Provider A".to_string(), json!({}), None);
        let provider_b =
            Provider::with_id("b".to_string(), "Provider B".to_string(), json!({}), None);
        db.save_provider("claude", &provider_a).unwrap();
        db.save_provider("claude", &provider_b).unwrap();
        db.add_to_failover_queue("claude", "a").unwrap();
        db.add_to_failover_queue("claude", "b").unwrap();
        let mut config = db.get_proxy_config_for_app("claude").await.unwrap();
        config.enabled = true; // R1：派生开关要求接管态
        config.auto_failover_enabled = true;
        db.update_proxy_config_for_app(config).await.unwrap();
        db.set_setting("routing_strategy:claude", "rotate").unwrap();

        let router = ProviderRouter::new(db.clone());
        // 亲和记录：sess-1 上轮命中 b，且缓存 ≥1024 token → 跨轮也粘住
        router.affinity.record_success("sess:sess-1", "b");
        router.affinity.note_cache("sess:sess-1", 2048);

        let providers = router
            .select_providers("claude", Some("sess-1"), None)
            .await
            .unwrap();
        assert_eq!(providers[0].id, "b");

        // 无亲和时 rotate 会交替队首；sess-1 连续第二次仍钉在 b → 亲和压过策略
        let providers = router
            .select_providers("claude", Some("sess-1"), None)
            .await
            .unwrap();
        assert_eq!(providers[0].id, "b");
    }

    fn plan_req<'a>(conv_key: Option<&'a str>, within_turn: bool) -> RouteRequest<'a> {
        RouteRequest {
            app_type: "claude",
            session_key: None,
            request_model: None,
            conv_key: conv_key.map(str::to_string),
            within_turn,
            body: None,
            verdict: None,
        }
    }

    /// §3.3 T2 测试：带请求体的选路请求
    fn plan_req_body<'a>(
        conv_key: Option<&'a str>,
        within_turn: bool,
        body: &'a serde_json::Value,
    ) -> RouteRequest<'a> {
        RouteRequest {
            app_type: "claude",
            session_key: None,
            request_model: None,
            conv_key: conv_key.map(str::to_string),
            within_turn,
            body: Some(body),
            verdict: None,
        }
    }

    /// §7.2 跨轮粘住需要上轮缓存 ≥1024 token；冷缓存不粘，按队列序。
    #[tokio::test]
    #[serial]
    async fn affinity_released_on_cold_cache() {
        let _home = TempHome::new();
        let db = failover_app(&["a", "b"]).await;
        let router = ProviderRouter::new(db);
        router.affinity.record_success("sess:k", "b");
        router.affinity.note_cache("sess:k", 100); // < 1024

        let plan = router.plan(&plan_req(Some("sess:k"), false)).await.unwrap();
        assert_eq!(plan.providers()[0].id, "a");
    }

    /// §7.2 同一轮内（工具结果末位）总是粘住，不看缓存量。
    #[tokio::test]
    #[serial]
    async fn affinity_held_within_turn() {
        let _home = TempHome::new();
        let db = failover_app(&["a", "b"]).await;
        let router = ProviderRouter::new(db);
        router.affinity.record_success("sess:k", "b"); // 无缓存记录

        let plan = router.plan(&plan_req(Some("sess:k"), true)).await.unwrap();
        assert_eq!(plan.providers()[0].id, "b");
    }

    /// §7.2 被钉线路休息中 → 本次不粘但保留记录；休息结束后重新粘住。
    #[tokio::test]
    #[serial]
    async fn affinity_survives_rest_and_returns() {
        let _home = TempHome::new();
        let db = failover_app(&["a", "b"]).await;
        let router = ProviderRouter::new(db);
        router.affinity.record_success("sess:k", "b");
        router.affinity.note_cache("sess:k", 2048);

        // b 休息中：不粘，记录保留
        router.rest_table.record_failure(
            crate::proxy::rest::RestKey {
                app_type: "claude".to_string(),
                provider_id: "b".to_string(),
                model: None,
            },
            &crate::proxy::rest::ClassifiedFailure {
                class: crate::proxy::rest::FailClass::Transport,
                retry_after: None,
                resets_at: None,
                summary: "test".to_string(),
            },
            std::time::Instant::now(),
        );
        let plan = router.plan(&plan_req(Some("sess:k"), false)).await.unwrap();
        assert_eq!(plan.providers()[0].id, "a");
        assert!(router.affinity.get("sess:k").is_some(), "休息不删记录");

        // 休息结束（清掉）→ 重新粘住
        router.rest_table.clear(&crate::proxy::rest::RestKey {
            app_type: "claude".to_string(),
            provider_id: "b".to_string(),
            model: None,
        });
        let plan = router.plan(&plan_req(Some("sess:k"), false)).await.unwrap();
        assert_eq!(plan.providers()[0].id, "b");
    }

    /// §7.2 钉住的线路不在候选集（别名分组外）→ 删除记录，且不越出分组。
    #[tokio::test]
    #[serial]
    async fn affinity_never_escapes_alias_pool() {
        let _home = TempHome::new();
        let db = failover_app(&["a", "b", "c"]).await;
        db.save_provider("claude", &pool_provider("pool-1", &["a"], "order"))
            .unwrap();
        let router = ProviderRouter::new(db);
        router.affinity.record_success("sess:k", "b");
        router.affinity.note_cache("sess:k", 2048);

        // 别名分组只含 a：钉住的 b 不在候选 → 记录删除 + 不越界
        let req = RouteRequest {
            app_type: "claude",
            session_key: None,
            request_model: Some("rd/pool-1"),
            conv_key: Some("sess:k".to_string()),
            within_turn: false,
            body: None,
            verdict: None,
        };
        let plan = router.plan(&req).await.unwrap();
        let ids: Vec<String> = plan.providers().iter().map(|p| p.id.clone()).collect();
        assert_eq!(ids, vec!["a"]);
        assert!(
            router.affinity.get("sess:k").is_none(),
            "候选集外的钉住记录应删除"
        );
    }

    #[tokio::test]
    #[serial]
    /// 第 4 轮 D3：rd/ 别名下按模型休息按"成员实发模型"查询——
    /// 成员 a 实发 luna、b 实发 auto-review；挂在 a 名下的
    /// auto-review 休息不影响 a，luna 休息把 a 沉底。
    async fn rd_alias_rest_keyed_by_member_outbound_model() {
        let _home = TempHome::new();
        let db = Arc::new(Database::memory().unwrap());
        db.save_provider(
            "codex",
            &Provider::with_id(
                "a".into(),
                "PA".into(),
                json!({"model": "gpt-5.6-luna"}),
                None,
            ),
        )
        .unwrap();
        db.save_provider(
            "codex",
            &Provider::with_id(
                "b".into(),
                "PB".into(),
                json!({"model": "codex-auto-review"}),
                None,
            ),
        )
        .unwrap();
        db.save_provider("codex", &pool_provider("pool-1", &["a", "b"], "order"))
            .unwrap();
        enable_failover(&db, "codex").await;
        let router = ProviderRouter::new(db);

        fn req(m: &str) -> RouteRequest<'_> {
            RouteRequest {
                app_type: "codex",
                session_key: None,
                request_model: Some(m),
                conv_key: None,
                within_turn: false,
                body: None,
                verdict: None,
            }
        }
        let ids = |plan: &RoutePlan| {
            plan.candidates
                .iter()
                .map(|(p, _)| p.id.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            ids(&router.plan(&req("rd/pool-1")).await.unwrap()),
            ["a", "b"]
        );

        let rest = |model: &str| crate::proxy::rest::RestKey {
            app_type: "codex".to_string(),
            provider_id: "a".to_string(),
            model: Some(model.to_string()),
        };
        let fail = crate::proxy::rest::ClassifiedFailure {
            class: crate::proxy::rest::FailClass::ModelUnavailable,
            retry_after: None,
            resets_at: None,
            summary: "test".to_string(),
        };
        // a 名下挂的是 b 的实发模型——不影响 a（仍排首位）
        router.rest_table.record_failure(
            rest("codex-auto-review"),
            &fail,
            std::time::Instant::now(),
        );
        assert_eq!(
            ids(&router.plan(&req("rd/pool-1")).await.unwrap()),
            ["a", "b"]
        );

        // a 实发模型的休息→ a 沉底（保留为探测候选）
        router
            .rest_table
            .record_failure(rest("gpt-5.6-luna"), &fail, std::time::Instant::now());
        let plan = router.plan(&req("rd/pool-1")).await.unwrap();
        assert_eq!(ids(&plan), ["b", "a"]);
    }

    /// S1-3：「立即重试」必须清掉按模型记录的休息与慢启动计数——
    /// 只清线路级条目时，模型作用域的休息仍会沉底这条线路。
    #[tokio::test]
    #[serial]
    async fn unrest_clears_model_scoped_rests() {
        let _home = TempHome::new();
        let db = failover_app(&["a", "b"]).await;
        let router = ProviderRouter::new(db);
        let lane_key = crate::proxy::rest::RestKey {
            app_type: "claude".to_string(),
            provider_id: "a".to_string(),
            model: None,
        };
        let model_key = crate::proxy::rest::RestKey {
            app_type: "claude".to_string(),
            provider_id: "a".to_string(),
            model: Some("m1".to_string()),
        };
        let fail = crate::proxy::rest::ClassifiedFailure {
            class: crate::proxy::rest::FailClass::Transport,
            retry_after: None,
            resets_at: None,
            summary: "test".to_string(),
        };
        let now = std::time::Instant::now();
        router
            .rest_table
            .record_failure(lane_key.clone(), &fail, now);
        router
            .rest_table
            .record_failure(model_key.clone(), &fail, now);
        router.rest_table.note_slow_start(&model_key, now);
        assert!(router.rest_table.view(&lane_key, now).is_some());
        assert!(router.rest_table.view(&model_key, now).is_some());
        assert_eq!(router.rest_table.slow_count(&model_key), 1);

        router.unrest_provider("claude", "a").await;

        assert!(
            router.rest_table.view(&lane_key, now).is_none(),
            "线路级休息应清除"
        );
        assert!(
            router.rest_table.view(&model_key, now).is_none(),
            "模型作用域休息也应清除"
        );
        assert_eq!(
            router.rest_table.slow_count(&model_key),
            0,
            "慢启动计数也应清零"
        );
    }

    /// S1-4：限流沉底排序先于亲和执行——已被限流但休息到期的线路，
    /// 仍能被亲和钉住的会话拉回首位。
    #[tokio::test]
    #[serial]
    async fn rate_sink_does_not_override_affinity() {
        let _home = TempHome::new();
        let db = failover_app(&["a", "b"]).await;
        let router = ProviderRouter::new(db);
        router.affinity.record_success("sess:k", "b");
        router.affinity.note_cache("sess:k", 2048);

        // b 曾被限流、休息已到期：retry_after=0 → until=now（条目仍在表、seq>0）
        router.rest_table.record_failure(
            crate::proxy::rest::RestKey {
                app_type: "claude".to_string(),
                provider_id: "b".to_string(),
                model: None,
            },
            &crate::proxy::rest::ClassifiedFailure {
                class: crate::proxy::rest::FailClass::RateLimit,
                retry_after: Some(std::time::Duration::ZERO),
                resets_at: None,
                summary: "test".to_string(),
            },
            std::time::Instant::now(),
        );

        let plan = router.plan(&plan_req(Some("sess:k"), false)).await.unwrap();
        assert_eq!(
            plan.providers()[0].id,
            "b",
            "限流沉底不得覆盖亲和钉住的会话"
        );
    }

    #[tokio::test]
    #[serial]
    /// 第 4 轮 D1：重启重建慢启动计数只走相对阈值——
    /// 单线 200s 不计慢；对比最快 10s 的线路才计。
    async fn slow_count_rebuild_uses_relative_threshold_only() {
        let _home = TempHome::new();
        let db = Arc::new(Database::memory().unwrap());
        let now = chrono::Utc::now().timestamp();
        let rec = |pid: &str, model: &str, ms: u64, no: u32| {
            crate::proxy::handler_context::AttemptRecord {
                attempt_no: no,
                provider_id: pid.to_string(),
                model: model.to_string(),
                started_at: now - 60,
                outcome: "success",
                status_code: Some(200),
                error_class: None,
                error_summary: None,
                first_token_ms: Some(ms),
                latency_ms: ms,
                reasoning_effort: None,
            }
        };
        // a 在 m1 上 200s、b 在同模型 10s → a 的样本计一次慢启动
        db.insert_attempt_logs("r1", "codex", &[rec("a", "m1", 200_000, 1)])
            .unwrap();
        db.insert_attempt_logs("r2", "codex", &[rec("b", "m1", 10_000, 1)])
            .unwrap();
        // c 在 m2 上 200s 且无其他线路读数 → 无最快参照，不计慢
        db.insert_attempt_logs("r3", "codex", &[rec("c", "m2", 200_000, 1)])
            .unwrap();

        let router = ProviderRouter::new(db);
        router.ensure_signals_rebuilt("codex");
        let key = |pid: &str, model: &str| crate::proxy::rest::RestKey {
            app_type: "codex".to_string(),
            provider_id: pid.to_string(),
            model: Some(model.to_string()),
        };
        assert_eq!(router.rest_table.slow_count(&key("a", "m1")), 1);
        assert_eq!(router.rest_table.slow_count(&key("c", "m2")), 0);
    }

    #[tokio::test]
    #[serial]
    /// D5：usage 策略值已迁移为 smart——无信号读数时按队列原序。
    async fn test_usage_strategy_least_used_first() {
        let _home = TempHome::new();
        let db = Arc::new(Database::memory().unwrap());

        let provider_a =
            Provider::with_id("a".to_string(), "Provider A".to_string(), json!({}), None);
        let provider_b =
            Provider::with_id("b".to_string(), "Provider B".to_string(), json!({}), None);
        db.save_provider("claude", &provider_a).unwrap();
        db.save_provider("claude", &provider_b).unwrap();
        db.add_to_failover_queue("claude", "a").unwrap();
        db.add_to_failover_queue("claude", "b").unwrap();
        let mut config = db.get_proxy_config_for_app("claude").await.unwrap();
        config.enabled = true; // R1：派生开关要求接管态
        config.auto_failover_enabled = true;
        db.update_proxy_config_for_app(config).await.unwrap();
        db.set_setting("routing_strategy:claude", "usage").unwrap();

        // provider a 今天已有 3 次请求，b 为 0 → usage 应把 b 排前
        {
            let conn = db.conn.lock().unwrap();
            let now = chrono::Utc::now().timestamp();
            for i in 0..3 {
                conn.execute(
                    "INSERT INTO proxy_request_logs (request_id, provider_id, app_type, model, latency_ms, status_code, created_at)
                     VALUES (?1, 'a', 'claude', 'm', 10, 200, ?2)",
                    rusqlite::params![format!("r{i}"), now],
                )
                .unwrap();
            }
        }

        let router = ProviderRouter::new(db.clone());
        let providers = router.select_providers("claude", None, None).await.unwrap();
        // usage 已被迁移为 smart；无信号时按队列原序
        assert_eq!(providers[0].id, "a");
        assert_eq!(providers[1].id, "b");
    }

    /// 三 provider 故障转移就绪的最小夹具（队列顺序 a → b → c）
    async fn failover_app(ids: &[&str]) -> Arc<Database> {
        let db = Arc::new(Database::memory().unwrap());
        for id in ids {
            let p = Provider::with_id((*id).to_string(), format!("Provider {id}"), json!({}), None);
            db.save_provider("claude", &p).unwrap();
            db.add_to_failover_queue("claude", id).unwrap();
        }
        let mut config = db.get_proxy_config_for_app("claude").await.unwrap();
        config.enabled = true; // R1：派生开关要求接管态
        config.auto_failover_enabled = true;
        db.update_proxy_config_for_app(config).await.unwrap();
        db
    }

    #[tokio::test]
    #[serial]
    async fn test_rotate_strategy_round_robins_first_choice() {
        let _home = TempHome::new();
        let db = failover_app(&["a", "b", "c"]).await;
        db.set_setting("routing_strategy:claude", "rotate").unwrap();

        let router = ProviderRouter::new(db);
        let firsts: Vec<String> = {
            let mut v = Vec::new();
            for _ in 0..4 {
                v.push(
                    router.select_providers("claude", None, None).await.unwrap()[0]
                        .id
                        .clone(),
                );
            }
            v
        };
        assert_eq!(firsts, vec!["a", "b", "c", "a"]);
    }

    #[tokio::test]
    #[serial]
    /// §8.3 SWRR 3:1 → A A B A 交错序列（旧实现为 A A A B）。
    async fn test_weight_strategy_biases_first_choice() {
        let _home = TempHome::new();
        let db = failover_app(&["a", "b"]).await;
        db.set_setting("routing_strategy:claude", "weight").unwrap();
        db.set_setting("routing_weight:a", "3").unwrap();
        db.set_setting("routing_weight:b", "1").unwrap();

        let router = ProviderRouter::new(db.clone());
        let firsts: Vec<String> = {
            let mut v = Vec::new();
            for _ in 0..4 {
                v.push(
                    router.select_providers("claude", None, None).await.unwrap()[0]
                        .id
                        .clone(),
                );
            }
            v
        };
        // SWRR 3:1 → 交错序列 A A B A
        assert_eq!(firsts, vec!["a", "a", "b", "a"]);

        // 权重 0 沉底：永不成为首选，但仍留在候选里兜底
        db.set_setting("routing_weight:a", "0").unwrap();
        let providers = ProviderRouter::new(db.clone())
            .select_providers("claude", None, None)
            .await
            .unwrap();
        assert_eq!(providers[0].id, "b");
        assert_eq!(providers.len(), 2);
    }

    #[tokio::test]
    #[serial]
    /// D5：fast 策略值已迁移为 smart——不再读 24h 平均延迟。
    async fn test_fast_strategy_prefers_lowest_avg_latency() {
        let _home = TempHome::new();
        let db = failover_app(&["a", "b"]).await;
        db.set_setting("routing_strategy:claude", "fast").unwrap();

        // a 平均 500ms，b 平均 100ms → fast 应把 b 排前
        {
            let conn = db.conn.lock().unwrap();
            let now = chrono::Utc::now().timestamp();
            for (i, (id, lat)) in [("a", 500i64), ("a", 500), ("b", 100)].iter().enumerate() {
                conn.execute(
                    "INSERT INTO proxy_request_logs (request_id, provider_id, app_type, model, latency_ms, status_code, created_at)
                     VALUES (?1, ?2, 'claude', 'm', ?3, 200, ?4)",
                    rusqlite::params![format!("f{i}"), id, lat, now],
                )
                .unwrap();
            }
        }

        let router = ProviderRouter::new(db);
        let providers = router.select_providers("claude", None, None).await.unwrap();
        // fast 已被迁移为 smart；无首字节读数时按队列原序
        assert_eq!(providers[0].id, "a");
        assert_eq!(providers[1].id, "b");
    }

    #[tokio::test]
    #[serial]
    async fn test_rest_pushes_rate_limited_provider_to_back() {
        let _home = TempHome::new();
        let db = failover_app(&["a", "b", "c"]).await;

        let router = ProviderRouter::new(db.clone());
        // 休息机制始终生效（无开关）：分类一次 429 → 沉到队尾
        let key = crate::proxy::rest::RestKey {
            app_type: "claude".to_string(),
            provider_id: "a".to_string(),
            model: None,
        };
        let provider_a = Provider::with_id(
            "a".to_string(),
            "a".to_string(),
            serde_json::json!({}),
            None,
        );
        let classified = crate::proxy::rest::classify_failure(
            &crate::proxy::error::ProxyError::UpstreamError {
                status: 429,
                body: None,
                retry_after: None,
            },
            &provider_a,
        );
        router
            .rest_table
            .record_failure(key.clone(), &classified, std::time::Instant::now());

        let providers = router.select_providers("claude", None, None).await.unwrap();
        assert_eq!(providers[0].id, "b");
        assert_eq!(providers[2].id, "a");
        assert_eq!(
            router
                .resting_provider_views("claude")
                .iter()
                .map(|(id, _)| id.as_str())
                .collect::<Vec<_>>(),
            vec!["a"]
        );

        // 手动解除（跨应用 unrest 用对应 app_type 键）后回到队首
        router.unrest_provider("claude", "a").await;
        let providers = router.select_providers("claude", None, None).await.unwrap();
        assert_eq!(providers[0].id, "a");
        assert!(router.resting_provider_views("claude").is_empty());
    }

    fn record_rate_limit(
        router: &ProviderRouter,
        provider_id: &str,
        retry_after: std::time::Duration,
    ) {
        let provider = Provider::with_id(
            provider_id.to_string(),
            provider_id.to_string(),
            serde_json::json!({}),
            None,
        );
        let classified = crate::proxy::rest::classify_failure(
            &crate::proxy::error::ProxyError::UpstreamError {
                status: 429,
                body: None,
                retry_after: Some(retry_after),
            },
            &provider,
        );
        router.rest_table.record_failure(
            crate::proxy::rest::RestKey {
                app_type: "claude".to_string(),
                provider_id: provider_id.to_string(),
                model: None,
            },
            &classified,
            std::time::Instant::now(),
        );
    }

    /// §5.7 probe_one_keeps_soonest_resting：三条休息中的线路，
    /// 只有「最早恢复」的一条留在候选队尾做探测，其余不进列表。
    #[tokio::test]
    #[serial]
    async fn probe_one_keeps_soonest_resting() {
        let _home = TempHome::new();
        let db = failover_app(&["a", "b", "c", "d"]).await;
        let router = ProviderRouter::new(db);
        // b 休息 120s、c 180s、d 60s——d 最早恢复
        record_rate_limit(&router, "b", std::time::Duration::from_secs(120));
        record_rate_limit(&router, "c", std::time::Duration::from_secs(180));
        record_rate_limit(&router, "d", std::time::Duration::from_secs(60));

        let providers = router.select_providers("claude", None, None).await.unwrap();
        let ids: Vec<&str> = providers.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids, vec!["a", "d"], "ready + 最早恢复的探测线路");
    }

    /// §5.7 dead_lane_not_retried_after_first_failure：b、c 传输失败后
    /// 第二次选路只含 P1(a) + 一条探测线路，不再两条都等满超时。
    #[tokio::test]
    #[serial]
    async fn dead_lane_not_retried_after_first_failure() {
        let _home = TempHome::new();
        let db = failover_app(&["a", "b", "c"]).await;
        let router = ProviderRouter::new(db);
        let dead = Provider::with_id(
            "b".to_string(),
            "b".to_string(),
            serde_json::json!({}),
            None,
        );
        let classified = crate::proxy::rest::classify_failure(
            &crate::proxy::error::ProxyError::ForwardFailed {
                kind: crate::proxy::TransportKind::Connect,
                message: "connection refused".to_string(),
            },
            &dead,
        );
        for id in ["b", "c"] {
            router.rest_table.record_failure(
                crate::proxy::rest::RestKey {
                    app_type: "claude".to_string(),
                    provider_id: id.to_string(),
                    model: None,
                },
                &classified,
                std::time::Instant::now(),
            );
        }

        let providers = router.select_providers("claude", None, None).await.unwrap();
        let ids: Vec<&str> = providers.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids.len(), 2, "P1 + 一条探测线路");
        assert_eq!(ids[0], "a");
        assert!(
            ids[1] == "b" || ids[1] == "c",
            "探测线路是最早进入休息的那条"
        );
    }

    // ---------- 第 2 阶段：统一选路管线（§6.4）----------

    /// §6.4 rd_alias_applies_rest_ordering：rd/ 别名走同一管线，
    /// 休息中的成员同样被 probeOne 排尾。
    #[tokio::test]
    #[serial]
    async fn rd_alias_applies_rest_ordering() {
        let _home = TempHome::new();
        let db = Arc::new(Database::memory().unwrap());
        for id in ["x", "y", "z"] {
            db.save_provider(
                "claude",
                &Provider::with_id(id.into(), format!("P{id}"), json!({}), None),
            )
            .unwrap();
        }
        db.save_provider(
            "claude",
            &pool_provider("mypool", &["x", "y", "z"], "order"),
        )
        .unwrap();
        let router = ProviderRouter::new(db);
        // x 限流休息 → 沉到队尾做探测
        record_rate_limit(&router, "x", std::time::Duration::from_secs(60));

        let providers = router
            .select_providers("claude", None, Some("rd/mypool"))
            .await
            .unwrap();
        let ids: Vec<&str> = providers.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids, vec!["y", "z", "x"], "休息成员被 probeOne 排尾");
    }

    /// §6.4 app_strategy_does_not_split_pool_members：应用级 rotate 轮转
    /// 队列格，分组成员始终保持相邻。
    #[tokio::test]
    #[serial]
    async fn app_strategy_does_not_split_pool_members() {
        let _home = TempHome::new();
        let db = Arc::new(Database::memory().unwrap());
        for id in ["x", "a", "b"] {
            db.save_provider(
                "claude",
                &Provider::with_id(id.into(), format!("P{id}"), json!({}), None),
            )
            .unwrap();
        }
        db.save_provider("claude", &pool_provider("pool-1", &["a", "b"], "order"))
            .unwrap();
        db.add_to_failover_queue("claude", "x").unwrap();
        db.add_to_failover_queue("claude", "pool-1").unwrap();
        db.set_setting("routing_strategy:claude", "rotate").unwrap();
        enable_failover(&db, "claude").await;

        let router = ProviderRouter::new(db);
        let first: Vec<String> = router
            .select_providers("claude", None, None)
            .await
            .unwrap()
            .iter()
            .map(|p| p.id.clone())
            .collect();
        let second: Vec<String> = router
            .select_providers("claude", None, None)
            .await
            .unwrap()
            .iter()
            .map(|p| p.id.clone())
            .collect();
        assert_eq!(first, vec!["a", "b", "x"], "rotate 把分组格整体提首");
        assert_eq!(second, vec!["x", "a", "b"], "下一轮回转");
        // 任何一轮里 a、b 都必须相邻
        for seq in [&first, &second] {
            let ia = seq.iter().position(|i| i == "a").unwrap();
            let ib = seq.iter().position(|i| i == "b").unwrap();
            assert_eq!(ib, ia + 1);
        }
    }

    /// §6.4 pool_internal_order_survives_app_rotate：应用级 rotate 连续 4 次，
    /// 分组内部顺序始终等于分组策略给出的顺序。
    #[tokio::test]
    #[serial]
    async fn pool_internal_order_survives_app_rotate() {
        let _home = TempHome::new();
        let db = Arc::new(Database::memory().unwrap());
        for id in ["x", "a", "b", "c"] {
            db.save_provider(
                "claude",
                &Provider::with_id(id.into(), format!("P{id}"), json!({}), None),
            )
            .unwrap();
        }
        db.save_provider(
            "claude",
            &pool_provider("pool-1", &["a", "b", "c"], "order"),
        )
        .unwrap();
        db.add_to_failover_queue("claude", "x").unwrap();
        db.add_to_failover_queue("claude", "pool-1").unwrap();
        db.set_setting("routing_strategy:claude", "rotate").unwrap();
        enable_failover(&db, "claude").await;

        let router = ProviderRouter::new(db);
        for _ in 0..4 {
            let ids: Vec<String> = router
                .select_providers("claude", None, None)
                .await
                .unwrap()
                .iter()
                .map(|p| p.id.clone())
                .collect();
            // 分组成员在候选中的相对顺序永远 a<b<c
            let pos: Vec<usize> = ["a", "b", "c"]
                .iter()
                .map(|id| ids.iter().position(|p| p == id).unwrap())
                .collect();
            assert!(
                pos[0] < pos[1] && pos[1] < pos[2],
                "组内顺序被打乱: {ids:?}"
            );
        }
    }

    /// §6.4 plan_keeps_single_resting_candidate：唯一候选在休息中仍然返回
    ///（标记为 Probe；转发层对唯一候选不施加 60s 探测上限）。
    #[tokio::test]
    #[serial]
    async fn plan_keeps_single_resting_candidate() {
        let _home = TempHome::new();
        let db = failover_app(&["a"]).await;
        let router = ProviderRouter::new(db);
        record_rate_limit(&router, "a", std::time::Duration::from_secs(60));

        let plan = router
            .plan(&RouteRequest {
                app_type: "claude",
                session_key: None,
                request_model: None,
                conv_key: None,
                within_turn: false,
                body: None,
                verdict: None,
            })
            .await
            .unwrap();
        assert_eq!(plan.candidates.len(), 1);
        assert_eq!(plan.candidates[0].0.id, "a");
        assert_eq!(plan.candidates[0].1, CandidateState::Probe);
    }

    fn quota_with(utilization: f64, resets_in_secs: i64) -> SubscriptionQuota {
        SubscriptionQuota {
            tool: "codex".to_string(),
            credential_status: CredentialStatus::Valid,
            credential_message: None,
            success: true,
            tiers: vec![QuotaTier {
                name: "five_hour".to_string(),
                utilization,
                resets_at: Some(
                    (chrono::Utc::now() + chrono::Duration::seconds(resets_in_secs)).to_rfc3339(),
                ),
                used_value_usd: None,
                max_value_usd: None,
            }],
            extra_usage: None,
            error: None,
            queried_at: None,
        }
    }

    /// codex 应用：账号线路 a/b/c + 无额度读数的 key 线路，队列序 a→b→key→c
    async fn smart_codex_app() -> Arc<Database> {
        let db = Arc::new(Database::memory().unwrap());
        let mut lane_a = managed_codex_official("lane-a", "acct-a");
        lane_a.sort_index = Some(0);
        let mut lane_b = managed_codex_official("lane-b", "acct-b");
        lane_b.sort_index = Some(1);
        let mut lane_c = managed_codex_official("lane-c", "acct-c");
        lane_c.sort_index = Some(3);
        let mut key_lane =
            Provider::with_id("key-x".to_string(), "Key lane".to_string(), json!({}), None);
        key_lane.sort_index = Some(2);
        for p in [&lane_a, &lane_b, &key_lane, &lane_c] {
            db.save_provider("codex", p).unwrap();
            db.add_to_failover_queue("codex", &p.id).unwrap();
        }
        let mut config = db.get_proxy_config_for_app("codex").await.unwrap();
        config.enabled = true; // R1：派生开关要求接管态
        config.auto_failover_enabled = true;
        db.update_proxy_config_for_app(config).await.unwrap();
        db.set_setting("routing_strategy:codex", "smart").unwrap();
        db
    }

    #[tokio::test]
    #[serial]
    async fn test_smart_orders_quota_lanes_by_soonest_reset() {
        let _home = TempHome::new();
        let db = smart_codex_app().await;
        let cache = Arc::new(UsageCache::new());
        // b 余量少但 2h 后重置（先用掉快过期的余量），a 7d 后重置
        cache.put_codex_oauth("acct-b".to_string(), quota_with(90.0, 7200));
        cache.put_codex_oauth("acct-a".to_string(), quota_with(20.0, 7 * 86400));
        // c 读数耗尽 → 沉底
        cache.put_codex_oauth("acct-c".to_string(), quota_with(100.0, 7200));

        let router = ProviderRouter::new(db).with_usage_cache(cache);
        let providers = router.select_providers("codex", None, None).await.unwrap();
        // §8.2 新语义：a 档0（20%），key-x 无读数档0，
        // b 档1（90%≥90），c 档2（100%≥98）→ a/key 队列序在前
        assert_eq!(
            providers.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(),
            vec!["lane-a", "key-x", "lane-b", "lane-c"]
        );
    }

    /// 双窗口额度：five_hour + seven_day
    fn quota_two_windows(
        five_util: f64,
        five_reset_in: i64,
        week_util: f64,
        week_reset_in: i64,
    ) -> SubscriptionQuota {
        let mk = |name: &str, u: f64, r: i64| QuotaTier {
            name: name.to_string(),
            utilization: u,
            resets_at: Some((chrono::Utc::now() + chrono::Duration::seconds(r)).to_rfc3339()),
            used_value_usd: None,
            max_value_usd: None,
        };
        SubscriptionQuota {
            tool: "codex".to_string(),
            credential_status: CredentialStatus::Valid,
            credential_message: None,
            success: true,
            tiers: vec![
                mk("five_hour", five_util, five_reset_in),
                mk("seven_day", week_util, week_reset_in),
            ],
            extra_usage: None,
            error: None,
            queried_at: None,
        }
    }

    /// §8.6 smart_prefers_biggest_window_reset：比较用最大窗口（周窗），
    /// 不是最小窗口（5h 窗）。
    #[tokio::test]
    #[serial]
    async fn smart_prefers_biggest_window_reset() {
        let _home = TempHome::new();
        let db = smart_codex_app().await;
        let cache = Arc::new(UsageCache::new());
        // a 的 5h 窗早重置但周窗晚；b 的周窗更早 → b 优先（用最大窗口比较）
        cache.put_codex_oauth(
            "acct-a".to_string(),
            quota_two_windows(10.0, 3600, 20.0, 7 * 86400),
        );
        cache.put_codex_oauth(
            "acct-b".to_string(),
            quota_two_windows(80.0, 2 * 86400, 30.0, 3 * 86400),
        );
        let router = ProviderRouter::new(db).with_usage_cache(cache);
        let providers = router.select_providers("codex", None, None).await.unwrap();
        assert_eq!(providers[0].id, "lane-b");
    }

    /// §8.6 smart_low_band_at_90_percent：92% 的账号排在 50% 后面，
    /// 即使它重置得更早。
    #[tokio::test]
    #[serial]
    async fn smart_low_band_at_90_percent() {
        let _home = TempHome::new();
        let db = smart_codex_app().await;
        let cache = Arc::new(UsageCache::new());
        cache.put_codex_oauth("acct-b".to_string(), quota_with(92.0, 3600));
        cache.put_codex_oauth("acct-a".to_string(), quota_with(50.0, 7 * 86400));
        let router = ProviderRouter::new(db).with_usage_cache(cache);
        let providers = router.select_providers("codex", None, None).await.unwrap();
        let ids: Vec<_> = providers.iter().map(|p| p.id.as_str()).collect();
        assert!(
            ids.iter().position(|i| *i == "lane-a").unwrap()
                < ids.iter().position(|i| *i == "lane-b").unwrap()
        );
    }

    /// relay 分组线路夹具：id=universal-claude-relay-<group>，倍率写 settings
    async fn relay_lanes_app(groups: &[(&str, &str, f64)]) -> Arc<Database> {
        let db = Arc::new(Database::memory().unwrap());
        let now = chrono::Utc::now().timestamp();
        for (id, group, ratio) in groups {
            let p = Provider::with_id((*id).to_string(), format!("Relay {group}"), json!({}), None);
            db.save_provider("claude", &p).unwrap();
            db.add_to_failover_queue("claude", id).unwrap();
            db.set_setting(&format!("relay_group_ratio:{group}"), &ratio.to_string())
                .unwrap();
            db.set_setting(&format!("relay_group_ratio_at:{group}"), &now.to_string())
                .unwrap();
        }
        let mut config = db.get_proxy_config_for_app("claude").await.unwrap();
        config.enabled = true; // R1：派生开关要求接管态
        config.auto_failover_enabled = true;
        db.update_proxy_config_for_app(config).await.unwrap();
        db.set_setting("routing_strategy:claude", "smart").unwrap();
        db
    }

    /// §8.6 smart_prefers_lower_ratio_relay：0.8 排在 1.2 前
    #[tokio::test]
    #[serial]
    async fn smart_prefers_lower_ratio_relay() {
        let _home = TempHome::new();
        let db = relay_lanes_app(&[
            ("universal-claude-relay-expensive", "expensive", 1.2),
            ("universal-claude-relay-cheap", "cheap", 0.8),
        ])
        .await;
        let router = ProviderRouter::new(db);
        let providers = router.select_providers("claude", None, None).await.unwrap();
        assert_eq!(providers[0].id, "universal-claude-relay-cheap");
    }

    /// §8.6 smart_ratio_bucket_keeps_order：1.0 和 0.95 同桶 → 队列原序
    #[tokio::test]
    #[serial]
    async fn smart_ratio_bucket_keeps_order() {
        let _home = TempHome::new();
        let db = relay_lanes_app(&[
            ("universal-claude-relay-g1", "g1", 1.0),
            ("universal-claude-relay-g2", "g2", 0.95),
        ])
        .await;
        let router = ProviderRouter::new(db);
        let providers = router.select_providers("claude", None, None).await.unwrap();
        assert_eq!(providers[0].id, "universal-claude-relay-g1");
    }

    /// §8.6 smart_faster_wins_within_same_ratio：同倍率桶，10s 排 40s 前
    #[tokio::test]
    #[serial]
    async fn smart_faster_wins_within_same_ratio() {
        let _home = TempHome::new();
        let db = relay_lanes_app(&[
            ("universal-claude-relay-slow", "same1", 1.0),
            ("universal-claude-relay-fast", "same2", 1.0),
        ])
        .await;
        let router = ProviderRouter::new(db);
        router
            .route_signals
            .record_first_byte("universal-claude-relay-slow", "", 40_000);
        router
            .route_signals
            .record_first_byte("universal-claude-relay-fast", "", 10_000);
        let providers = router.select_providers("claude", None, None).await.unwrap();
        assert_eq!(providers[0].id, "universal-claude-relay-fast");
    }

    /// §8.6 smart_stale_balance_treated_as_unknown：40min 前的余额读数不影响排序。
    /// 用 route_signals::balance_band 直接验证（>30min → HasMargin）。
    #[test]
    fn smart_stale_balance_treated_as_unknown() {
        use crate::proxy::route_signals::{RouteSignals, SmartBand};
        let cache = UsageCache::new();
        cache.put_script(
            AppType::Claude,
            "universal-claude-relay-g".to_string(),
            crate::provider::UsageResult {
                success: true,
                data: Some(vec![crate::provider::UsageData {
                    remaining: Some(0.0),
                    ..Default::default()
                }]),
                error: None,
            },
        );
        // put_script 打的是当前时间戳 → 读数新鲜时 remaining=0 → Depleted
        assert_eq!(
            RouteSignals::balance_band(&cache, "claude", "universal-claude-relay-g"),
            SmartBand::Depleted
        );
        // 无读数的线路 → HasMargin（不惩罚）
        assert_eq!(
            RouteSignals::balance_band(&cache, "claude", "unmeasured"),
            SmartBand::HasMargin
        );
    }

    /// §8.6 smart_explores_unmeasured_lane：连续 20 个请求中，
    /// 无测量值的档0线路恰好被提到第一位一次。
    #[tokio::test]
    #[serial]
    async fn smart_explores_unmeasured_lane() {
        let _home = TempHome::new();
        let db = relay_lanes_app(&[
            ("universal-claude-relay-measured", "m1", 1.0),
            ("universal-claude-relay-new", "m2", 1.0),
        ])
        .await;
        let router = ProviderRouter::new(db);
        router
            .route_signals
            .record_first_byte("universal-claude-relay-measured", "", 5_000);
        let mut firsts = Vec::new();
        for _ in 0..20 {
            let p = router.select_providers("claude", None, None).await.unwrap();
            firsts.push(p[0].id.clone());
        }
        let explored = firsts
            .iter()
            .filter(|id| *id == "universal-claude-relay-new")
            .count();
        assert_eq!(explored, 1, "20 次中未测线路恰好探测一次: {firsts:?}");
    }

    /// §8.6 weight_smooth_round_robin_sequence：3:1 → A A B A 交错，
    /// 不出现 A A A B。
    #[tokio::test]
    #[serial]
    async fn weight_smooth_round_robin_sequence() {
        let _home = TempHome::new();
        let db = failover_app(&["a", "b"]).await;
        db.set_setting("routing_strategy:claude", "weight").unwrap();
        db.set_setting("routing_weight:a", "3").unwrap();
        db.set_setting("routing_weight:b", "1").unwrap();
        let router = ProviderRouter::new(db);
        let mut firsts = Vec::new();
        for _ in 0..4 {
            let p = router.select_providers("claude", None, None).await.unwrap();
            firsts.push(p[0].id.clone());
        }
        // SWRR 3:1 → A A B A 或 A B A A（交错，b 在第四个位置前必出现）
        assert!(
            firsts == vec!["a", "a", "b", "a"] || firsts == vec!["a", "b", "a", "a"],
            "SWRR 序列应交错: {firsts:?}"
        );
        assert_ne!(firsts, vec!["a", "a", "a", "b"]);
    }

    /// §8.6/8.4 strategy_migration_rules：每条迁移规则。
    #[tokio::test]
    #[serial]
    async fn strategy_migration_rules() {
        let _home = TempHome::new();
        let db = Arc::new(Database::memory().unwrap());
        // 规则1：缺省 → smart
        assert_eq!(db.get_setting("routing_strategy:claude").unwrap(), None);
        let _ = ProviderRouter::new(db.clone());
        assert_eq!(
            db.get_setting("routing_strategy:claude")
                .unwrap()
                .as_deref(),
            Some("smart")
        );
        // 规则2：order 无 user_set → smart（新库重跑验证：删掉 migrated flag）
        let db2 = Arc::new(Database::memory().unwrap());
        db2.set_setting("routing_strategy:codex", "order").unwrap();
        let _ = ProviderRouter::new(db2.clone());
        assert_eq!(
            db2.get_setting("routing_strategy:codex")
                .unwrap()
                .as_deref(),
            Some("smart")
        );
        // order + user_set → 保留 order
        let db3 = Arc::new(Database::memory().unwrap());
        db3.set_setting("routing_strategy:gemini", "order").unwrap();
        db3.set_setting("routing_strategy_user_set:gemini", "1")
            .unwrap();
        let _ = ProviderRouter::new(db3.clone());
        assert_eq!(
            db3.get_setting("routing_strategy:gemini")
                .unwrap()
                .as_deref(),
            Some("order")
        );
        // 规则3：sticky/fast/usage → smart
        for (i, v) in ["sticky", "fast", "usage"].iter().enumerate() {
            let dbx = Arc::new(Database::memory().unwrap());
            dbx.set_setting("routing_strategy:claude", v).unwrap();
            let _ = ProviderRouter::new(dbx.clone());
            assert_eq!(
                dbx.get_setting("routing_strategy:claude")
                    .unwrap()
                    .as_deref(),
                Some("smart"),
                "规则3 第{i}条 {v}"
            );
        }
        // 规则4：rotate 保留 + 补 user_set
        let db4 = Arc::new(Database::memory().unwrap());
        db4.set_setting("routing_strategy:claude", "rotate")
            .unwrap();
        let _ = ProviderRouter::new(db4.clone());
        assert_eq!(
            db4.get_setting("routing_strategy:claude")
                .unwrap()
                .as_deref(),
            Some("rotate")
        );
        assert_eq!(
            db4.get_setting("routing_strategy_user_set:claude")
                .unwrap()
                .as_deref(),
            Some("1")
        );
        // 幂等：再次构造不再改
        db4.set_setting("routing_strategy:claude", "order").unwrap();
        let _ = ProviderRouter::new(db4.clone());
        assert_eq!(
            db4.get_setting("routing_strategy:claude")
                .unwrap()
                .as_deref(),
            Some("order"),
            "已迁移的库不再迁移"
        );
        // 回退开关：routing_smart_default=off → 不迁移、缺省 order
        let db5 = Arc::new(Database::memory().unwrap());
        db5.set_setting("routing_smart_default", "off").unwrap();
        let _ = ProviderRouter::new(db5.clone());
        assert_eq!(
            db5.get_setting("routing_strategy:claude").unwrap(),
            None,
            "off 时不写迁移值"
        );
        assert_eq!(
            db5.get_setting("routing_strategy_migrated_v2:claude")
                .unwrap(),
            None
        );
    }

    #[tokio::test]
    #[serial]
    async fn test_smart_without_cache_keeps_queue_order() {
        let _home = TempHome::new();
        let db = smart_codex_app().await;
        let providers = ProviderRouter::new(db)
            .select_providers("codex", None, None)
            .await
            .unwrap();
        assert_eq!(
            providers.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(),
            vec!["lane-a", "lane-b", "key-x", "lane-c"]
        );
    }

    // ---------- 路由分组（pool）展开 ----------

    fn pool_member(id: &str) -> crate::services::route_pool::PoolMember {
        crate::services::route_pool::PoolMember {
            lane: id.to_string(),
            ..Default::default()
        }
    }

    fn pool_provider(id: &str, members: &[&str], strategy: &str) -> Provider {
        let mut p = Provider::with_id(
            id.to_string(),
            format!("Pool {id}"),
            json!({
                "poolMembers": members,
                "poolStrategy": strategy,
            }),
            None,
        );
        p.meta = Some(ProviderMeta {
            provider_type: Some(crate::services::route_pool::POOL_PROVIDER_TYPE.to_string()),
            ..Default::default()
        });
        p
    }

    async fn enable_failover(db: &Database, app: &str) {
        let mut config = db.get_proxy_config_for_app(app).await.unwrap();
        config.enabled = true; // R1：派生开关要求接管态
        config.auto_failover_enabled = true;
        db.update_proxy_config_for_app(config).await.unwrap();
    }

    // ---------- R1：自动启用路由（派生开关，无手动勾选） ----------

    fn lane(db: &Database, app: &str, id: &str, name: &str) {
        db.save_provider(
            app,
            &Provider::with_id(id.to_string(), name.to_string(), json!({}), None),
        )
        .unwrap();
    }

    /// R1：已接管 + 队列 2 条启用线路 → 自动切换生效，候选=队列全序
    #[tokio::test]
    #[serial]
    async fn failover_auto_on_with_two_lanes() {
        let _home = TempHome::new();
        let db = Arc::new(Database::memory().unwrap());
        for (id, name) in [("a", "Lane A"), ("b", "Lane B")] {
            lane(&db, "claude", id, name);
            db.add_to_failover_queue("claude", id).unwrap();
        }
        db.set_current_provider("claude", "a").unwrap();
        enable_failover(&db, "claude").await;

        assert!(db.failover_active("claude"));
        let providers = ProviderRouter::new(db)
            .select_providers("claude", None, None)
            .await
            .unwrap();
        assert_eq!(
            providers.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(),
            vec!["a", "b"]
        );
    }

    /// R1：已接管 + 仅 1 条启用线路 → 派生关闭，固定走队列那一条
    /// （启用线路优先于 current 供应商残留）
    #[tokio::test]
    #[serial]
    async fn failover_auto_off_with_one_lane() {
        let _home = TempHome::new();
        let db = Arc::new(Database::memory().unwrap());
        lane(&db, "claude", "a", "Lane A");
        lane(&db, "claude", "x", "Lane X");
        db.add_to_failover_queue("claude", "a").unwrap();
        db.set_current_provider("claude", "x").unwrap();
        enable_failover(&db, "claude").await;

        assert!(!db.failover_active("claude"));
        let providers = ProviderRouter::new(db)
            .select_providers("claude", None, None)
            .await
            .unwrap();
        assert_eq!(providers.len(), 1);
        assert_eq!(providers[0].id, "a");
    }

    /// R1：未接管 + 队列 3 条 → 派生关闭且路由仅走当前供应商；
    /// proxy_config.enabled 保持 false——自动逻辑绝不顺带接管
    #[tokio::test]
    #[serial]
    async fn auto_enable_never_takes_over() {
        let _home = TempHome::new();
        let db = Arc::new(Database::memory().unwrap());
        for (id, name) in [("a", "Lane A"), ("b", "Lane B"), ("c", "Lane C")] {
            lane(&db, "claude", id, name);
            db.add_to_failover_queue("claude", id).unwrap();
        }
        db.set_current_provider("claude", "a").unwrap();
        // 不写 proxy_config——默认 enabled=false（未接管）

        assert!(!db.failover_active("claude"));
        let providers = ProviderRouter::new(db.clone())
            .select_providers("claude", None, None)
            .await
            .unwrap();
        assert_eq!(providers.len(), 1);
        assert_eq!(providers[0].id, "a");
        let config = db.get_proxy_config_for_app("claude").await.unwrap();
        assert!(!config.enabled, "自动逻辑绝不顺带接管");
    }

    /// R1：接管 + 2 条 + 暂停 → 派生关闭、路由冻结在当前供应商；
    /// 取消暂停即恢复自动切换
    #[tokio::test]
    #[serial]
    async fn failover_pause_freezes_current_lane() {
        let _home = TempHome::new();
        let db = Arc::new(Database::memory().unwrap());
        for (id, name) in [("a", "Lane A"), ("b", "Lane B")] {
            lane(&db, "claude", id, name);
            db.add_to_failover_queue("claude", id).unwrap();
        }
        db.set_current_provider("claude", "b").unwrap();
        enable_failover(&db, "claude").await;
        db.set_failover_paused("claude", true).unwrap();

        assert!(!db.failover_active("claude"));
        let providers = ProviderRouter::new(db.clone())
            .select_providers("claude", None, None)
            .await
            .unwrap();
        assert_eq!(providers.len(), 1);
        assert_eq!(providers[0].id, "b");

        db.set_failover_paused("claude", false).unwrap();
        assert!(db.failover_active("claude"));
        let providers = ProviderRouter::new(db)
            .select_providers("claude", None, None)
            .await
            .unwrap();
        assert_eq!(providers.len(), 2);
    }

    /// §3.3 T2：带规则的分组 fixture（poolRules + 可选模型成员）
    fn pool_with_rules(id: &str, members: serde_json::Value, rules: serde_json::Value) -> Provider {
        let mut p = Provider::with_id(
            id.to_string(),
            format!("Pool {id}"),
            json!({
                "poolMembers": members,
                "poolStrategy": "order",
                "poolRules": rules,
            }),
            None,
        );
        p.meta = Some(ProviderMeta {
            provider_type: Some(crate::services::route_pool::POOL_PROVIDER_TYPE.to_string()),
            ..Default::default()
        });
        p
    }

    /// T2 测试基建：lanes a/b + 单个分组（队列只放它，首位候选即组首）。
    async fn rules_pool_db(pool: Provider) -> Arc<Database> {
        let db = Arc::new(Database::memory().unwrap());
        for id in ["a", "b"] {
            db.save_provider(
                "claude",
                &Provider::with_id(id.into(), format!("P{id}"), json!({}), None),
            )
            .unwrap();
        }
        db.save_provider("claude", &pool).unwrap();
        db.add_to_failover_queue("claude", &pool.id).unwrap();
        enable_failover(&db, "claude").await;
        db
    }

    /// 图片规则命中 → 点名成员提到组首；无图请求保持成员序。
    #[tokio::test]
    #[serial]
    async fn rule_promotes_named_member_to_front() {
        let _home = TempHome::new();
        let pool = pool_with_rules(
            "pool-r",
            json!(["a", "b"]),
            json!([{"useLane": "b", "images": true}]),
        );
        let db = rules_pool_db(pool).await;
        let router = ProviderRouter::new(db);

        let img_body = json!({"input":[{"role":"user","content":[
            {"type":"input_text","text":"看"},
            {"type":"input_image","image_url":"data:image/png;base64,x"}
        ]}]});
        let req = plan_req_body(None, false, &img_body);
        let plan = router.plan(&req).await.unwrap();
        assert_eq!(plan.providers()[0].id, "b", "图片规则命中应点名 b");

        let txt_body = json!({"input":[{"role":"user","content":[
            {"type":"input_text","text":"hi"}
        ]}]});
        let req2 = plan_req_body(None, false, &txt_body);
        let plan2 = router.plan(&req2).await.unwrap();
        assert_eq!(plan2.providers()[0].id, "a", "无命中保持成员序");
    }

    /// §3.6 T5：plan.route_why 记命中规则的可读说明，同轮回传记"沿用"，
    /// 无命中为 None——最近请求回放的"为什么用这个模型"。
    #[tokio::test]
    #[serial]
    async fn route_why_records_rule_hit_and_turn_reuse() {
        let _home = TempHome::new();
        let pool = pool_with_rules(
            "pool-r",
            json!([{"lane": "a", "model": "big"}, {"lane": "b", "model": "small"}]),
            json!([{"useLane": "b", "useModel": "small", "effortMax": "medium"}]),
        );
        let db = rules_pool_db(pool).await;
        let router = ProviderRouter::new(db);

        // 新一轮 low → 命中"推理≤medium"判给 b/small
        let body = json!({"input":[{"role":"user","content":[
            {"type":"input_text","text":"hi"}
        ]}], "reasoning": {"effort": "low"}});
        let req = plan_req_body(Some("sess:w1"), false, &body);
        let plan = router.plan(&req).await.unwrap();
        let why = plan.route_why.as_deref().unwrap_or("");
        assert!(why.contains("规则:"), "why 应记命中条件: {why}");
        assert!(why.contains("推理≤medium"), "{why}");
        assert!(why.contains("small"), "why 应点名成员模型: {why}");

        // 同轮工具回传 → 沿用，why 记"同轮回传"
        let tool = json!({"input":[{"role":"user","content":[
            {"type":"input_text","text":"x"}
        ]},{"type":"function_call_output","output":"ok"}]});
        let req2 = plan_req_body(Some("sess:w1"), true, &tool);
        let plan2 = router.plan(&req2).await.unwrap();
        let why2 = plan2.route_why.as_deref().unwrap_or("");
        assert!(why2.contains("同轮回传"), "同轮应记沿用: {why2}");
        assert!(why2.contains("small"), "{why2}");

        // 新一轮 high → 无命中 → 无 why
        let plain = json!({"input":[{"role":"user","content":[
            {"type":"input_text","text":"hi"}
        ]}], "reasoning": {"effort": "high"}});
        let req3 = plan_req_body(Some("sess:w2"), false, &plain);
        let plan3 = router.plan(&req3).await.unwrap();
        assert!(
            plan3.route_why.is_none(),
            "无命中不应有 why: {:?}",
            plan3.route_why
        );
    }

    /// §3.3：一轮内工具回传沿用本轮开始时的判断，不重判。
    #[tokio::test]
    #[serial]
    async fn rule_decision_reused_within_turn() {
        let _home = TempHome::new();
        let pool = pool_with_rules(
            "pool-r",
            json!(["a", "b"]),
            json!([{"useLane": "b", "images": true}]),
        );
        let db = rules_pool_db(pool).await;
        let router = ProviderRouter::new(db);

        // 新一轮带图 → 判给 b，写入回合记忆
        let img_body = json!({"input":[{"role":"user","content":[
            {"type":"input_text","text":"看"},
            {"type":"input_image","image_url":"data:x"}
        ]}]});
        let req = plan_req_body(Some("sess:k1"), false, &img_body);
        let plan = router.plan(&req).await.unwrap();
        assert_eq!(plan.providers()[0].id, "b");

        // 同轮工具回传（无图）→ 沿用 b，不因 facts 改变重判
        let tool_body = json!({"input":[{"role":"user","content":[
            {"type":"input_text","text":"hi"}
        ]},{"type":"function_call_output","output":"ok"}]});
        let req2 = plan_req_body(Some("sess:k1"), true, &tool_body);
        let plan2 = router.plan(&req2).await.unwrap();
        assert_eq!(plan2.providers()[0].id, "b", "同轮回传应沿用本轮判断");
    }

    /// 规则被编辑指向另一成员 → 同轮记忆失效，走默认序（magpie
    /// tr.use 校验的移植语义）。
    #[tokio::test]
    #[serial]
    async fn rule_decision_dropped_when_rule_changes() {
        let _home = TempHome::new();
        let pool = pool_with_rules(
            "pool-r",
            json!(["a", "b"]),
            json!([{"useLane": "b", "images": true}]),
        );
        let db = rules_pool_db(pool).await;
        let router = ProviderRouter::new(db.clone());

        let img_body = json!({"input":[{"role":"user","content":[
            {"type":"input_image","image_url":"data:x"}
        ]}]});
        let req = plan_req_body(Some("sess:k2"), false, &img_body);
        let plan = router.plan(&req).await.unwrap();
        assert_eq!(plan.providers()[0].id, "b");

        // 改规则：点名 a
        let mut p = db.get_provider_by_id("pool-r", "claude").unwrap().unwrap();
        p.settings_config["poolRules"] = json!([{"useLane": "a", "images": true}]);
        db.save_provider("claude", &p).unwrap();

        let tool_body = json!({"input":[{"type":"function_call_output","output":"ok"}]});
        let req2 = plan_req_body(Some("sess:k2"), true, &tool_body);
        let plan2 = router.plan(&req2).await.unwrap();
        assert_eq!(plan2.providers()[0].id, "a", "规则改指 a 后同轮不再钉 b");
    }

    /// 压缩请求独立命中且不写回合记忆——其后新一轮仍按默认序走。
    #[tokio::test]
    #[serial]
    async fn compact_rule_routes_standalone_without_caching() {
        let _home = TempHome::new();
        let pool = pool_with_rules(
            "pool-r",
            json!(["a", "b"]),
            json!([{"useLane": "b", "compact": true}]),
        );
        let db = rules_pool_db(pool).await;
        let router = ProviderRouter::new(db);

        let compact_body = json!({"input":[
            {"role":"user","content":[{"type":"input_text","text":"You are performing a CONTEXT CHECKPOINT COMPACTION. Summarize…"}]}
        ]});
        let req = plan_req_body(Some("sess:k3"), false, &compact_body);
        let plan = router.plan(&req).await.unwrap();
        assert_eq!(plan.providers()[0].id, "b", "压缩请求独立命中便宜成员");
        assert_eq!(router.turn_rules.len(), 0, "压缩命中不写回合记忆");

        // 新一轮普通请求：无命中 → 默认序 a
        let plain = json!({"input":[{"role":"user","content":[
            {"type":"input_text","text":"下一个问题"}
        ]}]});
        let req2 = plan_req_body(Some("sess:k3"), false, &plain);
        let plan2 = router.plan(&req2).await.unwrap();
        assert_eq!(plan2.providers()[0].id, "a");
    }

    /// 模板形态：members {a:big, b:small} + 规则 {effortMax:medium → b}。
    /// low→b；high→a；未指定→a（§3.5 未指定走强模型）。
    #[tokio::test]
    #[serial]
    async fn effort_max_routes_cheap_member() {
        let _home = TempHome::new();
        let pool = pool_with_rules(
            "pool-r",
            json!([{"lane": "a", "model": "big"}, {"lane": "b", "model": "small"}]),
            json!([{"useLane": "b", "useModel": "small", "effortMax": "medium"}]),
        );
        let db = rules_pool_db(pool).await;
        let router = ProviderRouter::new(db);

        let mk = |effort: Option<&str>| {
            let mut b = json!({"input":[{"role":"user","content":[
                {"type":"input_text","text":"hi"}
            ]}]});
            if let Some(e) = effort {
                b["reasoning"] = json!({"effort": e});
            }
            b
        };
        for (effort, want) in [
            (Some("low"), "b"),
            (Some("medium"), "b"),
            (Some("high"), "a"),
            (None, "a"),
        ] {
            let body = mk(effort);
            let req = plan_req_body(None, false, &body);
            let plan = router.plan(&req).await.unwrap();
            assert_eq!(plan.providers()[0].id, want, "effort={effort:?}");
        }
    }

    /// 回归：新一轮无命中必须覆盖旧轮记忆——旧轮的命中不得误伤
    /// 新一轮的同轮工具回传（magpie Held/use=="" 语义）。
    #[tokio::test]
    #[serial]
    async fn new_turn_without_hit_clears_prior_decision() {
        let _home = TempHome::new();
        let pool = pool_with_rules(
            "pool-r",
            json!(["a", "b"]),
            json!([{"useLane": "b", "images": true}]),
        );
        let db = rules_pool_db(pool).await;
        let router = ProviderRouter::new(db);

        // 轮1：带图 → 判给 b
        let img_body = json!({"input":[{"role":"user","content":[
            {"type":"input_image","image_url":"data:x"}
        ]}]});
        let req = plan_req_body(Some("sess:k9"), false, &img_body);
        assert_eq!(router.plan(&req).await.unwrap().providers()[0].id, "b");

        // 轮2：新一轮无图 → 无命中，按默认序 a，且清掉 b 的记忆
        let plain = json!({"input":[{"role":"user","content":[
            {"type":"input_text","text":"新一轮"}
        ]}]});
        let req2 = plan_req_body(Some("sess:k9"), false, &plain);
        assert_eq!(router.plan(&req2).await.unwrap().providers()[0].id, "a");

        // 轮2 的工具回传：不得沿用轮1的 b
        let tool = json!({"input":[{"type":"function_call_output","output":"ok"}]});
        let req3 = plan_req_body(Some("sess:k9"), true, &tool);
        assert_eq!(
            router.plan(&req3).await.unwrap().providers()[0].id,
            "a",
            "新一轮已判默认序，同轮回传不得沿用旧轮的 b"
        );
    }

    /// 上下文条件：体÷4 与上轮上报 input 取大后 ≥N 命中。
    #[tokio::test]
    #[serial]
    async fn tokens_rule_uses_reported_input_floor() {
        let _home = TempHome::new();
        let pool = pool_with_rules(
            "pool-r",
            json!(["a", "b"]),
            json!([{"useLane": "b", "tokens": 100000}]),
        );
        let db = rules_pool_db(pool).await;
        let router = ProviderRouter::new(db);

        let small = json!({"input":[{"role":"user","content":[
            {"type":"input_text","text":"hi"}
        ]}]});
        let req = plan_req_body(Some("sess:k4"), false, &small);
        let plan = router.plan(&req).await.unwrap();
        assert_eq!(plan.providers()[0].id, "a", "小请求不达阈值");

        // 上游上轮报告 120k input → 下限命中
        router.note_turn_input("sess:k4", 120_000);
        let req2 = plan_req_body(Some("sess:k4"), false, &small);
        let plan2 = router.plan(&req2).await.unwrap();
        assert_eq!(
            plan2.providers()[0].id,
            "b",
            "上轮 input 下限应触发阈值规则"
        );
    }

    #[tokio::test]
    #[serial]
    async fn test_pool_expands_to_members_in_queue() {
        let _home = TempHome::new();
        let db = Arc::new(Database::memory().unwrap());
        for id in ["a", "b", "c"] {
            db.save_provider(
                "claude",
                &Provider::with_id(id.into(), format!("P{id}"), json!({}), None),
            )
            .unwrap();
        }
        db.save_provider("claude", &pool_provider("pool-1", &["b", "c"], "order"))
            .unwrap();
        db.add_to_failover_queue("claude", "a").unwrap();
        db.add_to_failover_queue("claude", "pool-1").unwrap();
        enable_failover(&db, "claude").await;

        let router = ProviderRouter::new(db);
        let providers = router.select_providers("claude", None, None).await.unwrap();
        assert_eq!(
            providers.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(),
            vec!["a", "b", "c"]
        );
    }

    #[tokio::test]
    #[serial]
    async fn test_pool_member_deduped_with_queue() {
        let _home = TempHome::new();
        let db = Arc::new(Database::memory().unwrap());
        for id in ["a", "b"] {
            db.save_provider(
                "claude",
                &Provider::with_id(id.into(), format!("P{id}"), json!({}), None),
            )
            .unwrap();
        }
        // a 独立在队列 + 又是分组成员 → 只出现一次
        db.save_provider("claude", &pool_provider("pool-1", &["a", "b"], "order"))
            .unwrap();
        db.add_to_failover_queue("claude", "a").unwrap();
        db.add_to_failover_queue("claude", "pool-1").unwrap();
        enable_failover(&db, "claude").await;

        let router = ProviderRouter::new(db);
        let providers = router.select_providers("claude", None, None).await.unwrap();
        assert_eq!(
            providers.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(),
            vec!["a", "b"]
        );
    }

    #[tokio::test]
    #[serial]
    async fn test_pool_rotate_strategy_rotates_within_members() {
        let _home = TempHome::new();
        let db = Arc::new(Database::memory().unwrap());
        for id in ["a", "b", "c"] {
            db.save_provider(
                "claude",
                &Provider::with_id(id.into(), format!("P{id}"), json!({}), None),
            )
            .unwrap();
        }
        db.save_provider(
            "claude",
            &pool_provider("pool-1", &["a", "b", "c"], "rotate"),
        )
        .unwrap();
        db.add_to_failover_queue("claude", "pool-1").unwrap();
        enable_failover(&db, "claude").await;

        let router = ProviderRouter::new(db);
        let first = router.select_providers("claude", None, None).await.unwrap();
        let second = router.select_providers("claude", None, None).await.unwrap();
        assert_eq!(first[0].id, "a");
        assert_eq!(second[0].id, "b"); // 分组成员独立轮转
    }

    #[tokio::test]
    #[serial]
    async fn test_pool_member_circuit_open_is_skipped() {
        let _home = TempHome::new();
        let db = Arc::new(Database::memory().unwrap());
        for id in ["a", "b"] {
            db.save_provider(
                "claude",
                &Provider::with_id(id.into(), format!("P{id}"), json!({}), None),
            )
            .unwrap();
        }
        db.save_provider("claude", &pool_provider("pool-1", &["a", "b"], "order"))
            .unwrap();
        db.add_to_failover_queue("claude", "pool-1").unwrap();
        enable_failover(&db, "claude").await;

        let router = ProviderRouter::new(db);
        let breaker = router.get_or_create_circuit_breaker("claude:a").await;
        // claude 端 seed 阈值 8（init_proxy_config_rows），压满再断言 Open
        for _ in 0..10 {
            breaker.record_failure(false).await;
        }

        let providers = router.select_providers("claude", None, None).await.unwrap();
        assert_eq!(
            providers.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(),
            vec!["b"]
        );
    }

    #[tokio::test]
    #[serial]
    async fn test_failover_disabled_expands_current_pool() {
        let _home = TempHome::new();
        let db = Arc::new(Database::memory().unwrap());
        for id in ["a", "b"] {
            db.save_provider(
                "claude",
                &Provider::with_id(id.into(), format!("P{id}"), json!({}), None),
            )
            .unwrap();
        }
        db.save_provider("claude", &pool_provider("pool-1", &["a", "b"], "order"))
            .unwrap();
        db.set_current_provider("claude", "pool-1").unwrap();
        // 故障转移关闭：当前=分组 → 展开成员（成员熔断仍然生效，
        // 与队列内展开语义一致）

        let router = ProviderRouter::new(db);
        let providers = router.select_providers("claude", None, None).await.unwrap();
        assert_eq!(
            providers.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(),
            vec!["a", "b"]
        );
    }

    // ---------- 分组模型过滤（poolModels） ----------

    fn pool_with_models(id: &str, members: &[&str], models: &[&str]) -> Provider {
        let mut p = pool_provider(id, members, "order");
        p.settings_config["poolModels"] = json!(models);
        p
    }

    #[tokio::test]
    #[serial]
    async fn test_pool_model_mismatch_skips_to_next_lane() {
        let _home = TempHome::new();
        let db = Arc::new(Database::memory().unwrap());
        // 注意：队列顺序按 id 字典序兜底（无 sort_index），"zz" 前缀让兜底排在池后
        for id in ["sonnet-a", "sonnet-b", "zz-cheap"] {
            db.save_provider(
                "claude",
                &Provider::with_id(id.into(), format!("P{id}"), json!({}), None),
            )
            .unwrap();
        }
        db.save_provider(
            "claude",
            &pool_with_models(
                "pool-sonnet",
                &["sonnet-a", "sonnet-b"],
                &["claude-sonnet*"],
            ),
        )
        .unwrap();
        db.add_to_failover_queue("claude", "pool-sonnet").unwrap();
        db.add_to_failover_queue("claude", "zz-cheap").unwrap();
        enable_failover(&db, "claude").await;

        let router = ProviderRouter::new(db);
        // 命中的请求：池照常展开
        let providers = router
            .select_providers("claude", None, Some("claude-sonnet-4-5"))
            .await
            .unwrap();
        assert_eq!(
            providers.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(),
            vec!["sonnet-a", "sonnet-b", "zz-cheap"]
        );
        // 不命中的请求：整组跳过，只剩后续队列成员
        let providers = router
            .select_providers("claude", None, Some("claude-haiku-4-5"))
            .await
            .unwrap();
        assert_eq!(
            providers.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(),
            vec!["zz-cheap"]
        );
        // 无模型的请求（模型列表等端点）：分组不过滤，照常展开
        let providers = router.select_providers("claude", None, None).await.unwrap();
        assert_eq!(
            providers.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(),
            vec!["sonnet-a", "sonnet-b", "zz-cheap"]
        );
    }

    #[tokio::test]
    #[serial]
    async fn test_pool_model_mismatch_errors_when_nothing_else() {
        let _home = TempHome::new();
        let db = Arc::new(Database::memory().unwrap());
        db.save_provider(
            "claude",
            &Provider::with_id("a".into(), "Pa".into(), json!({}), None),
        )
        .unwrap();
        db.save_provider(
            "claude",
            &pool_with_models("pool-1", &["a"], &["claude-sonnet*"]),
        )
        .unwrap();
        db.add_to_failover_queue("claude", "pool-1").unwrap();
        enable_failover(&db, "claude").await;

        let router = ProviderRouter::new(db);
        let err = router
            .select_providers("claude", None, Some("gpt-5"))
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::NoProvidersConfigured));
    }

    #[tokio::test]
    #[serial]
    async fn test_current_pool_model_mismatch_returns_empty() {
        let _home = TempHome::new();
        let db = Arc::new(Database::memory().unwrap());
        db.save_provider(
            "claude",
            &Provider::with_id("a".into(), "Pa".into(), json!({}), None),
        )
        .unwrap();
        db.save_provider(
            "claude",
            &pool_with_models("pool-1", &["a"], &["claude-sonnet*"]),
        )
        .unwrap();
        db.set_current_provider("claude", "pool-1").unwrap();
        // 故障转移关闭 + 当前=带模型过滤的分组：不匹配 → 无可用线路

        let router = ProviderRouter::new(db);
        let err = router
            .select_providers("claude", None, Some("claude-haiku-4-5"))
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::NoProvidersConfigured));
        let providers = router
            .select_providers("claude", None, Some("claude-sonnet-4-5"))
            .await
            .unwrap();
        assert_eq!(providers[0].id, "a");
    }

    #[tokio::test]
    #[serial]
    async fn test_failover_on_empty_queue_falls_back_to_current() {
        let _home = TempHome::new();
        let db = Arc::new(Database::memory().unwrap());
        db.save_provider(
            "claude",
            &Provider::with_id("a".into(), "Pa".into(), json!({}), None),
        )
        .unwrap();
        db.set_current_provider("claude", "a").unwrap();
        // 队列完全为空（用户手动移除了所有入队项）
        enable_failover(&db, "claude").await;

        let router = ProviderRouter::new(db);
        let providers = router.select_providers("claude", None, None).await.unwrap();
        assert_eq!(providers.len(), 1);
        assert_eq!(providers[0].id, "a");
    }

    #[tokio::test]
    #[serial]
    async fn test_failover_on_dead_queue_falls_back_to_current() {
        let _home = TempHome::new();
        let db = Arc::new(Database::memory().unwrap());
        db.save_provider(
            "claude",
            &Provider::with_id("a".into(), "Pa".into(), json!({}), None),
        )
        .unwrap();
        db.set_current_provider("claude", "a").unwrap();
        // 队列只有一条"幽灵"项（provider 已被删除）
        db.add_to_failover_queue("claude", "ghost").unwrap();
        enable_failover(&db, "claude").await;

        let router = ProviderRouter::new(db);
        let providers = router.select_providers("claude", None, None).await.unwrap();
        assert_eq!(providers.len(), 1);
        assert_eq!(providers[0].id, "a");
    }

    #[tokio::test]
    #[serial]
    async fn test_failover_on_empty_queue_expands_current_pool() {
        let _home = TempHome::new();
        let db = Arc::new(Database::memory().unwrap());
        for id in ["m1", "m2"] {
            db.save_provider(
                "claude",
                &Provider::with_id(id.into(), format!("P{id}"), json!({}), None),
            )
            .unwrap();
        }
        let pool =
            crate::services::route_pool::create_route_pool(db.as_ref(), "claude", "分组").unwrap();
        crate::services::route_pool::update_route_pool(
            db.as_ref(),
            "claude",
            &pool.id,
            None,
            Some(&[pool_member("m1"), pool_member("m2")]),
            None,
            None,
            None,
        )
        .unwrap();
        // 当前供应商=分组本体；update_route_pool 已把分组入队，这里再移出模拟空队列
        db.remove_from_failover_queue("claude", &pool.id).unwrap();
        db.set_current_provider("claude", &pool.id).unwrap();
        crate::settings::set_current_provider(&crate::app_config::AppType::Claude, Some(&pool.id))
            .unwrap();
        enable_failover(&db, "claude").await;

        let router = ProviderRouter::new(db);
        let providers = router.select_providers("claude", None, None).await.unwrap();
        assert_eq!(
            providers.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(),
            vec!["m1", "m2"],
            "空队列 + 当前=分组时应展开成员而不是全灭"
        );
    }

    /// `rd/<分组名>` 直通：跳过队列顺序与当前供应商，直接展开分组成员。
    /// 即使故障转移关闭也应生效——客户端模型名即路由目标。
    #[tokio::test]
    #[serial]
    async fn rd_alias_expands_named_pool_bypassing_queue() {
        let _home = TempHome::new();
        let db = Arc::new(Database::memory().unwrap());

        let m1 = Provider::with_id("m1".to_string(), "Member1".to_string(), json!({}), None);
        let m2 = Provider::with_id("m2".to_string(), "Member2".to_string(), json!({}), None);
        let other = Provider::with_id("other".to_string(), "Other".to_string(), json!({}), None);
        db.save_provider("claude", &m1).unwrap();
        db.save_provider("claude", &m2).unwrap();
        db.save_provider("claude", &other).unwrap();
        // 当前供应商是 other，队列里也只有 other——别名点名仍应只给分组成员
        db.set_current_provider("claude", "other").unwrap();
        db.add_to_failover_queue("claude", "other").unwrap();

        let pool =
            crate::services::route_pool::create_route_pool(db.as_ref(), "claude", "分组A").unwrap();
        crate::services::route_pool::update_route_pool(
            db.as_ref(),
            "claude",
            &pool.id,
            None,
            Some(&[pool_member("m1"), pool_member("m2")]),
            None,
            None,
            None,
        )
        .unwrap();

        let router = ProviderRouter::new(db);
        let providers = router
            .select_providers("claude", None, Some("rd/分组A"))
            .await
            .unwrap();
        assert_eq!(
            providers.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(),
            vec!["m1", "m2"],
            "rd/ 别名应直接展开被点名分组的成员"
        );
    }

    /// 别名点名不受分组模型模式过滤约束：poolModels 是队列被动命中用的，
    /// 用户显式选了 rd/X 就是明确承接。
    #[tokio::test]
    #[serial]
    async fn rd_alias_ignores_pool_model_filter() {
        let _home = TempHome::new();
        let db = Arc::new(Database::memory().unwrap());

        let m1 = Provider::with_id("m1".to_string(), "Member1".to_string(), json!({}), None);
        db.save_provider("claude", &m1).unwrap();

        let pool =
            crate::services::route_pool::create_route_pool(db.as_ref(), "claude", "窄组").unwrap();
        crate::services::route_pool::update_route_pool(
            db.as_ref(),
            "claude",
            &pool.id,
            None,
            Some(&[pool_member("m1")]),
            None,
            Some(&["gpt-*".to_string()]),
            None,
        )
        .unwrap();

        let router = ProviderRouter::new(db);
        // 模型过滤是 gpt-*，但 rd/ 点名仍然要服务
        let providers = router
            .select_providers("claude", None, Some("rd/窄组"))
            .await
            .unwrap();
        assert_eq!(providers[0].id, "m1");
    }

    /// 未知别名如实报错：不能静默落到队列去服务一个用户没选的线。
    #[tokio::test]
    #[serial]
    async fn rd_alias_unknown_pool_errors() {
        let _home = TempHome::new();
        let db = Arc::new(Database::memory().unwrap());
        let m1 = Provider::with_id("m1".to_string(), "Member1".to_string(), json!({}), None);
        db.save_provider("claude", &m1).unwrap();
        db.add_to_failover_queue("claude", "m1").unwrap();

        let router = ProviderRouter::new(db);
        let err = router
            .select_providers("claude", None, Some("rd/不存在"))
            .await
            .unwrap_err();
        assert_eq!(err.to_string(), AppError::NoProvidersConfigured.to_string());
    }

    /// §3.1 T0：成员 {lane,model,effort} 展开后 routeMember 戳打在候选
    /// 克隆上，实发模型归因（effective_outbound_model）取成员指定模型。
    #[tokio::test]
    #[serial]
    async fn pool_member_model_stamp_drives_attribution() {
        let _home = TempHome::new();
        let db = Arc::new(Database::memory().unwrap());
        for (id, name) in [("m1", "M1"), ("m2", "M2")] {
            db.save_provider(
                "claude",
                &Provider::with_id(id.to_string(), name.to_string(), json!({}), None),
            )
            .unwrap();
        }
        let pool = crate::services::route_pool::create_route_pool(db.as_ref(), "claude", "指定组")
            .unwrap();
        crate::services::route_pool::update_route_pool(
            db.as_ref(),
            "claude",
            &pool.id,
            None,
            Some(&[
                crate::services::route_pool::PoolMember {
                    lane: "m1".to_string(),
                    model: Some("gpt-6.1-sol".to_string()),
                    effort: Some("xhigh".to_string()),
                },
                pool_member("m2"),
            ]),
            None,
            None,
            None,
        )
        .unwrap();

        let router = ProviderRouter::new(db);
        let providers = router
            .select_providers("claude", None, Some("rd/指定组"))
            .await
            .unwrap();
        assert_eq!(providers.len(), 2);

        use crate::services::route_pool::{member_effort_override, member_model_override};
        assert_eq!(
            member_model_override(&providers[0]).as_deref(),
            Some("gpt-6.1-sol")
        );
        assert_eq!(
            member_effort_override(&providers[0]).as_deref(),
            Some("xhigh")
        );
        assert!(member_model_override(&providers[1]).is_none());

        // 归因：成员模型优先于请求模型与 rd/ 别名
        assert_eq!(
            crate::proxy::providers::effective_outbound_model("codex", &providers[0], "rd/指定组"),
            "gpt-6.1-sol"
        );
        assert_eq!(
            crate::proxy::providers::effective_outbound_model(
                "claude",
                &providers[1],
                "claude-stub"
            ),
            "claude-stub"
        );
    }
    /// U12：同线路+同模型连续两次首包超时 → 按模型休息，
    /// 下一轮先选其他线路。
    #[tokio::test]
    #[serial]
    async fn repeated_first_byte_timeout_rests_model() {
        let _home = TempHome::new();
        let db = failover_app(&["a", "b"]).await;
        let router = ProviderRouter::new(db);
        fn req<'a>(m: &'a str) -> RouteRequest<'a> {
            RouteRequest {
                app_type: "claude",
                session_key: None,
                request_model: Some(m),
                conv_key: None,
                within_turn: false,
                body: None,
                verdict: None,
            }
        }
        let ids = |plan: &RoutePlan| {
            plan.candidates
                .iter()
                .map(|(p, _)| p.id.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(&router.plan(&req("m1")).await.unwrap()), ["a", "b"]);

        let fb = crate::proxy::rest::ClassifiedFailure {
            class: crate::proxy::rest::FailClass::FirstByteTimeout,
            retry_after: None,
            resets_at: None,
            summary: "首包超时".to_string(),
        };
        let model_key = || crate::proxy::rest::RestKey {
            app_type: "claude".to_string(),
            provider_id: "a".to_string(),
            model: Some("m1".to_string()),
        };
        let lane_key = || crate::proxy::rest::RestKey {
            app_type: "claude".to_string(),
            provider_id: "a".to_string(),
            model: None,
        };

        // 第一次同模型首包超时：streak=1，仍按整条线路休息（现有行为）
        assert_eq!(router.rest_table.note_first_byte_timeout(&model_key()), 1);
        router
            .rest_table
            .record_failure(lane_key(), &fb, std::time::Instant::now());
        router.rest_table.clear(&lane_key()); // 模拟休息到期
        assert!(router
            .rest_table
            .view(&model_key(), std::time::Instant::now())
            .is_none());

        // 第二次连续：streak=2 → forwarder 写模型作用域休息
        assert_eq!(router.rest_table.note_first_byte_timeout(&model_key()), 2);
        router
            .rest_table
            .record_failure(model_key(), &fb, std::time::Instant::now());
        assert!(router
            .rest_table
            .view(&model_key(), std::time::Instant::now())
            .is_some());

        // 下一轮：a 因模型级休息沉底为探测候选，b 先选
        let plan = router.plan(&req("m1")).await.unwrap();
        assert_eq!(ids(&plan), ["b", "a"]);
        assert!(matches!(plan.candidates[1].1, CandidateState::Probe));

        // 线路成功应答打断连续计数（下一轮再超时从 1 计起）
        router.rest_table.clear_first_byte_counts("claude", "a");
        assert_eq!(router.rest_table.note_first_byte_timeout(&model_key()), 1);
    }

    /// U12：被过滤或休息的线路及原因写进 route_why（决策记录）。
    #[tokio::test]
    #[serial]
    async fn route_why_lists_excluded_lanes() {
        let _home = TempHome::new();
        let db = failover_app(&["a", "b"]).await;
        // c 只作分组成员存在（不入队），分组只配 opus——请求 sonnet-x 时整组跳过
        db.save_provider(
            "claude",
            &Provider::with_id("c".to_string(), "Provider c".to_string(), json!({}), None),
        )
        .unwrap();
        let mut pool = pool_provider("opus-pool", &["c"], "order");
        pool.settings_config["poolModels"] = json!(["opus*"]);
        db.save_provider("claude", &pool).unwrap();
        db.add_to_failover_queue("claude", "opus-pool").unwrap();
        let router = ProviderRouter::new(db);

        // a、b 线路级休息：b 休得更久被剔除，a 最早恢复留作探测
        let fail = crate::proxy::rest::ClassifiedFailure {
            class: crate::proxy::rest::FailClass::Transport,
            retry_after: None,
            resets_at: None,
            summary: "test".to_string(),
        };
        let lane_key = |id: &str| crate::proxy::rest::RestKey {
            app_type: "claude".to_string(),
            provider_id: id.to_string(),
            model: None,
        };
        let now = std::time::Instant::now();
        router.rest_table.record_failure(lane_key("a"), &fail, now);
        router.rest_table.record_failure(lane_key("b"), &fail, now);
        // b 再记一次 → backoff 翻倍，恢复时间晚于 a
        router.rest_table.record_failure(lane_key("b"), &fail, now);

        let req = RouteRequest {
            app_type: "claude",
            session_key: None,
            request_model: Some("sonnet-x"),
            conv_key: None,
            within_turn: false,
            body: None,
            verdict: None,
        };
        let plan = router.plan(&req).await.unwrap();
        // 只剩 a（探测候选）：b 被剔除、opus-pool 被模型过滤
        assert_eq!(plan.candidates.len(), 1);
        assert_eq!(plan.candidates[0].0.id, "a");
        let why = plan.route_why.expect("排除原因应写进 route_why");
        assert!(
            why.contains("opus-pool") && why.contains("不提供 sonnet-x"),
            "分组模型不匹配原因应出现: {why}"
        );
        assert!(
            why.contains("Provider b") && why.contains("休息至"),
            "被剔除的休息线路及截止时间应出现: {why}"
        );
    }

    // ---------- R2：裸模型自动匹配分组 / 派生自动组 ----------

    /// 线路目录提供 astra 的夹具：a(modelCatalog 原样)、b(不含)、
    /// c（厂商前缀+点写法——归一后同为 astra）。
    async fn astra_lanes() -> Arc<Database> {
        let db = failover_app(&["a", "b", "c"]).await;
        for (id, cat) in [
            (
                "a",
                json!({"modelCatalog": {"models": [{"model": "gpt-6-astra"}]}}),
            ),
            (
                "b",
                json!({"modelCatalog": {"models": [{"model": "gpt-6-mini"}]}}),
            ),
            (
                "c",
                json!({"modelCatalog": {"models": [{"model": "openai/gpt-6.astra"}]}}),
            ),
        ] {
            let mut p = db
                .get_provider_by_id(id, "claude")
                .unwrap()
                .expect("fixture lane");
            p.settings_config = cat;
            db.save_provider("claude", &p).unwrap();
        }
        db
    }

    fn model_req<'a>(model: &'a str) -> RouteRequest<'a> {
        RouteRequest {
            app_type: "claude",
            session_key: None,
            request_model: Some(model),
            conv_key: None,
            within_turn: false,
            body: None,
            verdict: None,
        }
    }

    /// R2 req1：裸模型名 → 无用户分组命中 → 派生自动组 =
    /// 所有提供该模型的启用线路（按队列序），不提供的线路不候选。
    #[tokio::test]
    #[serial]
    async fn bare_model_routes_through_lanes_offering_it() {
        let _home = TempHome::new();
        let db = astra_lanes().await;
        let router = ProviderRouter::new(db);

        let plan = router.plan(&model_req("gpt-6-astra")).await.unwrap();
        let ids: Vec<&str> = plan.candidates.iter().map(|(p, _)| p.id.as_str()).collect();
        assert_eq!(ids, vec!["a", "c"], "候选应恰为提供 astra 的线路");
        let why = plan.route_why.expect("派生组应写决策说明");
        assert!(why.contains("gpt-6-astra"), "{why}");
    }

    /// R2 req1：用户分组成员提供该模型 → 整组接管（优先于派生组），
    /// 命中组名写进 route_why。
    #[tokio::test]
    #[serial]
    async fn bare_model_prefers_user_group_member() {
        let _home = TempHome::new();
        let db = astra_lanes().await;
        let mut pool = pool_provider("pool-u", &[], "order");
        pool.name = "难题给强模型".to_string();
        pool.settings_config["poolMembers"] = json!([
            {"lane": "a", "model": "gpt-6-astra"},
            {"lane": "b", "model": "gpt-6-mini"}
        ]);
        db.save_provider("claude", &pool).unwrap();
        let router = ProviderRouter::new(db);

        let plan = router.plan(&model_req("gpt-6-astra")).await.unwrap();
        let ids: Vec<&str> = plan.candidates.iter().map(|(p, _)| p.id.as_str()).collect();
        // 会话端选了 astra：只有盖 astra 戳的成员 a 候选；盖 mini 戳的
        // b 不参与（它会把请求改写成 mini），组外线路 c 不候选
        assert_eq!(ids, vec!["a"]);
        assert_eq!(
            crate::services::route_pool::member_model_override(&plan.candidates[0].0).as_deref(),
            Some("gpt-6-astra")
        );
        let why = plan.route_why.expect("分组命中应写决策说明");
        assert!(
            why.contains("难题给强模型"),
            "命中的分组名应写进 route_why: {why}"
        );
    }

    /// 会话端组内模型自选（magpie group/model）：rd/<组>/<模型> 钉组+
    /// 钉模型——只落到盖该模型戳的成员；未盖戳成员补打钉选戳，上游
    /// 收到的就是用户选的模型；整组别名 rd/<组> 照旧全成员。
    #[tokio::test]
    #[serial]
    async fn rd_pool_model_alias_pins_member_model() {
        let _home = TempHome::new();
        let db = astra_lanes().await;
        let mut pool = pool_provider("pool-u", &[], "order");
        pool.name = "codex-2".to_string();
        pool.settings_config["poolMembers"] = json!([
            {"lane": "a", "model": "gpt-6-astra"},
            {"lane": "b", "model": "gpt-6-mini"},
            {"lane": "c"}
        ]);
        db.save_provider("claude", &pool).unwrap();
        let router = ProviderRouter::new(db);

        // 会话端选 codex-2/gpt-6-astra：a 戳中候选；c 未盖戳→跟随请求
        // 候选并补打 astra 钉选戳；b 盖 mini 戳被排除
        let plan = router
            .plan(&model_req("rd/codex-2/gpt-6-astra"))
            .await
            .unwrap();
        let ids: Vec<&str> = plan.candidates.iter().map(|(p, _)| p.id.as_str()).collect();
        assert_eq!(ids, vec!["a", "c"]);
        assert_eq!(
            crate::services::route_pool::member_model_override(&plan.candidates[1].0).as_deref(),
            Some("gpt-6-astra"),
            "未盖戳成员 c 应补打钉选模型戳"
        );

        // 选 codex-2/gpt-6-mini：只剩 b；c 出站发 mini（跟随+钉选戳）
        let plan = router
            .plan(&model_req("rd/codex-2/gpt-6-mini"))
            .await
            .unwrap();
        let ids: Vec<&str> = plan.candidates.iter().map(|(p, _)| p.id.as_str()).collect();
        assert_eq!(ids, vec!["b", "c"]);
        // 组名大小写不敏感
        let plan = router
            .plan(&model_req("rd/CODEX-2/gpt-6-astra"))
            .await
            .unwrap();
        assert_eq!(plan.candidates[0].0.id, "a");
        // 整组别名照旧：不按模型过滤，全成员入列
        let plan = router.plan(&model_req("rd/codex-2")).await.unwrap();
        let ids: Vec<&str> = plan.candidates.iter().map(|(p, _)| p.id.as_str()).collect();
        assert_eq!(ids, vec!["a", "b", "c"]);
    }

    /// R2 req5：rd/auto/<model> 旧别名 ≡ 裸模型 <model>，
    /// 候选与裸名完全一致；别名永久可用。
    #[tokio::test]
    #[serial]
    async fn legacy_rd_auto_alias_still_routes() {
        let _home = TempHome::new();
        let db = astra_lanes().await;
        let router = ProviderRouter::new(db);

        let bare = router.plan(&model_req("gpt-6-astra")).await.unwrap();
        let alias = router
            .plan(&model_req("rd/auto/gpt-6-astra"))
            .await
            .unwrap();
        let bare_ids: Vec<&str> = bare.candidates.iter().map(|(p, _)| p.id.as_str()).collect();
        let alias_ids: Vec<&str> = alias
            .candidates
            .iter()
            .map(|(p, _)| p.id.as_str())
            .collect();
        assert_eq!(alias_ids, bare_ids);
        assert_eq!(alias_ids, vec!["a", "c"]);
    }

    /// R2 req3/req5 反面：选路只读目录现算，绝不落库——plan 之后库里
    /// 没有任何 poolAuto 分组行、没有 auto/ 命名的分组。
    #[tokio::test]
    #[serial]
    async fn auto_groups_not_stored() {
        let _home = TempHome::new();
        let db = astra_lanes().await;
        let providers_before = db.get_all_providers("claude").unwrap().len();
        let router = ProviderRouter::new(db.clone());
        router.plan(&model_req("gpt-6-astra")).await.unwrap();

        let all = db.get_all_providers("claude").unwrap();
        assert_eq!(all.len(), providers_before, "选路不得新增 provider 行");
        assert!(all.values().all(|p| {
            !p.is_route_pool()
                || p.settings_config
                    .get(crate::services::route_templates::POOL_AUTO_KEY)
                    .is_none()
        }));
        assert!(all.values().all(|p| !p.name.starts_with("auto/")));
    }

    /// R2 req3：目录拉取失败时用最近一次成功的目录缓存——
    /// plan 只读 relay_models_cache，不做实时拉取。
    #[tokio::test]
    #[serial]
    async fn catalog_fetch_failure_uses_last_good() {
        let _home = TempHome::new();
        let db = failover_app(&["universal-claude-relay-g1", "b"]).await;
        // last-good 缓存：g1 分组提供 astra
        crate::services::route_templates::cache_relay_groups(
            &db,
            &[crate::relay::RelayGroupModels {
                group: "g1".to_string(),
                ratio: Some(1.0),
                models: vec![crate::relay::RelayModelInfo {
                    id: "gpt-6-astra".to_string(),
                    description: None,
                    tags: vec![],
                    model_ratio: None,
                    group_ratio: None,
                    model_price: None,
                    quota_type: None,
                    completion_ratio: None,
                }],
            }],
        );
        let router = ProviderRouter::new(db);

        let plan = router.plan(&model_req("gpt-6-astra")).await.unwrap();
        let ids: Vec<&str> = plan.candidates.iter().map(|(p, _)| p.id.as_str()).collect();
        assert_eq!(
            ids,
            vec!["universal-claude-relay-g1"],
            "缓存目录应驱动提供判定"
        );
    }
}
