//! R4 意图判断决策服务（照搬 magpie gateway/decide.go + classify.go）。
//!
//! 分组规则的「意图」条件与成员的「自动」推理档依赖一个外部决策服务：
//! 每轮开始时问一次（System One 协议，一次请求同时回答意图+推理强度），
//! 同轮后续请求沿用；同消息 10 分钟缓存；失败后 30 秒冷却不再打扰；
//! 超时/出错/不确信静默落到原路由行为，不发请求失败。
//! 发给决策服务的文本先过脱敏，脱敏失败则不发（fails closed）。
//! 决策调用不算进线路的「今日 N 次」，用量单独计。

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

pub const JEV_LATEST: &str = "jev-latest";
/// magpie jevSure：确信度低于此不采用意图判断。
const SURE_MIN: f64 = 0.4;
/// 同消息+同意图集答案缓存（magpie classifyKeep）。
const KEEP: Duration = Duration::from_secs(600);
/// 失败后冷却（magpie classifyRest）。
const REST: Duration = Duration::from_secs(30);
/// 默认等待秒数（magpie ClassifyWait 默认 8s）。
pub const DEFAULT_TIMEOUT_SECS: u64 = 8;
/// 上一轮每条上下文带给分类器的长度上限（magpie priorCap，按字符）。
const PRIOR_CAP: usize = 1000;
/// 判断对象消息的长度上限（magpie userText head+tail）。
const MSG_HEAD: usize = 3000;
const MSG_TAIL: usize = 1000;

/// Jev 可选的推理档位，低→高（magpie jevLevels）。
const LEVELS: [(&str, &str); 4] = [
    ("low", "Little to think about: a greeting, a question answered from what is already known, a mechanical or one-line change, running a command"),
    ("medium", "Some thought: an ordinary bug fix or a small feature in code already understood"),
    ("high", "Careful thought: a change across several files, a bug whose cause is not known yet, a design choice with trade-offs"),
    ("xhigh", "Deep thought: a subtle bug (concurrency, performance, security), an architecture or algorithm to design, a long multi-step plan"),
];
/// 各级对应的工作量描述（magpie levelWork：判断意图集是否构成级别时用）。
const LEVEL_WORK: [&str; 4] = [
    "little work: a question, an explanation, a one-line or mechanical change, a command to run",
    "some work: an ordinary bug fix or a small feature in code already understood",
    "much work: a change across several files, a bug whose cause is not known yet, a design choice",
    "the most work: a new program, app or game, an architecture, a long multi-step plan",
];
const NO_INTENT: &str = "none of these";

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct DeciderConfig {
    /// "jev" | "vercel" | "bailian" | "custom"
    pub kind: String,
    /// bailian/custom 需要；jev/vercel 用固定地址
    pub base_url: String,
    pub api_key: String,
    pub model: String,
    pub timeout_secs: u64,
}

impl DeciderConfig {
    pub fn model_or_default(&self) -> String {
        let m = self.model.trim();
        if m.is_empty() {
            JEV_LATEST.to_string()
        } else {
            m.to_string()
        }
    }
    /// 问题 POST 到的地址（magpie DecideURL 的同口径化简）。
    pub fn decide_url(&self) -> String {
        match self.kind.as_str() {
            "vercel" => {
                let base = self
                    .base_url
                    .trim()
                    .trim_end_matches('/')
                    .trim_end_matches("/systemone")
                    .trim_end_matches("/v1")
                    .trim_end_matches("/typesafe");
                let base = if base.is_empty() || !base.contains('.') {
                    "https://ai-gateway.vercel.sh"
                } else {
                    base
                };
                format!("{base}/typesafe/v1/systemone")
            }
            "bailian" | "custom" => {
                format!("{}/systemone", self.base_url.trim().trim_end_matches('/'))
            }
            // "jev"（TypeSafe 官方）及其它
            _ => "https://api.typesafe.ai/v1/systemone".to_string(),
        }
    }
    /// 服务显示名（决策记录「（Jev，0.6 秒…）」括号里的名字）。
    pub fn label(&self) -> &str {
        match self.kind.as_str() {
            "vercel" => "Vercel",
            "bailian" => "百炼",
            "custom" => "自定义",
            _ => "Jev",
        }
    }
    pub fn usable(&self) -> bool {
        !self.api_key.trim().is_empty()
            && match self.kind.as_str() {
                "bailian" | "custom" => self.base_url.trim().starts_with("http"),
                _ => true,
            }
    }
}

/// 上一轮判断（magpie before）：短延续消息带着它一起判。
#[derive(Clone, Debug, Default)]
pub struct Before {
    pub intent: String,
    pub effort: String,
    pub user: String,
}

/// 决策结果；intent=None = 不确信/不属于任何意图（照原路由走）。
#[derive(Clone, Debug, Default)]
pub struct Verdict {
    pub intent: Option<String>,
    /// 解析好的推理档（low/medium/high/xhigh）；None = 未问或未答
    pub effort: Option<String>,
    pub score: f64,
    pub sure: f64,
    pub latency_ms: u64,
    /// true = 同轮沿用或同消息缓存命中，不是新问出来的
    pub reused: bool,
}

struct TurnRec {
    verdict: Verdict,
    before: Before,
}
struct Cached {
    verdict: Verdict,
    at: Instant,
}
struct Failure {
    err: String,
    at: Instant,
}

#[derive(Default)]
struct State {
    /// conv_key → 本轮判断（同轮后续请求沿用）
    turns: HashMap<String, TurnRec>,
    /// 消息指纹 → 答案（10min）
    cached: HashMap<String, Cached>,
    /// app → 冷却截止内的最近失败（冷却中不再请求）
    failed: HashMap<String, Failure>,
    /// app → 最近一次判断失败（分组上展示；成功后清除）
    last_failure: HashMap<String, Failure>,
    /// 意图集 → 是否级别制 + 各级工作量（magpie levelled，一次性）
    levelled: HashMap<String, (bool, HashMap<String, String>)>,
    /// app → 决策调用累计次数（用量单计）
    usage: HashMap<String, u64>,
}

static STATE: OnceLock<Mutex<State>> = OnceLock::new();
fn st() -> &'static Mutex<State> {
    STATE.get_or_init(|| Mutex::new(State::default()))
}

/// app 的决策配置读自 settings `decider:{app}`。
pub fn config_of(db: &crate::database::Database, app: &str) -> Option<DeciderConfig> {
    let raw = db.get_setting(&format!("decider:{app}")).ok()??;
    let cfg: DeciderConfig = serde_json::from_str(&raw).ok()?;
    cfg.usable().then_some(cfg)
}

pub fn save_config(
    db: &crate::database::Database,
    app: &str,
    cfg: &DeciderConfig,
) -> Result<(), String> {
    let raw = serde_json::to_string(cfg).map_err(|e| e.to_string())?;
    db.set_setting(&format!("decider:{app}"), &raw)
        .map_err(|e| e.to_string())
}

/// 最近一次判断失败（分组上展示原因）；无失败/已恢复 → None。
pub fn last_failure(app: &str) -> Option<String> {
    st().lock()
        .ok()?
        .last_failure
        .get(app)
        .map(|f| f.err.clone())
}

/// 决策调用累计次数（单计，不进线路「今日 N 次」）。
pub fn usage_count(app: &str) -> u64 {
    st().lock()
        .ok()
        .and_then(|s| s.usage.get(app).copied())
        .unwrap_or(0)
}

/// 消息指纹（同消息+同意图集+同上下文命中 10min 缓存）。
fn msg_key(model: &str, intents: &[String], prev: &Before, effort: bool, text: &str) -> String {
    use std::fmt::Write;
    let mut h = format!("{model}\x00{}\x00", intents.join("\x00").to_lowercase());
    let _ = write!(
        h,
        "{}\x00{}\x00{}\x00{effort}\x00{text}",
        prev.intent, prev.effort, prev.user
    );
    h
}

/// 发给分类器的消息体：最后一条 user 文本，过长掐中段（magpie userText）。
pub fn user_text(body: &Value) -> String {
    let msgs = body.get("messages").and_then(|m| m.as_array());
    let mut text = String::new();
    if let Some(msgs) = msgs {
        for m in msgs.iter().rev() {
            if m.get("role").and_then(|r| r.as_str()) != Some("user") {
                continue;
            }
            match m.get("content") {
                Some(Value::String(s)) => text = s.clone(),
                Some(Value::Array(parts)) => {
                    for p in parts {
                        if p.get("type").and_then(|t| t.as_str()) == Some("text") {
                            if let Some(t) = p.get("text").and_then(|t| t.as_str()) {
                                text = t.to_string();
                            }
                        }
                    }
                }
                _ => {}
            }
            if !text.trim().is_empty() {
                break;
            }
        }
    }
    cut_middle(&text, MSG_HEAD, MSG_TAIL)
}

fn cut_middle(s: &str, head: usize, tail: usize) -> String {
    let r: Vec<char> = s.chars().collect();
    if r.len() > head + tail {
        format!(
            "{}\n…\n{}",
            r[..head].iter().collect::<String>(),
            r[r.len() - tail..].iter().collect::<String>()
        )
    } else {
        s.to_string()
    }
}

fn cap_chars(s: &str, n: usize) -> String {
    let r: Vec<char> = s.chars().collect();
    if r.len() > n {
        r[..n].iter().collect()
    } else {
        s.to_string()
    }
}

/// 文本脱敏：过 pii_mask 的 JSON 扫描，失败/不可用即不发（fails closed）。
fn mask_text(input: &str) -> Result<String, String> {
    if input.is_empty() {
        return Ok(String::new());
    }
    let mut v = json!(input);
    let mut map = crate::proxy::pii_mask::PiiMap::default();
    crate::proxy::pii_mask::mask_json(&mut v, &mut map);
    v.as_str()
        .map(str::to_string)
        .ok_or_else(|| "masking produced non-string".to_string())
}

/// 判断对象的问题指令（照搬 magpie intentAsk/priorAsk）。
fn intent_ask(prev: &Before) -> String {
    let mut q = String::from(
        "The `message` is what a user asked a coding assistant. Which kind of request fits it best?",
    );
    if !prev.intent.is_empty() {
        q.push_str(" A message that only carries on from the user's message before it (go on, yes, do it, fix that) is of `previous_message_kind`; one that asks for something of its own is of the kind that fits it.");
    }
    q + &prior_ask(prev)
}

fn prior_ask(prev: &Before) -> String {
    if prev.user.is_empty() {
        return String::new();
    }
    " `previous_user_message` (the user's message before it) is context only: judge the `message`, and when it is short or vague (go on, yes, fix that, 继续) judge the work it asks for in that context."
        .to_string()
}

fn level_ask(prev: &Before, work: bool) -> String {
    let mut q = intent_ask(prev);
    if work {
        q.push_str(" The kinds are levels of how much work a request is: judge the work the message asks for, not how short it is — a few words can ask for a whole program.");
    }
    q
}

fn effort_ask(prev: &Before) -> String {
    let mut q = String::from(
        "How much reasoning does a coding assistant need to handle the `message` well?",
    );
    if !prev.effort.is_empty() {
        q.push_str(" A message that only carries on from the user's message before it (go on, yes, do it) needs what that one did, `previous_message_reasoning` (low, medium, high or xhigh).");
    }
    q + &prior_ask(prev)
}

/// System One 请求体：一次同时问意图（choice，含"都不是"）与推理强度（score）。
/// intents 构成级别制时另问 level（不含 none-of-these，每条消息都落一档）。
fn ask_body(
    model: &str,
    intents: &[String],
    work: Option<&HashMap<String, String>>,
    prev: &Before,
    effort: bool,
    text: &str,
) -> Value {
    let mut qs = Map::new();
    if !intents.is_empty() {
        let mut criteria = Map::new();
        criteria.insert(
            NO_INTENT.to_string(),
            json!("The message is none of the other kinds"),
        );
        let mut level_criteria = Map::new();
        for i in intents {
            criteria.insert(i.clone(), Value::Null);
            let w = work.and_then(|w| w.get(i)).cloned();
            level_criteria.insert(i.clone(), w.map(Value::String).unwrap_or(Value::Null));
        }
        qs.insert(
            "intent".into(),
            json!({"type":"choice","instructions":intent_ask(prev),"criteria":criteria}),
        );
        if intents.len() > 1 {
            qs.insert(
                "level".into(),
                json!({"type":"choice","instructions":level_ask(prev, work.is_some()),"criteria":level_criteria}),
            );
        }
    }
    if effort {
        let criteria: Vec<Value> = LEVELS.iter().map(|(_, w)| json!(w)).collect();
        qs.insert(
            "effort".into(),
            json!({"type":"score","instructions":effort_ask(prev),"criteria":criteria}),
        );
    }
    let mut state = Map::new();
    state.insert("message".into(), json!(text));
    if !prev.intent.is_empty() {
        state.insert("previous_message_kind".into(), json!(prev.intent));
    }
    if effort && !prev.effort.is_empty() {
        state.insert("previous_message_reasoning".into(), json!(prev.effort));
    }
    if !prev.user.is_empty() {
        state.insert("previous_user_message".into(), json!(prev.user));
    }
    json!({"model": model, "state": state, "questions": qs})
}

/// 确信度：给了 ≥2 个概率时取归一顶概率（magpie sureOf/Confidence），
/// 否则用服务自报 confidence。
fn sure_of(confidence: f64, ps: Option<&Map<String, Value>>) -> f64 {
    let mut top = 0.0f64;
    let mut n = 0usize;
    if let Some(ps) = ps {
        for v in ps.values() {
            if let Some(f) = v.as_f64() {
                top = top.max(f);
                n += 1;
            }
        }
    }
    if n < 2 {
        return confidence;
    }
    ((top - 1.0 / n as f64) / (1.0 - 1.0 / n as f64)).max(0.0)
}

/// 读 System One 应答为 Verdict（magpie readJev）。
fn read_answer(
    b: &[u8],
    intents: &[String],
    levels: bool,
    prev: &Before,
) -> Result<Verdict, String> {
    let out: Value =
        serde_json::from_slice(b).map_err(|_| "not a System One answer".to_string())?;
    let answers = out
        .get("answers")
        .and_then(|a| a.as_object())
        .ok_or_else(|| "not a System One answer".to_string())?;
    let mut v = Verdict::default();
    let named = |choice: Option<&str>| -> Option<String> {
        intents.iter().find(|i| Some(i.as_str()) == choice).cloned()
    };
    if !levels {
        if let Some(a) = answers.get("intent").and_then(|a| a.as_object()) {
            v.sure = sure_of(
                a.get("confidence").and_then(|c| c.as_f64()).unwrap_or(0.0),
                a.get("probabilities").and_then(|p| p.as_object()),
            );
            let choice = a.get("choice").and_then(|c| c.as_str());
            if choice != Some(NO_INTENT) && v.sure >= SURE_MIN {
                v.intent = named(choice);
            }
        }
    } else if let Some(a) = answers.get("level").and_then(|a| a.as_object()) {
        // 级别制：每条消息都落一档；不确信（<0.4）时沿用上一轮判断
        v.sure = sure_of(
            a.get("confidence").and_then(|c| c.as_f64()).unwrap_or(0.0),
            a.get("probabilities").and_then(|p| p.as_object()),
        );
        v.intent = named(a.get("choice").and_then(|c| c.as_str()));
        if v.sure < SURE_MIN && !prev.intent.is_empty() {
            v.intent = Some(prev.intent.clone());
        }
    }
    if let Some(a) = answers.get("effort").and_then(|a| a.as_object()) {
        let score = a.get("score").and_then(|s| s.as_f64()).unwrap_or(0.0);
        let i = (score.round() as isize).clamp(0, LEVELS.len() as isize - 1) as usize;
        v.effort = Some(LEVELS[i].0.to_string());
        v.score = score;
    }
    Ok(v)
}

/// 意图集是否级别制 + 各级工作量（magpie jevLevelled，每意图集一次）。
fn levelled_body(model: &str, intents: &[String]) -> Value {
    let mut qs = Map::new();
    qs.insert(
        "levels".into(),
        json!({"type":"noul","instructions":"Are these `kinds` levels of one scale that every request to a coding assistant is at, such as how hard, how big or how urgent it is — rather than topics or tasks that a request may be none of?"}),
    );
    for (i, _) in intents.iter().enumerate() {
        qs.insert(
            format!("work{i}"),
            json!({"type":"score","instructions":format!("Taking `kinds` as levels of one scale for requests to a coding assistant, how much work is a request at the level `kinds[{i}]`?"),"criteria":LEVEL_WORK}),
        );
    }
    json!({"model": model, "state": {"kinds": intents}, "questions": qs})
}

fn read_levelled(b: &[u8], intents: &[String]) -> Option<(bool, HashMap<String, String>)> {
    let out: Value = serde_json::from_slice(b).ok()?;
    let answers = out.get("answers")?.as_object()?;
    let levels = answers
        .get("levels")?
        .get("noul")
        .and_then(|n| n.as_f64())
        .map(|n| n >= 0.5)?;
    let mut work = HashMap::new();
    if levels {
        let mut scores: Vec<(usize, f64)> = Vec::new();
        for (i, _) in intents.iter().enumerate() {
            if let Some(s) = answers
                .get(&format!("work{i}"))
                .and_then(|a| a.get("score"))
                .and_then(|s| s.as_f64())
            {
                scores.push((i, s));
            }
        }
        // magpie levelsOf：每档工作量描述归到分数最近的意图级
        if scores.len() == intents.len() {
            for (w, what) in LEVEL_WORK.iter().enumerate() {
                let mut near = 0;
                for (i, (_, s)) in scores.iter().enumerate() {
                    if (s - w as f64).abs() < (scores[near].1 - w as f64).abs() {
                        near = i;
                    }
                }
                let name = &intents[scores[near].0];
                work.entry(name.clone())
                    .and_modify(|e: &mut String| {
                        e.push_str("; ");
                        e.push_str(what);
                    })
                    .or_insert_with(|| what.to_string());
            }
        }
    }
    Some((levels, work))
}

pub type AskFut =
    std::pin::Pin<Box<dyn std::future::Future<Output = Result<(Vec<u8>, u64), String>> + Send>>;
pub type AskFn = dyn Fn(&DeciderConfig, &str, &Value) -> AskFut + Send + Sync;

fn http_ask_fn(cfg: &DeciderConfig, model: &str, body: &Value) -> AskFut {
    let cfg = cfg.clone();
    let model = model.to_string();
    let body = body.clone();
    Box::pin(async move { http_ask(&cfg, &model, &body).await })
}

/// 真实 System One POST（Authorization Bearer；usage 单计）。
async fn http_ask(
    cfg: &DeciderConfig,
    _model: &str,
    body: &Value,
) -> Result<(Vec<u8>, u64), String> {
    let secs = if cfg.timeout_secs == 0 {
        DEFAULT_TIMEOUT_SECS
    } else {
        cfg.timeout_secs
    };
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(secs))
        .build()
        .map_err(|e| e.to_string())?;
    let started = Instant::now();
    let res = client
        .post(cfg.decide_url())
        .bearer_auth(cfg.api_key.trim())
        .json(body)
        .send()
        .await
        .map_err(|e| format!("{}: {e}", cfg.label()))?;
    let status = res.status();
    let bytes = res.bytes().await.map_err(|e| e.to_string())?;
    if !status.is_success() {
        return Err(format!("{}: HTTP {}", cfg.label(), status.as_u16()));
    }
    Ok((bytes.to_vec(), started.elapsed().as_millis() as u64))
}

/// 每轮一次判断。返回 Some(verdict) 或 None（未配置/失败/不确信——照常路由）。
/// `ask` 可注入以便测试；生产传 http_ask。
/// 本轮要问什么：规则里的意图集 + 是否有成员要「自动」推理档。
#[derive(Clone, Debug, Default)]
pub struct DecideScope {
    pub intents: Vec<String>,
    pub want_effort: bool,
}

pub async fn decide_with(
    db: &crate::database::Database,
    app: &str,
    conv_key: Option<&str>,
    within_turn: bool,
    scope: &DecideScope,
    body: &Value,
    ask: &AskFn,
) -> Option<Verdict> {
    let intents = scope.intents.as_slice();
    let want_effort = scope.want_effort;
    let cfg = config_of(db, app)?;
    if intents.is_empty() && !want_effort {
        return None;
    }
    let key = conv_key.unwrap_or("");
    // 同轮后续请求：沿用本轮开始时的判断
    if within_turn {
        if let Some(v) = st().lock().ok().and_then(|s| {
            s.turns.get(key).map(|t| {
                let mut v = t.verdict.clone();
                v.reused = true;
                v
            })
        }) {
            return Some(v);
        }
    }
    // 本轮开始：带上上一轮的判断与用户消息（短延续按上下文判）
    let (prev, cur_user) = {
        let text = cap_chars(&user_text(body), PRIOR_CAP * 4);
        let before = st()
            .lock()
            .ok()
            .and_then(|s| s.turns.get(key).map(|t| t.before.clone()))
            .unwrap_or_default();
        (before, text)
    };
    // 无用户消息文本的请求（模型列表/探活等）不问
    if cur_user.trim().is_empty() {
        return None;
    }
    let mut prev = prev;
    prev.user = cap_chars(&prev.user, PRIOR_CAP);
    let model = cfg.model_or_default();
    let mk = msg_key(&model, intents, &prev, want_effort, &cur_user);
    // 10min 同消息缓存
    if let Some(v) = st().lock().ok().and_then(|s| {
        s.cached.get(&mk).and_then(|c| {
            (c.at.elapsed() < KEEP).then(|| {
                let mut v = c.verdict.clone();
                v.reused = true;
                v
            })
        })
    }) {
        return Some(v);
    }
    // 失败冷却
    if let Some(f) = st().lock().ok().and_then(|s| {
        s.failed
            .get(app)
            .and_then(|f| (f.at.elapsed() < REST).then(|| f.err.clone()))
    }) {
        let mut s = st().lock().ok()?;
        s.last_failure.insert(
            app.to_string(),
            Failure {
                err: f,
                at: Instant::now(),
            },
        );
        return None;
    }
    // 脱敏（fails closed）
    let text = match mask_text(&cur_user) {
        Ok(t) => t,
        Err(e) => {
            record_failure(app, format!("masking failed: {e}"));
            return None;
        }
    };
    let prev_masked = Before {
        intent: prev.intent.clone(),
        effort: prev.effort.clone(),
        user: mask_text(&prev.user).unwrap_or_default(),
    };
    // 意图集是否级别制（每意图集一次：级别制问 level，主题制问 intent+none）
    let mut levels = false;
    let mut work: HashMap<String, String> = HashMap::new();
    if intents.len() > 1 {
        let lk = format!("{model}\x00{}", intents.join("\x00").to_lowercase());
        let hit = st().lock().ok().and_then(|s| s.levelled.get(&lk).cloned());
        match hit {
            Some((l, w)) => {
                levels = l;
                work = w;
            }
            None => {
                let r = ask(&cfg, &model, &levelled_body(&model, intents)).await;
                note_usage(app);
                if let Ok((bytes, _)) = r {
                    if let Some((l, w)) = read_levelled(&bytes, intents) {
                        levels = l;
                        work = w.clone();
                        if let Ok(mut s) = st().lock() {
                            s.levelled.insert(lk, (l, w));
                        }
                    }
                }
                // levelled 问不出来 → 按主题制走（单意图语义），不视为失败
            }
        }
    }
    let req_body = ask_body(
        &model,
        intents,
        if work.is_empty() { None } else { Some(&work) },
        &prev_masked,
        want_effort,
        &text,
    );
    let asked = ask(&cfg, &model, &req_body).await;
    note_usage(app);
    match asked {
        Ok((bytes, ms)) => {
            match read_answer(&bytes, intents, levels, &prev) {
                Ok(mut v) => {
                    v.latency_ms = ms;
                    if let Ok(mut s) = st().lock() {
                        s.failed.remove(app);
                        s.last_failure.remove(app);
                        s.cached.insert(
                            mk,
                            Cached {
                                verdict: v.clone(),
                                at: Instant::now(),
                            },
                        );
                        if let Some(k) = conv_key {
                            s.turns.insert(
                                k.to_string(),
                                TurnRec {
                                    verdict: v.clone(),
                                    before: Before {
                                        intent: v.intent.clone().unwrap_or_default(),
                                        effort: v.effort.clone().unwrap_or_default(),
                                        user: cur_user.clone(),
                                    },
                                },
                            );
                            if s.turns.len() > 4096 {
                                s.turns.clear();
                            }
                        }
                    }
                    Some(v)
                }
                Err(e) => {
                    // 答非所问 = 服务在线：不算冷却，仅记 last_failure
                    if let Ok(mut s) = st().lock() {
                        s.last_failure.insert(
                            app.to_string(),
                            Failure {
                                err: e.clone(),
                                at: Instant::now(),
                            },
                        );
                    }
                    None
                }
            }
        }
        Err(e) => {
            record_failure(app, e);
            None
        }
    }
}

/// 决策调用次数单计（含 levelled 探测；不进线路「今日 N 次」）。
fn note_usage(app: &str) {
    if let Ok(mut s) = st().lock() {
        *s.usage.entry(app.to_string()).or_insert(0) += 1;
    }
}

fn record_failure(app: &str, err: String) {
    if let Ok(mut s) = st().lock() {
        let f = Failure {
            err: err.clone(),
            at: Instant::now(),
        };
        s.failed.insert(app.to_string(), f);
        s.last_failure.insert(
            app.to_string(),
            Failure {
                err,
                at: Instant::now(),
            },
        );
    }
}

/// 生产入口：http_ask。
pub async fn decide(
    db: &crate::database::Database,
    app: &str,
    conv_key: Option<&str>,
    within_turn: bool,
    scope: &DecideScope,
    body: &Value,
) -> Option<Verdict> {
    decide_with(db, app, conv_key, within_turn, scope, body, &http_ask_fn).await
}

/// 决策说明行（最近请求 why 前缀）。
pub fn verdict_note(cfg_label: &str, v: &Verdict) -> String {
    if v.reused {
        return "沿用本轮开始时的判断".to_string();
    }
    match &v.intent {
        Some(intent) => format!(
            "判断为{intent}（{cfg_label}，{:.1} 秒，确信 {:.2}）",
            v.latency_ms as f64 / 1000.0,
            v.sure
        ),
        None => format!(
            "判断不确信（{cfg_label}，{:.1} 秒，确信 {:.2}），按原规则走",
            v.latency_ms as f64 / 1000.0,
            v.sure
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> DeciderConfig {
        DeciderConfig {
            kind: "jev".into(),
            api_key: "k".into(),
            ..Default::default()
        }
    }

    #[test]
    fn jev_body_asks_intent_and_effort() {
        let b = ask_body(
            "jev-latest",
            &["简单任务".into(), "复杂任务".into()],
            None,
            &Before::default(),
            true,
            "修个 bug",
        );
        let qs = b["questions"].as_object().unwrap();
        assert_eq!(qs["intent"]["type"], "choice");
        assert!(qs["intent"]["criteria"].get(NO_INTENT).is_some());
        assert_eq!(qs["effort"]["type"], "score");
        assert_eq!(b["state"]["message"], "修个 bug");
    }

    #[test]
    fn jev_low_confidence_counts_as_none() {
        let body = json!({"answers":{"intent":{"choice":"复杂任务","confidence":0.3},"effort":{"score":2.6}}});
        let v = read_answer(
            &serde_json::to_vec(&body).unwrap(),
            &["简单任务".into(), "复杂任务".into()],
            false,
            &Before::default(),
        )
        .unwrap();
        assert!(v.intent.is_none());
        assert!(v.sure < SURE_MIN);
    }

    #[test]
    fn jev_effort_score_maps_to_level() {
        let body = json!({"answers":{"effort":{"score":2.6}}});
        let v = read_answer(
            &serde_json::to_vec(&body).unwrap(),
            &[],
            false,
            &Before::default(),
        )
        .unwrap();
        assert_eq!(v.effort.as_deref(), Some("xhigh"));
        // 1.4 → high（就近）；0.2 → low
        let body = json!({"answers":{"effort":{"score":1.4}}});
        let v = read_answer(
            &serde_json::to_vec(&body).unwrap(),
            &[],
            false,
            &Before::default(),
        )
        .unwrap();
        assert_eq!(v.effort.as_deref(), Some("medium"));
        let body = json!({"answers":{"effort":{"score":0.2}}});
        let v = read_answer(
            &serde_json::to_vec(&body).unwrap(),
            &[],
            false,
            &Before::default(),
        )
        .unwrap();
        assert_eq!(v.effort.as_deref(), Some("low"));
    }

    #[test]
    fn jev_text_masked_before_send() {
        let masked = mask_text("我的 key 是 sk-abc123def456ghi789jkl012mno345").unwrap();
        assert!(!masked.contains("sk-abc123"));
        assert!(masked.contains("{{PII_"));
    }

    #[tokio::test]
    async fn jev_asked_once_per_turn() {
        let db = crate::database::Database::memory().unwrap();
        save_config(&db, "claude", &cfg()).unwrap();
        let calls = std::sync::Arc::new(std::sync::Mutex::new(0usize));
        let calls2 = calls.clone();
        let ask: Box<AskFn> = Box::new(move |_c, _m, body| -> AskFut {
            *calls2.lock().unwrap() += 1;
            let mut answers = Map::new();
            answers.insert(
                "intent".into(),
                json!({"choice":"复杂任务","confidence":0.9}),
            );
            answers.insert("effort".into(), json!({"score":2.0}));
            let _ = body;
            Box::pin(std::future::ready(Ok((
                serde_json::to_vec(&json!({"answers":answers})).unwrap(),
                600,
            ))))
        });
        let body = json!({"messages":[{"role":"user","content":"重构整个模块"}]});
        let intents = vec!["简单任务".to_string(), "复杂任务".to_string()];
        // 新一轮开始 → levelled + decide = 两次调用（levelled 每意图集一次）
        let v = decide_with(
            &db,
            "claude",
            Some("conv1"),
            false,
            &DecideScope {
                intents: intents.clone(),
                want_effort: true,
            },
            &body,
            &ask,
        )
        .await
        .unwrap();
        assert_eq!(v.intent.as_deref(), Some("复杂任务"));
        // 同轮后续请求 → 沿用，不再调用
        let v2 = decide_with(
            &db,
            "claude",
            Some("conv1"),
            true,
            &DecideScope {
                intents,
                want_effort: true,
            },
            &body,
            &ask,
        )
        .await
        .unwrap();
        assert!(v2.reused);
        let n = *calls.lock().unwrap();
        assert!(n <= 2, "per-turn at most levelled+decide once, got {n}");
    }

    #[tokio::test]
    async fn jev_failure_falls_through() {
        let db = crate::database::Database::memory().unwrap();
        save_config(&db, "grokbuild", &cfg()).unwrap();
        let ask: Box<AskFn> = Box::new(|_c, _m, _b| -> AskFut {
            Box::pin(std::future::ready(Err("Jev: HTTP 500".to_string())))
        });
        let body = json!({"messages":[{"role":"user","content":"继续"}]});
        let intents = vec!["简单任务".to_string(), "复杂任务".to_string()];
        let v = decide_with(
            &db,
            "grokbuild",
            Some("c9"),
            false,
            &DecideScope {
                intents: intents.clone(),
                want_effort: false,
            },
            &body,
            &ask,
        )
        .await;
        assert!(v.is_none());
        assert!(last_failure("grokbuild").is_some());
        // 30s 冷却内再请求：静默跳过，不打扰服务
        let calls = std::sync::Arc::new(std::sync::Mutex::new(0usize));
        let calls2 = calls.clone();
        let ask2: Box<AskFn> = Box::new(move |_c, _m, _b| -> AskFut {
            *calls2.lock().unwrap() += 1;
            Box::pin(std::future::ready(Err("x".to_string())))
        });
        assert!(decide_with(
            &db,
            "grokbuild",
            Some("c9"),
            false,
            &DecideScope {
                intents,
                want_effort: false
            },
            &body,
            &ask2,
        )
        .await
        .is_none());
        assert_eq!(*calls.lock().unwrap(), 0);
    }

    #[tokio::test]
    async fn jev_usage_counted_apart() {
        let db = crate::database::Database::memory().unwrap();
        save_config(&db, "codex", &cfg()).unwrap();
        let ask: Box<AskFn> = Box::new(|_c, _m, _b| -> AskFut {
            Box::pin(std::future::ready(Ok((
                serde_json::to_vec(&json!({"answers":{"effort":{"score":1.0}}})).unwrap(),
                100,
            ))))
        });
        let body = json!({"messages":[{"role":"user","content":"解释这段代码"}]});
        let before = usage_count("codex");
        let _ = decide_with(
            &db,
            "codex",
            Some("u1"),
            false,
            &DecideScope {
                intents: vec![],
                want_effort: true,
            },
            &body,
            &ask,
        )
        .await;
        assert_eq!(usage_count("codex"), before + 1);
    }
}
