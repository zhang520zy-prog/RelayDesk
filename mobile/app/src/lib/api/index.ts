// Transport selection. `import.meta.env.VITE_MOCK` is a compile-time constant:
// production builds take the HTTP branch, the dynamic mock import is dead code,
// and no mock/fixture chunk is emitted at all.

import { createHttpTransport } from "./http";
import type { EventHandlers, Transport } from "./transport";

const transportPromise: Promise<Transport> =
  import.meta.env.VITE_MOCK === "true"
    ? import("./mock").then((m) => m.createMockTransport())
    : Promise.resolve(createHttpTransport());

function forward<A extends unknown[], R>(call: (t: Transport, ...args: A) => Promise<R>) {
  return (...args: A): Promise<R> => transportPromise.then((t) => call(t, ...args));
}

export const transport: Transport = {
  meta: forward((t) => t.meta()),
  pairClaim: forward((t, code: string, name: string) => t.pairClaim(code, name)),
  me: forward((t) => t.me()),
  unpair: forward((t) => t.unpair()),
  listSessions: forward((t, cursor?: string, limit?: number) => t.listSessions(cursor, limit)),
  getSession: forward((t, sid: string) => t.getSession(sid)),
  getMessages: forward((t, sid: string, before?: string, limit?: number) =>
    t.getMessages(sid, before, limit),
  ),
  followup: forward((t, sid: string, prompt: string, permission: "readonly" | "edit", key: string) =>
    t.followup(sid, prompt, permission, key),
  ),
  getJob: forward((t, jobId: string) => t.getJob(jobId)),
  resumeOnHost: forward((t, sid: string, key: string) => t.resumeOnHost(sid, key)),
  getModelOptions: forward((t, sid: string) => t.getModelOptions(sid)),
  putOverride: forward(
    (
      t,
      sid: string,
      body: { model?: string; effort?: string; scope: "next_turn" | "session" },
      key: string,
    ) => t.putOverride(sid, body, key),
  ),
  deleteOverride: forward((t, sid: string, key: string) => t.deleteOverride(sid, key)),
  getPushKey: forward((t) => t.getPushKey()),
  putPushSubscription: forward((t, subscription: unknown, events: string[]) =>
    t.putPushSubscription(subscription, events),
  ),
  deletePushSubscription: forward((t) => t.deletePushSubscription()),
  openEvents: (since: string | undefined, handlers: EventHandlers) => {
    let close: (() => void) | undefined;
    let closed = false;
    void transportPromise.then((t) => {
      if (closed) return;
      close = t.openEvents(since, handlers);
    });
    return () => {
      closed = true;
      close?.();
    };
  },
};

export { ApiError, asApiError } from "./errors";
export { onGlobalApiError } from "./http";
export * from "./types";
