import { render, screen, waitFor } from "@testing-library/react";
import { http, HttpResponse } from "msw";
import { beforeEach, describe, expect, it } from "vitest";
import i18n from "i18next";
import { installRelayTranslations } from "@/relaydesk/i18n";
import { QuotaWindows } from "@/relaydesk/models/QuotaWindows";
import { server } from "../msw/server";

const TAURI_ENDPOINT = "http://tauri.local";

const quota = (
  tool: string,
  tiers: { name: string; utilization: number; resetsAt?: string }[],
) => ({
  tool,
  credentialStatus: "valid",
  success: true,
  tiers,
});

const useHandlers = (map: Record<string, unknown>) => {
  server.use(
    http.post(
      `${TAURI_ENDPOINT}/get_subscription_quota`,
      async ({ request }) => {
        const body = (await request.json()) as { tool?: string };
        const tool = body.tool ?? "";
        const payload = map[tool];
        return HttpResponse.json(
          payload ?? {
            tool,
            credentialStatus: "not_found",
            success: false,
            tiers: [],
          },
        );
      },
    ),
  );
};

beforeEach(async () => {
  installRelayTranslations();
  await i18n.changeLanguage("zh");
});

describe("QuotaWindows", () => {
  it("无可用订阅时只渲染空条(保留管理入口)", async () => {
    useHandlers({});
    const { container } = render(<QuotaWindows />);
    await waitFor(() => {
      const strip = container.querySelector(".rd-quota-strip");
      expect(strip).toBeInTheDocument();
      expect(strip).toHaveClass("is-empty");
      expect(container.querySelector(".rd-quota-tool")).not.toBeInTheDocument();
    });
  });

  it("渲染有额度的订阅窗口及百分比", async () => {
    useHandlers({
      claude: quota("claude", [
        { name: "five_hour", utilization: 42 },
        { name: "seven_day", utilization: 10 },
      ]),
      codex: quota("codex", [{ name: "weekly", utilization: 55 }]),
    });
    render(<QuotaWindows />);
    expect(await screen.findByText("Claude")).toBeInTheDocument();
    expect(screen.getByText("Codex")).toBeInTheDocument();
    expect(screen.getByText("42%")).toBeInTheDocument();
    expect(screen.getByText("55%")).toBeInTheDocument();
    expect(screen.queryByText("Gemini")).not.toBeInTheDocument();
  });

  it("利用率 ≥90% 标记为危险并显示额度将尽", async () => {
    useHandlers({
      claude: quota("claude", [{ name: "five_hour", utilization: 95 }]),
    });
    const { container } = render(<QuotaWindows />);
    expect(await screen.findByText("额度将尽")).toBeInTheDocument();
    expect(container.querySelector(".rd-quota-strip.is-crit")).not.toBeNull();
    expect(container.querySelector(".rd-quota-tier.is-crit")).not.toBeNull();
  });

  it("15 分钟内重置显示即将重置", async () => {
    useHandlers({
      claude: quota("claude", [
        {
          name: "five_hour",
          utilization: 80,
          resetsAt: new Date(Date.now() + 10 * 60 * 1000).toISOString(),
        },
      ]),
    });
    render(<QuotaWindows />);
    expect(await screen.findByText("即将重置")).toBeInTheDocument();
  });
});
