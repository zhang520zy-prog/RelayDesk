// Untrusted-content rendering pipeline.
//
// Session message content is UNTRUSTED: it is model/tool output and must never
// execute anything in this page. Two independent layers:
//
// 1. marked — raw HTML tokens in the source are escaped, not passed through,
//    so embedded HTML in model output renders as visible text.
// 2. DOMPurify — strict tag/attribute allowlist; strips scripts, event
//    handler attributes, javascript:/data: URLs; links forced to open in a
//    new window with noopener.

import { marked } from "marked";
import DOMPurify from "dompurify";

function escapeHtml(s: string): string {
  return s
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;");
}

let configured = false;

function configure(): void {
  if (configured) return;
  configured = true;

  marked.use({
    breaks: true,
    renderer: {
      // marked v15+ passes token objects; handle both shapes defensively.
      html(token: unknown): string {
        const raw =
          typeof token === "string" ? token : ((token as { text?: string })?.text ?? "");
        return escapeHtml(raw);
      },
    },
  });

  DOMPurify.addHook("afterSanitizeAttributes", (node) => {
    if (node.tagName === "A") {
      const href = node.getAttribute("href") ?? "";
      if (!/^https?:\/\//i.test(href)) {
        // only http/https links survive; anything else becomes inert text-ish link
        node.removeAttribute("href");
      } else {
        node.setAttribute("target", "_blank");
        node.setAttribute("rel", "noopener noreferrer");
      }
    }
  });
}

const ALLOWED_TAGS = [
  "p", "h1", "h2", "h3", "h4", "h5", "h6",
  "ul", "ol", "li", "blockquote",
  "code", "pre", "em", "strong", "del",
  "a", "hr", "br",
  "table", "thead", "tbody", "tr", "th", "td",
  "img",
];

const ALLOWED_ATTR = ["href", "title", "target", "rel", "alt", "colspan", "rowspan"];

export function renderMarkdown(source: string): string {
  configure();
  const rawHtml = marked.parse(source, { async: false });
  return DOMPurify.sanitize(rawHtml, {
    ALLOWED_TAGS,
    ALLOWED_ATTR,
    ALLOW_DATA_ATTR: false,
  });
}
