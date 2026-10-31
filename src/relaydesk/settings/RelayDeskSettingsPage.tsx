import { useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { useQuery } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import {
  ArrowUpRight,
  Download,
  Folder,
  LogOut,
  Moon,
  Sun,
  Monitor,
} from "lucide-react";
import { useTheme } from "@/components/theme-provider";
import { relayApi, type RelayAccountInfo } from "@/lib/api/relay";
import { settingsApi } from "@/lib/api/settings";
import { Action } from "../ui";
import { relayErrorKey } from "../state/relayErrors";
export function RelayDeskSettingsPage({
  account,
  busy,
  refresh,
  logout,
  resetOnboarding,
}: {
  account: RelayAccountInfo;
  busy: boolean;
  refresh: () => void;
  logout: () => void;
  resetOnboarding: () => void;
}) {
  const { t, i18n } = useTranslation("relaydesk");
  const { theme, setTheme } = useTheme();
  const [exporting, setExporting] = useState(false);
  const [status, setStatus] = useState<string | null>(null);
  // PII 脱敏：模式 + 本次运行累计命中数（pii-masked 事件实时刷新）
  const [piiMode, setPiiMode] = useState("off");
  const [piiHits, setPiiHits] = useState(0);
  useEffect(() => {
    void relayApi
      .getPiiMode()
      .then(setPiiMode)
      .catch(() => undefined);
    void relayApi
      .getPiiStats()
      .then((s) => setPiiHits(s.totalMasked))
      .catch(() => undefined);
    let unlisten: (() => void) | undefined;
    void listen("pii-masked", () => {
      void relayApi
        .getPiiStats()
        .then((s) => setPiiHits(s.totalMasked))
        .catch(() => undefined);
    }).then((fn) => {
      unlisten = fn;
    });
    return () => unlisten?.();
  }, []);
  async function onPiiMode(mode: string) {
    setPiiMode(mode);
    try {
      await relayApi.setPiiMode(mode);
    } catch {
      void relayApi
        .getPiiMode()
        .then(setPiiMode)
        .catch(() => undefined);
    }
  }
  const path = useQuery({
    queryKey: ["relaydesk", "dataPath"],
    queryFn: settingsApi.getAppConfigPath,
    staleTime: Infinity,
    retry: false,
  });
  async function exportLogs() {
    if (exporting) return;
    setExporting(true);
    setStatus(null);
    try {
      const destination = await settingsApi.saveFileDialog(
        "relaydesk-diagnostics.log",
      );
      if (destination) {
        await relayApi.exportDiagnostics(destination);
        setStatus("exported");
      }
    } catch (e) {
      setStatus(relayErrorKey(e));
    } finally {
      setExporting(false);
    }
  }
  return (
    <div className="rd-settings">
      <section className="rd-setting-section">
        <h2>{t("account")}</h2>
        <div className="rd-setting-row">
          <span>{t("username")}</span>
          <strong>{account.username}</strong>
        </div>
        <div className="rd-setting-row">
          <span>{t("instance")}</span>
          <code title={account.baseUrl}>{account.baseUrl}</code>
        </div>
        <div className="rd-setting-actions">
          <Action disabled={busy} onClick={refresh}>
            {t("refreshAccount")}
          </Action>
          <Action disabled={busy} onClick={logout}>
            <LogOut size={15} />
            {t("logout")}
          </Action>
        </div>
      </section>
      <section className="rd-setting-section">
        <h2>{t("appearance")}</h2>
        <div className="rd-setting-row">
          <span>{t("theme")}</span>
          <div
            className="rd-theme-options"
            role="group"
            aria-label={t("theme")}
          >
            {(
              [
                { value: "dark", Icon: Moon },
                { value: "light", Icon: Sun },
                { value: "system", Icon: Monitor },
              ] as const
            ).map(({ value, Icon }) => (
              <button
                key={value}
                aria-pressed={theme === value}
                onClick={() => setTheme(value)}
              >
                <Icon size={15} aria-hidden="true" />
                {t(value)}
              </button>
            ))}
          </div>
        </div>
      </section>
      <section className="rd-setting-section">
        <h2>{t("general")}</h2>
        <div className="rd-setting-row">
          <label htmlFor="rd-language">{t("language")}</label>
          <select
            id="rd-language"
            className="rd-select"
            value={i18n.resolvedLanguage?.startsWith("zh") ? "zh" : "en"}
            onChange={(e) => {
              try {
                localStorage.setItem("language", e.target.value);
              } catch {
                /* Language still changes for this session. */
              }
              void i18n.changeLanguage(e.target.value);
            }}
          >
            <option value="zh">简体中文</option>
            <option value="en">English</option>
          </select>
        </div>
        <div className="rd-setting-row">
          <span>{t("onboardingTitle")}</span>
          <Action onClick={resetOnboarding}>{t("onboardingReopen")}</Action>
        </div>
      </section>
      <section className="rd-setting-section">
        <h2>{t("piiPrivacy")}</h2>
        <div className="rd-setting-row">
          <label htmlFor="rd-pii-mode">{t("piiMode")}</label>
          <select
            id="rd-pii-mode"
            className="rd-select"
            value={piiMode}
            onChange={(e) => void onPiiMode(e.target.value)}
          >
            <option value="off">{t("piiModeOff")}</option>
            <option value="mask">{t("piiModeMask")}</option>
            <option value="warn">{t("piiModeWarn")}</option>
            <option value="block">{t("piiModeBlock")}</option>
          </select>
        </div>
        <div className="rd-setting-row">
          <span>{t("piiHits")}</span>
          <strong>{piiHits}</strong>
        </div>
        <p className="rd-diagnostics">{t("piiModeHint")}</p>
      </section>
      <section className="rd-setting-section">
        <h2>{t("dataDiagnostics")}</h2>
        <div className="rd-data-path">
          <span>{t("dataDirectory")}</span>
          <code>
            {path.data
              ? path.data.replace(/[\\/][^\\/]+$/, "")
              : path.isPending
                ? "…"
                : t("pathUnavailable")}
          </code>
          <Action
            aria-label={t("openData")}
            onClick={() =>
              void settingsApi
                .openAppConfigFolder()
                .catch((e) => setStatus(relayErrorKey(e)))
            }
          >
            <Folder size={15} />
            <ArrowUpRight size={13} />
          </Action>
        </div>
        <div className="rd-diagnostics">
          <p>{t("diagnosticsHint")}</p>
          <Action disabled={exporting} onClick={() => void exportLogs()}>
            <Download size={15} />
            {t(exporting ? "exporting" : "exportLogs")}
          </Action>
        </div>
        {status && (
          <p
            role="status"
            className={`rd-alert ${status === "exported" ? "success" : "error"}`}
          >
            {t(status)}
          </p>
        )}
      </section>
    </div>
  );
}
