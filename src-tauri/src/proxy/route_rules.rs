//! §3.3 T2 规则引擎（对齐 magpie `internal/gateway/rules.go` +
//! `compacting.go` + `provider/grouprule.go`，第一版只做模板相关条件）。
//!
//! - 条件：压缩（Codex 等的压缩请求特征）、图片输入、推理强度 ≥X / ≤X、
//!   上下文 ≥N token（请求体字节 ÷ 4，与上一轮上游报告 input_tokens 取大）；
//! - 语义：规则只在用户一轮开始时判断一次，命中成员排到第一；
//!   同一轮内工具回传沿用该判断（复用 affinity::is_within_turn 的同轮判定）；
//! - 压缩请求按自身特征独立匹配，不写回合缓存——之后的请求按原轮选择走；
//! - 意图条件（T4）、时间段/文件夹/agent/暂停规则第一版不做。

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::provider::Provider;

/// 回合决策记忆上限（对齐 magpie stickKeep 24h）
const DECISION_KEEP: Duration = Duration::from_secs(24 * 3600);
const MAX_ENTRIES: usize = 512;

// ============================================================================
// 规则模型（settings_config.poolRules 的条目）
// ============================================================================

/// 一条路由规则：所有已设条件同时成立时命中，use_lane/use_model 命名的
/// 成员排到分组候选第一位，其余成员保持排序顺序在后方故障转移。
/// member 引用 = 成员线路 id + 可选模型（分组成员 {lane, model, effort}
/// 里同一 lane 可带不同模型，规则点名到模型级）。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RouteRule {
    /// 目标成员线路 id
    pub use_lane: String,
    /// 目标成员指定模型（None=该 lane 上任意成员）
    pub use_model: Option<String>,
    /// 压缩请求
    pub compact: bool,
    /// 请求带图片输入
    pub images: bool,
    /// 推理强度 ≥ 该档（none<minimal<low<medium<high<xhigh<max<ultra>）；
    /// "on"=请求显式带了任意强度
    pub effort: Option<String>,
    /// 推理强度 ≤ 该档；要求请求显式带强度（未指定不匹配——§3.5
    /// "未指定 → 强模型"语义）
    pub effort_max: Option<String>,
    /// 上下文 ≥ N token（facts.tokens 已含上轮上报 input 下限）
    pub tokens: Option<u64>,
    /// R4：意图名称（决策服务把本轮消息判为该意图时命中）
    pub intent: Option<String>,
}

impl RouteRule {
    /// 该规则命名的成员（lane + 可选 model）。
    pub fn member_key(&self) -> (String, Option<String>) {
        (self.use_lane.clone(), self.use_model.clone())
    }
}

/// 请求事实：一次评估所需的全部输入（§3.3「只读请求本身，不发任何额外请求」）。
#[derive(Debug, Default)]
pub struct RuleFacts {
    /// 估算 token：请求体字节 ÷ 4，与上轮上游报告 input_tokens 取大
    pub tokens: u64,
    pub images: bool,
    /// 请求的 reasoning effort（原样小写）
    pub effort: Option<String>,
    /// 压缩请求特征命中
    pub compact: bool,
    /// R4：决策服务对本轮消息的意图判断（None=未配置/未判断/不确信）
    pub intent: Option<String>,
}

// ============================================================================
// 事实提取
// ============================================================================

/// magpie compactLead：压缩提示词允许出现在系统提示/末条用户消息开头
/// 的最大偏移（再往后视为被引用而非压缩请求，#1635）。
const COMPACT_LEAD: usize = 2048;

/// 压缩请求的系统提示词开头（magpie compactSystems 移植）。
const COMPACT_SYSTEMS: &[&str] = &[
    // Claude Code 2.1 / 旧 OpenCode
    "You are a helpful AI assistant tasked with summarizing conversations.",
    // OpenCode 压缩 agent
    "You are a context summarization agent.",
    // Pi
    "You are a context summarization assistant.",
    // Gemini CLI
    "You are a specialized system component responsible for distilling chat history into a structured XML <state_snapshot>",
    // Qwen Code
    "You are the component that summarizes a conversation when its context window is about to overflow.",
    // Minis
    "You are a context compaction engine. Your summary will REPLACE the original messages in the conversation context window.",
    // Kimi Code
    "You are a helpful assistant that compacts conversation context.",
];

/// 压缩请求的末条用户消息问句（magpie compactAsks 移植）：
/// (ask, opens)——opens 非空时要求消息以它开头且包含 ask。
const COMPACT_ASKS: &[(&str, &str)] = &[
    // Claude Code /compact 与自动压缩
    (
        "Your task is to create a detailed summary of the conversation so far",
        "",
    ),
    // Codex compaction_trigger（文档 §3.3 要求确认的 Codex 特征——
    // magpie 从 Codex 发行版实读，原样采用）
    ("You are performing a CONTEXT CHECKPOINT COMPACTION.", ""),
    // Kimi Code
    (
        "You are now given a task to compact this conversation context",
        "",
    ),
    // Minis：会话本体在同一 user 消息里
    (
        "END OF CONVERSATION TO COMPACT.",
        "Compact this conversation into a context summary:",
    ),
];

fn leads(text: &str, pat: &str) -> bool {
    text.find(pat).is_some_and(|i| i <= COMPACT_LEAD)
}

/// 系统提示文本（各应用形态：Responses instructions / Chat+Anthropic
/// system / Gemini systemInstruction）。
fn system_text(body: &Value) -> String {
    for key in ["instructions", "system", "systemInstruction"] {
        match body.get(key) {
            Some(Value::String(s)) => return s.clone(),
            // 结构化 system（数组/对象）：取 text 块拼接
            Some(v @ (Value::Object(_) | Value::Array(_))) => {
                return match v {
                    Value::Array(parts) => parts
                        .iter()
                        .filter_map(|p| {
                            p.get("text")
                                .and_then(|t| t.as_str())
                                .map(str::to_string)
                                .or_else(|| p.as_str().map(str::to_string))
                        })
                        .collect::<Vec<_>>()
                        .join(""),
                    other => serde_json::to_string(other).unwrap_or_default(),
                }
            }
            _ => {}
        }
    }
    String::new()
}

/// 消息数组的统一视图条目：(role, 文本块列表, 是否含图片, 是否工具结果)。
struct MsgFacts {
    role: String,
    texts: Vec<String>,
    has_image: bool,
}

/// 从请求体提取消息列表（Responses input / Chat+Anthropic messages /
/// Gemini contents），每条展开为文本块 + 图片标记。
fn messages_facts(body: &Value) -> Vec<MsgFacts> {
    let mut out = Vec::new();
    // Responses: input[]（项可为 {role,content:[{type:...}]} 或
    // {type:"function_call_output"} 等非消息项）
    if let Some(input) = body.get("input").and_then(|v| v.as_array()) {
        for item in input {
            let role = item
                .get("role")
                .and_then(|r| r.as_str())
                .unwrap_or("")
                .to_string();
            let mut f = MsgFacts {
                role,
                texts: Vec::new(),
                has_image: false,
            };
            match item.get("content") {
                Some(Value::String(s)) => f.texts.push(s.clone()),
                Some(Value::Array(parts)) => {
                    for p in parts {
                        let t = p.get("type").and_then(|t| t.as_str()).unwrap_or("");
                        match t {
                            "input_image" | "image_url" | "image" => f.has_image = true,
                            _ => {
                                if let Some(txt) = p.get("text").and_then(|t| t.as_str()) {
                                    f.texts.push(txt.to_string());
                                }
                                if let Some(u) = p
                                    .get("image_url")
                                    .and_then(|u| u.get("url").or(p.get("url")))
                                    .and_then(|u| u.as_str())
                                {
                                    let _ = u;
                                    f.has_image = true;
                                }
                            }
                        }
                    }
                }
                _ => {}
            }
            out.push(f);
        }
        return out;
    }
    // Chat / Anthropic: messages[]
    if let Some(msgs) = body.get("messages").and_then(|v| v.as_array()) {
        for msg in msgs {
            let role = msg
                .get("role")
                .and_then(|r| r.as_str())
                .unwrap_or("")
                .to_string();
            let mut f = MsgFacts {
                role,
                texts: Vec::new(),
                has_image: false,
            };
            match msg.get("content") {
                Some(Value::String(s)) => f.texts.push(s.clone()),
                Some(Value::Array(parts)) => {
                    for p in parts {
                        let t = p.get("type").and_then(|t| t.as_str()).unwrap_or("");
                        match t {
                            "image_url" | "image" | "input_image" => f.has_image = true,
                            "tool_result" | "toolResult" => {}
                            _ => {
                                if let Some(txt) = p.get("text").and_then(|t| t.as_str()) {
                                    f.texts.push(txt.to_string());
                                }
                            }
                        }
                    }
                }
                _ => {}
            }
            out.push(f);
        }
        return out;
    }
    // Gemini: contents[]（parts 内 inlineData/inline_data.mimeType 为 image/*）
    if let Some(contents) = body.get("contents").and_then(|v| v.as_array()) {
        for item in contents {
            let role = item
                .get("role")
                .and_then(|r| r.as_str())
                .unwrap_or("")
                .to_string();
            let mut f = MsgFacts {
                role,
                texts: Vec::new(),
                has_image: false,
            };
            if let Some(parts) = item.get("parts").and_then(|v| v.as_array()) {
                for p in parts {
                    if let Some(txt) = p.get("text").and_then(|t| t.as_str()) {
                        f.texts.push(txt.to_string());
                    }
                    let inline = p.get("inlineData").or_else(|| p.get("inline_data"));
                    if inline
                        .and_then(|d| d.get("mimeType").or_else(|| d.get("mime_type")))
                        .and_then(|m| m.as_str())
                        .is_some_and(|m| m.starts_with("image/"))
                    {
                        f.has_image = true;
                    }
                }
            }
            out.push(f);
        }
    }
    out
}

/// 压缩请求判定（magpie compacting 移植）。
pub fn is_compacting(body: &Value) -> bool {
    let sys = system_text(body);
    for pat in COMPACT_SYSTEMS {
        if leads(&sys, pat) {
            return true;
        }
    }
    let msgs = messages_facts(body);
    // 末条 user 消息的文本块
    for m in msgs.iter().rev() {
        if m.role != "user" {
            continue;
        }
        for text in &m.texts {
            for (ask, opens) in COMPACT_ASKS {
                if opens.is_empty() && leads(text, ask) {
                    return true;
                }
                if !opens.is_empty() && text.trim_start().starts_with(opens) && text.contains(ask) {
                    return true;
                }
            }
        }
        break;
    }
    false
}

/// 请求的推理强度原值（Responses reasoning.effort / Chat
/// reasoning_effort / Anthropic thinking 归一为 "on"）。
fn request_effort(body: &Value) -> Option<String> {
    for path in [
        &["reasoning", "effort"][..],
        &["reasoning", "effortLevel"][..],
        &["reasoningEffort"][..],
        &["reasoning_effort"][..],
    ] {
        let mut cur = body;
        for k in path {
            match cur.get(*k) {
                Some(v) => cur = v,
                None => break,
            }
        }
        if let Some(s) = cur.as_str() {
            let s = s.trim().to_lowercase();
            if !s.is_empty() {
                return Some(s);
            }
        }
    }
    if body.get("thinking").is_some() {
        return Some("on".to_string());
    }
    None
}

/// 从请求体提取本轮规则事实。token 估算 = 序列化字节 ÷ 4（§3.3）。
pub fn facts_of(body: &Value, last_input_tokens: u64) -> RuleFacts {
    let bytes = serde_json::to_vec(body).map(|b| b.len()).unwrap_or(0) as u64;
    let msgs = messages_facts(body);
    RuleFacts {
        tokens: (bytes / 4).max(last_input_tokens),
        images: msgs.iter().any(|m| m.has_image),
        effort: request_effort(body),
        compact: is_compacting(body),
        intent: None,
    }
}

// ============================================================================
// 规则匹配
// ============================================================================

/// 档位序（与 services::route_pool::effort_rank 同一标准序）。
use crate::services::route_pool::effort_rank;

/// 单条规则是否命中：所有已设条件同时成立（AND）。
pub fn rule_matches(rule: &RouteRule, facts: &RuleFacts) -> bool {
    let mut any = false;
    if rule.compact {
        any = true;
        if !facts.compact {
            return false;
        }
    }
    if rule.images {
        any = true;
        if !facts.images {
            return false;
        }
    }
    if let Some(th) = &rule.effort {
        any = true;
        if th == "on" {
            // "on" = 显式带了任意强度（rank > none）
            let Some(e) = &facts.effort else {
                return false;
            };
            if e == "on" || effort_rank(e).is_some_and(|r| r > 0) {
            } else {
                return false;
            }
        } else {
            let (Some(e), Some(want)) = (&facts.effort, effort_rank(th)) else {
                return false;
            };
            let have = if e == "on" {
                1 // thinking→on 视作有推理但档位未知，取最低有效档
            } else {
                match effort_rank(e) {
                    Some(r) => r,
                    None => return false,
                }
            };
            if have < want {
                return false;
            }
        }
    }
    if let Some(th) = &rule.effort_max {
        any = true;
        // ≤X 要求请求显式带强度（未指定不匹配——§3.5 "未指定→强模型"）
        let (Some(e), Some(max)) = (&facts.effort, effort_rank(th)) else {
            return false;
        };
        let have = if e == "on" {
            1
        } else {
            match effort_rank(e) {
                Some(r) => r,
                None => return false,
            }
        };
        if have > max || have == 0 {
            return false; // have==0：effort 显式为 none 时不算"≤档"（等于关推理）
        }
    }
    if let Some(min) = rule.tokens {
        any = true;
        if facts.tokens < min {
            return false;
        }
    }
    if let Some(want) = &rule.intent {
        any = true;
        if facts.intent.as_deref() != Some(want.as_str()) {
            return false;
        }
    }
    any
}

// ============================================================================
// 回合决策记忆（magpie turnRules 移植：内存态、24h、一轮内沿用）
// ============================================================================

/// 一轮开始时记下的选择。member=None 表示该轮按默认序走（magpie
/// turnRule.use=="" → Held），同轮工具回传不再重判。
struct TurnDecision {
    lane: String,
    model: Option<String>,
    /// 命中的规则下标（member 为空时无意义）
    rule: Option<usize>,
    at: Instant,
}

pub struct RuleDecision {
    /// 应排第一的成员在 members 里的下标
    pub member_idx: usize,
    /// 命中的规则下标（None=沿用回合记忆，但记忆本身来自哪条仍记录）
    pub rule: Option<usize>,
    /// true = 同轮沿用（"本轮第 N 次工具回传，沿用本轮开始时的选择"）
    pub reused: bool,
    /// 压缩请求独立命中（不占回合记忆）
    pub compact: bool,
    /// 命中的成员描述（T5 决策记录展示）
    pub member_key: (String, Option<String>),
}

#[derive(Default)]
pub struct TurnRuleStore {
    decisions: Mutex<HashMap<String, TurnDecision>>,
    /// 会话级上轮上游报告 input_tokens（token 条件下限，跨分组）
    inputs: Mutex<HashMap<String, (u64, Instant)>>,
}

impl TurnRuleStore {
    /// 会话键 → 本轮规则判定输入 token 下限。
    pub fn last_input(&self, conv_key: &str) -> u64 {
        self.inputs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(conv_key)
            .map(|(t, _)| *t)
            .unwrap_or(0)
    }

    /// 用量结算后回写本轮上游报告 input_tokens（response_processor 调用点）。
    pub fn note_input(&self, conv_key: &str, tokens: u64) {
        let mut inputs = self.inputs.lock().unwrap_or_else(|e| e.into_inner());
        inputs.insert(conv_key.to_string(), (tokens, Instant::now()));
        if inputs.len() > MAX_ENTRIES {
            let now = Instant::now();
            inputs.retain(|_, (_, at)| now.duration_since(*at) < DECISION_KEEP);
            if inputs.len() > MAX_ENTRIES {
                inputs.clear();
            }
        }
    }

    /// §3.3：分组规则决策。members 是已按分组策略排好序的候选克隆；
    /// 命中时把目标成员提到第一位（原位旋转，不动其余成员的相对序）。
    ///
    /// - 压缩请求：独立匹配、不写回合记忆；
    /// - 同轮内：只沿用记忆（规则被改/记忆过期 → 不重判，走默认序）；
    /// - 新一轮：评估全部规则，无论命中与否都写记忆（防止上一轮的
    ///   旧选择误伤新一轮）。
    pub fn decide(
        &self,
        pool_id: &str,
        conv_key: Option<&str>,
        within_turn: bool,
        rules: &[RouteRule],
        members: &[Provider],
        facts: &RuleFacts,
    ) -> Option<RuleDecision> {
        let member_pos = |lane: &str, model: Option<&str>| -> Option<usize> {
            members.iter().position(|m| {
                m.id == lane
                    && (model.is_none()
                        || crate::services::route_pool::member_model_override(m).as_deref()
                            == model)
            })
        };

        // 压缩请求独立判定（magpie compact 分支）：不占回合记忆。
        if facts.compact {
            for (i, r) in rules.iter().enumerate() {
                if rule_matches(r, facts) {
                    if let Some(idx) = member_pos(&r.use_lane, r.use_model.as_deref()) {
                        return Some(RuleDecision {
                            member_idx: idx,
                            rule: Some(i),
                            reused: false,
                            compact: true,
                            member_key: r.member_key(),
                        });
                    }
                }
            }
            return None;
        }

        let key = conv_key.map(|k| format!("{k}|{pool_id}"));

        if within_turn {
            // 同轮内只沿用：记忆在 24h 内且规则仍指向同一成员才生效
            let Some(key) = &key else {
                return None;
            };
            let mut map = self.decisions.lock().unwrap_or_else(|e| e.into_inner());
            let dec = map.get_mut(key)?;
            if dec.at.elapsed() > DECISION_KEEP || dec.lane.is_empty() {
                return None;
            }
            let still = dec.rule.is_some_and(|i| {
                rules
                    .get(i)
                    .is_some_and(|r| r.use_lane == dec.lane && r.use_model == dec.model)
            });
            if !still {
                return None;
            }
            let idx = member_pos(&dec.lane, dec.model.as_deref())?;
            dec.at = Instant::now();
            return Some(RuleDecision {
                member_idx: idx,
                rule: dec.rule,
                reused: true,
                compact: false,
                member_key: (dec.lane.clone(), dec.model.clone()),
            });
        }

        // 新一轮：评估全部条件（facts.tokens 已含上轮 input 下限）。
        let mut hit: Option<(usize, usize)> = None; // (rule_idx, member_idx)
        for (i, r) in rules.iter().enumerate() {
            if rule_matches(r, facts) {
                if let Some(idx) = member_pos(&r.use_lane, r.use_model.as_deref()) {
                    hit = Some((i, idx));
                    break;
                }
            }
        }
        // 新一轮无论命中与否都覆盖记忆：lane="" 表示"本轮按默认序走"
        //（magpie turnRule.use=="" → Held）——旧轮的命中记忆不得误伤
        // 新一轮的同轮回传。
        if let Some(key) = &key {
            let mut map = self.decisions.lock().unwrap_or_else(|e| e.into_inner());
            if map.len() > MAX_ENTRIES {
                let now = Instant::now();
                map.retain(|_, d| now.duration_since(d.at) < DECISION_KEEP);
            }
            map.insert(
                key.clone(),
                TurnDecision {
                    lane: hit
                        .map(|(ri, _)| rules[ri].use_lane.clone())
                        .unwrap_or_default(),
                    model: hit.and_then(|(ri, _)| rules[ri].use_model.clone()),
                    rule: hit.map(|(ri, _)| ri),
                    at: Instant::now(),
                },
            );
        }
        hit.map(|(ri, mi)| RuleDecision {
            member_idx: mi,
            rule: Some(ri),
            reused: false,
            compact: false,
            member_key: rules[ri].member_key(),
        })
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.decisions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn codex_input(items: Vec<Value>) -> Value {
        json!({"model": "m", "instructions": "sys", "input": items})
    }

    /// Codex 压缩请求特征：末条 user 消息含 CONTEXT CHECKPOINT COMPACTION。
    #[test]
    fn compact_detects_codex_compaction() {
        let body = codex_input(vec![
            json!({"role":"user","content":[{"type":"input_text","text":"帮我改 bug"}]}),
            json!({"role":"user","content":[{"type":"input_text","text":"You are performing a CONTEXT CHECKPOINT COMPACTION. Summarize…"}]}),
        ]);
        assert!(is_compacting(&body));
        assert!(facts_of(&body, 0).compact);
    }

    /// 压缩提示被引用（>2048 字节后置）不算压缩请求（magpie #1635）。
    #[test]
    fn compact_quoted_beyond_lead_is_not_compaction() {
        let quote = format!(
            "{}{}",
            "x".repeat(3000),
            "You are performing a CONTEXT CHECKPOINT COMPACTION."
        );
        let body = codex_input(vec![
            json!({"role":"user","content":[{"type":"input_text","text":quote}]}),
        ]);
        assert!(!is_compacting(&body));
    }

    /// Claude Code 的压缩问句同样命中（跨 agent 词表）。
    #[test]
    fn compact_detects_claude_code_prompt() {
        let body = json!({"messages":[
            {"role":"user","content":[{"type":"text","text":"Your task is to create a detailed summary of the conversation so far."}]}
        ]});
        assert!(is_compacting(&body));
    }

    #[test]
    fn images_detected_across_shapes() {
        // Responses input_image
        let b1 = codex_input(vec![json!({"role":"user","content":[
            {"type":"input_text","text":"看"},
            {"type":"input_image","image_url":"data:image/png;base64,x"}
        ]})]);
        assert!(facts_of(&b1, 0).images);
        // Chat image_url
        let b2 = json!({"messages":[{"role":"user","content":[
            {"type":"image_url","image_url":{"url":"data:image/png;base64,x"}}
        ]}]});
        assert!(facts_of(&b2, 0).images);
        // Anthropic image part
        let b3 = json!({"messages":[{"role":"user","content":[
            {"type":"image","source":{"type":"base64","data":"x"}}
        ]}]});
        assert!(facts_of(&b3, 0).images);
        // 纯文本无图
        let b4 = codex_input(vec![
            json!({"role":"user","content":[{"type":"input_text","text":"hi"}]}),
        ]);
        assert!(!facts_of(&b4, 0).images);
    }

    /// token 估算：体字节÷4 与上轮上报 input 取大。
    #[test]
    fn tokens_floored_by_last_input() {
        let body = codex_input(vec![
            json!({"role":"user","content":[{"type":"input_text","text":"hi"}]}),
        ]);
        let est = facts_of(&body, 0).tokens;
        assert!(est > 0);
        assert_eq!(facts_of(&body, 100_000).tokens, 100_000);
        assert_eq!(facts_of(&body, 1).tokens, est);
    }

    /// effort ≥X：rank 比较（ultra→max 拟合同源）；effort_max ≤X 要求
    /// 显式强度（未指定不匹配）。
    #[test]
    fn effort_conditions() {
        let rule_ge = RouteRule {
            effort: Some("high".into()),
            ..Default::default()
        };
        let mut f = RuleFacts {
            effort: Some("xhigh".into()),
            ..Default::default()
        };
        assert!(rule_matches(&rule_ge, &f));
        f = RuleFacts {
            effort: Some("medium".into()),
            ..Default::default()
        };
        assert!(!rule_matches(&rule_ge, &f));
        assert!(!rule_matches(&rule_ge, &RuleFacts::default()));

        let rule_le = RouteRule {
            effort_max: Some("medium".into()),
            ..Default::default()
        };
        f = RuleFacts {
            effort: Some("low".into()),
            ..Default::default()
        };
        assert!(rule_matches(&rule_le, &f));
        f = RuleFacts {
            effort: Some("high".into()),
            ..Default::default()
        };
        assert!(!rule_matches(&rule_le, &f));
        // 未指定 → 不匹配（§3.5 未指定走强模型）
        assert!(!rule_matches(&rule_le, &RuleFacts::default()));
        // 显式关推理 ≠ "≤档"
        f = RuleFacts {
            effort: Some("none".into()),
            ..Default::default()
        };
        assert!(!rule_matches(&rule_le, &f));
    }

    /// request_effort 读取多种形态。
    #[test]
    fn effort_extracted_from_body_shapes() {
        let r1 = json!({"reasoning":{"effort":"HIGH"}});
        assert_eq!(request_effort(&r1).as_deref(), Some("high"));
        let r2 = json!({"reasoning_effort":"minimal"});
        assert_eq!(request_effort(&r2).as_deref(), Some("minimal"));
        let r3 = json!({"thinking":{"type":"enabled"}});
        assert_eq!(request_effort(&r3).as_deref(), Some("on"));
    }

    /// 条件 AND + 至少设一个条件才命中。
    #[test]
    fn conditions_and_and_nonempty() {
        let both = RouteRule {
            images: true,
            tokens: Some(1000),
            ..Default::default()
        };
        let f = RuleFacts {
            tokens: 2000,
            images: true,
            ..Default::default()
        };
        assert!(rule_matches(&both, &f));
        let f2 = RuleFacts {
            tokens: 2000,
            images: false,
            ..Default::default()
        };
        assert!(!rule_matches(&both, &f2));
        // 空规则（无条件）不命中任何东西
        let empty = RouteRule::default();
        assert!(!rule_matches(&empty, &f));
    }
}
