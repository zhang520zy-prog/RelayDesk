import type { RelayTarget } from "@/lib/api/relay";

export type RelaySurface = "cli" | "desktop";
export type ClaudeWriteSurface = "cli" | "desktop" | "both";

const LAUNCH_SURFACE_KEY = "relaydesk.launchSurface";

/** 桌面端是否消费 RelayDesk 写入的中转配置。
 * Claude/Codex 桌面端可消费；Gemini/Grok 桌面端是独立消费端，不能作为
 * relay apply 后的有效启动面。 */
export function desktopConsumesRelayConfig(app: RelayTarget): boolean {
  return app === "claude" || app === "codex";
}

function readSurfaceMap(): Partial<Record<RelayTarget, RelaySurface>> {
  try {
    const raw = localStorage.getItem(LAUNCH_SURFACE_KEY);
    if (!raw) return {};
    const parsed = JSON.parse(raw) as Record<string, unknown>;
    return Object.fromEntries(
      Object.entries(parsed).filter(
        ([, value]) => value === "cli" || value === "desktop",
      ),
    ) as Partial<Record<RelayTarget, RelaySurface>>;
  } catch {
    return {};
  }
}

export function rememberLaunchSurface(app: RelayTarget, surface: RelaySurface) {
  try {
    localStorage.setItem(
      LAUNCH_SURFACE_KEY,
      JSON.stringify({ ...readSurfaceMap(), [app]: surface }),
    );
  } catch {
    // localStorage 不可用时不阻断启动动作。
  }
}

export function preferredLaunchSurface(
  app: RelayTarget,
  available: RelaySurface[],
): RelaySurface | null {
  if (!available.length) return null;
  const remembered = readSurfaceMap()[app];
  if (remembered && available.includes(remembered)) return remembered;
  // 保持既有默认：桌面端可用时桌面端为主，否则 CLI。
  return available.includes("desktop") ? "desktop" : available[0];
}

const CLAUDE_WRITE_SURFACE_KEY = "relaydesk.claudeWriteSurface";

export function readClaudeWriteSurface(): ClaudeWriteSurface {
  const value = localStorage.getItem(CLAUDE_WRITE_SURFACE_KEY);
  return value === "cli" || value === "desktop" || value === "both"
    ? value
    : "both";
}

export function rememberClaudeWriteSurface(surface: ClaudeWriteSurface) {
  try {
    localStorage.setItem(CLAUDE_WRITE_SURFACE_KEY, surface);
  } catch {
    // localStorage 不可用时退回默认 both。
  }
}
