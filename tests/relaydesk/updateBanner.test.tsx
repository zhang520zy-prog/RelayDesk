import { act, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { http, HttpResponse } from "msw";
import i18n from "i18next";
import { server } from "../msw/server";
import { installRelayTranslations } from "@/relaydesk/i18n";
import { UpdateBanner } from "@/relaydesk/update/UpdateBanner";

vi.mock("@tauri-apps/api/app", () => ({
  getVersion: vi.fn(async () => "3.25.1-beta.1"),
}));

describe("UpdateBanner", () => {
  beforeEach(async () => {
    installRelayTranslations();
    await i18n.changeLanguage("zh");
    localStorage.removeItem("relaydesk.update.dismissedVersion");
    vi.useFakeTimers();
    server.use(
      http.post("http://tauri.local/relay_check_update", () =>
        HttpResponse.json({ configured: true, version: "3.26.0" }),
      ),
    );
  });

  afterEach(() => {
    vi.useRealTimers();
  });

  it("shows a non-blocking toast briefly and then hides it", async () => {
    render(<UpdateBanner />);
    expect(screen.queryByText(/发现新版本/)).not.toBeInTheDocument();

    await act(async () => {
      await vi.advanceTimersByTimeAsync(6_000);
    });
    expect(screen.getByText(/发现新版本 3\.26\.0/)).toBeInTheDocument();
    expect(screen.getByText(/安装后将切换为正式版/)).toBeInTheDocument();

    await act(async () => {
      await vi.advanceTimersByTimeAsync(10_000);
    });
    expect(screen.queryByText(/发现新版本/)).not.toBeInTheDocument();
  });
});
