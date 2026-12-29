# RelayDesk 长任务进度

## 2026-11-02 17:40 — 重复踢出登录的真根因 + 修复
- 目标：修好"vault 新凭据下次重启仍要重登"
- 已确认事实：
  - 站点 = QuantumNous/new-api，`POST /api/user/auth/refresh` 存在（curl 空 cookie → 401 非 404）；新鉴权模型 15min JWT + 轮换 Refresh Cookie，旧代重放撤销会话
  - beta 日志（~/.relaydesk-beta/logs/relaydesk.log）：11-02 01:22:39 密码登录成功（403 降级=login_session 完成），17:09:38 恢复 401 被拒
  - bug：`activate_access_token`（service.rs ~444）refresh 成功后 gen2 cookie 只在内存变量；user_self_full 等后续步骤失败则丢失 → 下次重放 gen1 → 服务端撤销会话
- 修复：refresh 成功立即 upsert 回写 vault（克隆 saved 覆盖新凭据）+ INFO 日志区分 refresh 成败/回落路径
- 验证：`restore_persists_rotated_cookie_before_later_steps_can_fail`（refresh OK + user_self 500 → vault 持 rotated cookie）+ relay::service 33/33 通过
- 边界：groups()/pricing() 等非 user_self 调用仍不回收 Set-Cookie（new-api 只在 refresh 时轮换 refresh cookie，接受）
- 待办：用户下次重启验证不再要密码；若仍 401 看新加的 INFO 行判断 refresh 走到哪步

## 2026-11-02 17:45 — 供应商多 key（magpie 式）开发中 [进行中]
- 目标：模型中心"添加供应商"支持一卡多 key → 每 key 物化路由线路自动轮换
- 决策：入口=模型中心 AddProviderDialog（用户指定）；实现=复用分组/账号线路的物化模式，key 池→N 条子线路进队列，白拿熔断/沉底/计数/策略/亲和
- 已落地（未提交）：
  - `UniversalProvider.api_keys`（serde apiKeys，附加 key；api_key=首 key 保兼容）+ `all_keys()` 去重
  - `sync_universal_to_app`：多 key 时主线路 id 不变、附加 `…-k2/-k3`，名 `name · keyN·尾4`；key 收缩清 stale -kN；故障转移开时入队尾
  - `delete_universal` 前缀级联删 -kN
  - `key_tail` 尾 4 掩码
- 待办：前端 relay.ts apiKeys + 弹窗多行 key textarea + 行内 key 数徽标；后端测试（物化/幂等/收缩）；全量验证提交
- 登录页拥挤已修（链接单行居中，polish.css）

## 2026-11-03 15:15 — 多key完成（逐条管理式）+ 圆角图标 + refresh死亡裁决
- refresh 死因（日志实证，非推断）：11-02 17:25/17:30 refresh 成功写 vault；11-03 14:56 refresh 端点本身 401 → 服务端 session 被站方杀掉（存活 <21h）。客户端链路已修对；剩 `groups()`/`pricing()` 等端点 Set-Cookie 未回写属残留洞；定制 new-api 的耐久路径=访问令牌 PAT 登录。用户确认期间登录过 web 端 → refresh 死亡=并发登录互踢（站点 session 模型），客户端无 bug。耐久路径=访问令牌登录（PAT 不绑 session）
- 多 key 落地（用户否决 textarea 方案→改 magpie 逐条管理）：主 key 单行 + 附加 key 列表（每条独立掩码/显隐/删除，整批粘贴自动拆分去重）；`sync_universal_to_app` 主线路 id 不变、附加 `-kN`，名 `name · keyN·尾4`；收缩清 stale、删除级联、故障转移开入队尾
- 图标：icon-source.png 圆角化（半径 229/1024 ≈ macOS squircle）→ `tauri icon` 全量重生成（icns/ico/png 全平台）；iOS 用方形备份重生成并剥 alpha（App Store 禁透明）；备份保留 icon-source-square.bak.png
- 验证：Rust 3003/3003（+universal 物化/收缩/入队/级联 15/15）、vitest 225、tsc、prettier、fmt 干净
- "凭证消失"裁决：DB/settings 数据在（claude-test、opus5.5-Kiro），非删除——是凭据页在 session 失效时取不到站点 API key 列表，同源问题

## 2026-11-03 16:20 — 丢 key 真实根因订正（a802bb30 的去重解释是猜的，错的）
- 真实根因（测试复现证实）：「添加 key」输入框里未点添加的内容不在 keys 池，直接保存即丢——`saved[0].apiKeys` 缺第三把。修复=保存时 flush `newKey` 进池去重
- 掩码不一致：新增输入框 type=password（全点）与已存行 head…tail 两种风格 → 统一为"输入框明文可核对、已存条目统一 head…tail + 逐条显隐"
- 编辑入口已落地（同弹窗回填、同 id upsert+sync、不拉模型时保留 modelList）
- 流程教训：改动验收必须"红→绿"实证——先写复现 bug 的失败测试再修，别拿编译绿当完成
- 验证：tests/integration/CustomProviders.test.tsx 2/2（保存兜底+编辑回填替换）、全量 227/227、tsc、prettier
- 提交：805526f8

## 2026-11-02 早前 — 本日已提交
- d3c6ebf3 codex 账号线路 + smart 额度策略（2999 Rust/225 vitest）
- fa746b0b 恢复被拒→密码表单自动展开+预填
- ed1f9bfa 分组 apply 置顶入队+分组徽标
- 20c730d2 new-api refresh 协议（旧代重放撤销语义）

## 2026-11-03 17:50 — 会话 provider 迁移（内置批量修复）82f1cfc2
- 背景：老 codex rollout 的 session_meta.model_provider="custom"（cc-switch 时代名）；重开会话按该名查 config.toml provider → 全部打不开。实证 114 个会话文件全带此绑定；claude/gemini 会话无此字段
- 落地：codex.rs `migrate_sessions_to_provider` —— 逐文件找 session_meta 行，正则只换 `"model_provider":"X"` 的值；.jsonl.zst 解压→改写→重压缩；同目录 .rdtmp + rename 原子写；mod.rs `migrate_sessions` 读 config.toml 当前 model_provider 为目标（非 codex 返回 supported=false）；命令 `migrate_sessions` + 会话页 codex 组头部"迁移会话"按钮（confirm→toast 报告）
- 防呆：usize::MAX 哨兵会序列化成 1.8e19 ≠ MAX_SAFE_INTEGER → 改 supported bool 字段
- 验证：3 个新测试（plain 改写保其他行字节不变 / zst 重压缩 / already-current+no-binding 跳过）session_manager 95/95；vitest 228/228、tsc、prettier、fmt 全绿
- 残留：~/.codex/config.toml 里的 [model_providers.custom] 别名仍保留作过渡，token 轮换后老会话走迁移而非别名
- 待办：非 user_self 端点 Set-Cookie 不回写 vault（投机性大重构，挂起）；用户对 PAT 登录路径的决定

## 2026-11-03 19:00 — 路由分组 RoutePool（ee871c71）
- 需求：用户要"自由圈选线路成组、组内自定策略、整组作为路由单元"——把分组指派与路由功能打通（自有多key/中继分组线都可当成员）
- 实现：Provider meta.provider_type="route_pool"+settings_config{poolMembers,poolStrategy}；池=providers 行进队列占一格；select_providers 遇池就地展开成员（逐成员 failover 校验+熔断+与已选去重），组内策略独立（rotate/weight 游标按 pool:{id} 隔离）；禁嵌套、成员须同端
- UI：路由页每端卡片加"路由分组"块（新建/改名/策略选择/成员 chip 增删/加入队列/删除）；队列分组行显 pool·N 徽标+成员名 tooltip
- 坑：claude seed circuit_failure_threshold=8（非默认4），测试压满失败次数须≥8
- 验证：router 池展开/去重/组内 rotate/成员熔断跳过/当前=池展开 5 测试 + service 校验 2 测试全绿；vitest 228/228；tsc/prettier/fmt 干净
- 待办：分组指派页显示自定义分组 chip（打通感知的第二步，用户提过）；模型级路由（pool 按 model 名匹配，更大工程，用户表示先看编队版）

## 2026-11-03 19:20 — 中转分组直接进路由分组（追加）
- 用户纠偏：分组成员不是"已有线路"，要能直接圈**中转站自己的分组**（ClaudeMax/低价-GPT 等），不用先去分组指派
- 落地：`RelayService::ensure_group_lane`（universal 存在→幂等 sync 不触网；否则 ensure_group_token 复用 relaydesk-<group> 令牌→建 universal 仅启用目标端→sync，不切当前/不写 live）+ `add_relay_group_to_pool` 命令；成员选择器改 optgroup：中转分组 + 已有线路；已入池分组按 lane id universal-<app>-relay-<group> 过滤
- 验证：ensure_group_lane 幂等测试通过（无 session 也跑通）；cargo 3015/3015、vitest 228/228
- 坑：relay::service 是私有模块，对外走 crate::relay::RelayService re-export

## 2026-11-03 19:25 — 路由分组可感知化（生效判定+最近使用）
- 用户缺口：分组加成员后无"生效"信号；无法判断路由是否在工作、当前对话走哪条 key（对照 magpie 动画）
- A 生效判定：update_route_pool 成员非空即自动 add_to_failover_queue（幂等）；入队按钮常显不再藏在 failoverEnabled 后；分组块头部 failover 关时显式提示"已入队，开启后才参与"
- B 最近使用：复用 proxy_request_logs（不建新表）——DAO get_provider_last_used（MAX(created_at) GROUP BY provider_id）→ RoutingViewRow.last_used_at → 行内 HH:MM:SS，最新行"最近 HH:MM:SS"高亮；AppRoutingCard 每 5s 轻量轮询 getRoutingView
- 语义边界：日志只记完成的请求，标"最近使用"不宣称"正在处理"
- 验证：route_pool 2/2、vitest 228/228、tsc/prettier/fmt 干净；全 lib 编译过（3027 测试二进制）

## 2026-11-03 19:35 — 分组卡两态锁定 + 指派页分组 chip（94fec0b8 / 本提交）
- 用户反馈：分组卡"已入队"后编辑控件仍常显，无确认/锁定态 → 改两态：默认纯展示（组名/策略文本/成员 chip 无×），「编辑」进编辑态才出现改名/策略/成员增删/添加下拉，「完成」回锁定态；新建分组直接进编辑态。成员增删仍即改即存，「完成」语义=锁定非延迟保存（如实）
- 指派页打通（progress 挂着的第二步）：ToolGroupRow 末尾渲染该端 RoutePoolView chip（is-pool 样式 teal 左条+组·N 徽标+成员名 tooltip），只读；GroupRouting 挂载时对 targetIds 逐端 listRoutePools
- 验证：Rust 全量 3015/3015（14 ignored）、vitest 228/228、tsc、prettier 干净
- 待办：模型级路由（pool 按 model 名匹配，大工程）；PAT 登录路径用户决定仍挂起

## 2026-11-03 20:10 — 模型级路由：分组按请求 model 过滤（poolModels）
- 落地：分组 settings_config 新增 `poolModels`（glob `*` 模式数组，小写存储，空=承接所有）；`select_providers` 加 `request_model: Option<&str>` 参数，expand_pool 开头 pool_matches_model 不命中即整组跳过（该格作废）；严格语义——不匹配不展开，全不匹配 → NoProvidersConfigured（日志带模型名）
- 无模型请求（/v1/models 等只读端点，`request_model`=None/"unknown"）所有分组照常展开——否则纯分组队列会饿死非补全端点；Gemini 模型在 URI，`RequestContext::new` 加 `request_model_hint` 在选 Provider 前置入（原 with_model_from_uri 太晚，已删）；其余端 model hint 传 None
- 典型用法：中转组 A 池配 `claude-sonnet*`，中转组 B 池配 `claude-haiku*` → sonnet 走 A、haiku 走 B
- UI：分组卡编辑态加"模型过滤"行（逗号/空格分隔，失焦即存，前后端各自清洗小写去重）；锁定态只读显示；队列行 pool·N 徽标 tooltip 追加模型行（RoutingViewRow.pool_models）；指派页 chip tooltip 同步
- 坑：get_failover_queue 按 `sort_index, id ASC` 排，add_to_failover_queue 不写 sort_index → 测试断言顺序要靠 id 字典序设计（zz- 前缀兜底）
- 验证：Rust 3021/3021（+6：glob 语义/清洗/空表匹配/不匹配跳格/全不匹配报错/关转移当前池不匹配）、vitest 229/229（+1 编辑模型过滤）、tsc、prettier、fmt 干净
- 待办同前：PAT 登录路径等用户走一遍；非 user_self 端点 Set-Cookie 回写；config.toml custom 别名清理

## 2026-11-03 20:25 — config.toml custom 别名清理核验 [DONE]
- 结论：待办 #4 无需再做——config.toml 只有 `model_provider="relaydesk"` + `[model_providers.relaydesk]`，custom 别名已不存在
- 实证：~/.codex/sessions 0 个 custom 绑定；archived_sessions 42 个 rollout 的**首个** session_meta 全部 = "relaydesk"（迁移已跑过）；9 个文件残留的 "custom" 全在 fork 父会话的第二条 session_meta / thread_settings 事件里——历史记录非活跃绑定，codex resume 只读首个 meta → 全部可恢复
- 判定边界：父会话 meta 不该改写（篡改历史），app migrate 也只动首个 meta——语义一致
- 剩 2 项均非代码可做：① PAT 登录走查（登录页"访问令牌登录"，等用户真机过一遍验证免疫 web 互踢）② 非 user_self 端点 Set-Cookie 回写（投机性重构，且已实证 new-api 只在 refresh 轮换 refresh cookie——大概率非问题，建议直接砍掉待办）

## 2026-11-03 19:45 — 会话交接（新会话从这里读）
- 仓库：/Users/ilaohuyo/Documents/projects/RelayDesk/cc-switch，分支 devin/ui-motion-logo
- 运行态：pnpm dev:beta 后台跑着（vite :3000 + target/debug/relaydesk，beta 配置 ~/.relaydesk-beta）；前端热更新、Rust 改动自动重编译
- 最新验证基线：Rust 3015/3015（14 ignored）、vitest 228/228、tsc、prettier、cargo fmt 全绿
- 长命令注意：cargo build/test ~40s 会撞 exec 10s idle 线——调 exec 时直接传 timeout≥180000ms 同步等待，减少回合边界
- 当前里程碑（路由分组线全部交付）：ee871c71 池本体 → 0e33b9fd 中转分组直接进池 → f5ba31a0 自动入队+last_used_at 实况 → 94fec0b8 分组卡两态 → 1079e278 指派页分组 chip
- 待办（按优先级）：
  1. 模型级路由：pool 按请求 model 名匹配分组，需转发器解析请求体，工程量大（用户表示过想要）
  2. PAT 登录路径：登录页已有"访问令牌登录"入口，vault 持 PAT 免疫 web 互踢——等用户确认走一遍
  3. 非 user_self 端点 Set-Cookie 不回写 vault（残留洞，投机性大重构，低优先）
  4. ~/.codex/config.toml 的 [model_providers.custom] 别名：迁移功能跑过后可删，过渡残留
- 坑速查：claude seed circuit_threshold=8；usize::MAX 不可做 JS 哨兵；relay::service 私有走 crate::relay::RelayService；zstd 流不可 seek 需全量解压

## 2026-11-03 21:05 — 一键开启故障转移：自动接管（magpie 式 UX 差距闭合）
- 背景：路由页勾「故障转移」报「需要先启用该应用的代理接管」——用户要求 magpie 式一键介入，不该跨页找接管开关
- 落地：`ProxyService::enable_failover_for_app(app_type)` 编排全链路——队列空播种（seed_queue_if_empty）→ `set_takeover_for_app(true)` 无条件调（自带 start() + 已接管幂等快速路径，还兜住"标志开但代理没跑"）→ `switch_proxy_target(P1)` → 置位 auto_failover_enabled。任一步失败 failover 保持关闭且回滚播种行，接管失败报真实原因（如 "Claude 配置文件不存在"）
- 命令层 `set_auto_failover_enabled` 收敛为薄壳：codex lane sync → service 调用 → emit + 托盘刷新；关闭路径只写 flag=false（不清队列、不动接管）
- 连带堵住的洞：P1 是分组时 `switch_proxy_target` 原会把 `{poolMembers}` 同步进 live 备份/claude live——`hot_switch_provider_inner` 现在对 `provider.is_route_pool()` 跳过全部 provider 配置同步（备份保留上一条真实线路快照，逻辑 current 仍可指向分组）
- `seed_queue_if_empty` 从 commands/failover.rs 挪到 `proxy::provider_router.rs`（pub(crate)，与 provider_supports_failover 同域）；托盘 Auto 路径未动（它的保守播种语义：只入队当前供应商 vs 路由页全量播种——行为差异是有意的）
- i18n failoverToggleHint 改为"未接管时自动完成接管"，不再要求用户手动两步
- 验证：Rust lib 3025/3025（+4：无接管自动接管+切P1/无live失败不留半开/已接管幂等/池P1不写备份）、integration 全绿、vitest routingPage 7/7、tsc/prettier/fmt 干净
- 坑：set_takeover_for_app 是无条件前置 start() 的幂等入口，别再加 enabled 标志判断绕过它；分组是虚拟线路无凭据，任何把 provider.settings_config 落到 live/备份的路径都要对 is_route_pool 设防

## 2026-11-03 21:35 — 路由语义修正：空队列回退 + 策略生效按展开线路计数
- 用户反馈暴露两处语义 bug：①「策略未生效：需队列 ≥2 家」按队列格数算——队列=[三分组] 展开实为 3 线路却误报未生效；② 故障转移开 + 空队列（手动移除全部入队项可达）→ select_providers 直接 NoProvidersConfigured，所有请求全灭
- 修复：strategy_active 按展开后有效线路数判定（分组格贡献成员数，provider 已删的失效项计 0）；select_providers 故障转移分支在 total_providers==0 时退化到当前供应商路径（当前=分组时照常展开），不再全灭——语义与"关闭故障转移"一致
- 文案：strategyInactiveHint/routingPageHint 改为"有效线路 ≥2 条"（不再说队列 ≥2 家，分组一格=多条线路）
- 概念备忘（用户困惑点）：应用=静态绑定单线；队列=故障转移轮候表（格）；分组=打包一格的路由单元，轮到它时按组内策略展开成员。update_route_pool 有成员即自动入队，"加入队列"态=手动移除过
- 测试：+3（空队列回退当前/幽灵队列项回退/空队列+当前=分组展开成员）；router 27/27、failover 8/8 全绿

## 2026-11-04 02:55 — hotfix: 分组行聚合除零 panic（codex 路由卡空白）
- 现象：ChatGPT 路由卡只剩标题（view=null/error=false，get_routing_view 永不返回）；claude/gemini 正常
- 根因：分组行聚合的 `(lat_n>0).then_some(lat_weighted/lat_n)`——then_some 无条件先求值参数，成员无统计时先除零 panic（任务级崩溃，invoke 挂起，前端永远等不到）
- crash.log 实锤：failover.rs:766 divide by zero；codex 有分组行才炸，claude 无分组所以正常
- 修复：then_some → then(||) 惰性求值；教训：Rust 里除法/索引等可 panic 表达式严禁塞进 then_some
- 提交链：30e6a321 一键接管 → c5ab096b 空队列回退 → 433d8f64 分组聚合+状态行 → b1bfa959 请求回放 → 7808c02e 接管提示 → 本修复
- 待办：C 在途态/B 分组当模型选（已获用户全选授权，按 A→D→C→B 推进，A、D 已交付）

## 2026-11-04 03:10 — C 在途实时态（未提交）+ codex 503 排查中
- 用户反馈：分组队列行只显静态名不显服务成员 + 想要 magpie 式"当前哪个 API 在答"实时指示 → C 直接做成"回答中：成员名"徽标
- C 已实现（工作区未提交）：ProviderRouter.in_flight(Mutex<HashMap<app,HashSet>>) + mark_in_flight 返回 RAII InFlightGuard(std::Mutex，Drop 可安全释放) + in_flight_ids；挂法=把 InFlightGuard 塞进 ActiveConnectionGuard.in_flight（forwarder.rs ~168/485），随连接走完整响应生命周期（含流式），Ok 路径按 fr.provider.id 标记、Err 不标——一处改动覆盖全部 6 条 handler；get_routing_view 行级 in_flight + 分组行 in_flight_names；前端「回答中：{{name}}」绿边脉冲徽标（laneServing key）；relay.ts inFlight/inFlightNames
- 排障中：codex 客户端打 127.0.0.1:15721/v1/responses 收 503 Unknown error（接管已生效但代理返回 503）——查 beta 日志定位是 NoProvidersConfigured/熔断/上游错误
- 提交链：…b1bfa959 请求回放 → 7808c02e 接管提示 → f2f8cbd7 除零修复 → C 未提交

## 2026-11-04 13:15 — codex 死端口根因查明 + C 在途态提交
- 用户报 codex 503/连接失败：诊断出三重状态错乱——①live config.toml 13:02 被外部改写（model_providers 段整个消失，疑似 ChatGPT.app 覆盖）②proxy 监听器未运行（13:00 重启后无 SRV-001，启动恢复读到 enabled=0）③proxy_config.enabled=1 残留。备份 372B 完好可恢复
- 自愈路径已验证存在：set_takeover_for_app 快速路径检查 live_matches_current_proxy，不匹配→恢复备份→重新接管→start()
- C 提交：in_flight 标记骑 ActiveConnectionGuard 随响应生命周期（含流式），router.in_flight_ids → 视图行 in_flight + 分组行 in_flight_names → 前端「回答中：成员名」绿边脉冲徽标——同时解决用户"分组行只显静态名"反馈
- 遗留：①用户截图 503 时的上游失败原因未明（需请求级 DEBUG 日志）②live 被外部覆盖无看门狗（enabled=1 但 live 不指向代理时无自动修复）③B 分组当模型选 未开工

## 2026-11-04 14:20 — 修复 10000% + 跨端应用互删 bug
- 成功率 10000%：get_provider_stats 返回 0–100，RoutingViewRow 契约 0–1 → 前端 *100 双重缩放；后端两处归一化（普通行 + 分组聚合行）。首个真实流量才暴露
- 跨端互删（用户确认 B 现象）：apply_model_blocking 用 account.apply_apps 整体覆盖 universal.apps 四开关——对 codex apply 时 apply_apps.claude=false → 共享父供应商 claude 标记被写死 → 后续 sync_universal_to_apps（复数同步会物理删除 enabled=false 的子线路）→ claude 线路+模型没了。修复：|= 只增不删，仅目标端置位；移除走显式指派路径
- 测试：relay 80 + provider 123 全绿

## 2026-11-04 14:50 — Codex 503 根因实锤并修复（m1 gate 砍掉启动恢复）
- 目标：解释"codex 正常→开路由→503"复发；本轮交付运行时验证过的修复
- 已确认事实（一手证据）：
  - `relaydesk_m1_mode()` 硬编码 `true`（lib.rs:313）→ lib.rs:1220 整个启动恢复 spawn 被跳过
  - 4 次重启（13:44/13:47/14:36/14:38）日志均无 SRV-001、无恢复行；lsof 15721 空
  - proxy_config.codex enabled=1 且 updated_at=04:38:19 UTC=13:38:19 JST（唯一一次写，来源是用户手动重勾开关）
  - config.toml 残留指向 127.0.0.1:15721；14:26 hot_switch 在代理已死情况下仍重写接管 URL（detect_takeover_in_live_config 只看 live 文件，不查 is_running）
  - 请求日志 13:43:30 后零记录 = 代理根本没收到请求（死端口，非上游故障）
- 已排除：lane 凭据完好（key/base_url/model 均在 DB 验证）；队列完好（4 项 in_failover_queue=1）；熔断无新 panic（crash.log 02:48 旧档）
- 决策：拆分 spawn——崩溃恢复+片段提取+restore_proxy_state_on_startup 所有模式无条件跑；备份/定时器/session 同步保留 m1 gate（未证实误伤的不动）
- 验证：14:46 重启日志首次出现「检测到上次代理状态需要恢复」+ SRV-001 + 重新接管补齐 Live；lsof 确认 LISTEN；curl /v1/models 200；POST /v1/responses 探测经队列 P1=fast不降智 → shenlanqaq 200 落请求日志
- commit: d25266b3
- 遗留观察（未修，已记录）：
  a) hot_switch_provider 写代理 URL 前不校验 is_running()——代理中段死亡时会把死 URL 重写进 live（下次重启自愈，但可加固）
  b) m1 gate 还关了 periodic_backup + session 用量 60s 同步 + webdav/s3——备份停摆是数据风险，待用户确认是否有意
  c) 上游失败仍无请求级错误落盘（DEBUG 级），真上游 503 时的诊断还靠猜——建议后续把 attempt 级 error 提到 INFO/WARN
- 同步交付：per-app applied_models（commit 82f0ed68，relay 33 测试绿）修复「只有一个卡片显示已应用」

## 2026-11-04 15:15 — hot_switch 死URL放大器修复（effective_takeover 不变式）
- 事实：原 hot_switch 仅凭 live 文件特征判接管（不看意图/代理死活）→ enabled=0 残留接管文件 + 代理死 = 每次模型应用把死端口写回 live（14:26 实证）
- 修复：effective_takeover = (意图 enabled OR live特征) AND 代理可用；意图在但代理没跑先试 start() 复活；拉不起退化直连写（自愈）
- 不对称补齐：claude 此前无条件写接管式（有备份就写），新增 has_backup && !effective_takeover → 直连自愈分支（codex 原本就有）
- 测试：seed_running_takeover 辅助（enabled=1+ephemeral 真监听）；3 个旧测试改真实接管态断言动态端口；新增 hot_switch_degrades_stale_takeover_live_to_direct_when_intent_off；102/102 proxy 测试绿
- commit: 9be406d3
- 运行时复核：15:13 重启再次完整走 崩溃恢复→启动恢复→SRV-001→重新接管，LISTEN 确认（第二次验证）
- 待用户验证：codex 客户端真实对话（代理已存活且自愈机制就位）

## 2026-11-04 15:35 JST — B 完成：分组当模型直接选（rd/ 别名）+ 稳定性归因

### 目标
magpie 式：客户端把路由分组当模型直接选，无需理解内部队列。

### 确认的一手事实
- `/v1/models` 注入 `rd/<分组名>` 别名（handlers.rs `inject_route_pool_aliases`），实测返回 `rd/分组 1`，条目形状完整（reasoning levels 等）。
- `select_providers` 开头拦截 `rd/` 别名 → `select_pool_by_alias`（按名/id 匹配，大小写不敏感）→ `expand_pool` 返回成员，跳过队列顺序与当前供应商；池策略/熔断/去重仍生效。
- 上游落点：Responses 透传路径新增改写——body.model 以 `rd/` 开头时改写为所选 lane 的 `codex_provider_upstream_model`；chat/anthropic 转换路径原有 `apply_codex_upstream_model` 已覆盖。
- **端到端实测**：15:31:54 `POST /v1/responses {model:"rd/分组 1"}` → 日志 `rd/ 别名模型改写: rd/分组 1 → gpt-5.6-luna (provider=fast不降智)` → shenlanqaq → **200**，请求日志已落（15:32:07, 12237ms）。
- 测试：provider_router 30/30（含 3 别名测试）、handlers 注入 2/2、proxy 全套 1516/1516 绿。commit 待填。

### 用户报"路由非常不稳定"的归因（503 复发排查）
- 15:01/15:04 `稳定-GPT` 上游 **504**（每次 180s 超时）→ 重试耗尽 → 客户端 503。属上游线路故障，非路由 bug。
- 15:04–15:29 dev:beta watcher 重编译 → app 重启 → **代理停 25 分钟**（死端口）→ 期间 codex 全部失败。**开发环境特有**，生产版只在升级/崩溃时重启且启动恢复已修。
- 观测缺口实锤：`proxy_request_logs` 每请求只记最终一条 → 无法从日志证明 failover 是否逐线路尝试。后续改进点：「最近请求」记录逐尝试明细。

### 遗留
- 单请求 latency 180s ≈ 单次超时——疑似 failover 未逐线路尝试（或尝试次数=1 路径）。需逐尝试日志证实/证伪。
- periodic_backup / 会话用量同步仍被 m1 gate 关掉（未确认是有意）。

## 2026-11-04 — magpie 路由审计 vs RelayDesk（进行中）
- 目标：列全 magpie 路由/智能路由功能优劣 → 对比 RelayDesk → 出 1:1 复刻路径
- 一手来源已读：magpie docs/subsystems/gateway-routing.md 全文（1254 行）、internal/routes/{routes,strategies,fastest,round}.go、internal/provider/{group,grouprule}.go、internal/gateway/sink.go；RelayDesk provider_router.rs、circuit_breaker.rs、route_pool.rs、forwarder.rs 候选环+错误分类、usage_cache.rs、git log
- RelayDesk 已证实无：Retry-After 解析（沉底固定60s）、patience/replan、并发车道/RPM、分组规则/分类器、嵌套分组、持久化亲和/休息、per-model 休息梯、后台探测、非 codex 账号额度信号入路由、FirstToken 组超时
- RelayDesk 已有：队列故障转移、route_pool（7策略+poolModels glob+rd/别名直通）、smart(codex额度)/usage/sticky/rotate/weight/fast、熔断器、429沉底60s、流式语义priming故障转移、in-flight徽标、请求回放、一键接管、空队列回退、多key物化-kN

## 2026-11-04 — magpie 路由审计完成，对比报告已交付 [DONE]
- 交付物：需求文档/RelayDesk-路由对标magpie-差距分析与复刻路径-20261104.md（334 行，全一手来源锚点）
- 复刻波次：P0=失败分类学休息引擎(rest表+双语正则+Retry-After+续窗解除+probeOne，与熔断器定优先级) + 缓存感知auto亲和(读usage log的cache_read/write字段+affinity.json落盘)；P1=分组Patience+客户端保活注入+车道并发/RPM；P2=smart泛化(UsageData.remaining钱包语义+三档)+fast升级(衰减TTFT/TPS+探测)+weight平滑轮询+慢启动梯+roomy预检；P3=规则引擎(先纯条件pause/time/folder后intent分类器)+成员Off/Pick/Weights+Codex侧调用跟随+决策回放
- 不抄清单：strict/turn/session亲和模式、嵌套分组、决策组、远端级联、插件点、厂商特例正则全库（按真实流量生长）
- 关键设计裁决：熔断=硬安全闸管"线路坏"，rest=排序层管"有原因的失败"；rest键=凭据指纹防同key跨线路传染；只有亲和落盘（丢亲和=丢钱、丢rest=多一次探测）
- 待用户确认：max_attempts默认4截断长队列；intent分类器是否排期（唯一有配置成本项）；是否需要UnrestAll

## 2026-11-04 — 对比基准澄清：报告对象为 beta 线（已证实）
- 用户指令：对比对象为 beta 测试版，非正式版。证据：tauri.beta.conf.json 在工作树内（com.relaydesk.beta / 3.25.0-beta.0 / ~/.relaydesk-beta）；beta 线=devin/ui-motion-logo @ 269cc881；main @ v3.24.1=正式版；git diff main...HEAD 路由文件净增 +2504 行
- 上一轮报告所读文件即工作树文件→对比本来就是 beta，结论不变；报告已补"对比基准"锚定段
- 新发现：工作树未提交改动 http_client.rs——自动检测系统代理传输层连败 ≥3 次降级直连（显式配置永不降级），传输层韧性，已记入现状盘点
- 无第二处 cc-switch checkout；无未跟踪文件

## 2026-11-04 — 走偏评定：骨架对、3处语义误读、次序风险
- 判定：beta 路由未根本性走偏（队列+分组同构 magpie 组模型、failover 字节边界正确、-kN 对应 per-key seat、熔断器/priming/一键接管是正当超前）
- 误读1(最重)：sticky 是策略而非正交层——选它即放弃其他排序；magpie auto 亲和是常开层。修正：亲和提为常开层（cache_read/write 数据链路现成）
- 误读2：排除机制增殖——熔断+sunk 两套用户可见概念；rest 表落地必须让 sunk 并入（class:rate 别名），UI 只留一个"休息中"词汇
- 误读3：同名策略语义浅+默认 order（provider_router.rs:361）；默认切 smart 要等 P2 泛化后，现在切对中转用户无感
- 次序风险：概念预算已超支（beta≈5 概念 vs magpie≈2）；下一功能必须"默认生效"形式，新开关=真走偏。P0 前置结论不变且理由更硬

## 2026-11-04 — Handoff 已生成（剔除评定，第三方视角）
- 需求文档/RelayDesk-路由对标magpie-Handoff-20261104.md：需求+方法+magpie功能清单+beta现状+对比矩阵+复刻路径+排查项+验证+待确认+接续入口；走偏评定结论未写入

## 2026-11-04 16:45 JST — 503 真根因定位 + 自动代理降级 + About 身份修复 + 事故恢复

### 根因实锤（用户 magpie 对照证伪"上游全灭"论）
- RelayDesk 把**系统自动检测的 macOS 代理 127.0.0.1:1082** 烧进所有上游 reqwest 调用（lib.rs `detect_system_proxy` → `http_client::init`）。magpie 直连（其日志显示网络耗时 1.5ms）。
- 15:01–15:18 该本地代理工具抽风 → 三条 lane 在**同一跳**集体首包超时 60s（provider_health 表逐 lane 失败记录证实 failover 确实逐条尝试了），客户端 503。
- 直连首包 2.2s vs 经 1082 首包 6.6s——平时就白付 3 倍延迟。
- 产品缺口：DB `global_proxy_url` 空 = 自动检测，UI「清空」= 删除 key = 下次启动重新检测——**无法表达"直连"**。

### 修复（已提交，4 个 http_client 测试）
- 代理来源分显式/自动检测；传输层失败（Timeout/ForwardFailed/StreamIdleTimeout）连续 3 次 → 自动检测代理降级为 no_proxy 直连客户端（本会话内，重启重新检测）；显式配置永不降级；上游任何 HTTP 应答（含 4xx/5xx）清零计数。
- AboutPage 改读 `@tauri-apps/api/app` 的 getName/getVersion——beta 构建显示 "RelayDesk Beta 3.25.0-beta.x"。隔离机制权威出处：commit 89dfea3d（数据目录+bundle 身份）+ 4c747afb（dev:beta 用 beta 配置）+ `tauri.beta.conf.json` + package.json dev:beta/build:beta 脚本。

### 事故记录（用户手动 run 裸二进制）
- 用户手动跑 `target/debug/relaydesk`（无 RELAYDESK_CONFIG_DIR）→ 连到**正式版 ~/.relaydesk** 库，清掉 codex 占位符+删了 release 备份，且 dev 构建缺 vite → 白屏。
- 恢复：杀进程 → `pnpm dev:beta` 重启 → 16:39 启动恢复链完整（接管补齐 + SRV-001 + codex live base_url 回填 15721）→ `rd/分组 1` 探针 200/3.2s。
- **教训：beta 开发必须走 `pnpm dev:beta`，裸跑二进制会落错数据目录且前端空白。已记入此文件。**

### 验证
- http_client 12/12 测试绿；tsc --noEmit 绿；运行时端到端 200。

## 2026-11-04 18:05 — 大请求 503 真根因链完整闭环：180s 本地代理隧道杀 + 60s 首包超时
- 目标：修掉 codex 大会话反复 503（magpie 同上游同分组流畅对照）
- 已确认事实（全一手）：
  - 真实会话 body ~8.6MB；直连上游+真 key：HTTP 200，**首包 228.5s**（event: response.created）
  - 旧配置 streaming_first_byte_timeout=60s → 每条 lane 必然在 60s 被掐（日志：三条 lane 逐条错开分钟超时，failover 真在跑但全灭）
  - 升到 300s 后重测：每条 lane **精确 ~180s** 死于 `error sending request`（传输断连），而直连 228s 能活 → **本机系统代理 127.0.0.1:1082 的隧道上限 ~180s** 是第二杀手
  - provider_health/forwarder 日志证实 failover 逐条切换（不是路由不工作），客户端中止会截断 strike 计数
- 修复（commit a187b633）：
  - schema/DAO 默认 streaming_first_byte_timeout 60→300（含两处 ALTER 迁移）；beta+正式库四行已 UPDATE
  - 自动检测代理降级阈值 3→2（每次 strike 代价可达 ~180s）
  - 降级持久化：settings.auto_proxy_bypass_until=now+3600s；启动检测前查冷却期直接直连（lib.rs）；显式配置代理永不降级

## 2026-11-12 — U10 完成：model/effort 原值保留 + 实发推理强度可观测
- 目标：接管/切线/恢复不覆盖用户选的 model 与 model_reasoning_effort；请求/尝试日志记"实际发出"的推理强度；路由页「当前」行显示最近一次实发的 模型·推理强度（失败也算）
- 已确认事实：
  - preserve_foreign_toml_fields_from_existing_config 同时服务 codex 与 grokbuild——grok 的 [model] 是整条线路的模型表，不能按用户选择保留（回归实证：hot_switch_grokbuild 测试抓到 a.example.com 残留）
  - 解法：model/effort 留在 CODEX_MANAGED_TOML_KEYS；preserve 加 preserve_user_model_keys 参数，仅 codex 两处（live sync 745 / 备份 2879）传 true 显式拷回，grok 两处传 false
  - apply_codex_proxy_toml_config_for_provider 的 model stamp 加守卫：doc 已有 model 不覆盖，live 无 model 时线路模板兜底
  - 实发 effort 数据流：forwarder 在 mapped_body 定稿点（成员档拟合之后）捕获 → emitted_effort 槽 → timed_forward take 进 AttemptRecord → ctx.emitted_reasoning_effort() 读最新尝试记录、回退客户端声明值 → 请求级日志/最新尝试视图
  - schema v23：proxy_request_logs + proxy_attempt_logs 各加 reasoning_effort TEXT（add_column_if_missing，幂等）
  - 路由页：RoutingView.latest_attempt（DAO latest_attempt_status，含失败行）独立于 recentRequests；当前行优先取它，lane 不跨请求借值
- 回归处置：hot_switch_codex_chat_provider 旧断言（切线用线路默认覆盖 model）更新为 U10 语义（live "responses-model" 保留）；takeover_preserves_foreign_toml_tables 断言同步更新
- 验证：lib 3173/3173 + schema 迁移测试 11/11（含新 v22→v23 旧表补列）、integration 全绿、vitest 243/243、tsc、prettier、fmt、clippy 13（=基线）
- 提交：U10 本次；同批次前置 bbbce481（requires_openai_auth 跟随登录态——项目区恢复实证）、46fba531（U12）、61ccb1f3（U1）
- 待办：beta 重打包跑真实验收（rd/ 路由、强弱模型+推理档、切线、重启、接管、Codex 项目/会话留存）；上游"首包 60s 超时"复发时看 FWD- 日志区分传输 vs 上游

## 2026-11-12 — 复验回归修复 + 新 beta 实机验收通过
- 复验两处问题修复：
  - `e3475d62` 回归：cfg!(test) 在集成测试链接的普通 debug lib 里恒 false → 测试全灭。改运行时按可执行名判别（exe stem == "relaydesk" 才在 debug 下重定向 .relaydesk-dev）。提交 d3e0e087，12 集成目标全绿
  - 目录拉取失败删自动组（148ba1fd 老问题，session_refresh_pending 129 次实证）：lane_catalogs 返回目录完整性（拉取失败且队列含中继线路=不完整）→ reconcile 收 catalog_complete 参数整体跳过，不建不删不改。提交 e0293391 + degraded_catalog_preserves_existing_auto_groups 测试
  - clippy 口径澄清：之前"13"含生成汇总行，真实 lib 警告 12 条（与复验方一致）；基线口径=lib-only
- 新 beta（含 749d8fe6+两修复）实机验收结果：
  - v22→v23 迁移真实库落位（version=23，两表列齐）
  - 接管 live：model=gpt-5.6-luna/effort=high 用户原值保留、requires_openai_auth=true、magpie/foreign 表全留
  - rd/ 目录注入 10 个别名（2 用户组+8 auto）；rd/auto/gpt-6-astra→gpt-6-astra 200
  - 尝试日志实发记录：xhigh/medium 档入列，含失败行（死端口 503 → 自动换新渠道不降智 200，客户端无感）
  - 重启后 model/effort 仍是用户值；Codex state_5.sqlite 7 项目/120 线程完好
  - 队列=3 真实线路+2 用户分组；自动组全部不在队列（U1）
- 提交链：bbbce481 flag → 46fba531 U12 → 61ccb1f3 U1 → 749d8fe6 U10 → e3475d62 dev 隔离 → d3e0e087 测试回归修 → e0293391 目录降级保护
- 验证终态：lib 3175/3175、集成 12 目标全绿、vitest 243/243、tsc/prettier/fmt、clippy lib 12（=基线口径）
- 待办：停用/启用线路与官方账号重登后的 Codex 项目区由用户在 UI 复核（其余项已实机验证）
  - 撤销了半成品 model_sunk 字段（根因不是模型能力）
- 已排除：上游整站故障（magpie 同刻流畅）、key 失效（直连 200）、并发限流（6 并发 200）、请求头/store/include/reasoning 字段（小探针全 200）、500KB body（200/13s）
- 验证：provider_router 31/31、http_client 12/12；端到端自愈测试进行中（预期 1082×2 失败→降级→直连 ~228s→200）
- 待办：自愈测试确认→用户侧真实会话验证；1 个环境性测试失败（proxy port 被 live 占用）非回归
- 自愈验证结果：9MB body 穿代理 HTTP 200/149.5s 落日志（lane=fast不降智，本轮 1082 隧道未抽风、上游摄取变快——可能缓存命中）；降级+持久化路径已就绪，1082 再抽风时 2 次失败后自动直连且重启保持

## 2026-11-04 20:15 — 阶段0落地并全量验收通过（df9c490b + bcaff531）
- 目标：路由重构设计稿阶段0（§4.1–4.3，D1/D2）全部落地 + 验收
- 已确认事实：cargo test --lib 3047/0失败；--test '*' 全绿（~133）；vitest 232；typecheck/prettier 干净。新测试4个（迁移收敛、attempts列、attempt往返+清理、组合两死一成）全通过。beta+正式库已手动 v20（codex240/其他120 + attempts列 + attempt表）
- 已排除：统一300s旧修法被D2取代（codex240/其他120）；迁移只动60/90/300未自定义行，150等自定义保留（测试断言）
- 决策与理由：attempt 记录在 timed_forward 包装层做（4个self.forward调用点含整流重试，逐调用行最诚实）；request_logs.attempts 经 ctx.attempt_count() 穿到全部日志站点（dedup request_id 与 attempt request_id 不同键——attempt表自洽，request_logs只记次数）
- 验证：组合测试真实 TCP 桩两死一成 → 3行 attempt 顺序 lane-dead-1/2→lane-live success 200 ✓
- 待办：阶段1 = rest.rs 休息引擎+classify_failure表驱动+Retry-After解析（§5）；管线休息排序+probeOne+限流排序，删 sunk_providers/SINK_TTL/routing_sink；时间预算+探测60s上限；降级修正（阈值回3/仅Connect+Tls/降级前双探测/冷却30min——取代我的阈值2+1h冷却）；阶段1测试矩阵+真实流量验证
- 注意：D7 规定 forwarder.rs/provider_router.rs 每阶段只能一方改——本线独占 ✓

## 2026-11-04 21:00 — 阶段1（§5.1–5.7）全量落地：rest引擎+预算+双探测降级，3059测试绿
- 目标：设计稿阶段1 止血——休息引擎、时间预算、代理降级修正，取代早期 ad-hoc 修法
- 已确认事实（§5.x 对照实现）：
  - rest.rs 已接线：select_providers 尾部 apply_rest_ordering（ready在前+probeOne+RateLimit排序，rotate/weight不做限流排序）；Retryable臂 classify_failure→rest_table.record_failure，熔断器仅 Connect/Tls 计数，其余 neutral 释放
  - 时间预算：deadline=now+min(non_streaming_timeout,600默认)；循环内剩余预算检查；attempt_budget=min(60s,剩余)仅对休息中且非唯一候选；first_byte/non_streaming 各段超时均被 attempt_budget 封顶（prime_streaming/validate_stream_start/prepare_success 参数化）
  - max_retries 语义改「最多尝试几条线路」，0=全部候选（默认）；handler_context 故障转移关时传 1；defaults.rs 全应用 0
  - 降级：阈值回 3；仅 ForwardFailed{Connect,Tls} 计数（counts_for_auto_demote 谓词）；阈值达后后台双探测（直连 TCP+TLS / 经代理 CONNECT 各≤5s，tokio spawn_blocking，无 runtime 同步跑，测试可注入判定）；「直连通+代理断」才降级否则清零；冷却 3600→1800s；RoutingView.autoProxyBypassUntil + restore_auto_proxy 命令 + 路由页横幅「系统代理已暂时绕过，至 HH:MM」+「恢复使用代理」按钮
  - 删除：sunk_providers/SINK_TTL/sink_provider/sunk_provider_ids/get_routing_sink/set_routing_sink/list_sunk_providers + 前端 sinkEnabled/routingSink 开关/键 + MSW handlers + RoutingViewRow.sunk→restUntilEpoch/restClass
  - 内部开关 routing_rest_engine=off 退回旧行为（跳过休息排序与记录，不在界面显示）
- 已排除：rest表不落盘（设计稿明确内存态）；旧 routing_sink 设置键不再读取（死键，留无妨）
- 验证：lib 全量 3059/0失败；新增测试 probe_one_keeps_soonest_resting、dead_lane_not_retried_after_first_failure、demote_counts_only_connect_and_tls、demote_requires_direct_probe_success；vitest routingPage 10/10；tsc 绿
- 待办：提交阶段1；阶段1真实流量验收（§5.8：死线路[FWD-001]每周期≤1次、codex最坏≤300s、无误降级日志、路由页休息徽标）；阶段2（亲和/smart/fast改造+sticky_sessions删除）

## 2026-11-04 21:50 — 阶段2（§6.1–6.3）统一选路管线落地，118 测试绿
- 目标：所有入口走同一管线；策略只在自己的范围内生效
- 已确认事实：
  - `plan(&RouteRequest)` 为唯一管线：alias→Entry(单格) / 队列格 / 当前线路 → slots → 应用级策略只给格排序（head 代表参与现有 apply_*，格按 head 新序重排）→ 展开 → apply_rest_ordering 输出 Vec<(Provider, CandidateState)>
  - RoutePlan.candidates 携带 Ready/Probe；probeOne 保留的休息线路标记 Probe；单候选保留并标记 Probe
  - rd/ 别名不再提前返回，走同一管线（rest ordering 现在覆盖别名——rd_alias_applies_rest_ordering 绿）
  - 应用级策略不再打散分组（app_strategy_does_not_split_pool_members：rotate 下 [a,b,x]/[x,a,b] 交替，a,b 永远相邻；pool_internal_order_survives_app_rotate 4 连轮组内序不变）
  - forwarder 接收 Vec<(Provider, CandidateState)>：attempt_budget 用 state==Probe 判定 60s 上限，不再查 router.is_resting；handler_context.get_providers 删除（死方法），get_candidates 是唯一出口
  - 删除 select_pool_by_alias；expand_pool 返回成员 Vec（组内序固定后才进格）
- 偏差：attempt 超时按计划时 Probe 标记而非尝试时实时查询（§6.3 本义；休息状态在单次转发内变化概率可忽略，计划快照即管线语义）；「只剩一条时保留」=既有单候选/bypass 语义保持
- 验证：provider_router 37/37（含 4 个新 §6.4 测试）、forwarder+router 118/118、cargo check 零警告
- 待办：提交；阶段3 亲和层（§7：conversation_key 指纹、LRU+affinity.json 持久化、sticky_sessions 删除、sticky 策略迁移为 order）

## Stage 3 亲和层完成（待提交）

- `proxy/affinity.rs`：conversation_key（客户端 session > prompt_cache_key > 内容指纹，
  codex=app+model+instructions前4KB+首user消息，gemini=systemInstruction+contents[0]）、
  is_within_turn（responses=function_call_output末位 / chat=role:tool / anthropic=tool_result）、
  AffinityStore（LRU 512、24h 淘汰、哈希键、affinity.json 原子写 5s 节流 + Drop 落盘、坏文件忽略）
- 管线：finish_plan 展开后、rest 排序前插 apply_affinity（与策略无关）；
  钉住线路休息中不粘但保留记录；不在候选集→删记录（别名池不越界）
- 跨轮粘住条件：上轮 cache_read+cache_creation ≥1024 且未过冷却（默认5min/codex官方1h）
- sticky 全删：apply_sticky/record_sticky/sticky_sessions/STICKY_TTL/forwarder记录点；
  策略下拉、校验、池策略列表、locale 文案移除 sticky；存量值读取归一 order
- 8/8 规格测试 + 3 个附加全绿；lib 全量 3073 绿；vitest 159；tsc/prettier 干净
- 待办：真实 codex 多轮会话指纹验证（spec 要求，合成样例不能代替）

## Stage 4 smart 默认完成（待提交）

- `proxy/route_signals.rs`：首字节衰减平均（半衰期1h，尝试表启动重建，timed_forward 成功时喂 latency_ms——
  流式 first_token 在更下游测不到，latency=上游响应头到达时间，偏差已记录）；
  分组倍率 settings.relay_group_ratio:<g>（relay_list_groups 成功落库，>24h 无效）；
  余额 with_script_at（UsageCache.script 加获取时间戳，>30min 无效）；
  codex 官方额度改最大窗口比较（修 P09）
- apply_smart §8.2：档0/1/2（≥90%偏低、≥98%/余额≤0 耗尽）→ 窗口重置（同小时比下一级）→
  倍率（相对差10%内相同）→ 首字节（20%内相同）→ 原序；未测档0线路每20请求探测一次
- apply_weight → NGINX 平滑加权轮询；休息线路不参与；亲和改道把本轮扣除转移给实际回答者
- §8.4 迁移（migrated_v2 flag 幂等）：缺省/order无标记/sticky/fast/usage→smart，原值备份
  routing_strategy_backup，user_set 标记，routing_sink 清理，routing_smart_default=off 内部开关
- §8.5：策略下拉（smart/order/rotate/weight）移入 <details> 高级区；主界面加一行路由说明；
  行指标加首字节+倍率；成功率改读尝试表；D3 QuickBar 策略下拉整段删除
- 8 个 §8.6 测试全绿 + 3 个旧测试按新语义更新；lib 3082、vitest 233、tsc/prettier 干净
- 偏差：余额"低于近24h平均每小时花费"未实现（无逐线路时耗数据源）；attempt first_token_ms
  恒空，信号实际用 latency_ms；§8.5 "最多尝试几条线路"本就不在路由页（在设置页），无需移动

## 2026-11-05 偏差修复（第三方报告三必修 + 同组项）
- 目标：修报告必修 3 项 + 分组策略/vitest/缺失测试同组项；Stage 5 冻结至 beta 验收完
- 已确认事实（一手来源）：
  - dao/proxy.rs attempt_first_byte_samples 原只读 first_token_ms 非空行 → 重启信号全丢
  - http_client.rs 探测主机固定 api.anthropic.com → 国内中转网络永不降级
  - forwarder.rs RELAYDESK_DUMP_BODY_DIR 原样落盘完整请求体（已随 Stage 0 进主线）
- 修复：
  - 重建查询改 COALESCE(first_token_ms, latency_ms)（流式 latency=响应头到达时间）
  - note_transport_failure 接受 (host,port) 参数，由 forwarder 用 adapter.extract_base_url(provider)
    解析真实上游（parse_probe_target 纯函数）；兜底才回退 anthropic
  - DUMP_BODY 整段删除，无残留
  - 分组策略收敛 smart/order/rotate/weight；pool_strategy() 读取点归一 fast/usage/sticky→smart；
    apply_usage_ordering/apply_fast_ordering 全删（应用级+分组级均不可达）
  - MSW 补 5 handler（get_provider_stats/get_tool_versions/relay_list_saved_logins/
    relay_codex_image_status/set_window_theme）→ 28 未匹配归零
  - 新测试 5：time_budget_caps_total_wait、rest_class_failure_does_not_count_circuit_breaker、
    repeated_first_byte_timeouts_never_demote、upstream_probe_target_parses_relay_host、
    dao 测试内断言 NULL first_token 回退 latency_ms、legacy_pool_strategy_normalizes_to_smart
- 验证：lib 3087/0 败；集成 ~130 绿；vitest 233/0 未匹配；tsc+prettier 干净
- 待办：beta 重启后按报告 §5 顺序验收（迁移→死线路休息→亲和→倍率[等第二线路]→D4）
- 遗留轻微项（未修，已挂账）：额度重置时间未解析（固定15min）、余额低档缺小时花费对比、
  存量 max_retries 旧值截断

## 2026-11-05 02:06 — beta 真实流量验收（报告 §5 顺序）
- 环境：dev:beta（15721），codex 接管正常；验收窗口 02:01–02:06（epoch 1793811684–1793811856）
- 队列顺序被测试改动：新渠道/稳定 移到 0/1（死线路场景），fast不降智→10，分组→3
- §5.1 迁移验收 ✅：strategy 全 smart、backup=order、migrated_v2 置位、sink 清空
- §5.8 休息验收 ✅：新渠道 503→休；下一请求 0 次尝试（2.3s）；重启后重探测1次再休；无误降级日志
- §7.6 亲和部分 ✅：affinity.json 落盘（哈希键→稳定-GPT），重启后文件仍在；
  跨轮 pin（≥1024 cache token）未验证——合成请求上游不回 cache 指标，需真实 codex 会话
- 意外发现：稳定-GPT 实际活着（200/2.7s）——第二条可用线路存在
- §8.7 倍率 ❌挂账：settings 无 relay_group_ratio:*（relay_list_groups 未跑过），等读数
- D4 ✅：2 探针 ≥30s 间隔，不支持模型均 503 model_not_found ~1.9s 快速拒绝、不挂起
  → §9.1 按模型休息的前提在该上游不成立（rest 引擎已覆盖 503 路径）
- 尝试表：8 行（新渠道2失败503 / 稳定5成功 / 无超预算）
- 待办：30min+ 连续观察靠用户真实使用补；用户如需恢复原队列顺序：fast→0,新渠道→1,稳定→2

## 2026-11-05 04:20 — r2 实现落地（§5.1重建/§5.9慢启动/§7.2亲和/§8.1-8.2模型粒度/主动测速/B1-B3/L6）
- 目标：第2/3轮报告 r2 全部要求 + D4 补测；Stage 5 仍冻结
- 实现：
  - route_signals：键改 (provider,model)；首样本不折半；probe_first_byte 独立 EWMA；
    is_slow 共享阈值（>90s 或 >3×最快且>30s）；fastest_avg_for_model 空集=全量
  - rest.rs：FailClass::SlowStart（name/parse/label）；slow_counts 30min 遗忘窗；
    compute_rest SlowStart 5min 翻倍 ≤30min；rebuild_failure/rebuild_slow_count epoch 重建
  - dao：attempt_first_byte_samples 含模型+超时样本（latency 计）；attempt_rest_rebuild_rows；
    request_log_first_byte_samples 兜底；latest_attempt_model
  - provider_router：ensure_signals_rebuilt 扩展（信号+休息+慢计数一次重建，N1 修复）；
    apply_smart r2（状态档→速度档→重置→倍率→首字节）；rest 查询双键（线路+模型粒度）；
    apply_affinity r2（慢档松开删记录；taken_over 无视缓存门槛粘一轮即消费）
  - affinity.rs：taken_over 字段+record_takeover/consume_takeover/remove；旧文件默认 false
  - forwarder：error_class 写 FailClass 名（L6）；成功路径慢启动计数（≥2 次→模型休息）；
    ModelUnavailable RestKey 按模型；成功清同模型非 SlowStart 休息；
    前有失败尝试+本线接管成功→record_takeover
  - probe.rs（新）：休息/慢档「线路+模型」后台最小流式探测（codex/claude 同体），
    2min 翻倍 ≤30min，只测近 1h 用过的组合；200→record_probe_first_byte+清休息
  - 前端：{{ms}}/{{time}}/{{cls}} 插值修正（B2）；laneGroupRatio 新键（B3）；
    慢档「较慢」徽标；行视图 first_byte_ms 按最近尝试模型取
- 验证：lib 3102/0 败（新测 §5.9×6+信号×6+亲和×3+重建）；clippy 14 警告（<基线15）；
  vitest 233/0 未匹配；tsc/prettier/cargo fmt 干净
- 临时处置 ✅：队列还原 fast0/新渠道1/稳定2/分组3；codex 策略 order+user_set=1；beta 已重启 r2 版
- D4 补测 ✅：rd/分组1→稳定-GPT 200/10.6s（上游实发 codex-auto-review，尝试表留痕）
  更正：普通请求零改写直透（用户确认"上游实发模型由会话端决定"，与现状一致）；
  codex-auto-review 来自 rd/ 别名的按设计解析（forwarder ~2040）。RestKey.model=客户端
  模型=上游模型，归因正确。已知边缘：rd/ 请求按别名而非解析后模型归因（影响小）
- 偏差挂账：重建慢启动计数只用 90s 绝对阈值（无最快参照）；探测体仅 codex/claude 两种

## 2026-11-05 14:45 — 桌面端官方登录屏根因修复：中继恒 requires_openai_auth=false
- 症状：Codex 桌面端弹"登录 ChatGPT"；用户证实 magpie 写入后登出也不弹（配置驱动）
- 根因（一手证据）：
  - codex 登录屏由 requires_openai_auth flag + 账号探测决定，与 bearer 无关
  - RelayDesk 接管盖章逻辑"观察磁盘登录态"：auth.json 残留过期 chatgpt 令牌 →
    误判已登录 → 盖 true → app 探测死会话 → 弹屏。keyring/auto 不可判定时也原样留 true
  - magpie codex-portable.json 显示 14:20:55 做过 ~/.codex home 切换（.codex (left) 谱系）
- 修复：中继（PROXY_MANAGED 占位）恒盖 false；preserve_official_login 只管
  auth.json 去留不再参与盖章；proxy_injected_oauth 卡照旧不动；
  codex_live_login_state/codex_auth_file_has_login/CodexAuthStoreMode 等死代码删除
- 验证：lib 3100/0 败（3 个旧语义测试改写）；live config.toml 实测 flag=false
- 待验证：用户重开桌面端应直接进会话不弹登录（auth.json 官方令牌保留未删）

## 2026-11-05 15:20 — Codex 会话归桶持续修复（magpie codex_provider.go 对齐）
- 问题：provider 名随接管/切换变更后，历史会话（custom/magpie 等桶）在桌面端
  既不可见也无法恢复；magpie 有自动修复，我们没有（一次性迁移只认预置名单）
- 一手证据：~/.codex/state_5.sqlite threads 表 custom×115 + relaydesk×1；
  session_meta.payload.model_provider 记录桶名；magpie internal/sessions/
  codex_provider.go + agent/codex.go bringOver/bringBack/putThreadTables
- 实现：codex_history_migration.rs 新增 repair_codex_sessions_for_live_config
  - move_set = DB threads 里"非内建且无 [model_providers.<id>] 表"的 provider
    （失锚判定）；内建 openai 不动（并入中继桶是统一会话开关的用户显式选择）
  - 字节级原位替换 meta 值（RawValue 指针差定位），行长保持：短补空格、
    paginated 不可变长→整文件跳过；.jsonl.zst 解压改写再压回；mtime 写回
  - 60s 活跃窗口：文件 mtime 或 threads.rollout_path 新于窗口→线程整体跳过
  - 兜底表（magpie putThreadTables）：move_set 每个无表 id 复制当前 provider
    表写一张（指向当前上游），搬不动的残留按 id 恢复仍可解析
  - 备份 → ~/.relaydesk/backups/codex-session-provider-repair-v1/
- 接线：write_codex_takeover_live_for_provider（包装 inner）、
  write_codex_live_verbatim_with_auth_guard（verbatim+restore 终端）、
  services/config.rs + provider/live.rs 两处 direct-apply；全部尽力而为不阻塞
- 测试：6 个新测试（搬移/openai不动/有表不动/paginated/活跃/zst/释放回迁）
- 事故记录：首轮 lib 全量跑时 guard 过宽（RELAYDESK_TEST_HOME 误作 codex
  重定向），修复被某测试在真机触发——结果恰好符合预期：116 线程全部搬入
  relaydesk（含 .zst 压缩会话），mtime 保留；备份落入已删 tempdir 损失。
  guard 收紧为仅 CODEX_HOME/settings-override/tempdir 判定。附带发现另有
  测试在 15:02 写真实 config.toml（非本次引入的隔离问题，待查）
- 验证：lib 3106/0 败；真机终态=设计产物（会话已全部可见）

## 2026-11-05 15:45 — 会话修复两段化（启动路径不再被 880MB 文件改写卡住）
- 问题：用户报告桌面端开会话后近 2 分钟"后台在切换"。证据：beta 日志
  14:59:26 归桶日志（DB行=115 文件=0 不可改写=9）；~/.codex/sessions
  约 880MB、106 个 .jsonl.zst——同步文件改写在 Live 写入路径内
- 修法（对齐 magpie RelabelCodexThreads/putThreadTables 的快慢分层）：
  - repair_codex_sessions_inner(background_files) 两段化：
    同步段=兜底表+DB 行（毫秒级，做完会话即可见可恢复）；
    后台段=rollout 文件 meta 改写（纯归一化，spawn 线程 + FILE_LOCK
    try_lock 让位，活跃窗口开跑时重算，结果只记日志）
  - move_set 扩到 rollout 文件首行 meta 的 provider（补 DB 没覆盖的
    实态，堵"压缩包仍写第三个名字"的释放接管漏洞）
  - 服务层三处调用点全部切 _background_files 变体；同步版 #[cfg(test)]
    仅测试用；outcome 加 files_pending
- 测试：新增 repair_background_variant_defers_files_but_moves_db_and_tables
  （断言 files_pending/DB已搬/兜底表已写/后台最终改写文件）
- 验证：lib 3107/0 败；clippy 回到基线 14（清掉我引入的 2 个）；
  f0edb4c0 已提交；beta 15:40 重启新二进制、15721 监听、接管恢复
- 待验证：用户开桌面端应零等待——会话经 DB+兜底表已可见，文件改写
  在用户无感的后台完成

## 2026-11-05 19:05 — 阶段A（第4轮报告 D1/D3）+ 阶段B（§5.10 r3 模型列表探测）
- 阶段A 已提交 1063032b：route_signals 删 SLOW_ABS_MS、is_slow 只剩相对
  阈值（>3×同模型最快 且 >30s）；codex.rs 加 effective_outbound_model；
  provider_router/forwarder 的尝试记录/休息键/首包信号全部按实发上游
  模型归因（rd/别名→成员实发模型）
- 阶段B（§5.10 r3，对齐 magpie internal/gateway/rest_probe.go）：
  - probe.rs 全量重写：删主动流式对话探测（/responses input:"hi" 消耗
    额度那套），改为只对"整条线路休息（model=None）+ Upstream5xx/
    Transport/FirstByteTimeout + 非 RetryAfter/ResetsAt"排程探测
  - 探测请求 = services/model_fetch::fetch_models（GET models 列表，
    不耗额度），20s 超时；阶梯 1→2→5→10min 之后保持 10min；休息结束
    前 30s 内不探（probe_before + REST_MARGIN）
  - 探测成功只清该 lane 级条目（且仅在 until 未变=同一条休息时清，
    对齐 magpie probed()），不碰按模型条目；解除记入 lifted
  - 防反复：lifted 后 30min 内同 lane 又休息 → missed，真实请求成功
    （forwarder record_success_result → probe_state.note_real_success）
    前不再探；休息换新（until 变）重置阶梯；stale 计划自动清
  - 不探：OAuth 策略（CodexOAuth/XaiOAuth/GoogleOAuth/GitHubCopilot）
    + auth_binding ManagedAccount（magpie 不探订阅账号）；分组行不会在
    休息表；慢档不进休息表→结构性不探
  - route_signals 删 probe_first_byte EWMA 全套（record_probe_first_byte/
    probe_first_byte_avg/effective_first_byte + provider_router 排序兜底）
    ——§5.10 r3：探测不产生速度样本，快慢只由真实请求判定
  - 路由页/快捷栏休息徽标 title 追加"后台检测中，下次 HH:MM"
    （probeHint，zh/en；RoutingViewRow.probe_next_epoch ←
    probe_state.next_probe_epoch）
- 测试（§5.10 指定全部存在且通过 + 增补）：
  probe_only_for_transport_class_rests、probe_uses_model_list_not_chat
  （TCP 桩断言 GET */models、无 /responses /chat/completions）、
  probe_steps_1_2_5_10_minutes、probe_success_clears_only_lane_rest、
  probe_miss_stops_until_real_success、slow_lane_never_probed、
  probe_skips_oauth_and_managed_providers
- 验证：lib 3117/0 败；clippy 基线 14；vitest 233/19；tsc 干净；fmt 已跑
- 阶段B 提交：待本次 commit（信息含 §5.10）
- 下一步：文档3 T0 分组成员 {lane,model,effort} 结构

## 2026-11-05 19:20 — 文档3 T0：分组成员 {lane,model,effort?} + 实发归因
- 存储：poolMembers 兼容混排——裸字符串（旧格式/未指定）与
  {"lane","model"?,"effort"?} 对象；写回时未指定成员仍存裸字符串
- route_pool.rs：PoolMember/pool_members()/pool_member_ids()、
  ROUTE_MEMBER_KEY="routeMember" 运行时戳（expand_pool 打进成员克隆）、
  member_model_override/member_effort_override 读取、member_to_json、
  nearest_effort（移植 magpie EffortRank/Aliases/NearestEffort/fitEffort
  语义：档序 none<minimal<low<medium<high<xhigh<max<ultra>、别称
  light→low/extra_high→xhigh、ultra→max 拟合、并列取高、未知 want/空表
  原样透传）
- 选路：expand_pool 迭代 PoolMember→克隆打戳；codex.rs
  effective_outbound_model 加成员模型第一优先分支（全应用类型）
- 转发：effort 在转换前注入 mapped_body.reasoning.effort（仅
  codex/grokbuild——Responses 规范位，chat/anthropic 转换各自映射）；
  model 在 rd/ 别名改写后最终覆写 request_body["model"]（仅带 model
  字段的形态，gemini URL 内嵌模型不动）；outbound_model 经 filtered_body
  刷新自动取成员模型 → 尝试记录/休息键/首字节信号全部按实发归因
- 命令层：update_route_pool 参数 member_ids→members，PoolMemberArg
  untagged 兼容裸 id/对象；add_relay_group_to_pool 用 PoolMember 追加；
  RoutePoolMemberView +model/effort
- 前端：relay.ts PoolMemberView/PoolMemberInput 类型、members 参数名；
  RoutingPage 成员增删回传完整 {lane,model,effort} 保规格不丢
- 测试 17 个相关全绿：混排解析/回写格式/戳读写/nearest_effort 全分支/
  expand 打戳归因/转发桩验证 body.model 改写+attempt_record 记对
- 验证：lib 3123/0 败、clippy 基线 14、tsc、vitest 233/19、fmt
- 下一步：T1 模型强弱/便宜判断（§3.2 RelayModelInfo 有效输出价+tags）

## T1 完成（§3.2 模型强弱/便宜判断）— 待提交
- 新模块 services/model_strength.rs（对齐 magpie
  internal/provider/grouptemplate.go 的 strongest/cheapest/sizeOf）：
  - RatedModel{id, eff_out, tags, released} 排序视图；
    rate_relay_model: 有效输出价 = model_ratio × completion_ratio
    × group_ratio（缺省乘子按 1，model_ratio 缺失=无价）
  - classify(): strong=有效价降序（无价沉底）→非小名→新发布→id；
    cheap=有效价≤最强价 1/4（有价）∪ 小名模型（无价兜底，强模型
    自身小名时不充数）；vision/reasoning=tags 集合
  - size_of() 整词切分（gemini 不误判 mini；Nb 规则 ≤72b small
    /≤15b tiny）；is_chat_model 非对话词过滤（embed/tts/image…）
  - 无调用方，模块级 allow(dead_code)，T3 模板装配时接线
- 测试 5 个全绿：有效价排序/无价兜底/词切分/非对话过滤/倍率换算
- clippy 15（含预存量 forwarder.rs:4170 identical_blocks，非本次引入）
- 下一步：T2 规则引擎（§3.3：压缩/图片/推理强度/上下文，一轮内保持）

## T2 完成（§3.3 规则引擎）— 待提交
- 新模块 proxy/route_rules.rs（对齐 magpie gateway/rules.go +
  compacting.go + grouprule.go）：
  - RouteRule{use_lane,use_model,compact,images,effort(≥X/"on"),
    effort_max(≤X，要求显式强度),tokens(≥N)}——条件 AND，
    settings_config.poolRules 存取
  - 事实提取 facts_of：tokens=请求体字节÷4 与上轮上报
    input_tokens 取大；images 跨 Responses/Chat/Anthropic/Gemini
    形态；effort 读 reasoning.effort/reasoning_effort/thinking(→on)；
    compact 移植 magpie 词表（compactLead=2048，Codex
    "CONTEXT CHECKPOINT COMPACTION"、Claude Code/OpenCode/Pi/
    Gemini CLI/Qwen/Minis/Kimi）
  - TurnRuleStore：conv|pool → {lane,model,rule,at} 24h 内存记忆；
    同轮工具回传只沿用（规则改指不重判）；新一轮无论命中与否
    覆盖记忆（防旧轮误伤，magpie use==""→Held）；压缩请求独立
    匹配不写记忆；note_input 回写上下文下限
- 接线：RouteRequest+body；expand_pool 策略排序后应用规则
  （命中成员提首，其余保序）；handler_context 传 body；
  response_processor note_turn_input
- 存储：pool_rules() 读取；update_route_pool +rules 参数；
  sanitize_rules（use_lane 非空+至少一条件）；RoutePoolView+rules；
  命令层/前端 relay.ts RouteRule 类型与 rules 参数同步
- effort_rank 提为 pub(crate) 供 ≥/≤ 比较共用
- 测试 15 个新绿：条件单测 8 + 集成 7（提首/同轮沿用/规则变更
  失效/压缩独立/effort_max 模板形态/token 下限/新轮覆盖旧记忆）
- 验证：lib 3143/0 败、tsc 通过
- 下一步：T3 三模板+自动成组 rd/auto/<model> 界面（§3.5）

## T3 完成（§3.5 三模板 + 自动成组 + 路由页界面）
- 新模块 services/route_templates.rs（对齐 magpie grouptemplate.go 装配
  思路，数据源换成线路模型目录）：
  - collect_lane_catalogs：按队列顺序取线路模型——中转线路经
    relay_group_of（universal-<app>-relay-<group>[-kN]→分组名）查
    RelayGroupModels；其他线路读 settings_config.modelCatalog.models
    （supportsImage/reasoningLevels→tags）；路由分组不计为线路
  - model_index：同模型多线路取最低有效价为模型代表价；
    cheapest_lane 同口径选线（价平按队列序）
  - build_templates 三卡片（不写死模型名，全用 T1 classify）：
    * smart 难题给强模型：[最强@最廉线, 最廉@最廉线] +
      规则 compact→cheap、effort_max=medium→cheap、
      （强模型独有 vision 时）images→strong；无便宜/无对话模型→置灰点名
    * thrifty 便宜优先：[cheap1@最廉, (异线 cheap2), strong 兜底] +
      规则 effort≥high→strong；置灰同理
    * steady 永不卡住：≤3 条线路各取自身最强；<2 条→置灰"需要两条以上线路"
  - TemplateSpec：kind/name/preview/rulesSummary/members(JSON 视图)/rules/
    disabled；member_specs(serde skip)供 apply 直写
  - 自动成组 rd/auto/<model>：auto_group_models（≥2 队列线路提供同模型，
    大小写归一以首提供者为准，非对话模型排除）；
    reconcile_auto_groups 建/改/删+入队；POOL_AUTO_KEY=poolAuto 标记；
    用户同名组不动；update_route_pool 用户路径 clear_auto_flag（改过变普通组）
  - RoutePoolView+auto；入队语义同 update_route_pool
- 命令层（commands/failover.rs）：list_route_templates / apply_route_template /
  sync_auto_groups / get|set_auto_groups_enabled（settings 键
  route_auto_groups:<app>，默认开）；lane_catalogs 中转目录失败降级为空
  不阻塞预览；lib.rs 已注册
- 前端（RoutingPage + relay.ts + quota.css + zh/en locales）：
  - 路由页加载即 sync_auto_groups→listRoutePools；高级区"自动创建路由组"
    开关（关闭即清全部自动组）；分组名旁"自动"徽标
  - rd-tpl-row 三模板卡片：名称/预览/规则摘要或置灰原因(橙)/添加/先编辑
    （应用后直接进入编辑态）；置灰禁用按钮
  - 成员 chip 显示 线路·模型@强度
- 测试 9 个新绿：-kN 尾缀/能力标签推导/目录采集(队序+中转+跳过池)/
  自动组候选(≥2+大小写+非对话)/三卡片装配/置灰/reconcile 建改幂等/
  陈旧删+用户编辑保护/同名用户组不动
- 验证：lib 3152/0 败、fmt 净、clippy 13（低于基线14，顺手修
  rest-rebuild HashMap 复杂类型/meta 初始化/8参 update_route_pool allow）/
  tsc 通过
- 无 T4：模板无意图规则、无分类器、无额外请求（目录采集只读 DB+已缓存中转模型）
- 下一步：T5 决策记录显示命中规则（§3.6）→ T6 路由页按 §3.7 改版

## T5 完成（§3.6 决策记录：命中规则可观测）
- route_why 链路：expand_pool 规则命中/同轮沿用生成说明串 →
  RoutePlan.route_why → RequestContext → log_usage_internal →
  RequestLog.route_why → proxy_request_logs.route_why 列
  （schema v21 add_column_if_missing + 两处建表补齐）→
  RecentRequestView.routeWhy → 前端可展开"为什么"行
- 命中说明含规则条件描述（describe_rule_cond：压缩/图片/强度≥≤/
  tokens≥N）与目标成员；同轮沿用单独标注；无规则命中为 NULL
- 修复：新建库走 CREATE TABLE 原样路径（两处分），迁移臂不跑——
  route_why 列同步加进 v0 建表与主建表，12 个测试失败清零
- 测试：route_why_records_rule_hit_and_turn_reuse（命中记 why +
  同轮工具回传记沿用 why + 无命中无 why）
- 验证：lib 3153/0 败、fmt 净、clippy 13 ≤ 基线 14、tsc 通过
- 下一步：T6 路由页按 §3.7 改版（最后一个任务）

## T6 完成（§3.7 路由页改版）— T0–T6 全部交付（T4 按 M1 暂缓）
- 结构按 §3.7.2：顶部"当前：线路·模型·首字节(+回答中)"+"为什么：命中
  说明/没有命中规则按顺序选路"（recentRequests[0]+线路行首字节）→
  路由组 → 线路 → 最近请求 → 底部"高级"（策略+最多尝试线路数+
  首包超时+自动成组开关，新绑 get/update_proxy_config_for_app）
- 分组卡：锁定态显成员链"线路·模型@强度 → …"+规则行"条件 → 成员"
  （无规则显"按成员顺序使用"），策略名/术语只在编辑态；
  编辑态成员行=线路+模型+推理强度三下拉（新命令 list_lane_models
  供模型目录，无目录线路退化为文本框）+↑↓排序+×；
  规则块=可读行+逐条删除+新增（条件下拉 5 种+成员下拉）
- 模板卡片收进"从模板开始 ▾"按钮（§3.7.3）
- 线路行：状态文字内联"可用/休息至 HH:MM（中文原因）·后台检测中
  下次 HH:MM"+[立即重试]；首字节/倍率/今日/成功率全带标签，
  无数据显"暂无数据"；restClass_* 10 键映射 FailClass 中文标签
- 最近请求：每行可展开 §3.7.6 四步（请求→组/线、规则、线路、
  结果+实发模型）；rd/<名> 解析回分组名
- 测试：routingPage 14/14（新增：锁定成员链+规则行/四步展开/
  从模板开始）；MSW 补 T3 遗留 4 命令+新 3 命令桩
- 验证：lib 3153/0 败、vitest 236/0 败、fmt 净、clippy 13 ≤ 基线、
  tsc+prettier 干净
- T4 意图分类器按 M1 不做；文档 3 任务书 T0→T6 全部完成

## 2026-11-06 会话自愈：页面级 pending → 共享 refresh 路径
- 目标：任何 relay 查询拿到 session_refresh_pending 都触发共享续期，
  不再只靠 models/groups（beta 日志实证 18min 拉不到数据的窗口期）
- 实现（useRelaySession）：
  - QueryCache+MutationCache 订阅 'error' action → relayErrorKey=pending
    → requestHeal()（healPending 串行化 + 30s 冷却闸门）
  - refreshAccount 成功后 invalidateQueries(refetchType:active，
    排除自身 account)→激活查询静默重取恢复
  - 冷却闸门防死循环：refresh 后重取仍持续 pending 说明救不活，
    30s 内不再自动重试（页面错误 UI 照常）
- 测试坑（fixture bug 非实现 bug）：wrapper 每次渲染 new
  QueryClient → rerender 换 client，observer 钉在旧 client、
  订阅迁到新 client → 事件错位。修：useState 初始化器稳住 client
- 回归：groupRouting.test.tsx 页面级 pending → heal → refresh →
  重取恢复（go 闸门等挂载 refresh 落定，无竞态）
- 验证：vitest 237/237（含 App.test.tsx 持续 pending 不再死循环）、
  tsc+prettier 干净

## 2026-11-06 会话自愈：页面级 pending → 共享 refresh 路径
- 目标：任何 relay 查询拿到 session_refresh_pending 都触发共享续期，
  不再只靠 models/groups（beta 日志实证 18min 拉不到数据的窗口期）
- 实现（useRelaySession）：
  - QueryCache+MutationCache 订阅 'error' action → relayErrorKey=pending
    → requestHeal()（healPending 串行化 + 30s 冷却闸门）
  - refreshAccount 成功后 invalidateQueries(refetchType:active，
    排除自身 account)→激活查询静默重取恢复
  - 冷却闸门防死循环：refresh 后重取仍持续 pending 说明救不活，
    30s 内不再自动重试（页面错误 UI 照常）
- 测试坑（fixture bug 非实现 bug）：wrapper 每次渲染 new
  QueryClient → rerender 换 client，observer 钉在旧 client、
  订阅迁到新 client → 事件错位。修：useState 初始化器稳住 client
- 回归：groupRouting.test.tsx 页面级 pending → heal → refresh →
  重取恢复（go 闸门等挂载 refresh 落定，无竞态）
- 验证：vitest 237/237（含 App.test.tsx 持续 pending 不再死循环）、
  tsc+prettier 干净

## 2026-11-06 第5轮偏差报告 D1-D4 + S1 八项测试
- 对象：caf2c944 之后的仓库（上轮验证在外部副本跑的）
- D1：provider_service.rs:483 requires_openai_auth 断言改
  Some(false)（5685140d 行为正确，第三方线路走官方登录流会卡死）
- S1-2：affinity.rs 容量淘汰 max_by_key→min_by_key（LRU）
- S1-3：unrest_provider → rest_table.clear_provider（清线路全部
  休息条目含模型作用域 + 慢启动计数）
- S1-4：限流沉底 apply_rate_limit_ordering 移到 apply_affinity
  之前（否则亲和被限流覆盖）；从 apply_rest_ordering 内摘除
- S1-6：preserve_foreign_toml_fields_from_existing_config 替代
  原仅 mcp_servers 的保留——管理键集合（model_provider/model/
  model_reasoning_effort/openai_base_url/experimental_bearer_token/
  base_url/mcp/model_catalog_json/web_search + model_providers 内
  relaydesk/relaydesk-official）以投影为准，其余外来键（plugins/
  marketplaces/skills/notify/mcp_servers/用户 provider 表）并集保留
- S1-7：get_provider_request_counts_today 改用
  local_day_start_epoch()（chrono Local 零点），不再用 SQLite
  UTC 'start of day'
- S1-8：RoutingPage laneDataStale（lastUsedAt>24h）→ "无近期数据"
  替换首字节/成功率读数并抑制"较慢"徽标；zh/en 键 noRecentData
- 测试名全对齐简报：is_slow_relative_only（改名）、
  affinity_lru_evicts_least_recent、unrest_clears_model_scoped_rests、
  rate_sink_does_not_override_affinity、
  alias_attempt_records_upstream_model、
  takeover_preserves_foreign_toml_tables、
  restore_preserves_foreign_toml_tables、today_count_uses_local_day
  + routingPage.test.tsx S1-8 断言
- 验证：cargo test --lib 3160/0；cargo test --test '*' 105/105
  （含 D1 原失败用例）；vitest 238/238；fmt 净；clippy 13=基线；
  tsc+prettier 干净
- 待办：用户 beta 真实流量验收（>1h 使用、rd/难题给强模型
  medium+xhigh、停用/恢复一条线路、接管/切换/重启后查 Codex
  配置）→ 出第 6 轮报告，未做不算交付

## 2026-11-06 17:30 — 「本机数据暂时无法打开」实锤 + sync_failed 可诊断化 37a444a3
- 现象：用户启动 ~/Applications/RelayDesk.app（正式版 v3.24.1，SCHEMA_VERSION=19）→ 恢复屏
- 根因（一手）：~/.relaydesk/logs/relaydesk.log 17:03:50「数据库版本过新（v20）」；~/.relaydesk/relaydesk.db 于 11-04 19:56 被 schema-20 二进制迁移（bare target/debug 无 RELAYDESK_CONFIG_DIR 落错目录，同 11-04 事故模式）
- 处置：备份至 backups/db_backup_*_v20_predowngrade.db → `PRAGMA user_version=19`（v20 纯增量：+proxy_attempt_logs 表 +attempts 列 +超时默认值收敛，v19 可安全忽略）→ 用户点「重试」即恢复
- 版本矩阵：release db=19 可开；beta db=v21 **只有 HEAD 构建能开**——Oct 31 的 RelayDesk Beta.app（schema 20）现在也会弹恢复屏，beta 只能走 pnpm dev:beta 或重新打包
- sync_failed 爆发排查：beta 日志 11-04 20:41/22:18、11-05 14:13/17:03 共 ~50 次，原始 message 均为裸 "relay.sync_failed"=client.rs:688 groups() 两源全灭路径；底层错误只写 debug 不可见。**已排除系统代理**：auto_proxy_bypass_until=11-04 19:33 之后再未更新→无新传输层 strike
- 修复（37a444a3）：groups() 全灭时上抛首个非鉴权错误 → 命令层映射精确键（429→rate_limited、5xx/传输→network）且 WARN 落原始报文；auth_error 优先不变（保 refresh_pending 救活链）；双 200 空 payload 仍 sync_failed 但新增 WARN 标注
- 验证：relay::client 11/11（+2 新测试）、relay::* 86/86
- 待办：下次 sync_failed 爆发看 WARN 里的原始报文定位真因（候选：站点 5xx/429、`success:false` 信封、DNS/超时）；global_proxy_url 无前端入口、无「直连」表达——如坐实代理问题再补

## 2026-11-06 19:10 — 路由页 magpie 式收敛 0827db22
- 需求：路由页只显示"当前启用路由的信息"，未启用 agent 的路由信息不显示（用户嫌挤：9 个 auto 分组卡 + 12 行队列表 + 高级区全展开）
- 落地：OFF 卡=开关+「当前：线路」一行+折叠「路由管理」；ON 卡=状态条+状态行+线路 chips 条（就绪/休息/回答中/当前四态，tooltip 带明细）+最近请求+折叠管理区；最近请求只在启用态渲染；i18n manageRouting/currentLane
- 实现细节：`<details class="rd-manage">` 包 desc+分组块+队列表+加入队列+高级；chips 复用 restUntilLabel/laneStateReady/poolBadge 键
- 验证：routingPage 18/18（+OFF compact 行/管理折叠/chips 三测试），vitest 241/241，tsc+prettier 净
- 坑：lane chips 使线路名在页面出现 3 次（chip/队列行/最近请求）→ 测试断言改 getAllByText

## 2026-11-06 19:40 — 路由页只渲染启用路由的 agent 7ca039d8
- 用户原话："这个路由界面现在只显示使用路由功能agent...当我关闭codex路由，改用claude路由，这个页面只有claude路由信息"
- 落地：RoutingPage 页级维护 enabled map（get_auto_failover_enabled ×4），顶部紧凑启用条（启用路由 + 每应用 checkbox，grokbuild→Grok 显示名修正）；只有 enabled[app] 的 AppRoutingCard 才挂载——未启用 agent 连卡都不渲染，连带 syncAutoGroups 等挂载副作用也不再跑（减少莫名分组来源）
- 卡内故障转移 checkbox 与 OFF 紧凑行删除（启用条是唯一开关）；view 拉到 failoverEnabled=false（如托盘关闭）→ onDisabled 回调自摘卡
- i18n: enableRouting/routingNoActive；CSS .rd-enable-strip；删 .rd-route-off
- 测试：mock get_auto_failover_enabled 按 app 返回；"toggle"/"backend error"改走启用条；"hides queue management"改断言零卡片+空态提示；"failover-off card"改断言只有 Claude 标题。routingPage 18/18、vitest 241/241、tsc+prettier 净

## 2026-11-08 00:45 — beta「数据经常down」根因：过期 Beta.app 二进制
- 现象：用户报「beta版本数据经常down，每次都需要将数据重新拉起来」，截图=「本机数据暂时无法打开」(db_version_too_new 恢复屏)
- 已确认事实：
  - beta log 两次同一模式：`21:47:02 Nov7` 与 `00:37:20 Nov8` —— `=== RelayDesk v3.24.1 started ===` 紧跟 `数据库版本过新（v21）`；00:38:19 用户退出
  - 同日志 `21:52:08` dev:beta 进程（target/debug，Nov 6 18:15 构建，含 87e41d2f→SCHEMA_VERSION=21）正常打开同一 v21 库 → 二进制新旧是唯一变量
  - `~/.relaydesk-beta/relaydesk.db` user_version=21；源码 SCHEMA_VERSION=21；`~/.relaydesk` v19 正常
  - 肇事二进制=`target/release/bundle/macos/RelayDesk Beta.app`（10-31 14:21 打包，schema≤20，早于 v21 迁移 87e41d2f）；~/Applications 只有生产版 RelayDesk.app
- 根因：用户平时双击的是 10-31 打包的 Beta.app（读 beta 数据目录、只支持 schema≤20），库被新版迁到 v21 后每次启动必进恢复屏——「每次都要重新拉数据」即重复此循环；恢复屏若选从备份恢复也无效（备份同样会被判过新）
- 处置：`pnpm build:beta` 从 HEAD 重打 Beta.app（构建中），打完后同路径覆盖——Dock/Finder 入口不变
- 连带：今晚日志另见 `relay.session_refresh_pending`（中转站模型目录不可用→非中继降级）与上游 60s 首包超时若干——保存凭据半死状态仍在，等用户重新登录
- 待办：构建完成后验证新 Beta.app 能开 v21 库；U1/U10 仍待开发

## U12 首包超时吃满预算、不换线 —— 完成（commit 46fba531）
- 根因1：failover 关 → handler_context 把三个超时清零 → fb=0 → first_byte_budget=attempt_budget≈599s + max_attempts=1。
- 根因2：hyper raw-write send() 用 non_streaming_budget 封顶，等响应头吃满预算。
- 修法：failover 关仍传配置 fb；hyper 流式走 first_byte_budget；fb×后续尝试数预留+均分兜底；
  同线路+模型连续 2 次首包超时 → 按模型休息（first_byte_counts，成功清零）；
  模型过滤/熔断/休息剔除原因并入 route_why；>8MB 请求体记大小+图片数。
- 决策：reserve=fb×later_attempts 配 fair_share=remaining/(later+1) 兜底——旧 time_budget 测试语义更新为「预算内每家最多试一次」。
- 验证：lib 3167 全过（新增 5 测试），clippy --lib 13 = 基线。

## 2026-11-10 — Codex 桌面端"模型提供商不匹配"修复 + config 丢段疑点
- 根因(一手验证)：官方 Codex 组件(ChatGPT.app app.asar) ThreadProviderBlock——后端比对线程 session_meta 的 model_provider(key) 与 config.toml 当前 model_provider；不匹配即 block，匹配按 key 非 name
- 证据：app.asar 内 zod 结构 {type:"modelProviderMismatch",modelProvider,currentModelProvider}；rollout session_meta 记录 key；本地 sqlite 无 provider 列
- 修复已执行：~/.codex/config.toml model_provider→"magpie"，[model_providers.magpie] 重指向 127.0.0.1:15721(Beta)+PROXY_MANAGED；原 magpie 远端保留为 magpie-remote；19 个本地 rollout 的 model_provider relaydesk→magpie(sed)；备份 config.toml.bak-provider-unify + /tmp/rollouts-backup-provider-unify.tgz
- ⚠️ 疑点待查：当前 config.toml 仅 21 行，Nov3 备份 bak-rd 含 notify/5个plugins/mcp_servers.node_repl(browser+computer-use 驱动段)全部丢失——疑似 RelayDesk 写 config 时丢未知段(write_codex_provider_live_with_catalog 重建路径)，未定论谁删的
- 产物洞察：provider key 是线程粘性的载体——RelayDesk 接管应"继承旧 key"而非新增 key，可消除此问题类

## 2026-11-10 — 「本机数据暂时无法打开」第三次同构事故：已根治 + 新装规则
- 根因（与 v20/v21 同型）：dev/debug 与安装版共享 ~/.relaydesk-beta；今天 17:47 构建的 target/debug/relaydesk（含未提交 v23 schema）18:19 迁库到 v23 → 11/8 01:00 打包的安装版（schema=21）被挡（beta 日志 20:37-40 四次 WARN）
- 处置：pnpm build:beta 从当前树重打（schema=23 含未提交 reasoning_effort 工作树，cargo check 净）→ rm 旧 ~/Applications/RelayDesk Beta.app + 新包覆盖安装；杀掉挡在恢复屏的旧进程 23603；全盘 mdfind 仅剩 2 份（~/Applications 新装 + target 构建产物豁免）
- 根治（结构性）：①config.rs 新增 default_data_dir_name()——debug_assertions && !test 的二进制默认落 ~/.relaydesk-dev，防裸 debug 二进制再污染任一正式数据目录（覆盖 Nov6 落错 .relaydesk 事故型）；②package.json dev:beta 改 RELAYDESK_CONFIG_DIR=$HOME/.relaydesk-dev；③已 cp -R .relaydesk-beta → .relaydesk-dev 为在跑的 dev 会话保留数据集
- 新立规则（已写 AGENTS.md "RelayDesk Beta build/install rules"）：每次 Beta 新构建安装后必须删除旧版本，本机不留不可用的旧 .app（~/Applications、/Applications、Desktop、Downloads 全扫；target/ 构建产物豁免）；dev 二进制永不指向 .relaydesk-beta/.relaydesk
- ⚠️ 注意：本修复的 config.rs/package.json 改动与另一会话未提交的 v23+reasoning_effort WIP 混在同一工作树——提交时注意归属
- 待办：用户重开 Beta 验证 v23 库正常打开、数据完整

## 2026-11-10 — Launchpad 双图标清理 + 规则修正
- 用户控制台显示两个 RelayDesk Beta + 两个 RelayDesk：target/release/bundle/macos 下的两份构建产物被 Launchpad 索引成可启动项（上次事故肇事路径即此）
- 已删：target/.../RelayDesk Beta.app（新构建副本，与安装版同源）、target/.../RelayDesk.app（10-29 陈旧 schema19 构建）、对应 dmg；全盘仅剩 ~/Applications 两份（Beta 新构建 + 正式版）
- 规则修正（AGENTS.md）：target/bundle 不豁免——Launchpad 会索引并被启动；安装后须删 bundle .app+dmg

## 2026-11-11 13:55 — Claude opus-5.5 上游 503：瞬时故障已自愈，不换渠道
- 现象：NetProbe 报 Claude 中转站日志尾部 80 处错误（HTTP 503 server_error)，用户桌面端持续重连
- 已确认事实(一手):cli-diagnostics.jsonl 显示 `claude-opus-5-5` 请求 04:34-04:39 连续 503(nginx,api_error server_error);04:39 后 16 分钟零新增
- 探活(同模型 max_tokens=1,顺序单次):opus5.5-Kiro(当前)→200 已恢复;claude-pro→200 健康可作备胎;claude-test→429 日配额耗尽今日不可用
- 结论：中转站上游渠道瞬时故障（~15 分钟），非本地网络/代理问题，已自愈不切换
- 验证:POST /v1/messages claude-opus-5-5 三 token 各一次(非登录请求,间隔 2s)
- 待办:若 503 复现→切 `universal-claude-relay-claude-pro`(写 ~/.claude/settings.json env + DB is_current,或 UI 一键切换)

## 2026-11-13 — R1 自动启用路由（简报 20261113，三项第 1 项）
- 目标：删路由勾选条；接管+≥2 启用线路自动切换；≤1 自动关+说明行；绝不顺带接管；高级区加「暂停自动切换」
- 已确认事实：`Provider` 无独立 enabled 字段，队列成员=启用线路；`auto_failover_enabled` 列消费面广（router/handlers/response/tray/relay-service），选择保留列但读路径统一改派生
- 决策与理由：`db.failover_active(app)` = `proxy_takeover_enabled && !failover_paused && enabled_lanes≥2`；`enabled_lanes` 把队列里分组格展开为成员数（与 effective_lanes 同口径）。plan() 三分支：不可转移 current→无条件单路由；active→队列展开；单线路→走队列那一条（尊重分组模型过滤）；其余→current。「新线路自动入队」门槛=proxy_takeover_enabled（入队是凑数机制本身，不能依赖派生计数）。暂停走 settings 键 `failover_paused:{app}`（新键默认 false，不复用旧列防反转语义）
- 验证：provider_router 65/65 + 新 4 测试（auto_on_2lanes/auto_off_1lane/never_takes_over/pause_freezes）；lib 3179/3179；vitest 246/246（routingPage 23 个按 R1 重写：no_enable_strip/untaken_one_liner/takeover_entry/pause_checkbox/paused_status/auto_off_notice）；tsc+prettier 净；clippy lib 12=基线
- 待办：commit R1（单独提交）→ R2 模型自动匹配（裸模型→用户分组→派生自动组；sameModel 归一；自动组不入库+v24 迁移删 poolAuto；rd/auto/旧别名兼容；模型列表去重）→ R3 路由页四折叠分区重做

## 2026-11-13 03:35 — R2 模型自动匹配 + 自动组派生化（简报第 2 项）
- 目标：裸模型名→先用户分组后派生组；sameModel 归一；自动组不入库；rd/auto/ 旧别名等价裸模型；模型列表无 rd/auto 且去重；分组无队列概念；目录失败用 last-good 缓存
- 决策与理由：plan() 在 taken_over && !paused 下先 find_pool_for_model（成员 model 戳归一命中，或无戳+线路目录提供；组名序取靠前）→命中整组 RouteSlot::Pool；否则 enabled≥2 时 offered lanes→派生 Pool 格；rd/auto/X 先按全名找用户组再剥 auto/ 当裸模型（eff_req 覆写 request_model 贯通模型过滤/休息键）。offered_model_ids = 中继组目录(读 relay_models_cache settings 键) ∪ modelCatalog ∪ settings.model ∪ env.*MODEL ∪ codex_upstream；空目录=不提供（严格）。lane_catalogs 成功写缓存、失败读缓存，catalog_complete = 缓存非空亦算完整。forwarder 在 rd/ 改写块前剥 rd/auto/ → 实发裸模型
- 落点：v24 迁移删 poolAuto 行+全部分组出队（json_valid 守卫）；update_route_pool 去入队逻辑；命令层 add_to_failover_queue 拒分组（DAO 保持宽容，存量/测试可写）；空队列自动入队过滤 is_route_pool；tray current=pool 时跳过入队；sync_auto_groups/get|set_auto_groups_enabled 三命令删除+前端删开关
- 已确认事实：RelayService::models 无缓存每请求走实时 API（不能用于选路）；meta.providerType=route_pool 在 meta JSON 列
- 验证：lib 3182/3182（新 6 测试：bare 模型两线路命中/用户组优先写 why/rd_auto 同候选/不落库/缓存驱动/迁移删自动组）；集成 12 目标绿；vitest 246/246；tsc+prettier+fmt 净；clippy lib 12=基线
- 待办：commit R2 → R3 路由页四折叠分区重做 → R4 Jev（已排进同简报）

## 2026-11-13 03:44 — R3 路由页四折叠分区重做（简报第 3 项）
- 目标：每应用一卡、卡内 4 折叠区（最近请求/线路/路由分组/高级）；同站 ≥3 线路折一行；删冗余；默认可见交互 ≤12
- 决策：折叠态存 localStorage `relaydesk.routingFolded.<app>`（recent/lanes 默认开，pools/advanced 默认关，`lane:<group>` 折叠默认 true）；线路区只渲真实线路（滤 poolMembers 行）；relayGroupOf 前端同后端口径 `universal-<app>-relay-<g>[-kN]`；reorder 模式才显 ↑↓✕ 且禁用折叠；分组删除收进编辑模式；策略说明只在高级区出现一次；「从模板开始」上 summary 行
- 删除：lane chips 条、rd-manage 大折叠、展示态「没有规则」、分组·xxx/账号徽标悬停提示、最近 HH:MM 徽标、stat title 悬停
- 验证：vitest 248/248（重写 5 旧测+新 5 测：routing_card_sections_collapsible/group_list_user_only/no_rule_line/lanes_fold_at_three/rest_reason_inline）；tsc+prettier 净
- 待办：commit R3 → R4 Jev 决策服务

## 2026-11-13 04:20 — R4 Jev 决策服务（简报第 4 项）
- 目标：单独配置决策服务（jev/vercel/bailian/custom，只填 key+模型，默认 jev-latest）；每轮一次问意图+推理强度；短延续带上一轮上下文；<0.4 不采用；默认 8s 超时；失败/超时静默照原路由；先脱敏（失败不发）；用量单计；分组上显示失败原因；最近请求显示判断结果
- 落点：`services/decider.rs` 新模块（照搬 magpie decide.go+classify.go：SURE_MIN=0.4、KEEP=10min 同消息缓存、REST=30s 失败冷却、levelled 每意图集一次、PRIOR_CAP=1000、MSG_HEAD/TAIL=3000/1000、turns 轮缓存）；`DecideScope{intents,want_effort}`；settings `decider:{app}`；命令 get/set_decider_config + decider_usage_count
- 接线：handler_context 在 plan() 前 decide()（scope 由所有分组规则的 intent ∪ 成员 effort=="auto" 收集；无 user 文本请求不发）；verdict→RouteRequest；facts.intent 注入 route_rules；expand_pool 把成员 auto 档解析为 verdict.effort（无判断→None=跟随请求）；verdict_note → route_why 前缀进最近请求；RoutingView 加 deciderConfigured/intentFailure
- 前端：规则编辑器「意图是」条件（仅 deciderConfigured 时显示）；成员档下拉里加 auto；分组区显示 intentFailure 行；高级区决策服务表单（kind/地址[仅百炼&自定义]/key/模型）
- 修正：timeout_secs==0→DEFAULT 8s（原 max(1) 变 1s）；levelled 探测也计 usage；无 user 文本不发决策请求
- 验证：lib 3189/3189（decider 7/7：once-per-turn/失败冷却/<0.4 不采用/score→level/脱敏/用量单计/请求体形态）；集成 12 目标绿；vitest 248/248；tsc+prettier+fmt 净；clippy lib 13=HEAD 基线（临时 worktree 对比确认零新增）
- 待办：commit R4（单独提交；PRODUCT.md 保持未跟踪不带入）

## 2026-11-13 05:10 — 会话端选模型→组内成员自适应（用户指正后的语义修正）
- 用户指正：不是应用端卡用户选择（rd/<组>别名当主交互），而是「会话端选具体模型→路由自适应匹配分组内对应成员」；未启用路由时应用单一分组，桌面端选择器应暴露组内全部模型供自选（magpie codex-2/gpt-6-astra 式）
- 修正 1（成员级模型过滤）：expand_pool 在 request_model=Some 时排除「盖了别的模型戳」的成员（same_model 归一比较）；未盖戳成员=跟随请求透传保留（上游不支持由故障转移兜底，目录判定只用于分组选择不当成员级门槛——catalog 未知的自建组不被误杀）。request_model=None（rd/<组>整组别名）照旧全成员
- 修正 2（rd/<组>/<模型> 别名）：会话端组内模型自选——最长组名前缀命中（名/id 大小写不敏感），剩余段即钉选模型；有效请求按钉选模型评估（成员过滤/池模型模式/why 同口径）；未盖戳成员补打钉选模型戳→上游收到用户所选模型。rd/<组>整组、rd/auto/<模型>兼容不变
- 修正 3（组内模型进 Codex 目录）：CodexModelConfig.modelList 字段；apply_model_blocking 把 group_models 全量写入→sync_universal_to_app 经 to_codex_provider 产出 settings_config.modelCatalog→既有 live 投影写 relaydesk-model-catalog.json+model_catalog_json 指针（switch 测试已验证该链路）；与 Claude Desktop inferenceModels 全量下发同语义
- 修正 4（目录注入）：inject_route_pool_aliases 除 rd/<组> 外再注入 rd/<组>/<模型> 每盖戳成员模型（同模型多成员去重、未盖戳不出条目、display="<模型> · <组>"）；自动组仍排除
- 前端：UniversalProvider.models.codex 类型加 modelList；CustomProviders 编辑保存保留 codex.modelList（对齐 claude「编辑保存不丢」语义）
- 测试语义变更：bare_model_prefers_user_group_member 期望 [a,b]→[a]（请求 astra 不再含 mini 戳成员）；新增 rd_pool_model_alias_pins_member_model（钉组+钉模型/未盖戳补戳/大小写/整组别名）+route_pool_member_models_injected_as_group_model_entries
- 设计要点：catalog 用裸模型 id 不用 <组>/<模型> 前缀——接管/直连两种模式上游都能识别；组内钉选经 rd/<组>/<模型> 显式别名；未盖戳成员不做目录严格判定（catalog 缺失≠不提供）
- 验证：lib 3191/3191；集成 13 目标绿；vitest 248/248；tsc+prettier+fmt 净；clippy lib 13=HEAD 基线
- 待办：commit（单独提交；PRODUCT.md 保持未跟踪）→ beta 实机验收（apply 分组后 Codex 选择器见组内全部模型；rd/<组>/<模型> 钉选落到盖戳成员）

## 2026-11-13 19:10 — 复验交接修复（状态摘要回归/测试隔离/quota.css/clippy）
- 背景：复验未过——未提交的路由条重构（删 loadSummaries 只靠卡片上报）造成状态摘要回归；routingPage 测试级联失败（localStorage 残留）；quota.css 6 处多余右括号；clippy 13>12
- 组件修复（RoutingPage）：恢复 loadSummaries（四应用 getRoutingView + 挂载时一次 + 30s interval + 手动刷新 + refreshing 旋转态）；保留重构的共享数据源——AppRoutingCard 5s 轮询与 refresh() 都经 onViewLoaded 上报 summaries；initialView={summaries[selected]} 切 tab 即时渲染。三个回归全覆盖：①四应用状态 ②首访流量自动选中 ③tab 状态不腐化
- 测试修复（routingPage.test）：beforeEach 清 relaydesk.routingApp；两个接管用例其他应用→emptyView（防自动选中切走面板）；untaken 用例先点 ChatGPT tab；renders a card→renders a tab + 点 codex 验证未接管提示/接管入口；新增 describe("status strip") 3 用例（全量摘要/流量自动选中/5s 轮询上报——fake timers 对挂载前已注册 interval 无效，用真实计时器+8s waitFor）
- quota.css：6 处 `));`→`);`（31/1030/1035/1126/1132/1150）+ prettier --write
- schema.rs:1796 doc_lazy_continuation：列表后续行补两格缩进 → clippy lib 12（≤12 门槛）
- 验证：lib 3198/3198；集成 13 目标绿；vitest 251/251（含 3 新状态条用例，轮询用例真实等 5s 验证上报链路）；typecheck/format:check 净；clippy 12
- 未提交项：HANDOFF-模型选择修复.md（交接文件）保持未跟踪

## 2026-11-24 01:50 — 路由页/全局 UI 打磨批次验收提交
- 背景：工作区有一批未提交的 UI 打磨改动（另一 agent 的 critique 修复），用户指示继续 → 验证后提交
- 内容：非今日请求带 MM-DD 日期戳（critique R2 P0：三天前 19:13 不再像刚发生）；线路行徽标移出名称 span（防超长省略截掉徽标）；最近请求显示 请求模型→实发模型 改写（routeModelRewritten）；failover-on 无当日流量时显示"今天还没有请求，最近一次 HH:MM"（routingStatusIdleToday）；缺耗时显示"—"+title 说明（durationMissing）；▸/▾ 换 ChevronRight+aria-expanded CSS 旋转；删分组确认框加 danger；apiKey 吊销→删除文案收紧；routingUntakenShort 未转发→未接入
- 新增 tests/relaydesk/localeKeys.test.ts：扫描 src/relaydesk 全部字面量 t("key") 必须在 zh/en 存在（防漏键，曾出现菜单显示 "viewAccount" 原键）
- 验证：vitest 255/255（251+4 localeKeys）；typecheck/format:check 净；纯前端批次无 Rust 改动
- 未提交项：HANDOFF-模型选择修复.md（交接文件）保持未跟踪

## 2026-12-02 — 修 beta 實機 bug：failover 切線路後 Codex「模型不可用」
- 用戶報告：beta 已啟用模型但 codex 無法用——截圖 "This model isn't available" + api.openai.com 401
- 實機追查：接管生效（config.toml=relaydesk provider+15721+PROXY_MANAGED），目錄檔 11 模型在磁碟上，但 /v1/models 只剩 4 個 rd/ 別名、零實體模型。日志：15:43 apply gpt-fast 寫入 model_catalog_json → 16:08 請求 gpt-6.1-terra 首線失敗 → FO-001 切到「中轉站·fast不降智」→ 熱切換重寫 config.toml 時新供應商無 modelCatalog → 指標被整個刪掉 → /v1/models 空 → Codex 判模型不可用 → 回退預設 openai provider 直連 api.openai.com → 無 OPENAI_API_KEY → 401
- 根因（結構性）：modelCatalog 掛在「當前供應商」上——attach_codex_model_catalog_from_provider 只複製 provider.settings_config.modelCatalog，無鍵時塞 {"models":[]} → 投影層見空目錄刪 model_catalog_json 指針。failover 切到無目錄線路 = 目錄全滅
- 修法（proxy.rs）：apply_codex_takeover_fields_for_provider 加 db 參數；attach_codex_model_catalog_from_provider → attach_codex_takeover_model_catalog 改為應用級並集——當前供應商宣告的富目錄條目 ∪ enabled_lanes（分組格已展開）∪ 路由池成員線路 ∪ 當前供應商自身的 offered_model_ids，按 normalize_model 去重。熱切換到任何線路目錄都不變（同一份並集）
- 語義影響：update_current_codex_provider_refreshes_and_clears_catalog_during_takeover 改名為 _refreshes_union_catalog_——舊期望「清映射→指標消失」過時：線路 TOML 釘的上游模型本身可路由（codex_provider_upstream_model 算 offered），清空宣告目錄後指標仍該留
- 新測試：codex_takeover_catalog_unions_all_routable_lanes（lane-a 宣告 model-a + 隊列 lane-b 供 model-b → 並集含兩者）
- 驗證：lib 3199/3199；集成 13 目標綠；fmt 淨；clippy 12（基線）
- 實機恢復路徑：beta 上做任何一次供應商切換/重 apply → live 重寫 → union 目錄+指標回填，無需手改 config.toml

## 2026-11-13 — 线路健康检查 + 分组目录自动 reconcile（本提交）
- 需求（用户 11-13 报障附带）：①模型中心每条线路实时状态（key 死活、目录可达性）；②中转站后台调分组后 RelayDesk 自动跟进——此前必须重启桌面端才刷新 model_list
- 根因回顾（实锤）：claude 5 个 key 全失效/反重力分组渠道全灭时 UI 无任何信号；universal 线路 model_list 只在启动 sync 时重建
- 后端：
  - `RelayService::models()` 成功后自动 `cache_relay_groups` + reconcile：universal 线路 model_list 按分组目录重建（`sync_universal_to_app`）；claude 3p profile 仅当 `relay_gateway_profile_applied()`（_meta.json appliedId 命中）才增量重发 inferenceModels
  - `check_group_health`（relay/service.rs ~L897）：浅测=线路 key GET /v1/models（空目录→empty=凭证死，无 key→noToken，网络错→unreachable）；deep=true 时逐模型 POST chat/completions（max_tokens=1）→ partial/modelsDead/ok
  - 命令 `relay_check_group_health` + `relay_check_groups_health`（命令层 require_account 取 base_url+token，分组→universal lane key 解析）；类型 RelayGroupHealth/RelayModelProbe camelCase serde
- 前端：
  - useRelaySession modelsQuery/groupsQuery 加 refetchInterval 60s（配合后端 reconcile = 分组变更自动物化，不用再重启）
  - ModelCenterPage 60s 自动 checkGroupsHealth → 每分组卡 name 区 HealthChip（dot+标签，noToken 不显示，detail+逐模型失败放 title）；Probe 按钮=深测（Activity 图标，checking 态脉冲）
  - i18n laneHealth{Ok,Empty,NoToken,Unreachable,Partial,ModelsDead,Checking} + laneProbe/laneProbeTitle zh+en
- 验证：cargo check 净、vitest 255/255、typecheck/format 净、clippy 12=基线、fmt 净
- 坑：relay_session 是 RwLock<Option<RelayAccount>>（走 require_account(state) 拿 base_url+access_token）；AppType 非 Copy（app.as_str() 须在 move 前取）；Provider::with_id=4 参
- 未验证：真实中继探针（beta 二进制是旧版）；探针成本=每模型一次 max_tokens=1 请求，用户点"实测"才触发

## 2026-12-02 — beta 打包 + 接管目錄實機驗證
- 驗收全綠：lib 3199、集成 13 目標、vitest 255、typecheck/prettier/clippy 12/fmt
- 打包包 RelayDesk Beta 3.25.0-beta.0 → ~/Applications 覆蓋安裝；target/release/bundle 的 .app/.dmg/.tar.gz 已清（AGENTS 規則）
- 實機驗證（18:51 首裝）：/v1/models 只剩 rd/ 別名、config.toml 無 model_catalog_json、目錄文件未重寫——union 目錄沒落地
- 加 [catalog-dbg] 探針重打包復現：attach 產出 19 模型、prepare 看到 modelCatalog、19:08 起指針+文件+23 條 /v1/models 全部就位，二次重啟穩定
- 18:51 空目錄未能完全定性：同代碼同數據，推測啟動競態（restore verbatim 寫與接管寫次序）或當時 DB 查詢瞬態——當前兩次重啟均正確。殘留風險：union 空時 attach 仍寫空 modelCatalog → 投影主動刪指針（fail-closed）；若有復發先查 attach 的 lanes 來源
- 新回歸測試 codex_takeover_catalog_covers_relay_lane_without_declared_catalog：真實線路 shape（auth+config、無 modelCatalog/頂層 model）下 union 必須收線路釘的上游模型
- 探針已撤（不進提交）；測試保留

## 2025-12-03 分組健康可視化補強（a2d4256b + 63dae965）

- check_groups_health 遍歷改為「目錄緩存分組 ∪ group_tokens 分組」——
  無 key 分組回 noToken，不再整行無狀態
- 分組卡徽標放開 noToken（灰點「未建 key」）；深測失敗模型在
  ModelPicker 下拉標紅「不可用」+ 觸發按鈕示警
- ModelPicker 新增狀態腳註：未實測→探測入口、已實測→
  全部可用/N 不可用、checking→旋轉指示；probes 非空才算 deepChecked
- 實測按鈕圖標+文字；noToken 點實測走 ensure_group_token 自動建 key
- 已裝 beta 63dae965（11:35）；~/Applications 舊包已替換、bundle 目錄已清

## 2025-12-04 探測體驗三修（fead317c）

- noToken 深測改 rd-probe-<ts> 臨時令牌（create_probe_token + 測後
  delete_token），不再走 ensure_group_token 留永久 key
- ModelCenterPage 淺測 merge：保留已實測分組的 probes +
  modelsDead/partial 狀態（修深測結果被 60s 淺測覆蓋）
- 分區頭「實測全部」按鈕：probeAll 逐組順序深測
- noToken 文案「未建 key」→「未实测」；picker hasToken prop 移除
- 已裝 beta fead317c（01:17）

## 2025-12-04 探測持久化 + 令牌泄漏兜底（f84506c2 + f29ba666）

- relay_health 進程內緩存（group→token+health），淺測 merge 回來——
  切頁不丟深測結果；probed_at 記錄實測時間
- 教訓：f84506c2 構建完忘了裝，用戶測的還是舊包 → 以後構建完成
  必須立即走 install 鏈（quit→ditto→清 bundle→open→lsof 驗證）
- rd-probe-* 殘留：let _ = 吞了刪除失敗 → 改 log::warn! +
  sweep_stale_probe_tokens（>5min 殘留自動清，並發探測不誤傷）
- 已裝 beta f29ba666（01:40）

## 2025-12-04 整體 debug 清理（03a7c976）

- rd-probe-<secs> 改 <millis>：同秒並發探測同名→id 取錯→先建令牌
  必殘留（修碰撞窗口）
- 刪 ModelCenterPage 前端 merge 層：後端按 access_token 歸屬過濾後
  已是單一真相源；前端 merge 會把舊帳號 probes 污染同名分組
- 刪 HANDOFF-模型选择修复.md（全部已提交）
- 重點複查：啟動 restore→takeover 為順序執行無競態；clippy 無
  dead_code；無調試殘留（println!/eprintln! 全在測試/live 腳本）
- 已裝 beta 03a7c976（01:52），~/Applications 唯一副本

## 2025-12-04 探測緩存歸屬修復（802b87b3）

- 探測結果約 1h 消失根因：relay_health 按 access_token 歸屬——
  JWT 定期 refresh 後 token 換新，merge 失配全跳過
- RelayAccount::account_key()（base_url+user_id/username）跨
  refresh 穩定，換帳號仍自然失效
- 已裝 beta 802b87b3（15:16）

## 2025-12-04 接管登錄門修復（4efa36f4）

- Codex 卡登錄屏根因：requires_openai_auth 跟隨磁盤登錄態蓋
  true——auth.json 有材料但會話已死（refresh 被撤），探測失敗
  鎖登錄屏；磁盤無法區分活/死會話
- 中繼線路接管期恆蓋 false：請求全走 PROXY_MANAGED bearer，
  OpenAI 登錄非必需；auth.json 原樣保留供退出恢復
- 已手工把 live config.toml 兩表 flag 翻 false（即時生效）
- 已裝 beta 4efa36f4（15:44）

## 2025-12-04 探测结果持久化（7ca07b43）

- 用户反馈"约一小时后探测信息消失"：两轮根因
  1. access_token 15min 轮换→归属键失配（802b87b3 已修）
  2. user_id None→Some 填充时序→仍有失配路径 + 进程重启清内存缓存
- 修法：深测结果落 settings 表（relay_health.<owner>.<group>），
  重启不丢；account_key 改 username 优先（唯一全程不变的身份）
- AppState.relay_health 内存缓存字段已删（DB 即单一真相源）

## 2025-12-04 上線前雙智能體交叉審計（b999b339）

- 測試代理：lib 3201/集成 132/vitest 255/clippy 12 基線全綠；
  強查登錄態/apply 鏈路/分組狀態主幹正確
- 審核代理：逐 diff 審 10 個提交
- 雙方共同抓到 2 個確定性 bug（已修）：
  1. sweep_stale_probe_tokens 秒/毫秒雙錯→恒真→並發深測互刪令牌→
     假 modelsDead 持久化。抽出 is_stale_probe_token 謂詞+單測
  2. probed_at 寫毫秒前端按秒解析→tooltip 垃圾時間
- 其餘修：create_probe_token 半成品泄漏+納秒命名、JoinSet 分母改
  total 防漏測誤報、merge 補 noToken→ok、前端輪詢保留 checking、
  refresh 持久化失敗改 warn、死代碼（relay_signed_out + 4 死 DAO）
- 新增 2 個單測（sweep 謂詞 + account_key 填充時序）覆蓋原零測試區
- 殘留（可接受）：settings 孤兒行無 GC、ensure_group_lane 無閘、
  forget_login(None) 復活路徑、username 空填充時序邊緣

## 2026-12-04 11:15 — v3.25.0 发布：macos-14 退役根因已修
- 根因：release.yml 用 `macos-14`，GitHub 于 2026-11-02 退役该 runner（两来源：changelog 2026-10-01 + runner-images #13518），job 排队秒取消、无日志、runner_name 空。
- 修法：`macos-14`→`macos-15`（release.yml L29 唯一引用；ci.yml/test-build 已是 macos-latest）。提交 `0b2d0653`。
- tag v3.25.0 已从 5e39c4f0 移到 0b2d0653 并 force-push 两端（release 未发布过，移 tag 无影响）。新 run 47322712049 五平台全部拿到 runner，in_progress。
- 验证：ls-remote 两端三引用一致；CI 47322702430 在 0b2d0653 上 in_progress（前次 windows flake 由 7c01c127 修）。
- 待办：等 run 47322712049 完成 → 核对 release 产物 5 平台 + latest.json；CI 转绿确认。

## 2026-12-04 19:40 — 更新双通道+主动横幅（c32ccfa7）
- 已确认事实：tauri-plugin-updater 2.10.0 源码逐端点 for 循环，网络错误/非2xx/JSON 解析失败皆 fallback 下一端点；gitee 不支持 releases/latest/download 直链（302 到 archive 再 404），但 raw/<branch>/<file> 直链 200 text/plain 可用；gitee API 对不存在 release 返 200+null（非 404）。
- 决策：feed 走 update-feed orphan 分支 raw 直链（稳定 URL 烘焙进二进制）；端点顺序 gitee 在前（国内主力）；mirror job 随发布全量镜像资产并重写 latest.json 资产 URL；beta 构建不屏蔽横幅而是加"切换正式版"知情提示（否则 beta 无法验收功能）。
- 事故：git checkout --orphan + git rm -rf . 冲掉未提交修改（settings.rs/conf/App 挂载/locale/env 端点），已全部重做；教训——orphan 操作前先提交。
- 已做：GITEE_TOKEN 写入 GitHub repo secrets（PyNaCl 加密）；update-feed 分支已建并含 v3.25.0 清单（暂指 github 资产）；手动镜像 v3.25.0 到 gitee 进行中（/tmp/gitee-mirror，端到端验证 workflow 逻辑）。
- 验证：vitest 255/255（localeKeys 防漏键测试帮我抓到丢失事故）、typecheck 净、cargo check/fmt/clippy 净。
- 待办：beta 构建完成装机；镜像上传完成后核对 feed 资产 URL 全部指向 gitee；下轮发布（v3.26.0）首次实战 mirror-gitee job。

## 红绿灯重构 + key 自愈链路（本轮）
- 用户三连问推动的重构：「key 失效是哪把 key」「组合状态矛盾」「为什么不用红绿灯」
- 红绿灯单层语义（HealthChip 重写）：red 接入失效/不可用 · yellow 部分可用/连接异常 · green 可用/实测可用 · gray 未接入/检测中；接入层死=整行红灯，不再与模型层叠加组合
- 文案明确三层归属：接入 key（RelayDesk 在站内建的令牌）≠ 本机凭据 ≠ 上游渠道；模型红=上游渠道故障需服务商修
- **关键自愈断链修复**（原为空话）：①探测确认 lane key 失效(401/403)→本地丢弃缓存 ②ensure_group_lane 对已物化线路也 ensure_group_token 并轮换 key（原实现直接拿死 key 重同步）③站内复用跳过 status 2/3/4 禁用令牌
- 测试重写：ensure_group_lane_rotates_key_on_existing_universal 替换旧的 no-network 断言
- 名称列加宽 minmax(170px,1.3fr) + 实测钮图标化

## defer_loading 协议净化 + RequestFault 启动崩溃（12-09 晚）
- 用户报 502 defer_loading 错误。对照实验实锤：Codex 客户端发 defer_loading 工具但不带协议必需的 tool_search；直连官方后端兜底、走中转即暴露。RelayDesk 透传本身无损（defer+tool_search 过代理 200）
- 修复1：prepare_upstream_request_body 前置 sanitize_deferred_tools——缺 tool_search 时剥 defer_loading 降级即时加载（比注入 tool_search 安全）
- 修复2（更严重 latent bug）：rest.rs rebuild_failure 缺 RequestFault 守卫 → 重启重建休息表时击中 unreachable! panic → tokio worker 死、代理半初始化空回复。实验的 400 毒化了 30min 重建窗口，beta 重启即崩
- 教训：grep -c 无匹配时退出码 1，&& 链会断——验证链用分号或独立步骤

## v3.25.1 发布（12-09）——CI 镜像教训
- GitHub Actions 当天有 incident（mac runner 容量），macos-15 首次排队 15min 被取消，rerun 后成功；mac universal 编译步本身就要 ~40min
- **mirror-gitee job 从 US runner 传资产到 gitee 极慢/疑似卡死**（25min 只传 2 个小文件）——v3.25.1 是自动镜像首飞即暴露。已取消 CI 改本机手动镜像（368MB 几分钟完）。下版本前需优化：并发上传、或接受慢但调大超时、或保持手动
- 手动镜像流程已验证可重复：下载 github 资产 → gitee 幂等上传（先删同名）→ 重写 latest.json URL → 推 update-feed 分支

## 发布封装强制化（12-16）
- 用户要求：今后每个版本都要封装+写明支持系统版本
- release.yml Prepare-release-body 重构：下载指引+系统要求表抽为共用 download-block.md，版本日志/回退两条路径都强制附带（日志缺了自动补齐）
- gitee 镜像复制 GitHub 真实正文（含 PATCH 全字段陷阱：缺 tag_name/name 会 400）
- v3.25.1 两端正文已 live 修补；README 加下载区置顶（releases/latest 直达+按系统对号入座表）
- gitee 平台限制：匿名浏览器下载可能弹验证码/登录墙，直链程序化下载畅通（不影响 updater）
- yaml 陷阱：heredoc 内容在 yaml 块标量里必须统一缩进，否则 --- 会被当成新文档

## 2025-12-18 — Mobile 远控调研完成，产品方向已定（待 MVP 范围决策）
- 目标：评估"手机远程控制 PC 上 AI 会话"可行性，调研 dsh-Go/dsh-remote 竞品
- 方向（用户拍板）：手机=控制端只做监控/审批/追问/切线路；不做远程桌面、不做手机本机执行、不管其他 PC 远控需求
- 交付：`mobile/dsh-remote-products-research.md`（竞品逻辑+不足+对比表）、`mobile/handoff.md`（接续文档：现有资产、三层能力分层、安全红线、5个待决策问题）
- 关键判断：RelayDesk 差异化=代理层在流量路径上（session↔线路/错误/token 关联），竞品全部强绑 DSH 生态；许可证坑 dsh-Go=AGPL、mrRisega=PolyForm-NC 不可抄
- 能力分层共识：①远程观察→②CLI resume 追问→③PTY 托管任务，不跳级；任意会话=只读+推断状态，托管会话=精确控制
- 安全红线：15721 代理端口绝不暴露；远程 Host=独立服务/端口/配对/幂等 mutation 禁重放；launch_session_terminal 的任意命令执行不得暴露给手机
- 待用户决策：MVP 范围(观察+通知 vs 含追问)、PWA vs 原生、通知方案(后台 WS 不可靠)、网络模式(LAN/Tailscale vs relay)

## 2026-12-18 03:35 — 会话 15min 过期导致「应用失败」根治（进行中：验证）
- 目标：消除切换分组时"会话已过期，正在自动续期，请稍后重试"的反复出现
- 已确认事实：站 www.shenlanqaq.com 对 /api/user/token 恒返回 `HTTP 403 insufficient privileges`（beta 日志多次）→ 长效系统令牌不可得，会话只能靠 15min JWT 存活；401 到期是常态（service.rs 注释自述）；查询类错误前端可静默自愈，但 apply 等 mutation 失败即用户可见，须手动重试（useRelaySession.ts heal 链只 invalidateQueries 不重放 mutation）
- 已排除：修复系统令牌交换——服务端权限拒绝，客户端无解
- 决策与理由：三层防护 ①`ensure_fresh_session` 机会性静默续期（JWT exp 解析，临期 240s 内用 session cookie 换新，失败不传播交响应式链路；非 JWT 形态=长效令牌不续）②lib.rs 后台 60s 保活巡检 ③apply_model 入口 pre-flight 续期 + 前端 useRelayApply pending 后等 2.8s 自动重试一次（新 requestId）
- 验证：relay::service 51/51（新增 jwt_expiry/session_needs_renewal/ensure_fresh×3）；applyRetry.test.tsx 3/3
- 待办：全量 lib+vitest+clippy → beta 打包装机 → 提交推送

## 2026-12-18 04:00 — 掉账号根因=rotation 竞态；环境自查根因=失效半径误伤
- 目标：①记住登录不再掉 ②环境部署页 AI 工具自查不再频繁触发
- 已确认事实（一手证据）：
  ①try_refresh_credentials 在 refresh_account 中无闸门调用（login/restore/ensure_fresh 都有 relay_auth_gate）——rotation cookie 一次性消耗，并发续期拿同代旧 cookie 互踩，败者把死代回写 vault → 下次恢复 401 → saved_login_expired"掉账号"；beta 日志 12-02 14:23 JWT 401→续期→14:27 重启恢复即被拒，时间线吻合；vault 回写零失败记录排除持久化问题
  ②环境页查询本身已 refetchOnWindowFocus:false+staleTime:Infinity，但 useRelaySession refreshAccount 成功后 invalidateQueries(refetchType:"active") 误伤本机探测类查询（environment/codex-image 与会话无关）——15min JWT 死一次切窗回来就触发一次全量重查
- 决策与理由：①refresh_account 续期收进 relay_auth_gate（lock().await 非 try——并发者等锁后双检 token 变了就跳过，绝不能拿旧代 cookie 再刷）；无重入路径（activate_access_token/ensure_fresh 不回调 refresh_account），无死锁 ②失效断言排除 environment/codex-image/dataPath/env-fix-plan——满足"首启自查+手动重查"
- 验证：新增并发单次消耗回归测试（计数器 fixture，80ms 延迟放大竞态窗口）
- 待办：全量验证 → 打 beta → 提交推送（91e3264a 已在本地）

## 2026-07 首轮交付 — 开发 B 手机端 PWA 主体完成 [DONE 待验收]
- 目标：按 mobile/dev-B-mobile.md + api-contract.md 完成 iOS PWA 手机端
- 已确认事实：分支 devin/mobile-pwa，两次 commit 全在 mobile/ 路径内；
  vitest 39/39 通过、tsc 通过、build 通过（352KB gzip 115KB）；
  生产包验证：无内联脚本/eval/外部域名/mock 泄漏
- 关键设计：actions 控制可用性、capabilities 控制可见性；幂等键 sheet 打开时
  生成一次+同键重试≤2；SSE 游标重连需主动 close 重建（EventSource 原生重连
  不更新 cursor 参数）；Markdown 双层净化（转义 rawHTML + DOMPurify）
- 已排除：capabilities 缺失时按钮禁用——错误，契约语义是入口隐藏（已修）
- 待办（需用户/他人配合）：① B-S1 真机跑 mobile/pwa-probe（15 分钟，协议在
  probe README），第③项结论决定契约 2.1 配对流程；② fixtures 是我补的草稿，
  需产品负责人确认冻结契约；③ 真机验收 B13 顺手度/截图/上千消息性能；
  ④ 启动画面未做（低优先级）
- 自检全文：mobile/app/SELF-CHECK.md（逐条对照验收标准，🔶=需真机项）

## M0 会话契约验证（2026-12-18 收尾）

分支 `devin/ui-motion-logo`，交付物 `mobile/m0/A-S1|A-S2|A-S3-*.md`（未提交，mobile/ 按约定不入库）。
- A-S1：claude wire 对齐 ✅（X-Claude-Code-Session-Id 头稳定==文件名）；codex wire 有完美 ID 但提取器不读（3565/3565 全落兜底，需修：解析 x-codex-turn-metadata JSON 的 thread_id，prompt_cache_key 兜底）；gemini wire 零对齐已证（--session-id 不出现，privileged-user-id 恒定）→ gemini 首期只读，待用户拍板
- A-S2：codex resume 完整可用（忙会话 rc=1 干净拒绝 active writer 锁、无效 id rc=1、权限档 read-only/workspace-write 映射契约）；claude headless resume 脆弱（静默挂起+deferred tool marker 坑，标 unverified-risk）；stdin 须封闭
- A-S3：协议层三家切模型均合法；claude thinking 签名链不可篡改；codex turn-metadata 逐轮带 model+reasoning_effort（A12 现成数据源）
- 实验残留：/tmp/m0-probe/（重启即丢）、claude 包装脚本 m0-scratch
- 关口：M0 结论已交用户，等复核拍板冻结契约 v1（特别是 gemini 只读是否接受 + claude resume 风险是否降级范围）

## B-S1 真机验证进行中 — 存储连续性结论已出（iOS 18.7）
- 关键结论：**cookie 跨 Safari↔主屏应用共享；localStorage 不共享**（各自独立分区）
  证据：Safari 写入 probe-1797565729898，主屏应用读取 cookie 一致 / localStorage 为空
- 决策：契约 2.1 采用**方案 A**（Safari 配对、主屏沿用 HttpOnly Cookie）；
  配对状态绝不放 localStorage 的实现决策被验证为正确
- 附带确认：standalone 识别正确、manifest start_url ?src=homescreen 生效、
  SW 在 Safari 可注册（iOS 18.7）
- 残留风险：probe cookie 是 JS 种的（非 HttpOnly），已给 serve.mjs 补服务端
  HttpOnly cookie + /cookie-echo 回显端点，待用户双侧各点一次确认 hasHttpOnly=true
- 待办：③推送 ④SSE ⑤最低版本 三项结论；全部完成后写 RESULTS 并冻结契约 2.1
- 环境：cloudflared quick tunnel（trycloudflare 临时域名）代替 Tailscale，
  隧道进程独立，重启 probe server 不影响 URL


## B-S1 推送根因 + 送达确认（iOS 18.7 中国电信）
- 根因：**Apple web push 拒绝 VAPID sub 使用 .invalid 保留域名**——
  mailto:probe@example.invalid 稳定复现 403 {"reason":"BadJwtToken"}，
  换 mailto:...gmail.com 或 https URL 立刻 201。JWT 各项（aud/exp/ES256/65字节key）
  全部合规，纯粹是苹果挑 sub 域名。契约/桌面端实现必须不用占位域名。
- 送达确认：两次 201 的测试推送在用户**锁屏**状态正常送达并展示
  （截图证据：锁屏两条 RD Probe 通知）。说明权限/订阅/加密/链路全部工作。
- 待确认：点击通知是否直达 /?from=notification；④SSE 三项；cookie 实时同步补测

## 2026-12-18 18:05 — 两份用户诊断日志根因定位
- 目标：解释 Windows Claude 桌面端已识别却引导 CLI、macOS v3.24.1 账号反复掉线。
- 已确认事实：Windows 日志 v3.25.1 在 16:21 写入 claude desktop 3p profile 后，16:21:59 实际 `[Launch] claude cli`；macOS 日志 v3.24.1 反复出现 `/api/user/token` 403、保存凭据 401 被移除、运行中 group list 401。
- 已确认事实：Windows 桌面端检测已实现但注释明确“仅作已安装证据，启动桌面端仍仅限 macOS”；前端 `canLaunchDesktop` 也只有 macOS 放行，非 macOS 后端 `launch_desktop_app` 恒 `relay.desktop_not_found`。
- 决策与理由：第一例不是 Claude 检测失败，而是 Windows 桌面启动/重启能力未实现的平台门控；第二例不是密码/代理问题，而是 v3.24.1 未实现 new-api refresh 协议，15min JWT 过期且静态 cookie 快照会随轮换失效，旧版还会删除 vault 条目。
- 待办：若用户要求修复，Windows 需补桌面端 exe 解析/启动及重启能力；账号问题需使用包含 auth refresh + rotation 竞态修复的构建。

## 2026-12-18 19:04 — 用户更正两份日志结论边界
- 目标：纠正前一节诊断，避免把已修账号问题当作待修问题。
- 已确认事实：用户明确反馈 Windows 端最终 CLI 也并未成功启动；因此 `[Launch] claude cli` 只代表外层 `cmd` spawn 成功，不能代表终端或 CLI 真正起来。
- 已确认事实：用户明确反馈 macOS 掉账号问题昨晚已在主页会话讨论并修复，且本地记忆已记录；对应进度节为 03:35/04:00，核心提交 `91e3264a`、`acdbafb2`。
- 新根因方向：Windows CLI 启动命令 `.args(["/c","start","RelayDesk","cmd","/k"])` 中 `RelayDesk` 未加引号；按 cmd/start 语义它会被当作要启动的程序而非窗口标题，目标 CLI 根本不会执行。
- 决策与理由：问题 2 关闭，不再重复排查；问题 1 拆成两个独立缺陷：Windows 桌面端启动能力缺失 + Windows CLI 启动命令构造错误且成功判定过浅。
- 待办：若用户授权修复，优先把 Windows CLI 启动改为可靠的空标题 start 或 CREATE_NEW_CONSOLE 直起 cmd，并补命令构造测试。

## 2026-12-18 19:20 — 桌面端/CLI 目标选择产品矩阵拍板
- 目标：重构“同时存在 CLI 与桌面端时谁被写入/启动/重启”的目标模型。
- 用户拍板：Codex desktop/CLI 写入相同 → 写入后由用户选择启动/重启哪个；Claude desktop/CLI 是不同写入 → 用户选择写入哪个、启动哪个；Gemini 只能写 CLI → 只有一个启动选项；其余工具按实际是否消费同份配置类推。
- 用户拍板：入口选择记住上次选择，但绝不自动启动。
- 已确认现状：`RelayApplyApps` 只有厂商维度；Claude apply 无条件同时切 CLI live provider 并写/激活 Desktop 3p profile；LaunchChoices 理论上有双按钮但 Windows 桌面端被平台门控过滤，重启能力也只按厂商返回单目标。
- 决策方向：把“写入面”和“运行面”显式分离；Claude 支持 cli/desktop 写入选择，Codex 共享写入但启动面可选，Gemini/Grok 仅 CLI 有效。
- 待办：先修 Windows CLI start 假成功，再落地 surface-aware launch/restart 与 Claude 写入面选择。

## 2026-12-18 19:45 — 桌面端/CLI 目标选择第一切片落地
- 已实现：Windows CLI `cmd /c start` 增加空标题参数，修复把 RelayDesk 当程序名导致的假启动。
- 已实现：LaunchChoices 按工具过滤有效桌面入口（Gemini/Grok 不再把不消费 relay 配置的桌面端当作启动目标）；记住上次启动面并只调整主按钮，不自动启动。
- 已实现：目标页 Claude 写入面可选 both/cli/desktop，localStorage 持久；apply 传 `claudeSurface`。
- 已实现：后端 Claude desktop-only 只物化/更新 lane，不 switch、不投影 CLI live config；cli-only 不写 Desktop profile；desktop 写入失败会使该次 Claude apply 失败而不是静默成功。
- 验证：`pnpm exec tsc --noEmit` 通过；LaunchChoices vitest 23/23 通过；新增 Rust `sync_universal_to_app_without_live_projection_preserves_live_config` 1/1 通过；`cargo check --lib` 通过。Windows target 交叉检查受本机缺 MSVC C headers 阻塞，非代码错误。
- 未完成：RestartTools 仍是厂商级能力模型，尚未按 desktop/cli surface 拆分；Windows 桌面端进程启动/重启仍未实现；both 模式下 desktop 失败目前会让整个 Claude target 显示失败（尚无 surface 级 partial 结果）。

## 2026-12-18 20:00 — 三项后续问题的用户配合决策
- CLI 重启语义拍板：桌面端做真实退出+重拉；CLI 不强杀用户终端，采用引导重启/打开新终端。
- Claude surface 级 partial 拍板：用户认为同时写双端是小概率且实际使用必有先后，不做复杂 surface partial；失败重新写即可。
- Windows 验证条件：用户可配合，Claude 是安装版。需要收集 `%LOCALAPPDATA%\\AnthropicClaude` 可执行文件布局、卸载注册表项和运行进程路径，随后实现经典 exe 启动/重启并用真实 Windows 回归。

## 2026-12-18 20:20 — Windows Claude 安装形态取证
- 用户提供的 v2 采集结果显示：`%LOCALAPPDATA%\\AnthropicClaude` 不存在；卸载表里的 `Claude Code 2.1.69` 是 CLI/winget，不是桌面端。
- 真正桌面端是 MSIX/Store 包：`PackageFamilyName=Claude_pzs8sxrjxfjjc`，InstallLocation 在 `C:\\Program Files\\WindowsApps\\Claude_4.23118.0.0_x64__pzs8sxrjxfjjc`。
- 关键实现结论：Windows 桌面启动必须走 `shell:AppsFolder\\<PackageFamily!App>`；AppId 应运行时通过 `Get-StartApps` 按 PackageFamilyName 前缀解析，不能硬编码。
- 同时发现原 Windows 卸载表探测会把 Claude Code CLI 误判成 Claude desktop，因为 DisplayName 包含 Claude；已在实现中加入 CLI 条目排除。

## 2026-12-18 21:20 — Windows 桌面启动/重启与 surface 拆分落地
- 已实现：Windows Claude MSIX 桌面端通过 `shell:AppsFolder\\<family!app>` 启动；AppId 先查 `Get-StartApps`，缺失时回退 `Get-AppxPackageManifest` 读取 Application Id；WindowsApps exe 不再直接执行。
- 已实现：Windows Claude MSIX 重启状态机：按 InstallLocation 精确匹配进程、`taskkill /PID`（无 `/F`）请求 WM_CLOSE、退出超时即放弃、确认退出后重新激活；不用强杀、不开第二实例。
- 已实现：restart capabilities 现在按 surface 返回 desktop+cli 多条；前端重启窗按写入快照列出 Claude/Codex desktop 与 CLI，CLI 只显示引导步骤不调用强杀；Gemini/Grok CLI 同理。
- 验证：前端 restart+launch+environment 79/79；Rust restart 23/23（5 个 native opt-in ignored）；`cargo check --lib`、clippy `-D warnings` 通过；用 fake native toolchain完成 `x86_64-pc-windows-msvc` cargo check（仅类型检查，非可运行二进制），无警告。
- 待办：整理 Windows 真机验证步骤；改动已在本地提交为 6a230932；mobile/ 下大量无关改动未混入提交。

## 2026-12-18 21:45 — macOS 本地交叉产出 Windows NSIS 验证包
- 用户选择本地打包拷贝到 Windows，不走 GitHub Actions；已在本机安装 makensis/llvm/lld/nasm/cargo-xwin 并验证 Tauri 官方交叉路径可行。
- 关键坑：首次 release 编译 windows-core 找不到 windows_implement/interface，是旧 host proc-macro 缓存不兼容；删除 target/release 下对应 dylib/fingerprint 后重编译通过。
- `cargo xwin build --release --target x86_64-pc-windows-msvc` 成功产出 34MB `relaydesk.exe`；`@tauri-apps/cli@2.13.0 --runner cargo-xwin --bundles nsis` 成功产出 NSIS。
- 桌面交付文件：`~/Desktop/RelayDesk_3.25.1_x64-windows-surface-test-setup.exe`，SHA256 `e8cbd1a7276e292fb813c1848c1b672a204605348599db1ae138ad18e5b525dc`；同旁有 `.sig` updater 签名。
- 注意：installer 没有 Authenticode 代码签名（Windows 会 SmartScreen 提示）；`.sig` 是 Tauri updater 签名，不是 Windows 可信签名。`makensis` 警告非 Win32 平台禁用 OUTPUTCHARSET，卸载钩子里的中文可能有编码风险，需真机观察。
- 待办：用户拷贝安装包到 Windows 验证 MSIX Claude 桌面启动/重启、CLI 启动、引导重启 UI，并回传 RelayDesk 诊断日志。

## 2026-12-27 — Beta 用户五项产品缺陷新任务
- 用户截图/拍板五项：①Beta 更新提示长期占每个页面顶部，需改不干扰的提示方式；②路由模式开启后不能关闭；③模型应用后不能恢复官方配置；④分组工具指派只能开不能关，例「分组 1」无法禁用；⑤接入凭据创建逻辑重构，按中转站首页 API Key 创建/管理逻辑，不要求先添加供应商，已建 key 额度可直接设置。
- 现状一手证据：UpdateBanner 在 AppShell children 顶部长期占位；RoutingPage 只在 takenOver=false 时给“接管”入口，已接管无关闭按钮，后端已有 `set_proxy_takeover_for_app`；GroupRouting 显式 chip 的 X 只是恢复自动/跟随全部，缺少“禁用此分组”状态；ApiKeysSection 已有 quota/modelLimits 创建表单但页面仍先展示 CustomProviders，信息架构与用户目标不一致。
- 待办：先落地 ①②④ 和③后端/前端最小闭环，再重做⑤；不能把 mobile/ 无关改动混入提交。

## 2026-12-27 续 — 五项缺陷实施中状态快照
- 已完成未提交：①UpdateBanner 改为右下角小 toast，10 秒自动收起（安装中/失败不收起），不再挤占每个页面顶部；修改 `src/relaydesk/update/UpdateBanner.tsx` + `update.css`。
- 已完成未提交：②路由卡新增“关闭路由”，调用既有后端 `set_proxy_takeover_for_app(false)`（该后端会恢复接管前 Live 配置并在无接管时停代理）；`src/lib/api/relay.ts` 增加 `setProxyTakeoverForApp`，`RoutingPage.tsx` 增加按钮，locale 键 `routingTakenOverOn`/`routingDisable`。
- 下一步优先做④：拟用 groupTargets 值 `"disabled"` 作为显式停用 sentinel；缺省=自动，null 删除=恢复自动。后端 `RelayService::set_group_target` 目前只许 claude/codex/gemini，需加 grok+disabled；前端类型改 `Record<string,RelayTarget|"disabled">`；useRelayApply 遇 disabled 不得落入 inferred/all。
- UI 方案④：GroupChip 增加“停用此分组”小按钮；停用组单列“已停用”行，点恢复即 set null。显式 chip 的 X 仍表示恢复自动。
- ③恢复官方配置、⑤凭据重构尚未实现。不要混入 mobile/ 改动；测试前先跑 localeKeys/tsc。

## 2026-12-27 续2 — ①②④已落地且 tsc/cargo 通过
- ④已完成未提交：groupTargets 支持 `"disabled"` sentinel；后端验证加 grok+disabled；`useRelayApply` 遇 disabled 不再落入 inferred/all；GroupRouting 所有自动/显式/部署 chip 可停用，停用组单列“已停用”，可恢复自动。
- 验证：`pnpm exec tsc --noEmit` 通过；`cargo check --lib` 通过；groupRouting+localeKeys 19/20，唯一失败是旧测试断言页面完全无 combobox，但 Claude 写入面 select 已合法存在，需把断言改成“无指派 combobox”而非产品 bug。
- 注意：①②④均未提交；③恢复官方配置、⑤凭据重构未开始。若上下文压缩，先读本节和上节。

## 2026-12-27 续3 — 恢复官方配置实现线索
- 后端已经内置官方种子：`claude-official`(Claude CLI)、`claude-desktop-official`、`codex-official`、`gemini-official`、`grokbuild-official`，注释明确目标是给用户“一键切回官方”入口。
- 前端 `universalApi.activate` 已直接调用 `switch_provider`；因此③最小闭环可复用 `switch_provider` 切到对应 official seed，而不是新造恢复协议。
- Claude 双写入面需要谨慎：CLI 应用应切 `claude`/`claude-official`；桌面应用如需恢复 1P 应切 `claude-desktop`/`claude-desktop-official`。`post_switch_claude_effects` 对 official provider 有桌面恢复逻辑。
- 当前 token/上下文将尽：先继续实现③最小 UI/命令，再处理⑤；不要把上述线索丢掉。

## 2026-12-27 续4 — 阶段验证记录
- groupRouting 测试修正后 16/16 通过；tsc/cargo check 此前已通过。
- ③尚未落地；已确认最小路径是复用官方 seed + `switch_provider`，但还需要清理/呈现 Relay applied 状态并处理 Claude CLI/Desktop 双面，不能只做假 UI。
- ⑤未开始，属于下一大块；继续前先看 `ApiKeysSection.tsx` 完整编辑表单和 `relayApi` token update API。

## 2026-12-27 续5 — ③最小恢复官方入口已落地
- `relayApi.restoreOfficial(target)` 复用 `switch_provider` 切到内置官方 seed；Claude 同时切 CLI `claude-official` 与桌面 `claude-desktop-official`。
- ModelCenter 每个 relay 工具分区头部新增“恢复官方”按钮，devin 分区不显示；点击后刷新账号/目录状态。
- 这是最小闭环：官方切换本身权威，但 Relay 的 lastApplied 仍表示历史最近应用，不代表当前 live 状态。

## 2026-12-27 续6 — ③⑤主体闭环与新增修正
- ⑤接入凭据：CredentialsPage 移除 CustomProviders 前置区块；token 列表/编辑补齐 expiredTime/unlimitedQuota/remainQuota/modelLimits；编辑表单可直接改额度、有效期、分组、状态、模型限制；后端 update_patch 支持 remain_quota/model_limits 并校验。
- ⑤验证：新增 `apiKeys.test.tsx` 2/2，覆盖“不需先加供应商即可新建”和“直接编辑剩余额度并保留模型限制”；Rust client 解析测试 1/1。
- ③恢复官方改为后端 `relay_restore_official`：先关闭该端路由接管，再切官方 seed；Claude 同时恢复 CLI/Desktop；清 appliedModels 并在无其他端使用同模型时清 lastApplied；前端按钮有成功/失败 toast。
- ②关闭路由修正为组合语义：先 `set_auto_failover_enabled(false)`，再 `set_proxy_takeover_for_app(false)`，避免 dormant failover 标志残留；RoutingPage 测试 29/29。
- ④增加 disabled 应用保护：disabled 分组不回落 inferred/all，提示 `groupApplyDisabled`；groupRouting 17/17、applyRetry 4/4。
- 额外修复：saved-login 恢复时漏拷 `applied_models` 到内存，导致重启后应用状态丢失；已补。
- 当前尚未做：全套 vitest/clippy/format 验证、检查 diff、决定是否提交。mobile/ 改动仍必须排除。

## 2026-12-27 续7 — 验证中段快照（防上下文丢失）
- 当前五项全部已有实现，但仍未最终验证/提交。切勿重复实现。
- 已修细节：ModelCenter “其他”分区死按钮已改 `{p && p !== "devin"}`；UpdateBanner hiddenVersion 按版本记忆，不会因为 v1 隐藏导致 v2 不出现；文案“额度”改“剩余额度”。
- 测试现状：updateBanner 新增 1/1；groupRouting 17/17；routingPage 29/29；apiKeys 2/2；applyRetry 4/4；api 14/14；Rust client token parse 1/1。`pnpm vitest run` 全部桌面 tests 272/272 pass，只有 mobile/app 3 个 suite 因 mobile 目录自身缺 `@/lib/auth` 等解析失败（已知无关未提交 mobile 改动，不算本次失败）。
- `pnpm format:check` pass；`cargo clippy --lib -- -D warnings` pass；tsc/cargo check pass。
- 待做：继续审计并跑最终 `pnpm vitest run tests`、tsc、cargo test targeted/clippy；检查 git diff，排除 mobile；最好实现/验证后端 token update 单测或至少审查；决定是否本地 commit。

## 2026-12-27 续8 — 进一步审查修正
- 凭据额度换算修正为与 `formatRelayQuota` 完全同口径：`TOKENS`/无币种标签/关闭货币显示时按原始 quota，不再错误除以 quotaPerUnit；无 symbol 时用 currencyCode。新增 TOKENS 编辑测试，apiKeys 3/3。
- 编辑有效期选项补齐 1h/1d/7d/30d/90d，且按秒计算，与创建表单一致；默认“保持当前”避免误覆盖。
- 待最终：full targeted tests、rustfmt noise 审查、git diff审查、决定提交。若压缩，先读此前续6/续7。

## 2026-12-27 续9 — 最终验证前状态
- 后端 token update 新增 2 个 service 测试：整对象 merge + quota/model_limits payload；非正额度在 GET/PUT 前拒绝。均通过。
- `relay_restore_official` 命令已改为标准 `State<'_, AppState>` 注入，去掉 try_state/Manager 特例。
- ModelCenter 恢复官方成功后直接 `queryClient.setQueryData(accountKey,nextAccount)`，不等慢 refresh，UI applied state 立即消失。
- 全量 Rust 初次 3216/3217，唯一失败 `malformed_mcp...`：原因是该测试模型 `fixture-new-model` 非 claude-safe，`Both` surface 下 Desktop 写失败；该测试本意验证 CLI live write/MCP 容错，已改为显式 `ClaudeWriteSurface::Cli`，单测通过。这不是掩盖本次五项回归，而是 surface 语义的测试适配。
- 正在跑最终全量 cargo test、frontend tests、tsc/format/clippy。若压缩，先等/重跑这些，再排除 mobile 提交。

## 2026-12-27 续10 — 掉账号根因实锤 + 探测残留新任务
- 用户新任务：①记住密码仍掉账号；②模型中心分组测试创建的 key 与探测/询问记录要在测试后删除（用户澄清：会话管理或桌面端能看到探测记录）。
- 掉账号一手证据（relaydesk-diagnostics.log.sql，v3.25.1 macOS，用户走代理 127.0.0.1:1082）：
  - 12-25 18:50:01 `auth refresh 不可用: 网络请求失败: error sending request`（请求根本没发出去），5 秒后回落 user_self 用早过期的存量 JWT → 401 `not logged in and no access token provided` → 判死。实际上 refresh 根本没到达服务器，服务端代数未轮换，链本来活着——重试 refresh 就能救。
  - 12-27 02:42:39 `error decoding response body`（服务器可能已轮换但响应丢失，客户端永远拿不到新一代）；02:44:29 重放旧代 → 401 → 链死。
- new-api 官方文档关键事实：refresh 是单发轮换，但**并发/重放同一代在短暂容错窗口内确定性恢复同一后继**（多标签页设计）；容错窗口后重放最近一代会撤销会话。→ 传输失败立即重试同代 cookie 是安全的，且是唯一自救路径。
- 根因结论：refresh 传输层失败零重试 + 回落路径把「过期存量 JWT 的必然 401」当成权威判死。两起掉线都是代理网络抖动引起的，不是凭据真死。
- 修复方向：try_refresh_credentials 内置有界重试（仅传输/5xx/429，退避 1s/2s；4xx 不重试）；refresh 传输失败时不得用存量 JWT 的 401 判死，应返回 pending 保留链。
- 探测记录：RelayDesk 会从 /api/log/self 拉用量明细（含探测流量）；proxy::probe 测速探测每 2 分钟穿 relay 发真实请求也产生服务端日志+本地 proxy_request_logs。rd-probe-* key 删除失败仅 warn，sweep 只在下次深测前跑——进程被杀后 key 可长期残留。
- 待办：先修鉴权重试/判死逻辑，再处理探测 key 启动 sweep 与探测记录可见性。用户会补充说明"会话管理或桌面端"具体位置。

## 2026-12-27 续11 — 鉴权修复已落地 + 探测 key 硬化（验证中）
- 已落地未提交：`try_refresh_credentials` 内置最多 3 次有界重试（传输/解码/429/5xx 可重试，退避 800/1600ms；4xx 确定性拒绝不重试）。依据 new-api 文档：容错窗口内重放同代确定性恢复同一后继，重试安全。
- 已落地未提交：`activate_access_token` 判死修正——refresh 传输失败（非 401/403/404/405/501）时存量 JWT 的 user_self 401 不再判死，返回 `relay.session_refresh_pending` 保留链；不透明长效令牌（PAT/系统令牌）401 仍权威判死。
- 已落地未提交：探测令牌硬化——probe token 创建时 15min 自毁（expired_time=now+900，不再永久）；`tokens()` 凭据列表隐藏所有 rd-probe-* 并顺手吊销超龄残留。
- new-api 事实：用户侧日志无删除 API（controller/log.go 只有 Get/Export/Search/Stat）；登录会话有 DELETE /api/user/sessions/:sid 但探测不产生登录会话。服务端探测日志无法删除，只能靠少产生/前端过滤。
- 新增 3 测试：refresh 500 后重试成功恢复、transient 失败不判死（pending+链保留）、definitive 401 仍判死。正在编译验证。
- 待办：测试全绿→usage 视图过滤 rd-probe（若成本低）→全量验证→提交。勿混入 mobile/。

## 2026-12-27 续12 — 用户驳回"已修复"结论，要求根因完整解
- 用户关键反馈：掉账号不频繁了但还会发生，且掉后"直接登录无效"必须重输密码；上一轮已要求密码凭证本地保存。用户原话："我要的不是回复结果是完成修复，是要找到根因彻底解决"。
- 根因架构判断：令牌链终究会死于客户端不可控的服务端事件（会话清理/重放撤销/跨设备登录/服务端重启），续链优化只能降频不能根治。唯一完整解 = vault 保存密码密文 + 链死静默重建会话。
- 已落地（编译过，验证中）：
  1. SavedLogin 增加 password/relogin_blocked_until 字段（serde default 兼容老 vault）；
  2. upsert 继承规则：无密码写回继承既有密码与熔断（轮换写回不抹密码），显式带密码写入以新值为准；
  3. login_session 密码入 vault；commit_login/save_remembered 签名带 password；
  4. try_password_relogin：确定性拒绝永久熔断、传输失败 10min 冷却、成功立即回写新链；
  5. activate_access_token 重构为重试包装 + activate_once：死亡/pending 裁决先静默重建再重试一次；
  6. refresh_account 运行时权威判死点前接静默重建（kill_session 抽为独立函数）；
  7. AGENTS.md 规则已按用户拍板更新。
- 3 个新测试编译中：dead_chain_silently_rebuilds、wrong_password_permanently_fuses、rotation_writeback_preserves。
- 注意：测试 mock 里 user_self 按 bearer 含 rebuilt-jwt 区分新旧链。

## 2026-12-27 续13 — 3.26 发布前状态与 UI 遗留任务（关键交接）
- 已推送 relaydesk/main 到 e9c9bca8（含版本号 3.26.0）；**tag v3.26.0 未打、发布未触发**。
- 用户已确认 3.26 内容清单（逐文件版在会话末尾），但追加两个 UI 缺陷要求一并修复再发：
  1. 按钮太扁平（幽灵按钮"使用/实测全部"在深色底无 affordance），需建立主/次操作按钮层级；
  2. 模型应用的目标工具色块（Claude/ChatGPT/Gemini 彩色 vs Grok/Devin 灰虚线）被当装饰——那是应用目标开关，选中态仅靠品牌色深浅，无可点击符号、无悬停反馈、与上方小字状态行重复打架。需重做成交互态明确的 toggle（选中=实心+勾选，未选=灰底，hover 有反馈）。
- 相关文件线索：src/relaydesk/design/brand.css(tokens) 、models/ModelCenterPage.tsx（使用/实测全部按钮）、ApplyProgressDialog.tsx 或 quick bar（工具色块）、targets/group-routing.css。surfacePolicy.ts 有工具面逻辑。
- 用户明确："一并修复推送，缺陷不是一天两天了"——不要先发布 3.26，UI 修完一起发。
- 发布后提醒：装好需用记住密码重登一次让密码入 vault（静默重建的前提）。

## 2026-12-27 续14 — 3.26 前两项 UI 修复已落地（验证全绿）
- 按钮层级：`.rd-use`（使用）常态 soft 底+描边、hover 实心主色；`.rd-in-use` 描边 soft chip；`.rd-probe-all`（实测全部/恢复官方）raised 底；`.rd-text-button`/`.rd-metric` 链接改 teal+hover 下划线；`.rd-current-details` 恢复默认描边按钮。
- 应用目标 toggle：quick bar chip 从"程序筛选+状态色块"改为真开关——点击调 `session.setApps` 切换 `applyApps`；选中=实心 `--rd-action`+勾选框，未选=灰底空心框，hover 上移+阴影，失败=实心 danger+警告图标，应用中=框内 spinner；`aria-pressed` 反映启用态；图标统一 currentColor 去掉品牌色差异；Devin(deploy-only) 移出开关行。
- 程序筛选搬到模型目录工具栏 select（全部程序+5 家族，含 Devin）；quick bar 加"应用目标"可见标签；顺手修 `getRoutingView` grok→grokbuild 映射（此前 grok 路由实况永不加载）。
- 新 locale 键 `programFilter`/`allPrograms`（zh+en）；新测试 `modelTargetQuickBar.test.tsx` 3/3；全量 vitest 277/277、tsc、format:check 全绿。
- 已提交并推送 dd1f8948 到 relaydesk/main（e9c9bca8..dd1f8948）；mobile/ 工作区改动仍未提交、未包含。**tag v3.26.0 未打、发布未触发**，等用户确认清单。

## 2026-12-27 续15 — Beta v3.26.0 instalado para experiencia de usuario
- `pnpm build:beta` OK → `~/Applications/RelayDesk Beta.app` reemplazado in-place (ditto), proceso viejo cerrado, bundle .app/.dmg del target borrados (regla AGENTS). El .app instalado = contenido de dd1f8948 (la limpieza CSS posterior es cosmética).
- Dead-code cleanup commiteado+pusheado a7dc76e1: ~30 reglas CSS rd-* sin referencias (routing rows/sources, pool editor leftovers, apikeys form/group, login-options, notes-h1/h2, dot-new+keyframes) + marker rd-row-phase sin estilo en ModelGroupCards. Clases dinámicas (row-dot--circuit, endpoint-result--state, session-message--role) verificadas vivas y conservadas. 204/204 tests relaydesk, tsc, prettier verde.
- Espacio liberado: src-tauri/target/debug 13G borrado (quedan release 3G + msvc 3.8G para builds oficiales).
- PENDIENTE: usuario prueba Beta → confirma → recién ahí tag v3.26.0 + build formal. Recordarle: reloguear una vez con "recordar contraseña" para que la clave entre al vault (premisa del silent-rebuild).

## 2026-12-27 续16 — Beta 试用反馈两项修复
- 问题1（主题默认）：`main.tsx` 两处 `defaultTheme="dark"`→`"system"`（主应用+RecoveryPage），`index.html` 防闪白脚本 fallback `"dark"`→`"system"`。现在默认跟随系统。
- 问题2（模型中心按键不统一）：分组行内 `.rd-lane-probe`（实测/心跳）从 11px 隐形幽灵图标改为带"实测"文字的 mini pill（border+raised 底+hover accent，与 `.rd-probe-all` 同一语言）；`.rd-copy` 复制按钮从纯幽灵改为 border+raised 底（brand.css），hover 加 teal 描边（polish.css）。现在行内按键族统一：pill=工具操作、soft 实心=主操作"使用"。
- 验证：tsc、prettier、vitest 204/204 全绿。重新 build:beta + 覆盖安装。
- PENDIENTE 不变：用户确认后才 tag v3.26.0 + 正式版。

## 2026-12-27 续17 — 新 logo 替换 + v3.26.0 发布
- 用 `~/Downloads/RelayDesk-Logo/RelayDesk-New.zip` 替换全部 Rd logo：icon.icns、icon.png/32/64/128/@2x、Square 磁贴(30-310)+StoreLogo(50)、tray/macos 三件套、iOS 18 张(squircle 母版)、Android launcher/round(squircle)+foreground(平标)、icon.ico(自构 PNG-in-ICO 16-256)、渲染端 relaydesk-mark.png(256)、icon-source.png(1024)。删除死备份 icon-source-square.bak.png。dmg-background 无 logo 保留。
- 写 docs/releases/v3.26.0.md（CI 按 tag 名取此文件做 release 正文，缺系统要求块会自动补）。
- 发布流：推 relaydesk main → tag v3.26.0 推 relaydesk → release.yml 全平台构建→GitHub release→mirror-gitee 推 tag+main→gitee release+latest.json feed。origin(farion1231/cc-switch) 无写权限(403)。
- 已执行：relaydesk main 推送 d5a40584；gitee main 同步；tag v3.26.0 推 relaydesk → release CI 已触发(2 runs)。本机 Beta 重打+覆盖安装+重启(PID 48233)，含新图标。
- 修复(fafd30d8)：Dock 双层图根因=icns 圆角矩形只占画布82%+透明边→macOS 套系统底板；重建 icon.icns/ iOS/ Android launcher 用满出血白底母版(rd-fullbleed)；Windows ico/磁贴/Linux/tray/应用内保持透明平标。应用内 mark：移除旧 logo planet/trail/sheen 叠层+裁角，改开关轻摆动画(rd-mark-switch, origin 50% 82%)；sidebar 尺寸规则改打到 .rd-mark 容器(42px)。
- tag v3.26.0 前移强推到 fafd30d8，release CI 重跑(run 52121144838)；gitee tag+main 同步。本机 Beta 重装+重启(PID 51294)。
- farion1231/cc-switch=origin 远端=项目 fork 的上游，无写权限也无需发布，忽略。

## 2026-12-28 续18 — v3.26.0 发布排障：macos-15 标签失效 + gitee 镜像再卡死
- 根因1：release.yml 的 macos-15 runner 两次排队~15min 未分配到 runner 即被 cancel（runner_name 空）——与历史 macos-14 退役同症状。改 macos-latest（与 ci/test-build 一致）→ run 52205318748 五平台全绿。
- 根因2：mirror-gitee 上传步骤再次卡死（~50min 传 0 个真实资产，US→gitee 带宽问题，v3.25.1 同款）。取消 job 按文档流程本机手动镜像：下载 GH 19 资产 → gitee attach 18 个（macOS.tar.gz/zip 首传撞 1GB 附件配额 → 删除旧 v3.25.0/v3.25.1 release 腾配额后成功）→ 重写 latest.json URL → PUT 到 update-feed 分支。
- 终态：github+gitee releases/latest→v3.26.0；feed=3.26.0；gitee 只剩 v3.26.0(20 assets)；两端正文含下载对照+系统要求+macOS 未签名说明。GitHub 端旧 release 由 CI 自清理。
- 教训复用：mirror 上传卡住 = 固定走本机手动镜像，别干等。

## 2026-12-28 续19 — v3.26.0 重发布（含外部凭据+静默修复）+ feed 修复
- 重发流程：gh release delete v3.26.0 -y → git push relaydesk :refs/tags/v3.26.0 → gitee API DELETE release+tag → tag 重打到 9081dbc8 → push -f 触发 CI。
- CI 教训新增：gh rerun-failed 在 run 仍 in_progress 时返回 403/404——等 run completed 再 rerun 即 201；ubuntu-22.04 bundling 阶段 `http status: 503` 属瞬态，rerun 成功；macos-26 universal 构建 ~75min 正常，别误判卡死；macos-latest 排队二次取消后用 macos-26 拿到 runner。
- mirror-gitee 上传第三次卡死——教训升级：不再等 CI，直接本机手动镜像（下载 GH 资产→gitee attach→重写 latest.json URL→PUT update-feed）。
- **新坑**：gitee contents API PUT 用 `-d "content=$B64"` 会把 base64 里的 `+` 解码成空格 → 落盘 blob 损坏（raw 读回二进制垃圾）。必须 `--data-urlencode "content=$B64"` 或 JSON body。已用正确 PUT 修复，update-feed HEAD=f4278c0f。
- **验证 feed 别信 raw URL**：raw.gitee.com 走 CDN+signed redirect 有缓存延迟且本机 fake-IP(198.18.x.x) 代理间歇 SSL_ERROR_SYSCALL。权威验证 = `git fetch gitee update-feed && git show FETCH_HEAD:latest.json`（git 协议不受代理抖动影响）。
- 终态核验：GitHub releases/latest→v3.26.0 (19 assets)；gitee→v3.26.0 (20 assets)；feed version 3.26.0 六平台 URL 全指 gitee；正文含 Win x64/ARM64 下载对照表。

## 2026-12-29 续20 — 掉号根因查明 + 静默重建熔断分类修复
- 掉号时间线（relaydesk.log 实锤）：12-28 17:33 起站点夜间故障（04:00 多起 502）→ 10 小时 session_refresh_pending；04:02 服务端会话链死亡判死；09:07:46 用户恢复时 vault 密码为空（12-27 功能上线后未重新输过密码，saved-login 恢复不回填密码）→ savedLoginExpired；09:08 手动登录（记住密码勾选）密码首次入库。
- vault 取证（node 解密只输出元信息，不落明文）：has_password=true、blocked_until=0、token/cookie 都在。
- 修复（熔断分类双向错误）：`classify_relogin_failure`——风控/人机验证挑战（安全验证/captcha/turnstile，今早 system_token 实测 403 需要安全验证）= RiskControl 30 分钟冷却绝不永久熔断；success:false 信封报文含密码/用户名/禁用/封禁（HTTP 200 无状态码形态）= Definitive 永久熔断；裸 401/403 仍 Definitive；其余 Transient 10 分钟。原逻辑 is_auth_error(401|403) 会把风控挑战永久熔断废掉"记住密码"。
- 测试：fixture 泛化 reject_mode（status401/envelope200/verify403）；新增 risk_control_challenge_never_permanently_fuses + envelope_wrong_password_permanently_fuses；relay::service 62/62 全绿。
- 已知遗留 UX 缺口（未修）：legacy vault 条目无密码时，saved-login 一键恢复永远不回填密码——只有被迫手动登录才入库。可考虑恢复成功后一次性提示补录。
- Codex 跨会话派单报告结论：非 RelayDesk 缺陷。证据：(1) "Historical tool data (inert record" 全库 grep 零命中；(2) 用户 codex config.toml base_url 直连 https://www.shenlanqaq.com/v1——RelayDesk 只在应用凭证时写一次配置，不在 HTTP 数据路径，无"入口/出口报文"可言；(3) 客户端隔离测试已证出站无前缀 → 前缀由中转站（new-api 系）或其上游转换链引入（gpt-6.3-astra 非原生 Responses 模型必有转换）；(4) 即便走我们代理，三条转换链路（chat/anthropic/native passthrough+namespace flatten）都逐字传递 output，不存在捏造前缀的分支；孤儿 function_call_output 在 chat 转换里只会变成 tool_call_id:"" 的 tool 消息。
