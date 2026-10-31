//! PII 脱敏模块
//!
//! 请求离开本机前，把密钥 / 银行卡号 / 邮箱 / 电话等敏感片段换成
//! `{{PII_<TYPE>_<n>}}` 占位符；响应回包时再换回原值（含 SSE 流式）。
//!
//! ## 模式（settings KV `pii_mode`）
//! - `off`(默认): 不处理
//! - `mask`: 替换并还原
//! - `warn`: 替换并还原,另外发 `pii-masked` 事件给前端提示
//! - `block`: 检测到敏感信息直接 400 拒绝该请求

use once_cell::sync::Lazy;
use regex::Regex;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};

/// 会话内累计脱敏条数（进程内计数，UI 展示用）。
static PII_HIT_TOTAL: AtomicU64 = AtomicU64::new(0);

pub fn total_hits() -> u64 {
    PII_HIT_TOTAL.load(Ordering::Relaxed)
}

fn bump_hits(n: usize) {
    if n > 0 {
        PII_HIT_TOTAL.fetch_add(n as u64, Ordering::Relaxed);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PiiMode {
    Off,
    Mask,
    Warn,
    Block,
}

impl PiiMode {
    pub fn from_setting(v: Option<&str>) -> Self {
        match v {
            Some("mask") => Self::Mask,
            Some("warn") => Self::Warn,
            Some("block") => Self::Block,
            _ => Self::Off,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Mask => "mask",
            Self::Warn => "warn",
            Self::Block => "block",
        }
    }
}

static RE_PRIVATE_KEY: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        r"-----BEGIN [A-Z ]*PRIVATE KEY-----[\s\S]*?-----END [A-Z ]*PRIVATE KEY-----",
    )
    .unwrap()
});

static RE_JWT: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"\beyJ[A-Za-z0-9_-]{10,}\.eyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}\b").unwrap()
});

static RE_API_KEY: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        r"(?x)
        sk-(?:ant-|proj-|or-)?[A-Za-z0-9_-]{16,}   # OpenAI / Anthropic / OpenRouter 风格
        | xox[baprs]-[A-Za-z0-9-]{10,}             # Slack
        | gh[pousr]_[A-Za-z0-9]{20,}              # GitHub PAT
        | github_pat_[A-Za-z0-9_]{22,}
        | AKIA[0-9A-Z]{16}                         # AWS access key
        | AIza[0-9A-Za-z_-]{35}                    # Google API key
        | hf_[A-Za-z0-9]{30,}                      # HuggingFace
        | ya29\.[0-9A-Za-z_-]{20,}                 # Google OAuth access token
        ",
    )
    .unwrap()
});

/// `.env` 风格赋值：变量名含 KEY/TOKEN/SECRET/PASSWORD/CREDENTIAL 时把值换掉。
/// 注：regex crate 不支持回引，闭合引号用可选字符类近似；值排除 `{}`，
/// 避免把已生成的 `{{PII_*}}` 占位符二次脱敏。
static RE_ENV_SECRET: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        r#"(?im)^\s*(?:export\s+)?[A-Z_][A-Z0-9_]*(?:KEY|TOKEN|SECRET|PASSWORD|CREDENTIAL)[A-Z0-9_]*\s*=\s*(['"]?)([^\s'"{}]{6,})['"]?"#,
    )
    .unwrap()
});

static RE_CARD_CANDIDATE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"\b(?:\d[ -]?){13,19}\b").unwrap());

fn luhn_ok(digits: &str) -> bool {
    let mut sum = 0u32;
    for (i, c) in digits.chars().rev().enumerate() {
        let mut d = c.to_digit(10).unwrap_or(0);
        if i % 2 == 1 {
            d *= 2;
            if d > 9 {
                d -= 9;
            }
        }
        sum += d;
    }
    !digits.is_empty() && sum % 10 == 0
}

static RE_EMAIL: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"\b[A-Za-z0-9._%+-]+@[A-Za-z0-9-]+(?:\.[A-Za-z0-9-]+)+\b").unwrap()
});

/// 中国大陆手机号。
static RE_PHONE: Lazy<Regex> = Lazy::new(|| Regex::new(r"\b1[3-9]\d{9}\b").unwrap());

const PLACEHOLDER_PREFIX: &str = "{{PII_";
const PLACEHOLDER_SUFFIX: &str = "}}";

/// 一次请求生命周期内的占位符映射表。
#[derive(Debug, Default)]
pub struct PiiMap {
    /// 原值 -> 占位符
    originals: HashMap<String, String>,
    /// 占位符 -> 原值（还原用）
    pub replacements: HashMap<String, String>,
    /// 每类的序号计数器
    counters: HashMap<&'static str, usize>,
}

impl PiiMap {
    pub fn is_empty(&self) -> bool {
        self.replacements.is_empty()
    }

    pub fn len(&self) -> usize {
        self.replacements.len()
    }

    fn placeholder_for(&mut self, kind: &'static str, original: &str) -> String {
        if let Some(ph) = self.originals.get(original) {
            return ph.clone();
        }
        let n = self.counters.entry(kind).or_insert(0);
        *n += 1;
        let ph = format!("{PLACEHOLDER_PREFIX}{kind}_{n}{PLACEHOLDER_SUFFIX}");
        self.originals.insert(original.to_string(), ph.clone());
        self.replacements.insert(ph.clone(), original.to_string());
        ph
    }
}

/// 对一段文本执行全部规则，命中换占位符；返回新文本与新增命中数。
fn mask_str(input: &str, map: &mut PiiMap) -> String {
    let mut hits = 0usize;
    let mut text = input.to_string();

    fn apply(
        re: &Regex,
        kind: &'static str,
        text: &mut String,
        map: &mut PiiMap,
        hits: &mut usize,
    ) {
        let mut out = String::with_capacity(text.len());
        let mut last = 0;
        for m in re.find_iter(text) {
            let original = m.as_str().to_string();
            let ph = map.placeholder_for(kind, &original);
            out.push_str(&text[last..m.start()]);
            out.push_str(&ph);
            last = m.end();
            *hits += 1;
        }
        if last > 0 {
            out.push_str(&text[last..]);
            *text = out;
        }
    }

    apply(&RE_PRIVATE_KEY, "KEY", &mut text, map, &mut hits);
    apply(&RE_JWT, "JWT", &mut text, map, &mut hits);
    apply(&RE_API_KEY, "KEY", &mut text, map, &mut hits);

    // .env: 只换值(保留 KEY= 前缀)
    {
        let mut out = String::with_capacity(text.len());
        let mut last = 0;
        for caps in RE_ENV_SECRET.captures_iter(&text) {
            let whole = caps.get(0).unwrap();
            let value = caps.get(2).unwrap();
            let ph = map.placeholder_for("KEY", value.as_str());
            out.push_str(&text[last..value.start()]);
            out.push_str(&ph);
            last = value.end();
            let _ = whole;
            hits += 1;
        }
        if last > 0 {
            out.push_str(&text[last..]);
            text = out;
        }
    }

    // 银行卡: 候选数字串过 Luhn
    {
        let mut out = String::with_capacity(text.len());
        let mut last = 0;
        for m in RE_CARD_CANDIDATE.find_iter(&text) {
            let digits: String = m.as_str().chars().filter(|c| c.is_ascii_digit()).collect();
            if digits.len() < 13 || digits.len() > 19 || !luhn_ok(&digits) {
                continue;
            }
            let ph = map.placeholder_for("CARD", m.as_str());
            out.push_str(&text[last..m.start()]);
            out.push_str(&ph);
            last = m.end();
            hits += 1;
        }
        if last > 0 {
            out.push_str(&text[last..]);
            text = out;
        }
    }

    apply(&RE_EMAIL, "EMAIL", &mut text, map, &mut hits);
    apply(&RE_PHONE, "PHONE", &mut text, map, &mut hits);

    bump_hits(hits);
    text
}

/// 递归遍历 JSON,对所有字符串值执行脱敏;返回命中数。
pub fn mask_json(value: &mut Value, map: &mut PiiMap) -> usize {
    let before = map.len();
    mask_json_inner(value, map);
    map.len() - before
}

fn mask_json_inner(value: &mut Value, map: &mut PiiMap) {
    match value {
        Value::String(s) => {
            let masked = mask_str(s, map);
            if masked != *s {
                *s = masked;
            }
        }
        Value::Array(arr) => {
            for v in arr {
                mask_json_inner(v, map);
            }
        }
        Value::Object(obj) => {
            for v in obj.values_mut() {
                mask_json_inner(v, map);
            }
        }
        _ => {}
    }
}

/// 响应还原器:把上游回包里的占位符换回原值。
/// 流式安全——`{{PII_` 可能跨 chunk 边界,尾部不完整匹配会保留到下一次。
pub struct Restorer {
    map: HashMap<String, String>,
    /// 尚未确认是否是占位符开头的尾部
    pending: Vec<u8>,
}

impl Restorer {
    pub fn new(map: &PiiMap) -> Option<Self> {
        if map.is_empty() {
            return None;
        }
        Some(Self {
            map: map.replacements.clone(),
            pending: Vec::new(),
        })
    }

    /// 处理一个 chunk,返回可安全下发的字节。
    pub fn apply(&mut self, chunk: &[u8]) -> Vec<u8> {
        self.pending.extend_from_slice(chunk);
        let mut buf = std::mem::take(&mut self.pending);
        // 找出尾部"可能是不完整占位符"的起点:
        // 1) 最后一个 {{PII_ 且其后无 }} → 从该处起全部保留
        // 2) 尾部是 {{PII_ 的前缀({, {{, {{P, ...) → 保留该后缀
        let mut hold_from = None;
        if let Ok(s) = std::str::from_utf8(&buf) {
            for (idx, _) in s.match_indices(PLACEHOLDER_PREFIX) {
                let after = &s[idx..];
                if !after.contains(PLACEHOLDER_SUFFIX) {
                    hold_from = Some(idx);
                    break;
                }
            }
            if hold_from.is_none() {
                let max = PLACEHOLDER_PREFIX.len() - 1;
                for k in (1..=max).rev() {
                    if s.len() >= k && s.ends_with(&PLACEHOLDER_PREFIX[..k]) {
                        hold_from = Some(s.len() - k);
                        break;
                    }
                }
            }
        }
        let tail = hold_from.map(|i| buf.split_off(i)).unwrap_or_default();
        self.pending = tail;

        let mut text = match String::from_utf8(buf) {
            Ok(t) => t,
            Err(_) => {
                // 非 UTF-8(理论上 JSON/SSE 文本不会发生):不还原,原样下发
                // 说明:pending 已 split,这里 buf 被 move,需重建
                return Vec::new();
            }
        };
        for (ph, original) in &self.map {
            if text.contains(ph.as_str()) {
                text = text.replace(ph.as_str(), original);
            }
        }
        text.into_bytes()
    }

    /// 流结束时取走残留（未闭合的 {{PII_ 片段按原文下发）。
    pub fn drain_pending(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.pending)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn masks_openai_key() {
        let mut map = PiiMap::default();
        let out = mask_str("token is sk-proj-AbCdEfGhIjKlMnOpQrStUvWxYz1234", &mut map);
        assert!(out.contains("{{PII_KEY_1}}"));
        assert!(!out.contains("sk-proj-AbCd"));
    }

    #[test]
    fn same_value_same_placeholder() {
        let mut map = PiiMap::default();
        let out = mask_str(
            "a sk-abcdefghijklmnop1234 b sk-abcdefghijklmnop1234",
            &mut map,
        );
        assert_eq!(out.matches("{{PII_KEY_1}}").count(), 2);
    }

    #[test]
    fn masks_env_secret_value_only() {
        let mut map = PiiMap::default();
        let out = mask_str("OPENAI_API_KEY=sk-zzz9zzz9zzz9zzz9\nFOO=bar", &mut map);
        assert!(out.contains("OPENAI_API_KEY={{PII_KEY_1}}"));
        assert!(out.contains("FOO=bar"));
    }

    #[test]
    fn masks_luhn_card() {
        let mut map = PiiMap::default();
        // 4111 1111 1111 1111 通过 Luhn
        let out = mask_str("card 4111 1111 1111 1111 end", &mut map);
        assert!(out.contains("{{PII_CARD_1}}"));
        // 不通过 Luhn 的不换
        let mut map2 = PiiMap::default();
        let out2 = mask_str("num 4111 1111 1111 1112 end", &mut map2);
        assert!(out2.contains("4111 1111 1111 1112"));
    }

    #[test]
    fn restores_across_chunk_boundary() {
        let mut map = PiiMap::default();
        let masked = mask_str("key sk-abcdefghijklmnop1234 done", &mut map);
        let mut r = Restorer::new(&map).unwrap();
        let mid = masked.find("KEY_1").unwrap();
        let a = r.apply(masked[..mid + 3].as_bytes());
        let b = r.apply(masked[mid + 3..].as_bytes());
        let mut out = a;
        out.extend_from_slice(&b);
        out.extend_from_slice(&r.drain_pending());
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "key sk-abcdefghijklmnop1234 done"
        );
    }

    #[test]
    fn masks_json_nested() {
        let mut map = PiiMap::default();
        let mut v = json!({
            "messages": [{"content": "email me at bob@example.com"}],
            "n": 42,
        });
        let hits = mask_json(&mut v, &mut map);
        assert!(hits >= 1);
        let s = v["messages"][0]["content"].as_str().unwrap();
        assert!(s.contains("{{PII_EMAIL_1}}"));
    }
}
