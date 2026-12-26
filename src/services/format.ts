// Formatting helpers. All timestamps arrive from the backend as RFC3339 UTC
// strings and are converted to the user's local timezone here — the only place
// where local time is applied.

export function formatNumber(n: number): string {
  if (!Number.isFinite(n)) return "0";
  return new Intl.NumberFormat().format(Math.round(n));
}

/** Compact token counts: 950, 12.4K, 3.1M, 1.2B */
export function formatTokens(n: number): string {
  if (!Number.isFinite(n) || n === 0) return "0";
  const abs = Math.abs(n);
  if (abs < 1000) return String(Math.round(n));
  if (abs < 1_000_000) return `${(n / 1000).toFixed(abs < 10_000 ? 1 : 0)}K`;
  if (abs < 1_000_000_000) return `${(n / 1_000_000).toFixed(abs < 10_000_000 ? 2 : 1)}M`;
  return `${(n / 1_000_000_000).toFixed(2)}B`;
}

export function formatUsd(n: number | null | undefined, currency = "USD"): string {
  if (n === null || n === undefined || !Number.isFinite(n)) return "—";
  if (n === 0) return "$0.00";
  if (currency !== "USD") {
    return new Intl.NumberFormat(undefined, { style: "currency", currency }).format(n);
  }
  if (n < 0.01) return `$${n.toFixed(4)}`;
  if (n < 1000) return `$${n.toFixed(2)}`;
  return `$${Math.round(n).toLocaleString()}`;
}

export function formatPercent(n: number | null | undefined, digits = 0): string {
  if (n === null || n === undefined || !Number.isFinite(n)) return "—";
  return `${n.toFixed(digits)}%`;
}

export function parseUtc(ts: string | null | undefined): Date | null {
  if (!ts) return null;
  const d = new Date(ts);
  return Number.isNaN(d.getTime()) ? null : d;
}

/** Local clock time, e.g. "6:50 PM". */
export function formatLocalTime(ts: string | null | undefined): string {
  const d = parseUtc(ts);
  if (!d) return "—";
  return d.toLocaleTimeString(undefined, { hour: "numeric", minute: "2-digit" });
}

/** Local weekday + time, e.g. "Wednesday 9:30 PM". */
export function formatLocalWeekdayTime(ts: string | null | undefined): string {
  const d = parseUtc(ts);
  if (!d) return "—";
  const time = d.toLocaleTimeString(undefined, { hour: "numeric", minute: "2-digit" });
  return `${d.toLocaleDateString(undefined, { weekday: "long" })} ${time}`;
}

export function formatLocalDateTime(ts: string | null | undefined): string {
  const d = parseUtc(ts);
  if (!d) return "—";
  return d.toLocaleString(undefined, {
    month: "short",
    day: "numeric",
    hour: "numeric",
    minute: "2-digit",
  });
}

export function formatLocalDate(ts: string | null | undefined): string {
  const d = parseUtc(ts);
  if (!d) return "—";
  return d.toLocaleDateString(undefined, { month: "short", day: "numeric", year: "numeric" });
}

/** "just now", "4 min ago", "2 h ago", "3 days ago" */
export function formatRelative(ts: string | null | undefined, now: Date = new Date()): string {
  const d = parseUtc(ts);
  if (!d) return "never";
  const secs = Math.round((now.getTime() - d.getTime()) / 1000);
  if (secs < 0) return formatCountdown(-secs) + " from now";
  if (secs < 45) return "just now";
  if (secs < 90) return "1 min ago";
  if (secs < 3600) return `${Math.round(secs / 60)} min ago`;
  if (secs < 86400) return `${Math.round(secs / 3600)} h ago`;
  const days = Math.round(secs / 86400);
  return days === 1 ? "yesterday" : `${days} days ago`;
}

/** Countdown from seconds: "2d 4h", "3h 12m", "8m", "now" */
export function formatCountdown(seconds: number | null | undefined): string {
  if (seconds === null || seconds === undefined || !Number.isFinite(seconds)) return "—";
  if (seconds <= 0) return "now";
  const d = Math.floor(seconds / 86400);
  const h = Math.floor((seconds % 86400) / 3600);
  const m = Math.floor((seconds % 3600) / 60);
  if (d > 0) return `${d}d ${h}h`;
  if (h > 0) return `${h}h ${m}m`;
  if (m > 0) return `${m}m`;
  return "<1m";
}

/** Live countdown computed from a reset timestamp. */
export function countdownTo(resetsAt: string | null | undefined, now: Date = new Date()): string {
  const d = parseUtc(resetsAt);
  if (!d) return "—";
  return formatCountdown(Math.round((d.getTime() - now.getTime()) / 1000));
}

export function formatBytes(bytes: number): string {
  if (!bytes) return "0 B";
  const units = ["B", "KB", "MB", "GB"];
  const i = Math.min(Math.floor(Math.log(bytes) / Math.log(1024)), units.length - 1);
  return `${(bytes / 1024 ** i).toFixed(i === 0 ? 0 : 1)} ${units[i]}`;
}

export function formatDuration(ms: number | null | undefined): string {
  if (ms === null || ms === undefined) return "—";
  if (ms < 1000) return `${ms} ms`;
  return `${(ms / 1000).toFixed(1)} s`;
}

/** Human label for a window type. */
export function windowTypeLabel(windowType: string): string {
  switch (windowType) {
    case "five-hour":
      return "5-hour";
    case "session":
      return "Session";
    case "daily":
      return "Daily";
    case "weekly":
      return "Weekly";
    case "monthly":
      return "Monthly";
    case "model-specific":
      return "Model";
    case "provider-specific":
      return "Provider";
    default:
      return "Custom";
  }
}

/** Source label shown next to every quota number. */
export function sourceLabel(source: string): string {
  switch (source) {
    case "provider-reported":
      return "Provider-reported";
    case "locally-estimated":
      return "Estimated";
    case "api-equivalent-cost":
      return "API-equivalent estimate";
    default:
      return "Not available";
  }
}

export function availabilityLabel(a: string): string {
  switch (a) {
    case "available":
      return "Live";
    case "stale":
      return "Stale";
    case "reset":
      return "Reset";
    case "error":
      return "Error";
    default:
      return "Unavailable";
  }
}

export function integrationStateLabel(state: string): string {
  switch (state) {
    case "active":
      return "Active";
    case "idle":
      return "Idle";
    case "not-detected":
      return "Not found";
    case "blocked":
      return "Restricted";
    case "error":
      return "Error";
    case "disabled":
      return "Disabled";
    case "needs-configuration":
      return "Needs setup";
    default:
      return state;
  }
}

/** Colour ramp for a usage bar based on how much is consumed. */
export function usageTone(usedPercent: number | null | undefined): "ok" | "warn" | "danger" | "unknown" {
  if (usedPercent === null || usedPercent === undefined) return "unknown";
  if (usedPercent >= 90) return "danger";
  if (usedPercent >= 75) return "warn";
  return "ok";
}

export function classNames(...parts: Array<string | false | null | undefined>): string {
  return parts.filter(Boolean).join(" ");
}

export function truncateMiddle(text: string, max = 42): string {
  if (text.length <= max) return text;
  const half = Math.floor((max - 1) / 2);
  return `${text.slice(0, half)}…${text.slice(-half)}`;
}
