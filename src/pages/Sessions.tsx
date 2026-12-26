import { useState } from "react";
import { api } from "../services/ipc";
import { usePolling } from "../hooks";
import { Badge, Card, DataTable, EmptyState, PageHeader, SectionHeading, StatTile } from "../components/ui";
import { formatLocalDateTime, formatNumber, formatRelative, formatTokens, formatUsd } from "../services/format";
import { Activity, X } from "lucide-react";

export function SessionsPage() {
  const [tool, setTool] = useState<string>("all");
  const [selected, setSelected] = useState<string | null>(null);
  const sessions = usePolling(() => api.sessions(tool === "all" ? null : tool, 100), 20_000, [tool]);
  const detail = usePolling(
    () => (selected ? api.sessionDetail(selected) : Promise.resolve(null)),
    30_000,
    [selected],
  );

  const rows = sessions.data ?? [];
  const totalTokens = rows.reduce((a, s) => a + s.totalTokens, 0);
  const totalRequests = rows.reduce((a, s) => a + s.requests, 0);
  const tools = Array.from(new Set(rows.map((r) => r.toolId)));

  return (
    <div className="animate-in">
      <PageHeader
        title="Sessions"
        description="Every coding session recorded by your AI tools, with the models it used and its token and cost totals."
        actions={
          <select className="input" value={tool} onChange={(e) => setTool(e.target.value)}>
            <option value="all">All tools</option>
            {tools.map((t) => (
              <option key={t} value={t}>
                {t}
              </option>
            ))}
          </select>
        }
      />

      <div className="grid grid-cols-2 lg:grid-cols-4 gap-4 mb-4">
        <StatTile label="Sessions" value={formatNumber(rows.length)} icon={<Activity size={15} />} />
        <StatTile label="Requests" value={formatNumber(totalRequests)} />
        <StatTile label="Tokens" value={formatTokens(totalTokens)} />
        <StatTile
          label="Cost"
          value={formatUsd(rows.reduce((a, s) => a + s.estimatedCostUsd, 0))}
          hint="API-equivalent estimate"
        />
      </div>

      <div className="grid grid-cols-1 xl:grid-cols-3 gap-4">
        <Card className={selected ? "xl:col-span-2" : "xl:col-span-3"}>
          <SectionHeading title="Session history" subtitle="Select a session to see its per-model breakdown." />
          {rows.length ? (
            <DataTable
              rows={rows}
              getKey={(s) => `${s.toolId}|${s.sessionId}`}
              columns={[
                {
                  key: "session",
                  header: "Session",
                  render: (s) => (
                    <button className="text-left" onClick={() => setSelected(s.sessionId)}>
                      <div className="font-medium truncate">{s.title ?? s.project ?? s.sessionId}</div>
                      <div className="text-[11px] text-subtle font-mono truncate">{s.sessionId}</div>
                    </button>
                  ),
                },
                { key: "tool", header: "Tool", render: (s) => <Badge tone="info">{s.toolName}</Badge> },
                { key: "project", header: "Project", render: (s) => s.project ?? "—" },
                {
                  key: "models",
                  header: "Models",
                  render: (s) => (
                    <div className="flex flex-wrap gap-1 max-w-[280px]">
                      {s.models.slice(0, 3).map((m) => (
                        <Badge key={m}>{m}</Badge>
                      ))}
                      {s.models.length > 3 && <Badge>+{s.models.length - 3}</Badge>}
                    </div>
                  ),
                },
                { key: "requests", header: "Requests", align: "right", render: (s) => formatNumber(s.requests) },
                { key: "tokens", header: "Tokens", align: "right", render: (s) => formatTokens(s.totalTokens) },
                { key: "cost", header: "Cost", align: "right", render: (s) => formatUsd(s.estimatedCostUsd) },
                {
                  key: "last",
                  header: "Last activity",
                  align: "right",
                  render: (s) => <span className="text-[11px] text-muted">{formatRelative(s.lastActivityAt)}</span>,
                },
              ]}
            />
          ) : (
            <EmptyState
              title="No sessions recorded yet"
              description="Sessions appear as soon as Claude Code, Codex or OpenCode write local usage records that AI Usage Monitor can read."
              icon={<Activity size={22} />}
            />
          )}
        </Card>

        {selected && (
          <Card>
            <SectionHeading
              title="Session detail"
              actions={
                <button className="btn btn-ghost" onClick={() => setSelected(null)} aria-label="Close session detail">
                  <X size={14} />
                </button>
              }
            />
            {detail.data ? (
              <div className="flex flex-col gap-3">
                <div>
                  <div className="label-xs">Session</div>
                  <div className="text-[13px] font-mono break-all">{detail.data.sessionId}</div>
                </div>
                {detail.data.session && (
                  <div className="grid grid-cols-2 gap-2 text-[12px]">
                    <div>
                      <div className="label-xs">Tool</div>
                      {detail.data.session.toolName}
                    </div>
                    <div>
                      <div className="label-xs">Project</div>
                      {detail.data.session.project ?? "—"}
                    </div>
                    <div>
                      <div className="label-xs">Started</div>
                      {formatLocalDateTime(detail.data.session.startedAt)}
                    </div>
                    <div>
                      <div className="label-xs">Last activity</div>
                      {formatLocalDateTime(detail.data.session.lastActivityAt)}
                    </div>
                  </div>
                )}
                <div className="grid grid-cols-2 gap-2">
                  <div className="panel p-2.5">
                    <div className="label-xs">Requests</div>
                    <div className="text-lg font-semibold tabular">{formatNumber(detail.data.totals.requests)}</div>
                  </div>
                  <div className="panel p-2.5">
                    <div className="label-xs">Tokens</div>
                    <div className="text-lg font-semibold tabular">{formatTokens(detail.data.totals.totalTokens)}</div>
                  </div>
                </div>
                <div>
                  <div className="label-xs mb-1.5">Models in this session</div>
                  <div className="flex flex-col gap-1.5">
                    {detail.data.models.map((m) => (
                      <div key={`${m.providerId}|${m.modelId}`} className="flex items-center justify-between gap-2 text-[12px]">
                        <div className="min-w-0">
                          <div className="truncate">{m.displayName}</div>
                          <div className="text-[10px] text-subtle font-mono truncate">{m.providerId}</div>
                        </div>
                        <span className="tabular shrink-0">{formatTokens(m.totalTokens)}</span>
                      </div>
                    ))}
                  </div>
                </div>
                <div className="text-[11px] text-subtle">
                  Estimated cost {formatUsd(detail.data.totals.estimatedCostUsd)} (API-equivalent)
                </div>
              </div>
            ) : (
              <EmptyState title="Loading session…" />
            )}
          </Card>
        )}
      </div>
    </div>
  );
}
