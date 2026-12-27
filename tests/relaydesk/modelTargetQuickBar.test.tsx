import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import i18n from "i18next";
import { installRelayTranslations } from "@/relaydesk/i18n";
import { ModelTargetQuickBar } from "@/relaydesk/models/ModelTargetQuickBar";
import type { ApplyReport } from "@/relaydesk/state/useRelayApply";

const apps = { claude: true, codex: true, gemini: false, grok: false };

function setup(overrides?: {
  apps?: typeof apps;
  report?: ApplyReport | null;
}) {
  const onToggleApp = vi.fn();
  const onConfigure = vi.fn();
  render(
    <ModelTargetQuickBar
      apps={overrides?.apps ?? apps}
      report={overrides?.report ?? null}
      busy={false}
      program={null}
      onToggleApp={onToggleApp}
      onConfigure={onConfigure}
    />,
  );
  return { onToggleApp, onConfigure };
}

const chip = (name: string) =>
  screen.getByRole("button", { name: new RegExp(`^${name}`) });

beforeEach(async () => {
  installRelayTranslations();
  await i18n.changeLanguage("zh");
});

describe("apply target toggle chips", () => {
  it("reflects enabled state as a real toggle (aria-pressed)", () => {
    setup();
    expect(chip("Claude")).toHaveAttribute("aria-pressed", "true");
    expect(chip("ChatGPT")).toHaveAttribute("aria-pressed", "true");
    expect(chip("Gemini")).toHaveAttribute("aria-pressed", "false");
    expect(chip("Grok")).toHaveAttribute("aria-pressed", "false");
  });

  it("click toggles the apply target instead of filtering the catalog", async () => {
    const user = userEvent.setup();
    const { onToggleApp } = setup();
    await user.click(chip("Gemini"));
    expect(onToggleApp).toHaveBeenCalledWith("gemini");
    await user.click(chip("Claude"));
    expect(onToggleApp).toHaveBeenCalledWith("claude");
  });

  it("does not render the deploy-only Devin chip as a target toggle", () => {
    setup();
    expect(
      screen.queryByRole("button", { name: /^Devin/ }),
    ).not.toBeInTheDocument();
  });
});
