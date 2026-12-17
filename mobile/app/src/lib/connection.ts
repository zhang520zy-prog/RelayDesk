import { Store } from "./store";

export type ConnectionPhase =
  | "connecting"
  | "online"
  | "offline"
  | "feature_disabled"
  | "client_too_old"
  | "unauthorized";

export interface ConnectionState {
  phase: ConnectionPhase;
  lastSyncAt: number | null;
  hostName: string | null;
}

export const connectionStore = new Store<ConnectionState>({
  phase: "connecting",
  lastSyncAt: null,
  hostName: null,
});

export function markOnline(): void {
  connectionStore.update((s) =>
    s.phase === "online" ? { ...s, lastSyncAt: Date.now() } : { ...s, phase: "online", lastSyncAt: Date.now() },
  );
}

export function markSync(): void {
  connectionStore.update((s) => ({ ...s, lastSyncAt: Date.now() }));
}

export function markOffline(): void {
  connectionStore.update((s) =>
    s.phase === "feature_disabled" || s.phase === "client_too_old" || s.phase === "unauthorized"
      ? s
      : { ...s, phase: "offline" },
  );
}

export function markFatal(phase: "feature_disabled" | "client_too_old" | "unauthorized"): void {
  connectionStore.update((s) => ({ ...s, phase }));
}

export function setHostName(name: string): void {
  connectionStore.update((s) => ({ ...s, hostName: name }));
}
