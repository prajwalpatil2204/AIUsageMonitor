import { describe, it, expect, afterEach } from "vitest";
import { render, screen, cleanup } from "@testing-library/react";
import { QuotaRow } from "./QuotaCard";
import type { EvaluatedQuota } from "../types";

afterEach(cleanup);

function makeQuota(overrides: Partial<EvaluatedQuota> = {}): EvaluatedQuota {
  return {
    providerId: "claude",
    providerName: "Claude",
    accountId: null,
    plan: "Pro",
    toolId: null,
    modelId: null,
    label: "Pro plan",
    windowType: "weekly",
    windowMinutes: null,
    usedPercent: 42,
    remainingPercent: 58,
    resetsAt: "2026-12-28T12:00:00Z",
    collectedAt: "2026-12-25T12:00:00Z",
    observedAt: "2026-12-25T12:00:00Z",
    source: "provider-reported",
    availability: "available",
    freshness: "fresh",
    detail: null,
    secondsToReset: null,
    resetCountdown: null,
    observationAgeSecs: 0,
    collectionAgeSecs: 0,
    mostRestrictive: false,
    sortRank: 0,
    ...overrides,
  };
}

describe("QuotaRow", () => {
  it("renders a reported percentage and the source label", () => {
    render(<QuotaRow quota={makeQuota()} />);
    expect(
      screen.getByText((c) => c.startsWith("42%")),
    ).toBeInTheDocument();
    expect(screen.getByText(/provider-reported/i)).toBeInTheDocument();
  });

  it("shows how much is left and when it resets in the compact overlay", () => {
    render(<QuotaRow quota={makeQuota()} compact now={new Date("2026-12-28T11:30:00Z")} />);
    expect(screen.getByText(/58%\s*left/)).toBeInTheDocument();
    expect(screen.getByText(/resets in 30m/)).toBeInTheDocument();
  });

  it("renders an explicit unavailable state instead of a fake number", () => {
    render(
      <QuotaRow
        quota={makeQuota({
          usedPercent: null,
          availability: "unavailable",
          source: "not-detected",
          detail: "Claude not detected",
        })}
      />,
    );
    // No percentage is shown; the user sees exactly what the backend reported.
    expect(
      screen.queryByText((c) => c.includes("%")),
    ).not.toBeInTheDocument();
    expect(
      screen.getAllByText(/not available/i).length,
    ).toBeGreaterThan(0);
  });

  it("does not show 0% used · 100% left after a window resets", () => {
    render(
      <QuotaRow
        quota={makeQuota({
          usedPercent: 0,
          remainingPercent: 100,
          availability: "reset",
          resetsAt: null,
          detail: "Window reset at 13:00",
        })}
      />,
    );
    // The old reading must not be presented as a fresh 0% / 100% left.
    expect(screen.queryByText((c) => c.includes("%"))).not.toBeInTheDocument();
    expect(screen.getAllByText(/reset, no new reading/i).length).toBeGreaterThan(0);
    // The backend's own detail text is kept.
    expect(screen.getByText("Window reset at 13:00")).toBeInTheDocument();
  });

  it("flags the tightest quota with a Tightest badge", () => {
    render(
      <QuotaRow
        quota={makeQuota({ usedPercent: 96, mostRestrictive: true })}
      />,
    );
    expect(
      screen.getByText((c) => c.startsWith("96%")),
    ).toBeInTheDocument();
    expect(screen.getByText("Tightest")).toBeInTheDocument();
  });
});
