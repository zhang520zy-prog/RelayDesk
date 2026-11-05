//! §8.1 路由信号：smart 策略的输入。选路时只读内存，
//! 不在请求路径上发任何网络请求。
//!
//! - 首字节耗时：`proxy_attempt_logs.first_token_ms` 的衰减平均，半衰期 1 小时；
//!   每次成功尝试更新，启动时用近 24h 记录重建。
//! - 分组倍率：`settings.relay_group_ratio:<分组>`（`relay_list_groups` 成功时写入），
//!   超过 24h 视为没有读数。
//! - 中转站余额 / Codex 官方额度：沿用 UsageCache 的读数；
//!   超过 30 分钟视为没有读数。

use std::collections::HashMap;
use std::sync::RwLock;
use std::time::{Duration, Instant};

/// 首字节衰减平均的半衰期
const FIRST_BYTE_HALF_LIFE: Duration = Duration::from_secs(3600);
/// 慢档相对阈值：> 同模型最快可用线路 3 倍且 > 30s（§5.9/§8.2 共用，D8）
/// 第 4 轮 D1：90s 绝对阈值已删除——对照测试证明真实任务首字节全部
/// 超过 90 秒，绝对阈值会把正常线路误判为慢档。
pub const SLOW_REL_FACTOR: f64 = 3.0;
pub const SLOW_REL_FLOOR_MS: f64 = 30_000.0;

/// §5.9/§8.2 共用的慢档判定（D8：两处共用一个函数）。
/// `sample_ms` 为线路本次/衰减均值，`fastest_ms` 为同模型最快可用线路的均值。
/// 只有相对条件：同一模型下比最快可用线路慢 3 倍以上且超过 30 秒；
/// 没有最快参照（None）时不能判慢。
pub fn is_slow(sample_ms: f64, fastest_ms: Option<f64>) -> bool {
    match fastest_ms {
        Some(f) => sample_ms > SLOW_REL_FACTOR * f && sample_ms > SLOW_REL_FLOOR_MS,
        None => false,
    }
}
/// 余额读数有效期
const BALANCE_STALE_AFTER_SECS: i64 = 30 * 60;
/// 分组倍率读数有效期
const RATIO_STALE_AFTER_SECS: i64 = 24 * 3600;

/// smart 分档结果
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SmartBand {
    /// 可用且有余量（或没有读数）
    #[default]
    HasMargin,
    /// 可用但余量偏低（窗口 ≥90%，或余额 < $1 / < 近24h平均时耗）
    LowMargin,
    /// 余量耗尽（窗口 ≥98%，或余额 ≤0）
    Depleted,
}

impl SmartBand {
    pub fn rank(self) -> u8 {
        match self {
            Self::HasMargin => 0,
            Self::LowMargin => 1,
            Self::Depleted => 2,
        }
    }
}

/// 单条线路的排序信号快照
#[derive(Debug, Clone, Copy, Default)]
pub struct LaneSignals {
    /// 首字节衰减平均（ms）；None = 无测量值
    pub first_byte_ms: Option<f64>,
    /// 分组倍率；None = 无读数或非分组线路
    pub group_ratio: Option<f64>,
    /// smart 分档
    pub band: SmartBand,
    /// Codex 官方账号：最大窗口的重置时间戳 + 次大窗口（同小时重置时比较）
    pub codex_windows: Option<(i64, Option<i64>)>,
}

pub struct RouteSignals {
    /// (provider_id, model) -> (ewma_ms, last_update)
    /// r2：按线路+实际发出的模型统计，luna 9s 与 sol 200s 不混均。
    first_byte: RwLock<HashMap<(String, String), (f64, Instant)>>,
    /// 主动测速样本（独立于真实请求 EWMA，不混入）：
    /// (provider_id, model) -> (ewma_ms, last_update)
    probe_first_byte: RwLock<HashMap<(String, String), (f64, Instant)>>,
    /// 探测游标：每 20 个请求提一条未测线路（§8.2）
    explore_counters: RwLock<HashMap<String, u64>>,
}

impl Default for RouteSignals {
    fn default() -> Self {
        Self::new()
    }
}

impl RouteSignals {
    pub fn new() -> Self {
        Self {
            first_byte: RwLock::new(HashMap::new()),
            probe_first_byte: RwLock::new(HashMap::new()),
            explore_counters: RwLock::new(HashMap::new()),
        }
    }

    /// 成功尝试结束：fold 新样本进衰减平均。
    /// ewma = (old * w + sample) / (w + 1)，w = 0.5^(dt/半衰期)。
    /// B1：第一个样本直接作为初值，不再被 (0+ms)/2 折半。
    pub fn record_first_byte(&self, provider_id: &str, model: &str, ms: u64) {
        let mut map = self.first_byte.write().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        let key = (provider_id.to_string(), model.to_string());
        match map.get_mut(&key) {
            None => {
                map.insert(key, (ms as f64, now));
            }
            Some(entry) => {
                let dt = now.duration_since(entry.1).as_secs_f64();
                let w = 0.5f64.powf(dt / FIRST_BYTE_HALF_LIFE.as_secs_f64());
                entry.0 = (entry.0 * w + ms as f64) / (w + 1.0);
                entry.1 = now;
            }
        }
    }

    /// 主动测速样本：与真实请求 EWMA 分离存放，仅用于恢复判断与相对排序。
    pub fn record_probe_first_byte(&self, provider_id: &str, model: &str, ms: u64) {
        let mut map = self
            .probe_first_byte
            .write()
            .unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        let key = (provider_id.to_string(), model.to_string());
        match map.get_mut(&key) {
            None => {
                map.insert(key, (ms as f64, now));
            }
            Some(entry) => {
                let dt = now.duration_since(entry.1).as_secs_f64();
                let w = 0.5f64.powf(dt / FIRST_BYTE_HALF_LIFE.as_secs_f64());
                entry.0 = (entry.0 * w + ms as f64) / (w + 1.0);
                entry.1 = now;
            }
        }
    }

    /// 测速样本均值（None = 无）。
    pub fn probe_first_byte_avg(&self, provider_id: &str, model: &str) -> Option<f64> {
        self.probe_first_byte
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(&(provider_id.to_string(), model.to_string()))
            .map(|(avg, _)| *avg)
    }

    /// 启动重建：按时间正序 fold 近 24h 的成功样本。
    /// `rows`: (provider_id, model, first_token_ms, started_at_epoch) 升序。
    /// r2：首包超时的尝试也传入（其 ms 即超时时长），一并计入。
    pub fn rebuild_first_byte(&self, rows: &[(String, String, i64, i64)]) {
        let mut map = self.first_byte.write().unwrap_or_else(|e| e.into_inner());
        let now_epoch = chrono::Utc::now().timestamp();
        let mut acc: HashMap<(String, String), (f64, f64)> = HashMap::new();
        for (pid, model, ms, ts) in rows {
            let age = (now_epoch - ts).max(0) as f64;
            let w = 0.5f64.powf(age / FIRST_BYTE_HALF_LIFE.as_secs_f64());
            let e = acc.entry((pid.clone(), model.clone())).or_default();
            e.0 += *ms as f64 * w;
            e.1 += w;
        }
        let now = Instant::now();
        for (key, (sum, weight)) in acc {
            if weight > 0.0 {
                map.insert(key, (sum / weight, now));
            }
        }
    }

    /// 当前衰减平均（ms）；None = 无测量值。
    pub fn first_byte_avg(&self, provider_id: &str, model: &str) -> Option<f64> {
        self.first_byte
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(&(provider_id.to_string(), model.to_string()))
            .map(|(avg, _)| *avg)
    }

    /// 给定候选集合内、该模型有真实测量值的最快均值（§5.9/§8.2 相对阈值用）。
    pub fn fastest_avg_for_model<'a>(
        &self,
        model: &str,
        lanes: impl Iterator<Item = &'a str>,
    ) -> Option<f64> {
        let map = self.first_byte.read().unwrap_or_else(|e| e.into_inner());
        let vals: Vec<f64> = lanes
            .filter_map(|pid| map.get(&(pid.to_string(), model.to_string())))
            .map(|(avg, _)| *avg)
            .collect();
        if vals.is_empty() {
            // 空集合=不限候选：取该模型所有线路读数的最快值
            return map
                .iter()
                .filter(|((_, m), _)| m == model)
                .map(|(_, (avg, _))| *avg)
                .reduce(f64::min);
        }
        vals.into_iter().reduce(f64::min)
    }

    /// 排序用的有效首字节：真实测量优先，测速样本兜底（未知档相对排序）。
    pub fn effective_first_byte(&self, provider_id: &str, model: &str) -> Option<f64> {
        self.first_byte_avg(provider_id, model)
            .or_else(|| self.probe_first_byte_avg(provider_id, model))
    }

    /// §8.2 探测游标：返回本次请求是否应该探测一条未测线路
    ///（每 20 个请求一次）。
    pub fn should_explore(&self, app_type: &str) -> bool {
        let mut counters = self
            .explore_counters
            .write()
            .unwrap_or_else(|e| e.into_inner());
        let c = counters.entry(app_type.to_string()).or_insert(0);
        *c = c.wrapping_add(1);
        *c % 20 == 0
    }

    /// 分组倍率读数：线路 id `universal-<app>-relay-<分组>` → settings。
    /// 读数超过 24h 返回 None。
    pub fn group_ratio(db: &crate::database::Database, provider_id: &str) -> Option<f64> {
        let group = provider_id
            .split("-relay-")
            .nth(1)
            .filter(|_| provider_id.starts_with("universal-"))?;
        let at = db
            .get_setting(&format!("relay_group_ratio_at:{group}"))
            .ok()
            .flatten()
            .and_then(|v| v.parse::<i64>().ok())?;
        let age = chrono::Utc::now().timestamp() - at;
        if age > RATIO_STALE_AFTER_SECS || age < -300 {
            return None;
        }
        db.get_setting(&format!("relay_group_ratio:{group}"))
            .ok()
            .flatten()
            .and_then(|v| v.parse::<f64>().ok())
    }

    /// `relay_list_groups` 成功后：倍率 + 获取时间落 settings（§8.1）。
    pub fn persist_group_ratios(
        db: &crate::database::Database,
        groups: &[crate::relay::RelayGroup],
    ) {
        let now = chrono::Utc::now().timestamp();
        for g in groups {
            if let Some(ratio) = g.ratio {
                let _ =
                    db.set_setting(&format!("relay_group_ratio:{}", g.name), &ratio.to_string());
                let _ = db.set_setting(
                    &format!("relay_group_ratio_at:{}", g.name),
                    &now.to_string(),
                );
            }
        }
    }

    /// 中转站余额分档：remaining ≤0 → Depleted；<1 美元 → LowMargin。
    /// 读数超过 30 分钟 → HasMargin（按"没有读数"处理）。
    /// `unit` 非 USD 的按原值比较（中转站余额单位不统一，不做汇率换算）。
    pub fn balance_band(
        cache: &crate::services::usage_cache::UsageCache,
        app_type: &str,
        provider_id: &str,
    ) -> SmartBand {
        use crate::app_config::AppType;
        let Ok(app) = app_type.parse::<AppType>() else {
            return SmartBand::HasMargin;
        };
        cache
            .with_script_at(&app, provider_id, |result, fetched_at| {
                let age = chrono::Utc::now().timestamp() - fetched_at;
                if age > BALANCE_STALE_AFTER_SECS || age < -300 || !result.success {
                    return SmartBand::HasMargin;
                }
                let remaining = result
                    .data
                    .as_ref()
                    .and_then(|plans| plans.first())
                    .and_then(|d| d.remaining);
                match remaining {
                    Some(r) if r <= 0.0 => SmartBand::Depleted,
                    Some(r) if r < 1.0 => SmartBand::LowMargin,
                    _ => SmartBand::HasMargin,
                }
            })
            .unwrap_or(SmartBand::HasMargin)
    }

    /// Codex 官方账号信号：smart 分档 + 最大窗口重置时间（§8.2 修 P09：
    /// 用最大窗口而不是最小窗口）。
    /// 返回 (band, (max_window_reset_ts, next_window_reset_ts))。
    pub fn codex_official_signal(
        cache: &crate::services::usage_cache::UsageCache,
        provider: &crate::provider::Provider,
    ) -> Option<(SmartBand, (i64, Option<i64>))> {
        let account_id = provider
            .meta
            .as_ref()
            .and_then(|m| m.managed_account_id_for("codex_oauth"))?;
        cache.with_codex_oauth(&account_id, |quota| {
            if !quota.success || quota.tiers.is_empty() {
                return None;
            }
            // 窗口大小排序：reset 时间最远的视为最大窗口（周窗 > 5小时窗）
            let mut tiers: Vec<(f64, i64)> = quota
                .tiers
                .iter()
                .map(|t| {
                    let reset = t
                        .resets_at
                        .as_deref()
                        .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
                        .map(|dt| dt.timestamp())
                        .unwrap_or(0);
                    (t.utilization, reset)
                })
                .collect();
            tiers.sort_by_key(|(_, reset)| *reset);
            let max_util = tiers.iter().map(|(u, _)| *u).fold(0.0f64, f64::max);
            let band = if max_util >= 98.0 {
                SmartBand::Depleted
            } else if max_util >= 90.0 {
                SmartBand::LowMargin
            } else {
                SmartBand::HasMargin
            };
            let mut resets: Vec<i64> = tiers.iter().map(|(_, r)| *r).filter(|r| *r > 0).collect();
            resets.sort_unstable();
            resets.dedup();
            let windows = resets
                .last()
                .map(|max| {
                    (
                        *max,
                        if resets.len() > 1 {
                            resets.get(resets.len() - 2).copied()
                        } else {
                            None
                        },
                    )
                })
                .unwrap_or((i64::MAX, None));
            Some((band, windows))
        })?
    }
}

/// §8.2 倍率比较：相差不到 10% 视为相同（0.95 和 1.0 视为相同）。
/// 返回 true 表示 a 明显更便宜。
pub fn ratio_cheaper(a: f64, b: f64) -> bool {
    a < b * 0.9
}

/// 首字节分桶：相差不到 20% 视为相同 → 用比值比较。
/// 返回 true 表示 a 明显快于 b。
pub fn first_byte_faster(a: f64, b: f64) -> bool {
    a < b * 0.8
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_sample_not_halved() {
        let s = RouteSignals::new();
        s.record_first_byte("p1", "m1", 200_000);
        let avg = s.first_byte_avg("p1", "m1").unwrap();
        assert!(
            (avg - 200_000.0).abs() < 1.0,
            "首个样本应原值进入均值，得 {avg}"
        );
    }

    #[test]
    fn signals_keyed_by_lane_and_model() {
        let s = RouteSignals::new();
        s.record_first_byte("p1", "m1", 5_000);
        s.record_first_byte("p1", "m2", 50_000);
        assert!((s.first_byte_avg("p1", "m1").unwrap() - 5_000.0).abs() < 1.0);
        assert!((s.first_byte_avg("p1", "m2").unwrap() - 50_000.0).abs() < 1.0);
        assert!(s.first_byte_avg("p1", "m3").is_none());
    }

    #[test]
    fn probe_ewma_separate_from_real() {
        let s = RouteSignals::new();
        s.record_probe_first_byte("p1", "m1", 3_000);
        assert!(s.first_byte_avg("p1", "m1").is_none());
        assert_eq!(s.probe_first_byte_avg("p1", "m1"), Some(3_000.0));
        // effective_first_byte 用探测读数兜底
        assert_eq!(s.effective_first_byte("p1", "m1"), Some(3_000.0));
    }

    #[test]
    fn is_slow_requires_relative_threshold() {
        // 第 4 轮 D1：绝对阈值已删——没有最快参照时不判慢
        assert!(!is_slow(200_000.0, None));
        assert!(!is_slow(90_001.0, None));
        // 相对阈值：>3× 最快 且 >30s
        assert!(is_slow(31_000.0, Some(10_000.0)));
        assert!(!is_slow(29_000.0, Some(10_000.0)));
        // 第 4 轮真实数据：fast 124s / 新渠道 146s 互不判慢
        assert!(!is_slow(146_000.0, Some(124_000.0)));
        // 最快 3s → 3×=9s 但未超 30s 下限 → 不算慢
        assert!(!is_slow(9_500.0, Some(3_000.0)));
        // 200s vs 最快 60s：>180s 且 >30s → 慢
        assert!(is_slow(200_000.0, Some(60_000.0)));
    }

    #[test]
    fn rebuild_includes_timeout_samples() {
        // 重建行按 (provider, model, ms, ts)；超时样本已按 240s 进 DAO 查询结果
        let now = chrono::Utc::now().timestamp();
        let s = RouteSignals::new();
        s.rebuild_first_byte(&[("p1".into(), "m1".into(), 240_000, now)]);
        let avg = s.first_byte_avg("p1", "m1").unwrap();
        assert!((avg - 240_000.0).abs() < 1.0);
    }

    #[test]
    fn fastest_avg_for_model_empty_lanes_returns_global() {
        let s = RouteSignals::new();
        s.record_first_byte("p1", "m1", 80_000);
        s.record_first_byte("p2", "m1", 10_000);
        s.record_first_byte("p3", "m2", 1_000);
        assert_eq!(
            s.fastest_avg_for_model("m1", std::iter::empty()),
            Some(10_000.0)
        );
        // 给定候选集合时只在集合内取
        assert_eq!(
            s.fastest_avg_for_model("m1", ["p1"].iter().copied()),
            Some(80_000.0)
        );
    }
}
