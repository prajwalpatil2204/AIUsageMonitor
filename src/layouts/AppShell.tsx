import type { ReactNode } from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import {
  Activity,
  BarChart3,
  Bell,
  Boxes,
  Cpu,
  Gauge,
  LayoutDashboard,
  Layers,
  PanelBottom,
  Minus,
  Settings as SettingsIcon,
  Square,
  X,
} from "lucide-react";
import type { MonitorStatus } from "../types";
import { classNames, formatRelative } from "../services/format";

export type PageKey =
  | "dashboard"
  | "providers"
  | "opencode"
  | "models"
  | "analytics"
  | "sessions"
  | "alerts"
  | "settings";

const NAV: Array<{ key: PageKey; label: string; icon: ReactNode; hint: string }> = [
  { key: "dashboard", label: "Dashboard", icon: <LayoutDashboard size={16} />, hint: "Overview & quota" },
  { key: "providers", label: "Providers", icon: <Boxes size={16} />, hint: "Integrations & health" },
  { key: "opencode", label: "OpenCode", icon: <Layers size={16} />, hint: "Providers & models" },
  { key: "models", label: "Models", icon: <Cpu size={16} />, hint: "Per-model usage" },
  { key: "analytics", label: "Analytics", icon: <BarChart3 size={16} />, hint: "Trends & reports" },
  { key: "sessions", label: "Sessions", icon: <Activity size={16} />, hint: "Activity history" },
  { key: "alerts", label: "Alerts", icon: <Bell size={16} />, hint: "Thresholds & rules" },
  { key: "settings", label: "Settings", icon: <SettingsIcon size={16} />, hint: "Configuration" },
];

/** Minimize / maximize / close for the frameless window. */
function WindowControls() {
  const win = getCurrentWindow();
  return (
    <div className="flex items-center gap-1 ml-1 pl-3 border-l" style={{ borderColor: "var(--border)" }}>
      <button className="btn" title="Minimize" aria-label="Minimize" onClick={() => void win.minimize()}>
        <Minus size={14} />
      </button>
      <button className="btn" title="Maximize or restore" aria-label="Maximize or restore" onClick={() => void win.toggleMaximize()}>
        <Square size={12} />
      </button>
      <button className="btn" title="Close to tray" aria-label="Close" onClick={() => void win.close()}>
        <X size={14} />
      </button>
    </div>
  );
}

export function AppShell({
  page,
  onNavigate,
  status,
  onCollect,
  collecting,
  onToggleOverlay,
  overlayVisible,
  children,
  banner,
}: {
  page: PageKey;
  onNavigate: (p: PageKey) => void;
  status: MonitorStatus | null;
  onCollect: () => void;
  collecting: boolean;
  onToggleOverlay: () => void;
  overlayVisible: boolean;
  children: ReactNode;
  banner?: ReactNode;
}) {
  return (
    <div className="h-full flex flex-col" style={{ background: "var(--surface)" }}>
      {/* Title bar (drag region for the frameless window) */}
      <header
        className="flex items-center justify-between px-4 h-12 shrink-0 select-none"
        data-tauri-drag-region
        style={{
          borderBottom: "1px solid var(--border)",
          background: "color-mix(in srgb, var(--surface-raised) 92%, transparent)",
        }}
      >
        <div className="flex items-center gap-2.5" data-tauri-drag-region>
          <span
            className="grid place-items-center w-7 h-7 rounded-lg text-white"
            style={{ background: "linear-gradient(145deg, var(--color-brand-400), var(--color-brand-600))" }}
          >
            <Gauge size={15} />
          </span>
          <div className="leading-tight" data-tauri-drag-region>
            <div className="text-[13px] font-semibold tracking-tight">AI Usage Monitor</div>
            <div className="text-[10px] text-subtle">
              {status?.collecting
                ? "Collecting provider data…"
                : status?.lastRunAt
                  ? `Last sync ${formatRelative(status.lastRunAt)}`
                  : "Waiting for first sync"}
            </div>
          </div>
        </div>
        <div className="flex items-center gap-2">
          <button className="btn" onClick={onToggleOverlay} title="Show or hide the taskbar overlay">
            <PanelBottom size={14} />
            {overlayVisible ? "Hide overlay" : "Show overlay"}
          </button>
          <button className="btn btn-primary" onClick={onCollect} disabled={collecting}>
            {collecting ? "Collecting…" : "Collect now"}
          </button>
          <WindowControls />
        </div>
      </header>

      {banner}

      <div className="flex-1 flex min-h-0">
        <nav
          className="w-[212px] shrink-0 py-3 px-2.5 flex flex-col gap-0.5 overflow-y-auto"
          style={{ borderRight: "1px solid var(--border)", background: "var(--surface-raised)" }}
          aria-label="Main navigation"
        >
          {NAV.map((item) => (
            <button
              key={item.key}
              onClick={() => onNavigate(item.key)}
              className={classNames(
                "flex items-center gap-2.5 rounded-lg px-2.5 py-2 text-left transition-colors",
                page === item.key ? "font-semibold" : "hover:bg-[color:color-mix(in_srgb,var(--text)_5%,transparent)]",
              )}
              style={
                page === item.key
                  ? {
                      background: "color-mix(in srgb, var(--color-brand-500) 13%, transparent)",
                      color: "var(--color-brand-500)",
                    }
                  : undefined
              }
              aria-current={page === item.key ? "page" : undefined}
            >
              <span className="shrink-0">{item.icon}</span>
              <span className="flex flex-col min-w-0">
                <span className="text-[13px] truncate">{item.label}</span>
                <span className="text-[10px] text-subtle truncate">{item.hint}</span>
              </span>
            </button>
          ))}

          <div className="mt-auto px-2.5 pt-3 text-[10px] text-subtle leading-relaxed">
            <div className="flex items-center gap-1.5 mb-1">
              <span
                className={classNames(
                  "w-1.5 h-1.5 rounded-full",
                  status?.running ? "bg-[color:var(--color-accent-500)]" : "bg-[color:var(--color-danger-500)]",
                )}
              />
              {status?.running ? "Monitoring active" : "Monitoring paused"}
            </div>
            <div>
              {status ? `${status.providersActive}/${status.providersTotal} providers` : "—"}
              {status?.refreshIntervalSecs ? ` · every ${Math.round(status.refreshIntervalSecs / 60) || 1} min` : ""}
            </div>
          </div>
        </nav>

        <main className="flex-1 min-w-0 overflow-y-auto px-5 py-5">{children}</main>
      </div>
    </div>
  );
}
