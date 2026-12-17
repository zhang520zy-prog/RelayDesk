// Event stream manager — owns SSE cursor, reconnection with backoff, and
// dispatching events into stores. Reconnects never silently re-fetch with a
// stale cursor: every reopen passes the last confirmed cursor.

import { transport } from "./api";
import type { JobStatus, SessionSummary, StreamEvent } from "./api/types";
import { markOffline, markOnline } from "./connection";
import { detailStore, fetchNewestMessages, pollJob, refreshSessions, setActiveJob, upsertSession } from "./data";

let cursor: string | undefined;
let closeStream: (() => void) | null = null;
let reconnectTimer: ReturnType<typeof setTimeout> | null = null;
let attempt = 0;
let started = false;

const MAX_BACKOFF = 30000;

function backoffMs(n: number): number {
  const base = Math.min(MAX_BACKOFF, 1000 * 2 ** n);
  return base * (0.5 + Math.random() * 0.5);
}

function dispatch(ev: StreamEvent): void {
  markOnline();
  switch (ev.type) {
    case "session_updated": {
      const summary = ev.data as SessionSummary;
      upsertSession(summary);
      const d = detailStore.get();
      if (d.sid === ev.sid) {
        detailStore.update((s) => ({ ...s, summary }));
      }
      break;
    }
    case "messages_appended": {
      const d = detailStore.get();
      if (d.sid === ev.sid) void fetchNewestMessages(ev.sid!);
      break;
    }
    case "job_updated": {
      const job = ev.data as JobStatus;
      const d = detailStore.get();
      if (d.sid === job.sid) setActiveJob(job);
      break;
    }
    case "override_changed": {
      const d = detailStore.get();
      if (d.sid === ev.sid) {
        // session_updated carries the visible effect; nothing extra needed here
      }
      break;
    }
    case "host_state": {
      // remote control toggled etc. — simplest correct response: full refresh
      void refreshSessions();
      break;
    }
  }
}

function open(): void {
  closeStream?.();
  closeStream = transport.openEvents(cursor, {
    onOpen() {
      attempt = 0;
      markOnline();
    },
    onEvent(ev) {
      if (ev.cursor) cursor = ev.cursor;
      dispatch(ev);
    },
    onError() {
      markOffline();
      closeStream?.();
      closeStream = null;
      scheduleReconnect();
    },
  });
}

function scheduleReconnect(): void {
  if (reconnectTimer || !started) return;
  const delay = backoffMs(attempt);
  attempt = Math.min(attempt + 1, 6);
  reconnectTimer = setTimeout(() => {
    reconnectTimer = null;
    open();
  }, delay);
}

export function startEventStream(): void {
  if (started) return;
  started = true;
  open();

  document.addEventListener("visibilitychange", () => {
    if (document.visibilityState === "visible") {
      // returning to foreground: reconnect immediately (cancelling any pending
      // backoff) and catch up on anything missed while suspended.
      if (reconnectTimer) {
        clearTimeout(reconnectTimer);
        reconnectTimer = null;
      }
      open();
      void refreshSessions();
      const d = detailStore.get();
      if (d.sid) void fetchNewestMessages(d.sid);
      if (d.activeJob && (d.activeJob.state === "queued" || d.activeJob.state === "running")) {
        void pollJob(d.activeJob.jobId);
      }
    }
  });
}

export function stopEventStream(): void {
  started = false;
  closeStream?.();
  closeStream = null;
  if (reconnectTimer) clearTimeout(reconnectTimer);
  reconnectTimer = null;
}

/** test hook — reset module state */
export function _resetEventStreamForTests(): void {
  stopEventStream();
  cursor = undefined;
  attempt = 0;
}
