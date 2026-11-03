import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it } from "vitest";
import { http, HttpResponse } from "msw";
import i18n from "i18next";
import "../msw/tauriMocks";
import { server } from "../msw/server";
import { installRelayTranslations } from "@/relaydesk/i18n";
import { CustomProviders } from "@/relaydesk/models/CustomProviders";

const post = (cmd: string, fn: Parameters<typeof http.post>[1]) =>
  http.post(`http://tauri.local/${cmd}`, fn);

let saved: Record<string, unknown>[];

function mount() {
  const client = new QueryClient({
    defaultOptions: {
      queries: { retry: false, gcTime: 0 },
      mutations: { retry: false },
    },
  });
  return render(
    <QueryClientProvider client={client}>
      <CustomProviders program={null} />
    </QueryClientProvider>,
  );
}

beforeEach(async () => {
  installRelayTranslations();
  await i18n.changeLanguage("zh");
  saved = [];
  server.use(
    post("get_universal_providers", () => HttpResponse.json({})),
    post("upsert_universal_provider", async ({ request }) => {
      const body = (await request.json()) as {
        provider: Record<string, unknown>;
      };
      saved.push(body.provider);
      return HttpResponse.json(true);
    }),
    post("sync_universal_provider", () => HttpResponse.json(true)),
  );
});

describe("CustomProviders 多 key 保存", () => {
  it("添加输入框里有未入池的 key，直接保存也必须全部入库", async () => {
    const user = userEvent.setup();
    mount();

    await user.click(
      await screen.findByRole("button", { name: /添加 API 供应/ }),
    );
    await user.type(screen.getByLabelText(/名称/), "test");
    await user.type(
      screen.getByLabelText(/Base URL/),
      "https://api.example.test/v1",
    );
    // 主 key
    await user.type(screen.getByPlaceholderText("sk-…"), "sk-primary-0001");
    // 第二把：输入→点"添加 key"入池
    const addField = screen.getByPlaceholderText(/粘贴附加 key/);
    await user.type(addField, "sk-extra-0002");
    await user.click(screen.getByRole("button", { name: /添加 key/ }));
    // 第三把：只输入、不点添加——复现丢失场景
    await user.type(addField, "sk-extra-0003");
    // 勾选 codex 目标
    await user.click(screen.getByRole("checkbox", { name: /codex/ }));
    await user.click(screen.getByRole("button", { name: "保存" }));

    await waitFor(() => expect(saved.length).toBe(1));
    const p = saved[0] as {
      apiKey: string;
      apiKeys: string[];
    };
    expect(p.apiKey).toBe("sk-primary-0001");
    expect(p.apiKeys).toEqual(["sk-extra-0002", "sk-extra-0003"]);
  });

  it("编辑已有供应商：key 池回填且能增删后保存同 id", async () => {
    const user = userEvent.setup();
    const existing = {
      id: "custom-abc",
      name: "test",
      providerType: "custom",
      apps: { claude: false, codex: true, gemini: false, grok: false },
      baseUrl: "https://api.example.test/v1",
      apiKey: "sk-primary-0001",
      apiKeys: ["sk-extra-0002"],
      models: { codex: { model: "gpt-5.6-luna" } },
    };
    server.use(
      post("get_universal_providers", () =>
        HttpResponse.json({ "custom-abc": existing }),
      ),
    );
    mount();

    await user.click(
      (await screen.findAllByRole("button", { name: /编辑供应商/ }))[0],
    );
    // 回填：主 key + 1 条附加 key 行
    expect(screen.getByLabelText(/API Key/)).toHaveValue("sk-primary-0001");
    expect(screen.getByText(/sk-extr…0002/)).toBeInTheDocument();
    // 删 key2 → 输入 key3 → 保存
    await user.click(screen.getByRole("button", { name: /删除此 key/ }));
    const addField = screen.getByPlaceholderText(/粘贴附加 key/);
    await user.type(addField, "sk-extra-0003");
    await user.click(screen.getByRole("button", { name: /添加 key/ }));
    await user.click(screen.getByRole("button", { name: "保存" }));

    await waitFor(() => expect(saved.length).toBe(1));
    const p = saved[0] as { id: string; apiKey: string; apiKeys: string[] };
    expect(p.id).toBe("custom-abc");
    expect(p.apiKey).toBe("sk-primary-0001");
    expect(p.apiKeys).toEqual(["sk-extra-0003"]);
  });
});
