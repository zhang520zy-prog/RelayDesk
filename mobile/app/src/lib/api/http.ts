import { ApiError } from "./errors";
import type { Transport } from "./transport";

const API = "/api/v1";

/** observers for global error classes: auth(401), too-old(426), feature-disabled(503) */
type GlobalHandler = (err: ApiError) => void;
const globalHandlers = new Set<GlobalHandler>();

export function onGlobalApiError(fn: GlobalHandler): () => void {
  globalHandlers.add(fn);
  return () => globalHandlers.delete(fn);
}

function emitGlobal(err: ApiError): void {
  if (err.isAuth || err.isClientTooOld || err.isFeatureDisabled) {
    globalHandlers.forEach((fn) => fn(err));
  }
}

async function parseError(res: Response): Promise<ApiError> {
  let shape = {
    code: "unknown_error",
    message: `HTTP ${res.status}`,
    retryable: res.status >= 500,
  };
  try {
    const body = await res.json();
    if (body?.error?.code) {
      shape = {
        code: body.error.code,
        message: body.error.message ?? shape.message,
        retryable: body.error.retryable ?? shape.retryable,
      };
    }
  } catch {
    // non-JSON error body — keep default shape
  }
  return new ApiError(res.status, shape);
}

interface RequestOptions {
  method?: string;
  body?: unknown;
  idempotencyKey?: string;
  signal?: AbortSignal;
}

async function request<T>(path: string, opts: RequestOptions = {}): Promise<T> {
  const headers: Record<string, string> = {
    Accept: "application/json",
  };
  if (opts.body !== undefined) headers["Content-Type"] = "application/json";
  if (opts.method && opts.method !== "GET") {
    // custom header required by contract to block cross-site request forgery
    headers["X-RD-Client"] = "1";
  }
  if (opts.idempotencyKey) headers["Idempotency-Key"] = opts.idempotencyKey;

  let res: Response;
  try {
    res = await fetch(`${API}${path}`, {
      method: opts.method ?? "GET",
      headers,
      body: opts.body !== undefined ? JSON.stringify(opts.body) : undefined,
      credentials: "same-origin",
      cache: "no-store",
      signal: opts.signal,
    });
  } catch (err) {
    throw ApiError.network(err);
  }

  if (!res.ok) {
    const apiErr = await parseError(res);
    emitGlobal(apiErr);
    throw apiErr;
  }
  if (res.status === 204) return undefined as T;
  return (await res.json()) as T;
}

function sleep(ms: number): Promise<void> {
  return new Promise((r) => setTimeout(r, ms));
}

/**
 * Mutations: retry uncertain outcomes (network failure before/after the
 * request possibly executed) with the SAME idempotency key — never a new one.
 * The server dedupes by key, so retrying cannot execute twice.
 */
async function mutate<T>(
  path: string,
  method: string,
  body: unknown,
  idempotencyKey: string,
  attempt = 0,
): Promise<T> {
  try {
    return await request<T>(path, { method, body, idempotencyKey });
  } catch (err) {
    if (err instanceof ApiError && err.uncertain && attempt < 2) {
      await sleep(600 * (attempt + 1) + Math.random() * 300);
      return mutate<T>(path, method, body, idempotencyKey, attempt + 1);
    }
    throw err;
  }
}

export function createHttpTransport(): Transport {
  return {
    meta: () => request("/meta"),
    pairClaim: (pairingCode, deviceName) =>
      mutate("/pair/claim", "POST", { pairingCode, deviceName }, crypto.randomUUID()),
    me: () => request("/me"),
    unpair: () => mutate("/me", "DELETE", undefined, crypto.randomUUID()),

    listSessions: (cursor, limit) => {
      const q = new URLSearchParams();
      if (cursor) q.set("cursor", cursor);
      if (limit) q.set("limit", String(limit));
      const suffix = q.size ? `?${q}` : "";
      return request(`/sessions${suffix}`);
    },
    getSession: (sid) => request(`/sessions/${encodeURIComponent(sid)}`),
    getMessages: (sid, before, limit) => {
      const q = new URLSearchParams();
      if (before) q.set("before", before);
      if (limit) q.set("limit", String(limit));
      const suffix = q.size ? `?${q}` : "";
      return request(`/sessions/${encodeURIComponent(sid)}/messages${suffix}`);
    },

    followup: (sid, prompt, permission, idempotencyKey) =>
      mutate(
        `/sessions/${encodeURIComponent(sid)}/followups`,
        "POST",
        { prompt, permission },
        idempotencyKey,
      ),
    getJob: (jobId) => request(`/jobs/${encodeURIComponent(jobId)}`),
    resumeOnHost: (sid, idempotencyKey) =>
      mutate(
        `/sessions/${encodeURIComponent(sid)}/resume-on-host`,
        "POST",
        undefined,
        idempotencyKey,
      ),

    getModelOptions: (sid) => request(`/sessions/${encodeURIComponent(sid)}/model-options`),
    putOverride: (sid, body, idempotencyKey) =>
      mutate(`/sessions/${encodeURIComponent(sid)}/override`, "PUT", body, idempotencyKey),
    deleteOverride: (sid, idempotencyKey) =>
      mutate(`/sessions/${encodeURIComponent(sid)}/override`, "DELETE", undefined, idempotencyKey),

    getPushKey: () => request("/push/vapid-key"),
    putPushSubscription: (subscription, events) =>
      mutate("/push/subscription", "PUT", { subscription, events }, crypto.randomUUID()),
    deletePushSubscription: () =>
      mutate("/push/subscription", "DELETE", undefined, crypto.randomUUID()),

    openEvents: (since, handlers) => {
      const url = since
        ? `${API}/events?since=${encodeURIComponent(since)}`
        : `${API}/events`;
      const source = new EventSource(url);
      let closed = false;
      source.onopen = () => handlers.onOpen?.();
      source.onmessage = (e) => {
        try {
          handlers.onEvent(JSON.parse(e.data));
        } catch {
          // malformed event payload — ignore, stream stays open
        }
      };
      source.onerror = () => {
        // EventSource auto-reconnects internally but cannot update the cursor
        // param, so we surface errors and let the caller own reconnection.
        if (!closed) handlers.onError?.();
      };
      return () => {
        closed = true;
        source.close();
      };
    },
  };
}
