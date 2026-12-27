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

/** Signed percent change for period comparisons: "+678%", "-12%", "0%". */
export function formatSignedPercent(n: number | null | undefined, digits = 0): string {
  if (n === null || n === undefined || !Number.isFinite(n)) return "—";
  const sign = n > 0 ? "+" : "";
  return `${sign}${n.toFixed(digits)}%`;
}

// ---------------------------------------------------------------------------
// Time-series bucket labels
// ---------------------------------------------------------------------------

export type BucketType = "hour" | "day" | "week" | "month";

const MONTHS_SHORT = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

function monthShort(month: number): string {
  return MONTHS_SHORT[month - 1] ?? String(month);
}

/**
 * Formats a local-time series bucket by its shape. The parts are read from the
 * string directly and never passed through `new Date(...)`, so a local bucket
 * is never shifted by the timezone.
 *  - hour  "2026-12-27T13" -> "27 Dec, 1 PM"
 *  - day   "2026-12-27"    -> "27 Dec"
 *  - week  "2026-12-21"    -> "Week of 21 Dec" (Monday's date)
 *  - month "2026-12"       -> "Dec 2026"
 */
export function formatBucketLabel(bucket: string, type?: BucketType): string {
  const raw = (bucket ?? "").trim();
  if (!raw) return "";
  const kind: BucketType | null =
    type ??
    (raw.length >= 13 && raw[10] === "T"
      ? "hour"
      : /^\d{4}-\d{2}$/.test(raw)
        ? "month"
        : /^\d{4}-\d{2}-\d{2}$/.test(raw)
          ? "day"
          : null);
  if (!kind) return raw;

  if (kind === "month") {
    const m = /^(\d{4})-(\d{2})/.exec(raw);
    if (!m) return raw;
    return `${monthShort(Number(m[2]))} ${m[1]}`;
  }

  if (kind === "hour") {
    const m = /^(\d{4})-(\d{2})-(\d{2})[T ](\d{2})/.exec(raw);
    if (!m) return raw;
    const day = Number(m[3]);
    const mon = monthShort(Number(m[2]));
    const hour24 = Number(m[4]);
    const hour12 = hour24 % 12 === 0 ? 12 : hour24 % 12;
    const ampm = hour24 < 12 ? "AM" : "PM";
    return `${day} ${mon}, ${hour12} ${ampm}`;
  }

  const m = /^(\d{4})-(\d{2})-(\d{2})/.exec(raw);
  if (!m) return raw;
  const dayLabel = `${Number(m[3])} ${monthShort(Number(m[2]))}`;
  return kind === "week" ? `Week of ${dayLabel}` : dayLabel;
}

// ---------------------------------------------------------------------------
// Cost display
// ---------------------------------------------------------------------------

export interface CostFields {
  reportedCostUsd?: number | null;
  estimatedCostUsd?: number | null;
  requests?: number | null;
  unpricedRequests?: number | null;
}

export interface CostDisplay {
  /** Text to show wherever the cost is rendered. */
  text: string;
  /** Tooltip explaining where the number comes from. */
  title: string;
  /** Short extra line for stat tiles (unpriced requests, or estimates turned off). */
  hint?: string;
  /** True when the amount is an API-equivalent estimate rather than reported. */
  estimated: boolean;
  /** True when no price is known for any request. */
  noPrice: boolean;
  /** True when an estimate was suppressed because estimates are turned off. */
  estimatesOff: boolean;
}

function unpricedRequestsText(n: number): string {
  return n === 1
    ? "1 request has no known price"
    : `${formatNumber(n)} requests have no known price`;
}

/**
 * Describes a cost the same way everywhere.
 * `estimatedCostUsd` already contains any provider-reported cost stored by the
 * backend, so the full amount for aggregates that mix reported and estimated
 * records is `max(estimatedCostUsd, reportedCostUsd)` — never the sum.
 *  - estimates on: the total is shown. When every dollar is provider-reported
 *    the title says so; when estimated cost is higher (some records only have
 *    an estimate) the title mentions both sources.
 *  - estimates off: only provider-reported cost stays visible; otherwise "—".
 *  - "no price" is shown only when reported and estimated are both 0 and every
 *    request is unpriced, instead of a misleading $0.00.
 *  - when some requests are unpriced the amount is kept with a title/hint.
 */
export function costDisplay(
  fields: CostFields,
  options: { showEstimates?: boolean; currency?: string } = {},
): CostDisplay {
  const showEstimates = options.showEstimates !== false;
  const currency = options.currency ?? "USD";
  const reported = fields.reportedCostUsd ?? 0;
  const estimated = fields.estimatedCostUsd ?? 0;
  const requests = fields.requests ?? 0;
  const unpriced = Math.max(0, fields.unpricedRequests ?? 0);
  const unpricedHint = unpriced > 0 ? unpricedRequestsText(unpriced) : undefined;
  const reportedTitle = (base: string) => (unpricedHint ? `${base} · ${unpricedHint}` : base);

  if (!showEstimates) {
    if (reported > 0) {
      return {
        text: formatUsd(reported, currency),
        title: reportedTitle("Reported by the provider"),
        hint: unpricedHint,
        estimated: false,
        noPrice: false,
        estimatesOff: false,
      };
    }
    return {
      text: "—",
      title: "Cost estimates are turned off in Settings",
      hint: "Cost estimates are turned off in Settings",
      estimated: false,
      noPrice: false,
      estimatesOff: true,
    };
  }

  if (reported > 0) {
    const mixed = estimated - reported > 1e-9;
    if (mixed) {
      return {
        text: formatUsd(Math.max(estimated, reported), currency),
        title: reportedTitle("Reported by the provider plus API-equivalent estimates"),
        hint: unpricedHint,
        estimated: true,
        noPrice: false,
        estimatesOff: false,
      };
    }
    return {
      text: formatUsd(reported, currency),
      title: reportedTitle("Reported by the provider"),
      hint: unpricedHint,
      estimated: false,
      noPrice: false,
      estimatesOff: false,
    };
  }

  if (estimated <= 0 && requests > 0 && unpriced >= requests) {
    return {
      text: "no price",
      title: "No price configured for this model",
      estimated: true,
      noPrice: true,
      estimatesOff: false,
    };
  }

  if (unpriced > 0) {
    return {
      text: formatUsd(estimated, currency),
      title: `API-equivalent estimate for priced requests · ${unpricedHint}`,
      hint: unpricedHint,
      estimated: true,
      noPrice: false,
      estimatesOff: false,
    };
  }

  return {
    text: formatUsd(estimated, currency),
    title: "API-equivalent estimate from list prices",
    estimated: true,
    noPrice: false,
    estimatesOff: false,
  };
}

// ---------------------------------------------------------------------------
// Provider activity wording
// ---------------------------------------------------------------------------

/** States where nothing was ever read successfully, so "Last checked" is honest. */
export function isUnconfiguredState(state: string): boolean {
  return state === "not-detected" || state === "needs-configuration" || state === "disabled";
}

/**
 * "Last successful read 4 min ago" for providers that deliver data; for
 * not-detected / needs-configuration / disabled it says "Last checked …"
 * instead of implying a successful read.
 */
export function providerActivityText(
  provider: { state: string; lastSuccessAt: string | null; lastAttemptAt: string | null },
  now: Date = new Date(),
  readVerb = "Last successful read",
): string {
  if (isUnconfiguredState(provider.state)) {
    const ts = provider.lastAttemptAt ?? provider.lastSuccessAt;
    return ts ? `Last checked ${formatRelative(ts, now)}` : "Not checked yet";
  }
  return provider.lastSuccessAt ? `${readVerb} ${formatRelative(provider.lastSuccessAt, now)}` : "Not read yet";
}
