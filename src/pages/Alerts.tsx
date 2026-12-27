import { useState } from "react";
import type { AlertConfigRow } from "../types";
import { api } from "../services/ipc";
import { usePolling } from "../hooks";
import { Badge, Banner, Card, DataTable, EmptyState, NumberField, PageHeader, SectionHeading, Toggle } from "../components/ui";
import { formatLocalDateTime } from "../services/format";
import { Bell } from "lucide-react";

const KIND_LABELS: Record<string, { title: string; description: string }> = {
  threshold: {
    title: "Quota threshold",
    description: "Notify once per window when provider-reported usage crosses a threshold.",
  },
  "quota-reset": { title: "Quota reset", description: "Notify when a quota window resets." },
  "provider-disconnected": { title: "Provider disconnected", description: "Notify when an integration stops being readable." },
  "collection-failure": { title: "Collection failure", description: "Notify when a collector fails (rate-limited by the cooldown)." },
  "stale-data": { title: "Stale quota data", description: "Notify when a provider's last reading is older than your freshness threshold." },
};

export function AlertsPage() {
  const configs = usePolling(() => api.alerts(), 30_000, []);
  const notifications = usePolling(() => api.notifications(100), 20_000, []);
  const [newThreshold, setNewThreshold] = useState(80);
  const [note, setNote] = useState<string | null>(null);

  const rows = configs.data ?? [];
  const history = notifications.data ?? [];
  const thresholds = rows.filter((r) => r.kind === "threshold");
  const others = rows.filter((r) => r.kind !== "threshold");

  const update = async (cfg: AlertConfigRow) => {
    await api.saveAlertConfig(cfg);
    configs.refresh();
  };

  const addThreshold = async () => {
    if (thresholds.some((t) => t.threshold === newThreshold)) {
      setNote(`A ${newThreshold}% rule already exists.`);
      return;
    }
    await api.saveAlertConfig({
      id: `threshold-${newThreshold}`,
      providerId: null,
      kind: "threshold",
      threshold: newThreshold,
      enabled: true,
      cooldownMinutes: 30,
    });
    setNote(`Added a ${newThreshold}% threshold rule.`);
    configs.refresh();
  };

  return (
    <div className="animate-in">
      <PageHeader
        title="Alerts"
        description="Threshold, reset and health notifications. Every alert is de-duplicated per window, so the same event never notifies twice."
      />

      {note && (
        <div className="mb-4">
          <Banner tone="info">{note}</Banner>
        </div>
      )}

      <div className="grid grid-cols-1 xl:grid-cols-2 gap-4 mb-4">
        <Card>
          <SectionHeading
            title="Quota thresholds"
            subtitle="Applied to every provider that reports a real percentage. Windows without a reported number can never trigger a threshold alert."
          />
          {thresholds.length ? (
            <div className="flex flex-col">
              {thresholds
                .slice()
                .sort((a, b) => (a.threshold ?? 0) - (b.threshold ?? 0))
                .map((cfg) => (
                  <div key={cfg.id} className="flex items-center justify-between gap-3 py-2">
                    <div className="flex items-center gap-2">
                      <span className="text-[13px] font-medium tabular">{cfg.threshold}% consumed</span>
                      <Badge tone="info">all providers</Badge>
                    </div>
                    <div className="flex items-center gap-2">
                      <button
                        className="btn btn-ghost text-[11px]"
                        onClick={async () => {
                          await api.deleteAlertConfig(cfg.id);
                          configs.refresh();
                        }}
                      >
                        Remove
                      </button>
                      <Toggle
                        checked={cfg.enabled}
                        onChange={(v) => update({ ...cfg, enabled: v })}
                        label=""
                        ariaLabel={`${cfg.threshold}% threshold rule enabled`}
                      />
                    </div>
                  </div>
                ))}
            </div>
          ) : (
            <EmptyState title="No threshold rules" />
          )}

          <div className="flex items-end gap-2 mt-3 pt-3" style={{ borderTop: "1px solid var(--border)" }}>
            <NumberField label="Add threshold" value={newThreshold} onChange={setNewThreshold} min={1} max={100} step={5} suffix="%" />
            <button className="btn btn-primary" onClick={addThreshold}>
              Add rule
            </button>
          </div>
        </Card>

        <Card>
          <SectionHeading title="Event notifications" subtitle="Health and lifecycle events." />
          <div className="flex flex-col">
            {others.map((cfg) => {
              const meta = KIND_LABELS[cfg.kind] ?? { title: cfg.kind, description: "" };
              return (
                <div key={cfg.id} className="py-2" style={{ borderBottom: "1px solid var(--border)" }}>
                  <Toggle
                    checked={cfg.enabled}
                    onChange={(v) => update({ ...cfg, enabled: v })}
                    label={meta.title}
                    description={meta.description}
                  />
                </div>
              );
            })}
          </div>
        </Card>
      </div>

      <Card>
        <SectionHeading
          title="Notification history"
          subtitle="Stored locally. Duplicate events are suppressed, so this is the exact list of alerts that were raised."
          actions={
            <button className="btn" onClick={() => api.markNotificationsRead().then(() => notifications.refresh())}>
              Mark all read
            </button>
          }
        />
        {history.length ? (
          <DataTable
            rows={history}
            getKey={(n) => n.dedupeKey}
            columns={[
              { key: "when", header: "When", render: (n) => <span className="text-[11px] text-muted">{formatLocalDateTime(n.createdAt)}</span> },
              {
                key: "kind",
                header: "Type",
                render: (n) => <Badge tone={n.kind === "threshold" ? "warn" : n.kind === "collection-failure" ? "danger" : "info"}>{n.kind}</Badge>,
              },
              {
                key: "title",
                header: "Notification",
                render: (n) => (
                  <span className="block max-w-[200px] truncate font-medium" title={n.title}>{n.title}</span>
                ),
              },
              {
                key: "body",
                header: "Detail",
                render: (n) => (
                  <span className="block max-w-[240px] truncate text-muted" title={n.body}>{n.body}</span>
                ),
              },
              {
                key: "delivered",
                header: "Delivered",
                align: "right",
                render: (n) => (n.delivered ? <Badge tone="ok">shown</Badge> : <Badge>pending</Badge>),
              },
            ]}
          />
        ) : (
          <EmptyState
            title="No notifications yet"
            description="Alerts appear here when a provider-reported quota crosses one of your thresholds, when a window resets, or when an integration fails."
            icon={<Bell size={22} />}
          />
        )}
      </Card>
    </div>
  );
}
