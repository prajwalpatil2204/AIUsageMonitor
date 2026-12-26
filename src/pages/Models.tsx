import { useState } from "react";
import { api } from "../services/ipc";
import { usePolling } from "../hooks";
import { Badge, Card, DataTable, EmptyState, PageHeader, SectionHeading, SelectField, StatTile } from "../components/ui";
import { ModelUsageChart } from "../charts";
import { formatLocalDateTime, formatNumber, formatTokens, formatUsd } from "../services/format";
import { Cpu, Search } from "lucide-react";
import type { ModelDirectoryEntry } from "../types";

export function ModelsPage() {
  const [query, setQuery] = useState("");
  const [providerFilter, setProviderFilter] = useState("all");
  const [sort, setSort] = useState("tokens");
  const models = usePolling(() => api.models({}), 20_000, []);

  const all: ModelDirectoryEntry[] = models.data ?? [];
  const providers = Array.from(new Set(all.map((m) => m.providerId))).sort();

  const filtered = all
    .filter((m) => (providerFilter === "all" ? true : m.providerId === providerFilter))
    .filter((m) =>
      query.trim()
        ? (m.modelId + m.displayName + m.providerId).toLowerCase().includes(query.trim().toLowerCase())
        : true,
    )
    .sort((a, b) => {
      if (sort === "tokens") return b.totalTokens - a.totalTokens;
      if (sort === "requests") return b.requests - a.requests;
      if (sort === "cost") return b.estimatedCostUsd + b.reportedCostUsd - (a.estimatedCostUsd + a.reportedCostUsd);
      return a.displayName.localeCompare(b.displayName);
    });

  const totalTokens = filtered.reduce((acc, m) => acc + m.totalTokens, 0);
  const totalRequests = filtered.reduce((acc, m) => acc + m.requests, 0);
  const totalCost = filtered.reduce((acc, m) => acc + (m.reportedCostUsd || m.estimatedCostUsd), 0);

  return (
    <div className="animate-in">
      <PageHeader
        title="Models"
        description="Every model seen in real usage data, tracked separately per provider. Models stay listed even after they disappear from a provider's current configuration."
      />

      <div className="grid grid-cols-2 lg:grid-cols-4 gap-4 mb-4">
        <StatTile label="Models" value={formatNumber(filtered.length)} icon={<Cpu size={15} />} />
        <StatTile label="Tokens" value={formatTokens(totalTokens)} />
        <StatTile label="Requests" value={formatNumber(totalRequests)} />
        <StatTile label="Cost (reported or estimated)" value={formatUsd(totalCost)} hint="API-equivalent estimate where the provider reports no cost" />
      </div>

      <Card className="mb-4">
        <SectionHeading
          title="Model directory"
          subtitle="Original model identifiers are preserved exactly as each provider reports them."
          actions={
            <div className="flex items-center gap-2">
              <div className="relative">
                <Search size={13} className="absolute left-2.5 top-1/2 -translate-y-1/2 text-subtle" />
                <input
                  className="input pl-8 w-56"
                  placeholder="Search models…"
                  value={query}
                  onChange={(e) => setQuery(e.target.value)}
                />
              </div>
              <select className="input" value={providerFilter} onChange={(e) => setProviderFilter(e.target.value)}>
                <option value="all">All providers</option>
                {providers.map((p) => (
                  <option key={p} value={p}>
                    {p}
                  </option>
                ))}
              </select>
              <select className="input" value={sort} onChange={(e) => setSort(e.target.value)}>
                <option value="tokens">Sort: tokens</option>
                <option value="requests">Sort: requests</option>
                <option value="cost">Sort: cost</option>
                <option value="name">Sort: name</option>
              </select>
            </div>
          }
        />
        {filtered.length ? (
          <DataTable
            rows={filtered}
            getKey={(m) => `${m.providerId}|${m.modelId}`}
            columns={[
              {
                key: "model",
                header: "Model",
                render: (m) => (
                  <div className="min-w-0">
                    <div className="font-medium truncate">{m.displayName}</div>
                    <div className="text-[11px] text-subtle font-mono truncate">{m.modelId}</div>
                  </div>
                ),
              },
              {
                key: "provider",
                header: "Provider",
                render: (m) => (
                  <div className="flex flex-col">
                    <span>{m.providerDisplayName}</span>
                    <span className="text-[11px] text-subtle">{m.providerId}</span>
                  </div>
                ),
              },
              {
                key: "family",
                header: "Family",
                render: (m) => <Badge>{m.family}</Badge>,
              },
              {
                key: "tools",
                header: "Used from",
                render: (m) => (
                  <div className="flex flex-wrap gap-1">
                    {m.tools.length ? m.tools.map((t) => <Badge key={t} tone="info">{t}</Badge>) : <span className="text-subtle">—</span>}
                  </div>
                ),
              },
              { key: "requests", header: "Requests", align: "right", render: (m) => formatNumber(m.requests) },
              { key: "tokens", header: "Tokens", align: "right", render: (m) => formatTokens(m.totalTokens) },
              {
                key: "breakdown",
                header: "In / Out / Cache",
                align: "right",
                render: (m) => (
                  <span className="text-[11px] text-muted tabular">
                    {formatTokens(m.inputTokens)} / {formatTokens(m.outputTokens)} / {formatTokens(m.cacheReadTokens + m.cacheWriteTokens)}
                  </span>
                ),
              },
              {
                key: "cost",
                header: "Cost",
                align: "right",
                render: (m) =>
                  m.reportedCostUsd > 0 ? (
                    <span title="Reported by the provider">{formatUsd(m.reportedCostUsd)}</span>
                  ) : m.hasPrice ? (
                    <span title="API-equivalent estimate from list prices">{formatUsd(m.estimatedCostUsd)}</span>
                  ) : (
                    <span className="text-subtle" title="No price configured for this model">
                      no price
                    </span>
                  ),
              },
              {
                key: "last",
                header: "Last used",
                align: "right",
                render: (m) => <span className="text-[11px] text-muted">{formatLocalDateTime(m.lastSeenAt)}</span>,
              },
            ]}
          />
        ) : (
          <EmptyState
            title="No models recorded yet"
            description="Models are discovered automatically from real usage data as soon as a collector reads Claude Code, Codex or OpenCode records."
            icon={<Cpu size={22} />}
          />
        )}
      </Card>

      {filtered.length > 0 && (
        <Card>
          <SectionHeading title="Token consumption by model" subtitle="Top models in the current filter." />
          <ModelUsageChart
            models={filtered.map((m) => ({
              providerId: m.providerId,
              modelId: m.modelId,
              displayName: m.displayName,
              requests: m.requests,
              inputTokens: m.inputTokens,
              outputTokens: m.outputTokens,
              cacheReadTokens: m.cacheReadTokens,
              cacheWriteTokens: m.cacheWriteTokens,
              reasoningTokens: 0,
              totalTokens: m.totalTokens,
              reportedCostUsd: m.reportedCostUsd,
              estimatedCostUsd: m.estimatedCostUsd,
              lastUsedAt: m.lastSeenAt,
              tools: m.tools,
            }))}
          />
        </Card>
      )}
    </div>
  );
}
