import { useState, type ReactNode } from "react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it } from "vitest";
import { http, HttpResponse } from "msw";
import i18n from "i18next";
import { server } from "../msw/server";
import { installRelayTranslations } from "@/relaydesk/i18n";
import { CredentialsPage } from "@/relaydesk/targets/CredentialsPage";
import type { RelayToken } from "@/lib/api/relay";

const post = (cmd: string, fn: Parameters<typeof http.post>[1]) =>
  http.post(`http://tauri.local/${cmd}`, fn);

function wrapper({ children }: { children: ReactNode }) {
  const [client] = useState(
    () =>
      new QueryClient({
        defaultOptions: { queries: { retry: false, gcTime: 0 } },
      }),
  );
  return <QueryClientProvider client={client}>{children}</QueryClientProvider>;
}

const groups = [{ name: "standard", desc: "标准分组" }];
const currency = {
  quotaPerUnit: 500000,
  quotaDisplayType: "USD",
  displayInCurrency: true,
  currencySymbol: "¥",
};
const token: RelayToken = {
  id: 11,
  name: "CherryStudio",
  key: "sk-****",
  status: 1,
  group: "standard",
  createdTime: 1735689600,
  usedQuota: 250000,
  expiredTime: -1,
  unlimitedQuota: false,
  remainQuota: 1000000,
  modelLimitsEnabled: true,
  modelLimits: ["claude-sonnet-4"],
};
let updates: unknown[];

beforeEach(async () => {
  installRelayTranslations();
  await i18n.changeLanguage("zh");
  updates = [];
  server.use(
    post("relay_list_tokens", () => HttpResponse.json([token])),
    post("relay_list_models", () =>
      HttpResponse.json([
        {
          group: "standard",
          models: [{ id: "claude-sonnet-4" }, { id: "claude-opus-4" }],
        },
      ]),
    ),
    post("relay_update_api_token", async ({ request }) => {
      updates.push(await request.json());
      return HttpResponse.json(null);
    }),
  );
});

describe("api credentials", () => {
  it("opens key creation directly without adding a provider first", async () => {
    const user = userEvent.setup();
    render(
      <CredentialsPage
        baseUrl="https://relay.example.test"
        groups={groups}
        loading={false}
        loadError={false}
        refresh={() => {}}
        currency={currency}
      />,
      { wrapper },
    );

    expect(await screen.findByText("通用接入凭据")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: /新建凭据/ }));
    expect(
      screen.getByPlaceholderText("凭据名称（如 CherryStudio）"),
    ).toBeInTheDocument();
    expect(screen.getByText("无限配额")).toBeInTheDocument();
    expect(screen.getByText(/高级设置/)).toBeInTheDocument();
  });

  it("edits remaining quota directly and preserves model restrictions", async () => {
    const user = userEvent.setup();
    render(
      <CredentialsPage
        baseUrl="https://relay.example.test"
        groups={groups}
        loading={false}
        loadError={false}
        refresh={() => {}}
        currency={currency}
      />,
      { wrapper },
    );

    expect(await screen.findByText("CherryStudio")).toBeInTheDocument();
    expect(screen.getByText(/剩余 ¥2\.00 · 已用 ¥0\.50/)).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "编辑" }));

    const quotaInput = await screen.findByPlaceholderText("输入限额数量");
    expect(quotaInput).toHaveValue(2);
    await user.clear(quotaInput);
    await user.type(quotaInput, "3.5");
    expect(screen.getByLabelText("claude-sonnet-4")).toBeChecked();
    await user.click(screen.getByRole("button", { name: "保存" }));

    await waitFor(() => expect(updates).toHaveLength(1));
    expect(updates[0]).toMatchObject({
      id: 11,
      patch: {
        name: "CherryStudio",
        group: "standard",
        unlimitedQuota: false,
        remainQuota: 1750000,
        modelLimitsEnabled: true,
        modelLimits: ["claude-sonnet-4"],
        status: 1,
      },
    });
  });

  it("treats quota as raw units when the server uses token display", async () => {
    const user = userEvent.setup();
    render(
      <CredentialsPage
        baseUrl="https://relay.example.test"
        groups={groups}
        loading={false}
        loadError={false}
        refresh={() => {}}
        currency={{ ...currency, quotaDisplayType: "TOKENS" }}
      />,
      { wrapper },
    );

    await user.click(await screen.findByRole("button", { name: "编辑" }));
    const quotaInput = await screen.findByPlaceholderText("输入限额数量");
    expect(quotaInput).toHaveValue(1000000);
    await user.clear(quotaInput);
    await user.type(quotaInput, "500");
    await user.click(screen.getByRole("button", { name: "保存" }));

    await waitFor(() => expect(updates).toHaveLength(1));
    expect(updates[0]).toMatchObject({
      patch: { remainQuota: 500 },
    });
  });
});
