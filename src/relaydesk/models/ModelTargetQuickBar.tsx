import { useEffect, useState } from "react";
import { AlertCircle, Check, Loader2, Settings2 } from "lucide-react";
import { useTranslation } from "react-i18next";
import {
  relayApi,
  type RelayApplyApps,
  type RelayTarget,
  type RoutingView,
} from "@/lib/api/relay";
import {
  targetIds,
  targetLabels,
  toAppId,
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
  onToggleApp,
  onConfigure,
}: {
  apps: RelayApplyApps;
  report: ApplyReport | null;
  busy: boolean;
  /** 当前选中的程序筛选；null = 全部（仅用于路由实况展示） */
  program: ModelProgram | null;
  /** 点击 chip = 切换该工具的应用目标开关 */
  onToggleApp: (app: RelayTarget) => void;
  onConfigure: (app?: RelayTarget) => void;
}) {
  const { t } = useTranslation("relaydesk");

  // 路由实况：选中支持路由策略的程序时载入视图（策略/沉底/候选状态一处取齐）。
  // program 用对外家族名（grok），后端路由接口用内部 AppId（grokbuild）。
  const ROUTED_APPS = new Set<string>(["claude", "codex", "gemini", "grok"]);
  const [view, setView] = useState<RoutingView | null>(null);
  const refreshView = (app: ModelProgram) => {
    void relayApi
      .getRoutingView(toAppId(app as RelayTarget))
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
      .getRoutingView(toAppId(program as RelayTarget))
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

  const fmtClock = (ts: number) => {
    const d = new Date(ts * 1000);
    return `${String(d.getHours()).padStart(2, "0")}:${String(
      d.getMinutes(),
    ).padStart(2, "0")}`;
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
      <span className="rd-target-quick-bar__label">{t("applyTargets")}</span>
      <div
        className="rd-target-quick-bar__icons"
        role="group"
        aria-label={t("applyTargets")}
      >
        {targetIds.map((app) => {
          const vendor = TOOL_VENDORS[app];
          const enabled = !!apps?.[app];
          const result = report?.results.find((r) => r.app === app);
          const inFlight = !!report && !result && report.targets.includes(app);
          const state = !enabled
            ? "off"
            : result?.ok
              ? "synced"
              : result
                ? "failed"
                : inFlight
                  ? "pending"
                  : "idle";
          const name = vendor?.name ?? targetLabels[app];
          const stateLabel =
            state === "failed"
              ? t("syncFailed")
              : state === "synced"
                ? t("synced")
                : state === "pending"
                  ? t("syncPending")
                  : t(enabled ? "enabled" : "disabled");
          return (
            <button
              key={app}
              type="button"
              aria-pressed={enabled}
              className={`rd-target-quick-bar__chip${enabled ? " is-on" : ""}${state === "failed" ? " is-failed" : ""}`}
              onClick={() => onToggleApp(app)}
              disabled={busy}
              aria-label={`${name} · ${t("syncToTool")} · ${stateLabel}`}
              title={`${name} · ${stateLabel}`}
            >
              <span className="rd-target-quick-bar__box" aria-hidden="true">
                {enabled &&
                  (state === "pending" ? (
                    <Loader2 size={10} className="rd-spin" />
                  ) : (
                    <Check size={11} />
                  ))}
              </span>
              {vendor ? <vendor.Icon size={15} color="currentColor" /> : null}
              <span>{name}</span>
              {state === "failed" && (
                <AlertCircle
                  size={12}
                  aria-hidden="true"
                  className="rd-target-quick-bar__alert"
                />
              )}
            </button>
          );
        })}
      </div>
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
                role="img"
                aria-label={t(`circuit_${c.circuit}`)}
                title={t(`circuit_${c.circuit}`)}
              />
              <span className="rd-route-live__row-stat">
                {t("todayCount", { n: c.todayRequests })}
              </span>
              <span className="rd-route-live__row-stat">
                {c.avgLatencyMs != null ? `~${c.avgLatencyMs}ms` : "—"}
              </span>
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
