import { useEffect, useState } from "react";
import type { AppSettings } from "../types";
import { api } from "../services/ipc";
import { useAction, usePolling, useTheme } from "../hooks";
import {
  Badge,
  Banner,
  Card,
  DataTable,
  KeyValueRow,
  NumberField,
  PageHeader,
  SectionHeading,
  SelectField,
  TextField,
  Toggle,
} from "../components/ui";
import { classNames, formatBytes, formatLocalDateTime } from "../services/format";
import { Database, FolderOpen, HardDrive, Monitor, Moon, RefreshCw, Save, Sun, Trash2 } from "lucide-react";

type SectionKey = "general" | "overlay" | "notifications" | "providers" | "database" | "diagnostics" | "pricing";

const SECTIONS: Array<{ key: SectionKey; label: string }> = [
  { key: "general", label: "General" },
  { key: "overlay", label: "Overlay" },
  { key: "notifications", label: "Notifications" },
  { key: "providers", label: "Providers & data" },
  { key: "database", label: "Database" },
  { key: "pricing", label: "Pricing" },
  { key: "diagnostics", label: "Diagnostics" },
];

export function SettingsPage() {
  const [section, setSection] = useState<SectionKey>("general");
  const settingsQuery = usePolling(() => api.settings(), 60_000, []);
  const providersQuery = usePolling(() => api.providers(), 60_000, []);
  const [draft, setDraft] = useState<AppSettings | null>(null);
  const [savedNote, setSavedNote] = useState<string | null>(null);
  const [autostart, setAutostartState] = useState(false);

  useEffect(() => {
    if (settingsQuery.data && !draft) setDraft(settingsQuery.data);
  }, [settingsQuery.data, draft]);

  useEffect(() => {
    api.autostartEnabled().then(setAutostartState).catch(() => setAutostartState(false));
  }, []);

  useTheme(draft?.theme ?? "system");

  const save = useAction(async () => {
    if (!draft) return;
    const saved = await api.saveSettings(draft);
    setDraft(saved);
    setSavedNote("Settings saved");
    window.setTimeout(() => setSavedNote(null), 2500);
  });

  if (!draft) {
    return (
      <div className="animate-in">
        <PageHeader title="Settings" />
        <Card>Loading settings…</Card>
      </div>
    );
  }

  const patch = (updater: (d: AppSettings) => AppSettings) => setDraft((d) => (d ? updater(d) : d));

  return (
    <div className="animate-in">
      <PageHeader
        title="Settings"
        description="Monitoring behaviour, overlay, notifications, provider configuration, database management and diagnostics."
        actions={
          <button className="btn btn-primary" onClick={() => save.run()} disabled={save.pending}>
            <Save size={13} /> {save.pending ? "Saving…" : "Save changes"}
          </button>
        }
      />

      {savedNote && (
        <div className="mb-4">
          <Banner tone="info">{savedNote}</Banner>
        </div>
      )}
      {save.error && (
        <div className="mb-4">
          <Banner tone="danger">{save.error}</Banner>
        </div>
      )}

      <div className="flex items-center gap-1.5 mb-4 flex-wrap">
        {SECTIONS.map((s) => (
          <button
            key={s.key}
            className="btn"
            style={
              section === s.key
                ? {
                    background: "color-mix(in srgb, var(--color-brand-500) 14%, transparent)",
                    borderColor: "color-mix(in srgb, var(--color-brand-500) 40%, transparent)",
                    color: "var(--color-brand-500)",
                  }
                : undefined
            }
            onClick={() => setSection(s.key)}
          >
            {s.label}
          </button>
        ))}
      </div>

      {section === "general" && (
        <div className="grid grid-cols-1 lg:grid-cols-2 gap-4">
          <Card>
            <SectionHeading title="Monitoring" subtitle="How often AI Usage Monitor collects data from your AI tools." />
            <NumberField
              label="Refresh interval"
              description="How often the background service polls provider data. Minimum 30 seconds."
              value={draft.refreshIntervalSecs}
              min={30}
              max={3600}
              step={30}
              suffix="seconds"
              onChange={(v) => patch((d) => ({ ...d, refreshIntervalSecs: v }))}
            />
            <NumberField
              label="Treat readings as stale after"
              description="Older provider readings are flagged as stale rather than shown as current."
              value={Math.round(draft.staleAfterSecs / 60)}
              min={1}
              max={1440}
              suffix="minutes"
              onChange={(v) => patch((d) => ({ ...d, staleAfterSecs: v * 60 }))}
            />
            <Toggle
              label="Keep history when a provider is disconnected"
              description="Turning this off still never deletes stored usage — history is only removed by the retention policy below."
              checked={draft.keepHistoryOnDisconnect}
              onChange={(v) => patch((d) => ({ ...d, keepHistoryOnDisconnect: v }))}
            />
            <Toggle
              label="Show API-equivalent cost estimates"
              description="Estimates are computed from list prices and always labelled as estimates."
              checked={draft.showCostEstimates}
              onChange={(v) => patch((d) => ({ ...d, showCostEstimates: v }))}
            />
          </Card>

          <Card>
            <SectionHeading title="Startup and window" />
            <Toggle
              label="Start with Windows"
              description="Launches AI Usage Monitor when you sign in, minimised to the system tray."
              checked={autostart}
              onChange={async (v) => {
                const actual = await api.setAutostart(v);
                setAutostartState(actual);
                patch((d) => ({ ...d, startWithWindows: actual }));
              }}
            />
            <Toggle
              label="Start minimised"
              description="Start in the tray without opening the dashboard window."
              checked={draft.startMinimized}
              onChange={(v) => patch((d) => ({ ...d, startMinimized: v }))}
            />
            <Toggle
              label="Close to tray"
              description="Closing the dashboard keeps monitoring running in the background. Quit from the tray menu."
              checked={draft.closeToTray}
              onChange={(v) => patch((d) => ({ ...d, closeToTray: v }))}
            />
            <div className="py-2">
              <div className="text-[13px] font-medium mb-2">Theme</div>
              <div className="flex items-center gap-2">
                {(
                  [
                    ["light", "Light", <Sun size={13} key="l" />],
                    ["dark", "Dark", <Moon size={13} key="d" />],
                    ["system", "Match Windows", <Monitor size={13} key="s" />],
                  ] as const
                ).map(([value, label, icon]) => (
                  <button
                    key={value}
                    className={classNames("btn", draft.theme === value && "btn-primary")}
                    onClick={() => patch((d) => ({ ...d, theme: value }))}
                  >
                    {icon} {label}
                  </button>
                ))}
              </div>
            </div>
          </Card>
        </div>
      )}

      {section === "overlay" && (
        <div className="grid grid-cols-1 lg:grid-cols-2 gap-4">
          <Card>
            <SectionHeading title="Taskbar overlay" subtitle="A compact floating panel anchored directly above the Windows taskbar." />
            <Toggle
              label="Show overlay"
              description="Displays the floating quota panel above the taskbar."
              checked={draft.overlay.enabled}
              onChange={(v) => {
                patch((d) => ({ ...d, overlay: { ...d.overlay, enabled: v } }));
                api.setOverlayVisible(v);
              }}
            />
            <Toggle
              label="Compact mode"
              description="Tighter layout with smaller bars — useful on small screens."
              checked={draft.overlay.compact}
              onChange={(v) => {
                patch((d) => ({ ...d, overlay: { ...d.overlay, compact: v } }));
                api.setOverlayCompact(v);
              }}
            />
            <Toggle
              label="Always on top"
              description="Keeps the overlay above other windows."
              checked={draft.overlay.alwaysOnTop}
              onChange={(v) => patch((d) => ({ ...d, overlay: { ...d.overlay, alwaysOnTop: v } }))}
            />
            <SelectField
              label="Taskbar anchor"
              value={draft.overlay.anchor}
              onChange={(v) => patch((d) => ({ ...d, overlay: { ...d.overlay, anchor: v as AppSettings["overlay"]["anchor"] } }))}
              options={[
                { value: "bottom-right", label: "Bottom right (near the clock)" },
                { value: "bottom-left", label: "Bottom left (near Start)" },
                { value: "bottom-center", label: "Bottom centre" },
              ]}
            />
            <SelectField
              label="Monitor"
              value={draft.overlay.monitor}
              onChange={(v) => patch((d) => ({ ...d, overlay: { ...d.overlay, monitor: v as AppSettings["overlay"]["monitor"] } }))}
              options={[
                { value: "primary", label: "Primary monitor" },
                { value: "follow-cursor", label: "Monitor with the mouse cursor" },
              ]}
            />
            <NumberField
              label="Opacity"
              value={Math.round(draft.overlay.opacity * 100)}
              min={30}
              max={100}
              step={5}
              suffix="%"
              onChange={(v) => patch((d) => ({ ...d, overlay: { ...d.overlay, opacity: v / 100 } }))}
            />
            <NumberField
              label="Scale"
              value={Math.round(draft.overlay.scale * 100)}
              min={75}
              max={300}
              step={25}
              suffix="%"
              description="Overlay size multiplier for high-DPI displays."
              onChange={(v) => patch((d) => ({ ...d, overlay: { ...d.overlay, scale: v / 100 } }))}
            />
          </Card>

          <Card>
            <SectionHeading title="Overlay content" subtitle="Choose what the panel shows." />
            <Toggle
              label="Show reset times"
              checked={draft.overlay.showResetTimes}
              onChange={(v) => patch((d) => ({ ...d, overlay: { ...d.overlay, showResetTimes: v } }))}
            />
            <Toggle
              label="Show progress bars"
              checked={draft.overlay.showProgressBars}
              onChange={(v) => patch((d) => ({ ...d, overlay: { ...d.overlay, showProgressBars: v } }))}
            />
            <div className="mt-3">
              <div className="label-xs mb-2">Providers shown in the overlay</div>
              <div className="flex flex-col">
                {(providersQuery.data ?? []).map((p) => {
                  const hidden = draft.overlay.hiddenProviders.includes(p.providerId);
                  return (
                    <Toggle
                      key={p.providerId}
                      label={p.displayName}
                      description={hidden ? "Hidden from the overlay" : "Visible in the overlay"}
                      checked={!hidden}
                      onChange={(visible) =>
                        patch((d) => ({
                          ...d,
                          overlay: {
                            ...d.overlay,
                            hiddenProviders: visible
                              ? d.overlay.hiddenProviders.filter((id) => id !== p.providerId)
                              : Array.from(new Set([...d.overlay.hiddenProviders, p.providerId])),
                          },
                        }))
                      }
                    />
                  );
                })}
              </div>
            </div>
          </Card>
        </div>
      )}

      {section === "notifications" && (
        <div className="grid grid-cols-1 lg:grid-cols-2 gap-4">
          <Card>
            <SectionHeading title="Notifications" subtitle="Delivered as native Windows notifications." />
            <Toggle
              label="Enable notifications"
              checked={draft.notifications.enabled}
              onChange={(v) => patch((d) => ({ ...d, notifications: { ...d.notifications, enabled: v } }))}
            />
            <div className="py-2">
              <div className="text-[13px] font-medium mb-2">Quota thresholds</div>
              <div className="flex flex-wrap gap-2">
                {[50, 75, 90, 95].map((t) => {
                  const active = draft.notifications.thresholds.includes(t);
                  return (
                    <button
                      key={t}
                      className={classNames("btn", active && "btn-primary")}
                      onClick={() =>
                        patch((d) => ({
                          ...d,
                          notifications: {
                            ...d.notifications,
                            thresholds: active
                              ? d.notifications.thresholds.filter((x) => x !== t)
                              : [...d.notifications.thresholds, t].sort((a, b) => a - b),
                          },
                        }))
                      }
                    >
                      {t}% consumed
                    </button>
                  );
                })}
              </div>
            </div>
            <Toggle
              label="Notify on quota reset"
              checked={draft.notifications.notifyOnReset}
              onChange={(v) => patch((d) => ({ ...d, notifications: { ...d.notifications, notifyOnReset: v } }))}
            />
            <Toggle
              label="Notify when a provider disconnects"
              checked={draft.notifications.notifyOnDisconnect}
              onChange={(v) => patch((d) => ({ ...d, notifications: { ...d.notifications, notifyOnDisconnect: v } }))}
            />
            <Toggle
              label="Notify on collection failure"
              checked={draft.notifications.notifyOnCollectionFailure}
              onChange={(v) => patch((d) => ({ ...d, notifications: { ...d.notifications, notifyOnCollectionFailure: v } }))}
            />
            <Toggle
              label="Notify on stale quota data"
              checked={draft.notifications.notifyOnStaleData}
              onChange={(v) => patch((d) => ({ ...d, notifications: { ...d.notifications, notifyOnStaleData: v } }))}
            />
            <NumberField
              label="Cooldown between repeated alerts"
              value={draft.notifications.cooldownMinutes}
              min={1}
              max={1440}
              suffix="minutes"
              onChange={(v) => patch((d) => ({ ...d, notifications: { ...d.notifications, cooldownMinutes: v } }))}
            />
          </Card>
          <Card>
            <SectionHeading title="How duplicates are prevented" />
            <p className="text-xs text-muted leading-relaxed">
              Every alert carries a stable key made of the provider, the quota window, the threshold and the window period
              (its reset time). That key is stored with a uniqueness constraint, so the same threshold can only ever fire
              once per window — no matter how often the background collector runs. Collection failures additionally respect
              the cooldown above.
            </p>
          </Card>
        </div>
      )}

      {section === "providers" && (
        <div className="grid grid-cols-1 lg:grid-cols-2 gap-4">
          <Card>
            <SectionHeading
              title="Enabled integrations"
              subtitle="Disabling an integration stops future collection. Stored history is never deleted."
            />
            {(providersQuery.data ?? []).map((p) => {
              const disabled = draft.disabledProviders.includes(p.providerId);
              return (
                <Toggle
                  key={p.providerId}
                  label={p.displayName}
                  description={p.description}
                  checked={!disabled}
                  onChange={(enabled) =>
                    patch((d) => ({
                      ...d,
                      disabledProviders: enabled
                        ? d.disabledProviders.filter((id) => id !== p.providerId)
                        : Array.from(new Set([...d.disabledProviders, p.providerId])),
                    }))
                  }
                />
              );
            })}
          </Card>
          <Card>
            <SectionHeading
              title="Data locations"
              subtitle="Read-only. AI Usage Monitor never writes to Claude Code, Codex or OpenCode files or settings."
            />
            <TextField
              label="Claude Code directory"
              description="Leave empty to auto-detect"
              value={draft.claudeDirOverride ?? ""}
              placeholder="auto"
              onChange={(v) => patch((d) => ({ ...d, claudeDirOverride: v || null }))}
            />
            <TextField
              label="Codex directory"
              description="Leave empty to auto-detect"
              value={draft.codexDirOverride ?? ""}
              placeholder="auto"
              onChange={(v) => patch((d) => ({ ...d, codexDirOverride: v || null }))}
            />
            <TextField
              label="OpenCode data directory"
              description="Leave empty to auto-detect"
              value={draft.opencodeDirOverride ?? ""}
              placeholder="auto"
              onChange={(v) => patch((d) => ({ ...d, opencodeDirOverride: v || null }))}
            />
          </Card>
        </div>
      )}

      {section === "database" && <DatabaseSection draft={draft} patch={patch} />}

      {section === "pricing" && <PricingSection />}

      {section === "diagnostics" && <DiagnosticsSection />}
    </div>
  );
}

function DatabaseSection({
  draft,
  patch,
}: {
  draft: AppSettings;
  patch: (updater: (d: AppSettings) => AppSettings) => void;
}) {
  const [note, setNote] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const diagnostics = usePolling(() => api.diagnostics(), 60_000, []);

  const runAction = async (fn: () => Promise<string | void>, successLabel: string) => {
    setError(null);
    try {
      const result = await fn();
      setNote(typeof result === "string" && result ? `${successLabel}: ${result}` : successLabel);
      diagnostics.refresh();
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    }
  };

  return (
    <div className="grid grid-cols-1 lg:grid-cols-2 gap-4">
      {note && (
        <div className="lg:col-span-2">
          <Banner tone="info">{note}</Banner>
        </div>
      )}
      {error && (
        <div className="lg:col-span-2">
          <Banner tone="danger">{error}</Banner>
        </div>
      )}
      <Card>
        <SectionHeading title="Database" subtitle="Everything is stored locally in SQLite. Nothing is uploaded anywhere." />
        <KeyValueRow label="Location" value={<span className="font-mono text-[11px] break-all">{diagnostics.data?.databasePath ?? "—"}</span>} />
        <KeyValueRow label="Size" value={formatBytes(diagnostics.data?.databaseSizeBytes ?? 0)} />
        <KeyValueRow label="Schema version" value={diagnostics.data?.schemaVersion ?? "—"} />
        <KeyValueRow label="Integrity" value={diagnostics.data?.integrityCheck ?? "—"} />
        <div className="flex flex-wrap gap-2 mt-3">
          <button className="btn" onClick={() => runAction(() => api.backupDatabase(null), "Backup created")}>
            <HardDrive size={13} /> Back up now
          </button>
          <button className="btn" onClick={() => runAction(() => api.openDataFolder(), "Opened data folder")}>
            <FolderOpen size={13} /> Open data folder
          </button>
          <button
            className="btn"
            onClick={() => {
              const path = window.prompt("Restore from backup file (full path):", "");
              if (path) runAction(() => api.restoreDatabase(path), "Database restored");
            }}
          >
            <Database size={13} /> Restore backup…
          </button>
        </div>
      </Card>

      <Card>
        <SectionHeading title="Export" subtitle="Your data, in open formats." />
        <div className="flex flex-wrap gap-2">
          <button className="btn" onClick={() => runAction(() => api.exportData("json", null), "Exported JSON")}>
            Export JSON
          </button>
          <button className="btn" onClick={() => runAction(() => api.exportData("csv", null), "Exported CSV")}>
            Export CSV
          </button>
        </div>

        <div className="mt-5">
          <SectionHeading title="Retention" subtitle="History is only ever deleted when you configure a limit here. 0 means keep forever." />
          <NumberField
            label="Keep usage records for"
            value={draft.retention.usageDays}
            min={0}
            max={3650}
            suffix="days (0 = forever)"
            onChange={(v) => patch((d) => ({ ...d, retention: { ...d.retention, usageDays: v } }))}
          />
          <NumberField
            label="Keep quota snapshots for"
            value={draft.retention.quotaDays}
            min={0}
            max={3650}
            suffix="days (0 = forever)"
            onChange={(v) => patch((d) => ({ ...d, retention: { ...d.retention, quotaDays: v } }))}
          />
          <NumberField
            label="Keep sync and notification history for"
            value={draft.retention.historyDays}
            min={0}
            max={3650}
            suffix="days (0 = forever)"
            onChange={(v) => patch((d) => ({ ...d, retention: { ...d.retention, historyDays: v } }))}
          />
          <p className="text-[11px] text-subtle mt-2 leading-relaxed inline-flex items-start gap-1.5">
            <Trash2 size={12} className="mt-0.5 shrink-0" />
            Uninstalling the application never removes your database. It stays in your user profile until you delete it.
          </p>
        </div>
      </Card>
    </div>
  );
}

function PricingSection() {
  const prices = usePolling(() => api.prices(), 60_000, []);
  return (
    <Card>
      <SectionHeading
        title="Price table"
        subtitle="Used only for API-equivalent cost estimates. Built-in list prices are dated and can be overridden by adding your own entry."
        actions={
          <button className="btn" onClick={() => prices.refresh()}>
            <RefreshCw size={13} /> Reload
          </button>
        }
      />
      {prices.data?.length ? (
        <DataTable
          rows={prices.data}
          getKey={(p) => String(p.id)}
          columns={[
            { key: "pattern", header: "Model pattern", render: (p) => <span className="font-mono text-[12px]">{p.modelPattern}</span> },
            { key: "provider", header: "Provider", render: (p) => (p.providerId === "*" ? "any" : p.providerId) },
            { key: "in", header: "Input /M", align: "right", render: (p) => `$${p.inputPerMtok}` },
            { key: "out", header: "Output /M", align: "right", render: (p) => `$${p.outputPerMtok}` },
            { key: "cw", header: "Cache write /M", align: "right", render: (p) => `$${p.cacheWritePerMtok}` },
            { key: "cr", header: "Cache read /M", align: "right", render: (p) => `$${p.cacheReadPerMtok}` },
            {
              key: "source",
              header: "Source",
              render: (p) => <Badge tone={p.source === "user" ? "info" : "neutral"}>{p.source}</Badge>,
            },
            { key: "from", header: "Effective", align: "right", render: (p) => <span className="text-[11px] text-muted">{p.effectiveFrom.slice(0, 10)}</span> },
          ]}
        />
      ) : (
        <p className="text-xs text-muted">No prices loaded.</p>
      )}
      <p className="text-[11px] text-subtle mt-3 leading-relaxed">
        If no price matches a model, AI Usage Monitor shows “no price” instead of guessing a cost. Add a row for that model to
        get an estimate.
      </p>
    </Card>
  );
}

function DiagnosticsSection() {
  const diagnostics = usePolling(() => api.diagnostics(), 30_000, []);
  const status = usePolling(() => api.monitorStatus(), 5_000, []);
  const sync = usePolling(() => api.syncHistory(30), 30_000, []);

  return (
    <div className="grid grid-cols-1 lg:grid-cols-2 gap-4">
      <Card>
        <SectionHeading title="Environment" />
        <KeyValueRow label="Version" value={diagnostics.data?.appVersion ?? "—"} />
        <KeyValueRow label="Platform" value={diagnostics.data?.platform ?? "—"} />
        <KeyValueRow label="Schema version" value={diagnostics.data?.schemaVersion ?? "—"} />
        <KeyValueRow label="Secret store" value={diagnostics.data?.secretStore ?? "—"} />
        <KeyValueRow label="Secrets persist" value={diagnostics.data?.secretStorePersistent ? "Yes" : "No"} />
        <KeyValueRow label="App data" value={<span className="font-mono text-[11px] break-all">{diagnostics.data?.appDataDir ?? "—"}</span>} />
        <KeyValueRow label="Log file" value={<span className="font-mono text-[11px] break-all">{diagnostics.data?.logPath ?? "—"}</span>} />
        <KeyValueRow label="Monitoring" value={status.data?.running ? "running" : "stopped"} />
        <KeyValueRow label="Last run" value={formatLocalDateTime(status.data?.lastRunAt)} />
        <KeyValueRow label="Last duration" value={status.data?.lastRunDurationMs ? `${status.data.lastRunDurationMs} ms` : "—"} />
        {status.data?.lastError && <KeyValueRow label="Last error" value={<span className="text-[color:var(--color-danger-500)]">{status.data.lastError}</span>} />}
        <div className="mt-3">
          <button className="btn" onClick={() => api.openLogFile()}>
            <FolderOpen size={13} /> Open log file
          </button>
        </div>
      </Card>

      <Card>
        <SectionHeading title="Provider locations inspected" subtitle="Read-only probes used by the collectors." />
        <div className="flex flex-col gap-1">
          {(diagnostics.data?.probes ?? []).map((p) => (
            <div key={p.path} className="flex items-center justify-between gap-3 text-[11px] py-1">
              <span className="text-muted">{p.label}</span>
              <span className="flex items-center gap-2 min-w-0">
                <span className="font-mono truncate max-w-[260px]" title={p.path}>
                  {p.path}
                </span>
                <Badge tone={p.exists ? "ok" : "neutral"}>{p.exists ? "found" : "missing"}</Badge>
              </span>
            </div>
          ))}
          {!diagnostics.data?.probes.length && <p className="text-xs text-muted">No probes recorded yet — run a collection first.</p>}
        </div>

        <div className="mt-4">
          <div className="label-xs mb-1.5">Database contents</div>
          <div className="grid grid-cols-2 gap-x-4">
            {(diagnostics.data?.tableCounts ?? []).map((t) => (
              <div key={t.table} className="flex items-center justify-between text-[11px] py-0.5">
                <span className="text-muted font-mono">{t.table}</span>
                <span className="tabular">{t.count}</span>
              </div>
            ))}
          </div>
        </div>
      </Card>

      <Card className="lg:col-span-2">
        <SectionHeading title="Recent collection runs" subtitle="Every collector run is recorded with its outcome and duration." />
        {sync.data?.length ? (
          <DataTable
            rows={sync.data}
            getKey={(s) => String(s.id)}
            columns={[
              { key: "provider", header: "Provider", render: (s) => s.providerId },
              { key: "trigger", header: "Trigger", render: (s) => <Badge>{s.trigger}</Badge> },
              { key: "started", header: "Started", render: (s) => <span className="text-[11px] text-muted">{formatLocalDateTime(s.startedAt)}</span> },
              { key: "ok", header: "Result", render: (s) => (s.ok ? <Badge tone="ok">ok</Badge> : <Badge tone="danger">failed</Badge>) },
              { key: "records", header: "Records", align: "right", render: (s) => s.recordsAdded },
              { key: "quotas", header: "Quotas", align: "right", render: (s) => s.quotasAdded },
              { key: "duration", header: "Duration", align: "right", render: (s) => (s.durationMs !== null ? `${s.durationMs} ms` : "—") },
              { key: "error", header: "Error", render: (s) => <span className="text-[11px] text-[color:var(--color-danger-500)]">{s.error ?? ""}</span> },
            ]}
          />
        ) : (
          <p className="text-xs text-muted">No collection runs recorded yet.</p>
        )}
      </Card>
    </div>
  );
}
