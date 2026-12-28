import { useEffect, useMemo, useState } from "react";
import {
  Search,
  X,
  Boxes,
  Wallet,
  BarChart3,
  Layers,
  Package,
  Activity,
  RotateCcw,
} from "lucide-react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import { useQueryClient } from "@tanstack/react-query";
import {
  type RelayAccountInfo,
  type RelayGroup,
  type RelayGroupHealth,
  type RelayGroupModels,
  type RelayTarget,
  formatRelayQuota,
  relayApi,
} from "@/lib/api/relay";
import { Action, Field } from "../ui";
import type { ApplyReport } from "../state/useRelayApply";
import { accountKey } from "../state/useRelaySession";
import { relayErrorKey } from "../state/relayErrors";
import { CurrentModelCard } from "./CurrentModelCard";
import { CustomProviders } from "./CustomProviders";
import { ModelGroupCards, filterModels } from "./ModelGroupCards";
import { ModelTargetQuickBar } from "./ModelTargetQuickBar";
import { QuotaWindows } from "./QuotaWindows";
import {
  groupMatchesProgram,
  uniqueModelCount,
  type ModelProgram,
} from "./modelPresentation";
import { TOOL_VENDORS } from "../environment/toolIcons";

/** 目录分区顺序：relay 目标在前、deploy-only 殿后；不属于任何家族的分组进"其他"。 */
const PROGRAM_ORDER: ModelProgram[] = [
  "claude",
  "codex",
  "gemini",
  "grok",
  "devin",
];
export function ModelCenterPage({
  account,
  groups,
  models,
  loading,
  loadingError,
  fetching,
  busy,
  report,
  pending,
  notice,
  refresh,
  apply,
  details,
  onToggleApp,
  targets,
  viewAccount,
  viewWallet,
  filters,
  onFiltersChange,
}: {
  filters: { search: string; program?: ModelProgram | null };
  onFiltersChange: (filters: {
    search: string;
    program?: ModelProgram | null;
  }) => void;
  account: RelayAccountInfo;
  groups: RelayGroup[];
  models: RelayGroupModels[];
  loading: boolean;
  loadingError: boolean;
  fetching: boolean;
  busy: boolean;
  report: ApplyReport | null;
  pending: boolean;
  notice: string | null;
  refresh: () => void;
  apply: (group: string, model: string) => void;
  details: () => void;
  /** 切换某工具的应用目标开关（quick bar chip 即真开关） */
  onToggleApp: (app: RelayTarget) => void;
  targets: (app?: RelayTarget) => void;
  viewAccount: () => void;
  viewWallet: () => void;
}) {
  const { t } = useTranslation("relaydesk");
  const queryClient = useQueryClient();
  const [health, setHealth] = useState<Record<string, RelayGroupHealth>>({});
  // 每 60s 浅测全部分组线路（GET /v1/models ×key）：key 失效/不可达
  // 无需重启就浮出来——昨天反重力分组全灭、5 个 key 空目录全靠手动才发现。
  useEffect(() => {
    let cancelled = false;
    const run = () =>
      relayApi
        .checkGroupsHealth()
        .then((list) => {
          if (cancelled) return;
          // 后端已把 settings 表持久化的深测结果 merge 进浅测返回
          // （按 account_key 归属过滤）——前端不再做第二层合并，避免旧
          // 账号的 probes 污染同名分组。
          setHealth((prev) => {
            const next = Object.fromEntries(
              list.map((h) => [h.group, h]),
            ) as Record<string, RelayGroupHealth>;
            // checking 是纯前端态——深测进行中赶上轮询不能整表覆盖，
            // 否则按钮恢复可点导致同分组并发深测。
            for (const [g, old] of Object.entries(prev)) {
              if (old?.status === "checking" && next[g]) next[g] = old;
            }
            return next;
          });
        })
        .catch(() => {});
    run();
    const timer = setInterval(run, 60_000);
    return () => {
      cancelled = true;
      clearInterval(timer);
    };
  }, [account]);
  // 深测：逐模型 POST 真实请求（目录广告≠可用——上游目录会说谎）。
  // 无 key 分组用临时探测令牌，测完即焚，凭据管理不留痕。
  const [probingAll, setProbingAll] = useState<string | null>(null);
  const [restoringOfficial, setRestoringOfficial] = useState<string | null>(
    null,
  );
  const probeGroup = (group: string): Promise<void> => {
    setHealth((h) => ({ ...h, [group]: { group, status: "checking" } }));
    return relayApi
      .checkGroupHealth(group, true)
      .then((res) => setHealth((prev) => ({ ...prev, [group]: res })))
      .catch((err) =>
        // 命令级失败（会话过期/建探测令牌失败等）也是 unreachable，但绝不能
        // 吞掉后端错误串——没有 detail 的 tooltip 只剩一句正确的废话，
        // 用户无法分辨是网络问题还是账号问题。
        setHealth((prev) => ({
          ...prev,
          [group]: {
            group,
            status: "unreachable",
            detail: (() => {
              const raw =
                typeof err === "string"
                  ? err
                  : ((err as Error)?.message ?? String(err));
              // 命令错误多为 i18n 键（relay.session_expired 等）——翻成人话，
              // 否则 tooltip 里一串英文键名等于没说。
              return raw.startsWith("relay.") ? t(relayErrorKey(raw)) : raw;
            })(),
          },
        })),
      );
  };
  // 一键实测分区下全部分组——顺序执行避免打爆上游限流。
  const probeAll = async (key: string, sectionGroups: RelayGroupModels[]) => {
    if (probingAll) return;
    setProbingAll(key);
    try {
      for (const g of sectionGroups) await probeGroup(g.group);
    } finally {
      setProbingAll(null);
    }
  };
  const { search, program = null } = filters;
  const setSearch = (search: string) => onFiltersChange({ ...filters, search });
  const setProgram = (program: ModelProgram | null) =>
    onFiltersChange({ ...filters, program });
  const groupNames = [
    ...new Set([...groups.map((g) => g.name), ...models.map((g) => g.group)]),
  ].sort();
  const visibleModels = useMemo(
    () =>
      program ? models.filter((g) => groupMatchesProgram(g, program)) : models,
    [models, program],
  );
  // 程序化分区：cc-switch 的"按程序看供应商"心智——每个程序一节，未选程序
  // 时全部铺开；识别不了任何家族的分组归入"其他"，选中程序时只有该节。
  const sections = useMemo(() => {
    const order = program ? [program] : PROGRAM_ORDER;
    const out = order
      .map((p) => ({
        program: p as ModelProgram | null,
        groups: visibleModels.filter((g) => groupMatchesProgram(g, p)),
      }))
      .filter((s) => s.groups.length > 0);
    if (!program) {
      const rest = visibleModels.filter(
        (g) => !PROGRAM_ORDER.some((p) => groupMatchesProgram(g, p)),
      );
      if (rest.length > 0) out.push({ program: null, groups: rest });
    }
    return out;
  }, [visibleModels, program]);
  const query = search.trim().toLocaleLowerCase();
  const matchCount = useMemo(() => {
    if (!query) return uniqueModelCount(visibleModels);
    return visibleModels.reduce(
      (sum, g) =>
        sum +
        g.models.filter((m) =>
          [m.id, m.description ?? "", ...(m.tags ?? [])].some((v) =>
            v.toLocaleLowerCase().includes(query),
          ),
        ).length,
      0,
    );
  }, [visibleModels, query]);
  const metrics = [
    {
      key: "balance",
      value: formatRelayQuota(account.quota, account),
      Icon: Wallet,
    },
    {
      key: "used",
      value: formatRelayQuota(account.usedQuota, account),
      Icon: BarChart3,
    },
    {
      key: "availableModels",
      value: loading ? "—" : uniqueModelCount(models),
      Icon: Boxes,
    },
    { key: "groups", value: loading ? "—" : groupNames.length, Icon: Layers },
  ];
  return (
    <div className="rd-model-center">
      <section className="rd-metrics">
        {metrics.map(({ key, value, Icon }) => (
          <div
            className={`rd-metric ${key === "balance" ? "rd-balance" : ""}`}
            key={key}
          >
            <span>
              <Icon size={15} />
              {t(key)}
            </span>
            <strong>{value}</strong>
            {key === "balance" && (
              <div className="rd-metric-links">
                <button onClick={viewAccount}>{t("viewAccount")} ↗</button>
                <button onClick={viewWallet}>{t("topup")} ↗</button>
              </div>
            )}
          </div>
        ))}
      </section>
      <CurrentModelCard {...{ account, report, pending }} onDetails={details} />
      <ModelTargetQuickBar
        apps={account.applyApps}
        report={report}
        busy={busy}
        program={program}
        onToggleApp={onToggleApp}
        onConfigure={targets}
      />
      <QuotaWindows />
      {notice && (
        <div className="rd-alert warning" role="alert">
          <span>{t(notice)}</span>
          <Action onClick={() => targets()}>{t("manageTargets")}</Action>
        </div>
      )}
      <section className="rd-catalog">
        <div className="rd-catalog-heading">
          <h2>
            {t("allModels")}
            <span>{t("resultCount", { count: matchCount })}</span>
          </h2>
          {fetching && !loading && (
            <small className="rd-muted" role="status">
              {t("refreshing")}
            </small>
          )}
        </div>
        <div className="rd-model-toolbar">
          <div className="rd-search">
            <Search size={17} />
            <Field
              type="search"
              aria-label={t("search")}
              placeholder={t("search")}
              value={search}
              onChange={(e) => setSearch(e.target.value)}
            />
            {search && (
              <button
                aria-label={t("clearSearch")}
                onClick={() => setSearch("")}
              >
                <X size={14} />
              </button>
            )}
          </div>
          {/* 程序筛选从 quick bar 搬到工具栏：chip 专职做应用目标开关，
              筛选交给常规 select，各控件各司其职 */}
          <select
            className="rd-select rd-program-filter"
            aria-label={t("programFilter")}
            title={t("programFilter")}
            value={program ?? "all"}
            onChange={(event) =>
              setProgram(
                event.target.value === "all"
                  ? null
                  : (event.target.value as ModelProgram),
              )
            }
          >
            <option value="all">{t("allPrograms")}</option>
            {PROGRAM_ORDER.map((p) => (
              <option key={p} value={p}>
                {TOOL_VENDORS[p]?.name ?? p}
              </option>
            ))}
          </select>
        </div>
        {loadingError && models.length > 0 && (
          <div role="alert" className="rd-alert warning">
            {t("staleModels")}
            <Action onClick={refresh} disabled={busy}>
              {t("retry")}
            </Action>
          </div>
        )}
        {loading ? (
          <div
            className="rd-list-skeleton"
            aria-label={t("loadingModels")}
            role="status"
          >
            {Array.from({ length: 7 }, (_, i) => (
              <div key={i}>
                <i />
                <span />
                <b />
              </div>
            ))}
          </div>
        ) : loadingError && !models.length ? (
          <div className="rd-empty" role="alert">
            <Boxes size={30} />
            <h3>{t("modelsFailed")}</h3>
            <Action onClick={refresh} disabled={busy}>
              {t("retry")}
            </Action>
          </div>
        ) : !models.length ? (
          <div className="rd-empty">
            <Boxes size={30} />
            <h3>{t("emptyModels")}</h3>
            <p>{t("emptyModelsHint")}</p>
            <Action disabled={busy} onClick={refresh}>
              {t("refresh")}
            </Action>
          </div>
        ) : matchCount ? (
          sections.map(({ program: p, groups: sectionGroups }) => {
            // 计数与渲染行同谓词：上游清空模型的分组在行渲染时会被丢弃，
            // 头部计数必须一致，否则"N 个分组"与实际行数不符
            const visibleGroups = sectionGroups.filter(
              (g) => filterModels(g.models, query).length > 0,
            );
            const vendor = p ? TOOL_VENDORS[p] : undefined;
            const ProgramIcon = vendor?.Icon ?? Package;
            const programName = vendor?.name ?? t("otherPrograms");
            return (
              <section
                key={p ?? "other"}
                className="rd-program-section"
                aria-label={programName}
              >
                <header className="rd-program-section__head">
                  <span className="rd-program-section__title">
                    <ProgramIcon size={16} />
                    {programName}
                  </span>
                  <span className="rd-program-section__count">
                    {t("programGroupCount", { count: visibleGroups.length })}
                  </span>
                  {p && p !== "devin" && (
                    <button
                      type="button"
                      className="rd-probe-all"
                      disabled={restoringOfficial != null || busy}
                      title={t("restoreOfficialHint")}
                      onClick={() => {
                        if (!p) return;
                        setRestoringOfficial(p);
                        void relayApi
                          .restoreOfficial(p)
                          .then((nextAccount) => {
                            queryClient.setQueryData(accountKey, nextAccount);
                            toast.success(t("restoreOfficialDone"));
                            refresh();
                          })
                          .catch(() => {
                            toast.error(t("restoreOfficialFailed"));
                            refresh();
                          })
                          .finally(() => setRestoringOfficial(null));
                      }}
                    >
                      <RotateCcw
                        size={13}
                        aria-hidden
                        className={restoringOfficial === p ? "is-spin" : ""}
                      />
                      {restoringOfficial === p
                        ? t("restoringOfficial")
                        : t("restoreOfficial")}
                    </button>
                  )}
                  <button
                    type="button"
                    className="rd-probe-all"
                    disabled={probingAll != null}
                    onClick={() => void probeAll(p ?? "other", visibleGroups)}
                  >
                    <Activity
                      size={13}
                      aria-hidden
                      className={probingAll === (p ?? "other") ? "is-spin" : ""}
                    />
                    {probingAll === (p ?? "other")
                      ? t("probing")
                      : t("probeAll")}
                  </button>
                </header>
                {p && <CustomProviders program={p} compact />}
                <ModelGroupCards
                  groups={visibleGroups}
                  search={search}
                  current={p ? account.appliedModels?.[p] : account.lastApplied}
                  {...{ busy, report, apply, health, onProbe: probeGroup }}
                />
              </section>
            );
          })
        ) : (
          <div className="rd-empty">
            <Search size={30} />
            <h3>{t("noResults")}</h3>
            <Action onClick={() => setSearch("")}>{t("clearSearch")}</Action>
          </div>
        )}
      </section>
    </div>
  );
}
