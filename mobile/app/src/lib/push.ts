// Web push subscription management.
// Notifications contain only type + session title (contract §2.6) — never content.
// Permission is only requested from a user tap in settings (never on first open).

import { transport } from "./api";

export function pushSupported(): boolean {
  return "serviceWorker" in navigator && "PushManager" in window;
}

export function pushPermission(): NotificationPermission | "unsupported" {
  if (!pushSupported()) return "unsupported";
  return Notification.permission;
}

function urlBase64ToUint8Array(base64String: string): Uint8Array {
  const padding = "=".repeat((4 - (base64String.length % 4)) % 4);
  const base64 = (base64String + padding).replace(/-/g, "+").replace(/_/g, "/");
  const raw = atob(base64);
  const out = new Uint8Array(raw.length);
  for (let i = 0; i < raw.length; i++) out[i] = raw.charCodeAt(i);
  return out;
}

export function eventsFromPrefs(prefs: { error: boolean; followupDone: boolean; taskDone: boolean }): string[] {
  const events: string[] = [];
  if (prefs.error) events.push("error");
  if (prefs.followupDone) events.push("followup_done");
  if (prefs.taskDone) events.push("task_done");
  return events;
}

/** returns true if subscription is live on the server */
export async function subscribePush(events: string[]): Promise<"ok" | "denied" | "unsupported"> {
  if (!pushSupported()) return "unsupported";
  const permission = await Notification.requestPermission();
  if (permission !== "granted") return "denied";

  const registration = await navigator.serviceWorker.ready;
  const { publicKey } = await transport.getPushKey();
  let subscription = await registration.pushManager.getSubscription();
  if (!subscription) {
    subscription = await registration.pushManager.subscribe({
      userVisibleOnly: true,
      applicationServerKey: urlBase64ToUint8Array(publicKey) as BufferSource,
    });
  }
  await transport.putPushSubscription(subscription.toJSON(), events);
  return "ok";
}

export async function updatePushEvents(events: string[]): Promise<void> {
  const registration = await navigator.serviceWorker.ready;
  const subscription = await registration.pushManager.getSubscription();
  if (!subscription) return;
  await transport.putPushSubscription(subscription.toJSON(), events);
}

export async function unsubscribePush(): Promise<void> {
  try {
    if (pushSupported()) {
      const registration = await navigator.serviceWorker.ready;
      const subscription = await registration.pushManager.getSubscription();
      await subscription?.unsubscribe();
    }
  } finally {
    await transport.deletePushSubscription().catch(() => undefined);
  }
}
