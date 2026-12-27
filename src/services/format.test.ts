import { describe, expect, it } from "vitest";
import {
  classNames,
  costDisplay,
  countdownTo,
  formatBucketLabel,
  formatBytes,
  formatCountdown,
  formatNumber,
  formatPercent,
  formatRelative,
  formatSignedPercent,
  formatTokens,
  formatUsd,
  integrationStateLabel,
  providerActivityText,
  sourceLabel,
  truncateMiddle,
  usageTone,
  windowTypeLabel,
} from "../services/format";

describe("number formatting", () => {
  it("formats token counts compactly", () => {
    expect(formatTokens(0)).toBe("0");
    expect(formatTokens(950)).toBe("950");
    expect(formatTokens(1500)).toBe("1.5K");
    expect(formatTokens(24_000)).toBe("24K");
    expect(formatTokens(3_100_000)).toBe("3.10M");
    expect(formatTokens(1_200_000_000)).toBe("1.20B");
  });

  it("formats currency honestly", () => {
    expect(formatUsd(0)).toBe("$0.00");
    expect(formatUsd(null)).toBe("—");
    expect(formatUsd(0.0034)).toBe("$0.0034");
    expect(formatUsd(12.345)).toBe("$12.35");
    expect(formatUsd(2500)).toBe("$2,500");
  });

  it("formats percentages and numbers", () => {
    expect(formatPercent(11)).toBe("11%");
    expect(formatPercent(2.5, 1)).toBe("2.5%");
    expect(formatPercent(null)).toBe("—");
    expect(formatNumber(12345)).toBe(new Intl.NumberFormat().format(12345));
  });

  it("formats byte sizes", () => {
    expect(formatBytes(0)).toBe("0 B");
    expect(formatBytes(2048)).toBe("2.0 KB");
    expect(formatBytes(5 * 1024 * 1024)).toBe("5.0 MB");
  });
});

describe("time formatting", () => {
  it("formats countdowns", () => {
    expect(formatCountdown(0)).toBe("now");
    expect(formatCountdown(30)).toBe("<1m");
    expect(formatCountdown(600)).toBe("10m");
    expect(formatCountdown(3 * 3600 + 12 * 60)).toBe("3h 12m");
    expect(formatCountdown(2 * 86400 + 4 * 3600)).toBe("2d 4h");
    expect(formatCountdown(null)).toBe("—");
  });

  it("computes a countdown from a reset timestamp", () => {
    const now = new Date("2026-12-25T12:00:00Z");
    expect(countdownTo("2026-12-25T14:30:00Z", now)).toBe("2h 30m");
    expect(countdownTo("2026-12-25T11:00:00Z", now)).toBe("now");
    expect(countdownTo(null, now)).toBe("—");
  });

  it("formats relative times", () => {
    const now = new Date("2026-12-25T12:00:00Z");
    expect(formatRelative("2026-12-25T11:59:50Z", now)).toBe("just now");
    expect(formatRelative("2026-12-25T11:30:00Z", now)).toBe("30 min ago");
    expect(formatRelative("2026-12-25T09:00:00Z", now)).toBe("3 h ago");
    expect(formatRelative(null, now)).toBe("never");
  });
});

describe("labels keep the product's honesty rules visible", () => {
  it("labels every quota source", () => {
    expect(sourceLabel("provider-reported")).toBe("Provider-reported");
    expect(sourceLabel("locally-estimated")).toBe("Estimated");
    expect(sourceLabel("api-equivalent-cost")).toBe("API-equivalent estimate");
    expect(sourceLabel("unavailable")).toBe("Not available");
  });

  it("labels window types and integration states", () => {
    expect(windowTypeLabel("five-hour")).toBe("5-hour");
    expect(windowTypeLabel("weekly")).toBe("Weekly");
    expect(integrationStateLabel("blocked")).toBe("Restricted");
    expect(integrationStateLabel("needs-configuration")).toBe("Needs setup");
  });

  it("maps usage to a tone only when a number exists", () => {
    expect(usageTone(10)).toBe("ok");
    expect(usageTone(80)).toBe("warn");
    expect(usageTone(95)).toBe("danger");
    expect(usageTone(null)).toBe("unknown");
    expect(usageTone(undefined)).toBe("unknown");
  });

  it("joins class names and truncates in the middle", () => {
    expect(classNames("a", false, null, "b")).toBe("a b");
    expect(truncateMiddle("short", 20)).toBe("short");
    expect(truncateMiddle("a-very-long-model-identifier-goes-here", 15)).toContain("…");
  });

  it("signs period-over-period changes", () => {
    expect(formatSignedPercent(678)).toBe("+678%");
    expect(formatSignedPercent(-12.4)).toBe("-12%");
    expect(formatSignedPercent(0)).toBe("0%");
    expect(formatSignedPercent(null)).toBe("—");
  });

  it("says Last checked for providers that never delivered data", () => {
    const now = new Date("2026-12-27T12:00:00Z");
    const base = { lastSuccessAt: "2026-12-27T11:00:00Z", lastAttemptAt: "2026-12-27T11:30:00Z" };
    expect(providerActivityText({ ...base, state: "active" }, now)).toBe("Last successful read 1 h ago");
    expect(providerActivityText({ ...base, state: "not-detected" }, now)).toBe("Last checked 30 min ago");
    expect(providerActivityText({ ...base, state: "needs-configuration" }, now)).toBe("Last checked 30 min ago");
    expect(providerActivityText({ ...base, state: "disabled" }, now)).toBe("Last checked 30 min ago");
    expect(providerActivityText({ state: "not-detected", lastSuccessAt: null, lastAttemptAt: null }, now)).toBe(
      "Not checked yet",
    );
  });
});

describe("bucket labels", () => {
  it("formats hour buckets in local time without shifting", () => {
    expect(formatBucketLabel("2026-12-27T13", "hour")).toBe("27 Dec, 1 PM");
    expect(formatBucketLabel("2026-12-27T00", "hour")).toBe("27 Dec, 12 AM");
    expect(formatBucketLabel("2026-12-27T12", "hour")).toBe("27 Dec, 12 PM");
    // Inferred from the string shape when no explicit type is passed.
    expect(formatBucketLabel("2026-01-05T09")).toBe("5 Jan, 9 AM");
  });

  it("formats day, week and month buckets", () => {
    expect(formatBucketLabel("2026-12-27", "day")).toBe("27 Dec");
    expect(formatBucketLabel("2026-12-21", "week")).toBe("Week of 21 Dec");
    expect(formatBucketLabel("2026-12", "month")).toBe("Dec 2026");
    expect(formatBucketLabel("2026-12")).toBe("Dec 2026");
    expect(formatBucketLabel("2026-12-27")).toBe("27 Dec");
  });

  it("leaves unknown bucket shapes untouched", () => {
    expect(formatBucketLabel("")).toBe("");
    expect(formatBucketLabel("custom-bucket")).toBe("custom-bucket");
  });
});

describe("costDisplay", () => {
  it("shows a pure provider-reported cost as reported", () => {
    const d = costDisplay({ reportedCostUsd: 0.03, estimatedCostUsd: 0.03, requests: 5, unpricedRequests: 0 });
    expect(d.text).toBe("$0.03");
    expect(d.title).toBe("Reported by the provider");
    expect(d.estimated).toBe(false);
    expect(d.noPrice).toBe(false);
  });

  it("shows both sources when reported and estimated records are mixed (estimates on)", () => {
    // reported 1 is already included in estimated 20.
    const d = costDisplay({ reportedCostUsd: 1, estimatedCostUsd: 20, requests: 10, unpricedRequests: 0 });
    expect(d.text).toBe("$20.00");
    expect(d.title).toBe("Reported by the provider plus API-equivalent estimates");
    expect(d.estimated).toBe(true);
    expect(d.noPrice).toBe(false);
    // Unpriced hint is kept alongside the mixed title.
    const hinted = costDisplay({ reportedCostUsd: 1, estimatedCostUsd: 20, requests: 10, unpricedRequests: 2 });
    expect(hinted.text).toBe("$20.00");
    expect(hinted.hint).toBe("2 requests have no known price");
    expect(hinted.title).toBe(
      "Reported by the provider plus API-equivalent estimates · 2 requests have no known price",
    );
  });

  it("shows only the reported amount when estimates are turned off, even for mixed records", () => {
    const mixed = costDisplay(
      { reportedCostUsd: 1, estimatedCostUsd: 20, requests: 10, unpricedRequests: 0 },
      { showEstimates: false },
    );
    expect(mixed.text).toBe("$1.00");
    expect(mixed.title).toBe("Reported by the provider");
    expect(mixed.estimated).toBe(false);
    expect(mixed.estimatesOff).toBe(false);

    const estimatedOnly = costDisplay(
      { reportedCostUsd: 0, estimatedCostUsd: 20, requests: 10, unpricedRequests: 0 },
      { showEstimates: false },
    );
    expect(estimatedOnly.text).toBe("—");
    expect(estimatedOnly.estimatesOff).toBe(true);
  });

  it("treats estimated equal to reported within tolerance as reported only", () => {
    const d = costDisplay({ reportedCostUsd: 1, estimatedCostUsd: 1 + 1e-12, requests: 4, unpricedRequests: 0 });
    expect(d.text).toBe("$1.00");
    expect(d.estimated).toBe(false);
    expect(d.title).toBe("Reported by the provider");
  });

  it("reports unreported cost as a hint when some requests have no price", () => {
    const d = costDisplay({ reportedCostUsd: 0, estimatedCostUsd: 1.5, requests: 10, unpricedRequests: 3 });
    expect(d.text).toBe("$1.50");
    expect(d.estimated).toBe(true);
    expect(d.hint).toBe("3 requests have no known price");
    expect(d.title).toContain("3 requests have no known price");
  });

  it("says no price only when reported and estimated are both 0 and all requests are unpriced", () => {
    const d = costDisplay({ reportedCostUsd: 0, estimatedCostUsd: 0, requests: 4, unpricedRequests: 4 });
    expect(d.text).toBe("no price");
    expect(d.noPrice).toBe(true);
    expect(d.estimated).toBe(true);

    // A real estimated amount is still shown (with hint) even if every request
    // is flagged unpriced — "no price" would hide a known amount.
    const known = costDisplay({ reportedCostUsd: 0, estimatedCostUsd: 5, requests: 4, unpricedRequests: 4 });
    expect(known.text).toBe("$5.00");
    expect(known.noPrice).toBe(false);
    expect(known.hint).toBe("4 requests have no known price");
  });

  it("keeps a real $0.00 when all requests are priced at zero", () => {
    const d = costDisplay({ reportedCostUsd: 0, estimatedCostUsd: 0, requests: 4, unpricedRequests: 0 });
    expect(d.text).toBe("$0.00");
    expect(d.noPrice).toBe(false);
  });

  it("renders estimates as a dash when estimates are turned off, but keeps reported cost", () => {
    const off = costDisplay(
      { reportedCostUsd: 0, estimatedCostUsd: 4.21, requests: 42, unpricedRequests: 0 },
      { showEstimates: false },
    );
    expect(off.text).toBe("—");
    expect(off.estimatesOff).toBe(true);
    expect(off.title).toBe("Cost estimates are turned off in Settings");

    const reported = costDisplay(
      { reportedCostUsd: 0.03, estimatedCostUsd: 0.03, requests: 12, unpricedRequests: 0 },
      { showEstimates: false },
    );
    expect(reported.text).toBe("$0.03");
    expect(reported.estimated).toBe(false);
  });

  it("does not add reported cost to the estimated total", () => {
    // The backend already includes reported cost inside estimatedCostUsd, so
    // the total is max(estimated, reported) — never reported + estimated.
    const d = costDisplay({ reportedCostUsd: 2, estimatedCostUsd: 5, requests: 10, unpricedRequests: 0 });
    expect(d.text).toBe("$5.00");
    expect(d.estimated).toBe(true);
    const estimate = costDisplay({ reportedCostUsd: 0, estimatedCostUsd: 5, requests: 10, unpricedRequests: 0 });
    expect(estimate.text).toBe("$5.00");
    // Defensive: if estimated is somehow below reported, never show less than reported.
    const below = costDisplay({ reportedCostUsd: 5, estimatedCostUsd: 2, requests: 10, unpricedRequests: 0 });
    expect(below.text).toBe("$5.00");
    expect(below.estimated).toBe(false);
  });
});
