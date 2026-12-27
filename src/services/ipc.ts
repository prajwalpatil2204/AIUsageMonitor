// Typed IPC layer between the React frontend and the Rust backend.
//
// Every authoritative number (usage, quota, cost, status) is computed in Rust
// and merely displayed here. When the app is opened in a plain browser during
// development there is no Tauri bridge; in that case — and only in that case —
// a clearly labelled *preview dataset* is returned so the UI can be developed.
// The preview data is never used inside the desktop application, and the UI
// shows an explicit banner while it is active.

import type {
  AlertConfigRow,
  AnalyticsResponse,
  AppSettings,
  CollectSummary,
  DashboardSummary,
  Diagnostics,
  ModelDirectoryEntry,
  MonitorStatus,
  NotificationRow,
  OpenCodeOverview,
  OverlayData,
  PriceRow,
  ProviderDetail,
  ProviderInfo,
  QuotaOverview,
  SessionDetail,
  SessionRow,
  SyncHistoryRow,
  UsageFilter,
} from "../types";
import { previewApi } from "./previewData";

export const isTauri =
  typeof window !== "undefined" &&
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  Boolean((window as any).__TAURI_INTERNALS__ || (window as any).__TAURI__);

export const usingPreviewData = !isTauri;

async function invoke<T>(command: string, args?: Record<string, unknown>): Promise<T> {
  if (!isTauri) {
    return previewApi<T>(command, args);
  }
  const { invoke: tauriInvoke } = await import("@tauri-apps/api/core");
  return tauriInvoke<T>(command, args);
}

// ---------------------------------------------------------------------------
// Queries
// ---------------------------------------------------------------------------

export const api = {
  dashboardSummary: () => invoke<DashboardSummary>("get_dashboard_summary"),
  quotaOverview: () => invoke<QuotaOverview>("get_quota_overview"),
  overlayData: () => invoke<OverlayData>("get_overlay_data"),
  providers: () => invoke<ProviderInfo[]>("get_providers"),
  providerDetail: (providerId: string, days = 30) =>
    invoke<ProviderDetail>("get_provider_detail", { providerId, days }),
  models: (filter: UsageFilter) => invoke<ModelDirectoryEntry[]>("get_models", { filter }),
  analytics: (days: number, bucket: string, filter: UsageFilter) =>
    invoke<AnalyticsResponse>("get_analytics", { days, bucket, filter }),
  sessions: (toolId: string | null, limit: number) =>
    invoke<SessionRow[]>("get_sessions", { toolId, limit }),
  sessionDetail: (sessionId: string) => invoke<SessionDetail>("get_session_detail", { sessionId }),
  opencodeOverview: (days: number) => invoke<OpenCodeOverview>("get_opencode_overview", { days }),
  alerts: () => invoke<AlertConfigRow[]>("get_alert_configs"),
  notifications: (limit: number) => invoke<NotificationRow[]>("get_notifications", { limit }),
  syncHistory: (limit: number) => invoke<SyncHistoryRow[]>("get_sync_history", { limit }),
  settings: () => invoke<AppSettings>("get_settings"),
  monitorStatus: () => invoke<MonitorStatus>("get_monitor_status"),
  diagnostics: () => invoke<Diagnostics>("get_diagnostics"),
  prices: () => invoke<PriceRow[]>("get_prices"),
  autostartEnabled: () => invoke<boolean>("get_autostart"),

  // -------------------------------------------------------------------------
  // Commands
  // -------------------------------------------------------------------------
  collectNow: () => invoke<CollectSummary>("collect_now"),
  collectProvider: (providerId: string) => invoke<CollectSummary>("collect_provider_now", { providerId }),
  saveSettings: (settings: AppSettings) => invoke<AppSettings>("save_settings", { settings }),
  setProviderEnabled: (providerId: string, enabled: boolean) =>
    invoke<void>("set_provider_enabled", { providerId, enabled }),
  setProviderConfig: (providerId: string, config: Record<string, string>) =>
    invoke<void>("set_provider_config", { providerId, config }),
  setProviderSecret: (providerId: string, secret: string) =>
    invoke<void>("set_provider_secret", { providerId, secret }),
  clearProviderSecret: (providerId: string) => invoke<void>("clear_provider_secret", { providerId }),
  saveAlertConfig: (config: AlertConfigRow) => invoke<void>("save_alert_config", { config }),
  deleteAlertConfig: (id: string) => invoke<void>("delete_alert_config", { id }),
  markNotificationsRead: () => invoke<void>("mark_notifications_read"),
  setAutostart: (enabled: boolean) => invoke<boolean>("set_autostart", { enabled }),
  setOverlayCompact: (compact: boolean) => invoke<void>("set_overlay_compact", { compact }),
  setOverlayContentHeight: (height: number) => invoke<void>("set_overlay_content_height", { height }),
  setOverlayVisible: (visible: boolean) => invoke<void>("set_overlay_visible", { visible }),
  openMainWindow: (page?: string) => invoke<void>("open_main_window", { page }),
  hideToTray: () => invoke<void>("hide_to_tray"),
  quitApp: () => invoke<void>("quit_app"),
  exportData: (format: "json" | "csv", path: string | null) =>
    invoke<string>("export_data", { format, path }),
  backupDatabase: (path: string | null) => invoke<string>("backup_database", { path }),
  restoreDatabase: (path: string) => invoke<void>("restore_database", { path }),
  openDataFolder: () => invoke<void>("open_data_folder"),
  openLogFile: () => invoke<void>("open_log_file"),
  savePrice: (price: PriceRow) => invoke<void>("save_price", { price }),
  deletePrice: (id: number) => invoke<void>("delete_price", { id }),
  claudeBridgeSnippet: () => invoke<string>("get_claude_bridge_snippet"),
};

export type Api = typeof api;
