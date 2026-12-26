import { useState } from "react";
import { api } from "../services/ipc";
import { usePolling } from "../hooks";
import { Card, DataTable, EmptyState, PageHeader, SectionHeading, StatTile } from "../components/ui";
import { CostTrendChart, ModelUsageChart, ProviderComparisonChart, TokenTrendChart } from "../charts";
import { formatNumber, formatTokens, formatUsd } from "../services/format";
import { BarChart3 } from "lucide-react";

export function AnalyticsPage() {
  const [days, setDays] = useState(14);
  const [bucket, setBucket] = useState("day");
  const [providerId, setProviderId] = useState<string>("all");
  const analytics = usePolling(
    () => api.analytics(days, bucket, providerId === "all" ? {} : { providerId }),
    20_000,
    [days, bucket, providerId],
  );
  const providers = usePolling(() => api.providers(), 60_000, []);

  const data = analytics.data;
  const totals = data?.totals;
  const prev = data?.previousTotals;
  const delta = (now?: number, before?: number) => {
    if (!before || !now) return null;
    return ((now - before) / before) * 100;
  };

  return (
    <div className="animate-in">
      <PageHeader
        title="Analytics"
        description="Daily, weekly and monthly reports across providers and models, with token and cost trends."
        actions={
          <div className="flex items-center gap-2">
            <select className="input" value={days} onChange={(e) => setDays(Number(e.target.value))}>
              <option value={7}>Last 7 days</option>
              <option value={14}>Last 14 days</option>
              <option value={30}>Last 30 days</option>
              <option value={90}>Last 90 days</option>
              <option value={365}>Last year</option>
            </select>
            <select className="input" value={bucket} onChange={(e) => setBucket(e.target.value)}>
              <option value="hour">Hourly</option>
              <option value="day">Daily</option>
              <option value="week">Weekly</option>
              <option value="month">Monthly</option>
            </select>
            <select className="input" value={providerId} onChange={(e) => setProviderId(e.target.value)}>
              <option value="all">All providers</option>
              {(providers.data ?? []).map((p) => (
                <option key={p.providerId} value={p.providerId}>
                  {p.displayName}
                </option>
              ))}
            </select>
          </div>
        }
      />

      <div className="grid grid-cols-2 lg:grid-cols-4 gap-4 mb-4">
        <StatTile
          label="Requests"
          value={formatNumber(totals?.requests ?? 0)}
          hint={delta(totals?.requests, prev?.requests) !== null ? `${delta(totals?.requests, prev?.requests)!.toFixed(0)}% vs previous period` : undefined}
          icon={<BarChart3 size={15} />}
        />
        <StatTile label="Total tokens" value={formatTokens(totals?.totalTokens ?? 0)} hint={`in ${formatTokens(totals?.inputTokens ?? 0)} · out ${formatTokens(totals?.outputTokens ?? 0)}`} />
        <StatTile label="Cache tokens" value={formatTokens((totals?.cacheReadTokens ?? 0) + (totals?.cacheWriteTokens ?? 0))} hint="Cache reads + writes" />
        <StatTile
          label="Cost"
          value={formatUsd((totals?.reportedCostUsd ?? 0) + (totals?.estimatedCostUsd ?? 0))}
          hint={`${formatUsd(totals?.reportedCostUsd ?? 0)} reported · ${formatUsd(totals?.estimatedCostUsd ?? 0)} estimated`}
        />
      </div>

      <div className="grid grid-cols-1 xl:grid-cols-2 gap-4 mb-4">
        <Card>
          <SectionHeading title="Token trend" subtitle={`Bucketed ${bucket}.`} />
          {data?.series.length ? <TokenTrendChart data={data.series} /> : <EmptyState title="No usage in this range" />}
        </Card>
        <Card>
          <SectionHeading title="Cost trend" subtitle="API-equivalent estimates vs. cost reported by providers." />
          {data?.series.length ? <CostTrendChart data={data.series} /> : <EmptyState title="No cost data in this range" />}
        </Card>
      </div>

      <div className="grid grid-cols-1 xl:grid-cols-2 gap-4 mb-4">
        <Card>
          <SectionHeading title="Provider comparison" />
          {data?.byProvider.length ? <ProviderComparisonChart providers={data.byProvider} /> : <EmptyState title="No provider usage yet" />}
        </Card>
        <Card>
          <SectionHeading title="Model comparison" />
          {data?.byModel.length ? <ModelUsageChart models={data.byModel} /> : <EmptyState title="No model usage yet" />}
        </Card>
      </div>

      <Card>
        <SectionHeading
          title="Model breakdown"
          subtitle="Costs are API-equivalent estimates unless the provider reported a cost of its own."
        />
        {data?.byModel.length ? (
          <DataTable
            rows={data.byModel}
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
              { key: "provider", header: "Provider", render: (m) => m.providerId },
              { key: "requests", header: "Requests", align: "right", render: (m) => formatNumber(m.requests) },
              { key: "in", header: "Input", align: "right", render: (m) => formatTokens(m.inputTokens) },
              { key: "out", header: "Output", align: "right", render: (m) => formatTokens(m.outputTokens) },
              { key: "cache", header: "Cache", align: "right", render: (m) => formatTokens(m.cacheReadTokens + m.cacheWriteTokens) },
              { key: "tokens", header: "Total", align: "right", render: (m) => formatTokens(m.totalTokens) },
              { key: "cost", header: "Cost", align: "right", render: (m) => formatUsd(m.reportedCostUsd || m.estimatedCostUsd) },
            ]}
          />
        ) : (
          <EmptyState title="No model usage in this range" />
        )}
      </Card>
    </div>
  );
}
