import { act, renderHook } from "@testing-library/react";
import { describe, expect, it, vi, beforeEach } from "vitest";
import { relayApi, type RelayAccountInfo } from "@/lib/api/relay";
import { useRelayApply } from "@/relaydesk/state/useRelayApply";

function makeAccount(): RelayAccountInfo {
  return {
    baseUrl: "https://relay.example.test",
    username: "demo",
    quota: 1,
    usedQuota: 0,
    group: "standard",
    groupTargets: {},
    updatedAt: 1,
    applyApps: { claude: true, codex: true, gemini: false, grok: false },
  } as RelayAccountInfo;
}

function setup(accountOverride?: Partial<RelayAccountInfo>) {
  const applied = vi.fn().mockResolvedValue(undefined);
  const generation = { current: 1 };
  const onError = vi.fn().mockReturnValue("genericError");
  const utils = renderHook(() =>
    useRelayApply(
      { ...makeAccount(), ...accountOverride },
      applied,
      onError,
      generation,
    ),
  );
  return { applied, generation, onError, ...utils };
}

describe("useRelayApply session-refresh auto-retry", () => {
  beforeEach(() => {
    vi.restoreAllMocks();
  });

  it("retries once silently when the first attempt hits session_refresh_pending", async () => {
    // 首次 401 pending（JWT 到期）→ 后台续期完成后应自动重试成功，
    // 用户看到的不是"应用失败"而是稍慢的成功。
    vi.spyOn(relayApi, "applyModel")
      .mockRejectedValueOnce(new Error("relay.session_refresh_pending"))
      .mockResolvedValueOnce([{ app: "codex", ok: true }]);
    const { result } = setup();
    await act(async () =>
      result.current.apply("standard", "sample-model", "codex"),
    );
    expect(relayApi.applyModel).toHaveBeenCalledTimes(2);
    expect(result.current.report?.phase).toBe("success");
    expect(result.current.report?.error).toBeUndefined();
    // 重试使用新的 operationId，避免与失败尝试的进度事件串线
    expect(result.current.report?.operationId).toBeTruthy();
  }, 10000);

  it("does not fall back to inferred or all targets for a disabled group", async () => {
    const applySpy = vi.spyOn(relayApi, "applyModel").mockResolvedValue([]);
    const { result } = setup({
      groupTargets: { standard: "disabled" },
    });
    await act(async () => result.current.apply("standard", "sample-model"));
    expect(applySpy).not.toHaveBeenCalled();
    expect(result.current.notice).toBe("groupApplyDisabled");
  });

  it("does not retry non-pending errors", async () => {
    vi.spyOn(relayApi, "applyModel").mockRejectedValueOnce(
      new Error("relay.network"),
    );
    const { result } = setup();
    await act(async () =>
      result.current.apply("standard", "sample-model", "codex"),
    );
    expect(relayApi.applyModel).toHaveBeenCalledTimes(1);
    expect(result.current.report?.phase).toBe("failed");
  });

  it("surfaces failure when the retry also hits pending", async () => {
    vi.spyOn(relayApi, "applyModel")
      .mockRejectedValueOnce(new Error("relay.session_refresh_pending"))
      .mockRejectedValueOnce(new Error("relay.session_refresh_pending"));
    const { result } = setup();
    await act(async () =>
      result.current.apply("standard", "sample-model", "codex"),
    );
    expect(relayApi.applyModel).toHaveBeenCalledTimes(2);
    expect(result.current.report?.phase).toBe("failed");
    expect(result.current.report?.error).toBe("sessionRefreshPending");
  }, 10000);
});
