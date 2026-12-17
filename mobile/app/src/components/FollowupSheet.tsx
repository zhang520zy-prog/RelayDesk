import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Sheet } from "./Sheet";
import { transport, asApiError } from "@/lib/api";
import type { SessionSummary } from "@/lib/api/types";
import { hasCapability } from "@/lib/auth";
import { authStore } from "@/lib/auth";
import { useStore } from "@/lib/store";

interface Props {
  open: boolean;
  session: SessionSummary;
  draft: string;
  onDraftChange: (v: string) => void;
  onClose: () => void;
  onSent: (jobId: string) => void;
  onOpenOverride: () => void;
}

/**
 * Follow-up composer. The idempotency key is generated once per sheet opening:
 * retries of the SAME user intent reuse it (server dedupes), a genuinely new
 * follow-up opens a fresh sheet with a fresh key.
 */
export function FollowupSheet({ open, session, draft, onDraftChange, onClose, onSent, onOpenOverride }: Props) {
  const { t } = useTranslation();
  const me = useStore(authStore);
  const [permission, setPermission] = useState<"readonly" | "edit">("readonly");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const keyRef = useRef<string>(crypto.randomUUID());
  const textareaRef = useRef<HTMLTextAreaElement>(null);

  useEffect(() => {
    if (open) {
      keyRef.current = crypto.randomUUID();
      setError(null);
      setBusy(false);
      setTimeout(() => textareaRef.current?.focus(), 250);
    }
  }, [open]);

  const send = async () => {
    if (busy || !draft.trim()) return;
    setBusy(true);
    setError(null);
    try {
      const res = await transport.followup(session.sid, draft.trim(), permission, keyRef.current);
      onDraftChange("");
      onSent(res.jobId);
      onClose();
    } catch (err) {
      const apiErr = asApiError(err);
      if (apiErr.code === "session_busy") setError(t("error.sessionBusy"));
      else if (apiErr.isRateLimited) setError(t("error.rateLimited"));
      else if (apiErr.uncertain) setError(t("error.network"));
      else setError(t("common.unknownError"));
      setBusy(false);
    }
  };

  const effort = session.model?.effort ?? t("detail.noEffort");

  return (
    <Sheet open={open} onClose={onClose} label={t("followup.title", { title: session.title })}>
      <h2 className="text-base font-semibold mb-3 truncate">{t("followup.title", { title: session.title })}</h2>

      <textarea
        ref={textareaRef}
        className="rdm-input"
        placeholder={t("followup.placeholder")}
        value={draft}
        onChange={(e) => onDraftChange(e.target.value)}
        rows={4}
      />

      <div className="mt-3">
        <div className="text-[13px] font-semibold text-rd-muted mb-1.5">{t("followup.permission")}</div>
        <div className="rdm-segment">
          <button data-active={permission === "readonly"} onClick={() => setPermission("readonly")}>
            {t("followup.readonly")}
          </button>
          <button data-active={permission === "edit"} onClick={() => setPermission("edit")}>
            {t("followup.edit")}
          </button>
        </div>
        <p className="text-xs text-rd-muted mt-1.5">
          {permission === "readonly" ? t("followup.permissionNoteReadonly") : t("followup.permissionNoteEdit")}
        </p>
      </div>

      {session.model && (
        <button
          className="mt-3 flex items-center gap-1.5 text-sm active:opacity-70"
          style={{ color: "var(--rd-teal)" }}
          onClick={onOpenOverride}
          disabled={!hasCapability(me.me, "modelOverride")}
        >
          <span className="font-mono text-[13px]">
            {t("followup.modelLine", { model: session.model.effective, effort })}
          </span>
          <span className="text-xs underline underline-offset-2">{t("followup.change")}</span>
        </button>
      )}

      {error && (
        <p className="text-sm mt-2" style={{ color: "var(--rd-danger)" }}>
          {error}
        </p>
      )}

      <p className="text-xs text-rd-muted mt-3">{t("followup.startNote")}</p>

      <div className="flex gap-2.5 mt-3 pb-2">
        <button className="rdm-btn rdm-btn-primary flex-1" disabled={!draft.trim() || busy} onClick={() => void send()}>
          {busy ? <span className="rdm-spinner" /> : t("common.send")}
        </button>
        <button className="rdm-btn rdm-btn-secondary" onClick={onClose}>
          {t("common.cancel")}
        </button>
      </div>
    </Sheet>
  );
}
