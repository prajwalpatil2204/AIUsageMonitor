import { useState } from "react";
import { api } from "../services/ipc";
import { usePolling, useShowCostEstimates } from "../hooks";
import { Badge, Card, Cost, DataTable, EmptyState, PageHeader, SectionHeading, StatTile } from "../components/ui";
import { ModelUsageChart } from "../charts";
import { costDisplay, formatLocalDateTime, formatNumber, formatTokens } from "../services/format";
import { Cpu, Search } from "lucide-react";
import type { ModelDirectoryEntry } from "../types";

export function ModelsPage() {
  const [query, setQuery] = useState("");
  const [providerFilter, setProviderFilter] = useState("all");
  const [sort, setSort] = useState("tokens");
  const showCostEstimates = useShowCostEstimates();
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
      // estimatedCostUsd already includes any reported cost, so it is the
      // single total cost per model (never reported + estimated).
      if (sort === "cost") return b.estimatedCostUsd - a.estimatedCostUsd;
      return a.displayName.localeCompare(b.displayName);
    });

  const totalTokens = filtered.reduce((acc, m) => acc + m.totalTokens, 0);
  const totalRequests = filtered.reduce((acc, m) => acc + m.requests, 0);
  const totalReported = filtered.reduce((acc, m) => acc + m.reportedCostUsd, 0);
  const totalEstimated = filtered.reduce((acc, m) => acc + m.estimatedCostUsd, 0);
  const totalUnpriced = filtered.reduce((acc, m) => acc + m.unpricedRequests, 0);
  const totalCost = costDisplay(
    {
      reportedCostUsd: totalReported,
      estimatedCostUsd: totalEstimated,
      requests: totalRequests,
      unpricedRequests: totalUnpriced,
    },
    { showEstimates: showCostEstimates },
  );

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
        <StatTile
          label="Cost (reported or estimated)"
          value={totalCost.text}
          hint={totalCost.hint ?? "API-equivalent estimate where the provider reports no cost"}
        />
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
                  <div className="max-w-[170px] min-w-0">
                    <div className="font-medium truncate" title={m.displayName}>{m.displayName}</div>
                    <div className="text-[11px] text-subtle font-mono truncate" title={m.modelId}>{m.modelId}</div>
                  </div>
                ),
              },
              {
                key: "provider",
                header: "Provider",
                render: (m) => (
                  <div className="flex flex-col max-w-[110px]" title={`${m.providerDisplayName} (${m.providerId})`}>
                    <span className="truncate">{m.providerDisplayName}</span>
                    <span className="text-[11px] text-subtle truncate">{m.providerId}</span>
                  </div>
                ),
              },
              {
                key: "family",
                header: "Family",
                render: (m) => (
                  <span className="inline-flex max-w-[80px] overflow-hidden" title={m.family}>
                    <Badge>{m.family}</Badge>
                  </span>
                ),
              },
              {
                key: "tools",
                header: "Used from",
                render: (m) => (
                  <div className="flex flex-nowrap items-center gap-1 max-w-[150px] overflow-hidden">
                    {m.tools.length ? (
                      <>
                        {m.tools.slice(0, 2).map((t) => (
                          <Badge key={t} tone="info" title={t}>
                            {t}
                          </Badge>
                        ))}
                        {m.tools.length > 2 && (
                          <Badge title={m.tools.slice(2).join(", ")}>+{m.tools.length - 2}</Badge>
                        )}
                      </>
                    ) : (
                      <span className="text-subtle">—</span>
                    )}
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
                render: (m) => (
                  <Cost
                    reportedCostUsd={m.reportedCostUsd}
                    estimatedCostUsd={m.estimatedCostUsd}
                    requests={m.requests}
                    unpricedRequests={m.unpricedRequests}
                  />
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
              unpricedRequests: m.unpricedRequests,
              lastUsedAt: m.lastSeenAt,
              tools: m.tools,
            }))}
          />
        </Card>
      )}
    </div>
  );
}
