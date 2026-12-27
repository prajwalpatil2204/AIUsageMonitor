import { useState } from "react";
import type { DashboardSummary, MonitorStatus, QuotaOverview, ProviderInfo } from "../types";
import { api } from "../services/ipc";
import { useNow, usePolling, useShowCostEstimates } from "../hooks";
import { Banner, Card, Cost, EmptyState, PageHeader, SectionHeading, StatTile, Badge } from "../components/ui";
import { ProviderQuotaBlockView } from "../components/QuotaCard";
import { CostTrendChart, TokenTrendChart } from "../charts";
import {
  costDisplay,
  formatNumber,
  formatRelative,
  formatTokens,
  integrationStateLabel,
  providerActivityText,
} from "../services/format";
import { Activity, AlertTriangle, Boxes, Cpu, Gauge, RefreshCw, Timer } from "lucide-react";

export function DashboardPage({ onOpenProvider }: { onOpenProvider: (providerId: string) => void }) {
  const now = useNow(1000);
  const showCostEstimates = useShowCostEstimates();
  const summary = usePolling(() => api.dashboardSummary(), 10_000, []);
  const quota = usePolling(() => api.quotaOverview(), 10_000, []);
  const providers = usePolling(() => api.providers(), 30_000, []);
  const status = usePolling(() => api.monitorStatus(), 5_000, []);
  const [syncing, setSyncing] = useState(false);
  const [syncError, setSyncError] = useState<string | null>(null);

  const s: DashboardSummary | null = summary.data;
  const q: QuotaOverview | null = quota.data;
  const st: MonitorStatus | null = status.data;
  const providerList: ProviderInfo[] = providers.data ?? [];
  const activeProviders = providerList.filter((p) => p.state === "active" || p.state === "idle");
  // Optional integrations that were never set up ("needs-configuration") are
  // not problems; only real errors and restrictions need attention.
  const needsAttention = providerList.filter((p) => p.state === "error" || p.state === "blocked");

  const syncNow = async () => {
    setSyncing(true);
    setSyncError(null);
    try {
      await api.collectNow();
    } catch (e) {
      setSyncError(e instanceof Error ? e.message : String(e));
    } finally {
      summary.refresh();
      quota.refresh();
      providers.refresh();
      status.refresh();
      setSyncing(false);
    }
  };

  const cost7d = costDisplay(
    {
      reportedCostUsd: s?.last7Days.reportedCostUsd,
      estimatedCostUsd: s?.last7Days.estimatedCostUsd,
      requests: s?.last7Days.requests,
      unpricedRequests: s?.last7Days.unpricedRequests,
    },
    { showEstimates: showCostEstimates },
  );
  const remainingKnown = q?.mostRestrictiveRemainingPercent !== null && q?.mostRestrictiveRemainingPercent !== undefined;

  return (
    <div className="animate-in">
      <PageHeader
        title="Dashboard"
        description="Live quota from your AI subscriptions, token usage per provider and model, and API-equivalent cost estimates."
        actions={
          <div className="flex items-center gap-2 text-xs text-muted">
            <Timer size={13} />
            {st?.collecting ? "Collecting…" : `Updated ${formatRelative(q?.generatedAt ?? s?.generatedAt ?? null, now)}`}
            {st?.nextRunAt && <span className="text-subtle">· next sync {formatRelative(st.nextRunAt, now).replace(" from now", "")}</span>}
          </div>
        }
      />

      {/* ---- quota ---- */}
      <div className="grid grid-cols-1 xl:grid-cols-3 gap-4 mb-4">
        <Card className="xl:col-span-2">
          <SectionHeading
            title="Subscription quota"
            subtitle="Exactly what each provider reports. Sources are labelled on every number."
            actions={
              q?.anyProviderReported ? (
                <Badge tone="ok">Provider-reported data</Badge>
              ) : (
                <Badge tone="warn">No provider-reported quota yet</Badge>
              )
            }
          />
          {!q ? (
            <p className="text-xs text-muted py-6">Loading quota…</p>
          ) : q.providers.length === 0 ? (
            <EmptyState
              title="No quota data collected yet"
              description="Run a collection to read the quota your providers report. AI Usage Monitor never estimates a subscription percentage from token counts."
              icon={<Gauge size={22} />}
            />
          ) : (
            <div className="flex flex-col gap-2.5">
              {q.providers.map((block) => (
                <ProviderQuotaBlockView
                  key={block.providerId}
                  block={block}
                  now={now}
                  highlighted={q.mostRestrictiveProvider === block.providerId}
                  onClick={() => onOpenProvider(block.providerId)}
                />
              ))}
            </div>
          )}
        </Card>

        <div className="flex flex-col gap-4">
          <StatTile
            label="Remaining (tightest window)"
            value={remainingKnown ? `${q!.mostRestrictiveRemainingPercent!.toFixed(0)}%` : "—"}
            hint={
              !remainingKnown
                ? "No current reading"
                : q?.mostRestrictiveLabel
                  ? `${q.providers.find((p) => p.providerId === q.mostRestrictiveProvider)?.providerName ?? ""} · ${q.mostRestrictiveLabel}`
                  : "No provider-reported window"
            }
            tone={
              !remainingKnown
                ? "default"
                : q!.mostRestrictiveRemainingPercent! <= 10
                  ? "danger"
                  : q!.mostRestrictiveRemainingPercent! <= 25
                    ? "warn"
                    : "ok"
            }
            icon={<Gauge size={15} />}
          />
          <StatTile
            label="Active integrations"
            value={`${activeProviders.length}/${providerList.length || 0}`}
            hint={st?.running ? "Background monitoring running" : "Background monitoring paused"}
            icon={<Boxes size={15} />}
          />
          <StatTile
            label="Models tracked"
            value={formatNumber(s?.trackedModels ?? 0)}
            hint={`${s?.trackedProviders ?? 0} provider(s) with usage`}
            icon={<Cpu size={15} />}
          />
        </div>
      </div>

      {/* ---- usage tiles ---- */}
      <div className="grid grid-cols-2 lg:grid-cols-4 gap-4 mb-4">
        <StatTile
          label="Tokens today"
          value={formatTokens(s?.today.totalTokens ?? 0)}
          hint={`${formatNumber(s?.today.requests ?? 0)} requests`}
          icon={<Activity size={15} />}
        />
        <StatTile
          label="Tokens (7 days)"
          value={formatTokens(s?.last7Days.totalTokens ?? 0)}
          hint={`${formatNumber(s?.last7Days.requests ?? 0)} requests`}
          icon={<Activity size={15} />}
        />
        <StatTile
          label="API-equivalent cost (7d)"
          value={cost7d.text}
          hint={cost7d.hint ?? "Estimate from list prices, not your bill"}
        />
        <StatTile
          label="Sessions (24h)"
          value={formatNumber(s?.activeSessions24h ?? 0)}
          hint="Distinct coding sessions with activity"
        />
      </div>

      {/* ---- charts ---- */}
      <div className="grid grid-cols-1 xl:grid-cols-3 gap-4 mb-4">
        <Card className="xl:col-span-2">
          <SectionHeading title="Token usage · last 14 days" subtitle="Input, output and cache tokens from every connected tool." />
          {s && s.series14d.length ? (
            <TokenTrendChart data={s.series14d} bucket="day" />
          ) : (
            <EmptyState title="No usage recorded yet" description="Once a collector reads your local AI tool data, your token history appears here." />
          )}
        </Card>
        <Card>
          <SectionHeading title="Cost trend" subtitle="API-equivalent estimates vs. provider-reported cost." />
          {!showCostEstimates ? (
            <EmptyState title="Cost estimates are turned off in Settings" />
          ) : s && s.series14d.length ? (
            <CostTrendChart data={s.series14d} height={220} bucket="day" />
          ) : (
            <EmptyState title="No cost data yet" />
          )}
        </Card>
      </div>

      {/* ---- models + providers ---- */}
      <div className="grid grid-cols-1 xl:grid-cols-2 gap-4 mb-4">
        <Card>
          <SectionHeading title="Top models · 7 days" subtitle="Every model is tracked separately — never merged into a single bucket." />
          {s && s.topModels7d.length ? (
            <div className="flex flex-col gap-2">
              {s.topModels7d.map((m) => (
                <div key={`${m.providerId}|${m.modelId}`} className="flex items-center justify-between gap-3 py-1.5">
                  <div className="min-w-0">
                    <div className="text-[13px] font-medium truncate">{m.displayName}</div>
                    <div className="text-[11px] text-subtle truncate">
                      {m.providerId} · {m.modelId}
                    </div>
                  </div>
                  <div className="text-right shrink-0">
                    <div className="text-[13px] tabular font-medium">{formatTokens(m.totalTokens)}</div>
                    <div className="text-[11px] text-subtle tabular">
                      {m.requests} req ·{" "}
                      <Cost
                        reportedCostUsd={m.reportedCostUsd}
                        estimatedCostUsd={m.estimatedCostUsd}
                        requests={m.requests}
                        unpricedRequests={m.unpricedRequests}
                      />
                    </div>
                  </div>
                </div>
              ))}
            </div>
          ) : (
            <EmptyState title="No model usage yet" />
          )}
        </Card>

        <Card>
          <SectionHeading title="Providers · 7 days" subtitle="Usage attributed to the provider that actually served each request." />
          {s && s.providers7d.length ? (
            <div className="flex flex-col gap-2">
              {s.providers7d.map((p) => (
                <div
                  key={p.providerId}
                  className="flex items-center justify-between gap-3 py-1.5 cursor-pointer rounded-lg px-1 -mx-1 hover:bg-[color:color-mix(in_srgb,var(--text)_4%,transparent)]"
                  onClick={() => onOpenProvider(p.providerId)}
                >
                  <div className="min-w-0">
                    <div className="text-[13px] font-medium truncate">{p.displayName}</div>
                    <div className="text-[11px] text-subtle">
                      {p.modelCount} model(s) · {p.requests} requests
                    </div>
                  </div>
                  <div className="text-right shrink-0">
                    <div className="text-[13px] tabular font-medium">{formatTokens(p.totalTokens)}</div>
                    <div className="text-[11px] text-subtle tabular">
                      <Cost
                        reportedCostUsd={p.reportedCostUsd}
                        estimatedCostUsd={p.estimatedCostUsd}
                        requests={p.requests}
                        unpricedRequests={p.unpricedRequests}
                      />
                    </div>
                  </div>
                </div>
              ))}
            </div>
          ) : (
            <EmptyState title="No provider usage yet" />
          )}
        </Card>
      </div>

      {/* ---- integration health ---- */}
      <Card>
        <SectionHeading
          title="Integration health"
          subtitle="What each integration can actually deliver on this machine."
          actions={
            <button className="btn" onClick={syncNow} disabled={syncing}>
              <RefreshCw size={13} className={syncing ? "animate-spin" : undefined} /> {syncing ? "Syncing…" : "Sync now"}
            </button>
          }
        />
        {syncError && (
          <div className="mb-3">
            <Banner tone="danger">Sync failed: {syncError}</Banner>
          </div>
        )}
        {needsAttention.length > 0 && (
          <div className="mb-3">
            <Banner tone="warn">
              {needsAttention.length} integration(s) need attention:{" "}
              {needsAttention.map((p) => `${p.displayName} (${integrationStateLabel(p.state)})`).join(", ")}. Open the
              Providers page for details.
            </Banner>
          </div>
        )}
        <div className="grid grid-cols-1 md:grid-cols-2 xl:grid-cols-3 gap-2.5">
          {providerList.map((p) => (
            <button
              key={p.providerId}
              onClick={() => onOpenProvider(p.providerId)}
              className="panel p-3 text-left hover:border-[color:var(--border-strong)] transition-colors"
            >
              <div className="flex items-center justify-between gap-2">
                <span className="text-[13px] font-medium truncate">{p.displayName}</span>
                <Badge
                  tone={
                    p.state === "active"
                      ? "ok"
                      : p.state === "error"
                        ? "danger"
                        : p.state === "blocked" || p.state === "needs-configuration"
                          ? "warn"
                          : "neutral"
                  }
                >
                  {integrationStateLabel(p.state)}
                </Badge>
              </div>
              <p className="text-[11px] text-muted mt-1 line-clamp-2 leading-relaxed">{p.message ?? p.description}</p>
              <div className="text-[10px] text-subtle mt-1.5">
                {providerActivityText(p, now, "Last read")}
              </div>
            </button>
          ))}
          {!providerList.length && <EmptyState title="Loading integrations…" icon={<AlertTriangle size={18} />} />}
        </div>
      </Card>

      {s?.costDisclaimer && (
        <p className="text-[11px] text-subtle mt-4 leading-relaxed">{s.costDisclaimer}</p>
      )}
    </div>
  );
}
