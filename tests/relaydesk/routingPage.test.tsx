import type { ReactNode } from "react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { http, HttpResponse } from "msw";
import i18n from "i18next";
import { server } from "../msw/server";
import { installRelayTranslations } from "@/relaydesk/i18n";
import { RoutingPage } from "@/relaydesk/routing/RoutingPage";
import type { RoutingView } from "@/lib/api/relay";

const post = (cmd: string, fn: Parameters<typeof http.post>[1]) =>
  http.post(`http://tauri.local/${cmd}`, fn);

function wrapper({ children }: { children: ReactNode }) {
  const client = new QueryClient({
    defaultOptions: { queries: { retry: false, gcTime: 0 } },
  });
  return <QueryClientProvider client={client}>{children}</QueryClientProvider>;
}

const claudeView: RoutingView = {
  strategy: "order",
  failoverEnabled: true,
  strategyActive: true,
  candidates: [
    {
      providerId: "p1",
      providerName: "P-One",
      circuit: "closed",

      todayRequests: 3,
      avgLatencyMs: 120,
      successRate: 0.97,
      weight: 1,
      isCurrent: true,
    },
    {
      providerId: "p2",
      providerName: "P-Two",
      circuit: "closed",

      todayRequests: 0,
      avgLatencyMs: null,
      successRate: null,
      weight: 1,
      isCurrent: false,
    },
  ],
  recentRequests: [
    {
      providerId: "p1",
      providerName: "P-One",
      requestModel: "claude-sonnet-4-5",
      upstreamModel: "claude-sonnet-4-5",
      statusCode: 200,
      durationMs: 9500,
      createdAt: 1_763_700_000,
    },
    {
      providerId: "p2",
      providerName: "P-Two",
      requestModel: "claude-haiku-4-5",
      statusCode: 429,
      errorMessage: "rate limited",
      durationMs: 300,
      createdAt: 1_763_699_000,
    },
  ],
};

const emptyView: RoutingView = {
  strategy: "order",
  failoverEnabled: false,
  strategyActive: false,
  candidates: [],
  takenOver: false,
};

let calls: { cmd: string; body: unknown }[];

beforeEach(async () => {
  installRelayTranslations();
  await i18n.changeLanguage("zh");
  // 点击 tab 会写 localStorage["relaydesk.routingApp"]——不清理会让
  // 后续用例从残留 tab 打开，造成级联失败
  localStorage.removeItem("relaydesk.routingApp");
  calls = [];
  server.use(
    post("get_routing_view", async ({ request }) => {
      const { appType } = (await request.json()) as { appType: string };
      return HttpResponse.json(appType === "claude" ? claudeView : emptyView);
    }),
    post("get_available_providers_for_failover", async ({ request }) => {
      const { appType } = (await request.json()) as { appType: string };
      return HttpResponse.json(
        appType === "claude" ? [{ id: "p3", name: "P-Three" }] : [],
      );
    }),
    post("get_auto_failover_enabled", async ({ request }) => {
      const { appType } = (await request.json()) as { appType: string };
      return HttpResponse.json(appType === "claude");
    }),
    post("set_auto_failover_enabled", async ({ request }) => {
      calls.push({
        cmd: "set_auto_failover_enabled",
        body: await request.json(),
      });
      return HttpResponse.json(null);
    }),
    post("set_proxy_takeover_for_app", async ({ request }) => {
      calls.push({
        cmd: "set_proxy_takeover_for_app",
        body: await request.json(),
      });
      return HttpResponse.json(null);
    }),
    post("set_failover_paused", async ({ request }) => {
      calls.push({ cmd: "set_failover_paused", body: await request.json() });
      return HttpResponse.json(null);
    }),
    post("add_to_failover_queue", async ({ request }) => {
      calls.push({ cmd: "add_to_failover_queue", body: await request.json() });
      return HttpResponse.json(true);
    }),
    post("remove_from_failover_queue", async ({ request }) => {
      calls.push({
        cmd: "remove_from_failover_queue",
        body: await request.json(),
      });
      return HttpResponse.json(true);
    }),
    post("update_providers_sort_order", async ({ request }) => {
      calls.push({
        cmd: "update_providers_sort_order",
        body: await request.json(),
      });
      return HttpResponse.json(true);
    }),
    post("get_decider_config", () => HttpResponse.json(null)),
  );
});

describe("RoutingPage queue management", () => {
  // R1：页面没有路由勾选条——接管 + ≥2 条启用线路自动生效
  it("routing_page_has_no_enable_strip", async () => {
    render(<RoutingPage />, { wrapper });
    await screen.findByText(/自动切换中/);
    expect(
      screen.queryByRole("checkbox", { name: "Claude" }),
    ).not.toBeInTheDocument();
    expect(document.querySelector(".rd-enable-strip")).toBeNull();
    expect(screen.queryByText("启用路由")).not.toBeInTheDocument();
  });

  // R1：未接管应用显示一行说明 + 接管入口；点击走一键接管命令
  it("untaken app shows one-line notice with takeover entry", async () => {
    const untaken: RoutingView = {
      strategy: "order",
      failoverEnabled: false,
      takenOver: false,
      strategyActive: false,
      candidates: [],
    };
    server.use(
      post("get_routing_view", async ({ request }) => {
        const { appType } = (await request.json()) as { appType: string };
        // 其他应用无流量：避免「首访自动选有流量应用」把面板切走
        return HttpResponse.json(appType === "codex" ? untaken : emptyView);
      }),
    );
    const user = userEvent.setup();
    render(<RoutingPage />, { wrapper });
    // 默认显示 Claude 面板——先切到 ChatGPT（codex）tab 再断言
    await user.click(await screen.findByRole("tab", { name: /ChatGPT/ }));
    expect(
      await screen.findByText(/ChatGPT 未经 RelayDesk 转发/),
    ).toBeInTheDocument();
    const btn = screen.getByRole("button", { name: "启用 RelayDesk 转发" });
    await user.click(btn);
    await waitFor(() =>
      expect(calls.some((c) => c.cmd === "set_auto_failover_enabled")).toBe(
        true,
      ),
    );
    expect(
      calls.find((c) => c.cmd === "set_auto_failover_enabled")!.body,
    ).toMatchObject({ appType: "codex", enabled: true });
  });

  it("taken-over app can disable routing and restores live takeover", async () => {
    const taken: RoutingView = {
      strategy: "order",
      failoverEnabled: true,
      takenOver: true,
      strategyActive: true,
      candidates: [],
    };
    server.use(
      post("get_routing_view", async ({ request }) => {
        const { appType } = (await request.json()) as { appType: string };
        return HttpResponse.json(appType === "codex" ? taken : emptyView);
      }),
    );
    const user = userEvent.setup();
    render(<RoutingPage />, { wrapper });
    await user.click(await screen.findByRole("tab", { name: /ChatGPT/ }));
    await user.click(await screen.findByRole("button", { name: "关闭路由" }));
    await waitFor(() => expect(calls).toHaveLength(2));
    expect(calls.map((c) => c.cmd)).toEqual([
      "set_auto_failover_enabled",
      "set_proxy_takeover_for_app",
    ]);
    expect(calls[0].body).toMatchObject({ appType: "codex", enabled: false });
    expect(calls[1].body).toMatchObject({ appType: "codex", enabled: false });
  });

  it("adds an available provider to the queue", async () => {
    const user = userEvent.setup();
    render(<RoutingPage />, { wrapper });
    const add = await screen.findByRole("combobox", { name: "＋ 添加线路" });
    await user.selectOptions(add, "p3");
    await waitFor(() => expect(calls).toHaveLength(1));
    expect(calls[0].body).toMatchObject({
      appType: "claude",
      providerId: "p3",
    });
  });

  it("removes a queued provider and reorders via sort order updates", async () => {
    const user = userEvent.setup();
    render(<RoutingPage />, { wrapper });
    await user.click(
      (await screen.findAllByRole("button", { name: "调整顺序" }))[0],
    );
    await user.click(
      await screen.findByRole("button", { name: "P-Two 停用该线路" }),
    );
    await user.click(await screen.findByRole("button", { name: "P-One 下移" }));
    await waitFor(() => expect(calls).toHaveLength(2));
    expect(calls[0].body).toMatchObject({
      appType: "claude",
      providerId: "p2",
    });
    expect(calls[1].body).toMatchObject({ app: "claude" });
    expect(
      (calls[1].body as { updates: { id: string; sortIndex: number }[] })
        .updates,
    ).toEqual([
      { id: "p2", sortIndex: 1 },
      { id: "p1", sortIndex: 2 },
    ]);
  });

  it("shows the backend error when takeover is rejected", async () => {
    const untaken: RoutingView = {
      strategy: "order",
      failoverEnabled: false,
      takenOver: false,
      strategyActive: false,
      candidates: [],
    };
    server.use(
      post("get_routing_view", async ({ request }) => {
        const { appType } = (await request.json()) as { appType: string };
        // 其他应用无流量：自动选中不会把面板从 claude 切走
        return HttpResponse.json(appType === "claude" ? untaken : emptyView);
      }),
      post("set_auto_failover_enabled", () =>
        HttpResponse.json("Claude 配置文件不存在，无法接管", {
          status: 500,
        }),
      ),
    );
    const user = userEvent.setup();
    render(<RoutingPage />, { wrapper });
    // R1：claude 是默认 tab，takenOver=false 时直接在当前面板看到接管按钮
    await user.click(
      await screen.findByRole("button", { name: "启用 RelayDesk 转发" }),
    );
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "Claude 配置文件不存在",
    );
  });

  // R1：高级区「暂停自动切换」是唯一保留的手动开关
  it("pauses auto-switching from the advanced checkbox", async () => {
    const user = userEvent.setup();
    render(<RoutingPage />, { wrapper });
    await screen.findByText(/自动切换中/);
    const boxes = screen.getAllByRole("checkbox", {
      name: "暂停自动切换",
    });
    await user.click(boxes[0]);
    await waitFor(() =>
      expect(calls.some((c) => c.cmd === "set_failover_paused")).toBe(true),
    );
    expect(
      calls.find((c) => c.cmd === "set_failover_paused")!.body,
    ).toMatchObject({ appType: "claude", paused: true });
  });

  it("shows paused status when failoverPaused is set", async () => {
    server.use(
      post("get_routing_view", async ({ request }) => {
        const { appType } = (await request.json()) as { appType: string };
        return HttpResponse.json(
          appType === "claude"
            ? {
                ...claudeView,
                failoverEnabled: false,
                failoverPaused: true,
                enabledLanes: 2,
              }
            : emptyView,
        );
      }),
    );
    render(<RoutingPage />, { wrapper });
    expect(
      await screen.findByText(/已暂停 · 固定走当前线路/),
    ).toBeInTheDocument();
  });

  it("shows an activation status line when failover is on", async () => {
    render(<RoutingPage />, { wrapper });
    // claudeView：failover 开、p1 今日 3 次 → 激活态 + 展开线路数 2
    expect(
      await screen.findByText(/自动切换中 · 2 条线路 · 今日 3 次/),
    ).toBeInTheDocument();
  });

  it("shows waiting state when failover is on with no traffic", async () => {
    server.use(
      post("get_routing_view", async () =>
        HttpResponse.json({ ...claudeView, candidates: [] }),
      ),
    );
    render(<RoutingPage />, { wrapper });
    // mock 对所有应用卡生效，多张卡渲染同一状态行
    const rows = await screen.findAllByText(/自动切换中 · 0 条线路/);
    expect(rows.length).toBeGreaterThan(0);
  });

  it("replays recent requests with lane, status and duration", async () => {
    render(<RoutingPage />, { wrapper });
    expect(await screen.findByText("claude-sonnet-4-5")).toBeInTheDocument();
    // P-One 同时出现在线路 chips、队列行与最近请求行
    expect(screen.getAllByText("P-One").length).toBeGreaterThan(0);
    expect(screen.getByText("429")).toBeInTheDocument();
    expect(screen.getByText("9.5s")).toBeInTheDocument();
  });

  it("lanes_fold_at_three_per_relay", async () => {
    server.use(
      post("get_routing_view", async ({ request }) => {
        const { appType } = (await request.json()) as { appType: string };
        if (appType !== "claude") return HttpResponse.json(emptyView);
        const lane = (suffix: string, rest?: number) => ({
          providerId: `universal-claude-relay-standard${suffix}`,
          providerName: `中转站 · standard${suffix}`,
          circuit: "closed",
          todayRequests: 0,
          avgLatencyMs: null,
          successRate: null,
          weight: 1,
          isCurrent: false,
          ...(rest != null
            ? { restUntilEpoch: rest, restClass: "RateLimit" }
            : {}),
        });
        return HttpResponse.json({
          ...claudeView,
          enabledLanes: 3,
          candidates: [lane("", 4_000_000_000), lane("-k2"), lane("-k3")],
        });
      }),
    );
    render(<RoutingPage />, { wrapper });
    // 3 条同站线路折叠为一行：站名 · 3 条，2 可用 1 休息
    const fold = await screen.findByText(/standard · 3 条，2 可用 1 休息/);
    await userEvent.setup().click(fold);
    expect(await screen.findByText("中转站 · standard-k2")).toBeInTheDocument();
  });

  it("rest_reason_inline", async () => {
    server.use(
      post("get_routing_view", async ({ request }) => {
        const { appType } = (await request.json()) as { appType: string };
        if (appType !== "claude") return HttpResponse.json(emptyView);
        return HttpResponse.json({
          ...claudeView,
          candidates: [
            claudeView.candidates[0],
            {
              ...claudeView.candidates[1],
              restUntilEpoch: 4_000_000_000,
              restClass: "RateLimit",
            },
          ],
        });
      }),
    );
    render(<RoutingPage />, { wrapper });
    // 休息原因 + 截止时间直接呈现在线路行上，不藏悬停
    expect(
      await screen.findByText(/休息至 .*（触发限流）/),
    ).toBeInTheDocument();
  });

  // R1：自动切换关闭（仅剩 1 条启用线路）时显示说明行，卡片照常渲染
  it("shows auto-off notice when only one lane is enabled", async () => {
    server.use(
      post("get_routing_view", async ({ request }) => {
        const { appType } = (await request.json()) as { appType: string };
        return HttpResponse.json(
          appType === "claude"
            ? {
                ...claudeView,
                failoverEnabled: false,
                enabledLanes: 1,
                candidates: [{ ...claudeView.candidates[0], isCurrent: true }],
                recentRequests: [],
                latestAttempt: undefined,
              }
            : { ...emptyView, takenOver: false },
        );
      }),
    );
    render(<RoutingPage />, { wrapper });
    expect(
      await screen.findByText(/只有 1 条线路，自动切换已关闭/),
    ).toBeInTheDocument();
  });

  // R1：每个应用一个 tab；未接管应用切过去有一行说明 + 接管入口
  it("renders a tab for every routed app", async () => {
    server.use(
      post("get_routing_view", async ({ request }) => {
        const { appType } = (await request.json()) as { appType: string };
        return HttpResponse.json(
          appType === "claude"
            ? claudeView
            : { ...emptyView, takenOver: false },
        );
      }),
    );
    const user = userEvent.setup();
    render(<RoutingPage />, { wrapper });
    const tabs = await screen.findAllByRole("tab");
    expect(tabs.length).toBe(4);
    // 未接管应用（codex）切过去：一行说明 + 接管入口
    await user.click(screen.getByRole("tab", { name: /ChatGPT/ }));
    expect(await screen.findByText(/未经 RelayDesk 转发/)).toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: "启用 RelayDesk 转发" }),
    ).toBeInTheDocument();
  });

  it("routing_card_sections_collapsible", async () => {
    render(<RoutingPage />, { wrapper });
    const status = await screen.findByText(/自动切换中 · 2 条线路/);
    const card = status.closest("section")!;
    const secs = Array.from(
      card.querySelectorAll("details.rd-sec"),
    ) as HTMLDetailsElement[];
    expect(secs.length).toBe(4);
    const bySummary = (name: RegExp) =>
      secs.find((d) =>
        name.test(d.querySelector("summary")?.textContent ?? ""),
      );
    // 最近请求 + 线路默认展开；分组 + 高级默认折叠
    expect(bySummary(/最近请求/)?.open).toBe(true);
    expect(bySummary(/线路（2）/)?.open).toBe(true);
    expect(bySummary(/路由分组/)?.open).toBe(false);
    expect(bySummary(/高级/)?.open).toBe(false);
  });

  it("group_list_shows_user_groups_only", async () => {
    server.use(
      post("list_route_pools", async ({ request }) => {
        const { appType } = (await request.json()) as { appType: string };
        return HttpResponse.json(
          appType === "claude"
            ? [
                {
                  id: "pool-1",
                  name: "主力",
                  strategy: "order",
                  members: [{ id: "lane-a", name: "Lane A" }],
                  models: [],
                  inQueue: false,
                },
              ]
            : [],
        );
      }),
    );
    render(<RoutingPage />, { wrapper });
    // 只列用户创建的分组；不存在任何 auto/* 派生组
    expect(await screen.findByText("主力")).toBeInTheDocument();
    expect(screen.queryByText(/auto\//)).not.toBeInTheDocument();
    expect(screen.queryByText(/rd\/auto/)).not.toBeInTheDocument();
  });

  it("no_rule_line_without_rules", async () => {
    server.use(
      post("list_route_pools", async ({ request }) => {
        const { appType } = (await request.json()) as { appType: string };
        return HttpResponse.json(
          appType === "claude"
            ? [
                {
                  id: "pool-1",
                  name: "主力",
                  strategy: "order",
                  members: [{ id: "lane-a", name: "Lane A" }],
                  models: [],
                  inQueue: false,
                },
              ]
            : [],
        );
      }),
    );
    render(<RoutingPage />, { wrapper });
    expect(await screen.findByText("主力")).toBeInTheDocument();
    expect(screen.queryByText(/没有规则/)).not.toBeInTheDocument();
  });

  it("lane_count_counts_real_lanes", async () => {
    // U1：3 条真实线路 + 1 个 3 成员分组 → "线路 3 条"（不累加成员数）
    server.use(
      post("get_routing_view", async ({ request }) => {
        const { appType } = (await request.json()) as { appType: string };
        if (appType !== "claude") return HttpResponse.json(emptyView);
        return HttpResponse.json({
          ...claudeView,
          candidates: [
            ...claudeView.candidates,
            {
              ...claudeView.candidates[0],
              providerId: "p3",
              providerName: "P-Three",
              isCurrent: false,
            },
            {
              providerId: "pool-1",
              providerName: "分组 1",
              circuit: "closed",
              todayRequests: 0,
              avgLatencyMs: null,
              successRate: null,
              weight: 1,
              isCurrent: false,
              poolStrategy: "order",
              poolMembers: [
                { id: "p1", name: "P-One" },
                { id: "p2", name: "P-Two" },
                { id: "p3", name: "P-Three" },
              ],
            },
          ],
        });
      }),
    );
    render(<RoutingPage />, { wrapper });
    expect(
      await screen.findByText(/自动切换中 · 3 条线路/),
    ).toBeInTheDocument();
  });

  it("edits a pool's model filter and sends sanitized patterns", async () => {
    server.use(
      post("list_route_pools", async ({ request }) => {
        const { appType } = (await request.json()) as { appType: string };
        return HttpResponse.json(
          appType === "claude"
            ? [
                {
                  id: "pool-1",
                  name: "主力",
                  strategy: "order",
                  members: [{ id: "lane-a", name: "Lane A" }],
                  models: ["claude-sonnet*"],
                  inQueue: true,
                },
              ]
            : [],
        );
      }),
      post("update_route_pool", async ({ request }) => {
        calls.push({ cmd: "update_route_pool", body: await request.json() });
        return HttpResponse.json(null);
      }),
    );
    const user = userEvent.setup();
    render(<RoutingPage />, { wrapper });

    // 锁定态：模型过滤以只读文本呈现
    expect(
      await screen.findByText("模型过滤 claude-sonnet*"),
    ).toBeInTheDocument();

    await user.click(await screen.findByRole("button", { name: "编辑" }));
    const input = await screen.findByRole("textbox", { name: "模型过滤" });
    await user.clear(input);
    await user.type(input, "GPT-5*,  claude-haiku");
    await user.tab(); // blur 触发保存

    await waitFor(() => expect(calls).toHaveLength(1));
    expect(calls[0].body).toMatchObject({
      appType: "claude",
      poolId: "pool-1",
      models: ["gpt-5*", "claude-haiku"],
    });
  });

  it("shows pool member chain and rule lines in the locked card (§3.7.2)", async () => {
    server.use(
      post("list_route_pools", async ({ request }) => {
        const { appType } = (await request.json()) as { appType: string };
        return HttpResponse.json(
          appType === "claude"
            ? [
                {
                  id: "pool-1",
                  name: "难题给强模型",
                  strategy: "order",
                  members: [
                    { id: "lane-a", name: "Lane A", model: "gpt-6.1-sol" },
                    { id: "lane-b", name: "Lane B", model: "gpt-5.6-luna" },
                  ],
                  models: [],
                  rules: [
                    {
                      useLane: "lane-b",
                      useModel: "gpt-5.6-luna",
                      compact: true,
                    },
                  ],
                  inQueue: true,
                },
              ]
            : [],
        );
      }),
    );
    render(<RoutingPage />, { wrapper });
    // 成员链 "Lane A·gpt-6.1-sol → Lane B·gpt-5.6-luna"（渲染为一条文本）
    expect(
      await screen.findByText(/Lane A·gpt-6\.1-sol → Lane B·gpt-5\.6-luna/),
    ).toBeInTheDocument();
    // 规则行："压缩对话时 → Lane B·gpt-5.6-luna"
    expect(
      screen.getByText(/压缩对话时 → Lane B·gpt-5\.6-luna/),
    ).toBeInTheDocument();
  });

  it("expands a recent request into the four routing steps (§3.7.6)", async () => {
    server.use(
      post("get_routing_view", async ({ request }) => {
        const { appType } = (await request.json()) as { appType: string };
        if (appType !== "claude") return HttpResponse.json(emptyView);
        return HttpResponse.json({
          ...claudeView,
          recentRequests: [
            {
              providerId: "p1",
              providerName: "P-One",
              requestModel: "claude-sonnet-4-5",
              upstreamModel: "claude-sonnet-4-5",
              statusCode: 200,
              durationMs: 9500,
              createdAt: 1_763_700_000,
              routeWhy: "命中规则：压缩对话时",
            },
          ],
        });
      }),
    );
    const user = userEvent.setup();
    render(<RoutingPage />, { wrapper });
    await user.click(
      await screen.findByRole("button", { name: "这次请求是怎么路由的" }),
    );
    expect(
      screen.getByText(/请求 claude-sonnet-4-5 → P-One/),
    ).toBeInTheDocument();
    expect(screen.getByText(/规则：命中规则：压缩对话时/)).toBeInTheDocument();
    expect(screen.getByText(/线路：P-One/)).toBeInTheDocument();
    expect(screen.getByText(/结果：200 · 总耗时 9\.5s/)).toBeInTheDocument();
  });

  it("reveals the three template cards behind 从模板开始 (§3.7.3)", async () => {
    server.use(
      post("list_route_templates", async ({ request }) => {
        const { appType } = (await request.json()) as { appType: string };
        return HttpResponse.json(
          appType === "claude"
            ? [
                {
                  kind: "smart",
                  name: "难题给强模型",
                  preview: "gpt-6.1-sol → gpt-5.6-luna",
                  rulesSummary: "压缩、低推理强度用便宜模型",
                  members: [],
                  rules: [],
                },
              ]
            : [],
        );
      }),
    );
    const user = userEvent.setup();
    render(<RoutingPage />, { wrapper });
    // 未点开前卡片不可见
    expect(
      screen.queryByText("gpt-6.1-sol → gpt-5.6-luna"),
    ).not.toBeInTheDocument();
    await user.click(await screen.findByRole("button", { name: /从模板开始/ }));
    expect(
      await screen.findByText("gpt-6.1-sol → gpt-5.6-luna"),
    ).toBeInTheDocument();
  });

  it("keeps the strategy select inside the collapsed advanced section (§8.5)", async () => {
    render(<RoutingPage />, { wrapper });
    const select = (
      await screen.findAllByLabelText(/路由策略|Routing strategy/i)
    ).find((el) => el.tagName === "SELECT")!;
    expect(select).toBeTruthy();
    const details = select.closest("details");
    expect(details).not.toBeNull();
    expect(details).not.toHaveAttribute("open");
    // 主界面一行路由说明（mock 策略 order → 队列顺序说明）
    expect(document.querySelector(".rd-routing-desc")).not.toBeNull();
    expect(document.querySelector(".rd-routing-desc")?.textContent).toMatch(
      /队列顺序|queue order/i,
    );
  });

  // S1-8：超过 24h 的首字节/成功率标"无近期数据"，不再显示"较慢"
  it("marks first-byte and success-rate older than 24h as 无近期数据", async () => {
    const staleView: RoutingView = {
      ...claudeView,
      candidates: [
        {
          ...claudeView.candidates[0],
          providerId: "stale",
          providerName: "Stale-Lane",
          firstByteMs: 3400,
          successRate: 0.5,
          slow: true,
          lastUsedAt: Math.floor(Date.now() / 1000) - 25 * 3600,
        },
      ],
      recentRequests: [],
    };
    server.use(
      post("get_routing_view", async ({ request }) => {
        const { appType } = (await request.json()) as { appType: string };
        return HttpResponse.json(appType === "claude" ? staleView : emptyView);
      }),
    );
    render(<RoutingPage />, { wrapper });
    expect(await screen.findByText("无近期数据")).toBeInTheDocument();
    // 陈旧数据不显示数值与"较慢"徽标
    expect(screen.queryByText(/首字节 3400ms/)).not.toBeInTheDocument();
    expect(screen.queryByText(/50%/)).not.toBeInTheDocument();
    expect(screen.queryByText("较慢")).not.toBeInTheDocument();
  });

  // U10：「当前」行显示最近一次实发尝试的 模型 · 推理强度——
  // 即使该请求失败（request log 记的是请求别名/错误），
  // attempt 行仍带真值；该线路没有该模型首字节数据时显"暂无数据"
  // 而不借用其他模型的读数。
  it("status_bar_shows_latest_attempt_model_even_on_failure", async () => {
    const attemptView: RoutingView = {
      ...claudeView,
      candidates: [
        {
          providerId: "p1",
          providerName: "P-One",
          circuit: "closed",
          todayRequests: 1,
          avgLatencyMs: 120,
          successRate: 0.5,
          weight: 1,
          isCurrent: true,
          // 该线路对 gpt-6-astra 没有首字节读数 → 必须显"暂无数据"
        },
      ],
      latestAttempt: {
        providerId: "p1",
        model: "gpt-6-astra",
        reasoningEffort: "xhigh",
      },
      recentRequests: [
        {
          providerId: "p1",
          providerName: "P-One",
          requestModel: "rd/auto/gpt-6-astra",
          statusCode: 504,
          errorMessage: "流式响应首包超时",
          durationMs: 240000,
          createdAt: 1_763_700_000,
        },
      ],
    };
    server.use(
      post("get_routing_view", async ({ request }) => {
        const { appType } = (await request.json()) as { appType: string };
        return HttpResponse.json(
          appType === "claude" ? attemptView : emptyView,
        );
      }),
    );
    render(<RoutingPage />, { wrapper });
    expect(await screen.findByText(/gpt-6-astra · xhigh/)).toBeInTheDocument();
    // 没有该模型首字节读数 → "首字节 暂无数据"，不借用其他模型数值
    expect(screen.getByText(/当前：.*首字节 暂无数据/)).toBeInTheDocument();
    // 失败请求的 requestModel（rd/auto 别名）不得顶替实发模型显示
    expect(screen.queryByText(/当前：.*rd\/auto/)).not.toBeInTheDocument();
  });
});

// 状态摘要回归覆盖（复验交接三项）：
// ① 首次进入拉全量四应用 view，未选中 tab 显示真实状态而非永久"加载中"
// ② 无已存选择且有流量应用 → 自动选中该应用
// ③ 卡片 5s 轮询上报新 view → tab 状态同步更新不腐化
describe("RoutingPage status strip", () => {
  afterEach(() => {
    vi.useRealTimers();
  });

  it("loads summaries for all four apps on entry", async () => {
    server.use(
      post("get_routing_view", async ({ request }) => {
        const { appType } = (await request.json()) as { appType: string };
        return HttpResponse.json(
          appType === "claude" ? { ...claudeView, enabledLanes: 2 } : emptyView,
        );
      }),
    );
    render(<RoutingPage />, { wrapper });
    await waitFor(() => {
      const tabs = screen.getAllByRole("tab");
      const texts = tabs.map((t) => t.textContent ?? "");
      expect(texts.filter((s) => s.includes("未接入")).length).toBe(3);
      expect(texts.some((s) => s.includes("条线路"))).toBe(true);
      expect(texts.every((s) => !s.includes("加载中"))).toBe(true);
    });
  });

  it("auto-selects the app with traffic on first visit", async () => {
    server.use(
      post("get_routing_view", async ({ request }) => {
        const { appType } = (await request.json()) as { appType: string };
        // 只有 codex 有流量 → 自动选中 ChatGPT tab
        return HttpResponse.json(appType === "codex" ? claudeView : emptyView);
      }),
    );
    render(<RoutingPage />, { wrapper });
    await waitFor(() =>
      expect(screen.getByRole("tab", { name: /ChatGPT/ })).toHaveAttribute(
        "aria-selected",
        "true",
      ),
    );
  });

  it("tab state follows the card's own polling updates", async () => {
    let claudeTaken = false;
    server.use(
      post("get_routing_view", async ({ request }) => {
        const { appType } = (await request.json()) as { appType: string };
        if (appType !== "claude") return HttpResponse.json(emptyView);
        return HttpResponse.json(
          claudeTaken
            ? { ...claudeView, enabledLanes: 2 }
            : { ...emptyView, takenOver: false },
        );
      }),
    );
    render(<RoutingPage />, { wrapper });
    expect(
      await screen.findByRole("tab", { name: /Claude/ }),
    ).toHaveTextContent("未接入");
    // claude 之后接管+自动切换：等卡片 5s 轮询真实拉一轮上报
    //（不用 fake timers——setInterval 挂载时已绑真实计时器）
    claudeTaken = true;
    await waitFor(
      () =>
        expect(screen.getByRole("tab", { name: /Claude/ })).toHaveTextContent(
          "条线路",
        ),
      { timeout: 8000 },
    );
  }, 10000);
});
