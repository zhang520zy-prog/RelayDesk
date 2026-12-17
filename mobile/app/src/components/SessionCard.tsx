import { useTranslation } from "react-i18next";
import { Link } from "react-router-dom";
import type { SessionSummary } from "@/lib/api/types";
import { StatusBadge } from "./StatusBadge";
import { formatProjectDir, formatRelativeTime, formatTokens } from "@/lib/format";
import { useNow } from "@/lib/useNow";

const AGENT_LABEL: Record<string, string> = {
  claude: "Claude",
  codex: "Codex",
  gemini: "Gemini",
};

export function SessionCard({ session, attention }: { session: SessionSummary; attention?: boolean }) {
  const { t } = useTranslation();
  const now = useNow();

  return (
    <Link
      to={`/s/${encodeURIComponent(session.sid)}`}
      className="rdm-card rdm-row block p-3.5 active:opacity-80 transition-opacity"
      aria-label={t("a11y.sessionCard", { title: session.title, state: t(`state.${session.status.state}`) })}
    >
      <div className="flex items-start justify-between gap-3">
        <div className="min-w-0 flex-1">
          <div className="flex items-center gap-2">
            <span className="font-medium text-[15px] truncate">{session.title}</span>
            {session.model?.overridden && (
              <span className="rdm-badge rdm-badge-teal flex-none">{t("list.overridden")}</span>
            )}
          </div>
          <div className="text-xs text-rd-muted mt-1 flex items-center gap-1.5 flex-wrap">
            <span className="font-medium" style={{ color: "var(--rd-teal)" }}>
              {AGENT_LABEL[session.agent] ?? session.agent}
            </span>
            <span aria-hidden>·</span>
            <span className="truncate">{formatProjectDir(session.projectDir)}</span>
            <span aria-hidden>·</span>
            <span className="flex-none">{formatRelativeTime(session.lastActiveAt, now)}</span>
          </div>
        </div>
        <StatusBadge status={session.status} />
      </div>

      {(session.model || session.route || attention || !session.proxyLinked) && (
        <div className="flex items-center gap-1.5 mt-2 flex-wrap">
          {!session.proxyLinked && <span className="rdm-badge rdm-badge-muted">{t("list.noProxyData")}</span>}
          {session.model && (
            <span className="rdm-badge rdm-badge-muted font-mono" style={{ fontSize: 11 }}>
              {session.model.effective}
              {session.model.effort ? ` · ${session.model.effort}` : ""}
            </span>
          )}
          {session.route && <span className="rdm-badge rdm-badge-muted">{session.route.name}</span>}
          {session.usage && (
            <span className="text-[11px] text-rd-faint ml-auto">{formatTokens(session.usage.totalTokens)}</span>
          )}
        </div>
      )}
    </Link>
  );
}
