//! §7 亲和层：同一会话尽量留在同一条线路，保住上游 prompt cache。
//!
//! - `conversation_key`：会话键提取（session_id → prompt_cache_key → 内容指纹）
//! - `is_within_turn`：同一轮内判定（最后一条是工具调用结果）
//! - `AffinityStore`：LRU 512 + 24h 淘汰 + `affinity.json` 原子持久化（5s 节流）

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// 粘住冷却：默认 5 分钟；Codex 官方账号线路 1 小时（§7.2）
pub const DEFAULT_COOLDOWN: Duration = Duration::from_secs(5 * 60);
pub const CODEX_OFFICIAL_COOLDOWN: Duration = Duration::from_secs(60 * 60);
/// 跨轮粘住的上轮缓存门槛（cache_read + cache_creation）
pub const MIN_CACHE_TOKENS: u64 = 1024;
/// LRU 上限 / 24h 未使用淘汰
const MAX_ENTRIES: usize = 512;
const EVICT_AFTER: Duration = Duration::from_secs(24 * 3600);
/// 持久化节流间隔
const FLUSH_INTERVAL: Duration = Duration::from_secs(5);
/// 指纹取的内容前缀长度
const FP_PREFIX: usize = 4 * 1024;

// ============================================================================
// 会话键提取（§7.1）
// ============================================================================

/// 提取会话键。`client_session_id` 只接受客户端真实提供的值
/// （生成的 UUID 不粘，同 `client_provided=false` 语义）。
pub fn conversation_key(
    app_type: &str,
    client_session_id: Option<&str>,
    body: &Value,
) -> Option<String> {
    // 1. 客户端提供的会话键
    if let Some(id) = client_session_id.filter(|s| !s.is_empty()) {
        return Some(format!("sess:{id}"));
    }
    // 2. 请求体 prompt_cache_key（部分 Codex 版本）
    if let Some(key) = body
        .get("prompt_cache_key")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
    {
        return Some(format!("pck:{key}"));
    }
    // 3/4. 内容指纹
    fingerprint(app_type, body)
}

/// 内容指纹：只用会话开头的内容，保证同一会话每轮算出同一个键。
/// 只存哈希，不存原文。
fn fingerprint(app_type: &str, body: &Value) -> Option<String> {
    let mut h = Sha256::new();
    h.update(app_type.as_bytes());
    h.update([0]);

    if app_type == "gemini" {
        // Gemini：systemInstruction 前 4KB + contents[0] 前 4KB
        let sys = body
            .get("systemInstruction")
            .map(canonical_text)
            .unwrap_or_default();
        let first = body
            .get("contents")
            .and_then(|v| v.as_array())
            .and_then(|a| a.first())
            .map(canonical_text)
            .unwrap_or_default();
        if sys.is_empty() && first.is_empty() {
            return None;
        }
        h.update(&sys.as_bytes()[..sys.len().min(FP_PREFIX)]);
        h.update([0]);
        h.update(&first.as_bytes()[..first.len().min(FP_PREFIX)]);
        return Some(format!("fp:{:x}", h.finalize()));
    }

    let model = body.get("model").and_then(|v| v.as_str()).unwrap_or("");
    let instructions = body
        .get("instructions")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let first_user = first_user_message_text(body);
    if instructions.is_empty() && first_user.is_empty() {
        return None;
    }
    h.update(model.as_bytes());
    h.update([0]);
    h.update(&instructions.as_bytes()[..instructions.len().min(FP_PREFIX)]);
    h.update([0]);
    h.update(&first_user.as_bytes()[..first_user.len().min(FP_PREFIX)]);
    Some(format!("fp:{:x}", h.finalize()))
}

/// 取「第一条 user 消息」的文本（Responses input / Chat messages / Anthropic messages）
fn first_user_message_text(body: &Value) -> String {
    // Responses: input[] 里第一个 role==user（或无 role 的 message 项）
    if let Some(input) = body.get("input").and_then(|v| v.as_array()) {
        for item in input {
            let is_user = item
                .get("role")
                .and_then(|r| r.as_str())
                .map(|r| r == "user")
                .unwrap_or(false);
            if is_user {
                return canonical_text(item);
            }
        }
        // input 里没有显式 role 的，取第一项
        if let Some(first) = input.first() {
            return canonical_text(first);
        }
        return String::new();
    }
    // Chat / Anthropic: messages[] 里第一个 role==user
    if let Some(msgs) = body.get("messages").and_then(|v| v.as_array()) {
        for msg in msgs {
            if msg.get("role").and_then(|r| r.as_str()) == Some("user") {
                return canonical_text(msg);
            }
        }
    }
    String::new()
}

/// JSON 值的规范化文本（数组 content 拼接、对象序列化），供指纹使用。
fn canonical_text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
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

/// §7.2 同一轮内判定：请求里最后一条是工具调用结果。
/// Responses: input 末项 type=function_call_output；
/// Chat: 末条 role=tool；Anthropic: 末条 user 消息含 tool_result。
pub fn is_within_turn(_app_type: &str, body: &Value) -> bool {
    if let Some(input) = body.get("input").and_then(|v| v.as_array()) {
        if let Some(last) = input.last() {
            return last.get("type").and_then(|t| t.as_str()) == Some("function_call_output");
        }
        return false;
    }
    if let Some(msgs) = body.get("messages").and_then(|v| v.as_array()) {
        let Some(last) = msgs.last() else {
            return false;
        };
        match last.get("role").and_then(|r| r.as_str()) {
            Some("tool") => true,
            Some("user") => last
                .get("content")
                .and_then(|c| c.as_array())
                .is_some_and(|parts| {
                    parts
                        .iter()
                        .any(|b| b.get("type").and_then(|t| t.as_str()) == Some("tool_result"))
                }),
            _ => false,
        }
    } else {
        false
    }
}

// ============================================================================
// 存储（§7.3）
// ============================================================================

#[derive(Debug, Clone)]
pub struct AffinityRecord {
    pub provider_id: String,
    /// 上次成功时间（Instant 做冷却比较）
    pub last_at: Instant,
    /// 上轮 cache_read + cache_creation
    pub last_cache_tokens: u64,
    /// r2/D10：换线路接管标记——本记录由"前一条线路失败后换线成功"写入，
    /// 下一轮无视缓存门槛仍粘住；只管一轮，消费后清掉。
    pub taken_over: bool,
    last_used: Instant,
}

/// 落盘的记录形态（Instant 不可序列化，存 epoch 秒）
#[derive(Serialize, Deserialize)]
struct DiskRecord {
    provider_id: String,
    last_at_epoch: i64,
    last_cache_tokens: u64,
    /// 读旧文件时缺省 false（r2 新增字段向后兼容）
    #[serde(default)]
    taken_over: bool,
}

pub struct AffinityStore {
    inner: Mutex<AffinityInner>,
    path: Option<PathBuf>,
}

struct AffinityInner {
    map: HashMap<String, AffinityRecord>,
    dirty: bool,
    last_flush: Instant,
}

impl Default for AffinityStore {
    fn default() -> Self {
        Self::new(None)
    }
}

impl AffinityStore {
    /// `path=None` = 纯内存（测试）；Some 时读写 affinity.json。
    pub fn new(path: Option<PathBuf>) -> Self {
        let map = path
            .as_ref()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|text| serde_json::from_str::<HashMap<String, DiskRecord>>(&text).ok())
            .map(|disk| {
                let now = Instant::now();
                let now_epoch = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs() as i64)
                    .unwrap_or(0);
                disk.into_iter()
                    .filter_map(|(k, r)| {
                        // 24h 前的记录在载入时即丢
                        let age_secs = (now_epoch - r.last_at_epoch).max(0) as u64;
                        if age_secs > EVICT_AFTER.as_secs() {
                            return None;
                        }
                        let last_at = now.checked_sub(Duration::from_secs(age_secs))?;
                        Some((
                            k,
                            AffinityRecord {
                                provider_id: r.provider_id,
                                last_at,
                                last_cache_tokens: r.last_cache_tokens,
                                taken_over: r.taken_over,
                                last_used: now,
                            },
                        ))
                    })
                    .collect()
            })
            .unwrap_or_default();
        Self {
            inner: Mutex::new(AffinityInner {
                map,
                dirty: false,
                last_flush: Instant::now(),
            }),
            path,
        }
    }

    /// 正式版路径：`get_app_config_dir()/affinity.json`（beta 由目录本身区分）。
    pub fn default_path() -> Option<PathBuf> {
        Some(crate::config::get_app_config_dir().join("affinity.json"))
    }

    /// §7.3 只存哈希键：所有入口先哈希，原文键不进表不落盘。
    fn hk(key: &str) -> String {
        format!("{:x}", Sha256::digest(key.as_bytes()))
    }

    pub fn get(&self, key: &str) -> Option<AffinityRecord> {
        let key = Self::hk(key);
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let rec = inner.map.get_mut(&key)?;
        rec.last_used = Instant::now();
        Some(rec.clone())
    }

    pub fn remove(&self, key: &str) {
        let key = Self::hk(key);
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if inner.map.remove(&key).is_some() {
            inner.dirty = true;
        }
    }

    /// 成功服务后记录：conv_key → provider_id。
    /// 保留已有 last_cache_tokens（cache 值由 note_cache 异步补齐）。
    pub fn record_success(&self, key: &str, provider_id: &str) {
        let key = Self::hk(key);
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        evict_stale(&mut inner.map);
        let now = Instant::now();
        let prev_cache = inner
            .map
            .get(&key)
            .map(|r| r.last_cache_tokens)
            .unwrap_or(0);
        inner.map.insert(
            key,
            AffinityRecord {
                provider_id: provider_id.to_string(),
                last_at: now,
                last_cache_tokens: prev_cache,
                taken_over: false,
                last_used: now,
            },
        );
        if inner.map.len() > MAX_ENTRIES {
            // LRU：踢掉最久未用的一条
            if let Some(oldest) = inner
                .map
                .iter()
                .min_by_key(|(_, r)| r.last_used)
                .map(|(k, _)| k.clone())
            {
                inner.map.remove(&oldest);
            }
        }
        inner.dirty = true;
        self.flush_locked(&mut inner, false);
    }

    /// r2/D10 换线接管：前一条线路首包超时或失败、本线路成功——
    /// 记录命中线路并标记 taken_over，下一轮无视缓存门槛粘住。
    pub fn record_takeover(&self, key: &str, provider_id: &str) {
        let key = Self::hk(key);
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        evict_stale(&mut inner.map);
        let now = Instant::now();
        inner.map.insert(
            key,
            AffinityRecord {
                provider_id: provider_id.to_string(),
                last_at: now,
                last_cache_tokens: 0,
                taken_over: true,
                last_used: now,
            },
        );
        inner.dirty = true;
        self.flush_locked(&mut inner, false);
    }

    /// taken_over 只管一轮：本轮因它粘住后清掉标记（记录保留）。
    pub fn consume_takeover(&self, key: &str) {
        let key = Self::hk(key);
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(rec) = inner.map.get_mut(&key) {
            if rec.taken_over {
                rec.taken_over = false;
                inner.dirty = true;
            }
        }
    }

    /// 用量结算后补记上轮缓存 token（跨轮粘住判定的输入）。
    pub fn note_cache(&self, key: &str, cache_tokens: u64) {
        let key = Self::hk(key);
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(rec) = inner.map.get_mut(&key) {
            rec.last_cache_tokens = cache_tokens;
            inner.dirty = true;
        }
        self.flush_locked(&mut inner, false);
    }

    /// 强制落盘（退出路径调用）。
    pub fn flush(&self) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        self.flush_locked(&mut inner, true);
    }

    /// 原子写：临时文件 + rename；`force=false` 时受 5s 节流。
    fn flush_locked(&self, inner: &mut AffinityInner, force: bool) {
        let Some(path) = &self.path else {
            return;
        };
        if !inner.dirty {
            return;
        }
        if !force && inner.last_flush.elapsed() < FLUSH_INTERVAL {
            return;
        }
        let now_epoch = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        let disk: HashMap<String, DiskRecord> = inner
            .map
            .iter()
            .map(|(k, r)| {
                (
                    k.clone(),
                    DiskRecord {
                        provider_id: r.provider_id.clone(),
                        last_at_epoch: now_epoch - r.last_at.elapsed().as_secs() as i64,
                        last_cache_tokens: r.last_cache_tokens,
                        taken_over: r.taken_over,
                    },
                )
            })
            .collect();
        if let Ok(text) = serde_json::to_string(&disk) {
            let tmp = path.with_extension("json.tmp");
            if std::fs::write(&tmp, text).is_ok() {
                let _ = std::fs::rename(&tmp, path);
            }
        }
        inner.dirty = false;
        inner.last_flush = Instant::now();
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .map
            .len()
    }
}

impl Drop for AffinityStore {
    fn drop(&mut self) {
        self.flush();
    }
}

fn evict_stale(map: &mut HashMap<String, AffinityRecord>) {
    let now = Instant::now();
    map.retain(|_, r| now.duration_since(r.last_used) < EVICT_AFTER);
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn codex_body(turn: usize) -> Value {
        // 同一会话：instructions 与首条 user 消息不变，后续轮只追加内容
        let mut input = vec![
            json!({"role": "user", "content": [{"type": "input_text", "text": "帮我重构路由模块"}]}),
        ];
        for i in 1..=turn {
            input.push(
                json!({"type": "function_call_output", "call_id": format!("c{i}"), "output": "ok"}),
            );
            input.push(json!({"role": "assistant", "content": "done"}));
        }
        json!({
            "model": "gpt-6.1",
            "instructions": "你是 codex 助手，负责代码修改",
            "input": input,
        })
    }

    #[test]
    fn codex_fingerprint_stable_across_turns() {
        let k1 = conversation_key("codex", None, &codex_body(1));
        let k3 = conversation_key("codex", None, &codex_body(3));
        assert!(k1.is_some());
        assert_eq!(k1, k3);
    }

    #[test]
    fn codex_fingerprint_differs_between_sessions() {
        let a = conversation_key("codex", None, &codex_body(2));
        let mut other = codex_body(2);
        other["input"][0]["content"][0]["text"] = json!("完全不同的开场");
        let b = conversation_key("codex", None, &other);
        assert_ne!(a, b);
    }

    #[test]
    fn client_session_and_prompt_cache_key_have_priority() {
        let body = json!({"prompt_cache_key": "pk-1", "model": "m", "input": []});
        assert_eq!(
            conversation_key("codex", Some("s-9"), &body),
            Some("sess:s-9".to_string())
        );
        assert_eq!(
            conversation_key("codex", None, &body),
            Some("pck:pk-1".to_string())
        );
    }

    #[test]
    fn within_turn_detects_tool_results() {
        let resp = json!({"input": [{"role":"user","content":"q"},{"type":"function_call_output","output":"x"}]});
        assert!(is_within_turn("codex", &resp));
        let resp_mid = json!({"input": [{"type":"function_call_output","output":"x"},{"role":"assistant","content":"y"}]});
        assert!(!is_within_turn("codex", &resp_mid));
        let chat =
            json!({"messages": [{"role":"user","content":"q"},{"role":"tool","content":"x"}]});
        assert!(is_within_turn("claude", &chat));
        let anthropic =
            json!({"messages": [{"role":"user","content":[{"type":"tool_result","content":"x"}]}]});
        assert!(is_within_turn("claude", &anthropic));
    }

    #[test]
    fn affinity_persisted_across_restart() {
        let dir = std::env::temp_dir().join(format!("affinity-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("affinity.json");
        {
            let store = AffinityStore::new(Some(path.clone()));
            store.record_success("sess:k1", "p-7");
            store.note_cache("sess:k1", 4096);
            store.flush();
        }
        let store2 = AffinityStore::new(Some(path.clone()));
        let rec = store2.get("sess:k1").unwrap();
        assert_eq!(rec.provider_id, "p-7");
        assert_eq!(rec.last_cache_tokens, 4096);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn takeover_record_persists_and_consumes() {
        let dir = std::env::temp_dir().join(format!("affinity-tk-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("affinity.json");
        {
            let store = AffinityStore::new(Some(path.clone()));
            store.record_takeover("sess:k1", "p-9");
            store.flush();
        }
        let store2 = AffinityStore::new(Some(path.clone()));
        let rec = store2.get("sess:k1").unwrap();
        assert_eq!(rec.provider_id, "p-9");
        assert!(rec.taken_over, "接管标记应随记录持久化");
        // 消费一次后标记清除
        store2.consume_takeover("sess:k1");
        assert!(!store2.get("sess:k1").unwrap().taken_over);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn takeover_false_for_old_files() {
        let dir = std::env::temp_dir().join(format!("affinity-old-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("affinity.json");
        // 磁盘键是 store 边界哈希（§7.3），先写再读同一个原始键
        let hashed = AffinityStore::hk("sess:k1");
        let now_epoch = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        std::fs::write(
            &path,
            format!(
                r#"{{"{hashed}":{{"provider_id":"p-1","last_at_epoch":{now_epoch},"last_cache_tokens":2048}}}}"#
            ),
        )
        .unwrap();
        let store = AffinityStore::new(Some(path.clone()));
        let rec = store.get("sess:k1").unwrap();
        assert!(!rec.taken_over, "旧格式文件默认 taken_over=false");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn corrupt_affinity_file_is_ignored() {
        let dir = std::env::temp_dir().join(format!("affinity-bad-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("affinity.json");
        std::fs::write(&path, "{{not json").unwrap();
        let store = AffinityStore::new(Some(path));
        assert_eq!(store.len(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// S1-2：容量淘汰必须踢最久未用（LRU）而不是最近使用——
    /// max_by_key 会把刚写入的那条踢掉。
    #[test]
    fn affinity_lru_evicts_least_recent() {
        let dir = std::env::temp_dir().join(format!("affinity-lru-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("affinity.json");
        let store = AffinityStore::new(Some(path));
        // victim 最先写入 = 最久未用
        store.record_success("sess:victim", "p-1");
        for i in 0..MAX_ENTRIES - 1 {
            store.record_success(&format!("sess:{i}"), "p-1");
        }
        // 复用一条旧记录刷新其 last_used——它必须保住
        store.record_success("sess:0", "p-1");
        assert_eq!(store.len(), MAX_ENTRIES);
        // 第 513 条触发淘汰
        store.record_success("sess:new", "p-1");
        assert_eq!(store.len(), MAX_ENTRIES);
        assert!(store.get("sess:victim").is_none(), "最久未用应被淘汰");
        assert!(store.get("sess:0").is_some(), "最近使用应保留");
        assert!(store.get("sess:new").is_some(), "新写入应保留");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
