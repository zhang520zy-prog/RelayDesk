import { invoke } from "@tauri-apps/api/core";

// ============================================================================
// 中转站（new-api）集成 API
// ============================================================================

export interface RelayApplyApps {
  claude: boolean;
  codex: boolean;
  gemini: boolean;
  grok: boolean;
}

export type RelayTarget = keyof RelayApplyApps;
export interface RelayApplyOptions {
  requestId?: string;
  targetApps?: RelayTarget[];
  claudeSurface?: "cli" | "desktop" | "both";
}
export interface RelayApplyProgress {
  requestId: string;
  stage: "preparing" | "syncing";
  app?: RelayTarget;
}

export interface RelayAppliedModel {
  group: string;
  model: string;
}

export interface RelayCurrencyConfig {
  /** 服务端 /api/status 的货币代码（如 CNY）。 */
  currencyCode?: string;
  /** 服务端 /api/status 的实际显示符号（如 ¥）。 */
  currencySymbol?: string;
  /** 服务端定义的 quota → 账户显示单位换算基数。 */
  quotaPerUnit?: number;
  quotaDisplayType?: string;
  displayInCurrency?: boolean;
  customCurrencyExchangeRate?: number;
}

export type RelayGroupTarget = RelayTarget | "disabled";

export interface RelayAccountInfo extends RelayCurrencyConfig {
  remembered?: boolean;
  baseUrl: string;
  userId?: number;
  username: string;
  /** 剩余额度（服务端原始 quota 单位）。 */
  quota: number;
  usedQuota: number;
  group: string;
  applyApps: RelayApplyApps;
  groupTargets: Record<string, RelayGroupTarget>;
  lastApplied?: RelayAppliedModel;
  /** 各应用端各自的应用状态（app → {group, model}） */
  appliedModels?: Record<string, RelayAppliedModel>;
  updatedAt: number;
}

export interface RelaySavedLogin {
  id: string;
  baseUrl: string;
  username: string;
  userId?: number;
  updatedAt: number;
}

/** 单个限速窗口（如 5 小时会话、7 天周期），与 Rust QuotaTier camelCase 对齐 */
export interface QuotaTier {
  name: string;
  /** 使用百分比 0–100 */
  utilization: number;
  /** ISO 8601 重置时间 */
  resetsAt?: string;
  usedValueUsd?: number;
  maxValueUsd?: number;
}

/** 登记的订阅账号（credential 不下发到前端） */
export interface SubscriptionAccount {
  id: string;
  tool: string;
  label: string;
  enabled: boolean;
  createdAt: string;
}

/** 本地代理按 provider(上游 key)聚合的计费统计 */
export interface ProviderStatsRow {
  providerId: string;
  providerName: string;
  requestCount: number;
  totalTokens: number;
  /** USD 金额字符串 */
  totalCost: string;
  successRate: number;
  avgLatencyMs: number;
}

/** 官方订阅额度查询结果（get_subscription_quota） */
export interface SubscriptionQuota {
  tool: string;
  credentialStatus: "valid" | "expired" | "not_found" | "parse_error";
  credentialMessage?: string;
  success: boolean;
  tiers: QuotaTier[];
  extraUsage?: {
    isEnabled: boolean;
    monthlyLimit?: number;
    usedCredits?: number;
    utilization?: number;
    currency?: string;
  };
  error?: string;
  queriedAt?: number;
}

export interface RelayGroup {
  name: string;
  ratio?: number;
  desc?: string;
}

export interface RelayModelInfo {
  id: string;
  description?: string;
  /** 空数组在 Rust 端被 skip_serializing 省略，可能缺省 */
  tags?: string[];
  modelRatio?: number;
  groupRatio?: number;
  modelPrice?: number;
  quotaType?: number;
  completionRatio?: number;
}

export interface RelayGroupModels {
  group: string;
  ratio?: number;
  models: RelayModelInfo[];
}

/** 单个模型的实测结果（深测才有） */
export interface RelayModelProbe {
  model: string;
  ok: boolean;
  detail?: string;
}

/** 分组线路健康状态：ok/empty/key 无权限/未建令牌/不可达/partial/modelsDead */
export interface RelayGroupHealth {
  group: string;
  status:
    | "ok"
    | "empty"
    | "noToken"
    | "unreachable"
    | "partial"
    | "modelsDead"
    /** 仅前端：深测/浅测进行中（后端不会下发） */
    | "checking";
  detail?: string;
  /** unreachable 的机器分类：auth/rateLimit/server/timeout/network */
  reason?: string;
  modelCount?: number;
  probes?: RelayModelProbe[];
  /** 深测完成时间（unix 秒） */
  probedAt?: number;
}

export interface RelayApplyResult {
  app: string;
  ok: boolean;
  providerId?: string;
  error?: string;
}

export interface RelayTargetInstall {
  app: string;
  cliPath?: string;
  desktopApp?: string;
  desktopName?: string;
  desktopReadsCliConfig?: boolean;
  desktopRequiresLogin?: boolean;
  desktopCandidates?: string[];
  desktopUrl?: string;
}

export interface RelayToolInstallPlan {
  app: string;
  source: string;
  command: string;
  docsUrl: string;
}

export interface RelayUpdateCheck {
  configured: boolean;
  version?: string;
  notes?: string;
  date?: string;
}

export type RelayEnvCheckStatus = "ok" | "warn" | "error" | "unavailable";

export interface RelayEnvCheck {
  id: string;
  status: RelayEnvCheckStatus;
  detail?: string;
  reason?: string;
}

export interface RelayEnvFixPlan {
  id: string;
  supported: boolean;
  command?: string;
  source?: string;
  docsUrl?: string;
  reason?: string;
}

export interface RelayToken {
  id: number;
  name: string;
  key: string;
  status: number;
  group: string;
  createdTime: number;
  usedQuota: number;
  expiredTime: number;
  unlimitedQuota: boolean;
  remainQuota: number;
  modelLimitsEnabled: boolean;
  modelLimits: string[];
}

/** 新建令牌结果：完整 key 仅此一次返回 */
/** 创建令牌参数：对齐中转站网页版创建窗口。expiredTime 为 Unix 秒，-1 永不过期 */
export interface RelayTokenCreateOptions {
  name: string;
  group: string;
  expiredTime?: number;
  unlimitedQuota?: boolean;
  /** 仅 unlimitedQuota=false 时生效；单位是上游原始 quota（前端按 quotaPerUnit 换算） */
  remainQuota?: number;
  modelLimitsEnabled?: boolean;
  modelLimits?: string[];
  /** 批量数量，默认 1；>1 时服务端自动给名称加随机后缀 */
  count?: number;
}

export interface RelayCreatedToken {
  id: number;
  name: string;
  group: string;
  key: string;
}

/** 本地登记的外部凭据：来自其它中转服务的已有 Key，仅本地保存用于展示/复制 */
export interface ExternalCredential {
  id: string;
  name: string;
  baseUrl: string;
  key: string;
  /** 以下字段仅作本机记录展示 */
  group?: string | null;
  expiredTime?: number | null;
  unlimitedQuota: boolean;
  remainQuota?: number | null;
  createdAt: number;
}

/** 令牌编辑补丁；未传字段保持原值。expiredTime -1 = 永久，status 1=启用 2=禁用 */
export interface RelayTokenUpdate {
  name?: string;
  group?: string;
  expiredTime?: number;
  unlimitedQuota?: boolean;
  remainQuota?: number;
  modelLimitsEnabled?: boolean;
  modelLimits?: string[];
  status?: number;
}

// ── 钱包、充值与中转站账单用量 ─────────────────────────────────────────────
// 这些 DTO 只描述 Rust 适配层可以安全返回给 renderer 的字段。金额、订单
// 状态与 Token 口径由中转站提供，renderer 不自行换算或推断。
export interface RelayTopupAmountOption {
  amount: number;
  label?: string;
  creditAmount?: number;
  /** 站点给出的折扣率（如 0.96 = 省 4%）；无此字段时也可由 creditAmount 反推 */
  discount?: number;
  currency?: string;
  currencySymbol?: string;
}

export interface RelayTopupPaymentMethod {
  id: string;
  label?: string;
  enabled: boolean;
  description?: string;
}

export interface RelayTopupInfo {
  enabled: boolean;
  currency?: string;
  currencySymbol?: string;
  amountOptions?: Array<RelayTopupAmountOption | number>;
  payMethods?: RelayTopupPaymentMethod[];
  minAmount?: number;
  message?: string;
}

export type RelayTopupOrderStatus =
  | "created"
  | "pending"
  | "paid"
  | "crediting"
  | "credited"
  | "failed"
  | "expired"
  | "cancelled"
  | "refunded"
  | "unknown";

export interface RelayTopupQuote {
  amount: number;
  payAmount?: number;
  creditAmount?: number;
  currency?: string;
  currencySymbol?: string;
  expiresAt?: string | number;
}

export interface RelayTopupOrder {
  orderId?: string;
  tradeNo?: string;
  createdAt?: string;
  paidAt?: string;
  creditedAt?: string;
  amount?: number;
  payAmount?: number;
  creditAmount?: number;
  currency?: string;
  currencySymbol?: string;
  method?: string;
  status: RelayTopupOrderStatus;
  checkoutUrl?: string;
  checkoutMethod?: string;
  expiresAt?: string;
}

/** 统一充值记录：source="log" 为到账日志（与站点充值记录同源），"order" 为支付订单 */
export interface RelayRechargeRecord {
  refId: string;
  source: "order" | "log" | string;
  createdAtMs?: number;
  payAmount?: number;
  creditAmount?: number;
  currency?: string;
  currencySymbol?: string;
  method?: string;
  status: RelayTopupOrderStatus;
  note?: string;
  /** 支付截止（毫秒）；待付订单超时后 status 自动变为 expired */
  expiresAtMs?: number;
}

export interface RelayRechargeHistory {
  items: RelayRechargeRecord[];
  total?: number;
}

export interface RelayUsageModelRow {
  detailRequestCount?: number;
  detailsReconciled?: boolean;
  modelId: string;
  displayName: string;
  billingModel?: string;
  group?: string;
  tokenAliasMasked?: string;
  requestCount?: number;
  inputTokens?: number;
  outputTokens?: number;
  cacheReadTokens?: number;
  cacheWriteTokens?: number;
  totalTokens?: number;
  chargedQuota?: number;
  chargedAmount?: string;
  currency?: string;
  currencySymbol?: string;
  successCount?: number;
  failedCount?: number;
  successRate?: number;
  /** null means the server could not safely attribute the tool. */
  source?: string | null;
}

export interface RelayUsageBucket {
  timestamp: number;
  modelId: string;
  requestCount: number;
  totalTokens: number;
  chargedQuota: number;
}

export interface RelayUsageModels {
  buckets?: RelayUsageBucket[];
  detailsStatus?: "matched" | "unreconciled" | "incomplete" | "failed";
  items: RelayUsageModelRow[];
  total?: number;
  isComplete: boolean;
  asOf?: string;
  timezone?: string;
  unavailableFields?: string[];
  nextCursor?: string;
}

export interface RelayUsageQuery {
  start: string;
  end: string;
  timezone?: string;
  group?: string;
  modelName?: string;
  tokenName?: string;
  type?: string;
  cursor?: string;
  pageSize?: number;
}

// ── 重启目标工具 ────────────────────────────────────────────────────────
// renderer 只能回传 app / 后端签发的 targetId / 本次 operationId；
// 路径、PID、bundle id、shell 命令一律不可达。

export type RelayRestartReason =
  | "not_installed"
  | "platform_unsupported"
  | "config_not_shared"
  | "cli_session_unsafe"
  | "identity_unverified";

export interface RelayRestartCapability {
  app: RelayTarget;
  supported: boolean;
  installed: boolean;
  /** null = 无法安全判断（CLI 会话不做进程归属判定） */
  running: boolean | null;
  targetKind: "desktop" | "cli";
  targetId?: string;
  displayName?: string;
  readsCliConfig: boolean;
  reason?: RelayRestartReason;
}

export type RelayRestartStatus =
  | "restarted"
  | "not_running_started"
  | "cancelled"
  | "not_installed"
  | "unsupported"
  | "exit_refused"
  | "exit_timeout"
  | "launch_failed";

export interface RelayRestartResult {
  app: RelayTarget;
  targetId: string;
  status: RelayRestartStatus;
  reason?: string;
  exitedExistingProcess: boolean;
  startedNewProcess: boolean;
}

export type RelayRestartStage =
  | "checking"
  | "requesting_exit"
  | "waiting_for_exit"
  | "starting"
  | "done"
  | "failed";

export interface RelayRestartProgress {
  operationId: string;
  app: RelayTarget;
  stage: RelayRestartStage;
}

export const relayApi = {
  async login(
    baseUrl: string,
    username: string,
    password: string,
    remember = false,
  ): Promise<RelayAccountInfo> {
    return await invoke("relay_login", {
      baseUrl,
      username,
      password,
      remember,
    });
  },

  async loginWithToken(
    baseUrl: string,
    accessToken: string,
    remember = false,
  ): Promise<RelayAccountInfo> {
    return await invoke("relay_login_token", {
      baseUrl,
      accessToken,
      remember,
    });
  },

  async listSavedLogins(): Promise<RelaySavedLogin[]> {
    return invoke("relay_list_saved_logins");
  },
  async loginSaved(savedId: string): Promise<RelayAccountInfo | null> {
    return invoke("relay_login_saved", { savedId });
  },
  async forgetLogin(savedId?: string): Promise<void> {
    return invoke("relay_forget_login", { savedId });
  },
  async getAccount(): Promise<RelayAccountInfo | null> {
    return await invoke("relay_get_account");
  },

  async refreshAccount(): Promise<RelayAccountInfo> {
    return await invoke("relay_refresh_account");
  },

  /** 官方订阅配额窗口(Claude/Codex/Gemini OAuth 额度)。 */
  async getSubscriptionQuota(tool: string): Promise<SubscriptionQuota> {
    return await invoke("get_subscription_quota", { tool });
  },

  /** 登记的订阅账号（多账号轮换基础，不含凭据） */
  async listSubscriptionAccounts(): Promise<SubscriptionAccount[]> {
    return await invoke("list_subscription_accounts");
  },

  async addSubscriptionAccount(account: {
    tool: string;
    label: string;
    credential: string;
  }): Promise<string> {
    return await invoke("add_subscription_account", account);
  },

  async removeSubscriptionAccount(id: string): Promise<void> {
    return await invoke("remove_subscription_account", { id });
  },

  async getAccountQuota(id: string): Promise<SubscriptionQuota> {
    return await invoke("get_account_quota", { id });
  },

  /** 按上游 key/provider 计费统计（本地代理日志聚合） */
  async getProviderStats(params: {
    startDate?: number;
    endDate?: number;
    appType?: string;
    providerName?: string;
    model?: string;
  }): Promise<ProviderStatsRow[]> {
    return await invoke("get_provider_stats", params);
  },

  /** 路由策略：order / usage / sticky / rotate / weight / fast */
  async getRoutingStrategy(appType: string): Promise<string> {
    return await invoke("get_routing_strategy", { appType });
  },

  async setRoutingStrategy(appType: string, strategy: string): Promise<void> {
    return await invoke("set_routing_strategy", { appType, strategy });
  },

  /** provider 权重（weight 策略用，默认 1，0=沉底） */
  async getRoutingWeight(providerId: string): Promise<number> {
    return await invoke("get_routing_weight", { providerId });
  },

  async setRoutingWeight(providerId: string, weight: number): Promise<void> {
    return await invoke("set_routing_weight", { providerId, weight });
  },

  /** 手动解除休息（"立即重试"） */
  async unrestProvider(providerId: string): Promise<void> {
    return await invoke("unrest_provider", { providerId });
  },

  /** 恢复使用自动检测的系统代理（清降级冷却并重建客户端） */
  async restoreAutoProxy(): Promise<void> {
    return await invoke("restore_auto_proxy");
  },

  /** 故障转移队列（weight 编辑器 / 沉底名单映射名字用） */
  async getFailoverQueue(
    appType: string,
  ): Promise<{ provider_id: string; provider_name: string }[]> {
    return await invoke("get_failover_queue", { appType });
  },

  /** 路由实况视图：候选 + 熔断/沉底/用量/延迟/权重 */
  async getRoutingView(appType: string): Promise<RoutingView> {
    return await invoke("get_routing_view", { appType });
  },

  /** 故障转移开关与队列管理（路由页） */
  async getAutoFailoverEnabled(appType: string): Promise<boolean> {
    return await invoke("get_auto_failover_enabled", { appType });
  },

  async setAutoFailoverEnabled(
    appType: string,
    enabled: boolean,
  ): Promise<void> {
    return await invoke("set_auto_failover_enabled", { appType, enabled });
  },

  /** 关闭/开启该应用的本地路由接管；关闭会恢复接管前 Live 配置。 */
  async setProxyTakeoverForApp(
    appType: string,
    enabled: boolean,
  ): Promise<void> {
    return await invoke("set_proxy_takeover_for_app", { appType, enabled });
  },

  /** 用户语义上的“关闭路由”：先关闭自动切换，再恢复 Live 接管。 */
  async disableRoutingForApp(appType: string): Promise<void> {
    await invoke("set_auto_failover_enabled", { appType, enabled: false });
    await invoke("set_proxy_takeover_for_app", { appType, enabled: false });
  },

  /** 将 relay 目标切回官方配置，并清除该目标的 Relay 应用标记。 */
  async restoreOfficial(target: RelayTarget): Promise<RelayAccountInfo> {
    return await invoke("relay_restore_official", { target });
  },

  /** R1：「高级 → 暂停自动切换」——仅置暂停标志，不动接管/队列/应用配置 */
  async setFailoverPaused(appType: string, paused: boolean): Promise<void> {
    return await invoke("set_failover_paused", { appType, paused });
  },

  async getAvailableProvidersForFailover(
    appType: string,
  ): Promise<{ id: string; name: string }[]> {
    return await invoke("get_available_providers_for_failover", { appType });
  },

  async addToFailoverQueue(appType: string, providerId: string): Promise<void> {
    return await invoke("add_to_failover_queue", { appType, providerId });
  },

  async removeFromFailoverQueue(
    appType: string,
    providerId: string,
  ): Promise<void> {
    return await invoke("remove_from_failover_queue", { appType, providerId });
  },

  /** 该端全部线路（分组成员挑选用，含已在队列的；isPool 标记供排除分组） */
  async getAllLanes(
    appType: string,
  ): Promise<{ id: string; name: string; isPool: boolean }[]> {
    const map = await invoke<
      Record<string, { name: string; meta?: { providerType?: string } }>
    >("get_providers", { app: appType });
    return Object.entries(map).map(([id, p]) => ({
      id,
      name: p.name,
      isPool: p.meta?.providerType === "route_pool",
    }));
  },

  async updateProvidersSortOrder(
    app: string,
    updates: { id: string; sortIndex: number }[],
  ): Promise<boolean> {
    return await invoke("update_providers_sort_order", { app, updates });
  },

  /** 路由分组：自由圈选线路组成的虚拟分组线路 */
  async listRoutePools(appType: string): Promise<RoutePoolView[]> {
    return await invoke("list_route_pools", { appType });
  },

  async createRoutePool(
    appType: string,
    name: string,
  ): Promise<{ id: string }> {
    return await invoke("create_route_pool", { appType, name });
  },

  async updateRoutePool(
    appType: string,
    poolId: string,
    patch: {
      name?: string;
      members?: PoolMemberInput[];
      strategy?: string;
      models?: string[];
      rules?: RouteRule[];
    },
  ): Promise<void> {
    return await invoke("update_route_pool", {
      appType,
      poolId,
      name: patch.name ?? null,
      members: patch.members ?? null,
      strategy: patch.strategy ?? null,
      models: patch.models ?? null,
      rules: patch.rules ?? null,
    });
  },

  async deleteRoutePool(appType: string, poolId: string): Promise<void> {
    return await invoke("delete_route_pool", { appType, poolId });
  },

  /** 把中转站分组物化为该端线路并加入路由分组（幂等，不切当前供应商） */
  async addRelayGroupToPool(
    appType: string,
    poolId: string,
    group: string,
  ): Promise<RoutePoolView> {
    return await invoke("add_relay_group_to_pool", {
      appType,
      poolId,
      group,
    });
  },

  /** §3.5 T3 三张一键模板卡片：预览/成员/规则摘要/置灰原因 */
  async listRouteTemplates(appType: string): Promise<RouteTemplateSpec[]> {
    return await invoke("list_route_templates", { appType });
  },

  /** §3.7.4 成员编辑器模型下拉：每条队列线路可提供的模型 id */
  async listLaneModels(appType: string): Promise<LaneModels[]> {
    return await invoke("list_lane_models", { appType });
  },

  /** R4：决策服务配置读/写（每应用一份；key 由用户填） */
  async getDeciderConfig(appType: string): Promise<DeciderConfig | null> {
    return await invoke("get_decider_config", { appType });
  },

  async setDeciderConfig(
    appType: string,
    config: DeciderConfig,
  ): Promise<void> {
    return await invoke("set_decider_config", { appType, config });
  },

  /** §3.7.2 高级区：应用级代理配置（最多尝试线路数/首包超时等） */
  async getAppProxyConfig(appType: string): Promise<AppProxyConfig> {
    return await invoke("get_proxy_config_for_app", { appType });
  },

  async updateAppProxyConfig(config: AppProxyConfig): Promise<void> {
    return await invoke("update_proxy_config_for_app", { config });
  },

  /** 按模板一键成组（同名组已存在则更新，幂等） */
  async applyRouteTemplate(
    appType: string,
    kind: string,
  ): Promise<RoutePoolView> {
    return await invoke("apply_route_template", { appType, kind });
  },

  // R2：自动组改为请求时派生——sync_auto_groups / auto_groups_enabled
  // 命令与「自动创建路由组」开关均已移除。

  /** PII 脱敏：off(默认) / mask / warn / block */
  async getPiiMode(): Promise<string> {
    return await invoke("get_pii_mode");
  },

  async setPiiMode(mode: string): Promise<void> {
    return await invoke("set_pii_mode", { mode });
  },

  async getPiiStats(): Promise<{ mode: string; totalMasked: number }> {
    return await invoke("get_pii_stats");
  },

  async getTopupInfo(): Promise<RelayTopupInfo> {
    return await invoke("relay_get_topup_info");
  },

  async openOfficialTopup(): Promise<void> {
    await invoke("relay_open_official_topup");
  },

  async calculateTopupAmount(
    method: string,
    amount: number,
  ): Promise<RelayTopupQuote> {
    return await invoke("relay_calculate_topup_amount", { method, amount });
  },

  async createTopupPayment(
    method: string,
    amount: number,
    clientRequestId: string,
  ): Promise<RelayTopupOrder> {
    return await invoke("relay_create_topup_payment", {
      method,
      amount,
      clientRequestId,
    });
  },

  /** 与站点网页端"充值记录"同源：到账日志(type=1) ∪ 未完结支付订单 */
  async listRechargeHistory(
    page = 1,
    pageSize = 20,
  ): Promise<RelayRechargeHistory> {
    return await invoke("relay_list_recharge_history", { page, pageSize });
  },

  /** 兑换码兑换额度：与站点网页端"兑换额度"同源。返回兑换到的配额（站点未返回时为 null）。 */
  async redeemCode(key: string): Promise<number | null> {
    return await invoke("relay_redeem_code", { key });
  },

  async getUsageModels(query: RelayUsageQuery): Promise<RelayUsageModels> {
    return await invoke("relay_get_usage_models", { query });
  },

  async logout(): Promise<boolean> {
    return await invoke("relay_logout");
  },

  async listGroups(): Promise<RelayGroup[]> {
    return await invoke("relay_list_groups");
  },

  async listModels(): Promise<RelayGroupModels[]> {
    const groups = await invoke<RelayGroupModels[]>("relay_list_models");
    return groups.map((group) => ({
      ...group,
      models: group.models.map((model) => ({
        ...model,
        tags: model.tags ?? [],
      })),
    }));
  },

  /** 单条线路健康检查；deep=true 逐模型真实探测（花极少额度）。 */
  async checkGroupHealth(
    group: string,
    deep?: boolean,
  ): Promise<RelayGroupHealth> {
    return await invoke("relay_check_group_health", { group, deep });
  },

  /** 全部已有令牌的分组批量浅测（模型中心加载/刷新时跑）。 */
  async checkGroupsHealth(): Promise<RelayGroupHealth[]> {
    return await invoke("relay_check_groups_health");
  },

  async applyModel(
    group: string,
    model: string,
    options?: RelayApplyOptions,
  ): Promise<RelayApplyResult[]> {
    return await invoke("relay_apply_model", { group, model, ...options });
  },

  async exportDiagnostics(filePath: string): Promise<{ filePath: string }> {
    return await invoke("relay_export_diagnostics", { filePath });
  },

  async setApplyApps(apps: RelayApplyApps): Promise<RelayAccountInfo> {
    return await invoke("relay_set_apply_apps", {
      claude: apps.claude,
      codex: apps.codex,
      gemini: apps.gemini,
    });
  },

  async setGroupTarget(
    group: string,
    target: RelayGroupTarget | null,
  ): Promise<RelayAccountInfo> {
    return await invoke("relay_set_group_target", { group, target });
  },

  async listTokens(): Promise<RelayToken[]> {
    return await invoke("relay_list_tokens");
  },

  async createApiToken(
    options: RelayTokenCreateOptions,
  ): Promise<RelayCreatedToken[]> {
    return await invoke("relay_create_api_token", { options });
  },

  async deleteApiToken(id: number): Promise<void> {
    return await invoke("relay_delete_api_token", { id });
  },

  async getApiTokenKey(id: number): Promise<string> {
    return await invoke("relay_get_api_token_key", { id });
  },

  async updateApiToken(id: number, patch: RelayTokenUpdate): Promise<void> {
    return await invoke("relay_update_api_token", { id, patch });
  },

  async listExternalCredentials(): Promise<ExternalCredential[]> {
    return await invoke("list_external_credentials");
  },

  async addExternalCredential(input: {
    name: string;
    baseUrl: string;
    key: string;
    group?: string;
    expiredTime?: number;
    unlimitedQuota?: boolean;
    remainQuota?: number;
  }): Promise<ExternalCredential> {
    return await invoke("add_external_credential", input);
  },

  async updateExternalCredential(cred: ExternalCredential): Promise<void> {
    return await invoke("update_external_credential", { credential: cred });
  },

  async deleteExternalCredential(id: string): Promise<void> {
    return await invoke("delete_external_credential", { id });
  },

  async detectTargetInstallations(): Promise<RelayTargetInstall[]> {
    return await invoke("relay_detect_target_installations");
  },

  async openDesktopDownload(app: string): Promise<void> {
    await invoke("relay_open_desktop_download", { app });
  },

  async getToolInstallPlan(app: string): Promise<RelayToolInstallPlan> {
    return await invoke("relay_get_tool_install_plan", { app });
  },

  async envCheck(): Promise<RelayEnvCheck[]> {
    return await invoke("relay_env_check");
  },

  async envFixPlan(checkId: string): Promise<RelayEnvFixPlan> {
    return await invoke("relay_env_fix_plan", { checkId });
  },

  /** Codex 图像生成修复状态：skill 是否已装 + ~/.env 是否就绪 */
  async codexImageStatus(): Promise<{
    skillInstalled: boolean;
    envReady: boolean;
    repairable: boolean;
  }> {
    return await invoke("relay_codex_image_status");
  },

  /** 一键修复：装 skill → 写 ~/.env → 注入用户级环境变量 */
  async codexImageFix(): Promise<void> {
    return await invoke("relay_codex_image_fix");
  },

  async envFix(checkId: string): Promise<void> {
    await invoke("relay_env_fix", { checkId });
  },

  async checkUpdate(): Promise<RelayUpdateCheck> {
    return await invoke("relay_check_update");
  },

  async logFrontendError(message: string): Promise<void> {
    await invoke("relay_log_frontend_error", { message });
  },

  async launchTarget(app: RelayTarget, mode: "desktop" | "cli"): Promise<void> {
    return await invoke("relay_launch_target", { app, mode });
  },

  async getRestartCapabilities(): Promise<RelayRestartCapability[]> {
    return await invoke("relay_get_restart_capabilities");
  },

  async restartTarget(
    app: RelayTarget,
    targetId: string,
    operationId: string,
  ): Promise<RelayRestartResult> {
    return await invoke("relay_restart_target", { app, targetId, operationId });
  },
};

/** 自建统一供应商（跨应用共享一份 baseUrl/apiKey/model），对应后端
 * `get_universal_providers`/`upsert_universal_provider`/`switch_provider`。 */
export interface UniversalProviderApps {
  claude: boolean;
  codex: boolean;
  gemini: boolean;
  grok: boolean;
}
export interface RoutingViewRow {
  providerId: string;
  providerName: string;
  circuit: "closed" | "half_open" | "open" | "none";
  /** 休息截止 epoch 秒；未休息为 undefined */
  restUntilEpoch?: number;
  /** 休息原因分类（Auth/RateLimit/Transport 等） */
  restClass?: string;
  /** §5.10 后台探测的下一次探测时刻 epoch 秒；不在探测计划中为 undefined */
  probeNextEpoch?: number;
  todayRequests: number;
  avgLatencyMs: number | null;
  /** 近 24h 成功率 0-1；null=无请求记录 */
  successRate: number | null;
  weight: number;
  isCurrent: boolean;
  /** 路由分组行的成员线路（非分组为空） */
  poolMembers?: PoolMemberView[];
  /** 路由分组行的模型过滤模式（非分组为空） */
  poolModels?: string[];
  /** 分组内策略（非分组 undefined） */
  poolStrategy?: string;
  /** 该线路最后一次实际处理请求的时间（秒）；从未服务过为 undefined */
  lastUsedAt?: number;
  /** 正在服务请求中（"回答中"徽标） */
  inFlight?: boolean;
  /** 分组行：正在服务的成员线路名 */
  inFlightNames?: string[];
  /** §8.5 首字节衰减平均（ms）；无测量值为空 */
  firstByteMs?: number;
  /** §8.5 分组倍率（relay 分组线路）；无读数为空 */
  groupRatio?: number;
  /** §5.9 慢档标记 */
  slow?: boolean;
}

/** §3.1 T0 分组成员：线路 + 可选指定模型/推理强度 */
export interface PoolMemberView {
  id: string;
  name: string;
  /** 成员指定模型（undefined=沿用客户端请求模型） */
  model?: string;
  /** 成员指定推理强度（undefined=沿用客户端请求值） */
  effort?: string;
}

/** 写成员参数：裸 id（沿用请求模型）或 {lane,model?,effort?} 对象 */
export type PoolMemberInput =
  | string
  | { lane: string; model?: string; effort?: string };

/** §3.3 路由规则：已设条件 AND 命中，useLane/useModel 命名的成员排第一 */
export interface RouteRule {
  useLane: string;
  useModel?: string;
  /** 压缩请求 */
  compact?: boolean;
  /** 请求带图片输入 */
  images?: boolean;
  /** 推理强度 ≥ 该档；"on"=显式带了任意强度 */
  effort?: string;
  /** 推理强度 ≤ 该档（要求请求显式带强度） */
  effortMax?: string;
  /** 上下文 ≥ N token */
  tokens?: number;
  /** R4：决策服务判出的意图名（需已配置决策服务） */
  intent?: string;
}

export interface RoutePoolView {
  id: string;
  name: string;
  strategy: string;
  members: PoolMemberView[];
  /** 模型匹配模式（* 通配，小写）；空=承接所有模型 */
  models: string[];
  /** §3.3 规则列表（按声明顺序评估） */
  rules?: RouteRule[];
  /** §3.5 自动生成的组（rd/auto/<model>，未被用户改过） */
  auto?: boolean;
  inQueue: boolean;
}

/** §3.5 T3 模板卡片（list_route_templates 返回） */
export interface RouteTemplateSpec {
  /** "smart" | "thrifty" | "steady" */
  kind: string;
  /** 生成的分组名 */
  name: string;
  /** 卡片预览，如 "gpt-6.1-sol → gpt-5.6-luna" */
  preview: string;
  /** 规则的一句话描述 */
  rulesSummary: string;
  /** 成员视图：{lane, laneName, model, effort} */
  members: {
    lane: string;
    laneName?: string;
    model?: string;
    effort?: string;
  }[];
  rules: RouteRule[];
  /** 置灰原因；缺省=可添加 */
  disabled?: string;
}

/** §3.7.4 成员编辑器：某条线路可提供的模型列表 */
export interface LaneModels {
  id: string;
  name: string;
  models: string[];
}

/** §3.7.2 高级区读写的应用级代理配置（camelCase 与后端一致） */
export interface AppProxyConfig {
  appType: string;
  enabled: boolean;
  autoFailoverEnabled: boolean;
  /** 最多尝试几条线路（0=全部候选） */
  maxRetries: number;
  /** 流式首包超时（秒） */
  streamingFirstByteTimeout: number;
  streamingIdleTimeout: number;
  nonStreamingTimeout: number;
  circuitFailureThreshold: number;
  circuitSuccessThreshold: number;
  circuitTimeoutSeconds: number;
  circuitErrorRateThreshold: number;
  circuitMinRequests: number;
}

/** 最近一条代理请求的路由回放行 */
export interface RecentRequest {
  providerId: string;
  providerName: string;
  /** 客户端请求的模型名 */
  requestModel?: string;
  /** 实际发往上游的模型名 */
  upstreamModel?: string;
  statusCode: number;
  errorMessage?: string;
  durationMs?: number;
  createdAt: number;
  /** §3.6 T5：命中的分组规则/同轮沿用说明（"为什么用这个模型"） */
  routeWhy?: string;
  /** U10：实际发出的推理强度 */
  reasoningEffort?: string;
}

/** U10：最近一次实发尝试（路由页「当前」行；失败也算） */
export interface LatestAttempt {
  providerId: string;
  /** 实际发往上游的模型名 */
  model: string;
  /** 实际发出的推理强度 */
  reasoningEffort?: string;
}

export interface RoutingView {
  strategy: string;
  /** R1：自动切换是否生效（派生：接管 && 未暂停 && 线路 ≥2） */
  failoverEnabled: boolean;
  /** R1：该应用是否已被 RelayDesk 接管（未接管时卡片只显示一行说明） */
  takenOver?: boolean;
  /** R1：「高级 → 暂停自动切换」开关状态 */
  failoverPaused?: boolean;
  /** R1：队列里启用的真实线路数（分组不计） */
  enabledLanes?: number;
  strategyActive: boolean;
  candidates: RoutingViewRow[];
  /** 自动检测代理被降级绕过的冷却截止 epoch 秒 */
  autoProxyBypassUntil?: number;
  /** 最近几条代理请求回放（倒序） */
  recentRequests?: RecentRequest[];
  /** U10：最近一次实发尝试（含失败）；无尝试记录为 undefined */
  latestAttempt?: LatestAttempt;
  /** R4：决策服务已配置（据此显示意图条件/成员自动档） */
  deciderConfigured?: boolean;
  /** R4：最近一次意图判断失败原因（分组上展示；成功后清除） */
  intentFailure?: string;
}

/** R4：决策服务配置（settings `decider:{app}`） */
export interface DeciderConfig {
  /** "jev" | "vercel" | "bailian" | "custom" */
  kind: string;
  /** bailian/custom 的服务地址；jev/vercel 用固定地址 */
  baseUrl: string;
  apiKey: string;
  /** 决策模型；空 = jev-latest */
  model: string;
  /** 等待秒数；0 = 默认 8s */
  timeoutSecs: number;
}

export interface UniversalProvider {
  id: string;
  name: string;
  providerType: string;
  apps: UniversalProviderApps;
  baseUrl: string;
  apiKey: string;
  /** 附加 key（第 2..N 把）；apiKey 为首 key。多 key 时每把物化一条路由线路 */
  apiKeys?: string[];
  models?: {
    claude?: { model?: string; modelList?: string[] };
    /** model=默认模型；modelList=组内全集 → codex 目录（会话端自选） */
    codex?: { model?: string; modelList?: string[] };
    gemini?: { model?: string };
    grok?: { model?: string };
  };
  websiteUrl?: string;
  notes?: string;
  icon?: string;
  iconColor?: string;
  meta?: unknown;
  createdAt?: number;
  sortIndex?: number;
}

export const universalApi = {
  async list(): Promise<Record<string, UniversalProvider>> {
    return await invoke("get_universal_providers");
  },
  async upsert(provider: UniversalProvider): Promise<boolean> {
    return await invoke("upsert_universal_provider", { provider });
  },
  async remove(id: string): Promise<boolean> {
    return await invoke("delete_universal_provider", { id });
  },
  async sync(id: string): Promise<boolean> {
    return await invoke("sync_universal_provider", { id });
  },
  /** 使某应用的 universal 子供应商成为当前（写 live + 触发 claude 桌面端 side effects） */
  async activate(app: RelayTarget, universalId: string): Promise<void> {
    await invoke("switch_provider", {
      app,
      id: `universal-${app}-${universalId}`,
    });
  },
  /** 请求地址连通性测速：返回每个 URL 的延迟(ms)/HTTP 状态/错误 */
  async testEndpoints(urls: string[]): Promise<
    {
      url: string;
      latency: number | null;
      status: number | null;
      error: string | null;
    }[]
  > {
    return await invoke("test_api_endpoints", { urls, timeoutSecs: 8 });
  },
  /** 通过 OpenAI 兼容 GET /v1/models 拉取供应商可用模型 */
  async fetchProviderModels(
    baseUrl: string,
    apiKey: string,
  ): Promise<{ id: string; ownedBy?: string }[]> {
    return await invoke("fetch_models_for_config", { baseUrl, apiKey });
  },
};

/** 给尚未配置的中转站分组生成一次性建议；模型名不参与路由。 */
export function inferRelayTargets(
  group: string,
  model?: string,
): RelayTarget[] {
  // 模型名/组名可识别其家族才精确路由（claude-opus-5.5 在 opus 组也归 claude）。
  // 无法识别返回空：中转站协议自适应，未知模型应落到"全部已启用目标"，
  // 由调用方用 applyApps 过滤——不再瞎猜某个具体客户端。
  const text = `${model ?? ""} ${group}`.toLowerCase();
  if (/(claude|opus|sonnet|haiku)/.test(text)) return ["claude"];
  if (/gemini/.test(text)) return ["gemini"];
  if (/(gpt|chatgpt|codex|\bo[0-9])/.test(text)) return ["codex"];
  if (/(grok|xai)/.test(text)) return ["grok"];
  return [];
}

/** 识别仅部署工具（不接中转站写入）：Cognition SWE 系列等 → Devin。
 *  用于在应用目标/分组路由里把"归属 Devin"如实标出来。 */
export function inferDeployTools(group: string, model?: string): string[] {
  const text = `${model ?? ""} ${group}`.toLowerCase();
  if (/(swe|devin|cognition)/.test(text)) return ["devin"];
  return [];
}

/**
 * 按中转站 /api/status 返回的配置格式化额度。
 * 没有可信货币配置时保留原始 quota 单位，绝不猜测美元或人民币。
 */
export function formatRelayQuota(
  quota: number,
  config: RelayCurrencyConfig,
  options?: { fractionDigits?: number },
): string {
  const raw = new Intl.NumberFormat().format(quota);
  if (
    config.displayInCurrency === false ||
    config.quotaDisplayType === "TOKENS" ||
    (!config.currencySymbol?.trim() && !config.currencyCode?.trim()) ||
    !config.quotaPerUnit ||
    !Number.isFinite(config.quotaPerUnit) ||
    config.quotaPerUnit <= 0
  ) {
    return `${raw} quota`;
  }
  const rate =
    config.quotaDisplayType === "CUSTOM"
      ? config.customCurrencyExchangeRate
      : 1;
  if (rate === undefined || !Number.isFinite(rate) || rate <= 0)
    return `${raw} quota`;
  const amount = (quota / config.quotaPerUnit) * rate;
  const fractionDigits = options?.fractionDigits;
  const formatted = new Intl.NumberFormat(undefined, {
    minimumFractionDigits: fractionDigits ?? 2,
    maximumFractionDigits:
      fractionDigits ?? (Math.abs(amount) > 0 && Math.abs(amount) < 1 ? 6 : 2),
  }).format(amount);
  const symbol = config.currencySymbol?.trim();
  if (symbol) return `${symbol}${formatted}`;
  const code = config.currencyCode?.trim();
  return code ? `${formatted} ${code}` : `${formatted} quota`;
}

/**
 * Display a server-calculated monetary value without treating an ISO currency
 * code as a prefix. The explicit server symbol wins; otherwise the code is a
 * suffix so values render as `10.50 CNY` rather than `CNY10.50`.
 */
export function formatRelayMoney(
  amount: string | number,
  config: Pick<RelayCurrencyConfig, "currencyCode" | "currencySymbol">,
): string {
  const value = String(amount).trim();
  if (!value) return "—";
  const symbol = config.currencySymbol?.trim();
  if (symbol) return value.startsWith(symbol) ? value : `${symbol}${value}`;
  const code = config.currencyCode?.trim();
  if (!code) return value;
  return value.toUpperCase().includes(code.toUpperCase())
    ? value
    : `${value} ${code}`;
}
