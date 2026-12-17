// Mock transport — dev-only implementation of the contract backed by fixtures.
// Activated in `mock` vite mode. Implements the contract's error semantics so
// every error code has a reachable path. Excluded from production builds by
// compile-time dead-code elimination (import.meta.env.VITE_MOCK).

import { ApiError } from "./errors";
import type { EventHandlers, Transport } from "./transport";
import type {
  JobState,
  JobStatus,
  MeResponse,
  MetaResponse,
  ModelOptionsResponse,
  PairClaimResponse,
  SessionListResponse,
  SessionMessage,
  SessionSummary,
  StreamEvent,
} from "./types";

import metaFixture from "@contract/fixtures/meta.json";
import pairClaimFixture from "@contract/fixtures/pair-claim.json";
import meFixture from "@contract/fixtures/me.json";
import pushKeyFixture from "@contract/fixtures/push-key.json";
import sessionsNormal from "@contract/fixtures/sessions.normal.json";
import sessionsEmpty from "@contract/fixtures/sessions.empty.json";
import messagesLoginFix from "@contract/fixtures/messages.s-login-fix.json";
import messagesPayment from "@contract/fixtures/messages.s-payment-refactor.json";
import modelOptionsFixture from "@contract/fixtures/model-options.normal.json";

export type MockScenario =
  | "normal"
  | "empty"
  | "offline"
  | "revoked"
  | "feature_disabled"
  | "client_too_old"
  | "rate_limited";

export const MOCK_SCENARIOS: MockScenario[] = [
  "normal",
  "empty",
  "offline",
  "revoked",
  "feature_disabled",
  "client_too_old",
  "rate_limited",
];

const SCENARIO_KEY = "rdm.mock.scenario";

export function getMockScenario(): MockScenario {
  const v = sessionStorage.getItem(SCENARIO_KEY);
  return (MOCK_SCENARIOS as string[]).includes(v ?? "") ? (v as MockScenario) : "normal";
}

export function setMockScenario(s: MockScenario): void {
  sessionStorage.setItem(SCENARIO_KEY, s);
  window.dispatchEvent(new CustomEvent("rdm:mock-scenario", { detail: s }));
}

export function isMockMode(): boolean {
  return import.meta.env.VITE_MOCK === "true";
}

function clone<T>(v: T): T {
  return JSON.parse(JSON.stringify(v)) as T;
}

function latency(): Promise<void> {
  return new Promise((r) => setTimeout(r, 120 + Math.random() * 200));
}

interface MockJob {
  jobId: string;
  sid: string;
  state: JobState;
  prompt: string;
  timer?: ReturnType<typeof setTimeout>;
  startedAt?: number;
  finishedAt?: number;
  error?: { code: string; message?: string };
}

interface MockState {
  sessions: SessionSummary[];
  messages: Map<string, SessionMessage[]>;
  jobs: Map<string, MockJob>;
  paired: boolean;
  overrides: Map<string, { model?: string; effort?: string; scope: "next_turn" | "session" }>;
  pushEvents: string[] | null;
  cursor: number;
}

type Listener = (ev: StreamEvent) => void;

class MockWorld {
  state: MockState;
  private listeners = new Set<Listener>();
  private tickTimer: ReturnType<typeof setInterval> | null = null;

  constructor() {
    const sessions = clone(sessionsNormal.sessions) as SessionSummary[];
    const messages = new Map<string, SessionMessage[]>();
    messages.set("s-login-fix", clone(messagesLoginFix.messages) as SessionMessage[]);
    messages.set("s-payment-refactor", clone(messagesPayment.messages) as SessionMessage[]);
    this.state = {
      sessions,
      messages,
      jobs: new Map(),
      paired: false,
      overrides: new Map(),
      pushEvents: null,
      cursor: 1000,
    };
  }

  resetForScenario(scenario: MockScenario): void {
    if (scenario === "empty") {
      this.state.sessions = [];
    } else if (this.state.sessions.length === 0) {
      this.state.sessions = clone(sessionsNormal.sessions) as SessionSummary[];
    }
  }

  subscribe(fn: Listener): () => void {
    this.listeners.add(fn);
    this.ensureTicker();
    return () => {
      this.listeners.delete(fn);
      if (this.listeners.size === 0 && this.tickTimer) {
        clearInterval(this.tickTimer);
        this.tickTimer = null;
      }
    };
  }

  emit(type: StreamEvent["type"], sid: string | undefined, data: unknown): void {
    this.state.cursor += 1;
    const ev: StreamEvent = { cursor: String(this.state.cursor), type, sid, data };
    this.listeners.forEach((fn) => fn(ev));
  }

  private ensureTicker(): void {
    if (this.tickTimer) return;
    // background liveliness: the streaming session slowly accrues tokens so
    // list/detail screens demonstrate in-place updates.
    this.tickTimer = setInterval(() => {
      const target = this.state.sessions.find((s) => s.sid === "s-payment-refactor");
      if (!target?.usage) return;
      target.usage = { totalTokens: target.usage.totalTokens + 137 };
      target.lastActiveAt = Date.now();
      this.emit("session_updated", target.sid, clone(target));
    }, 9000);
  }

  findSession(sid: string): SessionSummary | undefined {
    return this.state.sessions.find((s) => s.sid === sid);
  }
}

const world = new MockWorld();

function scenarioGuard(): void {
  const scenario = getMockScenario();
  switch (scenario) {
    case "offline":
      throw ApiError.network(new Error("mock offline"));
    case "revoked":
      throw new ApiError(401, { code: "device_revoked", message: "device revoked", retryable: false });
    case "feature_disabled":
      throw new ApiError(503, { code: "host_feature_disabled", message: "remote control disabled", retryable: false });
    case "client_too_old":
      throw new ApiError(426, { code: "client_too_old", message: "client too old", retryable: false });
    case "rate_limited":
      throw new ApiError(429, { code: "rate_limited", message: "rate limited", retryable: true });
    default:
      return;
  }
}

async function respond<T>(fn: () => T): Promise<T> {
  await latency();
  scenarioGuard();
  return fn();
}

function notFound(): ApiError {
  return new ApiError(404, { code: "not_found", message: "not found", retryable: false });
}

export function createMockTransport(): Transport {
  world.resetForScenario(getMockScenario());
  window.addEventListener("rdm:mock-scenario", (e) => {
    world.resetForScenario((e as CustomEvent<MockScenario>).detail);
  });

  return {
    meta: () => respond(() => clone(metaFixture) as MetaResponse),

    pairClaim: (pairingCode, deviceName) =>
      respond(() => {
        if (!pairingCode || pairingCode.length < 4 || pairingCode === "000000") {
          throw new ApiError(401, {
            code: "pairing_expired",
            message: "pairing code expired or already used",
            retryable: false,
          });
        }
        world.state.paired = true;
        void deviceName;
        return clone(pairClaimFixture) as PairClaimResponse;
      }),

    me: () =>
      respond(() => {
        if (!world.state.paired) {
          throw new ApiError(401, { code: "unauthorized", message: "not paired", retryable: false });
        }
        return clone(meFixture) as MeResponse;
      }),

    unpair: () =>
      respond(() => {
        world.state.paired = false;
        return undefined;
      }),

    listSessions: () =>
      respond(() => {
        const sessions = clone(world.state.sessions);
        return { sessions } satisfies SessionListResponse;
      }),

    getSession: (sid) =>
      respond(() => {
        const s = world.findSession(sid);
        if (!s) throw notFound();
        return clone(s);
      }),

    getMessages: (sid, before, limit = 30) =>
      respond(() => {
        const all = world.state.messages.get(sid);
        if (!all) {
          if (!world.findSession(sid)) throw notFound();
          return { messages: [], hasMore: false };
        }
        const sorted = [...all].sort((a, b) => b.ts - a.ts);
        const startIdx = before ? sorted.findIndex((m) => m.id === before) : 0;
        const idx = startIdx < 0 ? sorted.length : startIdx;
        const page = sorted.slice(idx, idx + limit);
        return { messages: clone(page), hasMore: idx + limit < sorted.length };
      }),

    followup: (sid, prompt, permission) =>
      respond(() => {
        const s = world.findSession(sid);
        if (!s) throw notFound();
        if (!prompt.trim()) {
          throw new ApiError(422, { code: "validation_failed", message: "prompt is empty", retryable: false });
        }
        if (!s.actions.followup.enabled) {
          throw new ApiError(409, {
            code: s.actions.followup.reason === "not_proxy_linked" ? "not_proxy_linked" : "session_busy",
            message: "session is not available for followup",
            retryable: false,
          });
        }
        const jobId = `job_${Math.random().toString(36).slice(2, 10)}`;
        const job: MockJob = { jobId, sid, state: "queued", prompt };
        world.state.jobs.set(jobId, job);

        // drive the job lifecycle and feed output back into the message stream,
        // matching the contract: followup output arrives as new messages.
        const emitJob = () => {
          const status: JobStatus = {
            jobId,
            sid,
            state: job.state,
            error: job.error,
            startedAt: job.startedAt,
            finishedAt: job.finishedAt,
          };
          world.emit("job_updated", sid, status);
        };
        emitJob();
        job.timer = setTimeout(() => {
          job.state = "running";
          job.startedAt = Date.now();
          s.status = { state: "running", confidence: "high", reason: { code: "streaming", params: {} } };
          s.actions.followup = { enabled: false, reason: "session_busy" };
          world.emit("session_updated", sid, clone(s));
          emitJob();
          job.timer = setTimeout(() => {
            job.state = "succeeded";
            job.finishedAt = Date.now();
            const list = world.state.messages.get(sid) ?? [];
            list.push({
              id: `m_${Date.now()}`,
              role: "user",
              kind: "text",
              content: prompt,
              ts: Date.now() - 4000,
            });
            list.push({
              id: `m_${Date.now()}_a`,
              role: "assistant",
              kind: "text",
              content: `收到追问，已按${permission === "edit" ? "允许修改文件" : "只读问答"}权限执行：\n\n${prompt.slice(0, 60)}\n\n这是 mock 生成的回复，用于验证追问链路。`,
              ts: Date.now(),
            });
            world.state.messages.set(sid, list);
            s.status = { state: "idle", confidence: "high", reason: { code: "idle", params: {} } };
            s.attention = "followup_done";
            s.lastActiveAt = Date.now();
            s.actions.followup = { enabled: true };
            world.emit("messages_appended", sid, { count: 2 });
            world.emit("session_updated", sid, clone(s));
            emitJob();
          }, 5000);
        }, 1200);

        return { jobId };
      }),

    getJob: (jobId) =>
      respond(() => {
        const job = world.state.jobs.get(jobId);
        if (!job) throw notFound();
        return {
          jobId,
          sid: job.sid,
          state: job.state,
          error: job.error,
          startedAt: job.startedAt,
          finishedAt: job.finishedAt,
        } satisfies JobStatus;
      }),

    resumeOnHost: (sid) =>
      respond(() => {
        const s = world.findSession(sid);
        if (!s) throw notFound();
        if (!s.actions.resumeOnHost.enabled) {
          throw new ApiError(409, {
            code: s.actions.resumeOnHost.reason ?? "session_busy",
            message: "resume not available",
            retryable: false,
          });
        }
        return { ok: true as const };
      }),

    getModelOptions: (sid) =>
      respond(() => {
        const s = world.findSession(sid);
        if (!s) throw notFound();
        const base = clone(modelOptionsFixture) as ModelOptionsResponse;
        const override = world.state.overrides.get(sid);
        if (override) {
          base.current.overridden = true;
          base.current.scope = override.scope;
          if (override.model) base.current.effective = override.model;
          if (override.effort) base.current.effort = override.effort;
        } else if (s.model) {
          base.current.overridden = s.model.overridden;
          base.current.requested = s.model.requested;
          base.current.effective = s.model.effective;
          base.current.effort = s.model.effort;
        }
        return base;
      }),

    putOverride: (sid, body) =>
      respond(() => {
        const s = world.findSession(sid);
        if (!s) throw notFound();
        const options = clone(modelOptionsFixture) as ModelOptionsResponse;
        if (body.model) {
          const candidate = options.models.find((m) => m.id === body.model);
          if (!candidate || !candidate.available) {
            throw new ApiError(409, {
              code: "option_unavailable",
              message: "model is not available for this session",
              retryable: false,
            });
          }
          if (body.effort && candidate.efforts.length > 0 && !candidate.efforts.includes(body.effort)) {
            throw new ApiError(422, {
              code: "validation_failed",
              message: "effort not supported by model",
              retryable: false,
            });
          }
        }
        world.state.overrides.set(sid, { model: body.model, effort: body.effort, scope: body.scope });
        if (s.model) {
          s.model.overridden = true;
          if (body.model) s.model.effective = body.model;
          if (body.effort) s.model.effort = body.effort;
          world.emit("session_updated", sid, clone(s));
        }
        world.emit("override_changed", sid, { sid });
        const current = {
          requested: s.model?.requested ?? body.model ?? "",
          effective: body.model ?? s.model?.effective ?? "",
          effort: body.effort ?? s.model?.effort,
          overridden: true,
          scope: body.scope,
          routeName: s.route?.name,
        };
        return current;
      }),

    deleteOverride: (sid) =>
      respond(() => {
        const s = world.findSession(sid);
        if (!s) throw notFound();
        world.state.overrides.delete(sid);
        if (s.model) {
          s.model.overridden = false;
          s.model.effective = s.model.requested;
          world.emit("session_updated", sid, clone(s));
        }
        world.emit("override_changed", sid, { sid });
        return undefined;
      }),

    getPushKey: () => respond(() => clone(pushKeyFixture)),

    putPushSubscription: (_subscription, events) =>
      respond(() => {
        world.state.pushEvents = events;
        return undefined;
      }),

    deletePushSubscription: () =>
      respond(() => {
        world.state.pushEvents = null;
        return undefined;
      }),

    openEvents: (since, handlers: EventHandlers) => {
      void since;
      if (getMockScenario() === "offline") {
        const t = setTimeout(() => handlers.onError?.(), 300);
        return () => clearTimeout(t);
      }
      const timer = setTimeout(() => handlers.onOpen?.(), 80);
      const unsubscribe = world.subscribe((ev) => handlers.onEvent(ev));
      return () => {
        clearTimeout(timer);
        unsubscribe();
      };
    },
  };
}

// re-export for fixture completeness checks in tests
export { sessionsEmpty };
