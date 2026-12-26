import { describe, it, expect } from "vitest";
import { render, screen } from "@testing-library/react";
import App from "./App";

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
});
