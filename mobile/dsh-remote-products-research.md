# DSH-Go / DSH-Remote 竞品调研：手机远程控制 AI 会话

> 调研日期：2025-12-18。调研方式：克隆仓库阅读 README/文档/TODO，未做代码级审计。
> 本文件回答的问题：现有"手机远程控制 AI 编程任务"产品是怎么做的，有什么不足，RelayDesk 应该借鉴什么、避开什么。

## 0. 命名歧义先行澄清

`dsh-remote` 这个名字下有多个互不相关的项目：

| 仓库 | 是什么 | 与本课题相关度 |
|---|---|---|
| [ccch1mneyyy/dsh-go](https://github.com/ccch1mneyyy/dsh-go) | DSH 移动客户端（Flutter）：手机本机跑引擎 + 远程控制电脑 | 高 |
| [liguobao/ds-harness-remote](https://github.com/liguobao/ds-harness-remote) | DSH 远程访问协议 + Host 插件 + 多端客户端体系（dsh-Go 远程能力的底层） | 最高 |
| [mrRisega/dsh-remote](https://github.com/mrRisega/dsh-remote) | 反代透传 `dsh web` 到手机 PWA，"100% 全功能接管" | 高（反面教材价值大） |
| [Blank-not-black/dsh-Remote](https://github.com/Blank-not-black/dsh-Remote) | 移动控制台：会话/审批/文件/主机状态/插件/用量，LAN/Tailscale/云中转 | 高 |
| [JochenYang/dsh-remote](https://github.com/JochenYang/dsh-remote) | 简洁自托管 relay + 插件隧道，POC 性质 | 中 |
| [flymysql/dsh-remote](https://github.com/flymysql/dsh-remote) | SSH 远程工作区（远程文件/终端/Git/端口隧道），**不是手机遥控会话** | 低，勿混淆 |

调研快照保存在 `/tmp/dsh-research/`（临时目录，重启会丢）。

## 1. 两种产品路线

### 路线 A：结构化 Agent 客户端

代表：dsh-Go、liguobao/ds-harness-remote、Blank-not-black/dsh-Remote

手机端理解 Agent 的会话结构，而不是显示屏幕画面：

- 会话列表、实时消息、工具调用
- 审批卡片、用户提问、排队消息
- 模型/推理强度切换
- 中断、插话、继续任务
- 主机状态、用量/成本

### 路线 B：完整反向代理 / Web 流量远控

代表：mrRisega/dsh-remote、JochenYang/dsh-remote

```
手机浏览器 → 中继/relay → 电脑端 bridge/plugin → 本机 dsh web (127.0.0.1:3080)
```

HTTP/WebSocket 全量透传。优点：快、功能完整、桌面手机一致。缺点：本质还是远程打开桌面应用，只是不传视频而传 Web 流量。

## 2. 各项目产品逻辑与优缺点

### 2.1 liguobao/ds-harness-remote（安全架构最佳，最值得精读）

**产品逻辑**：Host 插件 + 多端 Client。Host（电脑）出站连接 Server，无公网监听端口；连接路径 `LAN → P2P → TURN → Relay` 依次协商；业务流量全部走 `Noise_IK_25519_ChaChaPoly_SHA256` 端到端加密，Server 只转发密文，只能看到路由元数据。多 Agent 通过 ACP 适配（Codex/Cursor/Claude/Kimi/Copilot/OpenCode 等），DSH 是一等公民。

**做得好**：

- 安全边界定义极其认真（AGENTS.md 里有完整不变量）：零明文、fail-closed、禁重放 mutation/审批/终端输入、审批限单次允许/拒绝（禁 allow-always）、禁通用 fs 写、禁远程桌面 RPC、远程文件预览只读、插件禁公网监听
- 设备身份指纹核对、设备可撤销、凭据按 origin+角色隔离
- 不开放通用远程控制，权限与审批留在 Host
- MIT 协议

**不足（其自身 TODO 承认的）**：

- Android 后台/息屏/Doze/OEM 省电下链路存活未解决（小米系会冻结进程、销毁 TCP）
- iOS 还在 TestFlight 内测
- 网络切换/休眠唤醒/高延迟/重连恢复矩阵未完成
- 长历史流量/内存问题、多 Client 并行观察未完成
- 身份私钥/refresh token 还没接入系统 Keychain
- Noise 协议未经独立安全审计
- Attention Inbox 的 0-client 后台观察只覆盖部分路径（CodeX/ACP/session control）
- 自部署 Server 功能弱于官方托管版（无完整 Remote Web 体验）

### 2.2 ccch1mneyyy/dsh-Go（移动交互最完整，但大而全）

**产品逻辑**：Flutter App，两种模式——手机本机跑补丁版 DSH 引擎（Android PRoot/iOS NodeMobile/鸿蒙 Node），或远程连接电脑（SSH 隧道 / ds-harness-remote 协议）。

**做得好**：

- 交互细节成熟：中途插话、排队消息立即发送、工具审批、图片/语音输入
- 会话备份/恢复（手机加密保存备份，可跨主机迁移）
- 主机切换、重启后恢复横幅（断点续做）
- "精简历史"减少传输量
- 已登录设备管理、远程退出
- SSH 托管模式有明确的危险操作边界（不自动杀不一致实例、重启需确认）

**不足**：

- 本机引擎方向验证了我们的判断是错的反例：约 1GB 存储、后台保活复杂、三端差异巨大、发热耗电——**这条路不应抄**
- 功能膨胀严重：桌宠、Live2D、酒馆、手机操控、分享卡、语音通话——核心路径被稀释
- iOS 自签安装门槛高
- AGPL-3.0 协议——**代码不能直接抄进 MIT 的 RelayDesk**
- 强绑 DSH 生态

### 2.3 mrRisega/dsh-remote（反代透传路线，反面教材价值大）

**产品逻辑**：bridge 出站连 relay-router，手机 PWA 全量透传 `dsh web` 的 HTTP/WS。宣称 E2EE（账号密码派生密钥）。两条商业线：开源自建版 + 官方 SaaS（手机号登录、免费档限速限量、PRO ¥20/月起）。微信机器人通知，回数字审批。

**做得好**：

- 一条命令安装 + 开机自启 + 崩溃自愈，安装摩擦最低
- 微信审批通道是很聪明的符合中国用户习惯的设计
- 局域网直连免账号

**不足**：

- "100% 全功能接管" = 把桌面所有复杂性塞进手机，手机端没有面向场景的取舍；移动端真正需要的是"哪个任务要我处理"，不是完整桌面 UI
- 安全暴露面最大：凭据、设置、特权操作、终端全部远程可达；E2EE 用账号密码派生密钥的强度存疑（未审计），SaaS 模式 relay 可见路由元数据
- 商业闭源 SaaS + PolyForm Noncommercial 协议，**不可借鉴代码**
- 上游 UI 耦合：dsh web 前端一改版适配就可能坏

### 2.4 Blank-not-black/dsh-Remote（信息架构最值得借鉴）

**产品逻辑**：单文件网关 + DSH 插件 + 零构建 WebUI + Android/HarmonyOS 客户端，LAN/Tailscale 优先，可选云中转（订阅制）。

**做得好**：

- 移动导航极简：**Sessions / Files / More** 三个入口
- 会话首页突出 **items needing attention**（待审批、待回答问题）——最符合移动场景的设计
- 弱网恢复认真：独立长轮询、可恢复 SSE、WS 退避、gzip/ETag、有界崩溃恢复
- 明确警告：配对二维码含凭据，勿直接暴露网关到公网
- MIT 协议

**不足**：

- 仍 DSH-only
- 网关默认绑 `0.0.0.0:8787`（方便但危险）
- Android 权限与设备行为仍需真机验证，鸿蒙未签名
- Windows 自启动是实验性

### 2.5 JochenYang/dsh-remote

简洁的 POC：relay-server + 插件隧道 + 6 位配对码挑战响应。安全模型坦诚（HOST_TOKEN 是唯一信任边界，落盘只存摘要）。移动适配方式聪明：只锚定上游明示的合同（CSS 变量、语义属性），不碰 hash 类名。但功能单薄，自部署门槛高，适合验证概念不适合参考产品形态。

## 3. 跨产品的共同不足（= RelayDesk 的机会）

### 3.1 全部强绑单一 Agent 生态

即使 liguobao 支持多 Agent，也是"DSH Host 为中心，其他 Agent 通过 ACP 适配进来"——其他工具是二等公民，能力参差（有的不支持图片、有的审批不完整、有的模型目录缺失）。**没有一个是多 Agent 平权的。**

### 3.2 后台存活与推送是未解决的公共难题

liguobao TODO 自认：Android 息屏/Doze/OEM 冻结、iOS 真机回归、网络切换恢复都是开放问题。这意味着"任务完成/需要审批"的可靠通知在移动端没有现成答案。WebSocket 长连接在手机上不可靠，最终可能还是要走系统推送（APNs/FCM/厂商通道）或者接受"打开 App 才刷新"的体验降级。

### 3.3 "正在运行的任务"状态判断都不完美

liguobao 的 Attention Inbox 只能覆盖部分路径；瞬时审批事件在 0-client 后台会漏。即使深度接入 DSH 尚且如此，跨工具统一状态判断更难。这印证了我们分层设计的必要性：托管任务状态准确，外部会话只能推断。

### 3.4 安装配置链路对新手偏重

装 DSH → 装插件 → 登录账号/配 relay → 手机装 App → 配对 → 处理自启保活。重度用户可接受，RelayDesk 目标用户（新手向）嫌烦。

### 3.5 全功能透传 ≠ 好的移动产品

mrRisega 路线证明：把桌面一切塞进手机，用户面对的是臃肿的界面和过大的安全暴露面。手机端要的是场景化取舍。

## 4. 对比总表

| 维度 | liguobao | dsh-Go | mrRisega | Blank-not-black | RelayDesk 应取 |
|---|---|---|---|---|---|
| 本质 | Host/Client + E2EE 协议 | 移动原生客户端 | Web 反代透传 | 移动控制台+网关 | 结构化控制台 |
| 安全模型 | 最佳（Noise E2EE、fail-closed、最小权限） | 依赖底层 | 最弱（全功能暴露） | 中（警告到位但默认 0.0.0.0） | 学 liguobao |
| 移动信息架构 | 桌面投影为主 | 原生但臃肿 | 桌面照搬 | 最佳（attention-first） | 学 Blank |
| 多 Agent | ACP 适配，DSH 中心 | DSH-only | DSH-only | DSH-only | **平权多 Agent（独有）** |
| 安装摩擦 | 中 | 高 | 最低 | 中 | 目标更低 |
| 许可证 | MIT | AGPL-3.0 ⚠️ | PolyForm NC ⚠️ | MIT | — |
| 通知 | 未解决 | 未解决 | 微信机器人（聪明） | 未解决 | 开放问题 |

## 5. RelayDesk 的差异化定位

这些产品里没有的、RelayDesk 独有的牌：

1. **RelayDesk 在模型流量路径上**。代理层能看到 session 归属、当前线路/模型、TTFT、流式中断、上游错误、token 消耗、failover 事件。手机端可以回答 DSH 系产品回答不了的问题："任务卡住是因为上游 504 正在 failover" / "这轮对话花了多少钱"。
2. **多 Agent 平权**。Codex/Claude/Gemini 本地会话扫描已经实现，不依附任何单一 Agent 生态。
3. **路由控制是原生能力**。手机端可以不只是看客：切线路、看额度、看 key 健康——这是中转控制塔的自然延伸。

## 6. 结论

不要复制 dsh-Go 的大而全移动 Agent，不要复制 mrRisega 的全量 Web 反代。RelayDesk 的定位：

> **多 Agent、模型路由感知的移动任务控制塔。**

- 安全与连接模型 → 学 liguobao
- 移动端 attention-first 信息架构 → 学 Blank-not-black
- 插话/排队/备份交互细节 → 参考 dsh-Go
- 微信/通知通道思路 → 参考 mrRisega（但我们要先解决推送可靠性）
- 避免全功能透传、避免手机本机执行环境、避免通用远程桌面/文件/终端
