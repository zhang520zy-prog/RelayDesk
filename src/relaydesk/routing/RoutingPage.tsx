import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { ChevronDown, ChevronUp, Plus, RefreshCw, X } from "lucide-react";
import {
  relayApi,
  type RelayGroup,
  type RoutePoolView,
  type RouteTemplateSpec,
  type RoutingView,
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

function AppRoutingCard({ app }: { app: string }) {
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
  // §3.5 T3 一键模板卡片 + 自动成组开关（默认开）
  const [templates, setTemplates] = useState<RouteTemplateSpec[]>([]);
  const [autoGroupsOn, setAutoGroupsOn] = useState(true);
  // 分组卡两态：editingPools[id]=true 时显示改名/策略/成员编辑控件，否则纯展示
  const [editingPools, setEditingPools] = useState<Record<string, boolean>>({});
  // §3.7.6 最近请求行点开看"这次请求是怎么路由的"
  const [expandedReqs, setExpandedReqs] = useState<Record<string, boolean>>({});
  const refresh = () => {
    relayApi
      .getRoutingView(app)
      .then((v) => {
        setView(v);
        setError(false);
        return v.failoverEnabled
          ? relayApi.getAvailableProvidersForFailover(app)
          : [];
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
  const laneCount = (view?.candidates ?? []).reduce(
    (n, c) => n + (c.poolStrategy != null ? (c.poolMembers?.length ?? 0) : 1),
    0,
  );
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

  return (
    <section className="rd-setting-section">
      <div className="rd-routing-card-head">
        <h2>
          {TOOL_VENDORS[app]?.name ??
            targetLabels[app as keyof typeof targetLabels] ??
            app}
        </h2>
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
          <div className="rd-setting-row">
            <label className="rd-sink-toggle" title={t("failoverToggleHint")}>
              <input
                type="checkbox"
                checked={view.failoverEnabled}
                onChange={(e) =>
                  void write(() =>
                    relayApi.setAutoFailoverEnabled(app, e.target.checked),
                  )
                }
              />
              {t("failoverToggle")}
            </label>
          </div>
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
          <p className="rd-routing-desc">{t(`routingDesc_${view.strategy}`)}</p>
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
            <div className="rd-setting-row">
              <label className="rd-sink-toggle" title={t("autoGroupsToggleHint")}>
                <input
                  type="checkbox"
                  checked={autoGroupsOn}
                  onChange={(e) =>
                    void write(async () => {
                      await relayApi.setAutoGroupsEnabled(app, e.target.checked);
                      await relayApi.syncAutoGroups(app);
                    })
                  }
                />
                {t("autoGroupsToggle")}
              </label>
            </div>
          </details>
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
            </div>
            {templates.length > 0 && (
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
                        {pool.name}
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
                    {editing ? (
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
                    ) : (
                      <span className="rd-pool-strategyview">
                        {t(
                          `strategy${pool.strategy[0].toUpperCase()}${pool.strategy.slice(1)}`,
                        )}
                      </span>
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
                  <div className="rd-pool-members">
                    {pool.members.map((m) => (
                      <span key={m.id} className="rd-pool-chip">
                        {m.name}
                        {m.model ? `·${m.model}` : ""}
                        {m.effort ? `@${m.effort}` : ""}
                        {editing && (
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
                        )}
                      </span>
                    ))}
                    {editing && (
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
                                members: [
                                  ...pool.members.map((x) => ({
                                    lane: x.id,
                                    model: x.model,
                                    effort: x.effort,
                                  })),
                                  v,
                                ],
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
                                <option key={g.name} value={`group:${g.name}`}>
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
                    )}
                  </div>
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
                  <span
                    className={`rd-route-live__row-dot rd-route-live__row-dot--${c.circuit}`}
                    title={t(`circuit_${c.circuit}`)}
                  />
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
                  <span className="rd-route-live__row-stat">
                    {t("todayCount", { n: c.todayRequests })}
                  </span>
                  <span className="rd-route-live__row-stat">
                    {c.avgLatencyMs != null ? `~${c.avgLatencyMs}ms` : "—"}
                  </span>
                  {c.firstByteMs != null && (
                    <span
                      className="rd-route-live__row-stat"
                      title={t("firstByteHint")}
                    >
                      {t("firstByte", { ms: Math.round(c.firstByteMs) })}
                    </span>
                  )}
                  {c.slow === true && (
                    <span
                      className="rd-route-live__row-stat rd-route-live__row-stat--bad"
                      title={t("laneSlowHint")}
                    >
                      {t("laneSlow")}
                    </span>
                  )}
                  {c.groupRatio != null && (
                    <span
                      className="rd-route-live__row-stat"
                      title={t("groupRatioHint")}
                    >
                      {t("laneGroupRatio", { r: c.groupRatio })}
                    </span>
                  )}
                  {c.successRate != null && (
                    <span
                      className={`rd-route-live__row-stat${c.successRate < 1 ? " rd-route-live__row-stat--bad" : ""}`}
                      title={t("successRateHint")}
                    >
                      {`${t("successRate")} ${Math.round(c.successRate * 100)}%`}
                    </span>
                  )}
                  {c.restUntilEpoch != null && (
                    <button
                      type="button"
                      className="rd-sunk-badge"
                      title={`${t("restHint", {
                        time: fmtClock(c.restUntilEpoch),
                        cls: c.restClass ?? "",
                      })}${
                        c.probeNextEpoch != null
                          ? ` · ${t("probeHint", { time: fmtClock(c.probeNextEpoch) })}`
                          : ""
                      }`}
                      onClick={() =>
                        void write(() => relayApi.unrestProvider(c.providerId))
                      }
                    >
                      {t("unrest")}
                    </button>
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
                              Math.min(16, Math.floor(Number(e.target.value))),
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
                            relayApi.removeFromFailoverQueue(app, c.providerId),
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
          {(view.recentRequests?.length ?? 0) > 0 && (
            <div className="rd-route-recent" aria-label={t("recentRequests")}>
              <span className="rd-route-recent__title">
                {t("recentRequests")}
              </span>
              {view.recentRequests!.map((r, i) => {
                const key = `${r.providerId}-${r.createdAt}-${i}`;
                const open = !!expandedReqs[key];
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
                      <span className="rd-route-recent__dur">
                        {r.durationMs != null
                          ? `${(r.durationMs / 1000).toFixed(1)}s`
                          : "—"}
                      </span>
                      {r.routeWhy && (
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
                      )}
                    </div>
                    {open && r.routeWhy && (
                      <div className="rd-route-recent__why">{r.routeWhy}</div>
                    )}
                  </div>
                );
              })}
            </div>
          )}
          {view.failoverEnabled && available.length > 0 && (
            <select
              className="rd-select rd-route-live__add"
              value=""
              aria-label={t("queueAdd")}
              onChange={(e) => {
                const id = e.target.value;
                if (id) void write(() => relayApi.addToFailoverQueue(app, id));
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
        </>
      )}
    </section>
  );
}

export function RoutingPage() {
  const { t } = useTranslation("relaydesk");
  return (
    <div className="rd-settings">
      <p className="rd-routing-page-hint">{t("routingPageHint")}</p>
      {ROUTED_APPS.map((app) => (
        <AppRoutingCard key={app} app={app} />
      ))}
    </div>
  );
}
