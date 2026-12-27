import {
  Area,
  AreaChart,
  Bar,
  BarChart,
  CartesianGrid,
  Cell,
  Legend,
  Line,
  LineChart,
  ResponsiveContainer,
  Tooltip,
  XAxis,
  YAxis,
} from "recharts";
import type { ModelUsageRow, ProviderUsageRow, TimeSeriesPoint } from "../types";
import { formatBucketLabel, formatTokens, formatUsd, type BucketType } from "../services/format";

const axisStyle = { fontSize: 11, fill: "var(--text-subtle)" };
const gridStroke = "color-mix(in srgb, var(--text) 10%, transparent)";

function ChartTooltip({ active, payload, label }: any) {
  if (!active || !payload?.length) return null;
  return (
    <div
      className="rounded-lg px-3 py-2 text-xs"
      style={{
        background: "var(--surface-raised)",
        border: "1px solid var(--border-strong)",
        boxShadow: "var(--shadow-card)",
      }}
    >
      <div className="font-medium mb-1">{label}</div>
      {payload.map((entry: any) => (
        <div key={entry.dataKey} className="flex items-center gap-2 tabular">
          <span className="w-2 h-2 rounded-sm" style={{ background: entry.color ?? entry.fill }} />
          <span className="text-muted">{entry.name}:</span>
          <span className="font-medium">
            {entry.dataKey?.toLowerCase().includes("cost") || entry.dataKey?.toLowerCase().includes("usd")
              ? formatUsd(entry.value)
              : formatTokens(entry.value)}
          </span>
        </div>
      ))}
    </div>
  );
}

/** Token trend (input / output / cache) bucketed by hour, day, week or month. */
export function TokenTrendChart({
  data,
  height = 220,
  bucket,
}: {
  data: TimeSeriesPoint[];
  height?: number;
  bucket?: BucketType;
}) {
  const rows = data.map((d) => ({
    ...d,
    label: formatBucketLabel(d.bucket, bucket),
  }));
  return (
    <ResponsiveContainer width="100%" height={height}>
      <AreaChart data={rows} margin={{ top: 6, right: 8, left: -18, bottom: 0 }}>
        <defs>
          <linearGradient id="gradInput" x1="0" y1="0" x2="0" y2="1">
            <stop offset="0%" stopColor="var(--color-brand-400)" stopOpacity={0.55} />
            <stop offset="100%" stopColor="var(--color-brand-400)" stopOpacity={0.04} />
          </linearGradient>
          <linearGradient id="gradOutput" x1="0" y1="0" x2="0" y2="1">
            <stop offset="0%" stopColor="var(--color-accent-400)" stopOpacity={0.5} />
            <stop offset="100%" stopColor="var(--color-accent-400)" stopOpacity={0.04} />
          </linearGradient>
        </defs>
        <CartesianGrid stroke={gridStroke} vertical={false} />
        <XAxis dataKey="label" tick={axisStyle} tickLine={false} axisLine={false} minTickGap={28} interval="preserveStartEnd" />
        <YAxis tick={axisStyle} tickLine={false} axisLine={false} tickFormatter={(v) => formatTokens(v)} width={54} />
        <Tooltip content={<ChartTooltip />} />
        <Legend wrapperStyle={{ fontSize: 11 }} />
        <Area
          type="monotone"
          dataKey="inputTokens"
          name="Input"
          stackId="1"
          stroke="var(--color-brand-500)"
          fill="url(#gradInput)"
          strokeWidth={1.6}
        />
        <Area
          type="monotone"
          dataKey="outputTokens"
          name="Output"
          stackId="1"
          stroke="var(--color-accent-500)"
          fill="url(#gradOutput)"
          strokeWidth={1.6}
        />
        <Area
          type="monotone"
          dataKey="cacheReadTokens"
          name="Cache read"
          stackId="1"
          stroke="var(--color-warn-400)"
          fill="color-mix(in srgb, var(--color-warn-400) 25%, transparent)"
          strokeWidth={1.2}
        />
      </AreaChart>
    </ResponsiveContainer>
  );
}

/** Cost trend — API-equivalent estimates and provider-reported cost. */
export function CostTrendChart({
  data,
  height = 200,
  bucket,
}: {
  data: TimeSeriesPoint[];
  height?: number;
  bucket?: BucketType;
}) {
  const rows = data.map((d) => ({ ...d, label: formatBucketLabel(d.bucket, bucket) }));
  return (
    <ResponsiveContainer width="100%" height={height}>
      <LineChart data={rows} margin={{ top: 6, right: 8, left: -18, bottom: 0 }}>
        <CartesianGrid stroke={gridStroke} vertical={false} />
        <XAxis dataKey="label" tick={axisStyle} tickLine={false} axisLine={false} minTickGap={28} interval="preserveStartEnd" />
        <YAxis tick={axisStyle} tickLine={false} axisLine={false} tickFormatter={(v) => formatUsd(v)} width={62} />
        <Tooltip content={<ChartTooltip />} />
        <Legend wrapperStyle={{ fontSize: 11 }} />
        <Line
          type="monotone"
          dataKey="estimatedCostUsd"
          name="API-equivalent estimate"
          stroke="var(--color-brand-500)"
          strokeWidth={2}
          dot={false}
        />
        <Line
          type="monotone"
          dataKey="reportedCostUsd"
          name="Reported by provider"
          stroke="var(--color-accent-500)"
          strokeWidth={2}
          dot={false}
        />
      </LineChart>
    </ResponsiveContainer>
  );
}

/** Horizontal bar chart of top models by tokens. */
export function ModelUsageChart({ models, height = 240 }: { models: ModelUsageRow[]; height?: number }) {
  const rows = models.slice(0, 8).map((m) => ({
    name: m.displayName,
    provider: m.providerId,
    totalTokens: m.totalTokens,
  }));
  const colours = [
    "var(--color-brand-500)",
    "var(--color-brand-400)",
    "var(--color-accent-500)",
    "var(--color-accent-400)",
    "var(--color-warn-400)",
    "var(--color-brand-300)",
    "var(--color-accent-400)",
    "var(--color-brand-200)",
  ];
  return (
    <ResponsiveContainer width="100%" height={height}>
      <BarChart data={rows} layout="vertical" margin={{ top: 4, right: 12, left: 10, bottom: 0 }}>
        <CartesianGrid stroke={gridStroke} horizontal={false} />
        <XAxis type="number" tick={axisStyle} tickLine={false} axisLine={false} tickFormatter={(v) => formatTokens(v)} />
        <YAxis type="category" dataKey="name" tick={axisStyle} tickLine={false} axisLine={false} width={140} />
        <Tooltip content={<ChartTooltip />} />
        <Bar dataKey="totalTokens" name="Tokens" radius={[0, 6, 6, 0]} barSize={16}>
          {rows.map((_, i) => (
            <Cell key={i} fill={colours[i % colours.length]} />
          ))}
        </Bar>
      </BarChart>
    </ResponsiveContainer>
  );
}

/** Provider comparison bars. */
export function ProviderComparisonChart({ providers, height = 220 }: { providers: ProviderUsageRow[]; height?: number }) {
  const rows = providers.map((p) => ({
    name: p.displayName,
    totalTokens: p.totalTokens,
    requests: p.requests,
  }));
  return (
    <ResponsiveContainer width="100%" height={height}>
      <BarChart data={rows} margin={{ top: 6, right: 8, left: -18, bottom: 0 }}>
        <CartesianGrid stroke={gridStroke} vertical={false} />
        <XAxis dataKey="name" tick={axisStyle} tickLine={false} axisLine={false} minTickGap={16} interval="preserveStartEnd" />
        <YAxis tick={axisStyle} tickLine={false} axisLine={false} tickFormatter={(v) => formatTokens(v)} width={54} />
        <Tooltip content={<ChartTooltip />} />
        <Legend wrapperStyle={{ fontSize: 11 }} />
        <Bar dataKey="totalTokens" name="Tokens" fill="var(--color-brand-500)" radius={[6, 6, 0, 0]} barSize={28} />
      </BarChart>
    </ResponsiveContainer>
  );
}

/** Quota history line for one window. */
export function QuotaHistoryChart({
  points,
  height = 180,
}: {
  points: Array<{ t: string; used: number; label: string }>;
  height?: number;
}) {
  return (
    <ResponsiveContainer width="100%" height={height}>
      <LineChart data={points} margin={{ top: 6, right: 8, left: -18, bottom: 0 }}>
        <CartesianGrid stroke={gridStroke} vertical={false} />
        <XAxis dataKey="t" tick={axisStyle} tickLine={false} axisLine={false} minTickGap={20} interval="preserveStartEnd" />
        <YAxis domain={[0, 100]} tick={axisStyle} tickLine={false} axisLine={false} tickFormatter={(v) => `${v}%`} width={44} />
        <Tooltip content={<ChartTooltip />} />
        <Line type="monotone" dataKey="used" name="Used %" stroke="var(--color-brand-500)" strokeWidth={2} dot={false} />
      </LineChart>
    </ResponsiveContainer>
  );
}
