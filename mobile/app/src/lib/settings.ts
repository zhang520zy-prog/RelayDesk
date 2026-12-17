// Local preferences — the ONLY data this app is allowed to persist
// (appearance, language, notification preferences). No session content,
// no API responses, no credentials.

import { Store } from "./store";

export type ThemeChoice = "system" | "light" | "dark";
export type LangChoice = "system" | "zh" | "en";

export interface NotificationPrefs {
  enabled: boolean;
  error: boolean;
  followupDone: boolean;
  taskDone: boolean;
}

export interface Prefs {
  theme: ThemeChoice;
  lang: LangChoice;
  notifications: NotificationPrefs;
}

const KEY = "rdm.prefs.v1";

const DEFAULTS: Prefs = {
  theme: "system",
  lang: "system",
  notifications: { enabled: false, error: true, followupDone: true, taskDone: true },
};

function load(): Prefs {
  try {
    const raw = localStorage.getItem(KEY);
    if (!raw) return DEFAULTS;
    const parsed = JSON.parse(raw) as Partial<Prefs>;
    return {
      theme: ["system", "light", "dark"].includes(parsed.theme ?? "") ? parsed.theme! : "system",
      lang: ["system", "zh", "en"].includes(parsed.lang ?? "") ? parsed.lang! : "system",
      notifications: { ...DEFAULTS.notifications, ...(parsed.notifications ?? {}) },
    };
  } catch {
    return DEFAULTS;
  }
}

function persist(prefs: Prefs): void {
  try {
    localStorage.setItem(KEY, JSON.stringify(prefs));
  } catch {
    // storage full/blocked — prefs just won't survive restart, acceptable
  }
}

export const prefsStore = new Store<Prefs>(load());

export function updatePrefs(fn: (prev: Prefs) => Prefs): void {
  prefsStore.update((prev) => {
    const next = fn(prev);
    persist(next);
    return next;
  });
}

// ---------- theme ----------

const media = window.matchMedia("(prefers-color-scheme: dark)");

export function resolvedTheme(choice: ThemeChoice): "light" | "dark" {
  if (choice === "system") return media.matches ? "dark" : "light";
  return choice;
}

export function applyTheme(choice: ThemeChoice): void {
  const resolved = resolvedTheme(choice);
  document.documentElement.dataset.theme = resolved;
  const meta = document.querySelector('meta[name="theme-color"]');
  if (meta) meta.setAttribute("content", resolved === "dark" ? "#101b18" : "#f4f8f7");
}

export function watchSystemTheme(choiceRef: () => ThemeChoice): () => void {
  const listener = () => applyTheme(choiceRef());
  media.addEventListener("change", listener);
  return () => media.removeEventListener("change", listener);
}
