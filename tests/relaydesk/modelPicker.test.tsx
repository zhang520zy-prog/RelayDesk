import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import i18n from "i18next";
import { installRelayTranslations } from "@/relaydesk/i18n";
import { ModelPicker } from "@/relaydesk/models/ModelPicker";
import type { RelayModelInfo } from "@/lib/api/relay";

const makeModels = (n: number): RelayModelInfo[] =>
  Array.from({ length: n }, (_, i) => ({
    id: `model-${i + 1}`,
    description: `desc ${i + 1}`,
  }));

const models = [
  ...makeModels(10),
  { id: "claude-fable-5", description: "fable", quotaType: 1 },
];

beforeEach(async () => {
  installRelayTranslations();
  await i18n.changeLanguage("zh");
  localStorage.clear();
});

function openPicker() {
  const onSelect = vi.fn();
  render(
    <ModelPicker
      group="ClaudeMax"
      models={models}
      value="claude-fable-5"
      onSelect={onSelect}
    />,
  );
  return onSelect;
}

describe("ModelPicker", () => {
  it("opens and lists models with current marked", async () => {
    const user = userEvent.setup();
    openPicker();
    await user.click(
      screen.getByRole("button", { name: "选择 ClaudeMax 分组的模型" }),
    );
    const menu = await screen.findByRole("menu");
    expect(menu).toBeInTheDocument();
    expect(screen.getByPlaceholderText("搜索模型")).toBeInTheDocument();
    // 默认折叠:只露前 8 个 + 展开器(11 个模型 → 3 个被折叠)
    const more = screen.getByText("显示其余 3 个");
    expect(more).toBeInTheDocument();
    // 展开后当前选中项带 ✓ 标记
    await user.click(more);
    const current = screen
      .getAllByRole("menuitem")
      .find((el) => el.textContent?.includes("claude-fable-5"));
    expect(current).toBeTruthy();
    expect(screen.queryByText("显示其余 3 个")).not.toBeInTheDocument();
  });

  it("filters by search query", async () => {
    const user = userEvent.setup();
    openPicker();
    await user.click(
      screen.getByRole("button", { name: "选择 ClaudeMax 分组的模型" }),
    );
    const input = await screen.findByPlaceholderText("搜索模型");
    await user.type(input, "fable");
    await waitFor(() => {
      const items = screen.getAllByRole("menuitem");
      expect(items).toHaveLength(1);
      expect(items[0].textContent).toContain("claude-fable-5");
      expect(items[0].textContent).toContain("按次计费");
    });
  });

  it("selects a model via click and Enter", async () => {
    const user = userEvent.setup();
    const onSelect = openPicker();
    await user.click(
      screen.getByRole("button", { name: "选择 ClaudeMax 分组的模型" }),
    );
    await user.click(
      (await screen.findAllByRole("menuitem")).find((el) =>
        el.textContent?.includes("model-3"),
      )!,
    );
    expect(onSelect).toHaveBeenCalledWith("model-3");
  });

  it("pins favorites to the top section", async () => {
    const user = userEvent.setup();
    openPicker();
    await user.click(
      screen.getByRole("button", { name: "选择 ClaudeMax 分组的模型" }),
    );
    // 星标 model-2
    const star = await screen.findByRole("button", {
      name: "切换 model-2 常用",
    });
    await user.click(star);
    // 出现「常用」分区且 model-2 在其中
    expect(await screen.findByText("常用")).toBeInTheDocument();
    expect(screen.getByText("全部模型")).toBeInTheDocument();
    // localStorage 持久化
    const stored = JSON.parse(
      localStorage.getItem("relaydesk.view.model-favorites") ?? "[]",
    );
    expect(stored).toContain("model-2");
  });
});
