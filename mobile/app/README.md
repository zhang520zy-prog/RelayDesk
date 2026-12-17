# RelayDesk Mobile（手机端 PWA）

iOS 手机控制端：看会话、追问、在 PC 恢复、切模型/深度、收通知。
形态是 PWA（添加到主屏幕），构建产物是纯静态目录，由桌面端 Host 托管。
契约：`../api-contract.md`（v0 草案，待冻结）。

## 开发

```bash
npm install

npm run dev        # mock 模式：无需桌面端，内置契约 fixtures 假数据
npm run dev:live   # 连真实桌面端（同源部署或自行配代理时使用）
npm test           # vitest：净化 + 逻辑 + RTL 集成（39 项）
npm run build      # 生产构建（tsc + vite）→ dist/，不含 mock
npm run build:mock # 带 mock 的构建（演示/验收用）
```

## mock 与场景

mock 模式默认开启（`.env.mock`）。接口数据来自 `../contract/fixtures/`（契约样例，草案）。
在「设置 → Mock 场景」可切换：

| 场景 | 效果 |
|---|---|
| normal | 默认数据（含错误/运行中/推断/未走代理各态） |
| empty | 空会话列表 |
| offline | 全部请求网络失败、事件流断开 |
| revoked | 401 device_revoked |
| feature_disabled | 503 host_feature_disabled |
| client_too_old | 426 |
| rate_limited | 429 |

错误码自然触发路径：空追问 → 422；对运行中会话追问 → 409 session_busy；
选不可用模型 → 409 option_unavailable；未知 sid → 404；错误配对码（000000）→ 401 pairing_expired。

**mock 只存在于 mock 模式**：生产构建里 `VITE_MOCK=false` 是编译期常量，
mock 模块与 fixtures 被 tree-shake 消除（已在构建产物中 grep 验证无泄漏）。

## 架构速览

```
src/
  lib/
    api/       types.ts(契约类型) transport.ts(接口抽象) http.ts(真实传输)
               mock.ts(假数据) errors.ts(统一错误) index.ts(编译期二选一)
    data.ts    会话列表/详情 store（内存，永不持久化）
    events.ts  SSE 管理：游标重连、退避、回前台补齐
    connection.ts  在线/离线/致命状态
    settings.ts    唯一允许落盘的数据：外观/语言/通知偏好
    markdown.ts    不可信内容双层净化（marked 转义 raw HTML + DOMPurify 白名单）
    push.ts        网页推送订阅链路
  pages/       列表 / 详情 / 配对 / 设置 / 致命错误页
  components/  Sheet(底部弹层) Markdown MessageList FollowupSheet OverrideSheet ...
```

关键决策：

- **actions 可用性完全由服务端判定**，客户端只读 `actions.*` 显示按钮状态和原因文案
- **写操作幂等**：sheet 打开时生成一次 Idempotency-Key，传输层对不确定结果用同键重试（最多 2 次），绝不换键重发
- **SSE 游标**：断线后带最后游标重连；EventSource 自带重连无法更新游标参数，所以错误时主动关闭重建
- **滚动语义**：用户在底部才粘底，看历史时新消息只出 pill；向上分页保持锚点
- **认证靠 HttpOnly Cookie**（契约 2.1 首选方案），页面脚本不接触凭据；
  写操作带 `X-RD-Client: 1` 防跨站

## 内容安全策略兼容

产物在以下 CSP 下运行（契约第 3 节），已验证：
`default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; connect-src 'self'`
——无内联脚本、无 eval、无任何外部域名请求（唯一外部字符串是字体 OFL 许可证文本里的注释 URL，不产生请求）。

## 持久化边界（硬规则）

- 允许：localStorage 仅存 `rdm.prefs.v1`（外观/语言/通知偏好）
- 禁止：会话内容、接口响应进任何持久存储；Service Worker 只缓存静态资源，`/api/` 网络直连不缓存
- mock 场景选择用 sessionStorage（开发专用，不持久）
