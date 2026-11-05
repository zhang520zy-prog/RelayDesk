// T3 模板组装配时接线调用；现阶段全模块 dead_code。
#![allow(dead_code)]

//! §3.2 T1 模型强弱/便宜判断（对齐 magpie `internal/provider/grouptemplate.go`
//! 的 strongest/cheapest/sizeOf，数据源换成中转站 `RelayModelInfo`：
//! 有效输出价 = 模型倍率 × 补全倍率 × 分组倍率）。
//!
//! 无价的模型退化为按名字猜大小（magpie 同款词表）；模型id里带
//! 非对话用途词（embed/tts/image…）的不参与强弱候选。

use std::collections::HashSet;

use crate::relay::RelayModelInfo;

/// 参与强弱排序的模型视图（由 RelayModelInfo 或供应商目录换算而来）。
#[derive(Debug, Clone, Default)]
pub struct RatedModel {
    pub id: String,
    /// 有效输出价；None=无价可依
    pub eff_out: Option<f64>,
    /// 能力标签（tools/vision/reasoning…）
    pub tags: Vec<String>,
    /// 发布时间（epoch 秒；无数据 None）
    pub released: Option<i64>,
}

/// 中转站模型 → 排序视图：有效输出价 = 模型倍率 × 补全倍率 × 分组倍率
/// （缺省乘子按 1 计，model_ratio 缺失视为无价）。
pub fn rate_relay_model(m: &RelayModelInfo) -> RatedModel {
    let eff_out = m
        .model_ratio
        .map(|mr| mr * m.completion_ratio.unwrap_or(1.0) * m.group_ratio.unwrap_or(1.0));
    RatedModel {
        id: m.id.clone(),
        eff_out,
        tags: m.tags.clone(),
        released: None,
    }
}

/// 分类结果：strong/cheap 按"最该先用的"序排列；vision/reasoning
/// 是能力标签集合（规则引擎看图/推理判定用）。
#[derive(Debug, Default)]
pub struct ModelStrength {
    pub strong: Vec<String>,
    pub cheap: Vec<String>,
    pub vision: HashSet<String>,
    pub reasoning: HashSet<String>,
}

// magpie grouptemplate.go 的词表：
// smallWords——便宜模型的 id 词；tinyWords——小到不敢给 agent 一轮的词。
const SMALL_WORDS: &[&str] = &[
    "mini",
    "nano",
    "flash",
    "haiku",
    "lite",
    "small",
    "air",
    "turbo",
    "fast",
    "instant",
    "tiny",
    "highspeed",
];
const TINY_WORDS: &[&str] = &["nano", "lite", "tiny"];
/// 非对话模型的 id 词（magpie nonChat）：画图/语音/嵌入/检索类不进强弱候选。
const NON_CHAT_WORDS: &[&str] = &[
    "embed",
    "rerank",
    "image",
    "imagen",
    "dall-e",
    "tts",
    "whisper",
    "audio",
    "realtime",
    "transcribe",
    "moderation",
    "ocr",
    "veo",
    "sora",
    "speech",
    "research",
    "guard",
    "computer-use",
];

/// 去掉路由厂商前缀的裸模型名（"openai/gpt-6-luna" → "gpt-6-luna"）。
fn bare_model(model: &str) -> &str {
    model.rsplit('/').next().unwrap_or(model)
}

/// 名字词切分：非字母数字（保留小数点供 Nb 解析）切词后整词匹配——
/// "gemini" 不会误判为 "mini"（对齐 magpie sizeOf）。
pub fn size_of(model: &str) -> (bool, bool) {
    let lower = bare_model(model).to_lowercase();
    let mut small = false;
    let mut tiny = false;
    for w in lower.split(|c: char| !c.is_ascii_alphanumeric() && c != '.') {
        if w.is_empty() {
            continue;
        }
        if let Some(num) = w.strip_suffix('b') {
            if let Ok(b) = num.parse::<f64>() {
                if b <= 72.0 {
                    small = true;
                }
                if b <= 15.0 {
                    tiny = true;
                }
                continue;
            }
        }
        small = small || SMALL_WORDS.contains(&w);
        tiny = tiny || TINY_WORDS.contains(&w);
    }
    (small, tiny)
}

/// 该模型 id 是否是对话用途（非 embed/tts/画图等专能模型）。
pub fn is_chat_model(id: &str) -> bool {
    let lower = id.to_lowercase();
    !NON_CHAT_WORDS.iter().any(|w| lower.contains(w))
}

fn has_tag(m: &RatedModel, tag: &str) -> bool {
    m.tags.iter().any(|t| t.eq_ignore_ascii_case(tag))
}

/// §3.2：从给定模型目录算出强/便宜/看图/推理集合。
///
/// - 强模型：有效输出价降序（无价沉底），同价档内小模型名排后，
///   再按发布时间新→id 字典序——"再按名字和发布顺序排"的落地；
/// - 便宜模型：有效输出价 ≤ 最强价的 1/4；无价时按名字判小模型
///   （强模型本身是名字小模型时小名模型不再充数）；
/// - vision/reasoning：tags 命中。
pub fn classify(models: impl IntoIterator<Item = RatedModel>) -> ModelStrength {
    let rated: Vec<RatedModel> = models
        .into_iter()
        .filter(|m| is_chat_model(&m.id))
        .collect();
    let mut out = ModelStrength::default();
    for m in &rated {
        if has_tag(m, "vision") {
            out.vision.insert(m.id.clone());
        }
        if has_tag(m, "reasoning") {
            out.reasoning.insert(m.id.clone());
        }
    }

    // 强模型排序：价高在前（无价沉底）→ 非小名在前 → 新发布在前 → id。
    let mut strong: Vec<&RatedModel> = rated.iter().collect();
    strong.sort_by(|a, b| {
        let priced = |m: &&RatedModel| m.eff_out.unwrap_or(f64::NEG_INFINITY);
        priced(b)
            .partial_cmp(&priced(a))
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| size_of(&a.id).0.cmp(&size_of(&b.id).0))
            .then_with(|| b.released.cmp(&a.released))
            .then_with(|| a.id.cmp(&b.id))
    });

    // 便宜模型：有效价 ≤ 最强价 1/4；无价时按小名模型补位。
    let strongest = strong.first().copied();
    let strong_priced = strongest.and_then(|s| s.eff_out);
    let strong_small = strongest.map(|s| size_of(&s.id).0).unwrap_or(false);
    let mut cheap_priced: Vec<&RatedModel> = Vec::new();
    let mut cheap_named: Vec<&RatedModel> = Vec::new();
    for m in &rated {
        if Some(m.id.as_str()) == strongest.map(|s| s.id.as_str()) {
            continue;
        }
        match (strong_priced, m.eff_out) {
            (Some(s), Some(e)) if e <= s / 4.0 => cheap_priced.push(m),
            // 无价便宜候选：小名模型、且强模型自身不是小名模型
            // （全是小名模型时没有可充数的小模型——magpie no-price 分支）。
            (_, None) if !strong_small && size_of(&m.id).0 => cheap_named.push(m),
            _ => {}
        }
    }
    // 有价便宜：能干的在前（价高/新发布/id）；无名便宜：non-tiny 在前。
    cheap_priced.sort_by(|a, b| {
        b.eff_out
            .partial_cmp(&a.eff_out)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| b.released.cmp(&a.released))
            .then_with(|| a.id.cmp(&b.id))
    });
    cheap_named.sort_by(|a, b| {
        size_of(&a.id)
            .1
            .cmp(&size_of(&b.id).1)
            .then_with(|| b.released.cmp(&a.released))
            .then_with(|| a.id.cmp(&b.id))
    });
    out.strong = strong.into_iter().map(|m| m.id.clone()).collect();
    out.cheap = cheap_priced
        .into_iter()
        .chain(cheap_named)
        .map(|m| m.id.clone())
        .collect();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(id: &str, eff: Option<f64>, tags: &[&str]) -> RatedModel {
        RatedModel {
            id: id.to_string(),
            eff_out: eff,
            tags: tags.iter().map(|t| t.to_string()).collect(),
            released: None,
        }
    }

    /// §3.2：有效输出价最高档为强；≤1/4 为便宜。
    #[test]
    fn classify_by_effective_price() {
        let catalog = vec![
            m("gpt-6.1-sol", Some(60.0), &["reasoning", "vision"]),
            m("gpt-6.1-luna", Some(12.0), &["reasoning"]),
            m("gpt-6.1-mini", Some(6.0), &[]),
            m("gpt-6.1-nano", Some(1.0), &[]),
            m("dall-e-3", Some(0.5), &[]), // 非对话模型不参与
        ];
        let s = classify(catalog);
        assert_eq!(s.strong[0], "gpt-6.1-sol");
        // 60/4=15：luna(12) 与 mini(6)/nano(1) 都是便宜候选，价高在前
        assert_eq!(s.cheap[0], "gpt-6.1-luna");
        assert!(s.cheap.contains(&"gpt-6.1-mini".to_string()));
        assert!(!s.cheap.contains(&"gpt-6.1-sol".to_string()));
        assert!(!s.strong.contains(&"dall-e-3".to_string()));
        assert!(s.vision.contains("gpt-6.1-sol"));
        assert!(s.reasoning.contains("gpt-6.1-sol"));
        assert!(s.reasoning.contains("gpt-6.1-luna"));
    }

    /// 无价时：强模型取非小名模型，便宜位由小名模型充数（magpie
    /// no-price 分支）；最强是小名则小名不再充便宜。
    #[test]
    fn classify_unpriced_falls_back_to_name_heuristics() {
        let s = classify(vec![
            m("alpha-flagship", None, &[]),
            m("alpha-mini", None, &[]),
            m("alpha-nano", None, &[]),
        ]);
        assert!(!s.strong.is_empty());
        // 小名模型进便宜候选（non-tiny 在前：mini 先于 nano）
        assert_eq!(s.cheap[0], "alpha-mini");
        assert_eq!(s.cheap[1], "alpha-nano");

        // 全部是小名模型 → 没有可充数的小名模型
        let s2 = classify(vec![m("b-mini", None, &[]), m("b-nano", None, &[])]);
        assert!(!s2.strong.is_empty());
        assert!(s2.cheap.is_empty());
    }

    /// 名字词切分：整词匹配——gemini 不算 mini；Nb 规则小/微。
    #[test]
    fn size_of_word_semantics() {
        assert_eq!(size_of("gpt-6.1-mini"), (true, false));
        assert_eq!(size_of("gemini-3-pro"), (false, false));
        assert_eq!(size_of("claude-haiku-4-5"), (true, false));
        assert_eq!(size_of("qwen-8b"), (true, true)); // ≤15b → tiny
        assert_eq!(size_of("qwen-32b"), (true, false)); // ≤72b → small
        assert_eq!(size_of("qwen-100b"), (false, false));
        assert_eq!(size_of("openai/gpt-6.1-nano"), (true, true)); // 剥厂商前缀
    }

    /// 非对话用途词过滤。
    #[test]
    fn non_chat_models_excluded() {
        for id in [
            "text-embedding-3",
            "dall-e-3",
            "whisper-1",
            "tts-1",
            "imagen-4",
            "rerank-v3",
        ] {
            assert!(!is_chat_model(id), "{id}");
        }
        for id in ["gpt-6.1-sol", "claude-opus-4-6", "gemini-3-pro"] {
            assert!(is_chat_model(id), "{id}");
        }
    }

    /// RelayModelInfo → RatedModel：有效价 = 模型×补全×分组倍率。
    #[test]
    fn relay_model_effective_price() {
        let info = RelayModelInfo {
            id: "m".into(),
            description: None,
            tags: vec!["vision".into()],
            model_ratio: Some(30.0),
            group_ratio: Some(2.0),
            model_price: None,
            quota_type: None,
            completion_ratio: Some(1.5),
        };
        let r = rate_relay_model(&info);
        assert_eq!(r.eff_out, Some(90.0));
        // 缺省乘子按 1
        let info2 = RelayModelInfo {
            model_ratio: Some(30.0),
            group_ratio: None,
            completion_ratio: None,
            ..info.clone()
        };
        assert_eq!(rate_relay_model(&info2).eff_out, Some(30.0));
        // model_ratio 缺失 → 无价
        let info3 = RelayModelInfo {
            model_ratio: None,
            ..info
        };
        assert_eq!(rate_relay_model(&info3).eff_out, None);
    }
}
