import { useCallback, useEffect, useState } from "react";
import { RefreshCw, Settings2 } from "lucide-react";
import { useTranslation } from "react-i18next";

import {
  relayApi,
  type QuotaTier,
  type SubscriptionAccount,
  type SubscriptionQuota,
} from "@/lib/api/relay";
import { SubscriptionAccountsDialog } from "./SubscriptionAccountsDialog";
import "./quota.css";

const QUOTA_TOOLS = ["claude", "codex", "gemini", "grok"] as const;
const WARN_AT = 70;
const CRIT_AT = 90;
const SOON_MS = 15 * 60 * 1000;

const TOOL_LABELS: Record<string, string> = {
  claude: "Claude",
  codex: "Codex",
  gemini: "Gemini",
  grok: "Grok",
};

const TIER_LABELS: Record<string, string> = {
  five_hour: "5h",
  seven_day: "7d",
  seven_day_fable: "7d Fable",
  seven_day_opus: "7d Opus",
  seven_day_sonnet: "7d Sonnet",
};

function tierLabel(name: string): string {
  return TIER_LABELS[name] ?? name.replace(/_/g, " ");
}

function fmtReset(resetsAt: string | undefined): string | null {
  if (!resetsAt) return null;
  const mins = Math.round((Date.parse(resetsAt) - Date.now()) / 60000);
  if (!Number.isFinite(mins) || mins < 0) return null;
  if (mins < 60) return `${mins}m`;
  const hours = Math.floor(mins / 60);
  if (hours < 24) return `${hours}h`;
  return `${Math.floor(hours / 24)}d`;
}

function soonReset(resetsAt: string | undefined): boolean {
  if (!resetsAt) return false;
  const ms = Date.parse(resetsAt) - Date.now();
  return Number.isFinite(ms) && ms >= 0 && ms <= SOON_MS;
}

function level(pct: number): "ok" | "warn" | "crit" {
  return pct >= CRIT_AT ? "crit" : pct >= WARN_AT ? "warn" : "ok";
}

function TierChip({ tier }: { tier: QuotaTier }) {
  const { t } = useTranslation("relaydesk");
  const pct = Math.max(0, Math.min(100, Math.round(tier.utilization)));
  const lv = level(pct);
  const reset = fmtReset(tier.resetsAt);
  const soon = soonReset(tier.resetsAt);
  return (
    <span
      className={`rd-quota-tier is-${lv}`}
      title={`${tierLabel(tier.name)}: ${pct}%${tier.resetsAt ? ` · ${t("quotaResetAt", { time: new Date(tier.resetsAt).toLocaleString() })}` : ""}`}
    >
      <i className="rd-quota-dot" />
      <span className="rd-quota-tier-name">{tierLabel(tier.name)}</span>
      <span className="rd-quota-bar">
        <i style={{ width: `${pct}%` }} />
      </span>
      <b>{pct}%</b>
      {soon ? (
        <em className="rd-quota-soon">{t("quotaResetSoon")}</em>
      ) : reset ? (
        <small>↻{reset}</small>
      ) : null}
    </span>
  );
}

interface AccountGroup {
  id: string;
  label: string;
  tool: string;
  quota: SubscriptionQuota | null;
}

/** 订阅配额窗口条：余量低 / 快重置时给出颜色提醒；登记的订阅账号按账号分行。 */
export function QuotaWindows() {
  const { t } = useTranslation("relaydesk");
  const [quotas, setQuotas] = useState<SubscriptionQuota[]>([]);
  const [accounts, setAccounts] = useState<AccountGroup[]>([]);
  const [loading, setLoading] = useState(false);
  const [manageOpen, setManageOpen] = useState(false);

  const refresh = useCallback(async () => {
    setLoading(true);
    try {
      const accts = await relayApi
        .listSubscriptionAccounts()
        .catch(() => [] as SubscriptionAccount[]);
      const enabled = accts.filter((a) => a.enabled);
      const [quotaResults, acctResults] = await Promise.all([
        Promise.allSettled(
          QUOTA_TOOLS.map((tool) => relayApi.getSubscriptionQuota(tool)),
        ),
        Promise.allSettled(enabled.map((a) => relayApi.getAccountQuota(a.id))),
      ]);
      setQuotas(
        quotaResults
          .filter(
            (r): r is PromiseFulfilledResult<SubscriptionQuota> =>
              r.status === "fulfilled",
          )
          .map((r) => r.value),
      );
      setAccounts(
        enabled.map((a, i) => ({
          id: a.id,
          label: a.label,
          tool: a.tool,
          quota:
            acctResults[i].status === "fulfilled"
              ? (acctResults[i] as PromiseFulfilledResult<SubscriptionQuota>)
                  .value
              : null,
        })),
      );
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  const tools = quotas.filter((q) => q.success && q.tiers.length > 0);
  const hasData = tools.length > 0 || accounts.length > 0;

  const worst = Math.max(
    0,
    ...tools.flatMap((q) => q.tiers.map((tier) => tier.utilization)),
    ...accounts.flatMap(
      (a) => a.quota?.tiers.map((tier) => tier.utilization) ?? [],
    ),
  );
  const stripLevel = level(worst);

  return (
    <>
      <section
        className={`rd-quota-strip is-${stripLevel}${hasData ? "" : " is-empty"}`}
        aria-label={t("quotaWindows")}
      >
        {tools.map((q) => (
          <div className="rd-quota-tool" key={q.tool}>
            <span className="rd-quota-tool-name">
              {TOOL_LABELS[q.tool] ?? q.tool}
            </span>
            {q.tiers.map((tier) => (
              <TierChip key={`${q.tool}:${tier.name}`} tier={tier} />
            ))}
          </div>
        ))}
        {accounts.map((a) => (
          <div className="rd-quota-tool" key={a.id}>
            <span className="rd-quota-tool-name rd-quota-acct">
              {a.label}
              <small>{TOOL_LABELS[a.tool] ?? a.tool}</small>
            </span>
            {a.quota && a.quota.success && a.quota.tiers.length > 0 ? (
              a.quota.tiers.map((tier) => (
                <TierChip key={`${a.id}:${tier.name}`} tier={tier} />
              ))
            ) : (
              <span className="rd-quota-tier is-warn">
                <i className="rd-quota-dot" />
                {t("quotaUnavailable")}
              </span>
            )}
          </div>
        ))}
        {stripLevel === "crit" && (
          <span className="rd-quota-alert">{t("quotaNearlyExhausted")}</span>
        )}
        <span className="rd-quota-ctl">
          <button
            type="button"
            className="rd-quota-refresh"
            onClick={() => setManageOpen(true)}
            aria-label={t("subscriptionAccounts")}
            title={t("subscriptionAccounts")}
          >
            <Settings2 size={12} />
          </button>
          <button
            type="button"
            className="rd-quota-refresh"
            onClick={() => void refresh()}
            disabled={loading}
            aria-label={t("refresh")}
            title={t("refresh")}
          >
            <RefreshCw size={12} className={loading ? "rd-spin" : undefined} />
          </button>
        </span>
      </section>
      <SubscriptionAccountsDialog
        open={manageOpen}
        onOpenChange={setManageOpen}
        onChanged={() => void refresh()}
      />
    </>
  );
}
