# B-S1 iOS PWA 通道验证（先验验证，非产品代码）

验证目的：在真机上确认契约依赖的五个通道假设，结论决定契约 2.1 节配对流程二选一。
**验证人：需要真实 iPhone +  Mac 同处一个 Tailscale 网络。开发 B 无法代替真机操作。**

## 准备（一次性，约 5 分钟）

```bash
# 1. Mac 上：安装依赖并启动探测服务
cd mobile/pwa-probe
npm install
npm start          # 监听 0.0.0.0:8790

# 2. Mac 上：用 Tailscale Serve 暴露 HTTPS（另开一个终端）
tailscale serve --bg --https=443 http://127.0.0.1:8790

# 3. 确认 Mac 的 Tailscale 域名
tailscale status   # 找到形如 macbook-pro.tailxxxx.ts.net 的名字
```

iPhone 上：确认已登录同一 Tailscale 账号且 Tailscale 已连接。

## 验证步骤与记录表

在 iPhone Safari 打开 `https://<mac>.<tailnet>.ts.net/`，逐项进行。
把结果填进下表，截图存 `mobile/pwa-probe/results/`（自建目录）。

### ① HTTPS + 主屏 + Service Worker

1. Safari 里点「注册 SW」，确认显示"注册成功"
2. Safari 分享 → 添加到主屏幕
3. 从主屏图标打开，确认：独立窗口（无 Safari 地址栏）、页面顶部"standalone 模式"显示**是**

| 项 | 结果 |
|---|---|
| HTTPS 页面正常打开，无证书警告 | |
| SW 注册成功 | |
| 主屏打开为独立窗口 | |
| standalone 识别正确 | |

### ② 存储连续性（决定契约 2.1 配对流程！）

1. **在 Safari 里**点「写入测试值」
2. 添加到主屏幕（或杀掉已添加的主屏应用重开）
3. **在主屏应用里**点「读取」，比对 localStorage / cookie 是否与 Safari 写入的一致

| 项 | 结果 |
|---|---|
| localStorage 在 Safari 写入后主屏应用可读 | 一致 / 不一致 |
| cookie 在 Safari 写入后主屏应用可读 | 一致 / 不一致 |

> **此项是核心结论**：若一致 → 契约 2.1 采用「Safari 配对、主屏沿用 Cookie」方案；
> 若不一致 → 采用「主屏 PWA 内完成 pair/claim」方案。填进验证记录后契约据此冻结。

### ③ 推送

1. 在主屏应用里点「申请权限并订阅」（**注意：iOS 网页推送只支持主屏应用，Safari 里会失败，这是预期**）
2. 点「发一条测试推送」
3. 锁屏或切到其他 App，等几秒，确认通知送达
4. **点击通知**，确认打开应用且顶部"打开来源参数"显示 `from=notification`

| 项 | 结果 |
|---|---|
| 权限申请弹窗出现 | |
| 订阅成功 | |
| 推送送达（前台/后台/锁屏 分别记录） | |
| 点击通知直达指定路径 | |

### ④ 事件流断开与重连

1. 点「连接事件流」，观察每秒一条事件、游标连续
2. 切到后台 30 秒再回来：记录是否断开、重连耗时、游标是否跳号
3. Wi-Fi 切蜂窝（关 Wi-Fi）：同上记录
4. 锁屏 1 分钟再解锁：同上记录

| 场景 | 断开? | 重连耗时 | 游标跳号/重号 |
|---|---|---|---|
| 后台 30s | | | |
| Wi-Fi→蜂窝 | | | |
| 锁屏 1min | | | |

### ⑤ 最低 iOS 版本

记录测试机的 iOS 版本（页面顶部有推测值）。结论用于契约写死最低支持版本。

## 验证完成后的交付

把填写后的本文件（或另存 `RESULTS.md`）+ 截图交给审核人，由其据此冻结契约 v1。

## 清理

```bash
tailscale serve --https=443 off
# .probe-data/ 里是测试用 VAPID 密钥和订阅，可随时删除
```
