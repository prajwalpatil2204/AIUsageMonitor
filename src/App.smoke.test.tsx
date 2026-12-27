import { describe, it, expect, vi } from "vitest";
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import App from "./App";
import { api } from "./services/ipc";

// Preview mode has no Tauri window; the title-bar controls only need stubs.
vi.mock("@tauri-apps/api/window", () => ({
  getCurrentWindow: () => ({
    minimize: vi.fn(),
    toggleMaximize: vi.fn(),
    close: vi.fn(),
  }),
}));

/**
 * Smoke test for the whole app in preview mode (no Tauri bridge): the default
 * dashboard must render the preview dataset and the explicit preview banner.
 * This is exactly what a browser-only `npm run dev` shows.
 */
describe("App preview-mode smoke", () => {
  it("renders the dashboard with provider quota data and the preview banner", async () => {
    render(<App />);

    // The banner makes it impossible to mistake preview data for real data.
    expect(await screen.findByText(/preview/i)).toBeInTheDocument();

    // Provider-reported quota labels come from the preview dataset (both the
    // Claude and Codex previews carry a "5-hour limit" window).
    expect((await screen.findAllByText("5-hour limit")).length).toBeGreaterThanOrEqual(1);
    expect((await screen.findAllByText(/Claude/i)).length).toBeGreaterThanOrEqual(1);
  });

  it("returns to the provider list when Providers is clicked on a detail page", async () => {
    window.location.hash = "#/providers:anthropic";
    render(<App />);
    expect(await screen.findByText("Back to providers")).toBeTruthy();
    const nav = screen.getAllByRole("button").find((b) => b.textContent?.startsWith("Providers"));
    fireEvent.click(nav!);
    await waitFor(() => expect(screen.queryByText("Back to providers")).toBeNull());
  });

  it("renders the standalone overlay route from #/overlay", async () => {
    window.location.hash = "#/overlay";
    try {
      const { unmount } = render(<App />);
      // The overlay shows provider blocks (e.g. "CLAUDE CLAUDE PRO").
      expect((await screen.findAllByText(/Claude/i)).length).toBeGreaterThanOrEqual(1);
      unmount();
    } finally {
      window.location.hash = "";
    }
  });

  it("reflects the saved overlay visibility and restores it when a toggle fails", async () => {
    window.location.hash = "";
    const saved = await api.settings();
    const settingsSpy = vi.spyOn(api, "settings").mockResolvedValue({
      ...saved,
      overlay: { ...saved.overlay, enabled: false },
    });
    const setVisibleSpy = vi.spyOn(api, "setOverlayVisible").mockRejectedValueOnce(new Error("ipc unavailable"));
    try {
      render(<App />);

      // The button must start from the saved setting, not assume visible.
      const showButton = await screen.findByRole("button", { name: /show overlay/i });
      expect(showButton).toBeInTheDocument();

      // A failed toggle must return the button to the real state.
      fireEvent.click(showButton);
      await waitFor(() => expect(setVisibleSpy).toHaveBeenCalledWith(true));
      await waitFor(() => expect(screen.getByRole("button", { name: /show overlay/i })).toBeInTheDocument());
      expect(screen.queryByRole("button", { name: /hide overlay/i })).not.toBeInTheDocument();
    } finally {
      settingsSpy.mockRestore();
      setVisibleSpy.mockRestore();
    }
  });
});
