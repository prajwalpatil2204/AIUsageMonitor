import { useState } from "react";
import { api } from "../services/ipc";
import { useNow, usePolling } from "../hooks";
import { Badge, Banner, Card, DataTable, EmptyState, PageHeader, SectionHeading, StatTile } from "../components/ui";
import { ProviderQuotaBlockView } from "../components/QuotaCard";
import { TokenTrendChart } from "../charts";
import { formatLocalDateTime, formatNumber, formatTokens, formatUsd } from "../services/format";
import { Layers } from "lucide-react";

/**
 * OpenCode gets three independent views — overall, provider-wise and
 * model-wise — because OpenCode is a tool, not a provider: the actual provider
 * and model behind every request are tracked separately.
 */
export function OpenCodePage({ onOpenProvider }: { onOpenProvider: (id: string) => void }) {
  const [days, setDays] = useState(30);
  const [tab, setTab] = useState<"overall" | "providers" | "models">("overall");
  const now = useNow(1000);
  const overview = usePolling(() => api.opencodeOverview(days), 15_000, [days]);
  const data = overview.data;

  return (
    <div className="animate-in">
      <PageHeader
        title="OpenCode"
        description="OpenCode is tracked as a tool: every request is attributed to the provider and model that actually served it. Nothing is merged into a single OpenCode bucket."
        actions={
          <select className="input" value={days} onChange={(e) => setDays(Number(e.target.value))}>
            <option value={7}>Last 7 days</option>
            <option value={30}>Last 30 days</option>
            <option value={90}>Last 90 days</option>
            <option value={3650}>All time</option>
          </select>
        }
      />

      <div className="grid grid-cols-2 lg:grid-cols-4 gap-4 mb-4">
        <StatTile label="Requests (all time)" value={formatNumber(data?.overall.requests ?? 0)} icon={<Layers size={15} />} />
        <StatTile label="Tokens (all time)" value={formatTokens(data?.overall.totalTokens ?? 0)} />
        <StatTile label="Providers used" value={formatNumber(data?.providers.length ?? 0)} hint="Each provider tracked independently" />
        <StatTile
          label="Models used"
          value={formatNumber(data?.models.length ?? 0)}
          hint="Each model tracked independently"
        />
      </div>

      <div className="flex items-center gap-1.5 mb-4" role="tablist" aria-label="OpenCode views">
        {(
          [
            ["overall", "Overall usage"],
            ["providers", "Provider-wise"],
            ["models", "Model-wise"],
          ] as const
        ).map(([key, label]) => (
          <button
            key={key}
            role="tab"
            aria-selected={tab === key}
            className="btn"
            style={
              tab === key
                ? {
                    background: "color-mix(in srgb, var(--color-brand-500) 14%, transparent)",
                    borderColor: "color-mix(in srgb, var(--color-brand-500) 40%, transparent)",
                    color: "var(--color-brand-500)",
                  }
                : undefined
            }
            onClick={() => setTab(key)}
          >
            {label}
          </button>
        ))}
      </div>

      {!data ? (
        <Card>
          <EmptyState title="Loading OpenCode usage…" />
        </Card>
      ) : data.overall.requests === 0 ? (
        <Card>
          <EmptyState
            title="No OpenCode usage recorded yet"
            description="AI Usage Monitor reads OpenCode's local database (opencode.db) or its legacy JSON storage. Use OpenCode once and every provider/model it calls will appear here."
            icon={<Layers size={22} />}
          />
        </Card>
      ) : (
        <>
          {tab === "overall" && (
            <div className="flex flex-col gap-4">
              <Card>
                <SectionHeading title="Overall OpenCode usage" subtitle="All providers and models combined — the sum of independently tracked requests." />
                <div className="grid grid-cols-2 md:grid-cols-4 gap-3 mb-4">
                  <MiniStat label="Requests" value={formatNumber(data.overall.requests)} />
                  <MiniStat label="Input tokens" value={formatTokens(data.overall.inputTokens)} />
                  <MiniStat label="Output tokens" value={formatTokens(data.overall.outputTokens)} />
                  <MiniStat label="Cache tokens" value={formatTokens(data.overall.cacheReadTokens + data.overall.cacheWriteTokens)} />
                </div>
                {data.series.length ? <TokenTrendChart data={data.series} height={200} /> : <EmptyState title="No usage in this range" />}
              </Card>

              <Card>
                <SectionHeading
                  title="Subscription quota for the providers OpenCode used"
                  subtitle="Quota belongs to the provider, not to OpenCode and not to an individual model."
                />
                <Banner tone="info">{data.quotaNote}</Banner>
                <div className="mt-3 flex flex-col gap-2">
                  {data.providerQuotas.length ? (
                    groupByProvider(data.providerQuotas).map((block) => (
                      <ProviderQuotaBlockView key={block.providerId} block={block} now={now} onClick={() => onOpenProvider(block.providerId)} />
                    ))
                  ) : (
                    <p className="text-xs text-muted py-3">
                      None of the providers used through OpenCode currently report subscription quota on this machine.
                      Claude and Codex quota appear here (and on the dashboard) as soon as those providers report it.
                    </p>
                  )}
                </div>
              </Card>
            </div>
          )}

          {tab === "providers" && (
            <Card>
              <SectionHeading
                title="OpenCode → provider usage"
                subtitle="One row per provider that actually served an OpenCode request. Usage is never attributed to OpenCode itself."
              />
              <DataTable
                rows={data.providers}
                getKey={(p) => p.providerId}
                columns={[
                  {
                    key: "provider",
                    header: "Provider",
                    render: (p) => (
                      <button className="text-left" onClick={() => onOpenProvider(p.providerId)}>
                        <div className="font-medium">{p.displayName}</div>
                        <div className="text-[11px] text-subtle font-mono">{p.providerId}</div>
                      </button>
                    ),
                  },
                  { key: "models", header: "Models", align: "right", render: (p) => formatNumber(p.modelCount) },
                  { key: "requests", header: "Requests", align: "right", render: (p) => formatNumber(p.requests) },
                  { key: "tokens", header: "Tokens", align: "right", render: (p) => formatTokens(p.totalTokens) },
                  {
                    key: "split",
                    header: "In / Out / Cache",
                    align: "right",
                    render: (p) => (
                      <span className="text-[11px] text-muted tabular">
                        {formatTokens(p.inputTokens)} / {formatTokens(p.outputTokens)} /{" "}
                        {formatTokens(p.cacheReadTokens + p.cacheWriteTokens)}
                      </span>
                    ),
                  },
                  {
                    key: "cost",
                    header: "Cost",
                    align: "right",
                    render: (p) => (
                      <span title={p.reportedCostUsd > 0 ? "Reported by OpenCode" : "API-equivalent estimate"}>
                        {formatUsd(p.reportedCostUsd || p.estimatedCostUsd)}
                      </span>
                    ),
                  },
                  { key: "last", header: "Last used", align: "right", render: (p) => <span className="text-[11px] text-muted">{formatLocalDateTime(p.lastUsedAt)}</span> },
                ]}
              />
            </Card>
          )}

          {tab === "models" && (
            <div className="flex flex-col gap-4">
              <Card>
                <SectionHeading
                  title="OpenCode → model usage"
                  subtitle="Every model used through OpenCode, kept separate — including several models from the same provider."
                />
                <DataTable
                  rows={data.models}
                  getKey={(m) => `${m.providerId}|${m.modelId}`}
                  columns={[
                    {
                      key: "model",
                      header: "Model",
                      render: (m) => (
                        <div>
                          <div className="font-medium">{m.displayName}</div>
                          <div className="text-[11px] text-subtle font-mono">{m.modelId}</div>
                        </div>
                      ),
                    },
                    { key: "provider", header: "Provider", render: (m) => <Badge tone="info">{m.providerId}</Badge> },
                    { key: "requests", header: "Requests", align: "right", render: (m) => formatNumber(m.requests) },
                    { key: "tokens", header: "Tokens", align: "right", render: (m) => formatTokens(m.totalTokens) },
                    {
                      key: "cost",
                      header: "Cost",
                      align: "right",
                      render: (m) => formatUsd(m.reportedCostUsd || m.estimatedCostUsd),
                    },
                    {
                      key: "last",
                      header: "Last used",
                      align: "right",
                      render: (m) => <span className="text-[11px] text-muted">{formatLocalDateTime(m.lastUsedAt)}</span>,
                    },
                  ]}
                />
              </Card>

              <Card>
                <SectionHeading
                  title="Sessions that switched models"
                  subtitle="Model changes inside a single OpenCode session are preserved in order, never collapsed into one model."
                />
                {data.modelChangeSessions.length ? (
                  <div className="flex flex-col gap-2">
                    {data.modelChangeSessions.map((s) => (
                      <div key={s.sessionId} className="panel p-3">
                        <div className="flex items-center justify-between gap-3">
                          <div className="min-w-0">
                            <div className="text-[13px] font-medium truncate">{s.project ?? s.sessionId}</div>
                            <div className="text-[11px] text-subtle font-mono truncate">{s.sessionId}</div>
                          </div>
                          <span className="text-[11px] text-muted shrink-0">{formatLocalDateTime(s.lastActivityAt)}</span>
                        </div>
                        <div className="flex flex-wrap items-center gap-1.5 mt-2">
                          {s.models.map((m, i) => (
                            <span key={m + i} className="inline-flex items-center gap-1.5">
                              {i > 0 && <span className="text-subtle text-[11px]">→</span>}
                              <Badge tone="info">{m}</Badge>
                            </span>
                          ))}
                        </div>
                      </div>
                    ))}
                  </div>
                ) : (
                  <EmptyState
                    title="No multi-model sessions recorded"
                    description="When a session uses more than one model (or switches provider mid-session) it is listed here with the full sequence."
                  />
                )}
              </Card>

              <Card>
                <SectionHeading title="Sessions" subtitle="Every recorded OpenCode session with the models it used." />
                <DataTable
                  rows={data.sessions}
                  getKey={(s) => s.sessionId}
                  columns={[
                    {
                      key: "session",
                      header: "Session",
                      render: (s) => (
                        <div>
                          <div className="font-medium truncate">{s.title ?? s.project ?? s.sessionId}</div>
                          <div className="text-[11px] text-subtle font-mono truncate">{s.sessionId}</div>
                        </div>
                      ),
                    },
                    { key: "project", header: "Project", render: (s) => s.project ?? "—" },
                    {
                      key: "models",
                      header: "Models",
                      render: (s) => (
                        <div className="flex flex-wrap gap-1">
                          {s.models.map((m) => (
                            <Badge key={m}>{m}</Badge>
                          ))}
                        </div>
                      ),
                    },
                    { key: "requests", header: "Requests", align: "right", render: (s) => formatNumber(s.requests) },
                    { key: "tokens", header: "Tokens", align: "right", render: (s) => formatTokens(s.totalTokens) },
                    {
                      key: "last",
                      header: "Last activity",
                      align: "right",
                      render: (s) => <span className="text-[11px] text-muted">{formatLocalDateTime(s.lastActivityAt)}</span>,
                    },
                  ]}
                />
              </Card>
            </div>
          )}
        </>
      )}
    </div>
  );
}

function MiniStat({ label, value }: { label: string; value: string }) {
  return (
    <div className="panel p-3">
      <div className="label-xs">{label}</div>
      <div className="text-lg font-semibold tabular mt-1">{value}</div>
    </div>
  );
}

function groupByProvider(quotas: import("../types").QuotaRecord[]) {
  const map = new Map<string, import("../types").QuotaRecord[]>();
  quotas.forEach((q) => {
    const list = map.get(q.providerId) ?? [];
    list.push(q);
    map.set(q.providerId, list);
  });
  return Array.from(map.entries()).map(([providerId, list]) => ({
    providerId,
    providerName: list[0]?.providerName ?? providerId,
    plan: list[0]?.plan ?? null,
    accountLabel: list[0]?.accountId ?? null,
    quotas: list.map((q) => ({
      ...q,
      secondsToReset: null,
      resetCountdown: null,
      observationAgeSecs: null,
      collectionAgeSecs: null,
      mostRestrictive: false,
      sortRank: 0,
    })),
    tightestRemainingPercent: null,
    tightestLabel: null,
    hasProviderReportedData: list.some((q) => q.source === "provider-reported"),
    availabilityNote: null,
  }));
}
