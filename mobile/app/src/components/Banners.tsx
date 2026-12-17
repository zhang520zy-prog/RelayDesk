import { useTranslation } from "react-i18next";
import { WifiOff } from "lucide-react";
import { useStore } from "@/lib/store";
import { connectionStore } from "@/lib/connection";
import { formatClockTime } from "@/lib/format";

/** thin banner, never a modal — offline is normal, per the brief */
export function OfflineBanner() {
  const { t } = useTranslation();
  const conn = useStore(connectionStore);
  if (conn.phase !== "offline") return null;
  const time = conn.lastSyncAt ? formatClockTime(conn.lastSyncAt) : t("conn.lastSyncNever");
  return (
    <div className="rdm-banner rdm-banner-warning" role="status">
      <WifiOff size={14} className="flex-none" />
      <span>{conn.lastSyncAt ? t("conn.offlineBanner", { time }) : t("conn.lastSyncNever")}</span>
    </div>
  );
}
