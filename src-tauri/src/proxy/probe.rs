//! §5.1 r2 主动测速（对应 magpie gateway-routing 的 key 类线路后台探测）。
//!
//! 对「休息中」或「慢档」的线路定期发一个极小的流式请求，只测首字节：
//! - 所有线路用同一探测体（输入几个 token、`max_output_tokens` 最小、开流式），
//!   比较的是渠道本身快慢，不受真实请求大小影响；
//! - 探测结果写独立的 probe EWMA（与真实请求首字节分开），
//!   仅用于判断恢复与相对排序；
//! - 间隔 2 分钟起步翻倍、封顶 30 分钟；只测最近 1 小时真实用过的
//!   「线路+模型」组合，控制额度消耗；
//! - 探测返回 200 即视为恢复：清掉覆盖该组合的休息条目。

use std::collections::{HashMap, HashSet};
use std::str::FromStr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::app_config::AppType;
use crate::database::Database;
use crate::proxy::provider_router::ProviderRouter;
use crate::proxy::rest::RestKey;

/// 探测轮询节拍（每次循环检查有没有到期的组合）。
const TICK: Duration = Duration::from_secs(30);
/// 探测间隔：2min 起步，翻倍，封顶 30min。
const INTERVAL_MIN: Duration = Duration::from_secs(120);
const INTERVAL_MAX: Duration = Duration::from_secs(1800);
/// 只测最近 1 小时真实用过的组合。
const RECENT_USE: i64 = 3600;
/// 探测请求自身超时（首字节等满即失败，进入下一轮翻倍）。
const PROBE_TIMEOUT: Duration = Duration::from_secs(90);

pub struct ProbeRunner {
    router: Arc<ProviderRouter>,
    db: Arc<Database>,
    /// key = "app|pid|model" → (下次探测时间, 当前间隔)
    schedule: Mutex<HashMap<String, (Instant, Duration)>>,
}

impl ProbeRunner {
    /// 启动后台测速循环（随 app 生命周期运行）。
    pub fn spawn(router: Arc<ProviderRouter>, db: Arc<Database>) {
        let runner = Arc::new(Self {
            router,
            db,
            schedule: Mutex::new(HashMap::new()),
        });
        tauri::async_runtime::spawn(async move {
            loop {
                runner.tick().await;
                tokio::time::sleep(TICK).await;
            }
        });
    }

    async fn tick(&self) {
        if !self.router.rest_engine_enabled() {
            return;
        }
        let now_epoch = chrono::Utc::now().timestamp();
        let since = now_epoch - RECENT_USE;
        let now = Instant::now();
        let mut due: Vec<(String, String, String)> = Vec::new(); // (app, pid, model)
        let mut seen: HashSet<String> = HashSet::new();
        for app in AppType::all() {
            let app = app.as_str().to_string();
            let combos = match self.db.attempt_first_byte_samples(&app, since) {
                Ok(rows) => rows,
                Err(_) => continue,
            };
            let rest_snapshot = self.router.rest_table.snapshot();
            for (pid, model, _ms, _ts) in combos {
                let key = format!("{app}|{pid}|{model}");
                if !seen.insert(key.clone()) {
                    continue;
                }
                // 覆盖该组合的休息：同线路模型粒度或整线路粒度
                let covering: Vec<RestKey> = rest_snapshot
                    .keys()
                    .filter(|k| {
                        k.app_type == app
                            && k.provider_id == pid
                            && (k.model.is_none() || k.model.as_deref() == Some(model.as_str()))
                    })
                    .cloned()
                    .collect();
                let resting = covering
                    .iter()
                    .any(|k| self.router.rest_table.view(k, now).is_some());
                let model_key = RestKey {
                    app_type: app.clone(),
                    provider_id: pid.clone(),
                    model: Some(model.clone()),
                };
                let slow = self.router.rest_table.slow_count(&model_key) > 0
                    || self
                        .router
                        .route_signals
                        .first_byte_avg(&pid, &model)
                        .is_some_and(|avg| {
                            crate::proxy::route_signals::is_slow(
                                avg,
                                self.router
                                    .route_signals
                                    .fastest_avg_for_model(&model, std::iter::empty()),
                            )
                        });
                if !resting && !slow {
                    continue;
                }
                let due_at = self
                    .schedule
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .get(&key)
                    .map(|(t, _)| *t);
                match due_at {
                    Some(t) if t > now => {}
                    _ => due.push((app.clone(), pid, model)),
                }
            }
        }
        for (app, pid, model) in due {
            self.probe_one(&app, &pid, &model).await;
        }
    }

    /// 对单个「线路+模型」发最小流式探测，记录首字节/处理恢复/翻倍间隔。
    async fn probe_one(&self, app: &str, pid: &str, model: &str) {
        let sched_key = format!("{app}|{pid}|{model}");
        let cur_interval = self
            .schedule
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&sched_key)
            .map(|(_, i)| *i)
            .unwrap_or(INTERVAL_MIN);
        let app_type = match AppType::from_str(app) {
            Ok(t) => t,
            Err(_) => return,
        };
        let (endpoint, body) = match probe_request(&app_type, model) {
            Some(v) => v,
            None => return, // 该应用类型没有探测体定义，跳过
        };
        let adapter = match crate::proxy::providers::get_adapter(&app_type) {
            Some(a) => a,
            None => return,
        };
        let provider = match self
            .db
            .get_all_providers(app)
            .ok()
            .and_then(|m| m.get(pid).cloned())
        {
            Some(p) => p,
            None => return,
        };
        let base = match adapter.extract_base_url(&provider) {
            Ok(b) => b,
            Err(_) => return,
        };
        let url = adapter.build_url(&base, endpoint);
        let auth = match adapter.extract_auth(&provider) {
            Some(a) => a,
            None => return,
        };
        let headers = match adapter.get_auth_headers(&auth) {
            Ok(h) => h,
            Err(_) => return,
        };
        let client = crate::proxy::http_client::get();
        let mut req = client
            .post(&url)
            .timeout(PROBE_TIMEOUT)
            .header("content-type", "application/json")
            .body(serde_json::to_vec(&body).unwrap_or_default());
        for (name, value) in headers {
            req = req.header(name, value);
        }
        let started = Instant::now();
        let result = req.send().await;
        // 本轮完成 → 下次 = now + interval，间隔翻倍（成功回 2min 重测确认）
        let next = if result
            .as_ref()
            .map(|r| r.status().is_success())
            .unwrap_or(false)
        {
            INTERVAL_MIN
        } else {
            (cur_interval * 2).min(INTERVAL_MAX)
        };
        self.schedule
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(sched_key, (Instant::now() + next, next));
        match result {
            Ok(resp) if resp.status().is_success() => {
                let ttfb_ms = started.elapsed().as_millis() as u64;
                self.router
                    .route_signals
                    .record_probe_first_byte(pid, model, ttfb_ms);
                // 恢复判定：200 即清掉覆盖该组合的休息条目
                let now = Instant::now();
                for key in self.router.rest_table.snapshot().keys() {
                    if key.app_type == app
                        && key.provider_id == pid
                        && (key.model.is_none() || key.model.as_deref() == Some(model))
                        && self.router.rest_table.view(key, now).is_some()
                    {
                        self.router.rest_table.clear(key);
                    }
                }
                log::info!("[{app}] 测速探测 {pid} model={model}: 200 ttfb={ttfb_ms}ms → 已清休息");
            }
            Ok(resp) => {
                log::debug!(
                    "[{app}] 测速探测 {pid} model={model}: HTTP {}",
                    resp.status().as_u16()
                );
            }
            Err(e) => {
                log::debug!("[{app}] 测速探测 {pid} model={model}: {e}");
            }
        }
    }
}

/// 每个应用类型的最小流式探测体（全线路同体，测渠道快慢）。
/// 输入几个 token、输出 1 token、开流式——首字节即"渠道启动速度"。
fn probe_request(app_type: &AppType, model: &str) -> Option<(&'static str, serde_json::Value)> {
    match app_type {
        AppType::Codex => Some((
            "/responses",
            serde_json::json!({
                "model": model,
                "store": false,
                "stream": true,
                "max_output_tokens": 16,
                "input": [{
                    "type": "message",
                    "role": "user",
                    "content": [{ "type": "input_text", "text": "hi" }]
                }]
            }),
        )),
        AppType::Claude => Some((
            "/v1/messages",
            serde_json::json!({
                "model": model,
                "max_tokens": 1,
                "stream": true,
                "messages": [{ "role": "user", "content": "hi" }]
            }),
        )),
        // 其他应用类型暂无同体探测定义，先不测（真实请求照常走）。
        _ => None,
    }
}
