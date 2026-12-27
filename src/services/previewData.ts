// Development preview dataset.
//
// THIS IS SAMPLE DATA. It is returned only when the UI runs in a plain browser
// (`npm run dev` in a normal tab), where there is no Rust backend at all. The
// desktop application never uses this module: inside Tauri every number comes
// from the Rust engine. While preview data is active the UI shows a permanent,
// unmissable banner stating that no real usage is displayed.

import type {
  AppSettings,
  DashboardSummary,
  MonitorStatus,
  OpenCodeOverview,
  OverlayData,
  PriceRow,
  ProviderInfo,
  QuotaOverview,
} from "../types";

const now = new Date();
const iso = (d: Date) => d.toISOString();

export const previewBannerText =
  "Preview mode — sample data shown because this window is running in a browser without the Rust backend. No real usage or quota is displayed here.";

function daysAgo(n: number): string {
  const d = new Date(now);
  d.setDate(d.getDate() - n);
  return iso(d);
}

const quotaOverview: QuotaOverview = {
  generatedAt: iso(now),
  providers: [
    {
      providerId: "anthropic",
      providerName: "Claude",
      plan: "Claude Pro",
      accountLabel: "a***@example.com",
      tightestRemainingPercent: 89,
      tightestLabel: "5-hour limit",
      hasProviderReportedData: true,
      availabilityNote: null,
      quotas: [
        {
          providerId: "anthropic",
          providerName: "Claude",
          accountId: "a***@example.com",
          plan: "Claude Pro",
          toolId: "claude-code",
          modelId: null,
          label: "5-hour limit",
          windowType: "five-hour",
          windowMinutes: 300,
          usedPercent: 11,
          remainingPercent: 89,
          resetsAt: iso(new Date(now.getTime() + 3 * 3600 * 1000)),
          collectedAt: iso(now),
          observedAt: iso(now),
          source: "provider-reported",
          availability: "available",
          freshness: "fresh",
          detail: "Reported by Claude Code's status line (preview sample)",
          secondsToReset: 10800,
          resetCountdown: "3h 0m",
          observationAgeSecs: 30,
          collectionAgeSecs: 5,
          mostRestrictive: true,
          sortRank: 0,
        },
        {
          providerId: "anthropic",
          providerName: "Claude",
          accountId: "a***@example.com",
          plan: "Claude Pro",
          toolId: "claude-code",
          modelId: null,
          label: "Weekly · all models",
          windowType: "weekly",
          windowMinutes: 10080,
          usedPercent: 2,
          remainingPercent: 98,
          resetsAt: iso(new Date(now.getTime() + 5 * 24 * 3600 * 1000)),
          collectedAt: iso(now),
          observedAt: iso(now),
          source: "provider-reported",
          availability: "available",
          freshness: "fresh",
          detail: "Reported by Claude Code's status line (preview sample)",
          secondsToReset: 432000,
          resetCountdown: "5d 0h",
          observationAgeSecs: 30,
          collectionAgeSecs: 5,
          mostRestrictive: false,
          sortRank: 3,
        },
      ],
    },
    {
      providerId: "openai-codex",
      providerName: "Codex",
      plan: "ChatGPT Plus",
      accountLabel: null,
      tightestRemainingPercent: 61,
      tightestLabel: "Weekly limit",
      hasProviderReportedData: true,
      availabilityNote: null,
      quotas: [
        {
          providerId: "openai-codex",
          providerName: "Codex",
          accountId: null,
          plan: "ChatGPT Plus",
          toolId: "codex-cli",
          modelId: null,
          label: "5-hour limit",
          windowType: "five-hour",
          windowMinutes: 300,
          usedPercent: 18,
          remainingPercent: 82,
          resetsAt: iso(new Date(now.getTime() + 2 * 3600 * 1000)),
          collectedAt: iso(now),
          observedAt: iso(new Date(now.getTime() - 20 * 60 * 1000)),
          source: "provider-reported",
          availability: "available",
          freshness: "fresh",
          detail: "Reported by OpenAI to Codex (preview sample)",
          secondsToReset: 7200,
          resetCountdown: "2h 0m",
          observationAgeSecs: 1200,
          collectionAgeSecs: 5,
          mostRestrictive: false,
          sortRank: 0,
        },
        {
          providerId: "openai-codex",
          providerName: "Codex",
          accountId: null,
          plan: "ChatGPT Plus",
          toolId: "codex-cli",
          modelId: null,
          label: "Weekly limit",
          windowType: "weekly",
          windowMinutes: 10080,
          usedPercent: 39,
          remainingPercent: 61,
          resetsAt: iso(new Date(now.getTime() + 3 * 24 * 3600 * 1000)),
          collectedAt: iso(now),
          observedAt: iso(new Date(now.getTime() - 20 * 60 * 1000)),
          source: "provider-reported",
          availability: "available",
          freshness: "fresh",
          detail: "Reported by OpenAI to Codex (preview sample)",
          secondsToReset: 259200,
          resetCountdown: "3d 0h",
          observationAgeSecs: 1200,
          collectionAgeSecs: 5,
          mostRestrictive: true,
          sortRank: 3,
        },
      ],
    },
    {
      providerId: "opencode",
      providerName: "OpenCode",
      plan: null,
      accountLabel: "3 provider(s) used",
      tightestRemainingPercent: null,
      tightestLabel: null,
      hasProviderReportedData: false,
      availabilityNote: "OpenCode records token usage per provider and model but has no subscription quota of its own.",
      quotas: [
        {
          providerId: "opencode",
          providerName: "OpenCode",
          accountId: null,
          plan: null,
          toolId: "opencode",
          modelId: null,
          label: "Provider usage",
          windowType: "provider-specific",
          windowMinutes: null,
          usedPercent: null,
          remainingPercent: null,
          resetsAt: null,
          collectedAt: iso(now),
          observedAt: null,
          source: "unavailable",
          availability: "unavailable",
          freshness: "unknown",
          detail: "OpenCode has no subscription quota (preview sample)",
          secondsToReset: null,
          resetCountdown: null,
          observationAgeSecs: null,
          collectionAgeSecs: 5,
          mostRestrictive: false,
          sortRank: 6,
        },
      ],
    },
  ],
  mostRestrictiveProvider: "openai-codex",
  mostRestrictiveLabel: "Weekly limit",
  mostRestrictiveRemainingPercent: 61,
  anyStale: false,
  anyProviderReported: true,
};

const emptyTotals = {
  requests: 0,
  inputTokens: 0,
  outputTokens: 0,
  cacheReadTokens: 0,
  cacheWriteTokens: 0,
  reasoningTokens: 0,
  totalTokens: 0,
  reportedCostUsd: 0,
  estimatedCostUsd: 0,
  unpricedRequests: 0,
  firstTs: null,
  lastTs: null,
};

const sampleTotals = {
  requests: 42,
  inputTokens: 184000,
  outputTokens: 46000,
  cacheReadTokens: 2_400_000,
  cacheWriteTokens: 310_000,
  reasoningTokens: 0,
  totalTokens: 2_950_000,
  reportedCostUsd: 0,
  estimatedCostUsd: 4.21,
  unpricedRequests: 0,
  firstTs: daysAgo(7),
  lastTs: iso(now),
};

const dashboard: DashboardSummary = {
  generatedAt: iso(now),
  today: { ...sampleTotals, requests: 6, totalTokens: 240_000, estimatedCostUsd: 0.42 },
  last7Days: sampleTotals,
  last30Days: { ...sampleTotals, requests: 128, totalTokens: 9_100_000, estimatedCostUsd: 12.9 },
  allTime: { ...sampleTotals, requests: 256, totalTokens: 18_400_000, estimatedCostUsd: 26.4 },
  topModels7d: [
    {
      providerId: "anthropic",
      modelId: "claude-opus-4-5-20251101",
      displayName: "Claude Opus 4.5",
      requests: 18,
      inputTokens: 90_000,
      outputTokens: 22_000,
      cacheReadTokens: 1_400_000,
      cacheWriteTokens: 160_000,
      reasoningTokens: 0,
      totalTokens: 1_672_000,
      reportedCostUsd: 0,
      estimatedCostUsd: 2.4,
      unpricedRequests: 0,
      lastUsedAt: iso(now),
      tools: ["claude-code"],
    },
    {
      providerId: "openrouter",
      modelId: "deepseek/deepseek-v3",
      displayName: "DeepSeek V3",
      requests: 12,
      inputTokens: 60_000,
      outputTokens: 14_000,
      cacheReadTokens: 0,
      cacheWriteTokens: 0,
      reasoningTokens: 0,
      totalTokens: 74_000,
      reportedCostUsd: 0.03,
      estimatedCostUsd: 0.03,
      unpricedRequests: 0,
      lastUsedAt: iso(now),
      tools: ["opencode"],
    },
    {
      providerId: "openrouter",
      modelId: "qwen/qwen3-coder",
      displayName: "Qwen3 Coder",
      requests: 12,
      inputTokens: 34_000,
      outputTokens: 10_000,
      cacheReadTokens: 0,
      cacheWriteTokens: 0,
      reasoningTokens: 0,
      totalTokens: 44_000,
      reportedCostUsd: 0,
      estimatedCostUsd: 0.02,
      unpricedRequests: 0,
      lastUsedAt: iso(now),
      tools: ["opencode"],
    },
  ],
  providers7d: [
    {
      providerId: "anthropic",
      displayName: "Anthropic",
      requests: 18,
      totalTokens: 1_672_000,
      inputTokens: 90_000,
      outputTokens: 22_000,
      cacheReadTokens: 1_400_000,
      cacheWriteTokens: 160_000,
      estimatedCostUsd: 2.4,
      reportedCostUsd: 0,
      unpricedRequests: 0,
      modelCount: 1,
      lastUsedAt: iso(now),
    },
    {
      providerId: "openrouter",
      displayName: "OpenRouter",
      requests: 24,
      totalTokens: 118_000,
      inputTokens: 94_000,
      outputTokens: 24_000,
      cacheReadTokens: 0,
      cacheWriteTokens: 0,
      estimatedCostUsd: 0.05,
      reportedCostUsd: 0.03,
      unpricedRequests: 0,
      modelCount: 2,
      lastUsedAt: iso(now),
    },
  ],
  series14d: Array.from({ length: 14 }, (_, i) => {
    const d = new Date(now);
    d.setDate(d.getDate() - (13 - i));
    const base = 60_000 + Math.round(Math.abs(Math.sin(i / 2)) * 220_000);
    return {
      bucket: `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, "0")}-${String(d.getDate()).padStart(2, "0")}`,
      requests: 2 + (i % 5),
      inputTokens: Math.round(base * 0.3),
      outputTokens: Math.round(base * 0.15),
      cacheReadTokens: Math.round(base * 0.5),
      cacheWriteTokens: Math.round(base * 0.05),
      totalTokens: base,
      estimatedCostUsd: base / 500_000,
      reportedCostUsd: 0,
    };
  }),
  activeSessions24h: 3,
  trackedModels: 3,
  trackedProviders: 2,
  lastCollectionAt: iso(now),
  costDisclaimer:
    "Cost figures are API-equivalent estimates computed from list prices — they are not your subscription bill.",
};

const providers: ProviderInfo[] = [
  {
    providerId: "anthropic",
    displayName: "Claude Code",
    toolId: "claude-code",
    enabled: true,
    detected: true,
    state: "active",
    plan: "Claude Pro",
    accountLabel: "a***@example.com",
    sources: ["~/.claude/projects"],
    message: "Preview sample data",
    lastSuccessAt: iso(now),
    lastAttemptAt: iso(now),
    lastError: null,
    capabilities: {
      providerReportedQuota: true,
      localUsageRecords: true,
      sessionHistory: true,
      modelBreakdown: true,
      costEstimates: true,
      requiresCredentials: false,
      requiresNetwork: false,
    },
    description:
      "Reads Claude Code session transcripts for token and model usage. Quota requires the optional status-line bridge.",
    requiresCredentials: false,
    requiresSecret: false,
    hasSecret: false,
    config: {},
    docsUrl: null,
  },
  {
    providerId: "openai-codex",
    displayName: "OpenAI Codex",
    toolId: "codex-cli",
    enabled: true,
    detected: true,
    state: "active",
    plan: "ChatGPT Plus",
    accountLabel: null,
    sources: ["~/.codex/sessions"],
    message: "Preview sample data",
    lastSuccessAt: iso(now),
    lastAttemptAt: iso(now),
    lastError: null,
    capabilities: {
      providerReportedQuota: true,
      localUsageRecords: true,
      sessionHistory: true,
      modelBreakdown: true,
      costEstimates: true,
      requiresCredentials: false,
      requiresNetwork: false,
    },
    description: "Reads Codex CLI session logs, including the rate limits OpenAI returns.",
    requiresCredentials: false,
    requiresSecret: false,
    hasSecret: false,
    config: {},
    docsUrl: null,
  },
  {
    providerId: "opencode",
    displayName: "OpenCode",
    toolId: "opencode",
    enabled: true,
    detected: true,
    state: "active",
    plan: null,
    accountLabel: "3 provider(s) used",
    sources: ["~/.local/share/opencode/opencode.db"],
    message: "Preview sample data",
    lastSuccessAt: iso(now),
    lastAttemptAt: iso(now),
    lastError: null,
    capabilities: {
      providerReportedQuota: false,
      localUsageRecords: true,
      sessionHistory: true,
      modelBreakdown: true,
      costEstimates: true,
      requiresCredentials: false,
      requiresNetwork: false,
    },
    description: "Tracks every provider and model used through OpenCode independently.",
    requiresCredentials: false,
    requiresSecret: false,
    hasSecret: false,
    config: {},
    docsUrl: null,
  },
];

const monitorStatus: MonitorStatus = {
  running: true,
  collecting: false,
  lastRunAt: iso(now),
  lastRunDurationMs: 84,
  lastError: null,
  refreshIntervalSecs: 120,
  nextRunAt: iso(new Date(now.getTime() + 120_000)),
  providersActive: 3,
  providersTotal: 9,
  schemaVersion: 2,
  databasePath: "preview (in-memory)",
  collectingProviders: [],
};

let settings: AppSettings = {
  refreshIntervalSecs: 120,
  staleAfterSecs: 1800,
  startWithWindows: false,
  startMinimized: true,
  closeToTray: true,
  theme: "system",
  showCostEstimates: true,
  currency: "USD",
  overlay: {
    enabled: true,
    compact: false,
    alwaysOnTop: true,
    anchor: "bottom-right",
    monitor: "primary",
    opacity: 0.97,
    showResetTimes: true,
    showProgressBars: true,
    hiddenProviders: [],
    scale: 1,
  },
  notifications: {
    enabled: true,
    thresholds: [50, 75, 90, 95],
    notifyOnReset: true,
    notifyOnDisconnect: true,
    notifyOnCollectionFailure: true,
    notifyOnStaleData: false,
    cooldownMinutes: 30,
  },
  retention: { usageDays: 0, quotaDays: 365, historyDays: 90 },
  disabledProviders: [],
  keepHistoryOnDisconnect: true,
  logLevel: "info",
  claudeDirOverride: null,
  codexDirOverride: null,
  opencodeDirOverride: null,
};

const overlay: OverlayData = {
  overview: quotaOverview,
  compact: settings.overlay.compact,
  showResetTimes: settings.overlay.showResetTimes,
  showProgressBars: settings.overlay.showProgressBars,
  hiddenProviders: settings.overlay.hiddenProviders,
  status: monitorStatus,
  updatedAt: iso(now),
};

// Preview-only in-memory state so the pricing form, overlay toggles and
// autostart switch behave like the real backend while developing in a browser.
let previewPrices: PriceRow[] = [];
let previewAutostart = false;
let nextPriceId = 1;

const opencode: OpenCodeOverview = {
  generatedAt: iso(now),
  overall: { ...sampleTotals, requests: 24, totalTokens: 118_000, estimatedCostUsd: 0.05 },
  last7Days: { ...sampleTotals, requests: 24, totalTokens: 118_000, estimatedCostUsd: 0.05 },
  providers: [
    {
      providerId: "openrouter",
      displayName: "OpenRouter",
      requests: 24,
      totalTokens: 118_000,
      inputTokens: 94_000,
      outputTokens: 24_000,
      cacheReadTokens: 0,
      cacheWriteTokens: 0,
      estimatedCostUsd: 0.05,
      reportedCostUsd: 0.03,
      unpricedRequests: 0,
      modelCount: 2,
      lastUsedAt: iso(now),
    },
  ],
  models: dashboard.topModels7d.filter((m) => m.tools.includes("opencode")),
  sessions: [
    {
      sessionId: "ses_01HX",
      toolId: "opencode",
      toolName: "OpenCode",
      providerId: "openrouter",
      project: "proj-alpha",
      title: "Refactor the parser",
      startedAt: daysAgo(0),
      lastActivityAt: iso(now),
      models: ["deepseek/deepseek-v3", "qwen/qwen3-coder"],
      requests: 14,
      totalTokens: 74_000,
      estimatedCostUsd: 0.04,
      unpricedRequests: 0,
    },
  ],
  series: dashboard.series14d,
  providerQuotas: [],
  quotaNote:
    "OpenCode has no subscription quota of its own. Where the providers you used through OpenCode expose subscription quota, it is shown here at provider level.",
  modelChangeSessions: [
    {
      sessionId: "ses_01HX",
      project: "proj-alpha",
      models: ["deepseek/deepseek-v3", "qwen/qwen3-coder"],
      lastActivityAt: iso(now),
    },
  ],
};

export async function previewApi<T>(command: string, args?: Record<string, unknown>): Promise<T> {
  const empty = { ...emptyTotals };
  const daysArg = Number(args?.days);
  const rangeDays = Number.isFinite(daysArg) && daysArg > 0 ? daysArg : 30;
  const bucketTime = (bucket: string) => {
    const m = /^(\d{4})-(\d{2})-(\d{2})/.exec(bucket);
    return m ? new Date(Number(m[1]), Number(m[2]) - 1, Number(m[3])).getTime() : 0;
  };
  const withinRange = (isoText: string | null | undefined, days: number) => {
    if (!isoText) return false;
    const t = new Date(isoText).getTime();
    return Number.isFinite(t) && t >= now.getTime() - days * 86_400_000;
  };
  switch (command) {
    case "get_dashboard_summary":
      return dashboard as unknown as T;
    case "get_quota_overview":
      return quotaOverview as unknown as T;
    case "get_overlay_data":
      return overlay as unknown as T;
    case "get_providers":
      return providers as unknown as T;
    case "get_provider_detail":
      return {
        info: providers[0],
        usage: sampleTotals,
        models: dashboard.topModels7d,
        series: dashboard.series14d,
        quotas: quotaOverview.providers[0].quotas,
        sessions: opencode.sessions,
        localConsumption: [
          {
            providerId: "anthropic",
            label: "Last 5 hours",
            windowType: "five-hour",
            windowStart: iso(new Date(now.getTime() - 5 * 3600 * 1000)),
            windowEnd: iso(now),
            windowMinutes: 300,
            requests: 6,
            totalTokens: 240_000,
            estimatedCostUsd: 0.42,
            reportedCostUsd: 0,
            unpricedRequests: 0,
            source: "locally-estimated",
            note: "Measured from local usage records — this is consumption, not a subscription quota",
          },
        ],
        quotaHistory: [],
      } as unknown as T;
    case "get_models":
      return dashboard.topModels7d.map((m) => ({
        providerId: m.providerId,
        providerDisplayName: m.providerId === "anthropic" ? "Anthropic" : "OpenRouter",
        modelId: m.modelId,
        displayName: m.displayName,
        family: m.modelId.includes("claude") ? "claude" : "deepseek",
        firstSeenAt: daysAgo(7),
        lastSeenAt: m.lastUsedAt,
        requests: m.requests,
        totalTokens: m.totalTokens,
        inputTokens: m.inputTokens,
        outputTokens: m.outputTokens,
        cacheReadTokens: m.cacheReadTokens,
        cacheWriteTokens: m.cacheWriteTokens,
        estimatedCostUsd: m.estimatedCostUsd,
        reportedCostUsd: m.reportedCostUsd,
        unpricedRequests: 0,
        tools: m.tools,
        hasPrice: true,
      })) as unknown as T;
    case "get_analytics":
      return {
        totals: sampleTotals,
        previousTotals: empty,
        series: dashboard.series14d,
        byModel: dashboard.topModels7d,
        byProvider: dashboard.providers7d,
        modelSeries: [],
        range: { from: daysAgo(14), to: iso(now), days: 14 },
      } as unknown as T;
    case "get_sessions": {
      const toolId = typeof args?.toolId === "string" ? args.toolId : null;
      const rows = toolId ? opencode.sessions.filter((s) => s.toolId === toolId) : opencode.sessions;
      return rows as unknown as T;
    }
    case "get_session_detail":
      return {
        sessionId: "ses_01HX",
        session: opencode.sessions[0],
        totals: opencode.overall,
        models: opencode.models,
      } as unknown as T;
    case "get_opencode_overview": {
      // Range semantics: providers, models, sessions and the series follow the
      // selected range; overall remains all-time.
      const cutoff = now.getTime() - rangeDays * 86_400_000;
      const allTime = rangeDays >= 3650;
      return {
        ...opencode,
        providers: allTime ? opencode.providers : opencode.providers.filter((p) => withinRange(p.lastUsedAt, rangeDays)),
        models: allTime ? opencode.models : opencode.models.filter((m) => withinRange(m.lastUsedAt, rangeDays)),
        sessions: allTime ? opencode.sessions : opencode.sessions.filter((s) => withinRange(s.lastActivityAt, rangeDays)),
        series: allTime ? opencode.series : opencode.series.filter((p) => bucketTime(p.bucket) >= cutoff),
      } as unknown as T;
    }
    case "get_alert_configs":
      return [
        { id: "threshold-50", providerId: null, kind: "threshold", threshold: 50, enabled: true, cooldownMinutes: 30 },
        { id: "threshold-75", providerId: null, kind: "threshold", threshold: 75, enabled: true, cooldownMinutes: 30 },
        { id: "threshold-90", providerId: null, kind: "threshold", threshold: 90, enabled: true, cooldownMinutes: 30 },
        { id: "threshold-95", providerId: null, kind: "threshold", threshold: 95, enabled: true, cooldownMinutes: 30 },
        { id: "quota-reset", providerId: null, kind: "quota-reset", threshold: null, enabled: true, cooldownMinutes: 30 },
        { id: "provider-disconnected", providerId: null, kind: "provider-disconnected", threshold: null, enabled: true, cooldownMinutes: 30 },
        { id: "collection-failure", providerId: null, kind: "collection-failure", threshold: null, enabled: true, cooldownMinutes: 30 },
        { id: "stale-data", providerId: null, kind: "stale-data", threshold: null, enabled: false, cooldownMinutes: 30 },
      ] as unknown as T;
    case "get_notifications":
      return [] as unknown as T;
    case "get_sync_history":
      return [
        {
          id: 1,
          providerId: "anthropic",
          trigger: "manual",
          startedAt: iso(now),
          finishedAt: iso(now),
          ok: true,
          recordsAdded: 6,
          quotasAdded: 2,
          durationMs: 12,
          error: null,
        },
      ] as unknown as T;
    case "get_settings":
      return { ...settings } as unknown as T;
    case "save_settings": {
      const incoming = args?.settings as AppSettings | undefined;
      if (incoming) settings = { ...incoming };
      return { ...settings } as unknown as T;
    }
    case "set_overlay_visible": {
      settings = { ...settings, overlay: { ...settings.overlay, enabled: Boolean(args?.visible) } };
      overlay.compact = settings.overlay.compact;
      return undefined as unknown as T;
    }
    case "set_overlay_compact": {
      settings = { ...settings, overlay: { ...settings.overlay, compact: Boolean(args?.compact) } };
      overlay.compact = settings.overlay.compact;
      return undefined as unknown as T;
    }
    case "set_autostart": {
      previewAutostart = Boolean(args?.enabled);
      settings = { ...settings, startWithWindows: previewAutostart };
      return previewAutostart as unknown as T;
    }
    case "get_monitor_status":
      return monitorStatus as unknown as T;
    case "get_diagnostics":
      return {
        appVersion: "1.0.0 (preview)",
        schemaVersion: 2,
        databasePath: "preview (no database in browser mode)",
        databaseSizeBytes: 0,
        integrityCheck: "n/a",
        appDataDir: "n/a",
        appConfigDir: "n/a",
        logPath: null,
        secretStore: "none (browser preview)",
        secretStorePersistent: false,
        platform: navigator.platform,
        probes: [],
        tableCounts: [],
        cursorCount: 0,
      } as unknown as T;
    case "get_prices":
      return [...previewPrices] as unknown as T;
    case "save_price": {
      const incoming = args?.price as PriceRow | undefined;
      if (incoming) {
        if (incoming.id > 0) {
          previewPrices = previewPrices.map((p) => (p.id === incoming.id ? incoming : p));
        } else {
          previewPrices = [...previewPrices, { ...incoming, id: nextPriceId++ }];
        }
      }
      return undefined as unknown as T;
    }
    case "delete_price": {
      const id = Number(args?.id);
      // Only user entries can be removed; built-in prices are never deleted.
      previewPrices = previewPrices.filter((p) => !(p.id === id && p.source === "user"));
      return undefined as unknown as T;
    }
    case "get_autostart":
      return previewAutostart as unknown as T;
    case "collect_now":
    case "collect_provider_now":
      return {
        startedAt: iso(now),
        finishedAt: iso(now),
        durationMs: 1,
        trigger: "manual",
        providers: [],
        notifications: [],
        totalUsageAdded: 0,
        totalQuotasAdded: 0,
      } as unknown as T;
    case "get_claude_bridge_snippet":
      return '{ "statusLine": { "type": "command", "command": "cat > bridge/claude-statusline.json && echo AI Usage Monitor" } }' as unknown as T;
    default:
      return undefined as unknown as T;
  }
}
