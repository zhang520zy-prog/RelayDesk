import { useMemo, useState } from "react";
import { Check, Copy, ArrowUpRight, Activity } from "lucide-react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import { copyText } from "@/lib/clipboard";
import type {
  RelayAppliedModel,
  RelayGroupHealth,
  RelayGroupModels,
  RelayModelInfo,
} from "@/lib/api/relay";
import { Action } from "../ui";
import { ModelPicker } from "./ModelPicker";
import type { ApplyReport } from "../state/useRelayApply";

/** 搜索过滤一个分组内的模型；无搜索词时返回全部 */
function filterModels(
  models: RelayModelInfo[],
  query: string,
): RelayModelInfo[] {
  if (!query) return models;
  const q = query.toLocaleLowerCase();
  return models.filter((m) =>
    [m.id, m.description ?? "", ...(m.tags ?? [])].some((v) =>
      v.toLocaleLowerCase().includes(q),
    ),
  );
}

/** 线路健康徽标：凭证/模型可用性实时状态；detail 与逐模型失败放 title */
function HealthChip({
  health,
  onProbe,
}: {
  health: RelayGroupHealth;
  onProbe: () => void;
}) {
  const { t } = useTranslation("relaydesk");
  const key = `laneHealth${health.status[0].toUpperCase()}${health.status.slice(1)}`;
  // 不可达原因：第一行给「怎么办」的可行动建议，第二行才是原始报文。
  const reasonKey = health.reason
    ? health.reason[0].toUpperCase() + health.reason.slice(1)
    : "";
  const advice = reasonKey ? t(`laneAdvice${reasonKey}`) : "";
  const title = [
    advice,
    advice !== health.detail ? health.detail : "",
    health.probedAt
      ? t("probedAt", {
          time: new Date(health.probedAt * 1000).toLocaleTimeString([], {
            hour: "2-digit",
            minute: "2-digit",
          }),
        })
      : "",
    ...(health.probes ?? [])
      .filter((p) => !p.ok)
      .map((p) => `${p.model}: ${p.detail ?? "✗"}`),
  ]
    .filter(Boolean)
    .join("\n");
  return (
    <span
      className={`rd-lane-health is-${health.status}`}
      title={title || undefined}
    >
      <i />
      {t(key)}
      {health.status === "unreachable" && health.reason && (
        <em className="rd-lane-reason">{t(`laneReason${reasonKey}`)}</em>
      )}
      {health.modelCount != null && health.status === "ok" && (
        <em>{health.modelCount}</em>
      )}
      <button
        type="button"
        className="rd-lane-probe"
        aria-label={t("laneProbe")}
        title={t("laneProbeTitle")}
        disabled={health.status === "checking"}
        onClick={onProbe}
      >
        <Activity size={11} />
        {t("laneProbe")}
      </button>
    </span>
  );
}

function GroupCard({
  group,
  ratio,
  models,
  current,
  busy,
  report,
  apply,
  health,
  onProbe,
}: {
  group: string;
  ratio?: number;
  models: RelayModelInfo[];
  current?: RelayAppliedModel;
  busy: boolean;
  report: ApplyReport | null;
  apply: (group: string, model: string) => void;
  health?: RelayGroupHealth;
  onProbe: (group: string) => void;
}) {
  const { t } = useTranslation("relaydesk");
  const activeModel = current?.group === group ? current.model : null;
  const [selected, setSelected] = useState<string>(
    activeModel ?? models[0]?.id ?? "",
  );
  const [copied, setCopied] = useState(false);
  // 深测后标红不可用模型——目录广告≠可用，probes 才是实测结果
  const deadModels = useMemo(
    () =>
      new Set(
        (health?.probes ?? [])
          .filter((p) => !p.ok)
          .map((p) => p.model.toLowerCase()),
      ),
    [health],
  );
  // probes 非空才算实测过；checking 中禁止重复触发
  const deepChecked = (health?.probes?.length ?? 0) > 0;
  const checking = health?.status === "checking";

  // 搜索/数据刷新后当前选中项可能不在列表里，回落到第一个可选模型
  const effectiveSelected = models.some((m) => m.id === selected)
    ? selected
    : (models[0]?.id ?? "");
  const active = activeModel != null && effectiveSelected === activeModel;
  const phase = report?.group === group ? report.phase : null;

  const selectedInfo = models.find((m) => m.id === effectiveSelected);
  const priceHint = [
    selectedInfo?.modelRatio != null &&
      `${t("modelRatio")} ×${selectedInfo.modelRatio}`,
    selectedInfo?.groupRatio != null &&
      `${t("groupRatio")} ×${selectedInfo.groupRatio}`,
    selectedInfo?.completionRatio != null &&
      `${t("completionRatio")} ×${selectedInfo.completionRatio}`,
  ]
    .filter(Boolean)
    .join(" · ");

  async function copy(id: string) {
    try {
      await copyText(id);
      setCopied(true);
      toast.success(t("copied"));
      setTimeout(() => setCopied(false), 1500);
    } catch {
      toast.error(t("copyFailed"));
    }
  }

  return (
    <li className={`rd-model-group ${active ? "is-current" : ""}`}>
      <div className="rd-model-group-name">
        <h3 title={group}>{group}</h3>
        <span className="rd-model-group-count">
          {t("modelCount", { count: models.length })}
        </span>
        {health && (
          <HealthChip health={health} onProbe={() => onProbe(group)} />
        )}
      </div>
      <div className="rd-model-group-billing" title={priceHint || undefined}>
        <span className="rd-rate">{ratio != null ? `×${ratio}` : "—"}</span>
        <small className="rd-price-note">{t("groupRatio")}</small>
      </div>
      <div className="rd-model-group-pick">
        <ModelPicker
          group={group}
          models={models}
          value={effectiveSelected}
          disabled={busy || !models.length}
          onSelect={setSelected}
          deadModels={deadModels}
          deepChecked={deepChecked}
          checking={checking}
          onProbe={() => onProbe(group)}
        />
        <button
          type="button"
          className="rd-copy"
          aria-label={`${t("copyId")}: ${effectiveSelected} / ${group}`}
          title={t("copyId")}
          disabled={!effectiveSelected}
          onClick={() => void copy(effectiveSelected)}
        >
          {copied ? (
            <Check size={13} className="rd-copy-pop" />
          ) : (
            <Copy size={13} />
          )}
        </button>
      </div>
      <Action
        className={`${active ? "rd-in-use" : "rd-use"} ${phase ? "rd-row-phase" : ""}`}
        disabled={busy || !effectiveSelected}
        onClick={() => apply(group, effectiveSelected)}
        aria-label={t(active ? "reapply" : "apply")}
        title={t(active ? "reapply" : "applyModel")}
      >
        {phase ? (
          t(phase)
        ) : active ? (
          <>
            <Check size={13} />
            {t("inUse")}
          </>
        ) : (
          <>
            {t("apply")}
            <ArrowUpRight size={13} />
          </>
        )}
      </Action>
    </li>
  );
}

export function ModelGroupCards({
  groups,
  search,
  current,
  busy,
  report,
  apply,
  health,
  onProbe,
}: {
  groups: RelayGroupModels[];
  search: string;
  current?: RelayAppliedModel;
  busy: boolean;
  report: ApplyReport | null;
  apply: (group: string, model: string) => void;
  health?: Record<string, RelayGroupHealth>;
  onProbe?: (group: string) => void;
}) {
  const visible = useMemo(() => {
    const query = search.trim();
    return groups
      .map((g) => ({ ...g, models: filterModels(g.models, query) }))
      .filter((g) => g.models.length > 0);
  }, [groups, search]);

  return (
    <ul className="rd-model-groups">
      {visible.map((g) => (
        <GroupCard
          key={g.group}
          group={g.group}
          ratio={g.ratio}
          models={g.models}
          current={current}
          busy={busy}
          report={report}
          apply={apply}
          health={health?.[g.group]}
          onProbe={onProbe ?? (() => {})}
        />
      ))}
    </ul>
  );
}
