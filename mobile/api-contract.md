# RelayDesk Mobile — 接口契约（开发 A ↔ 开发 B）

> 版本：**v0 草案**（2026-12-18）。先验验证（M0）结束后由我冻结为 v1，冻结后才进入正式开发。
> 这是开发 A 和开发 B 之间**唯一**的衔接面：A 按它实现服务端，B 按它做客户端和 mock。两边互不读对方代码、互不改对方目录。
> 契约归我维护。任何一方要改字段/语义，先提给我，我确认后同时通知两边，不允许私下对齐。

标注说明：`[待 A-S1]` 这类标记表示该处取值要等对应先验验证的结论，冻结时填实。

---

## 1. 总体约定

| 项 | 约定 |
|---|---|
| 访问入口 | `https://<主机名>.<tailnet>.ts.net/`（Tailscale Serve → Host 的 `127.0.0.1:<端口>`）。同一个源同时提供 PWA 静态资源（`/`）和 API（`/api/v1/`） |
| 协议版本 | 路径带 `/api/v1`；`GET /api/v1/meta`（无需鉴权）返回 `{ protocolVersion, minClientVersion, hostName }`，客户端版本过低时提示刷新 |
| 数据格式 | JSON，字段 camelCase，时间为毫秒时间戳 |
| 会话标识 | `sid`：Host 签发的**不透明字符串**。客户端不解析、不拼接；API 不接受任何文件路径参数 |
| 文案 | 服务端只返回**代码 + 参数**（如状态原因），本地化文案由客户端负责 |
| 写操作 | 必须带请求头 `Idempotency-Key`（客户端生成的 UUID）。同一个 key 重复提交，服务端返回第一次的结果，不重复执行 |
| 断线 | 写操作结果不明时，客户端用同一个 key 重试或查询任务状态，**不得**换 key 重发 |
| 限流 | 超限返回 429 + `Retry-After` |

### 鉴权

- 配对成功后设备持有一个设备凭据，之后每个请求都带。
- 凭据的携带方式 `[待 B-S1]`：首选 HttpOnly + Secure + SameSite=Strict 的 Cookie（页面脚本读不到，降低会话内容渲染被注入时的损失），并要求写操作带自定义请求头 `X-RD-Client: 1` 防跨站。若 B-S1 证明 iOS 主屏 PWA 无法沿用 Safari 里配对得到的 Cookie，则改用下文 2.1 的"主屏内完成配对"流程，凭据方式不变。
- 未配对、已撤销、凭据过期一律 401，响应体的 `error.code` 区分原因。服务端 fail-closed：任何鉴权异常都拒绝。

### 统一错误结构

```json
{ "error": { "code": "session_busy", "message": "给开发者看的英文说明", "retryable": false, "params": {} } }
```

| HTTP | code | 含义 |
|---|---|---|
| 401 | `unauthorized` / `device_revoked` / `pairing_expired` | 未配对 / 设备已被撤销 / 配对码过期或已用 |
| 404 | `not_found` | 会话或任务不存在 |
| 409 | `session_busy` | 会话正在运行或文件被进程持有，不能追问 |
| 409 | `option_unavailable` | 选的模型/深度不在候选内或当前不可用 |
| 422 | `validation_failed` | 参数不合法 |
| 426 | `client_too_old` | 客户端协议版本过低 |
| 429 | `rate_limited` | 限流 |
| 503 | `host_feature_disabled` | 桌面端关闭了远程控制 |

---

## 2. 接口清单

### 2.1 配对与设备

配对由桌面端发起：桌面端显示二维码，内容是 `https://<入口>/pair#code=<一次性配对码>`，同时显示 6 位核对码和主机指纹。

| 方法 | 路径 | 说明 |
|---|---|---|
| POST | `/api/v1/pair/claim` | 请求 `{ pairingCode, deviceName }` → 响应 `{ deviceId, hostId, hostName, hostFingerprint, verifyCode }` 并下发设备凭据。配对码一次有效、短时效 |
| GET | `/api/v1/me` | 当前设备与主机信息：`{ deviceId, deviceName, hostId, hostName, pairedAt, capabilities }` |
| DELETE | `/api/v1/me` | 本设备解除配对 |

`capabilities` 是功能开关（如 `followup`、`modelOverride`、`push`），客户端据此显示或隐藏入口。

iOS 主屏 PWA 与 Safari 的存储是否互通 `[待 B-S1]`。若不互通，流程改为：Safari 配对页只做"确认主机 + 引导添加到主屏幕"，真正的 `pair/claim` 在主屏 PWA 首次打开时发起（配对码通过带参数的 `start_url` 传入，或由用户手输 6 位码）。冻结 v1 时二选一写死。

### 2.2 会话（只读）

| 方法 | 路径 | 说明 |
|---|---|---|
| GET | `/api/v1/sessions?cursor=&limit=` | 会话摘要列表，按 attention 再按最近活跃排序 |
| GET | `/api/v1/sessions/{sid}` | 单个会话的摘要 + 状态说明 |
| GET | `/api/v1/sessions/{sid}/messages?before=&limit=` | 消息分页，从最新往前翻 |
| GET | `/api/v1/events?since=<游标>` | 事件流（SSE）。断线后带上最后收到的游标重连，服务端补发 |

**SessionSummary**

```json
{
  "sid": "不透明字符串",
  "agent": "claude | codex | gemini",
  "title": "修复登录超时",
  "projectDir": "/Users/x/work/app",
  "lastActiveAt": 1766000000000,
  "proxyLinked": true,
  "status": {
    "state": "running | idle | error | unknown",
    "confidence": "high | low",
    "reason": { "code": "failover_in_progress", "params": { "from": "线路A", "to": "线路B", "httpStatus": 504 } }
  },
  "attention": "none | error | followup_done",
  "model": { "requested": "CLI 请求的模型名", "effective": "实发模型名", "effort": "high", "overridden": true },
  "route": { "name": "线路B" },
  "usage": { "totalTokens": 12400 },
  "actions": {
    "followup": { "enabled": false, "reason": "session_busy" },
    "resumeOnHost": { "enabled": true },
    "modelOverride": { "enabled": true }
  }
}
```

- `actions` 由服务端判定每个动作当前能不能做以及不能做的原因代码（如 `session_busy`、`not_proxy_linked`、`feature_disabled`）。客户端**只按这个字段**决定按钮可用与否和提示文案，不自己推断。首轮 `proxyLinked=false` 的会话只可查看，三个动作都返回 `not_proxy_linked`。

- `proxyLinked=false` 时 `model` / `route` / `usage` 可为 null，客户端显示"无代理数据"。
- `status.reason.code` 取值 `[待 A-S1 / A 的状态推断设计]`，草案：`streaming`、`upstream_error`、`failover_in_progress`、`process_alive_no_traffic`、`idle`、`no_signal`。`confidence=low` 表示推断。
- `model.requested` 与 `model.effective` 不同是正常情况（见 2.5），客户端以 `effective` 为准。

**Message**

```json
{ "id": "m_123", "role": "user | assistant | tool", "kind": "text | tool_call | tool_result", "content": "原始文本（Markdown）", "ts": 1766000000000, "toolSummary": "bash: pnpm test" }
```

`content` 是**不可信内容**，客户端渲染前必须净化。

**事件（SSE）**：`{ cursor, type, sid, data }`，`type` 取值：`session_updated`（摘要变化，`data` 为新的 SessionSummary）、`messages_appended`、`job_updated`、`override_changed`、`host_state`（如远程控制被关闭）。

### 2.3 追问（异步任务）

| 方法 | 路径 | 说明 |
|---|---|---|
| POST | `/api/v1/sessions/{sid}/followups` | 请求 `{ prompt, permission: "readonly" \| "edit" }` → `202 { jobId }`。会话不空闲返回 409 `session_busy` |
| GET | `/api/v1/jobs/{jobId}` | `{ jobId, sid, state: "queued \| running \| succeeded \| failed", error?, startedAt, finishedAt }` |

- 追问的输出不通过任务接口返回，而是作为新消息出现在该会话的消息流里。
- `permission` 两档的确切含义 `[待 A-S2]`，由 A 映射到各 CLI 的权限参数；客户端只展示这两档。

### 2.4 在 PC 恢复

| 方法 | 路径 | 说明 |
|---|---|---|
| POST | `/api/v1/sessions/{sid}/resume-on-host` | 在主机上打开终端恢复该会话 → `{ ok: true }`。恢复命令由服务端根据 `sid` 重建，请求体不带任何命令 |

### 2.5 模型 / 思考深度（会话级覆盖）

| 方法 | 路径 | 说明 |
|---|---|---|
| GET | `/api/v1/sessions/{sid}/model-options` | 当前值 + 候选项 |
| PUT | `/api/v1/sessions/{sid}/override` | 请求 `{ model?, effort?, scope: "next_turn" \| "session" }` → 返回更新后的 `current` |
| DELETE | `/api/v1/sessions/{sid}/override` | 恢复默认 |

**model-options 响应**

```json
{
  "current": { "requested": "…", "effective": "…", "effort": "high", "overridden": true, "scope": "session", "routeName": "线路B" },
  "applyTiming": "next_turn",
  "models": [
    { "id": "模型A", "label": "模型A", "available": true, "efforts": ["low", "medium", "high"], "contextWarning": false },
    { "id": "模型C", "label": "模型C", "available": false, "unavailableReason": { "code": "route_cannot_serve" }, "efforts": [] }
  ]
}
```

- 候选项完全由服务端给出；客户端不允许自由输入模型名。
- `efforts` 为空表示该模型不支持调节深度，客户端禁用深度控件。
- `applyTiming` 取值 `[待 A-S3]`：`next_turn`（下一轮起生效）或 `next_request`（下一条请求起生效）。
- 覆盖的模型因 failover 被回退时，SessionSummary 的 `status.reason.code` 为 `override_fallback`，`params` 带实际使用的模型。

### 2.6 推送

| 方法 | 路径 | 说明 |
|---|---|---|
| GET | `/api/v1/push/vapid-key` | `{ publicKey }` |
| PUT | `/api/v1/push/subscription` | 请求 `{ subscription, events: ["error", "followup_done", "task_done"] }` |
| DELETE | `/api/v1/push/subscription` | 取消订阅 |

**推送载荷**（不含会话正文）

```json
{ "type": "error | followup_done | task_done", "sid": "…", "title": "会话标题", "ts": 1766000000000 }
```

客户端点击通知后打开 `/s/<sid>`。

---

## 3. 静态资源与安全响应头

- B 的构建产物是一个纯静态目录，由 A 的 Host 在 `/` 下托管；不得依赖任何外部 CDN 或第三方域名。
- 前端路由约定：`/`（列表）、`/s/<sid>`（详情）、`/pair`（配对）、`/settings`（设置）。Host 对未知路径回退到 `index.html`。
- 安全响应头由 A 下发，B 的产物必须能在下面的策略里运行（不得使用内联脚本、`eval`）：
  `Content-Security-Policy: default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; connect-src 'self'; frame-ancestors 'none'`
- API 响应一律 `Cache-Control: no-store`；Service Worker 只缓存静态资源，不缓存任何 `/api/` 响应。

---

## 4. 共用样例数据

- 目录 `mobile/contract/fixtures/`：每个接口一份 JSON 样例（正常、空、出错各一）。
- B 的 mock 直接读这些样例；A 的接口测试要能产出与样例同结构的响应。
- 样例由我随契约一起维护，里面不得出现真实会话内容或凭据。
