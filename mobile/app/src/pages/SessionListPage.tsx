import { useEffect, useMemo, useRef, useState } from "react";

/** in-memory scroll position — never persisted, per the no-session-storage rule */
let savedScrollTop = 0;
import { Link } from "react-router-dom";
import { useTranslation } from "react-i18next";
import { Settings as SettingsIcon, CloudOff, Inbox } from "lucide-react";
import { useStore } from "@/lib/store";
import { sessionListStore, refreshSessions } from "@/lib/data";
import { connectionStore } from "@/lib/connection";
import type { SessionSummary } from "@/lib/api/types";
import { SessionCard } from "@/components/SessionCard";
import { OfflineBanner } from "@/components/Banners";
import { reasonText } from "@/lib/reasonText";

interface Groups {
  attention: SessionSummary[];
  running: SessionSummary[];
  idle: SessionSummary[];
  recent: SessionSummary[];
}

function groupSessions(sessions: SessionSummary[]): Groups {
  const groups: Groups = { attention: [], running: [], idle: [], recent: [] };
  const sorted = [...sessions].sort((a, b) => b.lastActiveAt - a.lastActiveAt);
  for (const s of sorted) {
    if (s.attention !== "none") groups.attention.push(s);
    else if (s.status.state === "running") groups.running.push(s);
    else if (s.status.state === "idle") groups.idle.push(s);
    else groups.recent.push(s);
  }
  return groups;
}

function Section({ title, tone, children }: { title: string; tone?: string; children: React.ReactNode }) {
  return (
    <section className="mt-5 first:mt-3">
      <h2 className="px-1 mb-2 text-[13px] font-semibold tracking-wide" style={{ color: tone ?? "var(--rd-muted)" }}>
        {title}
      </h2>
      <div className="flex flex-col gap-2.5">{children}</div>
    </section>
  );
}

export default function SessionListPage() {
  const { t } = useTranslation();
  const list = useStore(sessionListStore);
  const conn = useStore(connectionStore);
  const groups = useMemo(() => groupSessions(list.sessions), [list.sessions]);

  // ---- pull to refresh (touch-only, only at scroll top) ----
  const scrollRef = useRef<HTMLDivElement>(null);
  const touchStartY = useRef<number | null>(null);
  const [pull, setPull] = useState(0);
  const [refreshing, setRefreshing] = useState(false);

  // restore list scroll position when returning from detail; save on unmount
  useEffect(() => {
    const el = scrollRef.current;
    if (el && savedScrollTop > 0) el.scrollTop = savedScrollTop;
    return () => {
      savedScrollTop = scrollRef.current?.scrollTop ?? 0;
    };
  }, []);

  const onTouchStart = (e: React.TouchEvent) => {
    if ((scrollRef.current?.scrollTop ?? 1) <= 0 && e.touches.length === 1) {
      touchStartY.current = e.touches[0].clientY;
    } else {
      touchStartY.current = null;
    }
  };
  const onTouchMove = (e: React.TouchEvent) => {
    if (touchStartY.current === null) return;
    const dy = e.touches[0].clientY - touchStartY.current;
    if (dy > 0 && (scrollRef.current?.scrollTop ?? 1) <= 0) {
      setPull(Math.min(80, dy * 0.45));
    }
  };
  const onTouchEnd = async () => {
    if (touchStartY.current === null) return;
    touchStartY.current = null;
    if (pull > 52 && !refreshing) {
      setRefreshing(true);
      setPull(36);
      await refreshSessions();
      setRefreshing(false);
    }
    setPull(0);
  };

  const online = conn.phase === "online";
  const empty = list.status === "ready" && list.sessions.length === 0;

  return (
    <div className="flex flex-col flex-1 min-h-dvh">
      <header className="safe-top sticky top-0 z-20" style={{ background: "var(--rd-bg)" }}>
        <div className="flex items-center justify-between px-4 pt-2 pb-2">
          <div className="flex items-center gap-2">
            <span className="font-semibold text-[17px]">{t("app.name")}</span>
            <span
              className="rdm-live-dot"
              data-pulse={online}
              style={{ background: online ? "var(--rd-success)" : "var(--rd-warning)" }}
              aria-label={t("a11y.connectionState", { state: online ? t("conn.online") : t("conn.offline") })}
            />
          </div>
          <Link
            to="/settings"
            aria-label={t("a11y.openSettings")}
            className="w-11 h-11 -mr-2 flex items-center justify-center text-rd-muted active:opacity-70"
          >
            <SettingsIcon size={20} />
          </Link>
        </div>
        <OfflineBanner />
      </header>

      <div
        ref={scrollRef}
        className="flex-1 overflow-y-auto px-4 pb-8"
        onTouchStart={onTouchStart}
        onTouchMove={onTouchMove}
        onTouchEnd={() => void onTouchEnd()}
      >
        <div className="rdm-ptr" style={{ height: pull }}>
          {pull > 0 && (
            <span className="flex items-center gap-2">
              {refreshing && <span className="rdm-spinner" style={{ width: 13, height: 13 }} />}
              {refreshing ? t("list.refreshing") : pull > 52 ? t("list.releaseRefresh") : t("list.pullRefresh")}
            </span>
          )}
        </div>

        {list.status === "loading" && (
          <div className="flex flex-col gap-2.5 mt-3" aria-busy="true">
            {[0, 1, 2].map((i) => (
              <div key={i} className="rdm-skeleton" style={{ height: 76 }} />
            ))}
          </div>
        )}

        {list.status === "error" && (
          <button className="rdm-card w-full p-4 mt-3 text-center text-sm text-rd-muted" onClick={() => void refreshSessions()}>
            {t("list.loadError")}
          </button>
        )}

        {empty && (
          <div className="flex flex-col items-center text-center mt-16 gap-3 px-6">
            <div className="w-14 h-14 rounded-2xl flex items-center justify-center" style={{ background: "var(--rd-raised)", color: "var(--rd-muted)" }}>
              {conn.phase === "offline" ? <CloudOff size={24} /> : <Inbox size={24} />}
            </div>
            <p className="font-medium">{conn.phase === "offline" ? t("list.offlineEmpty") : t("list.empty")}</p>
            {conn.phase !== "offline" && <p className="text-sm text-rd-muted leading-relaxed">{t("list.emptyHint")}</p>}
          </div>
        )}

        {groups.attention.length > 0 && (
          <Section title={`${t("list.attention")} (${groups.attention.length})`} tone="var(--rd-danger)">
            {groups.attention.map((s) => (
              <div key={s.sid}>
                <SessionCard session={s} attention />
                <p className="text-xs mt-1 px-1" style={{ color: "var(--rd-danger)" }}>
                  {reasonText(s.status)}
                </p>
              </div>
            ))}
          </Section>
        )}

        {groups.running.length > 0 && (
          <Section title={t("list.running")}>
            {groups.running.map((s) => (
              <SessionCard key={s.sid} session={s} />
            ))}
          </Section>
        )}

        {groups.idle.length > 0 && (
          <Section title={t("list.idle")}>
            {groups.idle.map((s) => (
              <SessionCard key={s.sid} session={s} />
            ))}
          </Section>
        )}

        {groups.recent.length > 0 && (
          <Section title={t("list.recent")}>
            {groups.recent.map((s) => (
              <SessionCard key={s.sid} session={s} />
            ))}
          </Section>
        )}
      </div>
    </div>
  );
}
