import { useEffect, useRef, useState, type ReactNode } from "react";
import { classNames, costDisplay, usageTone } from "../services/format";
import { useShowCostEstimates } from "../hooks";

/**
 * Shared cost renderer. Applies the project's honesty rules: positive
 * provider-reported cost is shown as reported, unknown prices show
 * "no price" instead of $0.00, partially unpriced totals carry a title and
 * hint, and estimates render as "—" when cost estimates are turned off.
 * The amount uses estimatedCostUsd, which already includes any reported cost.
 */
export function Cost({
  reportedCostUsd,
  estimatedCostUsd,
  requests,
  unpricedRequests,
  title,
  className,
}: {
  reportedCostUsd?: number | null;
  estimatedCostUsd?: number | null;
  requests?: number | null;
  unpricedRequests?: number | null;
  title?: string;
  className?: string;
}) {
  const showEstimates = useShowCostEstimates();
  const display = costDisplay(
    { reportedCostUsd, estimatedCostUsd, requests, unpricedRequests },
    { showEstimates },
  );
  return (
    <span
      className={classNames(display.noPrice && "text-subtle", className)}
      title={title ?? display.title}
      data-cost={display.noPrice ? "no-price" : display.estimated ? "estimate" : "reported"}
    >
      {display.text}
    </span>
  );
}

export function Card({
  children,
  className,
  padding = true,
}: {
  children: ReactNode;
  className?: string;
  padding?: boolean;
}) {
  return (
    <section className={classNames("card", padding && "p-4", className)}>{children}</section>
  );
}

export function SectionHeading({
  title,
  subtitle,
  actions,
}: {
  title: string;
  subtitle?: string;
  actions?: ReactNode;
}) {
  return (
    <div className="flex items-start justify-between gap-4 mb-3">
      <div>
        <h2 className="text-[15px] font-semibold tracking-tight">{title}</h2>
        {subtitle && <p className="text-xs text-muted mt-0.5 max-w-2xl">{subtitle}</p>}
      </div>
      {actions && <div className="flex items-center gap-2 shrink-0">{actions}</div>}
    </div>
  );
}

export function PageHeader({
  title,
  description,
  actions,
}: {
  title: string;
  description?: string;
  actions?: ReactNode;
}) {
  return (
    <header className="flex items-start justify-between gap-6 mb-5">
      <div>
        <h1 className="text-xl font-semibold tracking-tight">{title}</h1>
        {description && <p className="text-[13px] text-muted mt-1 max-w-3xl">{description}</p>}
      </div>
      {actions && <div className="flex items-center gap-2 shrink-0">{actions}</div>}
    </header>
  );
}

export function StatTile({
  label,
  value,
  hint,
  tone = "default",
  icon,
}: {
  label: string;
  value: ReactNode;
  hint?: ReactNode;
  tone?: "default" | "ok" | "warn" | "danger";
  icon?: ReactNode;
}) {
  const toneClass =
    tone === "ok"
      ? "text-[color:var(--color-accent-500)]"
      : tone === "warn"
        ? "text-[color:var(--color-warn-500)]"
        : tone === "danger"
          ? "text-[color:var(--color-danger-500)]"
          : "";
  return (
    <div className="card p-4 flex flex-col gap-1.5">
      <div className="flex items-center justify-between">
        <span className="label-xs">{label}</span>
        {icon && <span className="text-subtle">{icon}</span>}
      </div>
      <div className={classNames("text-2xl font-semibold tabular tracking-tight", toneClass)}>{value}</div>
      {hint && <div className="text-xs text-muted">{hint}</div>}
    </div>
  );
}

export function Badge({
  children,
  tone = "neutral",
  title,
}: {
  children: ReactNode;
  tone?: "neutral" | "ok" | "warn" | "danger" | "info";
  title?: string;
}) {
  const tones: Record<string, string> = {
    neutral: "",
    ok: "text-[color:var(--color-accent-500)] border-[color:color-mix(in_srgb,var(--color-accent-500)_35%,transparent)] bg-[color:color-mix(in_srgb,var(--color-accent-500)_10%,transparent)]",
    warn: "text-[color:var(--color-warn-500)] border-[color:color-mix(in_srgb,var(--color-warn-500)_35%,transparent)] bg-[color:color-mix(in_srgb,var(--color-warn-500)_10%,transparent)]",
    danger:
      "text-[color:var(--color-danger-500)] border-[color:color-mix(in_srgb,var(--color-danger-500)_35%,transparent)] bg-[color:color-mix(in_srgb,var(--color-danger-500)_10%,transparent)]",
    info: "text-[color:var(--color-brand-500)] border-[color:color-mix(in_srgb,var(--color-brand-500)_35%,transparent)] bg-[color:color-mix(in_srgb,var(--color-brand-500)_10%,transparent)]",
  };
  return (
    <span className={classNames("chip whitespace-nowrap", tones[tone])} title={title}>
      {children}
    </span>
  );
}

/** Usage progress bar. Never renders a number that does not exist. */
export function UsageBar({
  usedPercent,
  tone,
  height = 8,
  label,
  unknownLabel = "Not available",
}: {
  usedPercent: number | null | undefined;
  tone?: "ok" | "warn" | "danger" | "unknown";
  height?: number;
  label?: string;
  unknownLabel?: string;
}) {
  const resolved = tone ?? usageTone(usedPercent);
  const colour =
    resolved === "danger"
      ? "linear-gradient(90deg, var(--color-danger-400), var(--color-danger-500))"
      : resolved === "warn"
        ? "linear-gradient(90deg, var(--color-warn-400), var(--color-warn-500))"
        : resolved === "ok"
          ? "linear-gradient(90deg, var(--color-brand-400), var(--color-brand-500))"
          : "transparent";
  const pct = usedPercent === null || usedPercent === undefined ? 0 : Math.max(0, Math.min(100, usedPercent));
  return (
    <div
      className="w-full rounded-full overflow-hidden"
      style={{ height, background: "color-mix(in srgb, var(--text) 10%, transparent)" }}
      role="progressbar"
      aria-valuenow={usedPercent ?? undefined}
      aria-valuemin={0}
      aria-valuemax={100}
      aria-label={label ?? "usage"}
      title={usedPercent === null || usedPercent === undefined ? unknownLabel : `${pct.toFixed(1)}% used`}
    >
      <div
        className="h-full rounded-full transition-[width] duration-500"
        style={{ width: `${pct}%`, background: colour }}
      />
    </div>
  );
}

export function EmptyState({
  title,
  description,
  icon,
  action,
}: {
  title: string;
  description?: string;
  icon?: ReactNode;
  action?: ReactNode;
}) {
  return (
    <div className="flex flex-col items-center justify-center text-center py-10 px-6 gap-2">
      {icon && <div className="text-subtle mb-1">{icon}</div>}
      <p className="text-sm font-medium">{title}</p>
      {description && <p className="text-xs text-muted max-w-md leading-relaxed">{description}</p>}
      {action && <div className="mt-3">{action}</div>}
    </div>
  );
}

export function Skeleton({ className }: { className?: string }) {
  return (
    <div
      className={classNames("animate-pulse rounded-md", className)}
      style={{ background: "color-mix(in srgb, var(--text) 8%, transparent)" }}
    />
  );
}

export function Toggle({
  checked,
  onChange,
  label,
  ariaLabel,
  description,
  disabled,
}: {
  checked: boolean;
  onChange: (v: boolean) => void;
  label: string;
  ariaLabel?: string;
  description?: string;
  disabled?: boolean;
}) {
  return (
    <label className={classNames("flex items-start justify-between gap-4 py-2", disabled && "opacity-50")}>
      <span className="flex flex-col">
        {label && <span className="text-[13px] font-medium">{label}</span>}
        {description && <span className="text-xs text-muted mt-0.5 max-w-xl">{description}</span>}
      </span>
      <button
        type="button"
        role="switch"
        aria-checked={checked}
        aria-label={ariaLabel ?? label}
        disabled={disabled}
        onClick={() => onChange(!checked)}
        className="relative shrink-0 rounded-full transition-colors"
        style={{
          width: 40,
          height: 22,
          background: checked ? "var(--color-brand-500)" : "color-mix(in srgb, var(--text) 18%, transparent)",
        }}
      >
        <span
          className="absolute top-[3px] rounded-full bg-white transition-all"
          style={{ width: 16, height: 16, left: checked ? 21 : 3 }}
        />
      </button>
    </label>
  );
}

export function SelectField({
  label,
  value,
  onChange,
  options,
  description,
}: {
  label: string;
  value: string;
  onChange: (v: string) => void;
  options: Array<{ value: string; label: string }>;
  description?: string;
}) {
  return (
    <label className="flex items-center justify-between gap-4 py-2">
      <span className="flex flex-col">
        <span className="text-[13px] font-medium">{label}</span>
        {description && <span className="text-xs text-muted mt-0.5 max-w-xl">{description}</span>}
      </span>
      <select className="input min-w-40" value={value} onChange={(e) => onChange(e.target.value)}>
        {options.map((o) => (
          <option key={o.value} value={o.value}>
            {o.label}
          </option>
        ))}
      </select>
    </label>
  );
}

export function NumberField({
  label,
  value,
  onChange,
  min,
  max,
  step,
  suffix,
  description,
}: {
  label: string;
  value: number;
  onChange: (v: number) => void;
  min?: number;
  max?: number;
  step?: number;
  suffix?: string;
  description?: string;
}) {
  // The input keeps its own text while the user types so the field can be
  // cleared; the numeric value is committed on blur or Enter, never on every
  // keystroke. Callers (and the Rust settings types) expect integers unless a
  // fractional step is configured, so decimals are rounded before clamping.
  const [text, setText] = useState(() => String(value));
  const editing = useRef(false);

  useEffect(() => {
    if (!editing.current) setText(String(value));
  }, [value]);

  const commit = () => {
    editing.current = false;
    const trimmed = text.trim();
    const parsed = Number(trimmed);
    if (trimmed === "" || !Number.isFinite(parsed)) {
      setText(String(value));
      return;
    }
    let next = parsed;
    if (step === undefined || Number.isInteger(step)) next = Math.round(next);
    if (min !== undefined) next = Math.max(min, next);
    if (max !== undefined) next = Math.min(max, next);
    setText(String(next));
    if (next !== value) onChange(next);
  };

  return (
    <label className="flex items-center justify-between gap-4 py-2">
      <span className="flex flex-col">
        <span className="text-[13px] font-medium">{label}</span>
        {description && <span className="text-xs text-muted mt-0.5 max-w-xl">{description}</span>}
      </span>
      <span className="flex items-center gap-2">
        <input
          type="number"
          className="input w-28 tabular"
          value={text}
          min={min}
          max={max}
          step={step}
          onChange={(e) => {
            editing.current = true;
            setText(e.target.value);
          }}
          onBlur={commit}
          onKeyDown={(e) => {
            if (e.key === "Enter") {
              e.preventDefault();
              commit();
            } else if (e.key === "Escape") {
              editing.current = false;
              setText(String(value));
            }
          }}
        />
        {suffix && <span className="text-xs text-muted">{suffix}</span>}
      </span>
    </label>
  );
}

export function TextField({
  label,
  value,
  onChange,
  placeholder,
  description,
  type = "text",
  onBlur,
}: {
  label: string;
  value: string;
  onChange: (v: string) => void;
  placeholder?: string;
  description?: string;
  type?: string;
  onBlur?: () => void;
}) {
  return (
    <label className="flex items-center justify-between gap-4 py-2">
      <span className="flex flex-col">
        <span className="text-[13px] font-medium">{label}</span>
        {description && <span className="text-xs text-muted mt-0.5 max-w-xl">{description}</span>}
      </span>
      <input
        className="input w-72"
        type={type}
        value={value}
        placeholder={placeholder}
        onChange={(e) => onChange(e.target.value)}
        onBlur={onBlur}
      />
    </label>
  );
}

export function Banner({
  tone = "info",
  children,
  action,
}: {
  tone?: "info" | "warn" | "danger";
  children: ReactNode;
  action?: ReactNode;
}) {
  const styles: Record<string, string> = {
    info: "border-[color:color-mix(in_srgb,var(--color-brand-500)_35%,transparent)] bg-[color:color-mix(in_srgb,var(--color-brand-500)_8%,transparent)]",
    warn: "border-[color:color-mix(in_srgb,var(--color-warn-500)_40%,transparent)] bg-[color:color-mix(in_srgb,var(--color-warn-500)_10%,transparent)]",
    danger:
      "border-[color:color-mix(in_srgb,var(--color-danger-500)_40%,transparent)] bg-[color:color-mix(in_srgb,var(--color-danger-500)_10%,transparent)]",
  };
  return (
    <div className={classNames("rounded-xl border px-3.5 py-2.5 text-xs flex items-start justify-between gap-4", styles[tone])}>
      <div className="leading-relaxed">{children}</div>
      {action && <div className="shrink-0">{action}</div>}
    </div>
  );
}

export function KeyValueRow({ label, value, mono }: { label: string; value: ReactNode; mono?: boolean }) {
  return (
    <div className="flex items-start justify-between gap-6 py-1.5 text-[13px]">
      <span className="text-muted">{label}</span>
      <span className={classNames("text-right", mono && "font-mono text-xs")}>{value}</span>
    </div>
  );
}

export function DataTable<T>({
  rows,
  columns,
  emptyLabel = "No data yet",
  getKey,
  onRowClick,
  selectedKey,
}: {
  rows: T[];
  columns: Array<{
    key: string;
    header: string;
    render: (row: T) => ReactNode;
    align?: "left" | "right";
    width?: string;
    className?: string;
  }>;
  emptyLabel?: string;
  getKey: (row: T, index: number) => string;
  /** Makes the whole row clickable (e.g. to select a session). */
  onRowClick?: (row: T) => void;
  /** Key (from getKey) of the selected row, highlighted in the table. */
  selectedKey?: string | null;
}) {
  if (!rows.length) {
    return <div className="text-xs text-muted py-6 text-center">{emptyLabel}</div>;
  }
  return (
    <div className="overflow-x-auto -mx-2">
      <table className="w-full text-[13px] border-separate" style={{ borderSpacing: 0 }}>
        <thead>
          <tr>
            {columns.map((c) => (
              <th
                key={c.key}
                className={classNames(
                  "label-xs text-left px-2 pb-2 font-semibold whitespace-nowrap",
                  c.align === "right" && "text-right",
                  c.className,
                )}
                style={c.width ? { width: c.width } : undefined}
              >
                {c.header}
              </th>
            ))}
          </tr>
        </thead>
        <tbody>
          {rows.map((row, i) => {
            const key = getKey(row, i);
            const isSelected = selectedKey != null && selectedKey === key;
            return (
              <tr
                key={key}
                className={classNames("group", onRowClick && "cursor-pointer")}
                aria-selected={selectedKey != null ? isSelected : undefined}
                onClick={onRowClick ? () => onRowClick(row) : undefined}
                style={
                  isSelected
                    ? { background: "color-mix(in srgb, var(--color-brand-500) 11%, transparent)" }
                    : undefined
                }
              >
                {columns.map((c) => (
                  <td
                    key={c.key}
                    className={classNames(
                      "px-2 py-2 align-middle border-t",
                      c.align === "right" && "text-right tabular whitespace-nowrap",
                      c.className,
                    )}
                    style={{ borderColor: "var(--border)" }}
                  >
                    {c.render(row)}
                  </td>
                ))}
              </tr>
            );
          })}
        </tbody>
      </table>
    </div>
  );
}
