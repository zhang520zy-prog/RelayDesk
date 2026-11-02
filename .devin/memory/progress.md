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

## 2026-11-02 早前 — 本日已提交
- d3c6ebf3 codex 账号线路 + smart 额度策略（2999 Rust/225 vitest）
- fa746b0b 恢复被拒→密码表单自动展开+预填
- ed1f9bfa 分组 apply 置顶入队+分组徽标
- 20c730d2 new-api refresh 协议（旧代重放撤销语义）
