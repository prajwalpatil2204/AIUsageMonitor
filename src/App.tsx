import { useCallback, useEffect, useState } from "react";
import type { AppSettings } from "./types";
import { api, usingPreviewData } from "./services/ipc";
import { AppShell, type PageKey } from "./layouts/AppShell";
import { Banner } from "./components/ui";
import { previewBannerText } from "./services/previewData";
import { DashboardPage } from "./pages/Dashboard";
import { ProvidersPage } from "./pages/Providers";
import { OpenCodePage } from "./pages/OpenCode";
import { ModelsPage } from "./pages/Models";
import { AnalyticsPage } from "./pages/Analytics";
import { SessionsPage } from "./pages/Sessions";
import { AlertsPage } from "./pages/Alerts";
import { SettingsPage } from "./pages/Settings";
import { OverlayPanel } from "./components/OverlayPanel";
import { ShowCostEstimatesContext, usePolling, useTheme } from "./hooks";
import { AlertTriangle } from "lucide-react";

/** Reads the window kind from the URL: `#/overlay` renders the taskbar panel. */
function currentRoute(): { overlay: boolean; page: PageKey; providerId: string | null } {
  const hash = typeof window !== "undefined" ? window.location.hash.replace(/^#\/?/, "") : "";
  const [path, query] = hash.split("?");
  if (path.startsWith("overlay")) {
    return { overlay: true, page: "dashboard", providerId: null };
  }
  const [pagePart, providerId] = path.split(":");
  const valid: PageKey[] = ["dashboard", "providers", "opencode", "models", "analytics", "sessions", "alerts", "settings"];
  const page = (valid.includes(pagePart as PageKey) ? pagePart : "dashboard") as PageKey;
  return { overlay: false, page, providerId: providerId || null };
}

export default function App() {
  const initial = currentRoute();
  const [isOverlay] = useState(initial.overlay);
  const [page, setPage] = useState<PageKey>(initial.page);
  const [selectedProvider, setSelectedProvider] = useState<string | null>(initial.providerId);
  const [collecting, setCollecting] = useState(false);
  const [overlayOverride, setOverlayOverride] = useState<boolean | null>(null);
  const [collectError, setCollectError] = useState<string | null>(null);

  const status = usePolling(() => api.monitorStatus(), 5_000, []);
  // Settings are polled so the header label follows changes made from the
  // overlay itself, the tray or the Settings page.
  const settingsQuery = usePolling(() => api.settings(), 5_000, []);
  const settings: AppSettings | null = settingsQuery.data;
  useTheme(settings?.theme ?? "system");

  const settingsOverlayEnabled = settings?.overlay.enabled;
  // Clear the optimistic override once the polled setting changes (or on the
  // first real load) so the label is always derived from the current setting.
  useEffect(() => {
    setOverlayOverride(null);
  }, [settingsOverlayEnabled]);
  const overlayVisible = overlayOverride ?? settingsOverlayEnabled ?? true;

  // Keep the URL in sync so the tray/overlay can deep-link to a page.
  useEffect(() => {
    if (isOverlay) return;
    const hash = selectedProvider && page === "providers" ? `#/${page}:${selectedProvider}` : `#/${page}`;
    if (window.location.hash !== hash) window.history.replaceState(null, "", hash);
  }, [page, selectedProvider, isOverlay]);

  useEffect(() => {
    const onHashChange = () => {
      const route = currentRoute();
      if (!route.overlay) {
        setPage(route.page);
        setSelectedProvider(route.providerId);
      }
    };
    window.addEventListener("hashchange", onHashChange);
    return () => window.removeEventListener("hashchange", onHashChange);
  }, []);

  const navigate = useCallback((next: PageKey) => {
    setPage(next);
    // The sidebar always opens a page itself, so "Providers" also leaves an
    // open provider detail.
    setSelectedProvider(null);
  }, []);

  const openProvider = useCallback((providerId: string) => {
    setSelectedProvider(providerId);
    setPage("providers");
  }, []);

  const collect = useCallback(async () => {
    setCollecting(true);
    setCollectError(null);
    try {
      await api.collectNow();
      status.refresh();
    } catch (e) {
      setCollectError(e instanceof Error ? e.message : String(e));
    } finally {
      setCollecting(false);
    }
  }, [status]);

  const toggleOverlay = useCallback(async () => {
    const previous = overlayVisible;
    const next = !previous;
    setOverlayOverride(next);
    try {
      await api.setOverlayVisible(next);
      settingsQuery.refresh();
    } catch {
      setOverlayOverride(previous);
    }
  }, [overlayVisible, settingsQuery]);

  if (isOverlay) {
    return <OverlayPanel />;
  }

  const showCostEstimates = settings?.showCostEstimates ?? true;

  return (
    <ShowCostEstimatesContext.Provider value={showCostEstimates}>
      <AppShell
        page={page}
        onNavigate={navigate}
        status={status.data}
        onCollect={collect}
        collecting={collecting}
        onToggleOverlay={toggleOverlay}
        overlayVisible={overlayVisible}
        banner={
          <>
            {usingPreviewData && (
              <div className="px-5 pt-3">
                <Banner tone="warn">{previewBannerText}</Banner>
              </div>
            )}
            {collectError && (
              <div className="px-5 pt-3">
                <Banner tone="danger">
                  <span className="inline-flex items-center gap-1.5">
                    <AlertTriangle size={13} /> Collection failed: {collectError}
                  </span>
                </Banner>
              </div>
            )}
          </>
        }
      >
        {page === "dashboard" && <DashboardPage onOpenProvider={openProvider} />}
        {page === "providers" && <ProvidersPage selectedProvider={selectedProvider} onSelect={setSelectedProvider} />}
        {page === "opencode" && <OpenCodePage onOpenProvider={openProvider} />}
        {page === "models" && <ModelsPage />}
        {page === "analytics" && <AnalyticsPage />}
        {page === "sessions" && <SessionsPage />}
        {page === "alerts" && <AlertsPage />}
        {page === "settings" && <SettingsPage />}
      </AppShell>
    </ShowCostEstimatesContext.Provider>
  );
}
