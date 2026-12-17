import { useCallback, useEffect, useRef, useState } from "react";
import { useNavigate, useParams } from "react-router-dom";
import { useTranslation } from "react-i18next";
import { ArrowLeft, ChevronDown, TerminalSquare } from "lucide-react";
import { useStore } from "@/lib/store";
import { detailStore, loadDetail, loadEarlierMessages, pollJob, resetDetail, setActiveJob } from "@/lib/data";
import { transport, asApiError } from "@/lib/api";
import type { JobStatus } from "@/lib/api/types";
import { authStore, hasCapability } from "@/lib/auth";
import { StatusBadge } from "@/components/StatusBadge";
import { reasonText } from "@/lib/reasonText";
import { formatTokens } from "@/lib/format";
import { MessageItems } from "@/components/MessageList";
import { Sheet } from "@/components/Sheet";
import { FollowupSheet } from "@/components/FollowupSheet";
import { OverrideSheet } from "@/components/OverrideSheet";
import { OfflineBanner } from "@/components/Banners";
import { connectionStore } from "@/lib/connection";

const AGENT_LABEL: Record<string, string> = { claude: "Claude", codex: "Codex", gemini: "Gemini" };

function JobRow({ job }: { job: JobStatus }) {
  const { t } = useTranslation();
  if (job.state === "succeeded" || job.state === "failed") {
    // terminal states linger briefly as a caption, then the message stream itself
    // is the record — the parent clears it.
    return (
      <div
        className="px-4 py-2 text-[13px] flex items-center gap-2"
        style={{ color: job.state === "failed" ? "var(--rd-danger)" : "var(--rd-success)" }}
      >
        {job.state === "failed" ? t("detail.jobFailed") : t("detail.jobSucceeded")}
        {job.error?.message ? <span className="text-rd-muted truncate">· {job.error.message}</span> : null}
      </div>
    );
  }
  return (
    <div className="px-4 py-2 text-[13px] flex items-center gap-2" style={{ color: "var(--rd-teal)" }}>
      <span className="rdm-spinner" style={{ width: 13, height: 13 }} />
      {job.state === "queued" ? t("detail.jobQueued") : t("detail.jobRunning")}
    </div>
  );
}

export default function SessionDetailPage() {
  const { sid = "" } = useParams();
  const navigate = useNavigate();
  const { t } = useTranslation();
  const detail = useStore(detailStore);
  const auth = useStore(authStore);
  const conn = useStore(connectionStore);

  const [followupOpen, setFollowupOpen] = useState(false);
  const [overrideOpen, setOverrideOpen] = useState(false);
  const [resumeOpen, setResumeOpen] = useState(false);
  const [resumeBusy, setResumeBusy] = useState(false);
  const [resumeDone, setResumeDone] = useState(false);
  const [resumeError, setResumeError] = useState<string | null>(null);
  const [draft, setDraft] = useState("");
  const [showNewPill, setShowNewPill] = useState(false);

  const scrollRef = useRef<HTMLDivElement>(null);
  const stickToBottom = useRef(true);
  const prevMsgCount = useRef(0);

  useEffect(() => {
    void loadDetail(sid);
    return () => resetDetail();
  }, [sid]);

  // poll active job as a backstop to SSE (cheap, and corrects missed events)
  useEffect(() => {
    const job = detail.activeJob;
    if (!job || (job.state !== "queued" && job.state !== "running")) return;
    const timer = setInterval(() => void pollJob(job.jobId), 5000);
    return () => clearInterval(timer);
  }, [detail.activeJob]);

  // clear terminal jobs after a few seconds — output lives in the message stream
  useEffect(() => {
    const job = detail.activeJob;
    if (!job || (job.state !== "succeeded" && job.state !== "failed")) return;
    const timer = setTimeout(() => setActiveJob(null), 6000);
    return () => clearTimeout(timer);
  }, [detail.activeJob]);

  // scroll management: stick to bottom only if the user was already there
  useEffect(() => {
    const el = scrollRef.current;
    if (!el) return;
    const count = detail.messages.length;
    const grew = count > prevMsgCount.current;
    prevMsgCount.current = count;
    if (!grew) return;
    if (stickToBottom.current) {
      el.scrollTop = el.scrollHeight;
    } else {
      setShowNewPill(true);
    }
  }, [detail.messages.length]);

  // initial jump to bottom once messages first load
  useEffect(() => {
    const el = scrollRef.current;
    if (el && !detail.loadingMessages && detail.messages.length > 0) {
      el.scrollTop = el.scrollHeight;
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [detail.loadingMessages]);

  const onScroll = () => {
    const el = scrollRef.current;
    if (!el) return;
    const nearBottom = el.scrollHeight - el.scrollTop - el.clientHeight < 90;
    stickToBottom.current = nearBottom;
    if (nearBottom) setShowNewPill(false);
  };

  const scrollToBottom = () => {
    const el = scrollRef.current;
    if (el) {
      el.scrollTo({ top: el.scrollHeight, behavior: "smooth" });
      setShowNewPill(false);
      stickToBottom.current = true;
    }
  };

  const loadEarlierWithAnchor = async () => {
    const el = scrollRef.current;
    const prevHeight = el?.scrollHeight ?? 0;
    const prevTop = el?.scrollTop ?? 0;
    await loadEarlierMessages();
    requestAnimationFrame(() => {
      const node = scrollRef.current;
      if (node) node.scrollTop = node.scrollHeight - prevHeight + prevTop;
    });
  };

  const resume = async () => {
    if (resumeBusy) return;
    setResumeBusy(true);
    setResumeError(null);
    try {
      await transport.resumeOnHost(sid, crypto.randomUUID());
      setResumeDone(true);
      setTimeout(() => {
        setResumeOpen(false);
        setResumeDone(false);
      }, 1400);
    } catch (err) {
      const apiErr = asApiError(err);
      setResumeError(apiErr.isRateLimited ? t("error.rateLimited") : t("common.unknownError"));
    } finally {
      setResumeBusy(false);
    }
  };

  const summary = detail.summary;
  const offline = conn.phase === "offline";
  const capFollowup = hasCapability(auth.me, "followup");
  const capOverride = hasCapability(auth.me, "modelOverride");

  // server-decided availability is the ONLY source of truth for whether an
  // action can run (contract); capabilities only control visibility of entries.
  const followupEnabled = !offline && (summary?.actions.followup.enabled ?? false);
  const followupReason =
    offline || !summary || summary.actions.followup.enabled ? null : summary.actions.followup.reason;
  const resumeEnabled = !offline && (summary?.actions.resumeOnHost.enabled ?? false);

  return (
    <div className="flex flex-col flex-1 h-dvh">
      <header className="safe-top flex-none z-20" style={{ background: "var(--rd-bg)" }}>
        <div className="flex items-center gap-1 px-2 pt-1 pb-1.5">
          <button
            className="w-11 h-11 flex items-center justify-center active:opacity-70"
            onClick={() => navigate(-1)}
            aria-label={t("common.back")}
          >
            <ArrowLeft size={20} />
          </button>
          <div className="min-w-0 flex-1">
            <div className="font-medium text-[15px] truncate">{summary?.title ?? "…"}</div>
          </div>
          {summary && (
            <span className="text-xs font-medium flex-none px-2" style={{ color: "var(--rd-teal)" }}>
              {AGENT_LABEL[summary.agent] ?? summary.agent}
            </span>
          )}
        </div>
        <OfflineBanner />
      </header>

      {/* status card */}
      {summary && (
        <div className="px-4 flex-none">
          <div className="rdm-card p-3.5">
            <div className="flex items-center justify-between gap-3">
              <StatusBadge status={summary.status} />
              {summary.usage && <span className="text-xs text-rd-muted">{t("detail.tokens", { count: formatTokens(summary.usage.totalTokens) })}</span>}
            </div>
            <p className="text-[13px] text-rd-muted mt-1.5 leading-relaxed">{reasonText(summary.status)}</p>
            {summary.model && (
              <button
                className="mt-2 w-full flex items-center justify-between gap-2 rounded-control px-3 py-2.5 active:opacity-75"
                style={{ background: "var(--rd-raised)" }}
                onClick={() => capOverride && summary.actions.modelOverride.enabled && setOverrideOpen(true)}
                disabled={!capOverride || !summary.actions.modelOverride.enabled || offline}
              >
                <span className="font-mono text-[13px] truncate">
                  {summary.model.effective}
                  {summary.model.effort ? ` · ${summary.model.effort}` : ""}
                  {summary.route ? ` · ${summary.route.name}` : ""}
                </span>
                {capOverride && summary.actions.modelOverride.enabled && !offline && (
                  <ChevronDown size={15} className="flex-none text-rd-muted" />
                )}
              </button>
            )}
          </div>
        </div>
      )}

      {/* message flow */}
      <div ref={scrollRef} className="flex-1 overflow-y-auto px-4 py-4" onScroll={onScroll}>
        {detail.loadingMessages && (
          <div className="flex flex-col gap-3">
            <div className="rdm-skeleton" style={{ height: 64, width: "80%" }} />
            <div className="rdm-skeleton ml-auto" style={{ height: 48, width: "65%" }} />
            <div className="rdm-skeleton" style={{ height: 72, width: "75%" }} />
          </div>
        )}

        {!detail.loadingMessages && detail.error && (
          <div className="text-center py-8">
            <p className="text-sm text-rd-muted mb-3">
              {detail.error.isAuth ? t("error.unauthorized") : t("common.unknownError")}
            </p>
            <button className="rdm-btn rdm-btn-secondary" onClick={() => void loadDetail(sid)}>
              {t("common.retry")}
            </button>
          </div>
        )}

        {!detail.loadingMessages && !detail.error && (
          <>
            {detail.hasMore && (
              <button
                className="w-full text-center text-[13px] py-2 mb-3 active:opacity-70"
                style={{ color: "var(--rd-teal)" }}
                onClick={() => void loadEarlierWithAnchor()}
                disabled={detail.loadingEarlier}
              >
                {detail.loadingEarlier ? t("common.loading") : t("detail.loadEarlier")}
              </button>
            )}
            {!detail.hasMore && detail.messages.length > 3 && (
              <p className="text-center text-xs text-rd-faint pb-3">{t("detail.messagesEnd")}</p>
            )}
            <MessageItems messages={detail.messages} />
          </>
        )}
      </div>

      {/* new messages pill */}
      {showNewPill && (
        <button
          className="fixed left-1/2 -translate-x-1/2 z-30 rdm-badge rdm-badge-teal shadow-md py-2 px-4"
          style={{ bottom: 110 }}
          onClick={scrollToBottom}
        >
          {t("detail.newMessages")}
        </button>
      )}

      {/* bottom action area */}
      {summary && (
        <div className="flex-none border-t safe-bottom-bar" style={{ borderColor: "var(--rd-line)", background: "var(--rd-bg)" }}>
          {detail.activeJob && <JobRow job={detail.activeJob} />}
          <div className="flex gap-2.5 px-4 pt-2">
            {capFollowup && (
              <button
                className="rdm-btn rdm-btn-primary flex-1"
                disabled={!followupEnabled}
                onClick={() => setFollowupOpen(true)}
              >
                {t("action.followup")}
              </button>
            )}
            <button
              className="rdm-btn rdm-btn-secondary flex-1"
              disabled={!resumeEnabled}
              onClick={() => setResumeOpen(true)}
            >
              <TerminalSquare size={16} />
              {t("action.resumeOnHost")}
            </button>
          </div>
          {(followupReason || (!summary.actions.resumeOnHost.enabled && summary.actions.resumeOnHost.reason)) && !offline && (
            <p className="px-4 pt-1.5 text-xs text-rd-muted">
              {followupReason
                ? t(`action.whyDisabled.${followupReason}`, { defaultValue: t("action.whyDisabled.unknown") })
                : t(`action.whyDisabled.${summary.actions.resumeOnHost.reason ?? "unknown"}`, {
                    defaultValue: t("action.whyDisabled.unknown"),
                  })}
            </p>
          )}
        </div>
      )}

      {/* sheets */}
      {summary && (
        <>
          <FollowupSheet
            open={followupOpen}
            session={summary}
            draft={draft}
            onDraftChange={setDraft}
            onClose={() => setFollowupOpen(false)}
            onSent={(jobId) => {
              setActiveJob({ jobId, sid, state: "queued" });
              void pollJob(jobId);
            }}
            onOpenOverride={() => setOverrideOpen(true)}
          />
          <OverrideSheet
            open={overrideOpen}
            sid={sid}
            onClose={() => setOverrideOpen(false)}
            onApplied={() => void loadDetail(sid)}
          />
        </>
      )}

      <Sheet open={resumeOpen} onClose={() => setResumeOpen(false)} label={t("action.resumeConfirmTitle")}>
        <h2 className="text-base font-semibold mb-2">{t("action.resumeConfirmTitle")}</h2>
        <p className="text-sm text-rd-muted leading-relaxed">
          {t("action.resumeConfirmBody", { host: conn.hostName ?? "Mac" })}
        </p>
        {resumeError && (
          <p className="text-sm mt-2" style={{ color: "var(--rd-danger)" }}>
            {resumeError}
          </p>
        )}
        <div className="flex gap-2.5 mt-4 pb-2">
          {resumeDone ? (
            <div className="flex-1 flex items-center justify-center gap-2 py-2.5 font-medium" style={{ color: "var(--rd-success)" }}>
              {t("action.resumeDone")}
            </div>
          ) : (
            <>
              <button className="rdm-btn rdm-btn-primary flex-1" disabled={resumeBusy} onClick={() => void resume()}>
                {resumeBusy ? <span className="rdm-spinner" /> : t("common.confirm")}
              </button>
              <button className="rdm-btn rdm-btn-secondary" onClick={() => setResumeOpen(false)}>
                {t("common.cancel")}
              </button>
            </>
          )}
        </div>
      </Sheet>
    </div>
  );
}
