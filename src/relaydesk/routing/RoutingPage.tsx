import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { ChevronDown, ChevronUp, Plus, RefreshCw, X } from "lucide-react";
import {
  relayApi,
  type AppProxyConfig,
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

const ROUTED_APPS = ["claude", "codex", "gemini", "grokbuild"] as const;

/** apply 生成的分组线路 child id：universal-<app>-relay-<group> */
const RELAY_GROUP_PROVIDER_RE = /^universal-[a-z]+-relay-(.+)$/;
/** 托管订阅账号物化的线路 id：codex-acct-<account_id> */
const ACCOUNT_LANE_RE = /^codex-acct-.+$/;

function relayGroupOf(providerId: string): string | null {
  const m = RELAY_GROUP_PROVIDER_RE.exec(providerId);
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
// §3.7.4 新增规则的条件选项（T4 意图上线后再加）
const RULE_CONDS = [
  "compact",
  "images",
  "effort",
  "effortMax",
  "tokens",
] as const;
type RuleDraft = {
  cond: string;
  effort: string;
  tokens: string;
  member: string;
};

function AppRoutingCard({
  app,
  onDisabled,
}: {
  app: string;
  onDisabled: (app: string) => void;
}) {
  const { t } = useTranslation("relaydesk");
  const [view, setView] = useState<RoutingView | null>(null);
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
  // §3.5 T3 一键模板卡片 + 自动成组开关（默认开）；§3.7.3 卡片收进"从模板开始"
  const [templates, setTemplates] = useState<RouteTemplateSpec[]>([]);
  const [autoGroupsOn, setAutoGroupsOn] = useState(true);
  const [tplOpen, setTplOpen] = useState(false);
  // 分组卡两态：editingPools[id]=true 时显示改名/策略/成员编辑控件，否则纯展示
  const [editingPools, setEditingPools] = useState<Record<string, boolean>>({});
  // §3.7.6 最近请求行点开看"这次请求是怎么路由的"
  const [expandedReqs, setExpandedReqs] = useState<Record<string, boolean>>({});
  // §3.7.4 成员编辑器的每线路模型目录 + 规则草稿
  const [laneModels, setLaneModels] = useState<Record<string, string[]>>({});
  const [ruleDrafts, setRuleDrafts] = useState<Record<string, RuleDraft>>({});
  // §3.7.2 高级区：最多尝试线路数 / 首包超时（应用级代理配置）
  const [appCfg, setAppCfg] = useState<AppProxyConfig | null>(null);
  const refresh = () => {
    relayApi
      .getRoutingView(app)
      .then((v) => {
        setView(v);
        setError(false);
        if (!v.failoverEnabled) {
          onDisabled(app);
          return [];
        }
        return relayApi.getAvailableProvidersForFailover(app);
      })
      .then(setAvailable)
      .catch(() => setError(true));
    // §3.5 M2：路由页加载即对账自动组，再拉分组列表拿到最新状态
    relayApi
      .syncAutoGroups(app)
      .catch(() => {})
      .then(() => relayApi.listRoutePools(app))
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
      .getAutoGroupsEnabled(app)
      .then(setAutoGroupsOn)
      .catch(() => {});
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
  };
  useEffect(() => {
    refresh();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [app]);

  // 路由实况每 5s 轻量自刷：让"最近使用"徽标跟上实际流量
  useEffect(() => {
    const id = setInterval(() => {
      relayApi
        .getRoutingView(app)
        .then((v) => {
          setView(v);
          setError(false);
          if (!v.failoverEnabled) onDisabled(app);
        })
        .catch(() => {});
    }, 5000);
    return () => clearInterval(id);
  }, [app, onDisabled]);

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
  // U1：线路数只数真实线路，分组（含其成员）不计入
  const laneCount = (view?.candidates ?? []).filter(
    (c) => c.poolStrategy == null,
  ).length;
  const todayTotal = (view?.candidates ?? []).reduce(
    (n, c) => n + c.todayRequests,
    0,
  );
  const fmtTime = (ts: number) => {
    const d = new Date(ts * 1000);
    return `${String(d.getHours()).padStart(2, "0")}:${String(
      d.getMinutes(),
    ).padStart(2, "0")}:${String(d.getSeconds()).padStart(2, "0")}`;
  };
  const fmtClock = (ts: number) => {
    const d = new Date(ts * 1000);
    return `${String(d.getHours()).padStart(2, "0")}:${String(
      d.getMinutes(),
    ).padStart(2, "0")}`;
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
  const chipCls = (c: RoutingViewRow) =>
    `rd-lane-chip${c.restUntilEpoch != null ? " rd-lane-chip--rest" : ""}${
      c.inFlight ? " rd-lane-chip--serving" : ""
    }${c.isCurrent ? " rd-lane-chip--current" : ""}`;
  const chipTitle = (c: RoutingViewRow) => {
    const parts = [
      c.restUntilEpoch != null
        ? t("restUntilLabel", {
            time: fmtClock(c.restUntilEpoch),
            cls: restClassLabel(c.restClass),
          })
        : t("laneStateReady"),
    ];
    if (c.inFlight) parts.push(t("currentRouteServing"));
    if (c.firstByteMs != null && !laneDataStale(c))
      parts.push(t("firstByte", { ms: Math.round(c.firstByteMs) }));
    if (c.poolMembers?.length)
      parts.push(c.poolMembers.map((m) => m.name).join(" · "));
    return parts.join(" · ");
  };

  return (
    <section className="rd-setting-section">
      <div className="rd-routing-card-head">
        <h2>{appDisplayName(app)}</h2>
        <Action
          aria-label={t("refresh")}
          disabled={!view && !error}
          onClick={refresh}
        >
          <RefreshCw size={14} />
        </Action>
      </div>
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
      {view && (
        <>
          {view.failoverEnabled && (latestAttempt || latestReq) && (
            <div className="rd-route-now">
              <p className="rd-route-now__line">
                {t("currentRoute", {
                  lane: latestAttempt
                    ? (latestLane?.providerName ?? latestAttempt.providerId)
                    : (latestReq?.providerName ?? "—"),
                  model: latestAttempt
                    ? `${latestAttempt.model}${
                        latestAttempt.reasoningEffort
                          ? ` · ${latestAttempt.reasoningEffort}`
                          : ""
                      }`
                    : (latestReq?.upstreamModel ??
                      latestReq?.requestModel ??
                      "—"),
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
          {view.failoverEnabled && (
            <p
              className={`rd-route-live__status${todayTotal > 0 ? " rd-route-live__status--on" : ""}`}
            >
              {todayTotal > 0
                ? `${t("routingStatusActive", {
                    lanes: laneCount,
                    count: todayTotal,
                  })}${
                    newestUsedAt > 0
                      ? ` · ${t("routingStatusLastAt", { time: fmtTime(newestUsedAt) })}`
                      : ""
                  }`
                : t("routingStatusWaiting", { lanes: laneCount })}
            </p>
          )}
          {actionError && (
            <p className="rd-routing-error" role="alert">
              {actionError}
            </p>
          )}
          {view.failoverEnabled &&
            (view.candidates.length === 0 ? (
              <p className="rd-routing-state">{t("routeLiveEmpty")}</p>
            ) : (
              <div className="rd-lane-chips" aria-label={t("routingLive")}>
                {view.candidates.map((c) => (
                  <span
                    key={c.providerId}
                    className={chipCls(c)}
                    title={chipTitle(c)}
                  >
                    {c.providerName}
                    {c.poolMembers?.length
                      ? ` · ${t("poolBadge", { n: c.poolMembers.length })}`
                      : ""}
                  </span>
                ))}
              </div>
            ))}
          {view.failoverEnabled && (view.recentRequests?.length ?? 0) > 0 && (
            <div className="rd-route-recent" aria-label={t("recentRequests")}>
              <span className="rd-route-recent__title">
                {t("recentRequests")}
              </span>
              {view.recentRequests!.map((r, i) => {
                const key = `${r.providerId}-${r.createdAt}-${i}`;
                const open = !!expandedReqs[key];
                const target = poolTarget(r.requestModel) ?? r.providerName;
                const dur =
                  r.durationMs != null
                    ? `${(r.durationMs / 1000).toFixed(1)}s`
                    : t("noData");
                return (
                  <div key={key}>
                    <div className="rd-route-recent__row">
                      <span className="rd-route-recent__time">
                        {fmtTime(r.createdAt)}
                      </span>
                      <span
                        className="rd-route-recent__model"
                        title={
                          r.upstreamModel && r.upstreamModel !== r.requestModel
                            ? t("recentRequestVia", { model: r.upstreamModel })
                            : undefined
                        }
                      >
                        {r.requestModel ?? "—"}
                      </span>
                      <span className="rd-route-recent__arrow">→</span>
                      <span className="rd-route-recent__lane">
                        {r.providerName}
                      </span>
                      <span
                        className={`rd-route-recent__status${
                          r.statusCode >= 400
                            ? " rd-route-recent__status--bad"
                            : ""
                        }`}
                        title={r.errorMessage ?? undefined}
                      >
                        {r.statusCode}
                      </span>
                      <span className="rd-route-recent__dur">{dur}</span>
                      <button
                        type="button"
                        className="rd-route-recent__why-btn"
                        aria-label={t("routeWhy")}
                        aria-expanded={open}
                        onClick={() =>
                          setExpandedReqs((e) => ({ ...e, [key]: !open }))
                        }
                      >
                        {open ? "▾" : "▸"}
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
                          {t("whyStepResult", { code: r.statusCode, dur })}
                          {r.upstreamModel &&
                            r.upstreamModel !== r.requestModel &&
                            ` · ${t("whyViaModel", { model: r.upstreamModel })}`}
                        </p>
                      </div>
                    )}
                  </div>
                );
              })}
            </div>
          )}
          <details className="rd-manage">
            <summary>{t("manageRouting")}</summary>
            <p className="rd-routing-desc">
              {t(`routingDesc_${view.strategy}`)}
            </p>
            <div className="rd-pool-block">
              <div className="rd-pool-head">
                <span className="rd-pool-title">{t("routePools")}</span>
                {!view.failoverEnabled && pools.length > 0 && (
                  <span className="rd-pool-offhint">
                    {t("poolFailoverOffHint")}
                  </span>
                )}
                <button
                  type="button"
                  className="rd-pool-new"
                  onClick={() =>
                    void write(async () => {
                      const p = await relayApi.createRoutePool(
                        app,
                        t("newPoolName", { n: pools.length + 1 }),
                      );
                      setEditingPools((e) => ({ ...e, [p.id]: true }));
                    })
                  }
                >
                  <Plus size={12} aria-hidden="true" />
                  {t("newRoutePool")}
                </button>
                {templates.length > 0 && (
                  <button
                    type="button"
                    className="rd-pool-new"
                    aria-expanded={tplOpen}
                    onClick={() => setTplOpen((o) => !o)}
                  >
                    {t("tplStart")}
                  </button>
                )}
              </div>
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
                        <span className="rd-pool-nameview">
                          {pool.auto && pool.name.startsWith("auto/")
                            ? `rd/${pool.name}`
                            : pool.name}
                          {pool.auto && (
                            <span
                              className="rd-pool-auto"
                              title={t("autoGroupsToggleHint")}
                            >
                              {t("poolAutoBadge")}
                            </span>
                          )}
                        </span>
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
                      {pool.inQueue ? (
                        <span className="rd-pool-inq">{t("poolInQueue")}</span>
                      ) : (
                        <button
                          type="button"
                          className="rd-pool-inq-btn"
                          onClick={() =>
                            void write(() =>
                              relayApi.addToFailoverQueue(app, pool.id),
                            )
                          }
                        >
                          {t("enqueuePool")}
                        </button>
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
                      <button
                        type="button"
                        className="rd-pool-del"
                        aria-label={t("deletePool")}
                        title={t("deletePool")}
                        onClick={() => {
                          if (
                            !window.confirm(
                              t("confirmDeletePool", { name: pool.name }),
                            )
                          )
                            return;
                          void write(() =>
                            relayApi.deleteRoutePool(app, pool.id),
                          );
                        }}
                      >
                        <X size={13} />
                      </button>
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
                        {(pool.rules ?? []).length === 0 && (
                          <span className="rd-pool-ruleline rd-pool-ruleline--dim">
                            {t("poolNoRules")}
                          </span>
                        )}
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
                                  else return;
                                  if (draft.cond === "tokens" && !rule.tokens)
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
                                      {RULE_CONDS.map((c) => (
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
            {view.candidates.length === 0 ? (
              <p className="rd-routing-state">{t("routeLiveEmpty")}</p>
            ) : (
              <div className="rd-route-live" aria-label={t("routingLive")}>
                {!view.strategyActive && (
                  <span className="rd-route-live__hint">
                    {t("strategyInactiveHint")}
                  </span>
                )}
                {view.candidates.map((c, i) => (
                  <div key={c.providerId} className="rd-route-live__row">
                    <span className="rd-route-live__row-pos">#{i + 1}</span>
                    <span className="rd-route-live__row-name">
                      {c.providerName}
                      {c.isCurrent ? ` · ${t("current")}` : ""}
                      {relayGroupOf(c.providerId) && (
                        <span
                          className="rd-route-live__row-group"
                          title={t("routingGroupLaneHint")}
                        >
                          {t("routingGroupLane", {
                            group: relayGroupOf(c.providerId),
                          })}
                        </span>
                      )}
                      {ACCOUNT_LANE_RE.test(c.providerId) && (
                        <span
                          className="rd-route-live__row-group"
                          title={t("routingAccountLaneHint")}
                        >
                          {t("routingAccountLane")}
                        </span>
                      )}
                      {c.poolMembers && c.poolMembers.length > 0 && (
                        <span
                          className="rd-route-live__row-group"
                          title={
                            c.poolMembers.map((m) => m.name).join(" · ") +
                            (c.poolModels?.length
                              ? `\n${t("poolModels")}: ${c.poolModels.join(", ")}`
                              : "")
                          }
                        >
                          {t("poolBadge", { n: c.poolMembers.length })}
                        </span>
                      )}
                      {c.inFlight && (
                        <span className="rd-route-live__row-serving">
                          {t("laneServing", {
                            name: c.inFlightNames?.[0] ?? c.providerName,
                          })}
                        </span>
                      )}
                    </span>
                    {c.restUntilEpoch != null ? (
                      <>
                        <span className="rd-route-live__row-state rd-route-live__row-state--rest">
                          {t("restUntilLabel", {
                            time: fmtClock(c.restUntilEpoch),
                            cls: restClassLabel(c.restClass),
                          })}
                          {c.probeNextEpoch != null &&
                            ` · ${t("probeHint", { time: fmtClock(c.probeNextEpoch) })}`}
                        </span>
                        <button
                          type="button"
                          className="rd-sunk-badge"
                          onClick={() =>
                            void write(() =>
                              relayApi.unrestProvider(c.providerId),
                            )
                          }
                        >
                          {t("retryNow")}
                        </button>
                      </>
                    ) : (
                      <span className="rd-route-live__row-state">
                        {t("laneStateReady")}
                      </span>
                    )}
                    {laneDataStale(c) ? (
                      <span className="rd-route-live__row-stat">
                        {t("noRecentData")}
                      </span>
                    ) : (
                      <>
                        <span
                          className="rd-route-live__row-stat"
                          title={t("firstByteHint")}
                        >
                          {c.firstByteMs != null
                            ? t("firstByte", { ms: Math.round(c.firstByteMs) })
                            : t("firstByteNone")}
                        </span>
                        {c.slow === true && (
                          <span
                            className="rd-route-live__row-stat rd-route-live__row-stat--bad"
                            title={t("laneSlowHint")}
                          >
                            {t("laneSlow")}
                          </span>
                        )}
                      </>
                    )}
                    {c.groupRatio != null && (
                      <span
                        className="rd-route-live__row-stat"
                        title={t("groupRatioHint")}
                      >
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
                        title={t("successRateHint")}
                      >
                        {`${t("successRate")} ${Math.round(c.successRate * 100)}%`}
                      </span>
                    )}
                    {c.lastUsedAt != null && (
                      <span
                        className={`rd-route-live__row-stat rd-route-live__row-last${
                          c.lastUsedAt === newestUsedAt
                            ? " rd-route-live__row-last--live"
                            : ""
                        }`}
                        title={t("lastUsedHint")}
                      >
                        {c.lastUsedAt === newestUsedAt
                          ? t("lastUsedLive", { t: fmtTime(c.lastUsedAt) })
                          : fmtTime(c.lastUsedAt)}
                      </span>
                    )}
                    {view.strategy === "weight" && (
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
                              Math.max(
                                0,
                                Math.min(
                                  16,
                                  Math.floor(Number(e.target.value)),
                                ),
                              ),
                            ),
                          )
                        }
                      />
                    )}
                    {view.failoverEnabled && (
                      <span className="rd-route-live__row-mgmt">
                        <button
                          type="button"
                          aria-label={`${c.providerName} ${t("moveUp")}`}
                          disabled={i === 0}
                          onClick={() => move(i, -1)}
                        >
                          <ChevronUp size={13} />
                        </button>
                        <button
                          type="button"
                          aria-label={`${c.providerName} ${t("moveDown")}`}
                          disabled={i === view.candidates.length - 1}
                          onClick={() => move(i, 1)}
                        >
                          <ChevronDown size={13} />
                        </button>
                        <button
                          type="button"
                          aria-label={`${c.providerName} ${t("queueRemove")}`}
                          title={t("queueRemoveHint")}
                          onClick={() =>
                            void write(() =>
                              relayApi.removeFromFailoverQueue(
                                app,
                                c.providerId,
                              ),
                            )
                          }
                        >
                          <X size={13} />
                        </button>
                      </span>
                    )}
                  </div>
                ))}
              </div>
            )}
            {view.failoverEnabled && available.length > 0 && (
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
            <details className="rd-advanced">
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
                          Math.min(
                            600,
                            Math.floor(Number(e.target.value) || 0),
                          ),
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
                  title={t("autoGroupsToggleHint")}
                >
                  <input
                    type="checkbox"
                    checked={autoGroupsOn}
                    onChange={(e) =>
                      void write(async () => {
                        await relayApi.setAutoGroupsEnabled(
                          app,
                          e.target.checked,
                        );
                        await relayApi.syncAutoGroups(app);
                      })
                    }
                  />
                  {t("autoGroupsToggle")}
                </label>
              </div>
            </details>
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
  // 只显示正在使用路由的 agent；未启用的不渲染卡片（死命令：不堆信息）
  const [enabled, setEnabled] = useState<Record<string, boolean>>({});
  const [loaded, setLoaded] = useState(false);
  const [toggleErr, setToggleErr] = useState<string | null>(null);
  useEffect(() => {
    void Promise.all(
      ROUTED_APPS.map((app) =>
        relayApi
          .getAutoFailoverEnabled(app)
          .then((v) => [app, v] as const)
          .catch(() => [app, false] as const),
      ),
    ).then((rows) => {
      setEnabled(Object.fromEntries(rows));
      setLoaded(true);
    });
  }, []);
  const markDisabled = (app: string) =>
    setEnabled((m) => (m[app] ? { ...m, [app]: false } : m));
  const toggle = (app: string, on: boolean) => {
    setToggleErr(null);
    void relayApi
      .setAutoFailoverEnabled(app, on)
      .then(() => setEnabled((m) => ({ ...m, [app]: on })))
      .catch((e) => setToggleErr(typeof e === "string" ? e : String(e)));
  };
  const active = ROUTED_APPS.filter((a) => enabled[a]);
  return (
    <div className="rd-settings">
      <p className="rd-routing-page-hint">{t("routingPageHint")}</p>
      <div
        className="rd-enable-strip"
        role="group"
        aria-label={t("enableRouting")}
      >
        <span className="rd-enable-strip__label">{t("enableRouting")}</span>
        {ROUTED_APPS.map((app) => (
          <label
            key={app}
            className="rd-sink-toggle"
            title={t("failoverToggleHint")}
          >
            <input
              type="checkbox"
              checked={!!enabled[app]}
              disabled={!loaded}
              onChange={(e) => toggle(app, e.target.checked)}
            />
            {appDisplayName(app)}
          </label>
        ))}
        {toggleErr && (
          <span className="rd-routing-error" role="alert">
            {toggleErr}
          </span>
        )}
      </div>
      {loaded && active.length === 0 && (
        <p className="rd-routing-state">{t("routingNoActive")}</p>
      )}
      {active.map((app) => (
        <AppRoutingCard key={app} app={app} onDisabled={markDisabled} />
      ))}
    </div>
  );
}
