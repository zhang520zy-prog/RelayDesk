import { Store } from "./store";
import { transport } from "./api";
import type { MeResponse } from "./api/types";

export type AuthPhase = "checking" | "ready" | "unpaired";

export interface AuthState {
  phase: AuthPhase;
  me: MeResponse | null;
}

export const authStore = new Store<AuthState>({ phase: "checking", me: null });

export function hasCapability(me: MeResponse | null, cap: string): boolean {
  return me?.capabilities.includes(cap) ?? false;
}

export async function checkAuth(): Promise<void> {
  try {
    const me = await transport.me();
    authStore.set({ phase: "ready", me });
  } catch {
    // any failure here is treated as unpaired; global handler will refine
    // 426/503 into the connection store. fail-closed mirrors the server.
    authStore.set({ phase: "unpaired", me: null });
  }
}

export function markUnpaired(): void {
  authStore.set({ phase: "unpaired", me: null });
}

export function markPaired(me: MeResponse): void {
  authStore.set({ phase: "ready", me });
}
