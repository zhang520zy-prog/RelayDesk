import { useMemo } from "react";
import { renderMarkdown } from "@/lib/markdown";

/**
 * Renders UNTRUSTED markdown. The pipeline escapes raw HTML and sanitizes
 * output (see lib/markdown.ts); never bypass this component for message content.
 */
export function Markdown({ source, className }: { source: string; className?: string }) {
  const html = useMemo(() => renderMarkdown(source), [source]);
  return (
    <div
      className={`rdm-md ${className ?? ""}`}
      // eslint-disable-next-line react/no-danger
      dangerouslySetInnerHTML={{ __html: html }}
    />
  );
}
