import { useEffect, useState } from "react";
import { Settings2 } from "lucide-react";
import { useTranslation } from "react-i18next";
import {
  relayApi,
  type RelayApplyApps,
  type RelayTarget,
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

  // 路由策略：选中支持路由策略的程序时展示策略下拉 + 429 沉底开关
  const ROUTED_APPS = new Set(["claude", "codex", "gemini", "grokbuild"]);
  const [strategy, setStrategy] = useState<string | null>(null);
  const [sink, setSink] = useState(false);
  const [sunkIds, setSunkIds] = useState<string[]>([]);
  useEffect(() => {
    if (!program || !ROUTED_APPS.has(program)) {
      setStrategy(null);
      return;
    }
    let cancelled = false;
    void relayApi
      .getRoutingStrategy(program)
      .then((s) => {
        if (!cancelled) setStrategy(s);
      })
      .catch(() => {
        if (!cancelled) setStrategy(null);
      });
    void relayApi
      .getRoutingSink(program)
      .then((v) => {
        if (!cancelled) setSink(v);
      })
      .catch(() => undefined);
    void relayApi
      .listSunkProviders()
      .then((ids) => {
        if (!cancelled) setSunkIds(ids);
      })
      .catch(() => undefined);
    return () => {
      cancelled = true;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [program]);

  const onStrategy = async (value: string) => {
    if (!program) return;
    setStrategy(value);
    try {
      await relayApi.setRoutingStrategy(program, value);
    } catch {
      void relayApi
        .getRoutingStrategy(program)
        .then(setStrategy)
        .catch(() => undefined);
    }
  };

  const onSink = async (enabled: boolean) => {
    if (!program) return;
    setSink(enabled);
    try {
      await relayApi.setRoutingSink(program, enabled);
    } catch {
      void relayApi
        .getRoutingSink(program)
        .then(setSink)
        .catch(() => undefined);
    }
  };

  const onUnrestAll = async () => {
    try {
      await Promise.all(sunkIds.map((id) => relayApi.unrestProvider(id)));
      setSunkIds([]);
    } catch {
      void relayApi
        .listSunkProviders()
        .then(setSunkIds)
        .catch(() => undefined);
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
          {sunkIds.length > 0 && (
            <button
              type="button"
              className="rd-sunk-badge"
              title={sunkIds.join(", ")}
              onClick={() => void onUnrestAll()}
              disabled={busy}
            >
              {t("sunkProviders", { count: sunkIds.length })}
            </button>
          )}
        </>
      )}
      <Action onClick={() => onConfigure()} disabled={busy}>
        <Settings2 size={14} />
        {t("manageTargets")}
      </Action>
    </section>
  );
}
