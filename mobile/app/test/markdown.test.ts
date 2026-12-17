import { describe, expect, it } from "vitest";
import { renderMarkdown } from "@/lib/markdown";

/** render and return a DOM container for inspection */
function render(source: string): HTMLElement {
  const el = document.createElement("div");
  el.innerHTML = renderMarkdown(source);
  return el;
}

describe("markdown sanitization (untrusted content)", () => {
  it("renders normal markdown", () => {
    const el = render("hello **world**\n\n- a\n- b");
    expect(el.querySelector("strong")?.textContent).toBe("world");
    expect(el.querySelectorAll("li")).toHaveLength(2);
  });

  it("script tags never survive", () => {
    const el = render('before <script>alert(1)</script> after');
    expect(el.querySelector("script")).toBeNull();
    expect(el.innerHTML).not.toContain("<script");
  });

  it("script tags in code blocks are escaped text, not executable", () => {
    const el = render("```html\n<script>alert(1)</script>\n```");
    expect(el.querySelector("script")).toBeNull();
    expect(el.querySelector("pre code")?.textContent).toContain("<script>");
  });

  it("event handler attributes never end up on any element", () => {
    const el = render('<a href="https://x.com" onclick="alert(1)">click</a>');
    // raw HTML is escaped, so no element exists at all; and even if a pipeline
    // regression ever lets markup through, no element may carry handlers.
    expect(el.querySelector("[onclick]")).toBeNull();
    expect(el.querySelector("[onerror]")).toBeNull();
    expect(el.querySelector("[onload]")).toBeNull();
  });

  it("raw HTML anchors do not become clickable elements", () => {
    const el = render('<a href="https://evil.example">click</a>');
    expect(el.querySelector('a[href="https://evil.example"]')).toBeNull();
  });

  it("javascript: links are inert", () => {
    const el = render("[x](javascript:alert(1))");
    const a = el.querySelector("a");
    expect(a?.getAttribute("href")).toBeNull();
  });

  it("data: links are inert", () => {
    const el = render("[x](data:text/html;base64,PHNjcmlwdD4=)");
    const a = el.querySelector("a");
    expect(a?.getAttribute("href")).toBeNull();
  });

  it("raw embedded HTML does not render as elements", () => {
    const el = render('<div class="evil">raw</div>\n\nnormal text');
    // the raw HTML must not become an actual div with the attacker class
    expect(el.querySelector(".evil")).toBeNull();
  });

  it("iframe/object/embed never survive", () => {
    const el = render('<iframe src="https://evil"></iframe><object data="x"></object><embed src="x">');
    expect(el.querySelector("iframe")).toBeNull();
    expect(el.querySelector("object")).toBeNull();
    expect(el.querySelector("embed")).toBeNull();
  });

  it("http/https links open in a new window with noopener", () => {
    const el = render("[ok](https://example.com)");
    const a = el.querySelector("a")!;
    expect(a.getAttribute("target")).toBe("_blank");
    expect(a.getAttribute("rel")).toContain("noopener");
    expect(a.getAttribute("href")).toBe("https://example.com");
  });

  it("form elements never survive", () => {
    const el = render('<form action="https://evil"><input type="text"></form>');
    expect(el.querySelector("form")).toBeNull();
    expect(el.querySelector("input")).toBeNull();
  });

  it("style tags never survive", () => {
    const el = render("<style>body{display:none}</style>");
    expect(el.querySelector("style")).toBeNull();
  });

  it("tables and code blocks still render (no over-sanitization)", () => {
    const el = render("| a | b |\n|---|---|\n| 1 | 2 |\n\n```ts\nconst x = 1;\n```");
    expect(el.querySelector("table")).not.toBeNull();
    expect(el.querySelector("pre code")?.textContent).toContain("const x = 1");
  });
});
