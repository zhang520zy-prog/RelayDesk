import { useEffect, useMemo, useState } from "react";
import { useNavigate } from "react-router-dom";
import { useTranslation } from "react-i18next";
import { ShieldCheck, MonitorSmartphone, Share, PlusSquare } from "lucide-react";
import { transport, ApiError } from "@/lib/api";
import type { PairClaimResponse } from "@/lib/api/types";
import { markPaired } from "@/lib/auth";
import { setHostName } from "@/lib/connection";

type Phase =
  | { kind: "input" }
  | { kind: "claiming" }
  | { kind: "verify"; claim: PairClaimResponse }
  | { kind: "error"; errorKey: "errorExpired" | "errorNetwork" | "errorUnknown" }
  | { kind: "a2hs" };

function extractCode(): string {
  // pairing link format: /pair#code=<one-time-code> — the hash never reaches
  // the server, and we drop it from the URL right after reading.
  const hash = window.location.hash;
  const match = hash.match(/code=([^&]+)/);
  return match ? decodeURIComponent(match[1]) : "";
}

export default function PairPage() {
  const { t } = useTranslation();
  const navigate = useNavigate();
  const [phase, setPhase] = useState<Phase>({ kind: "input" });
  const [manualCode, setManualCode] = useState("");
  const urlCode = useMemo(extractCode, []);

  const deviceName = useMemo(() => {
    const ua = navigator.userAgent;
    if (/iPhone/i.test(ua)) return "iPhone";
    if (/iPad/i.test(ua)) return "iPad";
    return "Mobile device";
  }, []);

  const claim = async (code: string) => {
    setPhase({ kind: "claiming" });
    try {
      const res = await transport.pairClaim(code, deviceName);
      setHostName(res.hostName);
      setPhase({ kind: "verify", claim: res });
    } catch (err) {
      if (err instanceof ApiError && err.isAuth) {
        setPhase({ kind: "error", errorKey: "errorExpired" });
      } else if (err instanceof ApiError && err.uncertain) {
        // uncertain on pair/claim: the server dedupes by idempotency key and the
        // transport already retried; arriving here means the host is unreachable.
        setPhase({ kind: "error", errorKey: "errorNetwork" });
      } else {
        setPhase({ kind: "error", errorKey: "errorUnknown" });
      }
    }
  };

  useEffect(() => {
    if (urlCode) {
      // strip the one-time code from the address bar immediately
      window.history.replaceState(null, "", window.location.pathname);
      void claim(urlCode);
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const confirmPairing = () => {
    // credentials were issued at claim time; "confirm" is the user's visual
    // verification of host identity. Next: guide add-to-home-screen.
    setPhase({ kind: "a2hs" });
  };

  const cancelPairing = async () => {
    // user says the fingerprint does not match — drop the credential we just got
    try {
      await transport.unpair();
    } catch {
      // best effort; the user can revoke from desktop too
    }
    setPhase({ kind: "input" });
  };

  const finish = () => {
    // me() is authoritative for capabilities; a fresh check keeps auth store honest
    void transport.me().then((me) => {
      markPaired(me);
      navigate("/", { replace: true });
    });
  };

  return (
    <div className="flex flex-1 flex-col min-h-dvh safe-top safe-bottom px-6 py-8 max-w-md mx-auto w-full">
      <div className="flex items-center gap-2.5 mb-8">
        <div className="w-9 h-9 rounded-xl flex items-center justify-center" style={{ background: "var(--rd-soft)", color: "var(--rd-teal)" }}>
          <MonitorSmartphone size={20} />
        </div>
        <span className="font-semibold text-lg">{t("app.name")}</span>
      </div>

      {phase.kind === "input" && (
        <div className="flex flex-col gap-4">
          <h1 className="text-xl font-semibold">{t("pair.enterManually")}</h1>
          <input
            className="rdm-input"
            value={manualCode}
            onChange={(e) => setManualCode(e.target.value)}
            placeholder={t("pair.codePlaceholder")}
            autoCapitalize="off"
            autoCorrect="off"
            inputMode="text"
            enterKeyHint="go"
            onKeyDown={(e) => {
              if (e.key === "Enter" && manualCode.trim()) void claim(manualCode.trim());
            }}
          />
          <button
            className="rdm-btn rdm-btn-primary"
            disabled={!manualCode.trim()}
            onClick={() => void claim(manualCode.trim())}
          >
            {t("pair.submit")}
          </button>
        </div>
      )}

      {phase.kind === "claiming" && (
        <div className="flex flex-1 items-center justify-center gap-3 text-rd-muted">
          <div className="rdm-spinner" />
          <span>{t("pair.pairing")}</span>
        </div>
      )}

      {phase.kind === "error" && (
        <div className="flex flex-col gap-4">
          <div className="rdm-card p-4 text-sm leading-relaxed" style={{ color: "var(--rd-danger)" }}>
            {t(`pair.${phase.errorKey}`)}
          </div>
          <button className="rdm-btn rdm-btn-secondary" onClick={() => setPhase({ kind: "input" })}>
            {t("common.retry")}
          </button>
        </div>
      )}

      {phase.kind === "verify" && (
        <div className="flex flex-col gap-5">
          <h1 className="text-xl font-semibold">{t("pair.title")}</h1>
          <div className="rdm-card divide-y" style={{ borderColor: "var(--rd-line)" }}>
            <div className="p-4 flex justify-between items-center">
              <span className="text-sm text-rd-muted">{t("pair.hostLabel")}</span>
              <span className="font-medium">{phase.claim.hostName}</span>
            </div>
            <div className="p-4 flex justify-between items-center">
              <span className="text-sm text-rd-muted">{t("pair.verifyCodeLabel")}</span>
              <span className="font-mono text-lg font-semibold tracking-wider">{phase.claim.verifyCode}</span>
            </div>
            <div className="p-4 flex justify-between items-center">
              <span className="text-sm text-rd-muted">{t("pair.fingerprintLabel")}</span>
              <span className="font-mono text-sm">{phase.claim.hostFingerprint}</span>
            </div>
          </div>
          <p className="text-sm text-rd-muted leading-relaxed flex gap-2">
            <ShieldCheck size={16} className="flex-none mt-0.5" />
            {t("pair.verifyHint")}
          </p>
          <div className="flex flex-col gap-2.5 mt-2">
            <button className="rdm-btn rdm-btn-primary" onClick={confirmPairing}>
              {t("pair.confirmPair")}
            </button>
            <button className="rdm-btn rdm-btn-secondary" onClick={() => void cancelPairing()}>
              {t("pair.wrongHost")}
            </button>
          </div>
        </div>
      )}

      {phase.kind === "a2hs" && (
        <div className="flex flex-col gap-5">
          <h1 className="text-xl font-semibold">{t("pair.a2hsTitle")}</h1>
          <div className="rdm-card p-4 flex flex-col gap-4">
            <div className="flex items-center gap-3 text-sm">
              <Share size={18} className="flex-none" style={{ color: "var(--rd-teal)" }} />
              <span>{t("pair.a2hsStep1")}</span>
            </div>
            <div className="flex items-center gap-3 text-sm">
              <PlusSquare size={18} className="flex-none" style={{ color: "var(--rd-teal)" }} />
              <span>{t("pair.a2hsStep2")}</span>
            </div>
            <div className="flex items-center gap-3 text-sm">
              <MonitorSmartphone size={18} className="flex-none" style={{ color: "var(--rd-teal)" }} />
              <span>{t("pair.a2hsStep3")}</span>
            </div>
          </div>
          <div className="flex flex-col gap-2.5 mt-2">
            <button className="rdm-btn rdm-btn-primary" onClick={finish}>
              {t("pair.a2hsDone")}
            </button>
            <button className="rdm-btn rdm-btn-secondary" onClick={finish}>
              {t("pair.a2hsSkip")}
            </button>
          </div>
        </div>
      )}
    </div>
  );
}
