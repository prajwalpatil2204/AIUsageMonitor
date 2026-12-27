import { useEffect, useState } from "react";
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
            <span className="text-[11px] font-semibold tracking-wide truncate" data-tauri-drag-region>
              AI USAGE MONITOR
            </span>
            <span className="text-[10px] text-subtle truncate" data-tauri-drag-region>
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
          {blocks.length === 0 ? (
            <p className="text-[11px] text-muted py-3 px-1 leading-relaxed">
              No providers are being displayed. Enable an integration in the dashboard, or change which providers
              appear here in Settings → Overlay.
            </p>
          ) : (
            <div className={classNames("flex flex-col", compact ? "gap-1.5" : "gap-2.5")}>
              {blocks.map((block) => (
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
