# 契约样例数据（草案）

> 状态：**草案，未经冻结**。契约 v1 冻结时由契约维护者审核/替换。
> 这批样例由开发 B 按 api-contract.md v0 草案编写，仅用于 mock 开发，不包含真实会话内容或凭据。
> 所有故事内容均为虚构示例。

## 文件清单

| 文件 | 对应接口 | 场景 |
|---|---|---|
| `meta.json` | GET /meta | 正常 |
| `pair-claim.json` | POST /pair/claim | 正常 |
| `me.json` | GET /me | 正常 |
| `sessions.normal.json` | GET /sessions | 正常（覆盖：需注意、运行中、推断、空闲、未走代理、已完成） |
| `sessions.empty.json` | GET /sessions | 空 |
| `messages.s-login-fix.json` | GET /sessions/s-login-fix/messages | 正常（含 Markdown/代码块/工具调用） |
| `messages.s-payment-refactor.json` | GET /sessions/s-payment-refactor/messages | 正常 |
| `model-options.normal.json` | GET /sessions/*/model-options | 正常（含不可用候选项） |
| `job.running.json` / `job.succeeded.json` / `job.failed.json` | GET /jobs/* | 三种状态 |
| `push-key.json` | GET /push/vapid-key | 正常（占位公钥，非真实密钥） |
