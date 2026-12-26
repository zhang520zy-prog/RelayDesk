import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import {
  ChevronDown,
  ChevronRight,
  ChevronUp,
  RefreshCw,
  X,
} from "lucide-react";
import {
  relayApi,
  type AppProxyConfig,
  type DeciderConfig,
  type PoolMemberInput,
  type RelayGroup,
  type RoutePoolView,
  type RouteRule,
  type RouteTemplateSpec,
  type RoutingView,
  type RoutingViewRow,
} from "@/lib/api/relay";
import { targetLabels } from "../state/useRelayApply";
import { TOOL_VENDORS } from "../environment/toolIcons";
import { Action } from "../ui";
import { ConfirmDialog } from "../ConfirmDialog";

const ROUTED_APPS = ["claude", "codex", "gemini", "grokbuild"] as const;

/** apply 生成的分组线路 child id：universal-<app>-relay-<group>[-kN] */
/** 托管订阅账号物化的线路 id：codex-acct-<account_id> */
const ACCOUNT_LANE_RE = /^codex-acct-.+$/;

function relayGroupOf(app: string, providerId: string): string | null {
  const m = new RegExp(`^universal-${app}-relay-(.+?)(-k\\d+)?$`).exec(
    providerId,
  );
  return m ? m[1] : null;
}

// §8.5/D5 应用级"高级"只保留 smart/order/rotate/weight；
// fast/usage/sticky 已迁移为 smart（8.4）。
const STRATEGIES = ["smart", "order", "rotate", "weight"] as const;
// 分组策略同 D5：只保留四种；存量 fast/usage 后端读取时归一 smart
const POOL_STRATEGIES = ["smart", "order", "rotate", "weight"] as const;
// §3.7.4 成员推理强度下拉（空 = 跟随请求）；档序对齐 route_pool::effort_rank
const EFFORT_LEVELS = [
  "minimal",
  "low",
  "medium",
  "high",
  "xhigh",
  "max",
] as const;
// §3.7.4 新增规则的条件选项（R4：已配置决策服务时另有「意图」）
const RULE_CONDS = [
  "compact",
  "images",
  "effort",
  "effortMax",
  "tokens",
  "intent",
] as const;
type RuleDraft = {
  cond: string;
  effort: string;
  tokens: string;
  intent: string;
  member: string;
};

function AppRoutingCard({
  app,
  refreshToken,
  initialView,
  onViewLoaded,
}: {
  app: string;
  refreshToken: number;
  initialView?: RoutingView | null;
  onViewLoaded?: (app: string, v: RoutingView | null) => void;
}) {
  const { t } = useTranslation("relaydesk");
  const [view, setView] = useState<RoutingView | null>(initialView ?? null);
  const [error, setError] = useState(false);
  const [actionError, setActionError] = useState<string | null>(null);
  const [available, setAvailable] = useState<{ id: string; name: string }[]>(
    [],
  );
  const [pools, setPools] = useState<RoutePoolView[]>([]);
  const [allLanes, setAllLanes] = useState<
    { id: string; name: string; isPool: boolean }[]
  >([]);
  const [relayGroups, setRelayGroups] = useState<RelayGroup[]>([]);
  // §3.5 T3 一键模板卡片；§3.7.3 卡片收进"从模板开始"
  const [templates, setTemplates] = useState<RouteTemplateSpec[]>([]);
  const [tplOpen, setTplOpen] = useState(false);
  // 分组卡两态：editingPools[id]=true 时显示改名/策略/成员编辑控件，否则纯展示
  const [editingPools, setEditingPools] = useState<Record<string, boolean>>({});
  const [deletingPool, setDeletingPool] = useState<RoutePoolView | null>(null);
  // §3.7.6 最近请求行点开看"这次请求是怎么路由的"
  const [expandedReqs, setExpandedReqs] = useState<Record<string, boolean>>({});
  // §3.7.4 成员编辑器的每线路模型目录 + 规则草稿
  const [laneModels, setLaneModels] = useState<Record<string, string[]>>({});
  const [ruleDrafts, setRuleDrafts] = useState<Record<string, RuleDraft>>({});
  // §3.7.2 高级区：最多尝试线路数 / 首包超时（应用级代理配置）
  const [appCfg, setAppCfg] = useState<AppProxyConfig | null>(null);
  // R4：决策服务配置（null=未配置；表单草稿按字段增量改）
  const [deciderCfg, setDeciderCfg] = useState<DeciderConfig | null>(null);
  // R3：四分区折叠状态本地持久化；reorder=线路排序模式（才显示 ↑↓✕）
  const [reorder, setReorder] = useState(false);
  const foldKey = `relaydesk.routingFolded.${app}`;
  const [folds, setFolds] = useState<Record<string, boolean>>(() => {
    try {
      return JSON.parse(localStorage.getItem(foldKey) ?? "{}");
    } catch {
      return {};
    }
  });
  const folded = (key: string) =>
    folds[key] ??
    (key.startsWith("lane:") || key === "pools" || key === "advanced");
  const setFold = (key: string, f: boolean) =>
    setFolds((m) => {
      const next = { ...m, [key]: f };
      try {
        localStorage.setItem(foldKey, JSON.stringify(next));
      } catch {
        /* noop */
      }
      return next;
    });
  // R1：未接管的应用只拉轻量视图（一行说明 + 接管入口），不加载线路/分组
  const loadDetails = (v: RoutingView) => {
    if (v.takenOver === false) {
      setAvailable([]);
      return;
    }
    relayApi
      .getAvailableProvidersForFailover(app)
      .then(setAvailable)
      .catch(() => {});
    relayApi
      .listRoutePools(app)
      .then(setPools)
      .catch(() => {});
    relayApi
      .getAllLanes(app)
      .then(setAllLanes)
      .catch(() => {});
    // 中转分组列表需登录态；未登录时成员选择器只显示已有线路
    relayApi
      .listGroups()
      .then(setRelayGroups)
      .catch(() => setRelayGroups([]));
    relayApi
      .listRouteTemplates(app)
      .then(setTemplates)
      .catch(() => setTemplates([]));
    relayApi
      .listLaneModels(app)
      .then((rows) =>
        setLaneModels(Object.fromEntries(rows.map((r) => [r.id, r.models]))),
      )
      .catch(() => {});
    relayApi
      .getAppProxyConfig(app)
      .then(setAppCfg)
      .catch(() => setAppCfg(null));
    relayApi
      .getDeciderConfig(app)
      .then(setDeciderCfg)
      .catch(() => setDeciderCfg(null));
  };
  const refresh = () => {
    relayApi
      .getRoutingView(app)
      .then((v) => {
        setView(v);
        setError(false);
        loadDetails(v);
        onViewLoaded?.(app, v);
      })
      .catch(() => {
        setError(true);
        onViewLoaded?.(app, null);
      });
  };
  // 每次 app 或 refreshToken 变化就拉取 view（写操作完成后 write() 也调 refresh）
  useEffect(() => {
    refresh();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [app, refreshToken]);

  // 路由实况每 5s 轻量自刷：让"最近使用"徽标跟上实际流量；
  // 同时上报给状态条（onViewLoaded），tab 状态不腐化
  useEffect(() => {
    const id = setInterval(() => {
      relayApi
        .getRoutingView(app)
        .then((v) => {
          setView(v);
          setError(false);
          onViewLoaded?.(app, v);
        })
        .catch(() => {});
    }, 5000);
    return () => clearInterval(id);
  }, [app]);

  const write = async (fn: () => Promise<unknown>) => {
    try {
      setActionError(null);
      await fn();
    } catch (e) {
      setActionError(typeof e === "string" ? e : String(e));
    } finally {
      refresh();
    }
  };

  const move = (from: number, delta: number) => {
    if (!view) return;
    const ids = view.candidates.map((c) => c.providerId);
    const to = from + delta;
    if (to < 0 || to >= ids.length) return;
    [ids[from], ids[to]] = [ids[to], ids[from]];
    void write(() =>
      relayApi.updateProvidersSortOrder(
        app,
        ids.map((id, i) => ({ id, sortIndex: i + 1 })),
      ),
    );
  };

  const newestUsedAt = Math.max(
    0,
    ...(view?.candidates ?? []).map((c) => c.lastUsedAt ?? 0),
  );
  const nowSec = Math.floor(Date.now() / 1000);
  // S1-8：最近一次请求超过 24h → 首字节/成功率是陈旧数据，
  // 标"无近期数据"，"较慢"徽标也不显示
  const laneDataStale = (c: { lastUsedAt?: number }) =>
    c.lastUsedAt != null && nowSec - c.lastUsedAt > 24 * 3600;
  // U1/R1：线路数只数队列里启用的真实线路（后端统一口径），分组不计入
  const laneCount =
    view?.enabledLanes ??
    (view?.candidates ?? []).filter((c) => c.poolStrategy == null).length;
  const todayTotal = (view?.candidates ?? []).reduce(
    (n, c) => n + c.todayRequests,
    0,
  );
  // 非当天的请求必须带日期：否则三天前的 19:13 看起来像刚刚发生（critique R2 P0）
  const isToday = (ts: number) =>
    new Date(ts * 1000).toDateString() === new Date().toDateString();
  const fmtDate = (ts: number) => {
    const d = new Date(ts * 1000);
    return `${String(d.getMonth() + 1).padStart(2, "0")}-${String(
      d.getDate(),
    ).padStart(2, "0")}`;
  };
  const fmtTime = (ts: number) => {
    const d = new Date(ts * 1000);
    const hms = `${String(d.getHours()).padStart(2, "0")}:${String(
      d.getMinutes(),
    ).padStart(2, "0")}:${String(d.getSeconds()).padStart(2, "0")}`;
    return isToday(ts) ? hms : `${fmtDate(ts)} ${hms}`;
  };
  const fmtClock = (ts: number) => {
    const d = new Date(ts * 1000);
    const hm = `${String(d.getHours()).padStart(2, "0")}:${String(
      d.getMinutes(),
    ).padStart(2, "0")}`;
    return isToday(ts) ? hm : `${fmtDate(ts)} ${hm}`;
  };

  // §3.7.2/U10 顶部状态条：最近一次实发尝试（失败也算）落在哪条线路、
  // 什么模型 · 推理强度；route_why 仍取最近一条请求日志
  const latestReq = view?.recentRequests?.[0];
  const latestAttempt = view?.latestAttempt;
  const latestLane = latestAttempt
    ? view?.candidates.find((c) => c.providerId === latestAttempt.providerId)
    : undefined;

  // §3.7.4/3.7.6 规则一句话化：条件 AND 连接 + 目标成员
  const ruleCondText = (r: RouteRule) => {
    const parts: string[] = [];
    if (r.compact) parts.push(t("ruleCondCompact"));
    if (r.images) parts.push(t("ruleCondImages"));
    if (r.effort) parts.push(t("ruleCondEffort", { v: r.effort }));
    if (r.effortMax) parts.push(t("ruleCondEffortMax", { v: r.effortMax }));
    if (r.tokens != null) parts.push(t("ruleCondTokens", { n: r.tokens }));
    if (r.intent) parts.push(t("ruleCondIntent", { v: r.intent }));
    return parts.join(t("ruleAnd"));
  };
  const ruleTargetText = (pool: RoutePoolView, r: RouteRule) => {
    const m =
      pool.members.find(
        (x) => x.id === r.useLane && (!r.useModel || x.model === r.useModel),
      ) ?? pool.members.find((x) => x.id === r.useLane);
    return m ? `${m.name}${m.model ? `·${m.model}` : ""}` : r.useLane;
  };
  const memberChainText = (pool: RoutePoolView) =>
    pool.members
      .map(
        (m) =>
          `${m.name}${m.model ? `·${m.model}` : ""}${m.effort ? `@${m.effort}` : ""}`,
      )
      .join(" → ");
  // 成员视图 → 写回参（保 model/effort 规格）
  const memberInputs = (pool: RoutePoolView): PoolMemberInput[] =>
    pool.members.map((x) => ({ lane: x.id, model: x.model, effort: x.effort }));
  // rd/<名> 请求模型 → 分组显示名（找不到原样回退）
  const poolTarget = (model?: string) => {
    if (!model?.startsWith("rd/")) return null;
    const want = model.slice(3).toLowerCase();
    const p = pools.find((p) => p.name.toLowerCase() === want);
    return t("poolTarget", { name: p?.name ?? model.slice(3) });
  };
  const restClassLabel = (cls?: string) =>
    cls ? t(`restClass_${cls}`, { defaultValue: cls }) : "";

  // R3：线路区只渲染真实线路；同一中转站 ≥3 条折叠为一行（排序模式不折叠）
  type LaneItem = { c: RoutingViewRow; idx: number };
  const laneItems: LaneItem[] = (view?.candidates ?? [])
    .map((c, idx) => ({ c, idx }))
    .filter((x) => !x.c.poolMembers?.length);
  const laneGroups: {
    kind: "fold" | "flat";
    key: string;
    items: LaneItem[];
  }[] = [];
  {
    const counts = new Map<string, number>();
    for (const { c } of laneItems) {
      const g = relayGroupOf(app, c.providerId);
      if (g) counts.set(g, (counts.get(g) ?? 0) + 1);
    }
    const seen = new Set<string>();
    for (const it of laneItems) {
      const g = relayGroupOf(app, it.c.providerId);
      if (g && !reorder && (counts.get(g) ?? 0) >= 3) {
        if (!seen.has(g)) {
          seen.add(g);
          laneGroups.push({
            kind: "fold",
            key: g,
            items: laneItems.filter(
              (x) => relayGroupOf(app, x.c.providerId) === g,
            ),
          });
        }
      } else {
        laneGroups.push({
          kind: "flat",
          key: it.c.providerId,
          items: [it],
        });
      }
    }
  }
  const laneRow = (c: RoutingViewRow, idx: number) => (
    <div key={c.providerId} className="rd-route-live__row">
      <span className="rd-route-live__row-pos">#{idx + 1}</span>
      <span className="rd-route-live__row-name" title={c.providerName}>
        {c.providerName}
        {c.isCurrent ? ` · ${t("current")}` : ""}
      </span>
      {/* 徽标放在名称外：名称超长省略时徽标不能被一起截掉 */}
      {ACCOUNT_LANE_RE.test(c.providerId) && (
        <span className="rd-route-live__row-group">
          {t("routingAccountLane")}
        </span>
      )}
      {c.inFlight && (
        <span className="rd-route-live__row-serving">
          {t("laneServing", {
            name: c.inFlightNames?.[0] ?? c.providerName,
          })}
        </span>
      )}
      {c.restUntilEpoch != null ? (
        <span className="rd-route-live__row-state rd-route-live__row-state--rest">
          {t("restUntilLabel", {
            time: fmtClock(c.restUntilEpoch),
            cls: restClassLabel(c.restClass),
          })}
          {c.probeNextEpoch != null &&
            ` · ${t("probeHint", { time: fmtClock(c.probeNextEpoch) })}`}
        </span>
      ) : (
        <span className="rd-route-live__row-state">{t("laneStateReady")}</span>
      )}
      {c.restUntilEpoch != null && (
        <button
          type="button"
          className="rd-sunk-badge"
          onClick={() =>
            void write(() => relayApi.unrestProvider(c.providerId))
          }
        >
          {t("retryNow")}
        </button>
      )}
      {laneDataStale(c) ? (
        <span className="rd-route-live__row-stat">{t("noRecentData")}</span>
      ) : (
        <>
          <span className="rd-route-live__row-stat">
            {c.firstByteMs != null
              ? t("firstByte", { ms: Math.round(c.firstByteMs) })
              : t("firstByteNone")}
          </span>
          {c.slow === true && (
            <span className="rd-route-live__row-stat rd-route-live__row-stat--bad">
              {t("laneSlow")}
            </span>
          )}
        </>
      )}
      {c.groupRatio != null && (
        <span className="rd-route-live__row-stat">
          {t("laneGroupRatio", { r: c.groupRatio })}
        </span>
      )}
      <span className="rd-route-live__row-stat">
        {t("todayCount", { n: c.todayRequests })}
      </span>
      {c.avgLatencyMs != null && (
        <span className="rd-route-live__row-stat">
          {t("avgLatency", { ms: c.avgLatencyMs })}
        </span>
      )}
      {c.successRate != null && !laneDataStale(c) && (
        <span
          className={`rd-route-live__row-stat${c.successRate < 1 ? " rd-route-live__row-stat--bad" : ""}`}
        >
          {`${t("successRate")} ${Math.round(c.successRate * 100)}%`}
        </span>
      )}
      {view?.strategy === "weight" && (
        <input
          type="number"
          className="rd-route-live__row-weight"
          min={0}
          max={16}
          value={c.weight}
          aria-label={`${c.providerName} ${t("weightEditor")}`}
          onChange={(e) =>
            void write(() =>
              relayApi.setRoutingWeight(
                c.providerId,
                Math.max(0, Math.min(16, Math.floor(Number(e.target.value)))),
              ),
            )
          }
        />
      )}
      {reorder && (
        <span className="rd-route-live__row-mgmt">
          <button
            type="button"
            aria-label={`${c.providerName} ${t("moveUp")}`}
            disabled={idx === 0}
            onClick={() => move(idx, -1)}
          >
            <ChevronUp size={13} />
          </button>
          <button
            type="button"
            aria-label={`${c.providerName} ${t("moveDown")}`}
            disabled={idx === (view?.candidates.length ?? 0) - 1}
            onClick={() => move(idx, 1)}
          >
            <ChevronDown size={13} />
          </button>
          <button
            type="button"
            aria-label={`${c.providerName} ${t("queueRemove")}`}
            title={t("queueRemoveHint")}
            onClick={() =>
              void write(() =>
                relayApi.removeFromFailoverQueue(app, c.providerId),
              )
            }
          >
            <X size={13} />
          </button>
        </span>
      )}
    </div>
  );

  return (
    <section className="rd-setting-section">
      {!view && !error && (
        <div
          className="rd-route-skeleton"
          role="status"
          aria-label={t("loading")}
        >
          <i />
          <i />
          <i />
        </div>
      )}
      {error && (
        <p className="rd-routing-state">{t("groupRoutingLoadFailed")}</p>
      )}
      {view?.autoProxyBypassUntil != null && (
        <p className="rd-routing-state">
          <span title={t("proxyBypassedHint")}>
            {t("proxyBypassed", { time: fmtClock(view.autoProxyBypassUntil) })}
          </span>{" "}
          <button
            type="button"
            className="rd-sunk-badge"
            onClick={() => void write(() => relayApi.restoreAutoProxy())}
          >
            {t("restoreProxy")}
          </button>
        </p>
      )}
      {view?.takenOver === false && (
        <p className="rd-routing-state">
          {t("routingUntaken", { app: appDisplayName(app) })}{" "}
          <button
            type="button"
            className="rd-sunk-badge"
            onClick={() =>
              void write(() => relayApi.setAutoFailoverEnabled(app, true))
            }
          >
            {t("routingTakeover")}
          </button>
        </p>
      )}
      {view?.takenOver !== false && view && (
        <p className="rd-routing-state">
          {t("routingTakenOverOn", { app: appDisplayName(app) })}{" "}
          <button
            type="button"
            className="rd-sunk-badge"
            onClick={() => void write(() => relayApi.disableRoutingForApp(app))}
          >
            {t("routingDisable")}
          </button>
        </p>
      )}
      {actionError && (
        <p className="rd-routing-error" role="alert">
          {actionError}
        </p>
      )}
      {view && view.takenOver !== false && (
        <>
          {(latestAttempt || latestReq) && (
            <div className="rd-route-now">
              <p className="rd-route-now__line">
                {t("currentRoute", {
                  lane: latestAttempt
                    ? (latestLane?.providerName ?? latestAttempt.providerId)
                    : (latestReq?.providerName ?? "—"),
                  model: (() => {
                    // 请求模型 → 实发模型：两者不同（被分组改写）时都写，和请求行对得上
                    const sent = latestAttempt
                      ? `${latestAttempt.model}${
                          latestAttempt.reasoningEffort
                            ? ` · ${latestAttempt.reasoningEffort}`
                            : ""
                        }`
                      : (latestReq?.upstreamModel ?? latestReq?.requestModel);
                    const asked = latestReq?.requestModel;
                    if (!sent) return asked ?? "—";
                    const sentModel =
                      latestAttempt?.model ?? latestReq?.upstreamModel;
                    // rd/ 开头是 RelayDesk 内部路由别名，不当作用户请求的模型名展示
                    return asked &&
                      !asked.startsWith("rd/") &&
                      asked !== sentModel
                      ? t("routeModelRewritten", { asked, sent })
                      : sent;
                  })(),
                  fb:
                    latestLane?.firstByteMs != null
                      ? `${(latestLane.firstByteMs / 1000).toFixed(1)}s`
                      : t("noData"),
                })}
                {latestLane?.inFlight && (
                  <span className="rd-route-live__row-serving">
                    {t("currentRouteServing")}
                  </span>
                )}
              </p>
              <p className="rd-route-now__why">
                {t("routeWhyLabel", {
                  why: latestReq?.routeWhy ?? t("routeWhyDefault"),
                })}
              </p>
            </div>
          )}
          <p
            className={`rd-route-live__status${view.failoverEnabled && todayTotal > 0 ? " rd-route-live__status--on" : ""}`}
          >
            {view.failoverEnabled
              ? todayTotal > 0
                ? `${t("routingStatusActive", {
                    lanes: laneCount,
                    count: todayTotal,
                  })}${
                    newestUsedAt > 0
                      ? ` · ${t("routingStatusLastAt", { time: fmtTime(newestUsedAt) })}`
                      : ""
                  }`
                : latestReq
                  ? t("routingStatusIdleToday", {
                      lanes: laneCount,
                      time: fmtClock(latestReq.createdAt),
                    })
                  : t("routingStatusWaiting", { lanes: laneCount })
              : view.failoverPaused
                ? t("routingPaused")
                : t("routingAutoOff", { lanes: laneCount })}
          </p>
          <details
            className="rd-sec"
            open={!folded("recent")}
            onToggle={(e) => setFold("recent", !e.currentTarget.open)}
          >
            <summary>{t("recentSection")}</summary>
            {(view.recentRequests?.length ?? 0) === 0 ? (
              <p className="rd-routing-state">{t("recentEmpty")}</p>
            ) : (
              <div className="rd-route-recent">
                {view.recentRequests!.map((r, i) => {
                  const key = `${r.providerId}-${r.createdAt}-${i}`;
                  const open = !!expandedReqs[key];
                  const target = poolTarget(r.requestModel) ?? r.providerName;
                  // 行内列宽有限：缺耗时显示"—"，完整说明放 title 和展开详情
                  const dur =
                    r.durationMs != null
                      ? `${(r.durationMs / 1000).toFixed(1)}s`
                      : "—";
                  return (
                    <div key={key}>
                      <div className="rd-route-recent__row">
                        <span className="rd-route-recent__time">
                          {fmtTime(r.createdAt)}
                        </span>
                        <span
                          className="rd-route-recent__model"
                          title={r.requestModel}
                        >
                          {r.requestModel ?? "—"}
                        </span>
                        <span className="rd-route-recent__arrow">→</span>
                        <span
                          className="rd-route-recent__lane"
                          title={r.providerName}
                        >
                          {r.providerName}
                        </span>
                        <span
                          className={`rd-route-recent__status${
                            r.statusCode >= 400
                              ? " rd-route-recent__status--bad"
                              : ""
                          }`}
                        >
                          {r.statusCode}
                        </span>
                        <span
                          className="rd-route-recent__dur"
                          title={
                            r.durationMs == null
                              ? t("durationMissing")
                              : undefined
                          }
                        >
                          {dur}
                        </span>
                        <button
                          type="button"
                          className="rd-route-recent__why-btn"
                          aria-label={t("routeWhy")}
                          aria-expanded={open}
                          onClick={() =>
                            setExpandedReqs((e) => ({ ...e, [key]: !open }))
                          }
                        >
                          <ChevronRight size={14} aria-hidden="true" />
                        </button>
                      </div>
                      {open && (
                        <div className="rd-route-recent__why">
                          <p>
                            {t("whyStepRequest", {
                              model: r.requestModel ?? "—",
                              target,
                            })}
                          </p>
                          <p>
                            {t("whyStepRule", {
                              text: r.routeWhy ?? t("routeWhyDefault"),
                            })}
                          </p>
                          <p>{t("whyStepLane", { name: r.providerName })}</p>
                          <p>
                            {t("whyStepResult", {
                              code: r.statusCode,
                              dur: r.durationMs != null ? dur : t("noData"),
                            })}
                            {r.upstreamModel &&
                              r.upstreamModel !== r.requestModel &&
                              ` · ${t("whyViaModel", { model: r.upstreamModel })}`}
                          </p>
                          {r.errorMessage && <p>{r.errorMessage}</p>}
                        </div>
                      )}
                    </div>
                  );
                })}
              </div>
            )}
          </details>
          <details
            className="rd-sec"
            open={!folded("lanes")}
            onToggle={(e) => setFold("lanes", !e.currentTarget.open)}
          >
            <summary>
              <span>{t("lanesSection", { n: laneCount })}</span>
              <button
                type="button"
                className="rd-sec-action"
                onClick={(e) => {
                  e.preventDefault();
                  setReorder((v) => !v);
                }}
              >
                {reorder ? t("reorderDone") : t("reorderLanes")}
              </button>
            </summary>
            {!view.strategyActive && (
              <span className="rd-route-live__hint">
                {t("strategyInactiveHint")}
              </span>
            )}
            {view.candidates.length === 0 ? (
              <p className="rd-routing-state">{t("routeLiveEmpty")}</p>
            ) : (
              <div className="rd-route-live">
                {laneGroups.map((g) =>
                  g.kind === "fold" ? (
                    <div
                      key={`fold-${g.key}`}
                      className="rd-route-live__row rd-lane-fold"
                    >
                      <button
                        type="button"
                        className="rd-lane-fold__head"
                        aria-expanded={!folded(`lane:${g.key}`)}
                        onClick={() =>
                          setFold(`lane:${g.key}`, !folded(`lane:${g.key}`))
                        }
                      >
                        {t("relayLaneFold", {
                          name: g.key,
                          n: g.items.length,
                          ready: g.items.filter(
                            (x) => x.c.restUntilEpoch == null,
                          ).length,
                          rest: g.items.filter(
                            (x) => x.c.restUntilEpoch != null,
                          ).length,
                        })}
                      </button>
                      {!folded(`lane:${g.key}`) &&
                        g.items.map((x) => laneRow(x.c, x.idx))}
                    </div>
                  ) : (
                    laneRow(g.items[0].c, g.items[0].idx)
                  ),
                )}
              </div>
            )}
            {available.length > 0 && (
              <select
                className="rd-select rd-route-live__add"
                value=""
                aria-label={t("queueAdd")}
                onChange={(e) => {
                  const id = e.target.value;
                  if (id)
                    void write(() => relayApi.addToFailoverQueue(app, id));
                  e.target.value = "";
                }}
              >
                <option value="">{t("queueAdd")}</option>
                {available.map((p) => (
                  <option key={p.id} value={p.id}>
                    {p.name}
                  </option>
                ))}
              </select>
            )}
          </details>
          <details
            className="rd-sec"
            open={!folded("pools")}
            onToggle={(e) => setFold("pools", !e.currentTarget.open)}
          >
            <summary>
              <span>{t("poolsSection", { n: pools.length })}</span>
            </summary>
            <div className="rd-sec-toolbar">
              <button
                type="button"
                className="rd-sec-action"
                onClick={() => {
                  void write(async () => {
                    const p = await relayApi.createRoutePool(
                      app,
                      t("newPoolName", { n: pools.length + 1 }),
                    );
                    setEditingPools((e) => ({ ...e, [p.id]: true }));
                    setFold("pools", false);
                  });
                }}
              >
                {t("newRoutePool")}
              </button>
              {templates.length > 0 && (
                <button
                  type="button"
                  className="rd-sec-action"
                  aria-expanded={tplOpen}
                  onClick={() => setTplOpen((o) => !o)}
                >
                  {t("tplStart")}
                </button>
              )}
            </div>
            {view?.intentFailure && (
              <p
                className="rd-pool-ruleline rd-pool-ruleline--dim"
                role="status"
              >
                {t("intentFailure", { err: view.intentFailure })}
              </p>
            )}
            <div className="rd-pool-block">
              {tplOpen && templates.length > 0 && (
                <div className="rd-tpl-row" aria-label={t("routeTemplates")}>
                  {templates.map((tpl) => {
                    const apply = (edit: boolean) =>
                      void write(async () => {
                        const pool = await relayApi.applyRouteTemplate(
                          app,
                          tpl.kind,
                        );
                        if (edit)
                          setEditingPools((e) => ({ ...e, [pool.id]: true }));
                      });
                    return (
                      <div
                        key={tpl.kind}
                        className={`rd-tpl${tpl.disabled ? " rd-tpl--off" : ""}`}
                      >
                        <span className="rd-tpl-name">{tpl.name}</span>
                        <span className="rd-tpl-preview">
                          {tpl.preview || "—"}
                        </span>
                        <span
                          className="rd-tpl-rules"
                          title={tpl.disabled ?? undefined}
                        >
                          {tpl.disabled ?? tpl.rulesSummary}
                        </span>
                        <span className="rd-tpl-actions">
                          <button
                            type="button"
                            disabled={!!tpl.disabled}
                            onClick={() => apply(false)}
                          >
                            {t("tplAdd")}
                          </button>
                          <button
                            type="button"
                            disabled={!!tpl.disabled}
                            onClick={() => apply(true)}
                          >
                            {t("tplEdit")}
                          </button>
                        </span>
                      </div>
                    );
                  })}
                </div>
              )}
              {pools.map((pool) => {
                const editing = !!editingPools[pool.id];
                const saveModels = (raw: string) => {
                  const next = raw
                    .split(/[,\s]+/)
                    .map((s) => s.trim().toLowerCase())
                    .filter(Boolean);
                  const same =
                    next.length === pool.models.length &&
                    [...next].sort().join(",") ===
                      [...pool.models].sort().join(",");
                  if (!same)
                    void write(() =>
                      relayApi.updateRoutePool(app, pool.id, { models: next }),
                    );
                };
                return (
                  <div key={pool.id} className="rd-pool">
                    <div className="rd-pool-top">
                      {editing ? (
                        <input
                          key={`${pool.id}:${pool.name}`}
                          className="rd-pool-name"
                          defaultValue={pool.name}
                          aria-label={t("poolName")}
                          onBlur={(e) => {
                            const v = e.target.value.trim();
                            if (v && v !== pool.name)
                              void write(() =>
                                relayApi.updateRoutePool(app, pool.id, {
                                  name: v,
                                }),
                              );
                          }}
                        />
                      ) : (
                        <span className="rd-pool-nameview">{pool.name}</span>
                      )}
                      {editing && (
                        <select
                          className="rd-select rd-pool-strategy"
                          value={pool.strategy}
                          title={t("poolStrategyHint")}
                          aria-label={t("poolStrategy")}
                          onChange={(e) =>
                            void write(() =>
                              relayApi.updateRoutePool(app, pool.id, {
                                strategy: e.target.value,
                              }),
                            )
                          }
                        >
                          {POOL_STRATEGIES.map((s) => (
                            <option key={s} value={s}>
                              {t(`strategy${s[0].toUpperCase()}${s.slice(1)}`)}
                            </option>
                          ))}
                        </select>
                      )}
                      {!editing && pool.models.length > 0 && (
                        <span
                          className="rd-pool-modelsview"
                          title={t("poolModelsHint")}
                        >
                          {t("poolModels")} {pool.models.join(", ")}
                        </span>
                      )}
                      {editing ? (
                        <button
                          type="button"
                          className="rd-pool-done"
                          onClick={() =>
                            setEditingPools((e) => ({ ...e, [pool.id]: false }))
                          }
                        >
                          {t("poolDone")}
                        </button>
                      ) : (
                        <button
                          type="button"
                          className="rd-pool-edit"
                          onClick={() =>
                            setEditingPools((e) => ({ ...e, [pool.id]: true }))
                          }
                        >
                          {t("poolEdit")}
                        </button>
                      )}
                      {editing && (
                        <button
                          type="button"
                          className="rd-pool-del"
                          aria-label={t("deletePool")}
                          title={t("deletePool")}
                          onClick={() => setDeletingPool(pool)}
                        >
                          <X size={13} />
                        </button>
                      )}
                    </div>
                    {editing && (
                      <div className="rd-pool-modelsrow">
                        <label
                          className="rd-pool-modelslabel"
                          htmlFor={`pool-models-${pool.id}`}
                          title={t("poolModelsHint")}
                        >
                          {t("poolModels")}
                        </label>
                        <input
                          id={`pool-models-${pool.id}`}
                          key={`${pool.id}:${pool.models.join(",")}`}
                          className="rd-pool-models"
                          defaultValue={pool.models.join(", ")}
                          placeholder={t("poolModelsPlaceholder")}
                          aria-label={t("poolModels")}
                          title={t("poolModelsHint")}
                          onBlur={(e) => saveModels(e.target.value)}
                          onKeyDown={(e) => {
                            if (e.key === "Enter") e.currentTarget.blur();
                          }}
                        />
                      </div>
                    )}
                    {!editing ? (
                      <div className="rd-pool-summary">
                        <span className="rd-pool-chain">
                          {memberChainText(pool) || "—"}
                        </span>
                        {(pool.rules ?? []).map((r, ri) => (
                          <span key={ri} className="rd-pool-ruleline">
                            {ruleCondText(r)} → {ruleTargetText(pool, r)}
                          </span>
                        ))}
                      </div>
                    ) : (
                      <>
                        <div className="rd-pool-members">
                          {pool.members.map((m, mi) => {
                            const models = laneModels[m.id] ?? [];
                            const setMember = (patch: {
                              lane?: string;
                              model?: string;
                              effort?: string;
                            }) => {
                              const next: PoolMemberInput[] = memberInputs(
                                pool,
                              ).map((x, i) =>
                                i === mi && typeof x === "object"
                                  ? { ...x, ...patch }
                                  : x,
                              );
                              void write(() =>
                                relayApi.updateRoutePool(app, pool.id, {
                                  members: next,
                                }),
                              );
                            };
                            const swap = (j: number) => {
                              if (j < 0 || j >= pool.members.length) return;
                              const next = memberInputs(pool);
                              [next[mi], next[j]] = [next[j], next[mi]];
                              void write(() =>
                                relayApi.updateRoutePool(app, pool.id, {
                                  members: next,
                                }),
                              );
                            };
                            return (
                              <div key={`${m.id}-${mi}`} className="rd-member">
                                <select
                                  className="rd-select rd-member-lane"
                                  value={m.id}
                                  aria-label={t("memberLane")}
                                  onChange={(e) =>
                                    setMember({
                                      lane: e.target.value,
                                      model: undefined,
                                    })
                                  }
                                >
                                  {allLanes
                                    .filter((l) => !l.isPool)
                                    .map((l) => (
                                      <option key={l.id} value={l.id}>
                                        {l.name}
                                      </option>
                                    ))}
                                  {!allLanes.some((l) => l.id === m.id) && (
                                    <option value={m.id}>{m.name}</option>
                                  )}
                                </select>
                                {models.length > 0 ? (
                                  <select
                                    className="rd-select rd-member-model"
                                    value={m.model ?? ""}
                                    aria-label={t("memberModel")}
                                    onChange={(e) =>
                                      setMember({
                                        model: e.target.value || undefined,
                                      })
                                    }
                                  >
                                    <option value="">
                                      {t("memberFollowRequest")}
                                    </option>
                                    {models.map((mo) => (
                                      <option key={mo} value={mo}>
                                        {mo}
                                      </option>
                                    ))}
                                    {m.model && !models.includes(m.model) && (
                                      <option value={m.model}>{m.model}</option>
                                    )}
                                  </select>
                                ) : (
                                  <input
                                    key={`${m.id}:${m.model ?? ""}`}
                                    className="rd-member-modeltext"
                                    defaultValue={m.model ?? ""}
                                    placeholder={t("memberFollowRequest")}
                                    aria-label={t("memberModel")}
                                    onBlur={(e) => {
                                      const v = e.target.value.trim();
                                      if (v !== (m.model ?? ""))
                                        setMember({
                                          model: v || undefined,
                                        });
                                    }}
                                  />
                                )}
                                <select
                                  className="rd-select rd-member-effort"
                                  value={m.effort ?? ""}
                                  aria-label={t("memberEffort")}
                                  onChange={(e) =>
                                    setMember({
                                      effort: e.target.value || undefined,
                                    })
                                  }
                                >
                                  <option value="">
                                    {t("memberFollowRequest")}
                                  </option>
                                  {EFFORT_LEVELS.map((lv) => (
                                    <option key={lv} value={lv}>
                                      {lv}
                                    </option>
                                  ))}
                                  <option value="auto">
                                    {t("memberEffortAuto")}
                                  </option>
                                </select>
                                <span className="rd-member-mgmt">
                                  <button
                                    type="button"
                                    aria-label={`${m.name} ${t("moveUp")}`}
                                    disabled={mi === 0}
                                    onClick={() => swap(mi - 1)}
                                  >
                                    <ChevronUp size={12} />
                                  </button>
                                  <button
                                    type="button"
                                    aria-label={`${m.name} ${t("moveDown")}`}
                                    disabled={mi === pool.members.length - 1}
                                    onClick={() => swap(mi + 1)}
                                  >
                                    <ChevronDown size={12} />
                                  </button>
                                  <button
                                    type="button"
                                    aria-label={`${m.name} ${t("unrest")}`}
                                    onClick={() =>
                                      void write(() =>
                                        relayApi.updateRoutePool(app, pool.id, {
                                          members: pool.members
                                            .filter((x) => x.id !== m.id)
                                            .map((x) => ({
                                              lane: x.id,
                                              model: x.model,
                                              effort: x.effort,
                                            })),
                                        }),
                                      )
                                    }
                                  >
                                    <X size={10} />
                                  </button>
                                </span>
                              </div>
                            );
                          })}
                          <select
                            className="rd-select rd-pool-add"
                            value=""
                            aria-label={t("addPoolMember")}
                            onChange={(e) => {
                              const v = e.target.value;
                              if (!v) return;
                              if (v.startsWith("group:")) {
                                void write(() =>
                                  relayApi.addRelayGroupToPool(
                                    app,
                                    pool.id,
                                    v.slice(6),
                                  ),
                                );
                              } else {
                                void write(() =>
                                  relayApi.updateRoutePool(app, pool.id, {
                                    members: [...memberInputs(pool), v],
                                  }),
                                );
                              }
                              e.target.value = "";
                            }}
                          >
                            <option value="">{t("addPoolMember")}</option>
                            {relayGroups.length > 0 && (
                              <optgroup label={t("poolRelayGroups")}>
                                {relayGroups
                                  .filter(
                                    (g) =>
                                      !pool.members.some(
                                        (m) =>
                                          m.id ===
                                          `universal-${app}-relay-${g.name}`,
                                      ),
                                  )
                                  .map((g) => (
                                    <option
                                      key={g.name}
                                      value={`group:${g.name}`}
                                    >
                                      {g.name}
                                    </option>
                                  ))}
                              </optgroup>
                            )}
                            <optgroup label={t("poolExistingLanes")}>
                              {allLanes
                                .filter(
                                  (l) =>
                                    !l.isPool &&
                                    !pool.members.some((m) => m.id === l.id),
                                )
                                .map((l) => (
                                  <option key={l.id} value={l.id}>
                                    {l.name}
                                  </option>
                                ))}
                            </optgroup>
                          </select>
                        </div>
                        <div className="rd-pool-rules">
                          <span className="rd-pool-rulestitle">
                            {t("poolRules")}
                          </span>
                          {(pool.rules ?? []).map((r, ri) => (
                            <div key={ri} className="rd-pool-rule">
                              <span>
                                {ruleCondText(r)} → {ruleTargetText(pool, r)}
                              </span>
                              <button
                                type="button"
                                aria-label={`${t("deletePool")} ${ri + 1}`}
                                onClick={() =>
                                  void write(() =>
                                    relayApi.updateRoutePool(app, pool.id, {
                                      rules: (pool.rules ?? []).filter(
                                        (_, i) => i !== ri,
                                      ),
                                    }),
                                  )
                                }
                              >
                                <X size={10} />
                              </button>
                            </div>
                          ))}
                          {(pool.rules ?? []).length === 0 && (
                            <span className="rd-pool-ruleline rd-pool-ruleline--dim">
                              {t("poolNoRules")}
                            </span>
                          )}
                          {pool.members.length > 0 && (
                            <div className="rd-pool-ruleadd">
                              {(() => {
                                const draft = ruleDrafts[pool.id] ?? {
                                  cond: "",
                                  effort: "low",
                                  tokens: "32000",
                                  intent: "",
                                  member: "",
                                };
                                const setDraft = (p: Partial<RuleDraft>) =>
                                  setRuleDrafts((d) => ({
                                    ...d,
                                    [pool.id]: { ...draft, ...p },
                                  }));
                                const addRule = () => {
                                  const idx = Number(draft.member);
                                  const m = pool.members[idx];
                                  if (!m) return;
                                  const rule: RouteRule = {
                                    useLane: m.id,
                                    useModel: m.model,
                                  };
                                  if (draft.cond === "compact")
                                    rule.compact = true;
                                  else if (draft.cond === "images")
                                    rule.images = true;
                                  else if (draft.cond === "effort")
                                    rule.effort = draft.effort;
                                  else if (draft.cond === "effortMax")
                                    rule.effortMax = draft.effort;
                                  else if (draft.cond === "tokens")
                                    rule.tokens = Number(draft.tokens) || 0;
                                  else if (draft.cond === "intent")
                                    rule.intent = draft.intent.trim();
                                  else return;
                                  if (draft.cond === "tokens" && !rule.tokens)
                                    return;
                                  if (draft.cond === "intent" && !rule.intent)
                                    return;
                                  void write(() =>
                                    relayApi.updateRoutePool(app, pool.id, {
                                      rules: [...(pool.rules ?? []), rule],
                                    }),
                                  );
                                };
                                return (
                                  <>
                                    <select
                                      className="rd-select"
                                      value={draft.cond}
                                      aria-label={t("ruleCondPick")}
                                      onChange={(e) =>
                                        setDraft({ cond: e.target.value })
                                      }
                                    >
                                      <option value="">
                                        {t("ruleCondPick")}
                                      </option>
                                      {RULE_CONDS.filter(
                                        (c) =>
                                          c !== "intent" ||
                                          view?.deciderConfigured,
                                      ).map((c) => (
                                        <option key={c} value={c}>
                                          {t(`ruleCondOption_${c}`)}
                                        </option>
                                      ))}
                                    </select>
                                    {(draft.cond === "effort" ||
                                      draft.cond === "effortMax") && (
                                      <select
                                        className="rd-select"
                                        value={draft.effort}
                                        aria-label={t("memberEffort")}
                                        onChange={(e) =>
                                          setDraft({ effort: e.target.value })
                                        }
                                      >
                                        {EFFORT_LEVELS.map((lv) => (
                                          <option key={lv} value={lv}>
                                            {lv}
                                          </option>
                                        ))}
                                      </select>
                                    )}
                                    {draft.cond === "tokens" && (
                                      <input
                                        type="number"
                                        className="rd-pool-ruletokens"
                                        min={0}
                                        step={1000}
                                        value={draft.tokens}
                                        aria-label={t("ruleCondOption_tokens")}
                                        onChange={(e) =>
                                          setDraft({ tokens: e.target.value })
                                        }
                                      />
                                    )}
                                    {draft.cond === "intent" && (
                                      <input
                                        className="rd-pool-ruletokens"
                                        value={draft.intent}
                                        placeholder={t("ruleIntentPh")}
                                        aria-label={t("ruleCondOption_intent")}
                                        onChange={(e) =>
                                          setDraft({ intent: e.target.value })
                                        }
                                      />
                                    )}
                                    <span className="rd-pool-rulearrow">→</span>
                                    <select
                                      className="rd-select"
                                      value={draft.member}
                                      aria-label={t("ruleMemberPick")}
                                      onChange={(e) =>
                                        setDraft({ member: e.target.value })
                                      }
                                    >
                                      <option value="">
                                        {t("ruleMemberPick")}
                                      </option>
                                      {pool.members.map((m, i) => (
                                        <option key={`${m.id}-${i}`} value={i}>
                                          {m.name}
                                          {m.model ? `·${m.model}` : ""}
                                        </option>
                                      ))}
                                    </select>
                                    <button
                                      type="button"
                                      disabled={
                                        !draft.cond || draft.member === ""
                                      }
                                      onClick={addRule}
                                    >
                                      {t("ruleAdd")}
                                    </button>
                                  </>
                                );
                              })()}
                            </div>
                          )}
                        </div>
                      </>
                    )}
                  </div>
                );
              })}
            </div>
          </details>
          <ConfirmDialog
            open={deletingPool != null}
            onOpenChange={(open) => {
              if (!open) setDeletingPool(null);
            }}
            title={t("deletePool")}
            body={t("confirmDeletePool", { name: deletingPool?.name ?? "" })}
            confirmLabel={t("deletePool")}
            danger
            onConfirm={() => {
              const pool = deletingPool;
              setDeletingPool(null);
              if (pool)
                void write(() => relayApi.deleteRoutePool(app, pool.id));
            }}
          />
          <details
            className="rd-sec"
            open={!folded("advanced")}
            onToggle={(e) => setFold("advanced", !e.currentTarget.open)}
          >
            <summary>{t("advancedSettings")}</summary>
            <div className="rd-setting-row">
              <label htmlFor={`rd-strategy-${app}`}>
                {t("routingStrategy")}
              </label>
              <select
                id={`rd-strategy-${app}`}
                className="rd-select"
                value={view.strategy}
                onChange={(e) =>
                  void write(() =>
                    relayApi.setRoutingStrategy(app, e.target.value),
                  )
                }
                title={t("routingStrategyHint")}
              >
                {STRATEGIES.map((s) => (
                  <option key={s} value={s}>
                    {t(`strategy${s[0].toUpperCase()}${s.slice(1)}`)}
                  </option>
                ))}
              </select>
            </div>
            <p className="rd-routing-desc">
              {t(`routingDesc_${view.strategy}`)}
            </p>
            {appCfg && (
              <>
                <div className="rd-setting-row">
                  <label
                    htmlFor={`rd-maxretries-${app}`}
                    title={t("advMaxRetriesHint")}
                  >
                    {t("advMaxRetries")}
                  </label>
                  <input
                    id={`rd-maxretries-${app}`}
                    type="number"
                    className="rd-adv-num"
                    min={0}
                    max={50}
                    key={`mr-${appCfg.maxRetries}`}
                    defaultValue={appCfg.maxRetries}
                    title={t("advMaxRetriesHint")}
                    onBlur={(e) => {
                      const v = Math.max(
                        0,
                        Math.min(50, Math.floor(Number(e.target.value) || 0)),
                      );
                      if (v !== appCfg.maxRetries)
                        void write(() =>
                          relayApi.updateAppProxyConfig({
                            ...appCfg,
                            maxRetries: v,
                          }),
                        );
                    }}
                  />
                </div>
                <div className="rd-setting-row">
                  <label
                    htmlFor={`rd-fbto-${app}`}
                    title={t("advFirstByteTimeoutHint")}
                  >
                    {t("advFirstByteTimeout")}
                  </label>
                  <input
                    id={`rd-fbto-${app}`}
                    type="number"
                    className="rd-adv-num"
                    min={5}
                    max={600}
                    key={`fb-${appCfg.streamingFirstByteTimeout}`}
                    defaultValue={appCfg.streamingFirstByteTimeout}
                    title={t("advFirstByteTimeoutHint")}
                    onBlur={(e) => {
                      const v = Math.max(
                        5,
                        Math.min(600, Math.floor(Number(e.target.value) || 0)),
                      );
                      if (v !== appCfg.streamingFirstByteTimeout)
                        void write(() =>
                          relayApi.updateAppProxyConfig({
                            ...appCfg,
                            streamingFirstByteTimeout: v,
                          }),
                        );
                    }}
                  />
                </div>
              </>
            )}
            <div className="rd-setting-row">
              <label
                className="rd-sink-toggle"
                title={t("pauseAutoSwitchHint")}
              >
                <input
                  type="checkbox"
                  checked={!!view.failoverPaused}
                  onChange={(e) =>
                    void write(() =>
                      relayApi.setFailoverPaused(app, e.target.checked),
                    )
                  }
                />
                {t("pauseAutoSwitch")}
              </label>
            </div>
            <div className="rd-decider" aria-label={t("deciderTitle")}>
              <p className="rd-routing-desc">{t("deciderDesc")}</p>
              {(() => {
                const cfg: DeciderConfig = deciderCfg ?? {
                  kind: "jev",
                  baseUrl: "",
                  apiKey: "",
                  model: "",
                  timeoutSecs: 0,
                };
                const set = (p: Partial<DeciderConfig>) =>
                  setDeciderCfg({ ...cfg, ...p });
                const needUrl = cfg.kind === "bailian" || cfg.kind === "custom";
                return (
                  <>
                    <div className="rd-setting-row">
                      <label htmlFor={`rd-dkind-${app}`}>
                        {t("deciderKind")}
                      </label>
                      <select
                        id={`rd-dkind-${app}`}
                        className="rd-select"
                        value={cfg.kind}
                        onChange={(e) => set({ kind: e.target.value })}
                      >
                        <option value="jev">TypeSafe Jev</option>
                        <option value="vercel">Vercel AI Gateway</option>
                        <option value="bailian">
                          {t("deciderKindBailian")}
                        </option>
                        <option value="custom">{t("deciderKindCustom")}</option>
                      </select>
                    </div>
                    {needUrl && (
                      <div className="rd-setting-row">
                        <label htmlFor={`rd-durl-${app}`}>
                          {t("deciderUrl")}
                        </label>
                        <input
                          id={`rd-durl-${app}`}
                          className="rd-input"
                          placeholder="https://…"
                          value={cfg.baseUrl}
                          onChange={(e) => set({ baseUrl: e.target.value })}
                        />
                      </div>
                    )}
                    <div className="rd-setting-row">
                      <label htmlFor={`rd-dkey-${app}`}>
                        {t("deciderKey")}
                      </label>
                      <input
                        id={`rd-dkey-${app}`}
                        type="password"
                        className="rd-input"
                        autoComplete="off"
                        value={cfg.apiKey}
                        onChange={(e) => set({ apiKey: e.target.value })}
                      />
                    </div>
                    <div className="rd-setting-row">
                      <label htmlFor={`rd-dmodel-${app}`}>
                        {t("deciderModel")}
                      </label>
                      <input
                        id={`rd-dmodel-${app}`}
                        className="rd-input"
                        placeholder="jev-latest"
                        value={cfg.model}
                        onChange={(e) => set({ model: e.target.value })}
                      />
                    </div>
                    <div className="rd-setting-row">
                      <span />
                      <Action
                        size="sm"
                        onClick={() =>
                          void write(() => relayApi.setDeciderConfig(app, cfg))
                        }
                      >
                        {t("deciderSave")}
                      </Action>
                    </div>
                  </>
                );
              })()}
            </div>
          </details>
        </>
      )}
    </section>
  );
}

function appDisplayName(app: string): string {
  return (
    TOOL_VENDORS[app === "grokbuild" ? "grok" : app]?.name ??
    targetLabels[app as keyof typeof targetLabels] ??
    app
  );
}

export function RoutingPage() {
  const { t } = useTranslation("relaydesk");
  const [selected, setSelected] = useState<string>(
    () => localStorage.getItem("relaydesk.routingApp") ?? ROUTED_APPS[0],
  );
  // 状态条数据：loadSummaries 全量四应用（30s+手动刷新），卡片自己的
  // 拉取也经 onViewLoaded 上报——共享同一数据源，tab 之间一致
  const [summaries, setSummaries] = useState<
    Record<string, RoutingView | null | undefined>
  >({});
  const [refreshToken, setRefreshToken] = useState(0);
  const [refreshing, setRefreshing] = useState(false);

  const loadSummaries = () => {
    setRefreshing(true);
    void Promise.all(
      ROUTED_APPS.map(async (app) => {
        try {
          return [app, await relayApi.getRoutingView(app)] as const;
        } catch {
          return [app, null] as const;
        }
      }),
    ).then((rows) => {
      setSummaries(Object.fromEntries(rows));
      setRefreshing(false);
    });
  };
  const onViewLoaded = (app: string, v: RoutingView | null) => {
    setSummaries((prev) => ({ ...prev, [app]: v }));
  };
  useEffect(() => {
    loadSummaries();
    const id = setInterval(loadSummaries, 30000);
    return () => clearInterval(id);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  // 首次打开默认选有流量的应用；用户选过的记在本地
  useEffect(() => {
    if (localStorage.getItem("relaydesk.routingApp")) return;
    const ranked = ROUTED_APPS.map((app) => {
      const v = summaries[app];
      const today = (v?.candidates ?? []).reduce(
        (n, c) => n + c.todayRequests,
        0,
      );
      return { app, score: v?.takenOver === false ? -1 : today };
    }).sort((a, b) => b.score - a.score);
    if (ranked[0]?.score > 0) setSelected(ranked[0].app);
  }, [summaries]);

  const select = (app: string) => {
    setSelected(app);
    try {
      localStorage.setItem("relaydesk.routingApp", app);
    } catch {
      /* noop */
    }
  };
  const onTabKey = (e: React.KeyboardEvent, i: number) => {
    if (e.key !== "ArrowLeft" && e.key !== "ArrowRight") return;
    e.preventDefault();
    const next =
      (i + (e.key === "ArrowRight" ? 1 : -1) + ROUTED_APPS.length) %
      ROUTED_APPS.length;
    select(ROUTED_APPS[next]);
    document.getElementById(`rd-route-tab-${ROUTED_APPS[next]}`)?.focus();
  };

  const refresh = () => {
    setRefreshToken((n) => n + 1);
    loadSummaries();
  };

  return (
    <div className="rd-settings">
      <p className="rd-routing-page-hint">{t("routingPageHint")}</p>
      <div className="rd-route-strip">
        <div
          className="rd-route-strip__tabs"
          role="tablist"
          aria-label={t("routingPageHint")}
        >
          {ROUTED_APPS.map((app, i) => {
            const v = summaries[app];
            const lanes = v?.enabledLanes ?? 0;
            const offline = v?.takenOver === false;
            const on = v != null && !offline && v.failoverEnabled;
            return (
              <button
                key={app}
                id={`rd-route-tab-${app}`}
                type="button"
                role="tab"
                aria-selected={selected === app}
                aria-controls="rd-route-panel"
                tabIndex={selected === app ? 0 : -1}
                className={`rd-route-strip__tab${selected === app ? " is-active" : ""}`}
                onClick={() => select(app)}
                onKeyDown={(e) => onTabKey(e, i)}
              >
                <span className="rd-route-strip__name">
                  {appDisplayName(app)}
                </span>
                <span
                  className={`rd-route-strip__state${on ? " is-on" : ""}${offline ? " is-off" : ""}`}
                >
                  {v === undefined
                    ? t("loading")
                    : offline
                      ? t("routingUntakenShort")
                      : on
                        ? t("routingStatusLanes", { lanes })
                        : t("routingAutoOffShort")}
                </span>
              </button>
            );
          })}
        </div>
        <Action
          aria-label={t("refresh")}
          title={t("refresh")}
          disabled={refreshing}
          onClick={refresh}
        >
          <RefreshCw size={14} className={refreshing ? "rd-spin" : undefined} />
        </Action>
      </div>
      <div
        id="rd-route-panel"
        role="tabpanel"
        aria-labelledby={`rd-route-tab-${selected}`}
      >
        <AppRoutingCard
          key={selected}
          app={selected}
          refreshToken={refreshToken}
          initialView={summaries[selected]}
          onViewLoaded={onViewLoaded}
        />
      </div>
    </div>
  );
}
