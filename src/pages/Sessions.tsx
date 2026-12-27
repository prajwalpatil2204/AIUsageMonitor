import { useEffect, useRef, useState } from "react";
import type { SessionRow } from "../types";
import { api } from "../services/ipc";
import { usePolling, useShowCostEstimates } from "../hooks";
import { Badge, Card, Cost, DataTable, EmptyState, PageHeader, SectionHeading, StatTile } from "../components/ui";
import {
  costDisplay,
  formatLocalDateTime,
  formatNumber,
  formatRelative,
  formatTokens,
} from "../services/format";
import { Activity, X } from "lucide-react";

/** Number of sessions loaded per request. */
export const SESSION_LIMIT = 500;

/**
 * Builds the tool filter options from the unfiltered session list so choosing
 * one tool never removes the other tools from the dropdown. Labels are the
 * human tool names ("Claude Code"), not internal ids.
 */
export function buildToolOptions(
  rows: Array<{ toolId: string; toolName: string }>,
): Array<{ value: string; label: string }> {
  const names = new Map<string, string>();
  rows.forEach((row) => {
    if (row.toolId && !names.has(row.toolId)) names.set(row.toolId, row.toolName || row.toolId);
  });
  return Array.from(names.entries())
    .sort((a, b) => a[1].localeCompare(b[1]))
    .map(([value, label]) => ({ value, label }));
}

export function SessionsPage() {
  const [tool, setTool] = useState<string>("all");
  const [selected, setSelected] = useState<string | null>(null);
  const showCostEstimates = useShowCostEstimates();
  // Unfiltered list: used for the tool filter options so they stay stable.
  const allSessions = usePolling(() => api.sessions(null, SESSION_LIMIT), 30_000, []);
  const toolSessions = usePolling(
    () => (tool === "all" ? Promise.resolve(null) : api.sessions(tool, SESSION_LIMIT)),
    20_000,
    [tool],
  );
  const detail = usePolling(
    () => (selected ? api.sessionDetail(selected) : Promise.resolve(null)),
    30_000,
    [selected],
  );
  const detailRef = useRef<HTMLDivElement | null>(null);

  // Below the xl breakpoint the detail card sits above the list; bring it
  // into view so selecting a session visibly does something.
  useEffect(() => {
    if (!selected) return;
    if (typeof window !== "undefined" && window.innerWidth < 1280) {
      detailRef.current?.scrollIntoView?.({ behavior: "smooth", block: "start" });
    }
  }, [selected]);

  const rows: SessionRow[] = (tool === "all" ? allSessions.data : toolSessions.data) ?? [];
  const toolOptions = buildToolOptions(allSessions.data ?? []);
  const limitReached = rows.length >= SESSION_LIMIT;

  const totalTokens = rows.reduce((a, s) => a + s.totalTokens, 0);
  const totalRequests = rows.reduce((a, s) => a + s.requests, 0);
  const totalEstimated = rows.reduce((a, s) => a + s.estimatedCostUsd, 0);
  const totalUnpriced = rows.reduce((a, s) => a + s.unpricedRequests, 0);
  const totalCost = costDisplay(
    {
      reportedCostUsd: 0,
      estimatedCostUsd: totalEstimated,
      requests: totalRequests,
      unpricedRequests: totalUnpriced,
    },
    { showEstimates: showCostEstimates },
  );

  const selectedRow = selected ? rows.find((r) => r.sessionId === selected) : undefined;
  const selectedKey = selectedRow ? `${selectedRow.toolId}|${selectedRow.sessionId}` : null;

  return (
    <div className="animate-in">
      <PageHeader
        title="Sessions"
        description="Every coding session recorded by your AI tools, with the models it used and its token and cost totals."
        actions={
          <select className="input" value={tool} onChange={(e) => setTool(e.target.value)} aria-label="Filter by tool">
            <option value="all">All tools</option>
            {toolOptions.map((t) => (
              <option key={t.value} value={t.value}>
                {t.label}
              </option>
            ))}
          </select>
        }
      />

      <div className="grid grid-cols-2 lg:grid-cols-4 gap-4 mb-4">
        <StatTile
          label={limitReached ? "Latest sessions" : "Sessions"}
          value={formatNumber(rows.length)}
          hint={limitReached ? `Showing the latest ${SESSION_LIMIT}` : undefined}
          icon={<Activity size={15} />}
        />
        <StatTile label="Requests" value={formatNumber(totalRequests)} />
        <StatTile label="Tokens" value={formatTokens(totalTokens)} />
        <StatTile
          label="Cost"
          value={totalCost.text}
          hint={totalCost.hint ?? "API-equivalent estimate"}
        />
      </div>

      <div className="grid grid-cols-1 xl:grid-cols-3 gap-4 items-start">
        {selected && (
          <div
            ref={detailRef}
            className="order-first xl:order-last xl:col-span-1 xl:sticky xl:top-0 self-start"
          >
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
                            <div className="truncate" title={m.displayName}>{m.displayName}</div>
                            <div className="text-[10px] text-subtle font-mono truncate" title={m.providerId}>{m.providerId}</div>
                          </div>
                          <span className="tabular shrink-0">{formatTokens(m.totalTokens)}</span>
                        </div>
                      ))}
                    </div>
                  </div>
                  <div className="text-[11px] text-subtle">
                    Cost{" "}
                    <Cost
                      reportedCostUsd={detail.data.totals.reportedCostUsd}
                      estimatedCostUsd={detail.data.totals.estimatedCostUsd}
                      requests={detail.data.totals.requests}
                      unpricedRequests={detail.data.totals.unpricedRequests}
                    />{" "}
                    (API-equivalent estimate)
                  </div>
                </div>
              ) : (
                <EmptyState title="Loading session…" />
              )}
            </Card>
          </div>
        )}

        <Card className={selected ? "order-last xl:order-first xl:col-span-2" : "xl:col-span-3"}>
          <SectionHeading title="Session history" subtitle="Select a session to see its per-model breakdown." />
          {rows.length ? (
            <DataTable
              rows={rows}
              getKey={(s) => `${s.toolId}|${s.sessionId}`}
              onRowClick={(s) => setSelected(s.sessionId)}
              selectedKey={selectedKey}
              columns={[
                {
                  key: "session",
                  header: "Session",
                  render: (s) => {
                    const label = s.title ?? s.project ?? s.sessionId;
                    return (
                      <button
                        className="text-left block max-w-[170px]"
                        onClick={(e) => {
                          e.stopPropagation();
                          setSelected(s.sessionId);
                        }}
                      >
                        <div className="font-medium truncate" title={label}>{label}</div>
                        <div className="text-[11px] text-subtle font-mono truncate" title={s.sessionId}>{s.sessionId}</div>
                      </button>
                    );
                  },
                },
                { key: "tool", header: "Tool", render: (s) => <Badge tone="info">{s.toolName}</Badge> },
                {
                  key: "project",
                  header: "Project",
                  render: (s) => (
                    <span className="block max-w-[95px] truncate" title={s.project ?? undefined}>
                      {s.project ?? "—"}
                    </span>
                  ),
                },
                {
                  key: "models",
                  header: "Models",
                  render: (s) => (
                    <div
                      className="flex flex-nowrap items-center gap-1 max-w-[135px] overflow-hidden"
                      title={s.models.join(", ")}
                    >
                      {s.models.slice(0, 2).map((m) => (
                        <Badge key={m} title={m}>{m}</Badge>
                      ))}
                      {s.models.length > 2 && <Badge title={s.models.slice(2).join(", ")}>+{s.models.length - 2}</Badge>}
                    </div>
                  ),
                },
                { key: "requests", header: "Requests", align: "right", render: (s) => formatNumber(s.requests) },
                { key: "tokens", header: "Tokens", align: "right", render: (s) => formatTokens(s.totalTokens) },
                {
                  key: "cost",
                  header: "Cost",
                  align: "right",
                  render: (s) => (
                    <Cost
                      reportedCostUsd={0}
                      estimatedCostUsd={s.estimatedCostUsd}
                      requests={s.requests}
                      unpricedRequests={s.unpricedRequests}
                    />
                  ),
                },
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
      </div>
    </div>
  );
}
