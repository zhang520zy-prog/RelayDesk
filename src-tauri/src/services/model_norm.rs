//! 模型名归一（照搬 magpie `sameModel`，R2）：
//! 小写、去厂商前缀（`vendor/model` → `model`）、`.` 转 `-`、
//! 空格/`_`/`-` 连续合并为一个 `-`、去快照日期尾缀。
//! `gpt-6`、`gpt-6-mini`、`gpt-6-sol` 仍是三个不同模型。

/// 归一后的等价键；同名不同写法落到同一键。
pub fn normalize_model(name: &str) -> String {
    // 去厂商前缀：取最后一个 `/` 之后的部分（openai/gpt-6.sol → gpt-6.sol）
    let base = name
        .rsplit('/')
        .next()
        .unwrap_or(name)
        .trim()
        .to_lowercase();
    // `.` → `-`，空格/_/- 连续合并为一个 `-`
    let mut out = String::with_capacity(base.len());
    let mut last_dash = true; // 丢弃开头分隔符
    for ch in base.chars() {
        let c = match ch {
            '.' | ' ' | '_' | '-' => '-',
            _ => ch,
        };
        if c == '-' {
            if last_dash {
                continue;
            }
            last_dash = true;
        } else {
            last_dash = false;
        }
        out.push(c);
    }
    let out = out.trim_end_matches('-').to_string();
    // 去快照日期尾缀：-yyyymmdd / -yyyy-mm-dd / -mmdd（mm 01-12 且 dd 01-31）
    if let Some(s) = strip_suffix_digits(&out, 8, |d| d.starts_with("19") || d.starts_with("20")) {
        return s.to_string();
    }
    if let Some(s) = strip_dashed_date(&out) {
        return s.to_string();
    }
    if let Some(s) = strip_suffix_digits(&out, 4, |d| {
        let mm: u32 = d[..2].parse().unwrap_or(0);
        let dd: u32 = d[2..].parse().unwrap_or(0);
        (1..=12).contains(&mm) && (1..=31).contains(&dd)
    }) {
        return s.to_string();
    }
    out
}

/// 归一后相等即视为同一模型。
pub fn same_model(a: &str, b: &str) -> bool {
    normalize_model(a) == normalize_model(b)
}

/// 去掉尾部的 `-<n位数字>`（pred 校验数字内容），返回剥掉日期的前缀；
/// 条件不满足或剥完为空返回 None。
fn strip_suffix_digits(s: &str, n: usize, pred: impl Fn(&str) -> bool) -> Option<&str> {
    let (head, tail) = s.rsplit_once('-')?;
    if tail.len() != n || !tail.bytes().all(|b| b.is_ascii_digit()) || !pred(tail) {
        return None;
    }
    (!head.is_empty()).then_some(head)
}

/// 去掉 `-yyyy-mm-dd` 形态的尾缀（两段分隔后各自是纯数字且形似日期）。
fn strip_dashed_date(s: &str) -> Option<&str> {
    let (head, tail) = s.rsplit_once('-')?;
    if tail.len() != 2 || !tail.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let (head, mid) = head.rsplit_once('-')?;
    if mid.len() != 2 || !mid.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let (head, year) = head.rsplit_once('-')?;
    if year.len() != 4 || !year.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let (mm, dd): (u32, u32) = (mid.parse().ok()?, tail.parse().ok()?);
    if !(1..=12).contains(&mm) || !(1..=31).contains(&dd) || head.is_empty() {
        return None;
    }
    Some(head)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// R2 验收：厂商前缀/大小写/分隔符写法归一；日期快照剥掉；
    /// gpt-6 与 gpt-6-mini/gpt-6-sol 仍是不同模型。
    #[test]
    fn same_model_normalizes_vendor_spelling() {
        for (a, b) in [
            ("GPT-6 Sol", "openai/gpt-6.sol"),
            ("gpt-6-sol", "openai/gpt-6.sol"),
            ("GPT-6 Sol", "gpt-6-sol"),
            ("gpt_6__sol", "gpt-6 sol"),
            ("claude-sonnet-4-5-20250929", "claude-sonnet-4-5"),
            ("claude-sonnet-4-5-2025-09-29", "claude-sonnet-4-5"),
            ("gpt-6-sol-0314", "gpt-6-sol"),
        ] {
            assert!(same_model(a, b), "{a:?} 与 {b:?} 应为同一模型");
        }
        for (a, b) in [
            ("gpt-6", "gpt-6-mini"),
            ("gpt-6", "gpt-6-sol"),
            ("gpt-6-mini", "gpt-6-sol"),
            ("gpt-6-2024", "gpt-6"), // 2024 不是合法 mmdd → 不剥
        ] {
            assert!(!same_model(a, b), "{a:?} 与 {b:?} 不应视为同一模型");
        }
    }
}
