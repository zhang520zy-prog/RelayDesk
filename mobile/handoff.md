# RelayDesk Mobile — Handoff

> 初稿日期：2025-12-18。**2026-12-18 更新：产品范围已定，任务已拆分下发，尚未写任何实现代码。**
> 接续工作先读 [dev-plan.md](dev-plan.md)（总览），再按角色读：开发 A → [dev-A-desktop.md](dev-A-desktop.md)，开发 B → [dev-B-mobile.md](dev-B-mobile.md)，两端衔接 → [api-contract.md](api-contract.md)。
> 本文保留作背景：第 1–5 节（方向、调研、现有资产、架构分层、安全红线）仍然有效；第 6、7 节已被 dev-plan.md 取代。

## 1. 这件事是什么

用户想在手机上远程关注并介入 PC 上正在运行的 AI 编程任务（Codex/Claude/Gemini 等）：临时出门后能看进度、收到通知、随时插话调整方向。现在的替代方案是远程桌面软件，体验很差。

**已拍板的产品方向**（用户明确认可）：

- 任务和文件留在 PC，手机只做**监控、审批、追问、切换模型/线路**的控制端
- 不做通用远程桌面，不做手机本机执行环境，不管 PC 其他远控需求
- 只做"AI 会话任务远程控制面"这一个功能

## 2. 已有调研结论（细节见同目录 `dsh-remote-products-research.md`）

- 同类产品（dsh-Go、ds-harness-remote、dsh-remote×3）验证了方向可行，但全部强绑 DeepSeek Harness 生态
- 它们的公共弱点 = 我们的机会：多 Agent 平权缺失、后台推送未解决、状态判断不完美、安装链路重、全功能透传不等于好移动产品
- RelayDesk 独有的牌：**代理层在模型流量路径上**（session 关联、线路/模型/错误/token/failover 可见），可以做到"任务卡住是因为上游 504 正在 failover"这种竞品给不出的状态解释
- 借鉴清单：安全连接学 liguobao（E2EE、fail-closed、最小权限、禁重放）、attention-first 信息架构学 Blank-not-black、交互细节参考 dsh-Go
- 许可证警告：dsh-Go 是 AGPL-3.0、mrRisega 是 PolyForm Noncommercial——**都不能抄代码**，liguobao 和 Blank-not-black 是 MIT 可参考
- 竞品仓库快照在 `/tmp/dsh-research/`（重启即丢，需要时重新克隆）

## 3. RelayDesk 现有资产（实现时要复用的）

| 资产 | 位置 | 能做什么 |
|---|---|---|
| 会话扫描 | `src-tauri/src/session_manager/mod.rs` | 扫描 Codex/Claude/Gemini 本地会话：标题、目录、活跃时间、恢复命令 |
| 消息加载 | 同上 `load_session_messages` | 读取会话消息内容 |
| 恢复命令 | `src-tauri/src/commands/session_manager.rs` `launch_session_terminal` | 目前只是打开本机终端跑 resume 命令，**不是进程控制** |
| 代理 session 提取 | `src-tauri/src/proxy/session.rs` | 从 Claude/Codex 请求体提取 session id |
| 请求日志 | `src-tauri/src/proxy/usage/logger.rs` | session id + 模型 + token + 延迟 + 流式状态 + 错误——**状态关联的关键数据源** |
| 代理监听 | `src-tauri/src/proxy/types.rs` | 默认 `127.0.0.1:15721`，这是正确的安全边界，不要直接改 `0.0.0.0` |

**关键缺口**：会话 `.jsonl` 文件是只读结果记录，不是控制通道。往文件里追加文字不会注入正在运行的 agent。真正的控制需要解决三件事：状态判断、输入注入、审批控制。

## 4. 已达成共识的架构分层

```
手机 / PWA / 未来 App
   ↓ 安全连接（配对 + token + 加密）
RelayDesk PC Host Agent
   ├─ 读本地会话文件
   ├─ 关联代理请求状态（session id ↔ 线路/模型/错误）
   ├─ 检测 CLI 进程状态
   ├─ 管理 RelayDesk 托管的任务（PTY/headless）
   └─ 调用 CLI 的非交互 resume 接口
```

能力分三层，**不要跳级**：

1. **远程观察**（最低风险，先做）：会话列表、最新消息、活跃状态推断（文件 mtime + 代理活跃请求 + 进程存活三类信号组合）、当前模型/线路/token/错误
2. **远程追问**（中）：用各 CLI 非交互接口注入新指令——`codex exec resume <id> "指令"`、`claude -p --resume <id> "指令"`、`gemini --resume <id>` + prompt。只承诺对"已完成/可恢复"会话有效
3. **RelayDesk 托管任务**（远期完整方案）：RelayDesk 用 PTY/headless 包装启动 agent 进程，才能做到实时输出、审批、中断、插话、通知、diff

产品规则（写 UI 文案时照此表述，避免过度承诺）：

- **任意本地会话**：可查看、可搜索、完成后可追问；运行状态是推断值
- **RelayDesk 托管会话**：状态准确、可远程追问/停止/审批/通知

## 5. 安全红线（开工前必须读）

- 绝不能把现有代理端口（15721）直接暴露给局域网/公网/手机——它是无鉴权的模型代理
- 移动远程功能是**独立的 Host Agent 服务**，有自己的端口、配对、token、设备撤销
- `launch_session_terminal` 现在基于"本地 renderer 可信"直接执行 command 字符串——做远程时**严禁**把任意命令执行暴露给手机端，只暴露高级语义操作（恢复某会话/发追问/批准某动作），命令由后端重建
- 网络优先级：Tailscale/私有网络 → LAN 便利模式 →（远期才考虑自建 relay）；不做裸公网暴露
- 会话内容含代码和凭据上下文，安全等级等同凭据管理
- mutation 操作（追问/审批/停止）必须有幂等 ID，断线结果不明时禁止自动重放（liguobao 用血的教训换来的规则）

## 6. 待用户决策的问题（已被 dev-plan.md 取代，仅留档）

1. **MVP 范围**：第一版只做"观察+通知"，把追问/审批放到第二版？还是一步到位做追问？（决定架构复杂度差一个数量级）
2. **客户端形态**：响应式 Web/PWA（快、免审核）还是直接做原生 App（推送能力强但慢）？建议先 PWA 验证需求
3. **通知怎么解决**：手机端 WebSocket 在后台不可靠（所有竞品的未解决问题）。选项：a) 接受"打开才刷新"；b) 微信/Telegram bot 中转通知（mrRisega 验证了微信路径）；c) 远期 APNs/FCM
4. **网络模式首发**：只做 LAN+Tailscale（简单安全）还是就要公网 relay（复杂但刚需）？
5. **是否需要新的应用内开关分区**：远程 Host 服务应该是独立开关，默认关

## 7. 如果用户批准开工，建议的第一步（已被 dev-plan.md 取代，仅留档）

1. Host Agent 骨架：Tauri 内新增独立 HTTP/WS 服务（独立端口、独立鉴权、默认关）
2. 设备配对：二维码（含一次性配对码 + 指纹），token 落盘加密，设备列表可撤销
3. 只读 API：`GET /sessions`（复用 session_manager 扫描结果 + 代理日志关联状态）
4. 手机端 PWA 最小页面：会话列表 + 状态徽标 + 最新消息预览
5. 验证：LAN 内手机扫码 → 看到与桌面一致的会话状态

后续里程碑再引入：追问 API（CLI resume）→ 审批 → 托管任务 PTY。

## 8. 已拍板的范围追加（2026-12-18）

- **优先实现走 RelayDesk 代理的会话控制**：会话关联、状态解释（线路/模型/错误/token/failover）、追问等能力先围绕"流量经过 RD 代理的会话"做完整闭环。
- **Gemini CLI 属于"走 RD 代理的会话"**：虽然不在桌面端发起，但流量经 RD 代理、会话仍在 RD 管理范围内，属于首期。
  - 现状缺口：`src-tauri/src/proxy/session.rs` 的 `extract_session_id` 只处理 claude / codex / openai / grokbuild，Gemini 请求会落到兜底生成随机 ID，无法与本地 Gemini 会话文件关联——首期需要补 Gemini 的 session 提取与对齐验证。
- **未走 RD 代理的本地会话（如 Devin 等本地 agent 任务）**列为后期实现：本地扫描/查看可以顺带保留，但控制类功能（追问、审批、停止等）不在首期范围。
- **首轮平台**：iOS 手机端 + macOS 桌面端；两端由两位开发分别负责（开发 A 桌面端、开发 B 手机端），任务由我下发并审核。
- **会话级切换模型/思考深度纳入首轮**：通过代理层对单个会话的后续请求做覆盖实现，运行中的会话也能切；手动指定线路不在首轮。
- **手机端外观默认跟随系统**，用户可手动设定，不默认深色。
- 备注：代理在流量路径上只解决"信息"（session↔线路/模型/错误），不提供控制通道；控制仍然来自两条路——空闲会话的非交互 resume、或 RelayDesk 托管的 PTY/headless 进程。"走 RD 代理的会话控制"落地时按这两条实现。

## 9. 相关历史决策（背景，不必重读）

- 桌面端接管官方 Codex/Claude 手机 App 的路径已被否掉：iOS/Android 沙盒不允许改其他 App 配置；Claude 官方明确禁用 gateway+mobile 组合；Codex mobile 新建任务会忽略自定义 provider（openai/codex#45467、#33054）
- 所以手机端只能是 RelayDesk 自己的控制面，不存在"借力官方 App"的捷径
