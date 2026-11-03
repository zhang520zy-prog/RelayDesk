import { useEffect, useState } from "react";
import { Settings2 } from "lucide-react";
import { useTranslation } from "react-i18next";
import {
  relayApi,
  type RelayApplyApps,
  type RelayTarget,
  type RoutingView,
} from "@/lib/api/relay";
import {
  deployOnlyIds,
  targetIds,
  targetLabels,
  type ApplyReport,
} from "../state/useRelayApply";
import { TOOL_VENDORS } from "../environment/toolIcons";
import type { ModelProgram } from "./modelPresentation";
import { Action } from "../ui";

export function ModelTargetQuickBar({
  apps,
  report,
  busy,
  program,
  onProgram,
  onConfigure,
}: {
  apps: RelayApplyApps;
  report: ApplyReport | null;
  busy: boolean;
  /** 当前选中的程序筛选；null = 全部 */
  program: ModelProgram | null;
  onProgram: (program: ModelProgram | null) => void;
  onConfigure: (app?: RelayTarget) => void;
}) {
  const { t } = useTranslation("relaydesk");

  // 路由实况：选中支持路由策略的程序时载入视图（策略/沉底/候选状态一处取齐）
  const ROUTED_APPS = new Set(["claude", "codex", "gemini", "grokbuild"]);
  const [view, setView] = useState<RoutingView | null>(null);
  const strategy = view?.strategy ?? null;
  const sink = view?.sinkEnabled ?? false;
  const refreshView = (app: string) => {
    void relayApi
      .getRoutingView(app)
      .then(setView)
      .catch(() => undefined);
  };
  useEffect(() => {
    if (!program || !ROUTED_APPS.has(program)) {
      setView(null);
      return;
    }
    let cancelled = false;
    void relayApi
      .getRoutingView(program)
      .then((v) => {
        if (!cancelled) setView(v);
      })
      .catch(() => {
        if (!cancelled) setView(null);
      });
    return () => {
      cancelled = true;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [program]);

  const onStrategy = async (value: string) => {
    if (!program) return;
    try {
      await relayApi.setRoutingStrategy(program, value);
    } finally {
      refreshView(program);
    }
  };

  const onSink = async (enabled: boolean) => {
    if (!program) return;
    try {
      await relayApi.setRoutingSink(program, enabled);
    } finally {
      refreshView(program);
    }
  };

  const onUnrest = async (providerId: string) => {
    if (!program) return;
    try {
      await relayApi.unrestProvider(providerId);
    } finally {
      refreshView(program);
    }
  };

  const onWeight = async (providerId: string, weight: number) => {
    if (!program) return;
    const w = Math.max(0, Math.min(16, Math.floor(weight) || 0));
    try {
      await relayApi.setRoutingWeight(providerId, w);
    } finally {
      refreshView(program);
    }
  };

  return (
    <section className="rd-target-quick-bar" aria-label={t("applyTargets")}>
      <div className="rd-target-quick-bar__icons" role="tablist">
        {targetIds.map((app) => {
          const vendor = TOOL_VENDORS[app];
          const enabled = apps?.[app];
          const result = report?.results.find((r) => r.app === app);
          const state = !enabled
            ? "disabled"
            : result?.ok
              ? "synced"
              : result
                ? "failed"
                : "pending";
          const stateKey =
            state === "pending"
              ? "syncPending"
              : state === "failed"
                ? "syncFailed"
                : state;
          const name = vendor?.name ?? targetLabels[app];
          const active = program === app;
          return (
            <button
              key={app}
              type="button"
              role="tab"
              aria-selected={active}
              className={`rd-target-quick-bar__chip rd-target-quick-bar__chip--${state}${active ? " rd-target-quick-bar__chip--active" : ""}`}
              onClick={() => onProgram(active ? null : app)}
              disabled={busy}
              aria-label={`${name} · ${t(stateKey)}`}
              title={`${name} · ${t(stateKey)}`}
            >
              {vendor ? <vendor.Icon size={17} /> : null}
              <span>{name}</span>
            </button>
          );
        })}
        {/* deploy-only 工具（Devin）同样作为程序筛选 chip：只显示其家族分组 */}
        {deployOnlyIds.map((id) => {
          const vendor = TOOL_VENDORS[id];
          const name = vendor?.name ?? id;
          const active = program === id;
          return (
            <button
              key={id}
              type="button"
              role="tab"
              aria-selected={active}
              className={`rd-target-quick-bar__chip rd-target-quick-bar__chip--deploy${active ? " rd-target-quick-bar__chip--active" : ""}`}
              onClick={() => onProgram(active ? null : id)}
              aria-label={name}
              title={name}
            >
              {vendor ? <vendor.Icon size={17} /> : null}
              <span>{name}</span>
            </button>
          );
        })}
      </div>
      {strategy != null && (
        <>
          <select
            className="rd-strategy-select"
            value={strategy}
            onChange={(e) => void onStrategy(e.target.value)}
            disabled={busy}
            aria-label={t("routingStrategy")}
            title={t("routingStrategyHint")}
          >
            <option value="order">{t("strategyOrder")}</option>
            <option value="usage">{t("strategyUsage")}</option>
            <option value="sticky">{t("strategySticky")}</option>
            <option value="rotate">{t("strategyRotate")}</option>
            <option value="weight">{t("strategyWeight")}</option>
            <option value="fast">{t("strategyFast")}</option>
          </select>
          <label className="rd-sink-toggle" title={t("routingSinkHint")}>
            <input
              type="checkbox"
              checked={sink}
              onChange={(e) => void onSink(e.target.checked)}
              disabled={busy}
            />
            {t("routingSink")}
          </label>
        </>
      )}
      {view?.failoverEnabled && (
        <p className="rd-route-live__status rd-route-live__status--on">
          {t("routingTakeoverNote")}
        </p>
      )}
      {view != null && view.candidates.length > 0 && (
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
              {c.sunk && (
                <button
                  type="button"
                  className="rd-sunk-badge"
                  title={t("sunkProviderHint")}
                  onClick={() => void onUnrest(c.providerId)}
                  disabled={busy}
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
                  disabled={busy}
                  aria-label={`${c.providerName} ${t("weightEditor")}`}
                  onChange={(e) =>
                    void onWeight(c.providerId, Number(e.target.value))
                  }
                />
              )}
            </div>
          ))}
        </div>
      )}
      <Action onClick={() => onConfigure()} disabled={busy}>
        <Settings2 size={14} />
        {t("manageTargets")}
      </Action>
    </section>
  );
}
