import { describe, expect, it } from "vitest";
import {
  classNames,
  countdownTo,
  formatBytes,
  formatCountdown,
  formatNumber,
  formatPercent,
  formatRelative,
  formatTokens,
  formatUsd,
  integrationStateLabel,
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
});
