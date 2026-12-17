import { useTranslation } from "react-i18next";
import { PowerOff, RefreshCw } from "lucide-react";

export function FeatureDisabledPage() {
  const { t } = useTranslation();
  return (
    <div className="flex flex-1 flex-col items-center justify-center min-h-dvh px-8 text-center gap-4 safe-top safe-bottom">
      <div className="w-14 h-14 rounded-2xl flex items-center justify-center" style={{ background: "var(--rd-warning-soft)", color: "var(--rd-warning)" }}>
        <PowerOff size={26} />
      </div>
      <h1 className="text-lg font-semibold">{t("conn.featureDisabledTitle")}</h1>
      <p className="text-sm text-rd-muted leading-relaxed">{t("conn.featureDisabledBody")}</p>
    </div>
  );
}

export function ClientTooOldPage() {
  const { t } = useTranslation();
  return (
    <div className="flex flex-1 flex-col items-center justify-center min-h-dvh px-8 text-center gap-4 safe-top safe-bottom">
      <div className="w-14 h-14 rounded-2xl flex items-center justify-center" style={{ background: "var(--rd-info-soft)", color: "var(--rd-teal)" }}>
        <RefreshCw size={26} />
      </div>
      <p className="text-sm text-rd-muted leading-relaxed">{t("conn.clientTooOld")}</p>
      <button className="rdm-btn rdm-btn-primary" onClick={() => window.location.reload()}>
        {t("common.refresh")}
      </button>
    </div>
  );
}
