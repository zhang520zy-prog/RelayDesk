// Session data stores — in-memory only. API responses are never persisted.

import { Store } from "./store";
import { transport, asApiError } from "./api";
import type { ApiError } from "./api";
import type { JobStatus, SessionMessage, SessionSummary } from "./api/types";
import { markOffline, markSync } from "./connection";

// ---------- session list ----------

export interface SessionListState {
  status: "loading" | "ready" | "error";
  sessions: SessionSummary[];
  error: ApiError | null;
  refreshedAt: number | null;
}

export const sessionListStore = new Store<SessionListState>({
  status: "loading",
  sessions: [],
  error: null,
  refreshedAt: null,
});

export async function refreshSessions(): Promise<void> {
  try {
    const res = await transport.listSessions();
    sessionListStore.set({ status: "ready", sessions: res.sessions, error: null, refreshedAt: Date.now() });
    markSync();
  } catch (err) {
    const apiErr = asApiError(err);
    sessionListStore.update((s) => ({ ...s, status: s.sessions.length ? s.status : "error", error: apiErr }));
    if (apiErr.uncertain) markOffline();
  }
}

export function upsertSession(summary: SessionSummary): void {
  sessionListStore.update((s) => {
    const idx = s.sessions.findIndex((x) => x.sid === summary.sid);
    if (idx < 0) return { ...s, sessions: [summary, ...s.sessions] };
    const next = [...s.sessions];
    next[idx] = summary;
    return { ...s, sessions: next };
  });
}

// ---------- session detail ----------

export interface DetailState {
  sid: string | null;
  summary: SessionSummary | null;
  /** ascending by ts — oldest first, newest last */
  messages: SessionMessage[];
  hasMore: boolean;
  loadingSummary: boolean;
  loadingMessages: boolean;
  loadingEarlier: boolean;
  error: ApiError | null;
  activeJob: JobStatus | null;
}

const emptyDetail: DetailState = {
  sid: null,
  summary: null,
  messages: [],
  hasMore: false,
  loadingSummary: false,
  loadingMessages: false,
  loadingEarlier: false,
  error: null,
  activeJob: null,
};

export const detailStore = new Store<DetailState>(emptyDetail);

export function resetDetail(): void {
  detailStore.set(emptyDetail);
}

export async function loadDetail(sid: string): Promise<void> {
  const current = detailStore.get();
  if (current.sid !== sid) {
    detailStore.set({ ...emptyDetail, sid, loadingSummary: true, loadingMessages: true });
  } else {
    detailStore.update((s) => ({ ...s, loadingSummary: true }));
  }
  try {
    const [summary, msgs] = await Promise.all([
      transport.getSession(sid),
      transport.getMessages(sid, undefined, 30),
    ]);
    if (detailStore.get().sid !== sid) return; // user navigated away mid-flight
    detailStore.update((s) => ({
      ...s,
      summary,
      messages: [...msgs.messages].reverse(),
      hasMore: msgs.hasMore,
      loadingSummary: false,
      loadingMessages: false,
      error: null,
    }));
    upsertSession(summary);
    markSync();
  } catch (err) {
    if (detailStore.get().sid !== sid) return;
    detailStore.update((s) => ({
      ...s,
      loadingSummary: false,
      loadingMessages: false,
      error: asApiError(err),
    }));
  }
}

export async function loadEarlierMessages(): Promise<void> {
  const s = detailStore.get();
  if (!s.sid || !s.hasMore || s.loadingEarlier || s.messages.length === 0) return;
  const oldest = s.messages[0];
  detailStore.update((x) => ({ ...x, loadingEarlier: true }));
  try {
    const res = await transport.getMessages(s.sid, oldest.id, 30);
    detailStore.update((x) => ({
      ...x,
      messages: [...res.messages.reverse(), ...x.messages],
      hasMore: res.hasMore,
      loadingEarlier: false,
    }));
  } catch {
    detailStore.update((x) => ({ ...x, loadingEarlier: false }));
  }
}

export async function fetchNewestMessages(sid: string): Promise<void> {
  // re-pull the newest page and merge by id — used when SSE signals appended
  // messages while the detail page is open.
  try {
    const res = await transport.getMessages(sid, undefined, 30);
    detailStore.update((x) => {
      if (x.sid !== sid) return x;
      const known = new Map(x.messages.map((m) => [m.id, m]));
      const incomingAscending = [...res.messages].reverse();
      const merged = [...x.messages];
      for (const m of incomingAscending) {
        if (!known.has(m.id)) merged.push(m);
        else merged[merged.findIndex((mm) => mm.id === m.id)] = m;
      }
      merged.sort((a, b) => a.ts - b.ts);
      return { ...x, messages: merged };
    });
  } catch {
    // silent — next event/refresh will retry
  }
}

export function setActiveJob(job: JobStatus | null): void {
  detailStore.update((s) => ({ ...s, activeJob: job }));
}

export async function pollJob(jobId: string): Promise<void> {
  try {
    const job = await transport.getJob(jobId);
    detailStore.update((s) => ({ ...s, activeJob: job }));
  } catch {
    // transient — SSE will eventually carry the state
  }
}
