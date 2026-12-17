// Contract types — mirrors mobile/api-contract.md v0 draft.
// Field semantics are owned by the contract; do not invent fields here.

export interface MetaResponse {
  protocolVersion: number;
  minClientVersion: number;
  hostName: string;
}

export type AgentKind = "claude" | "codex" | "gemini";

export type SessionState = "running" | "idle" | "error" | "unknown";
export type Confidence = "high" | "low";
export type Attention = "none" | "error" | "followup_done";

export interface StatusReason {
  code: string;
  params?: Record<string, string | number | boolean | undefined>;
}

export interface SessionStatus {
  state: SessionState;
  confidence: Confidence;
  reason: StatusReason;
}

export interface SessionModel {
  requested: string;
  effective: string;
  effort?: string;
  overridden: boolean;
}

export interface SessionRoute {
  name: string;
}

export interface SessionUsage {
  totalTokens: number;
}

export type ActionDisabledReason =
  | "session_busy"
  | "not_proxy_linked"
  | "feature_disabled"
  | string;

export interface ActionAvailability {
  enabled: boolean;
  reason?: ActionDisabledReason;
}

export interface SessionActions {
  followup: ActionAvailability;
  resumeOnHost: ActionAvailability;
  modelOverride: ActionAvailability;
}

export interface SessionSummary {
  sid: string;
  agent: AgentKind;
  title: string;
  projectDir: string;
  lastActiveAt: number;
  proxyLinked: boolean;
  status: SessionStatus;
  attention: Attention;
  model: SessionModel | null;
  route: SessionRoute | null;
  usage: SessionUsage | null;
  actions: SessionActions;
}

export interface SessionListResponse {
  sessions: SessionSummary[];
  nextCursor?: string;
}

export type MessageRole = "user" | "assistant" | "tool";
export type MessageKind = "text" | "tool_call" | "tool_result";

export interface SessionMessage {
  id: string;
  role: MessageRole;
  kind: MessageKind;
  content: string;
  ts: number;
  toolSummary?: string;
}

export interface MessagesResponse {
  messages: SessionMessage[];
  hasMore: boolean;
}

export type JobState = "queued" | "running" | "succeeded" | "failed";

export interface JobStatus {
  jobId: string;
  sid: string;
  state: JobState;
  error?: { code: string; message?: string };
  startedAt?: number;
  finishedAt?: number;
}

export interface MeResponse {
  deviceId: string;
  deviceName: string;
  hostId: string;
  hostName: string;
  pairedAt: number;
  capabilities: string[];
}

export interface PairClaimResponse {
  deviceId: string;
  hostId: string;
  hostName: string;
  hostFingerprint: string;
  verifyCode: string;
}

export interface ModelOption {
  id: string;
  label: string;
  available: boolean;
  unavailableReason?: { code: string; params?: Record<string, string> };
  efforts: string[];
  contextWarning?: boolean;
}

export interface ModelOverrideCurrent {
  requested: string;
  effective: string;
  effort?: string;
  overridden: boolean;
  scope?: "next_turn" | "session";
  routeName?: string;
}

export interface ModelOptionsResponse {
  current: ModelOverrideCurrent;
  applyTiming: "next_turn" | "next_request";
  models: ModelOption[];
}

export type EventType =
  | "session_updated"
  | "messages_appended"
  | "job_updated"
  | "override_changed"
  | "host_state";

export interface StreamEvent {
  cursor: string;
  type: EventType;
  sid?: string;
  data: unknown;
}

export interface ApiErrorShape {
  code: string;
  message: string;
  retryable: boolean;
  params?: Record<string, unknown>;
}

export const PROTOCOL_VERSION = 1;
