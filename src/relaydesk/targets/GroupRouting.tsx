import { useEffect, useId, useState } from "react";
import { useTranslation } from "react-i18next";
import {
  AlertTriangle,
  Ban,
  Loader2,
  RefreshCw,
  RotateCcw,
  X,
} from "lucide-react";
import {
  inferDeployTools,
  inferRelayTargets,
  relayApi,
  type RelayApplyApps,
  type RelayGroup,
  type RelayGroupTarget,
  type RelayTarget,
  type RoutePoolView,
} from "@/lib/api/relay";
import { targetIds, targetLabels, toAppId } from "../state/useRelayApply";
import { Action } from "../ui";
import "./group-routing.css";

type ChangeGroupTarget = (
  group: string,
  target: RelayGroupTarget | null,
) => Promise<boolean>;
type Selection = RelayTarget | "auto" | "disabled";

/** 分组的归属判定：显式覆盖 > 家族推断 > 全部已启用；仅部署组单列 */
type Bucket =
  | { kind: "explicit"; tool: RelayTarget }
  | { kind: "inferred"; tool: RelayTarget }
  | { kind: "all" }
  | { kind: "deploy" }
  | { kind: "disabled" };

function bucketOf(group: RelayGroup, mapped?: RelayGroupTarget): Bucket {
  if (mapped === "disabled") return { kind: "disabled" };
  if (mapped) return { kind: "explicit", tool: mapped };
  const inferred = inferRelayTargets(group.name)[0];
  if (inferred) return { kind: "inferred", tool: inferred };
  if (inferDeployTools(group.name)[0]) return { kind: "deploy" };
  return { kind: "all" };
}

function GroupChip({
  group,
  explicit,
  disabledTarget,
  busy,
  onUnassign,
  onDisable,
  onEnable,
  stateDisabled = false,
}: {
  group: RelayGroup;
  explicit: boolean;
  disabledTarget: boolean;
  busy: boolean;
  onUnassign?: () => void;
  onDisable?: () => void;
  onEnable?: () => void;
  stateDisabled?: boolean;
}) {
  const { t } = useTranslation("relaydesk");
  return (
    <span
      className={`rd-group-chip ${explicit ? "is-explicit" : "is-auto"}${disabledTarget || stateDisabled ? " is-disabled" : ""}${stateDisabled ? " is-state-disabled" : ""}`}
      title={group.desc || group.name}
    >
      {group.name}
      {explicit && (
        <span className="rd-group-chip__tag">{t("groupRoutingLocal")}</span>
      )}
      {disabledTarget && (
        <AlertTriangle
          size={12}
          aria-hidden="true"
          className="rd-group-chip__warn"
        />
      )}
      {explicit && onUnassign && (
        <button
          type="button"
          className="rd-group-chip__x"
          aria-label={`${group.name} · ${t("unrest")}`}
          title={t("groupResetToAuto")}
          disabled={busy}
          onClick={onUnassign}
        >
          <X size={11} />
        </button>
      )}
      {!stateDisabled && onDisable && (
        <button
          type="button"
          className="rd-group-chip__x"
          aria-label={`${group.name} · ${t("groupDisable")}`}
          title={t("groupDisable")}
          disabled={busy}
          onClick={onDisable}
        >
          <Ban size={11} />
        </button>
      )}
      {stateDisabled && onEnable && (
        <button
          type="button"
          className="rd-group-chip__x"
          aria-label={`${group.name} · ${t("groupEnableAuto")}`}
          title={t("groupEnableAuto")}
          disabled={busy}
          onClick={onEnable}
        >
          <RotateCcw size={11} />
        </button>
      )}
    </span>
  );
}

function ToolGroupRow({
  tool,
  groups,
  pools,
  others,
  apps,
  busy,
  saving,
  onSave,
}: {
  tool: RelayTarget;
  groups: { group: RelayGroup; explicit: boolean }[];
  pools: RoutePoolView[];
  others: RelayGroup[];
  apps: RelayApplyApps;
  busy: boolean;
  saving: Map<string, Selection>;
  onSave: (group: string, sel: Selection) => void;
}) {
  const { t } = useTranslation("relaydesk");
  const enabled = apps[tool];
  return (
    <div className={`rd-tool-group ${enabled ? "" : "is-off"}`} role="listitem">
      <span className="rd-tool-group__name" title={targetLabels[tool]}>
        {targetLabels[tool]}
      </span>
      <div className="rd-tool-group__chips">
        {groups.map(({ group, explicit }) => (
          <GroupChip
            key={group.name}
            group={group}
            explicit={explicit}
            disabledTarget={explicit && !enabled}
            busy={busy || saving.has(group.name)}
            onUnassign={() => onSave(group.name, "auto")}
            onDisable={() => onSave(group.name, "disabled")}
          />
        ))}
        {pools.map((pool) => (
          <span
            key={pool.id}
            className="rd-group-chip is-pool"
            title={
              pool.members.map((m) => m.name).join(" · ") +
              (pool.models.length
                ? `\n${t("poolModels")}: ${pool.models.join(", ")}`
                : "")
            }
          >
            {pool.name}
            <span className="rd-group-chip__tag">
              {t("poolBadge", { n: pool.members.length })}
            </span>
          </span>
        ))}
        {(groups.some((g) => saving.has(g.group.name)) ||
          [...saving.values()].some((sel) => sel === tool)) && (
          <span className="rd-routing-saving" role="status">
            <Loader2 size={13} className="rd-spin" aria-hidden="true" />
            {t("groupRoutingSaving")}
          </span>
        )}
      </div>
      <select
        className="rd-tool-group__assign"
        value=""
        disabled={busy}
        aria-label={`${targetLabels[tool]} · ${t("groupAssign")}`}
        title={t("groupAssign")}
        onChange={(e) => {
          const g = e.target.value;
          if (g) onSave(g, tool);
          e.target.value = "";
        }}
      >
        <option value="">{t("groupAssign")}</option>
        {others.map((g) => (
          <option key={g.name} value={g.name}>
            {g.name}
          </option>
        ))}
      </select>
      {!enabled && groups.some((g) => g.explicit) && (
        <span className="rd-routing-warning rd-tool-group__warn">
          <AlertTriangle size={13} />
          {t("groupRoutingDisabled", { target: targetLabels[tool] })}
        </span>
      )}
    </div>
  );
}

export function GroupRouting({
  apps,
  groups,
  groupTargets,
  busy,
  loading,
  loadingError,
  refresh,
  changeGroupTarget,
}: {
  apps: RelayApplyApps;
  groups: RelayGroup[];
  groupTargets: Record<string, RelayGroupTarget>;
  busy: boolean;
  loading: boolean;
  loadingError: boolean;
  refresh: () => void;
  changeGroupTarget: ChangeGroupTarget;
}) {
  const { t } = useTranslation("relaydesk");
  const headingId = useId();
  const [saving, setSaving] = useState<Map<string, Selection>>(new Map());
  // 各端的路由分组（路由页管理，这里只读展示绑定关系）
  const [poolsByApp, setPoolsByApp] = useState<Record<string, RoutePoolView[]>>(
    {},
  );
  useEffect(() => {
    let alive = true;
    for (const tool of targetIds) {
      relayApi
        .listRoutePools(toAppId(tool))
        .then((pools) => {
          if (alive && pools.length)
            setPoolsByApp((prev) => ({ ...prev, [tool]: pools }));
        })
        .catch(() => {});
    }
    return () => {
      alive = false;
    };
  }, []);
  const [failed, setFailed] = useState<{
    group: string;
    sel: Selection;
  } | null>(null);

  async function save(group: string, sel: Selection) {
    if (busy || saving.has(group)) return;
    setSaving((prev) => new Map(prev).set(group, sel));
    setFailed(null);
    let ok = false;
    try {
      ok = await changeGroupTarget(group, sel === "auto" ? null : sel);
    } catch {
      // Keep raw backend details out of the UI, including credentials.
    } finally {
      setSaving((prev) => {
        const next = new Map(prev);
        next.delete(group);
        return next;
      });
      if (!ok) setFailed({ group, sel });
    }
  }

  // 按归属把分组摊到各工具卡行；自动组收进兜底行
  const byTool = new Map<
    RelayTarget,
    { group: RelayGroup; explicit: boolean }[]
  >();
  const autoPool: RelayGroup[] = [];
  const deployPool: RelayGroup[] = [];
  const disabledPool: RelayGroup[] = [];
  for (const group of groups) {
    const b = bucketOf(group, groupTargets[group.name]);
    if (b.kind === "deploy") deployPool.push(group);
    else if (b.kind === "all") autoPool.push(group);
    else if (b.kind === "disabled") disabledPool.push(group);
    else {
      const list = byTool.get(b.tool) ?? [];
      list.push({ group, explicit: b.kind === "explicit" });
      byTool.set(b.tool, list);
    }
  }

  return (
    <section
      className="rd-group-routing rd-routing-panel"
      aria-labelledby={headingId}
    >
      <div className="rd-routing-heading">
        <div>
          <h2 id={headingId}>{t("groupRouting")}</h2>
          <p>{t("groupRoutingHint")}</p>
        </div>
        {!loading && !loadingError && (
          <span>{t("groupRoutingCount", { count: groups.length })}</span>
        )}
      </div>
      {loading && groups.length === 0 ? (
        <div
          className="rd-routing-skeleton"
          role="status"
          aria-label={t("groupRoutingLoading")}
        >
          <span className="sr-only">{t("groupRoutingLoading")}</span>
          {[0, 1, 2].map((row) => (
            <div key={row} aria-hidden="true">
              <i />
              <i />
            </div>
          ))}
        </div>
      ) : (
        <>
          {loadingError && (
            <div className="rd-routing-state rd-routing-error" role="alert">
              <span>{t("groupRoutingLoadFailed")}</span>
              <Action disabled={busy} onClick={refresh}>
                <RefreshCw size={14} />
                {t("retry")}
              </Action>
            </div>
          )}
          {groups.length ? (
            <div
              className="rd-tool-groups"
              role="list"
              aria-label={t("groupRouting")}
            >
              {targetIds.map((tool) => (
                <ToolGroupRow
                  key={tool}
                  tool={tool}
                  groups={byTool.get(tool) ?? []}
                  pools={poolsByApp[tool] ?? []}
                  others={groups.filter((g) => {
                    const b = bucketOf(g, groupTargets[g.name]);
                    return (
                      b.kind !== "deploy" &&
                      !(b.kind === "explicit" && b.tool === tool)
                    );
                  })}
                  {...{ apps, busy, saving, onSave: save }}
                />
              ))}
              {autoPool.length > 0 && (
                <div
                  className="rd-tool-group rd-tool-group--auto"
                  role="listitem"
                >
                  <span className="rd-tool-group__name">
                    {t("groupAutoBucket")}
                  </span>
                  <div className="rd-tool-group__chips">
                    {autoPool.map((g) => (
                      <GroupChip
                        key={g.name}
                        group={g}
                        explicit={false}
                        disabledTarget={false}
                        busy={busy || saving.has(g.name)}
                        onDisable={() => save(g.name, "disabled")}
                      />
                    ))}
                  </div>
                </div>
              )}
              {deployPool.length > 0 && (
                <div
                  className="rd-tool-group rd-tool-group--deploy"
                  role="listitem"
                >
                  <span className="rd-tool-group__name">
                    {t("groupRoutingDeployBadge")}
                  </span>
                  <div className="rd-tool-group__chips">
                    {deployPool.map((g) => (
                      <GroupChip
                        key={g.name}
                        group={g}
                        explicit={false}
                        disabledTarget={false}
                        busy={busy || saving.has(g.name)}
                        onDisable={() => save(g.name, "disabled")}
                      />
                    ))}
                  </div>
                </div>
              )}
              {disabledPool.length > 0 && (
                <div
                  className="rd-tool-group rd-tool-group--disabled"
                  role="listitem"
                >
                  <span className="rd-tool-group__name">
                    {t("groupDisabledBucket")}
                  </span>
                  <div className="rd-tool-group__chips">
                    {disabledPool.map((g) => (
                      <GroupChip
                        key={g.name}
                        group={g}
                        explicit={false}
                        disabledTarget={false}
                        stateDisabled
                        busy={busy || saving.has(g.name)}
                        onEnable={() => save(g.name, "auto")}
                      />
                    ))}
                  </div>
                </div>
              )}
            </div>
          ) : (
            !loadingError && (
              <p className="rd-routing-state">{t("groupRoutingEmpty")}</p>
            )
          )}
          {failed && (
            <div role="alert" className="rd-routing-error">
              <span>
                {t("groupRoutingSaveFailed")} · {failed.group}
              </span>
              <Action
                disabled={busy}
                onClick={() => void save(failed.group, failed.sel)}
              >
                <RefreshCw size={13} />
                {t("retry")}
              </Action>
            </div>
          )}
        </>
      )}
    </section>
  );
}
