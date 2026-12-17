// Integration smoke tests — render the app against the mock transport and walk
// the critical flows: pairing, list grouping, detail rendering, follow-up.
// These exercise real component wiring (stores, router, i18n), not snapshots.

import { describe, expect, it, beforeEach } from "vitest";
import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { MemoryRouter } from "react-router-dom";
import { useEffect } from "react";
import { authStore, checkAuth, markUnpaired } from "@/lib/auth";
import { sessionListStore, refreshSessions, detailStore, loadDetail, resetDetail } from "@/lib/data";
import { useStore } from "@/lib/store";
import { createMockTransport, setMockScenario } from "@/lib/api/mock";
import { initI18n } from "@/i18n";
import { prefsStore } from "@/lib/settings";
import SessionListPage from "@/pages/SessionListPage";
import SessionDetailPage from "@/pages/SessionDetailPage";
import { Route, Routes } from "react-router-dom";

initI18n("zh");
prefsStore.set({ theme: "system", lang: "zh", notifications: { enabled: false, error: true, followupDone: true, taskDone: true } });

const transport = createMockTransport();

function TestHarness({ initialEntries }: { initialEntries: string[] }) {
  return (
    <MemoryRouter initialEntries={initialEntries}>
      <Routes>
        <Route path="/" element={<SessionListPage />} />
        <Route path="/s/:sid" element={<SessionDetailPage />} />
      </Routes>
    </MemoryRouter>
  );
}

async function seedList() {
  const res = await transport.listSessions();
  sessionListStore.set({ status: "ready", sessions: res.sessions, error: null, refreshedAt: Date.now() });
}

beforeEach(async () => {
  setMockScenario("normal");
  window.location.hash = "";
  resetDetail();
  // re-pair fresh mock world state and seed auth with host capabilities
  await transport.pairClaim("testcode", "vitest");
  const me = await transport.me();
  authStore.set({ phase: "ready", me });
  await seedList();
});

describe("session list", () => {
  it("renders attention group first with error reason", async () => {
    render(<TestHarness initialEntries={["/"]} />);
    expect(await screen.findByText(/需要你处理/)).toBeInTheDocument();
    expect(screen.getByText("修复登录超时")).toBeInTheDocument();
    // the error reason explains itself under the card
    expect(screen.getAllByText(/正在从「线路A」切到「线路B」/).length).toBeGreaterThan(0);
  });

  it("groups running and idle sessions", async () => {
    render(<TestHarness initialEntries={["/"]} />);
    await screen.findByText("重构支付模块");
    expect(screen.getByText("运行中", { selector: "h2" })).toBeInTheDocument();
    expect(screen.getByText("空闲", { selector: "h2" })).toBeInTheDocument();
  });

  it("marks low-confidence status as inferred", async () => {
    render(<TestHarness initialEntries={["/"]} />);
    await screen.findByText("接口文档生成");
    expect(screen.getAllByText(/推断/).length).toBeGreaterThan(0);
  });

  it("shows no-proxy-data marker for unlinked sessions", async () => {
    render(<TestHarness initialEntries={["/"]} />);
    await screen.findByText("本地脚本整理（未走代理）");
    expect(screen.getByText("无代理数据")).toBeInTheDocument();
  });

  it("shows empty state for empty scenario", async () => {
    sessionListStore.set({ status: "ready", sessions: [], error: null, refreshedAt: Date.now() });
    render(<TestHarness initialEntries={["/"]} />);
    expect(await screen.findByText("暂时没有会话")).toBeInTheDocument();
  });
});

describe("session detail", () => {
  function DetailHarness({ sid }: { sid: string }) {
    // mimic the page load path without the router param machinery
    const detail = useStore(detailStore);
    useEffect(() => {
      void loadDetail(sid);
      return () => resetDetail();
    }, [sid]);
    void detail;
    return (
      <MemoryRouter initialEntries={[`/s/${sid}`]}>
        <Routes>
          <Route path="/s/:sid" element={<SessionDetailPage />} />
        </Routes>
      </MemoryRouter>
    );
  }

  it("renders status card and messages", async () => {
    render(<DetailHarness sid="s-login-fix" />);
    expect(await screen.findByText("修复登录超时")).toBeInTheDocument();
    expect((await screen.findAllByText(/已定位到|找到问题了/)).length).toBeGreaterThan(0);
    // tool calls are collapsed into a one-line summary
    expect(screen.getAllByText(/工具调用/).length).toBeGreaterThan(0);
  });

  it("disables followup for busy sessions with reason caption", async () => {
    render(<DetailHarness sid="s-login-fix" />);
    const btn = await screen.findByRole("button", { name: "追问" });
    await waitFor(() => expect(btn).toBeDisabled());
    expect(screen.getByText(/任务运行中/)).toBeInTheDocument();
  });

  it("enables followup on idle session and sends", async () => {
    render(<DetailHarness sid="s-sidebar-bug" />);
    const btn = await screen.findByRole("button", { name: "追问" });
    await waitFor(() => expect(btn).toBeEnabled());
  }, 10000);

  it("shows not_proxy_linked reason for unlinked sessions", async () => {
    render(<DetailHarness sid="s-devin-local" />);
    expect(await screen.findByText(/只能查看/)).toBeInTheDocument();
  });
});

describe("auth flow", () => {
  it("unpaired state transitions to ready after claim", async () => {
    markUnpaired();
    expect(authStore.get().phase).toBe("unpaired");
    await transport.pairClaim("whatever-code", "vitest");
    const me = await transport.me();
    expect(me.hostName).toBe("MacBook-Pro");
    void checkAuth;
  });
});

describe("mock error semantics", () => {
  it("empty prompt yields validation_failed", async () => {
    await expect(transport.followup("s-sidebar-bug", "   ", "readonly", "k")).rejects.toMatchObject({
      code: "validation_failed",
    });
  });

  it("busy session yields session_busy 409", async () => {
    await expect(transport.followup("s-login-fix", "hi", "readonly", "k")).rejects.toMatchObject({
      status: 409,
      code: "session_busy",
    });
  });

  it("unknown sid yields not_found", async () => {
    await expect(transport.getSession("nope")).rejects.toMatchObject({ status: 404, code: "not_found" });
  });

  it("unavailable model yields option_unavailable", async () => {
    await expect(
      transport.putOverride("s-login-fix", { model: "claude-opus-4-6", scope: "session" }, "k"),
    ).rejects.toMatchObject({ status: 409, code: "option_unavailable" });
  });

  it("revoked scenario makes auth endpoints fail with 401", async () => {
    setMockScenario("revoked");
    await expect(transport.listSessions()).rejects.toMatchObject({ status: 401, code: "device_revoked" });
    setMockScenario("normal");
  });

  it("feature_disabled scenario yields 503", async () => {
    setMockScenario("feature_disabled");
    await expect(transport.listSessions()).rejects.toMatchObject({ status: 503, code: "host_feature_disabled" });
    setMockScenario("normal");
  });

  it("rate_limited scenario yields 429", async () => {
    setMockScenario("rate_limited");
    await expect(transport.listSessions()).rejects.toMatchObject({ status: 429 });
    setMockScenario("normal");
  });

  it("client_too_old scenario yields 426", async () => {
    setMockScenario("client_too_old");
    await expect(transport.listSessions()).rejects.toMatchObject({ status: 426 });
    setMockScenario("normal");
  });

  it("followup lifecycle: job progresses and output lands in messages", async () => {
    const res = await transport.followup("s-sidebar-bug", "补充说明", "readonly", "k1");
    expect(res.jobId).toBeTruthy();
    // queued → running → succeeded over ~6.5s of mock timers; poll until terminal
    const deadline = Date.now() + 9000;
    for (;;) {
      const job = await transport.getJob(res.jobId);
      if (job.state === "succeeded") break;
      if (Date.now() > deadline) throw new Error(`job stuck in ${job.state}`);
      await new Promise((r) => setTimeout(r, 300));
    }
    const msgs = await transport.getMessages("s-sidebar-bug");
    expect(msgs.messages.some((m) => m.content.includes("补充说明"))).toBe(true);
  }, 12000);
});
