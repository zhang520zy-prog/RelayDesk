import { describe, expect, it } from "vitest";
import { groupMessages } from "@/components/MessageList";
import { formatProjectDir, formatTokens } from "@/lib/format";
import type { SessionMessage } from "@/lib/api/types";

function msg(id: string, role: SessionMessage["role"], ts = 0): SessionMessage {
  return { id, role, kind: role === "tool" ? "tool_call" : "text", content: "x", ts };
}

describe("groupMessages", () => {
  it("groups consecutive tool messages", () => {
    const items = groupMessages([
      msg("u1", "user", 1),
      msg("t1", "tool", 2),
      msg("t2", "tool", 3),
      msg("t3", "tool", 4),
      msg("a1", "assistant", 5),
    ]);
    expect(items).toHaveLength(3);
    expect(items[1].kind).toBe("toolGroup");
    if (items[1].kind === "toolGroup") expect(items[1].messages).toHaveLength(3);
  });

  it("a single tool message stays single", () => {
    const items = groupMessages([msg("u1", "user", 1), msg("t1", "tool", 2)]);
    expect(items[1].kind).toBe("single");
  });

  it("non-adjacent tool runs form separate groups", () => {
    const items = groupMessages([
      msg("t1", "tool", 1),
      msg("t2", "tool", 2),
      msg("a1", "assistant", 3),
      msg("t3", "tool", 4),
      msg("t4", "tool", 5),
    ]);
    expect(items.filter((i) => i.kind === "toolGroup")).toHaveLength(2);
  });
});

describe("formatProjectDir", () => {
  it("keeps only the last two segments", () => {
    expect(formatProjectDir("/Users/x/work/app")).toBe("…/work/app");
  });
  it("short paths pass through", () => {
    expect(formatProjectDir("/work")).toBe("work");
  });
});

describe("formatTokens", () => {
  it("formats small numbers plainly", () => {
    expect(formatTokens(800)).toBe("800 tok");
  });
  it("formats thousands with k", () => {
    expect(formatTokens(12400)).toBe("12.4k tok");
    expect(formatTokens(123400)).toBe("123k tok");
  });
});
