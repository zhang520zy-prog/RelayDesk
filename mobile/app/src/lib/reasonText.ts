import i18n from "@/i18n";
import type { SessionStatus } from "./api/types";

/**
 * Server returns reason as code+params; ALL text is localized here.
 * Unknown codes fall back to a generic string — never crash, never leak raw code as UX copy.
 */
export function reasonText(status: SessionStatus): string {
  const code = status.reason.code;
  const params = (status.reason.params ?? {}) as Record<string, string | number>;
  const known = [
    "streaming",
    "upstream_error",
    "failover_in_progress",
    "process_alive_no_traffic",
    "idle",
    "no_signal",
    "override_fallback",
  ];
  if (!known.includes(code)) return i18n.t("reason.unknown");
  return i18n.t(`reason.${code}`, {
    status: params.httpStatus ?? params.status ?? "",
    from: params.from ?? "",
    to: params.to ?? "",
    minutes: params.minutes ?? "",
    model: params.model ?? "",
  });
}

export type BadgeTone = "danger" | "success" | "warning" | "muted";

export function statusTone(status: SessionStatus): BadgeTone {
  if (status.state === "error") return "danger";
  if (status.state === "running") return status.confidence === "low" ? "warning" : "success";
  if (status.state === "unknown") return "muted";
  return "muted";
}
