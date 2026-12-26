import { useEffect, useRef, useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import {
  ArrowUpRight,
  Check,
  FolderSearch,
  Bot,
  Code,
  Sparkles,
  Zap,
  Info,
  Undo2,
} from "lucide-react";
import { toast } from "sonner";
import { Switch } from "@/components/ui/switch";
import { settingsApi } from "@/lib/api/settings";
import {
  type RelayApplyApps,
  type RelayGroup,
  type RelayGroupTarget,
  type RelayTarget,
} from "@/lib/api/relay";
import {
  type ApplyReport,
  deployOnlyIds,
  targetIds,
  targetLabels,
  toAppId,
} from "../state/useRelayApply";
import { TOOL_VENDORS } from "../environment/toolIcons";
import { GroupRouting } from "./GroupRouting";
import {
  readClaudeWriteSurface,
  rememberClaudeWriteSurface,
  type ClaudeWriteSurface,
} from "../models/surfacePolicy";

const targetIcons: Record<RelayTarget, typeof Bot> = {
  claude: Bot,
  codex: Code,
  gemini: Sparkles,
  grok: Zap,
};

function TargetCard({
  app,
  apps,
  busy,
  report,
  change,
  focused,
}: {
  app: RelayTarget;
  apps: RelayApplyApps;
  busy: boolean;
  report: ApplyReport | null;
  change: (apps: RelayApplyApps) => void;
  focused?: boolean;
}) {
  const { t } = useTranslation("relaydesk");
  const queryClient = useQueryClient();
  const path = useQuery({
    queryKey: ["relaydesk", "targetPath", app],
    queryFn: () => settingsApi.getConfigDirInfo(toAppId(app)),
    staleTime: Infinity,
    retry: false,
  });
  const refreshPath = () =>
    queryClient.invalidateQueries({
      queryKey: ["relaydesk", "targetPath", app],
    });
  const browsePath = async () => {
    try {
      const picked = await settingsApi.selectConfigDirectory(path.data?.path);
      if (!picked) return;
      await settingsApi.setTargetConfigDir(toAppId(app), picked);
      await refreshPath();
      toast.success(t("pathUpdated"));
    } catch {
      toast.error(t("pathUpdateFailed"));
    }
  };
  const resetPath = async () => {
    try {
      await settingsApi.setTargetConfigDir(toAppId(app), undefined);
      await refreshPath();
      toast.success(t("pathUpdated"));
    } catch {
      toast.error(t("pathUpdateFailed"));
    }
  };
  const result = report?.results.find((r) => r.app === app);
  const [claudeSurface, setClaudeSurface] = useState<ClaudeWriteSurface>(
    readClaudeWriteSurface,
  );
  const Icon = targetIcons[app];
  const cardRef = useRef<HTMLElement>(null);
  // 只在聚焦状态变更时滚动一次；ref 回调写法会让任意重渲染都把用户拽回来。
  useEffect(() => {
    if (focused) cardRef.current?.scrollIntoView({ block: "center" });
  }, [focused]);
  return (
    <section
      id={`rd-target-${app}`}
      ref={cardRef}
      className={`rd-target-card ${apps[app] ? "is-enabled" : ""} ${focused ? "is-focus" : ""}`}
    >
      <div className="rd-target-card-top">
        <span className={`rd-tool-icon ${app}`}>
          <Icon size={23} aria-hidden="true" />
        </span>
        <div>
          <h2>{targetLabels[app]}</h2>
          <span className="rd-muted">
            {t(apps[app] ? "enabled" : "disabled")}
          </span>
        </div>
        <label className="rd-target-toggle">
          <span>{t("syncToTool")}</span>
          <Switch
            aria-label={`${targetLabels[app]} · ${t("syncToTool")}`}
            checked={apps[app]}
            disabled={busy}
            onCheckedChange={(checked) => change({ ...apps, [app]: checked })}
          />
        </label>
      </div>
      {app === "claude" && (
        <div className="rd-target-write-surface">
          <span>{t("writeSurface")}</span>
          <select
            className="rd-select"
            aria-label={t("writeSurface")}
            value={claudeSurface}
            disabled={busy}
            onChange={(event) => {
              const value = event.target.value as ClaudeWriteSurface;
              setClaudeSurface(value);
              rememberClaudeWriteSurface(value);
            }}
          >
            <option value="both">{t("writeSurfaceBoth")}</option>
            <option value="cli">{t("writeSurfaceCli")}</option>
            <option value="desktop">{t("writeSurfaceDesktop")}</option>
          </select>
        </div>
      )}
      <div className="rd-target-path">
        <span>{t("configPath")}</span>
        {path.data && (
          <span className="rd-path-source" data-source={path.data.source}>
            {t(path.data.source === "custom" ? "pathCustom" : "pathAuto")}
          </span>
        )}
        <code title={path.data?.path}>
          {path.data?.path ?? (path.isPending ? "…" : t("pathUnavailable"))}
        </code>
        <button
          type="button"
          className="rd-path-action"
          title={t("browsePath")}
          aria-label={t("browsePath")}
          onClick={browsePath}
        >
          <FolderSearch size={14} />
        </button>
        <button
          type="button"
          className="rd-path-action"
          title={t("resetPath")}
          aria-label={t("resetPath")}
          onClick={resetPath}
        >
          <Undo2 size={14} />
        </button>
      </div>
      <div className="rd-target-card-bottom">
        <span className={result?.ok ? "rd-success-text" : "rd-muted"}>
          {result ? (
            <>
              {result.ok && <Check size={14} />}
              {t("recentSync")} · {t(result.ok ? "synced" : "syncFailed")}
            </>
          ) : (
            t("statusPending")
          )}
        </span>
        {result?.ok && (
          <span className="rd-mono rd-last-target-model" title={report?.model}>
            {report?.model}
          </span>
        )}
      </div>
    </section>
  );
}
export function TargetsPage({
  apps,
  groups,
  groupTargets,
  groupsLoading,
  groupsError,
  refreshGroups,
  busy,
  routingBusy,
  report,
  change,
  changeGroupTarget,
  focusTarget,
  openDeployment,
}: {
  focusTarget?: RelayTarget | null;
  apps: RelayApplyApps;
  groups: RelayGroup[];
  groupTargets: Record<string, RelayGroupTarget>;
  groupsLoading: boolean;
  groupsError: boolean;
  refreshGroups: () => void;
  busy: boolean;
  routingBusy?: boolean;
  report: ApplyReport | null;
  change: (apps: RelayApplyApps) => void;
  changeGroupTarget: (
    group: string,
    target: RelayGroupTarget | null,
  ) => Promise<boolean>;
  /** 仅部署工具卡片点击"前往部署"时跳环境部署页 */
  openDeployment?: () => void;
}) {
  const { t } = useTranslation("relaydesk");
  return (
    <div className="rd-targets-page">
      <div className="rd-page-kicker">
        <span className="rd-status idle">
          <i className="rd-dot" />
          {t("targetsCount", {
            count: targetIds.filter((id) => apps[id]).length,
          })}
        </span>
        <ArrowUpRight size={18} />
      </div>
      {targetIds.map((app) => (
        <TargetCard
          key={app}
          {...{ app, apps, busy, report, change }}
          focused={focusTarget === app}
        />
      ))}
      {/* 仅部署工具（Devin 走自有账号体系，不接中转站写入）：
          卡片常驻展示，让 SWE 系列模型/分组的归属可被识别 */}
      {deployOnlyIds.map((id) => {
        const vendor = TOOL_VENDORS[id];
        const VendorIcon = vendor?.Icon;
        return (
          <section
            key={id}
            id={`rd-target-${id}`}
            className="rd-target-card rd-target-card--deploy"
          >
            <div className="rd-target-card-top">
              <span className="rd-tool-icon rd-tool-icon--deploy">
                {VendorIcon ? <VendorIcon size={23} /> : <Bot size={23} />}
              </span>
              <div>
                <h2>{vendor?.name ?? id}</h2>
                <span className="rd-muted">{t("targetDeployOnly")}</span>
              </div>
            </div>
            <div className="rd-target-card-bottom">
              <span className="rd-muted">{t("targetDeployHint")}</span>
              <button
                type="button"
                className="rd-path-action rd-deploy-action"
                onClick={() => openDeployment?.()}
              >
                {t("targetDeployAction")}
              </button>
            </div>
          </section>
        );
      })}
      <GroupRouting
        {...{ apps, groups, groupTargets, changeGroupTarget }}
        busy={routingBusy ?? busy}
        loading={groupsLoading}
        loadingError={groupsError}
        refresh={refreshGroups}
      />
      <p className="rd-info-note">
        <Info size={17} />
        {t("targetNotice")}
      </p>
    </div>
  );
}
