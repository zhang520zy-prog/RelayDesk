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
  // 红绿灯单层语义：一个分组同一时刻只有一种灯色，优先级——
  // 接入层死(key 失效)=全灭红灯，不再与模型层状态叠加组合。
  // green 可用/实测可用 · yellow 部分可用/连接异常 · red 接入失效/不可用 · gray 未接入/检测中
  const deep = (health.probes?.length ?? 0) > 0;
  const auth = health.reason === "auth";
  const [light, labelKey, adviceKey]: [string, string, string] = (() => {
    switch (health.status) {
      case "checking":
        return ["gray", "laneHealthChecking", ""];
      case "noToken":
        return ["gray", "laneHealthNoToken", ""];
      case "ok":
        return ["green", deep ? "laneHealthVerified" : "laneHealthOk", ""];
      case "partial":
        return ["yellow", "laneHealthPartial", "laneAdvicePartial"];
      case "modelsDead":
        return ["red", "laneHealthDead", "laneAdviceDead"];
      case "empty":
        return ["red", "laneHealthEmpty", "laneAdviceEmpty"];
      case "unreachable":
        return auth
          ? ["red", "laneHealthKeyDead", "laneAdviceAuth"]
          : ["yellow", "laneHealthConnErr", "laneAdviceConnErr"];
      default:
        return ["gray", "laneHealthNoToken", ""];
    }
  })();
  // tooltip：第一行「是什么+怎么办」的大白话，第二行原始报文，随后逐模型失败明细。
  const advice = adviceKey ? t(adviceKey) : "";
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
      className={`rd-lane-health is-${light} ${health.status === "checking" ? "is-checking" : ""}`}
      title={title || undefined}
    >
      <i />
      {t(labelKey)}
      <button
        type="button"
        className="rd-lane-probe"
        aria-label={t("laneProbe")}
        title={t("laneProbeTitle")}
        disabled={health.status === "checking"}
        onClick={onProbe}
      >
        <Activity size={11} />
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
