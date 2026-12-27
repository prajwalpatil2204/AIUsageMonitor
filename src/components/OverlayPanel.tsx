import { useEffect, useRef, useState } from "react";
import type { OverlayData } from "../types";
import { api, isTauri } from "../services/ipc";
import { useNow } from "../hooks";
import { ProviderQuotaBlockView } from "./QuotaCard";
import { classNames, formatRelative } from "../services/format";
import { ChevronDown, ChevronUp, Power, RefreshCw, Settings as SettingsIcon } from "lucide-react";

/**
 * The floating taskbar panel. Rendered inside a transparent, always-on-top
 * window positioned by the Rust overlay manager directly above the Windows
 * taskbar. It works independently of the main dashboard window.
 */
export function OverlayPanel() {
  const [data, setData] = useState<OverlayData | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const now = useNow(1000);
  const titleRef = useRef<HTMLDivElement>(null);
  const contentRef = useRef<HTMLDivElement>(null);
  const sentHeight = useRef(0);

  // The compact window is as tall as its content, so no limit is cut off.
  useEffect(() => {
    if (!isTauri || !data?.compact || !titleRef.current || !contentRef.current) return;
    // 30px: outer padding (16), list padding (12) and the panel border (2).
    const height = Math.ceil(titleRef.current.offsetHeight + contentRef.current.offsetHeight + 30);
    if (height === sentHeight.current) return;
    sentHeight.current = height;
    api.setOverlayContentHeight(height).catch(() => {
      sentHeight.current = 0;
    });
  }, [data]);

  const load = async () => {
    try {
      const next = await api.overlayData();
      setData(next);
      setError(null);
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    }
  };

  useEffect(() => {
    document.body.classList.add("overlay-window");
    load();
    const timer = window.setInterval(load, 5000);
    return () => {
      window.clearInterval(timer);
      document.body.classList.remove("overlay-window");
    };
  }, []);

  const refresh = async () => {
    setBusy(true);
    try {
      await api.collectNow();
      await load();
    } finally {
      setBusy(false);
    }
  };

  if (!data) {
    return (
      <div className="h-full w-full flex items-end justify-end p-2">
        <div className="card px-4 py-3 text-xs text-muted" style={{ boxShadow: "var(--shadow-overlay)" }}>
          {error ? `Waiting for the monitor… (${error})` : "Loading usage…"}
        </div>
      </div>
    );
  }

  const compact = data.compact;
  const blocks = data.overview.providers.filter((p) => !data.hiddenProviders.includes(p.providerId));

  // Compact mode keeps the panel short: hide blocks with no number at all when
  // at least one block has provider-reported data. If none has, show a short
  // note plus the first block. Expanded mode always shows everything.
  const hasNumber = (block: (typeof blocks)[number]) =>
    block.quotas.some(
      (q) => q.usedPercent !== null && q.availability !== "reset" && q.availability !== "unavailable",
    );
  let visibleBlocks = blocks;
  let noLiveQuota = false;
  if (compact && blocks.length > 0) {
    const anyReported = blocks.some((b) => b.hasProviderReportedData && hasNumber(b));
    if (anyReported) {
      const withNumbers = blocks.filter(hasNumber);
      if (withNumbers.length) visibleBlocks = withNumbers;
    } else {
      visibleBlocks = blocks.slice(0, 1);
      noLiveQuota = true;
    }
  }

  return (
    <div className="h-full w-full flex items-end justify-end p-2 select-none">
      <div
        className={classNames("w-full rounded-2xl overflow-hidden animate-in flex flex-col max-h-full")}
        style={{
          background: "color-mix(in srgb, var(--surface-raised) 94%, transparent)",
          border: "1px solid var(--border-strong)",
          boxShadow: "var(--shadow-overlay)",
          backdropFilter: "blur(18px) saturate(140%)",
          WebkitBackdropFilter: "blur(18px) saturate(140%)",
        }}
      >
        {/* title bar / drag region */}
        <div
          ref={titleRef}
          className="flex items-center justify-between px-3 py-2 shrink-0"
          data-tauri-drag-region
          style={{
            borderBottom: "1px solid var(--border)",
            background: "color-mix(in srgb, var(--text) 3%, transparent)",
          }}
        >
          <div className="flex items-center gap-2 min-w-0" data-tauri-drag-region>
            <span
              className={classNames(
                "w-1.5 h-1.5 rounded-full shrink-0",
                data.status.collecting
                  ? "bg-[color:var(--color-brand-400)] animate-pulse"
                  : data.status.running
                    ? "bg-[color:var(--color-accent-500)]"
                    : "bg-[color:var(--text-subtle)]",
              )}
            />
            <span className="text-[11px] font-semibold tracking-wide shrink-0 whitespace-nowrap" data-tauri-drag-region>
              AI Usage
            </span>
            <span className="text-[10px] text-subtle whitespace-nowrap" data-tauri-drag-region>
              {data.status.collecting ? "collecting…" : `updated ${formatRelative(data.overview.generatedAt, now)}`}
            </span>
          </div>
          <div className="flex items-center gap-0.5 shrink-0">
            <button
              className="btn btn-ghost !px-1.5 !py-1"
              title="Refresh now"
              aria-label="Refresh now"
              onClick={refresh}
              disabled={busy}
            >
              <RefreshCw size={13} className={busy ? "animate-spin" : undefined} />
            </button>
            <button
              className="btn btn-ghost !px-1.5 !py-1"
              title={compact ? "Expand" : "Compact"}
              aria-label={compact ? "Expand overlay" : "Compact overlay"}
              onClick={() => api.setOverlayCompact(!compact).then(load)}
            >
              {compact ? <ChevronUp size={14} /> : <ChevronDown size={14} />}
            </button>
            <button
              className="btn btn-ghost !px-1.5 !py-1"
              title="Open dashboard"
              aria-label="Open dashboard"
              onClick={() => api.openMainWindow("dashboard")}
            >
              <SettingsIcon size={13} />
            </button>
            <button
              className="btn btn-ghost !px-1.5 !py-1"
              title="Hide overlay"
              aria-label="Hide overlay"
              onClick={() => api.setOverlayVisible(false)}
            >
              <Power size={13} />
            </button>
          </div>
        </div>

        <div className={classNames("flex-1 min-h-0 overflow-y-auto", compact ? "px-2.5 py-1.5" : "px-3 py-2")}>
          <div ref={contentRef}>
          {blocks.length === 0 ? (
            <p className="text-[11px] text-muted py-3 px-1 leading-relaxed">
              No providers are being displayed. Enable an integration in the dashboard, or change which providers
              appear here in Settings → Overlay.
            </p>
          ) : (
            <div className={classNames("flex flex-col", compact ? "gap-1.5" : "gap-2.5")}>
              {noLiveQuota && (
                <p className="text-[11px] text-muted px-1 leading-snug">No live quota available</p>
              )}
              {visibleBlocks.map((block) => (
                <ProviderQuotaBlockView
                  key={block.providerId}
                  block={block}
                  compact={compact}
                  showResetTimes={data.showResetTimes}
                  showProgressBars={data.showProgressBars}
                  now={now}
                  highlighted={data.overview.mostRestrictiveProvider === block.providerId}
                  onClick={() => api.openMainWindow(`providers:${block.providerId}`)}
                />
              ))}
            </div>
          )}
          </div>
        </div>

        {!compact && (
          <div
            className="px-3 py-1.5 text-[10px] text-subtle flex items-center justify-between gap-2 shrink-0"
            style={{ borderTop: "1px solid var(--border)" }}
          >
            <span>
              {data.overview.anyProviderReported
                ? "Quota shown as reported by each provider"
                : "No provider-reported quota available yet"}
            </span>
            {!isTauri && <span className="text-[color:var(--color-warn-500)]">preview</span>}
          </div>
        )}
      </div>
    </div>
  );
}
