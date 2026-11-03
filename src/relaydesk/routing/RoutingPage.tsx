import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { ChevronDown, ChevronUp, RefreshCw, X } from "lucide-react";
import { relayApi, type RoutingView } from "@/lib/api/relay";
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

const STRATEGIES = [
  "order",
  "smart",
  "usage",
  "sticky",
  "rotate",
  "weight",
  "fast",
] as const;

function AppRoutingCard({ app }: { app: string }) {
  const { t } = useTranslation("relaydesk");
  const [view, setView] = useState<RoutingView | null>(null);
  const [error, setError] = useState(false);
  const [actionError, setActionError] = useState<string | null>(null);
  const [available, setAvailable] = useState<{ id: string; name: string }[]>(
    [],
  );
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
  };
  useEffect(() => {
    refresh();
    // eslint-disable-next-line react-hooks/exhaustive-deps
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
          {actionError && (
            <p className="rd-routing-error" role="alert">
              {actionError}
            </p>
          )}
          <div className="rd-setting-row">
            <label htmlFor={`rd-strategy-${app}`}>{t("routingStrategy")}</label>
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
            <label className="rd-sink-toggle" title={t("routingSinkHint")}>
              <input
                type="checkbox"
                checked={view.sinkEnabled}
                onChange={(e) =>
                  void write(() =>
                    relayApi.setRoutingSink(app, e.target.checked),
                  )
                }
              />
              {t("routingSink")}
            </label>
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
                  </span>
                  <span
                    className={`rd-route-live__row-dot rd-route-live__row-dot--${c.circuit}`}
                    title={t(`circuit_${c.circuit}`)}
                  />
                  <span className="rd-route-live__row-stat">
                    {t("todayCount", { n: c.todayRequests })}
                  </span>
                  <span className="rd-route-live__row-stat">
                    {c.avgLatencyMs != null ? `~${c.avgLatencyMs}ms` : "—"}
                  </span>
                  {c.successRate != null && (
                    <span
                      className={`rd-route-live__row-stat${c.successRate < 1 ? " rd-route-live__row-stat--bad" : ""}`}
                      title={t("successRateHint")}
                    >
                      {`${t("successRate")} ${Math.round(c.successRate * 100)}%`}
                    </span>
                  )}
                  {c.sunk && (
                    <button
                      type="button"
                      className="rd-sunk-badge"
                      title={t("sunkProviderHint")}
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
