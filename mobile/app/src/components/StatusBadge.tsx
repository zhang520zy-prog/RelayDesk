import { useTranslation } from "react-i18next";
import type { SessionStatus } from "@/lib/api/types";
import { statusTone } from "@/lib/reasonText";

export function StatusBadge({ status }: { status: SessionStatus }) {
  const { t } = useTranslation();
  const tone = statusTone(status);
  return (
    <span className={`rdm-badge rdm-badge-${tone}`}>
      {status.state === "running" && (
        <span
          className="rdm-live-dot"
          data-pulse={status.confidence === "high"}
          style={{ background: "currentcolor" }}
        />
      )}
      {t(`state.${status.state}`)}
      {status.confidence === "low" && <span className="opacity-75">· {t("list.inferred")}</span>}
    </span>
  );
}
