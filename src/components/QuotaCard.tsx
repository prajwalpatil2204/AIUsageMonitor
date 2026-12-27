import type { EvaluatedQuota, ProviderQuotaBlock } from "../types";
import {
  availabilityLabel,
  classNames,
  countdownTo,
  formatLocalTime,
  formatLocalWeekdayTime,
  formatPercent,
  sourceLabel,
  windowTypeLabel,
} from "../services/format";
import { Badge, UsageBar } from "./ui";
import { AlertTriangle, Clock, Info } from "lucide-react";

/**
 * One quota window. Renders exactly what the backend reported:
 *  - a real percentage when the provider reported one,
 *  - an explicit "Not available" state when it did not.
 * The source of every number is always visible.
 */
export function QuotaRow({
  quota,
  compact,
  showResetTimes = true,
  showProgressBars = true,
  now = new Date(),
  highlight = false,
}: {
  quota: EvaluatedQuota;
  compact?: boolean;
  showResetTimes?: boolean;
  showProgressBars?: boolean;
  now?: Date;
  highlight?: boolean;
}) {
  // After a window resets there is no new reading yet: the old percentage
  // must not be presented as "0% used · 100% left".
  const isReset = quota.availability === "reset";
  const hasValue = !isReset && quota.usedPercent !== null && quota.availability !== "unavailable";
  const used = quota.usedPercent;
  const tone =
    !hasValue || used === null ? "unknown" : used >= 90 ? "danger" : used >= 75 ? "warn" : "ok";

  const resetText = (() => {
    if (!quota.resetsAt) return null;
    const short = quota.windowType === "weekly" || quota.windowType === "monthly";
    return short ? formatLocalWeekdayTime(quota.resetsAt) : formatLocalTime(quota.resetsAt);
  })();

  return (
    <div
      className={classNames(
        "flex flex-col gap-1.5 rounded-lg transition-colors",
        compact ? "py-1" : "py-2",
      )}
    >
      <div className="flex items-baseline justify-between gap-3">
        <div className="flex items-center gap-1.5 min-w-0">
          <span
            className={classNames(
              compact ? "text-[12px]" : "text-[13px]",
              "font-medium truncate",
              highlight && "text-[color:var(--text)]",
            )}
            title={quota.label}
          >
            {quota.label}
          </span>
          {quota.mostRestrictive && !compact && (
            <Badge tone={tone === "danger" ? "danger" : tone === "warn" ? "warn" : "info"}>Tightest</Badge>
          )}
          {quota.modelId && (
            <span className="text-[11px] text-subtle truncate" title={quota.modelId}>
              · {quota.modelId}
            </span>
          )}
        </div>
        <div className="flex items-baseline gap-1.5 shrink-0">
          {isReset ? (
            <span className="text-[11px] text-subtle inline-flex items-center gap-1">
              <Clock size={11} /> Reset, no new reading
            </span>
          ) : hasValue && compact ? (
            <>
              {quota.availability === "stale" && (
                <span title="This reading is older than your freshness threshold" className="self-center text-[color:var(--color-warn-500)]">
                  <AlertTriangle size={11} aria-label="Old reading" />
                </span>
              )}
              <span
                className={classNames(
                  "tabular font-semibold text-[12px]",
                  tone === "danger" && "text-[color:var(--color-danger-500)]",
                  tone === "warn" && "text-[color:var(--color-warn-500)]",
                )}
                title={`${formatPercent(used, 0)} used`}
              >
                {formatPercent(quota.remainingPercent, 0)} left
              </span>
              {showResetTimes && resetText && (
                <span className="text-[11px] text-subtle tabular" title={`Resets ${resetText}`}>
                  · resets in {countdownTo(quota.resetsAt, now)}
                </span>
              )}
            </>
          ) : hasValue ? (
            <>
              <span
                className={classNames(
                  "tabular font-semibold text-[13px]",
                  tone === "danger" && "text-[color:var(--color-danger-500)]",
                  tone === "warn" && "text-[color:var(--color-warn-500)]",
                )}
              >
                {formatPercent(used, 0)} used
              </span>
              {quota.remainingPercent !== null && (
                <span className="text-[11px] text-subtle tabular">
                  · {formatPercent(quota.remainingPercent, 0)} left
                </span>
              )}
            </>
          ) : (
            <span className="text-[11px] text-subtle inline-flex items-center gap-1">
              <Info size={12} /> Not available
            </span>
          )}
        </div>
      </div>

      {showProgressBars && (
        <UsageBar
          usedPercent={hasValue ? used : null}
          height={compact ? 5 : 7}
          label={quota.label}
          unknownLabel={isReset ? "Reset, no new reading" : "Not available"}
        />
      )}

      {/* The short overlay already has the reset time on the first line. */}
      {!compact && (
      <div className="flex items-center justify-between gap-3 text-[11px] text-muted">
        <span className="inline-flex items-center gap-1.5 truncate">
          <span
            className={classNames(
              "inline-block w-1.5 h-1.5 rounded-full shrink-0",
              quota.availability === "available"
                ? "bg-[color:var(--color-accent-500)]"
                : quota.availability === "stale"
                  ? "bg-[color:var(--color-warn-500)]"
                  : "bg-[color:var(--text-subtle)]",
            )}
          />
          {sourceLabel(quota.source)}
          {quota.availability !== "available" && ` · ${availabilityLabel(quota.availability)}`}
          {quota.windowMinutes ? ` · ${windowTypeLabel(quota.windowType)}` : ""}
        </span>
        {showResetTimes && (
          <span className="inline-flex items-center gap-1 shrink-0 tabular">
            {resetText ? (
              <>
                <Clock size={11} />
                {quota.windowType === "weekly" || quota.windowType === "monthly"
                  ? `Resets ${resetText}`
                  : `Resets at ${resetText}`}
                <span className="text-subtle">({countdownTo(quota.resetsAt, now)})</span>
              </>
            ) : isReset ? (
              <span className="text-subtle">Window reset · awaiting new reading</span>
            ) : hasValue ? (
              <span className="text-subtle">Reset time not reported</span>
            ) : null}
          </span>
        )}
      </div>
      )}

      {!compact && quota.detail && (
        <p className="text-[11px] text-subtle leading-relaxed">{quota.detail}</p>
      )}
      {!compact && quota.availability === "stale" && (
        <p className="text-[11px] text-[color:var(--color-warn-500)] inline-flex items-center gap-1">
          <AlertTriangle size={11} />
          This reading is older than your freshness threshold — the provider has not reported since.
        </p>
      )}
    </div>
  );
}

/** Provider block used in the overlay and on the dashboard. */
export function ProviderQuotaBlockView({
  block,
  compact,
  showResetTimes,
  showProgressBars,
  now,
  onClick,
  highlighted,
}: {
  block: ProviderQuotaBlock;
  compact?: boolean;
  showResetTimes?: boolean;
  showProgressBars?: boolean;
  now?: Date;
  onClick?: () => void;
  highlighted?: boolean;
}) {
  const planLine = [block.providerName.toUpperCase(), block.plan?.toUpperCase()].filter(Boolean).join(" ");
  // A "free" percentage only makes sense when at least one window has a
  // current reading (not reset / unavailable).
  const hasCurrentReading = block.quotas.some(
    (q) => q.usedPercent !== null && q.availability !== "reset" && q.availability !== "unavailable",
  );
  return (
    <div
      className={classNames(
        "rounded-xl",
        !compact && "p-3 border",
        onClick && "cursor-pointer hover:bg-[color:color-mix(in_srgb,var(--text)_4%,transparent)] transition-colors",
        highlighted && "ring-1 ring-[color:color-mix(in_srgb,var(--color-brand-500)_45%,transparent)]",
      )}
      style={!compact ? { borderColor: "var(--border)" } : undefined}
      onClick={onClick}
      role={onClick ? "button" : undefined}
      tabIndex={onClick ? 0 : undefined}
      onKeyDown={
        onClick
          ? (e) => {
              if (e.key === "Enter" || e.key === " ") {
                e.preventDefault();
                onClick();
              }
            }
          : undefined
      }
    >
      <div className="flex items-center justify-between gap-2 mb-1">
        <div className="flex items-center gap-2 min-w-0">
          <span className={classNames("label-xs", compact ? "text-[10px]" : "")}>{planLine}</span>
          {block.accountLabel && !compact && (
            <span className="text-[11px] text-subtle truncate">{block.accountLabel}</span>
          )}
        </div>
        {!compact && hasCurrentReading && block.tightestRemainingPercent !== null && (
          <span className="text-[11px] text-subtle tabular shrink-0">
            {formatPercent(block.tightestRemainingPercent, 0)} free
          </span>
        )}
      </div>

      <div className={classNames("flex flex-col", compact ? "gap-0.5" : "gap-2")}>
        {block.quotas.map((q) => (
          <QuotaRow
            key={`${q.providerId}-${q.label}-${q.modelId ?? ""}`}
            quota={q}
            compact={compact}
            showResetTimes={showResetTimes}
            showProgressBars={showProgressBars}
            now={now}
            highlight={q.mostRestrictive}
          />
        ))}
      </div>

      {block.availabilityNote && (
        <p className="text-[11px] text-subtle mt-1.5 leading-relaxed">{block.availabilityNote}</p>
      )}
    </div>
  );
}
