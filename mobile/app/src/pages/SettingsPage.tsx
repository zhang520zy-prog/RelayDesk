import { useEffect, useState } from "react";
import { useNavigate } from "react-router-dom";
import { useTranslation } from "react-i18next";
import { ArrowLeft, Laptop, LogOut } from "lucide-react";
import { useStore } from "@/lib/store";
import { prefsStore, updatePrefs, applyTheme, type LangChoice, type ThemeChoice } from "@/lib/settings";
import { setLanguage } from "@/i18n";
import { authStore, markUnpaired } from "@/lib/auth";
import { transport } from "@/lib/api";
import { eventsFromPrefs, pushPermission, pushSupported, subscribePush, unsubscribePush, updatePushEvents } from "@/lib/push";
import { Sheet } from "@/components/Sheet";
import { hasCapability } from "@/lib/auth";

const isMock = import.meta.env.VITE_MOCK === "true";

function Row({ label, children, hint }: { label: string; children: React.ReactNode; hint?: string }) {
  return (
    <div className="py-3.5">
      <div className="flex items-center justify-between gap-3 min-h-[32px]">
        <span className="text-[15px]">{label}</span>
        {children}
      </div>
      {hint && <p className="text-xs text-rd-muted mt-1.5 leading-relaxed">{hint}</p>}
    </div>
  );
}

function Switch({ on, onChange, disabled }: { on: boolean; onChange: (v: boolean) => void; disabled?: boolean }) {
  return (
    <button
      role="switch"
      aria-checked={on}
      className="rdm-switch"
      data-on={on}
      disabled={disabled}
      onClick={() => onChange(!on)}
    />
  );
}

export default function SettingsPage() {
  const { t, i18n } = useTranslation();
  const navigate = useNavigate();
  const prefs = useStore(prefsStore);
  const auth = useStore(authStore);
  const [unpairOpen, setUnpairOpen] = useState(false);
  const [unpairBusy, setUnpairBusy] = useState(false);
  const [notifError, setNotifError] = useState<string | null>(null);

  // mock scenario switcher is dev-only; dynamic import keeps prod clean
  const [scenario, setScenario] = useState<string>("normal");
  void import.meta.env.VITE_MOCK;

  const pushCapable = hasCapability(auth.me, "push");
  const perm = pushPermission();

  const changeTheme = (theme: ThemeChoice) => {
    updatePrefs((p) => ({ ...p, theme }));
    applyTheme(theme);
  };

  const changeLang = (lang: LangChoice) => {
    updatePrefs((p) => ({ ...p, lang }));
    setLanguage(lang);
  };

  const toggleMaster = async (on: boolean) => {
    setNotifError(null);
    if (!on) {
      updatePrefs((p) => ({ ...p, notifications: { ...p.notifications, enabled: false } }));
      await unsubscribePush();
      return;
    }
    const result = await subscribePush(eventsFromPrefs(prefs.notifications)).catch(() => "denied" as const);
    if (result === "ok") {
      updatePrefs((p) => ({ ...p, notifications: { ...p.notifications, enabled: true } }));
    } else if (result === "denied") {
      setNotifError(t("settings.notifDenied"));
    } else {
      setNotifError(t("settings.notifUnsupported"));
    }
  };

  const toggleEvent = async (key: "error" | "followupDone" | "taskDone", on: boolean) => {
    const next = { ...prefs.notifications, [key]: on };
    updatePrefs((p) => ({ ...p, notifications: next }));
    if (next.enabled) {
      await updatePushEvents(eventsFromPrefs(next)).catch(() => undefined);
    }
  };

  const unpair = async () => {
    if (unpairBusy) return;
    setUnpairBusy(true);
    try {
      await transport.unpair();
    } catch {
      // even if the server is unreachable, leaving the pairing screen is safer
      // than staying in a broken session — the device credential is server-side
      // revocable from desktop anyway.
    }
    markUnpaired();
    navigate("/pair", { replace: true });
  };

  return (
    <div className="flex flex-col flex-1 min-h-dvh">
      <header className="safe-top flex-none">
        <div className="flex items-center gap-1 px-2 pt-1 pb-1.5">
          <button className="w-11 h-11 flex items-center justify-center active:opacity-70" onClick={() => navigate(-1)} aria-label={t("common.back")}>
            <ArrowLeft size={20} />
          </button>
          <span className="font-semibold text-[17px]">{t("settings.title")}</span>
        </div>
      </header>

      <div className="flex-1 overflow-y-auto px-4 pb-8">
        <div className="rdm-card px-4 divide-y mt-2" style={{ borderColor: "var(--rd-line)" }}>
          <Row label={t("settings.appearance")}>
            <div className="rdm-segment" style={{ minWidth: 200 }}>
              <button data-active={prefs.theme === "system"} onClick={() => changeTheme("system")}>
                {t("settings.themeSystem")}
              </button>
              <button data-active={prefs.theme === "light"} onClick={() => changeTheme("light")}>
                {t("settings.themeLight")}
              </button>
              <button data-active={prefs.theme === "dark"} onClick={() => changeTheme("dark")}>
                {t("settings.themeDark")}
              </button>
            </div>
          </Row>
          <Row label={t("settings.language")}>
            <div className="rdm-segment" style={{ minWidth: 200 }}>
              <button data-active={prefs.lang === "system"} onClick={() => changeLang("system")}>
                {t("settings.langSystem")}
              </button>
              <button data-active={prefs.lang === "zh"} onClick={() => changeLang("zh")}>
                中文
              </button>
              <button data-active={prefs.lang === "en"} onClick={() => changeLang("en")}>
                EN
              </button>
            </div>
          </Row>
        </div>

        {pushCapable && (
          <div className="rdm-card px-4 divide-y mt-4" style={{ borderColor: "var(--rd-line)" }}>
            <Row
              label={t("settings.notifMaster")}
              hint={prefs.notifications.enabled ? undefined : t("settings.notifEnableHint")}
            >
              <Switch on={prefs.notifications.enabled} onChange={(v) => void toggleMaster(v)} disabled={!pushSupported()} />
            </Row>
            {prefs.notifications.enabled && (
              <>
                <Row label={t("settings.notifError")}>
                  <Switch on={prefs.notifications.error} onChange={(v) => void toggleEvent("error", v)} />
                </Row>
                <Row label={t("settings.notifFollowupDone")}>
                  <Switch on={prefs.notifications.followupDone} onChange={(v) => void toggleEvent("followupDone", v)} />
                </Row>
                <Row label={t("settings.notifTaskDone")}>
                  <Switch on={prefs.notifications.taskDone} onChange={(v) => void toggleEvent("taskDone", v)} />
                </Row>
              </>
            )}
            {(notifError || perm === "denied") && (
              <p className="text-xs py-3 leading-relaxed" style={{ color: "var(--rd-warning)" }}>
                {notifError ?? t("settings.notifDenied")}
              </p>
            )}
            {!pushSupported() && (
              <p className="text-xs py-3 text-rd-muted">{t("settings.notifUnsupported")}</p>
            )}
          </div>
        )}

        {auth.me && (
          <div className="rdm-card px-4 mt-4">
            <Row label={t("settings.device")}>
              <Laptop size={18} className="text-rd-muted" />
            </Row>
            <p className="text-sm text-rd-muted -mt-1 pb-1">{t("settings.pairedTo", { host: auth.me.hostName })}</p>
            <p className="text-sm text-rd-muted pb-3">{t("settings.deviceName", { name: auth.me.deviceName })}</p>
            <div className="pb-4">
              <button className="rdm-btn rdm-btn-danger-soft w-full" onClick={() => setUnpairOpen(true)}>
                <LogOut size={16} />
                {t("settings.unpair")}
              </button>
            </div>
          </div>
        )}

        {isMock && <MockScenarioRow scenario={scenario} setScenario={setScenario} />}

        <p className="text-center text-xs text-rd-faint mt-6">
          {t("settings.version", { version: "0.1.0" })} · {i18n.language}
        </p>
      </div>

      <Sheet open={unpairOpen} onClose={() => setUnpairOpen(false)} label={t("settings.unpair")}>
        <h2 className="text-base font-semibold mb-2">{t("settings.unpair")}</h2>
        <p className="text-sm text-rd-muted leading-relaxed">{t("settings.unpairConfirm")}</p>
        <div className="flex gap-2.5 mt-4 pb-2">
          <button className="rdm-btn rdm-btn-danger-soft flex-1" disabled={unpairBusy} onClick={() => void unpair()}>
            {unpairBusy ? <span className="rdm-spinner" /> : t("common.confirm")}
          </button>
          <button className="rdm-btn rdm-btn-secondary" onClick={() => setUnpairOpen(false)}>
            {t("common.cancel")}
          </button>
        </div>
      </Sheet>
    </div>
  );
}

function MockScenarioRow({ scenario, setScenario }: { scenario: string; setScenario: (s: string) => void }) {
  const [scenarios, setScenarios] = useState<string[]>([]);
  const { t } = useTranslation();

  useEffect(() => {
    void import("@/lib/api/mock").then((m) => {
      setScenarios([...m.MOCK_SCENARIOS]);
      setScenario(m.getMockScenario());
    });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  if (scenarios.length === 0) return null;
  return (
    <div className="rdm-card px-4 mt-4">
      <Row label={t("settings.mockScenario")}>
        <div className="flex flex-wrap gap-1.5 justify-end max-w-[220px]">
          {scenarios.map((s) => (
            <button
              key={s}
              className="rdm-badge"
              style={{
                background: scenario === s ? "var(--rd-teal)" : "var(--rd-raised)",
                color: scenario === s ? "var(--rd-on-action)" : "var(--rd-muted)",
              }}
              onClick={() => {
                void import("@/lib/api/mock").then((m) => {
                  m.setMockScenario(s as never);
                  setScenario(s);
                });
              }}
            >
              {s}
            </button>
          ))}
        </div>
      </Row>
    </div>
  );
}
