import { useState } from "react";
import type { ProviderInfo } from "../types";
import { api } from "../services/ipc";
import { useAction, useNow, usePolling } from "../hooks";
import { Badge, Banner, Card, Cost, EmptyState, KeyValueRow, PageHeader, SectionHeading, Toggle } from "../components/ui";
import { ProviderQuotaBlockView } from "../components/QuotaCard";
import { QuotaHistoryChart, TokenTrendChart } from "../charts";
import {
  classNames,
  formatLocalDateTime,
  formatRelative,
  formatTokens,
  integrationStateLabel,
  isUnconfiguredState,
  providerActivityText,
  sourceLabel,
} from "../services/format";
import { ArrowLeft, CheckCircle2, KeyRound, RefreshCw, ShieldAlert, ShieldCheck } from "lucide-react";

export function ProvidersPage({
  selectedProvider,
  onSelect,
}: {
  selectedProvider: string | null;
  onSelect: (id: string | null) => void;
}) {
  const providers = usePolling(() => api.providers(), 15_000, []);
  if (selectedProvider) {
    return <ProviderDetailView providerId={selectedProvider} onBack={() => onSelect(null)} />;
  }
  const list = providers.data ?? [];
  return (
    <div className="animate-in">
      <PageHeader
        title="Providers"
        description="Every integration, what it reads on this machine, what it can deliver, and its collection health."
        actions={
          <button className="btn" onClick={() => providers.refresh()}>
            <RefreshCw size={13} /> Refresh
          </button>
        }
      />
      <div className="grid grid-cols-1 lg:grid-cols-2 gap-4">
        {list.map((p) => (
          <ProviderCard
            key={p.providerId}
            provider={p}
            onOpen={() => onSelect(p.providerId)}
            onChanged={() => providers.refresh()}
          />
        ))}
        {!list.length && (
          <Card>
            <EmptyState title="Loading integrations…" />
          </Card>
        )}
      </div>
    </div>
  );
}

function ProviderCard({
  provider,
  onOpen,
  onChanged,
}: {
  provider: ProviderInfo;
  onOpen: () => void;
  onChanged: () => void;
}) {
  const { run, pending } = useAction((enabled: boolean) => api.setProviderEnabled(provider.providerId, enabled));
  const tone =
    provider.state === "active"
      ? "ok"
      : provider.state === "error"
        ? "danger"
        : provider.state === "blocked" || provider.state === "needs-configuration"
          ? "warn"
          : "neutral";

  return (
    <Card>
      <div className="flex items-start justify-between gap-4">
        <div className="min-w-0">
          <div className="flex items-center gap-2">
            <h3 className="text-[15px] font-semibold tracking-tight truncate">{provider.displayName}</h3>
            <Badge tone={tone as any}>{integrationStateLabel(provider.state)}</Badge>
            {provider.plan && <Badge tone="info">{provider.plan}</Badge>}
          </div>
          <p className="text-xs text-muted mt-1.5 leading-relaxed">{provider.description}</p>
        </div>
        <Toggle
          checked={provider.enabled}
          onChange={async (v) => {
            await run(v);
            onChanged();
          }}
          label=""
          ariaLabel={`${provider.enabled ? "Disable" : "Enable"} ${provider.displayName}`}
          disabled={pending}
        />
      </div>

      <div className="grid grid-cols-2 gap-x-4 mt-3">
        <CapabilityRow label="Provider-reported quota" ok={provider.capabilities.providerReportedQuota} />
        <CapabilityRow label="Local usage records" ok={provider.capabilities.localUsageRecords} />
        <CapabilityRow label="Session history" ok={provider.capabilities.sessionHistory} />
        <CapabilityRow label="Model breakdown" ok={provider.capabilities.modelBreakdown} />
      </div>

      {provider.message && (
        <p className="text-[11px] text-muted mt-3 leading-relaxed rounded-lg px-2.5 py-2" style={{ background: "var(--surface-sunken)" }}>
          {provider.message}
        </p>
      )}
      {provider.lastError && (
        <p className="text-[11px] text-[color:var(--color-danger-500)] mt-2 leading-relaxed">{provider.lastError}</p>
      )}

      <div className="flex items-center justify-between mt-3">
        <span className="text-[11px] text-subtle">
          {providerActivityText(provider)}
        </span>
        <button className="btn" onClick={onOpen}>
          Details
        </button>
      </div>
    </Card>
  );
}

function CapabilityRow({ label, ok }: { label: string; ok: boolean }) {
  return (
    <div className="flex items-center gap-1.5 py-0.5 text-[11px]">
      {ok ? (
        <CheckCircle2 size={12} className="text-[color:var(--color-accent-500)] shrink-0" />
      ) : (
        <ShieldAlert size={12} className="text-subtle shrink-0" />
      )}
      <span className={classNames(ok ? "" : "text-subtle")}>{label}</span>
    </div>
  );
}

function ProviderDetailView({ providerId, onBack }: { providerId: string; onBack: () => void }) {
  const now = useNow(1000);
  const detail = usePolling(() => api.providerDetail(providerId, 30), 10_000, [providerId]);
  const [secret, setSecret] = useState("");
  const [configValues, setConfigValues] = useState<Record<string, string> | null>(null);
  const [saved, setSaved] = useState<string | null>(null);

  const info = detail.data?.info;
  const collect = useAction(() => api.collectProvider(providerId));

  const effectiveConfig = configValues ?? info?.config ?? {};

  const saveConfig = async () => {
    await api.setProviderConfig(providerId, effectiveConfig);
    setSaved("Configuration saved");
    detail.refresh();
  };

  const saveSecret = async () => {
    if (!secret.trim()) return;
    await api.setProviderSecret(providerId, secret.trim());
    setSecret("");
    setSaved("Credential stored securely (DPAPI, user scope)");
    detail.refresh();
  };

  const clearSecret = async () => {
    await api.clearProviderSecret(providerId);
    setSaved("Credential removed");
    detail.refresh();
  };

  if (!detail.data || !info) {
    return (
      <div>
        <button className="btn mb-4" onClick={onBack}>
          <ArrowLeft size={13} /> Back to providers
        </button>
        <Card>
          <EmptyState title={detail.error ? `Could not load provider: ${detail.error}` : "Loading…"} />
        </Card>
      </div>
    );
  }

  const quotaPoints = (detail.data.quotaHistory ?? [])
    .filter((q) => q.usedPercent !== null)
    .map((q) => ({
      t: formatLocalDateTime(q.collectedAt),
      used: q.usedPercent as number,
      label: q.label,
    }))
    .reverse();

  return (
    <div className="animate-in">
      <button className="btn mb-4" onClick={onBack}>
        <ArrowLeft size={13} /> Back to providers
      </button>

      <PageHeader
        title={info.displayName}
        description={info.description}
        actions={
          <button className="btn btn-primary" onClick={() => collect.run()} disabled={collect.pending}>
            <RefreshCw size={13} className={collect.pending ? "animate-spin" : undefined} />
            {collect.pending ? "Collecting…" : "Collect this provider"}
          </button>
        }
      />

      {info.state === "blocked" && (
        <div className="mb-4">
          <Banner tone="warn">{info.message}</Banner>
        </div>
      )}
      {info.state === "error" && info.lastError && (
        <div className="mb-4">
          <Banner tone="danger">{info.lastError}</Banner>
        </div>
      )}

      <div className="grid grid-cols-1 xl:grid-cols-3 gap-4 mb-4">
        <Card className="xl:col-span-2">
          <SectionHeading title="Quota" subtitle="Provider-reported quota is shown separately from locally measured consumption." />
          {detail.data.quotas.length ? (
            <div className="flex flex-col gap-2">
              <ProviderQuotaBlockView
                block={{
                  providerId: info.providerId,
                  providerName: info.displayName,
                  plan: info.plan,
                  accountLabel: info.accountLabel,
                  quotas: detail.data.quotas,
                  tightestRemainingPercent: null,
                  tightestLabel: null,
                  hasProviderReportedData: detail.data.quotas.some((q) => q.source === "provider-reported"),
                  availabilityNote: null,
                }}
                now={now}
              />
            </div>
          ) : (
            <EmptyState title="No quota windows recorded for this provider" />
          )}

          {detail.data.localConsumption.length > 0 && (
            <div className="mt-4">
              <div className="label-xs mb-2">Locally measured consumption (not quota)</div>
              <div className="grid grid-cols-1 md:grid-cols-3 gap-2.5">
                {detail.data.localConsumption.map((c) => (
                  <div key={c.label} className="panel p-3">
                    <div className="text-[12px] font-medium">{c.label}</div>
                    <div className="text-lg font-semibold tabular mt-1">{formatTokens(c.totalTokens)}</div>
                    <div className="text-[11px] text-subtle tabular">
                      {c.requests} requests ·{" "}
                      <Cost
                        reportedCostUsd={c.reportedCostUsd}
                        estimatedCostUsd={c.estimatedCostUsd}
                        requests={c.requests}
                        unpricedRequests={c.unpricedRequests}
                      />
                    </div>
                    <div className="text-[10px] text-subtle mt-1.5 leading-relaxed">{c.note}</div>
                  </div>
                ))}
              </div>
            </div>
          )}
        </Card>

        <Card>
          <SectionHeading title="Integration health" />
          <KeyValueRow label="Status" value={<Badge tone={info.state === "active" ? "ok" : info.state === "error" ? "danger" : "warn"}>{integrationStateLabel(info.state)}</Badge>} />
          <KeyValueRow label="Detected on this machine" value={info.detected ? "Yes" : "No"} />
          <KeyValueRow label="Plan" value={info.plan ?? "—"} />
          <KeyValueRow label="Account" value={info.accountLabel ?? "—"} />
          <KeyValueRow
            label={isUnconfiguredState(info.state) ? "Last checked" : "Last successful read"}
            value={formatRelative(
              isUnconfiguredState(info.state) ? (info.lastAttemptAt ?? info.lastSuccessAt) : info.lastSuccessAt,
              now,
            )}
          />
          {!isUnconfiguredState(info.state) && (
            <KeyValueRow label="Last attempt" value={formatRelative(info.lastAttemptAt, now)} />
          )}
          <div className="mt-3">
            <div className="label-xs mb-1.5">Sources inspected (read-only)</div>
            <ul className="flex flex-col gap-1">
              {info.sources.map((s) => (
                <li key={s} className="text-[11px] font-mono text-subtle break-all">
                  {s}
                </li>
              ))}
              {!info.sources.length && <li className="text-[11px] text-subtle">Nothing inspected yet</li>}
            </ul>
          </div>
        </Card>
      </div>

      <div className="grid grid-cols-1 xl:grid-cols-3 gap-4 mb-4">
        <Card className="xl:col-span-2">
          <SectionHeading title="Token usage · 30 days" />
          {detail.data.series.length ? (
            <TokenTrendChart data={detail.data.series} height={200} />
          ) : (
            <EmptyState title="No usage recorded for this provider yet" />
          )}
        </Card>
        <Card>
          <SectionHeading title="Quota history" subtitle="Stored snapshots of what this provider reported." />
          {quotaPoints.length ? (
            <QuotaHistoryChart points={quotaPoints} />
          ) : (
            <EmptyState title="No quota history yet" description="Snapshots are stored on every collection, so a history builds up automatically." />
          )}
        </Card>
      </div>

      <Card className="mb-4">
        <SectionHeading title="Models used" subtitle="Each model stays separate, with its own token and cost totals." />
        {detail.data.models.length ? (
          <div className="flex flex-col gap-1.5">
            {detail.data.models.map((m) => (
              <div key={`${m.providerId}|${m.modelId}`} className="flex items-center justify-between gap-3 py-1.5">
                <div className="min-w-0">
                  <div className="text-[13px] font-medium truncate">{m.displayName}</div>
                  <div className="text-[11px] text-subtle font-mono truncate">{m.modelId}</div>
                </div>
                <div className="text-right shrink-0 tabular">
                  <div className="text-[13px] font-medium">{formatTokens(m.totalTokens)}</div>
                  <div className="text-[11px] text-subtle">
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
          <EmptyState title="No models recorded yet" />
        )}
      </Card>

      {(info.requiresCredentials || Object.keys(info.config).length > 0 || ["github-copilot", "custom-openai", "windsurf"].includes(info.providerId)) && (
        <Card>
          <SectionHeading
            title="Configuration"
            subtitle="Credentials are stored encrypted with Windows DPAPI (user scope) and never written to the database or logs."
            actions={
              info.docsUrl ? (
                <a className="btn" href={info.docsUrl} target="_blank" rel="noreferrer">
                  Provider docs
                </a>
              ) : undefined
            }
          />
          {saved && (
            <div className="mb-3">
              <Banner tone="info">{saved}</Banner>
            </div>
          )}
          {info.requiresSecret && (
            <div className="flex items-end gap-2 mb-4">
              <label className="flex flex-col gap-1 flex-1 max-w-md">
                <span className="text-[13px] font-medium flex items-center gap-1.5">
                  <KeyRound size={13} /> API key / token
                  {info.hasSecret && <Badge tone="ok">stored</Badge>}
                </span>
                <input
                  className="input"
                  type="password"
                  value={secret}
                  placeholder={info.hasSecret ? "•••••••• (stored)" : "paste credential"}
                  onChange={(e) => setSecret(e.target.value)}
                  autoComplete="off"
                />
              </label>
              <button className="btn btn-primary" onClick={saveSecret} disabled={!secret.trim()}>
                <ShieldCheck size={13} /> Store securely
              </button>
              {info.hasSecret && (
                <button className="btn" onClick={clearSecret}>
                  Remove
                </button>
              )}
            </div>
          )}

          <div className="grid grid-cols-1 md:grid-cols-2 gap-3">
            {configFieldsFor(info.providerId).map((field) => (
              <label key={field.key} className="flex flex-col gap-1">
                <span className="text-[13px] font-medium">{field.label}</span>
                <span className="text-[11px] text-muted">{field.help}</span>
                <input
                  className="input"
                  value={effectiveConfig[field.key] ?? ""}
                  placeholder={field.placeholder}
                  onChange={(e) => setConfigValues({ ...effectiveConfig, [field.key]: e.target.value })}
                />
              </label>
            ))}
          </div>
          <div className="mt-3">
            <button className="btn btn-primary" onClick={saveConfig}>
              Save configuration
            </button>
          </div>
        </Card>
      )}

      {info.providerId === "anthropic" && <ClaudeBridgeHelp />}
    </div>
  );
}

function configFieldsFor(providerId: string): Array<{ key: string; label: string; help: string; placeholder?: string }> {
  switch (providerId) {
    case "anthropic":
      return [{ key: "claudeDir", label: "Claude Code directory", help: "Leave empty to auto-detect (~/.claude).", placeholder: "C:\\Users\\you\\.claude" }];
    case "openai-codex":
      return [{ key: "codexDir", label: "Codex home directory", help: "Leave empty to auto-detect (~/.codex or %CODEX_HOME%).", placeholder: "C:\\Users\\you\\.codex" }];
    case "opencode":
      return [{ key: "opencodeDir", label: "OpenCode data directory", help: "Leave empty to auto-detect (opencode.db location).", placeholder: "C:\\Users\\you\\.local\\share\\opencode" }];
    case "github-copilot":
      return [
        { key: "username", label: "GitHub username", help: "For user-billed Copilot plans.", placeholder: "octocat" },
        { key: "organization", label: "Organisation (optional)", help: "Use instead of username for organisation-billed plans." },
        { key: "includedPremiumRequests", label: "Included premium requests / month", help: "GitHub does not return your plan allowance; enter it to see a percentage.", placeholder: "300" },
        { key: "includedCreditsUsd", label: "Included AI credits (USD) / month", help: "Used instead of request allowance when set.", placeholder: "10" },
      ];
    case "cursor":
      return [];
    case "windsurf":
      return [{ key: "usageUrl", label: "Enterprise usage endpoint (optional)", help: "Only used if your organisation provides one." }];
    case "custom-openai":
      return [{ key: "baseUrl", label: "Base URL", help: "Any OpenAI-compatible endpoint, e.g. https://api.example.com/v1" }];
    default:
      return [];
  }
}

function ClaudeBridgeHelp() {
  const [snippet, setSnippet] = useState<string | null>(null);
  return (
    <Card className="mt-4">
      <SectionHeading
        title="Optional: real Claude quota percentages"
        subtitle="Anthropic does not write subscription quota to disk. Claude Code can hand its own status-line JSON to a command you configure — if you add the snippet below, AI Usage Monitor reads the 5-hour and weekly percentages Claude Code receives. Nothing is installed automatically: your Claude configuration is never modified by this application."
        actions={
          <button
            className="btn"
            onClick={async () => {
              setSnippet(await api.claudeBridgeSnippet());
            }}
          >
            Show snippet
          </button>
        }
      />
      {snippet && (
        <pre
          className="text-[11px] font-mono p-3 rounded-lg overflow-x-auto"
          style={{ background: "var(--surface-sunken)", border: "1px solid var(--border)" }}
        >
          {snippet}
        </pre>
      )}
      <p className="text-[11px] text-subtle mt-2 leading-relaxed">
        Add this to <code>~/.claude/settings.json</code> yourself if you want provider-reported Claude quota. Without it,
        AI Usage Monitor shows your Claude token usage and states plainly that the quota percentage is not available —
        it never estimates one.
      </p>
    </Card>
  );
}
