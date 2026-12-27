import { useState } from "react";
import { api } from "../services/ipc";
import { usePolling, useShowCostEstimates } from "../hooks";
import { Card, Cost, DataTable, EmptyState, PageHeader, SectionHeading, StatTile } from "../components/ui";
import { CostTrendChart, ModelUsageChart, ProviderComparisonChart, TokenTrendChart } from "../charts";
import {
  costDisplay,
  formatNumber,
  formatSignedPercent,
  formatTokens,
  formatUsd,
  type BucketType,
} from "../services/format";
import { BarChart3 } from "lucide-react";

export function AnalyticsPage() {
  const [days, setDays] = useState(14);
  const [bucket, setBucket] = useState("day");
  const [providerId, setProviderId] = useState<string>("all");
  const showCostEstimates = useShowCostEstimates();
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
  const requestsDelta = delta(totals?.requests, prev?.requests);
  const cost = costDisplay(
    {
      reportedCostUsd: totals?.reportedCostUsd,
      estimatedCostUsd: totals?.estimatedCostUsd,
      requests: totals?.requests,
      unpricedRequests: totals?.unpricedRequests,
    },
    { showEstimates: showCostEstimates },
  );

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
          hint={requestsDelta !== null ? `${formatSignedPercent(requestsDelta)} vs previous period` : undefined}
          icon={<BarChart3 size={15} />}
        />
        <StatTile label="Total tokens" value={formatTokens(totals?.totalTokens ?? 0)} hint={`in ${formatTokens(totals?.inputTokens ?? 0)} · out ${formatTokens(totals?.outputTokens ?? 0)}`} />
        <StatTile label="Cache tokens" value={formatTokens((totals?.cacheReadTokens ?? 0) + (totals?.cacheWriteTokens ?? 0))} hint="Cache reads + writes" />
        <StatTile
          label="Cost"
          value={cost.text}
          hint={
            cost.hint ??
            (showCostEstimates
              ? `${formatUsd(totals?.reportedCostUsd ?? 0)} reported · ${formatUsd(totals?.estimatedCostUsd ?? 0)} estimated`
              : undefined)
          }
        />
      </div>

      <div className="grid grid-cols-1 xl:grid-cols-2 gap-4 mb-4">
        <Card>
          <SectionHeading title="Token trend" subtitle={`Per ${bucket}`} />
          {data?.series.length ? <TokenTrendChart data={data.series} bucket={bucket as BucketType} /> : <EmptyState title="No usage in this range" />}
        </Card>
        <Card>
          <SectionHeading title="Cost trend" subtitle="API-equivalent estimates vs. cost reported by providers." />
          {!showCostEstimates ? (
            <EmptyState title="Cost estimates are turned off in Settings" />
          ) : data?.series.length ? (
            <CostTrendChart data={data.series} bucket={bucket as BucketType} />
          ) : (
            <EmptyState title="No cost data in this range" />
          )}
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
                  <div className="max-w-[190px]">
                    <div className="font-medium truncate" title={m.displayName}>{m.displayName}</div>
                    <div className="text-[11px] text-subtle font-mono truncate" title={m.modelId}>{m.modelId}</div>
                  </div>
                ),
              },
              {
                key: "provider",
                header: "Provider",
                render: (m) => (
                  <span className="block max-w-[90px] truncate" title={m.providerId}>{m.providerId}</span>
                ),
              },
              { key: "requests", header: "Requests", align: "right", render: (m) => formatNumber(m.requests) },
              { key: "in", header: "Input", align: "right", render: (m) => formatTokens(m.inputTokens) },
              { key: "out", header: "Output", align: "right", render: (m) => formatTokens(m.outputTokens) },
              { key: "cache", header: "Cache", align: "right", render: (m) => formatTokens(m.cacheReadTokens + m.cacheWriteTokens) },
              { key: "tokens", header: "Total", align: "right", render: (m) => formatTokens(m.totalTokens) },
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
            ]}
          />
        ) : (
          <EmptyState title="No model usage in this range" />
        )}
      </Card>
    </div>
  );
}
