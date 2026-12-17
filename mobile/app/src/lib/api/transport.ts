import type {
  JobStatus,
  MeResponse,
  MessagesResponse,
  MetaResponse,
  ModelOptionsResponse,
  ModelOverrideCurrent,
  PairClaimResponse,
  SessionListResponse,
  SessionSummary,
  StreamEvent,
} from "./types";

export interface EventHandlers {
  onEvent(ev: StreamEvent): void;
  onOpen?(): void;
  /** transport-level failure; the caller decides when/how to reconnect */
  onError?(): void;
}

/**
 * Transport abstracts every contract endpoint. The real implementation talks
 * HTTP to the host; the mock implementation (dev-only) serves fixtures.
 * Nothing above this layer knows which one is active.
 */
export interface Transport {
  meta(): Promise<MetaResponse>;
  pairClaim(pairingCode: string, deviceName: string): Promise<PairClaimResponse>;
  me(): Promise<MeResponse>;
  unpair(): Promise<void>;

  listSessions(cursor?: string, limit?: number): Promise<SessionListResponse>;
  getSession(sid: string): Promise<SessionSummary>;
  getMessages(sid: string, before?: string, limit?: number): Promise<MessagesResponse>;

  followup(
    sid: string,
    prompt: string,
    permission: "readonly" | "edit",
    idempotencyKey: string,
  ): Promise<{ jobId: string }>;
  getJob(jobId: string): Promise<JobStatus>;
  resumeOnHost(sid: string, idempotencyKey: string): Promise<{ ok: true }>;

  getModelOptions(sid: string): Promise<ModelOptionsResponse>;
  putOverride(
    sid: string,
    body: { model?: string; effort?: string; scope: "next_turn" | "session" },
    idempotencyKey: string,
  ): Promise<ModelOverrideCurrent>;
  deleteOverride(sid: string, idempotencyKey: string): Promise<void>;

  getPushKey(): Promise<{ publicKey: string }>;
  putPushSubscription(subscription: unknown, events: string[]): Promise<void>;
  deletePushSubscription(): Promise<void>;

  /**
   * Open the event stream. Returns a close function.
   * Events after `since` (exclusive) are replayed by the server.
   */
  openEvents(since: string | undefined, handlers: EventHandlers): () => void;
}
