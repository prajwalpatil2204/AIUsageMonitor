// TypeScript mirrors of the Rust types exposed by the Tauri commands.
// Keep these in sync with `crates/aim-core/src/types.rs` and the query modules.

export type QuotaSource =
  | "provider-reported"
  | "locally-estimated"
  | "api-equivalent-cost"
  | "unavailable";

export type Availability = "available" | "stale" | "unavailable" | "error" | "reset";

export type WindowType =
  | "five-hour"
  | "session"
  | "daily"
  | "weekly"
  | "monthly"
  | "model-specific"
  | "provider-specific"
  | "custom";

export type IntegrationState =
  | "active"
  | "idle"
  | "not-detected"
  | "blocked"
  | "error"
  | "disabled"
  | "needs-configuration";

export interface QuotaRecord {
  providerId: string;
  providerName: string;
  accountId: string | null;
  plan: string | null;
  toolId: string | null;
  modelId: string | null;
  label: string;
  windowType: WindowType;
  windowMinutes: number | null;
  usedPercent: number | null;
  remainingPercent: number | null;
  resetsAt: string | null;
  collectedAt: string;
  observedAt: string | null;
  source: QuotaSource;
  availability: Availability;
  freshness: "fresh" | "stale" | "unknown";
  detail: string | null;
}

export interface EvaluatedQuota extends QuotaRecord {
  secondsToReset: number | null;
  resetCountdown: string | null;
  observationAgeSecs: number | null;
  collectionAgeSecs: number | null;
  mostRestrictive: boolean;
  sortRank: number;
}

export interface ProviderQuotaBlock {
  providerId: string;
  providerName: string;
  plan: string | null;
  accountLabel: string | null;
  quotas: EvaluatedQuota[];
  tightestRemainingPercent: number | null;
  tightestLabel: string | null;
  hasProviderReportedData: boolean;
  availabilityNote: string | null;
}

export interface QuotaOverview {
  generatedAt: string;
  providers: ProviderQuotaBlock[];
  mostRestrictiveProvider: string | null;
  mostRestrictiveLabel: string | null;
  mostRestrictiveRemainingPercent: number | null;
  anyStale: boolean;
  anyProviderReported: boolean;
}

export interface UsageTotals {
  requests: number;
  inputTokens: number;
  outputTokens: number;
  cacheReadTokens: number;
  cacheWriteTokens: number;
  reasoningTokens: number;
  totalTokens: number;
  reportedCostUsd: number;
  estimatedCostUsd: number;
  unpricedRequests: number;
  firstTs: string | null;
  lastTs: string | null;
}

export interface ModelUsageRow {
  providerId: string;
  modelId: string;
  displayName: string;
  requests: number;
  inputTokens: number;
  outputTokens: number;
  cacheReadTokens: number;
  cacheWriteTokens: number;
  reasoningTokens: number;
  totalTokens: number;
  reportedCostUsd: number;
  estimatedCostUsd: number;
  unpricedRequests: number;
  lastUsedAt: string | null;
  tools: string[];
}

export interface ProviderUsageRow {
  providerId: string;
  displayName: string;
  requests: number;
  totalTokens: number;
  inputTokens: number;
  outputTokens: number;
  cacheReadTokens: number;
  cacheWriteTokens: number;
  estimatedCostUsd: number;
  reportedCostUsd: number;
  unpricedRequests: number;
  modelCount: number;
  lastUsedAt: string | null;
}

export interface TimeSeriesPoint {
  bucket: string;
  requests: number;
  inputTokens: number;
  outputTokens: number;
  cacheReadTokens: number;
  cacheWriteTokens: number;
  totalTokens: number;
  estimatedCostUsd: number;
  reportedCostUsd: number;
}

export interface ModelSeries {
  key: string;
  label: string;
  providerId: string;
  points: TimeSeriesPoint[];
  totalTokens: number;
  estimatedCostUsd: number;
}

export interface SessionRow {
  sessionId: string;
  toolId: string;
  toolName: string;
  providerId: string;
  project: string | null;
  title: string | null;
  startedAt: string | null;
  lastActivityAt: string | null;
  models: string[];
  requests: number;
  totalTokens: number;
  estimatedCostUsd: number;
  unpricedRequests: number;
}

export interface SessionDetail {
  sessionId: string;
  session: SessionRow | null;
  totals: UsageTotals;
  models: ModelUsageRow[];
}

export interface DashboardSummary {
  generatedAt: string;
  today: UsageTotals;
  last7Days: UsageTotals;
  last30Days: UsageTotals;
  allTime: UsageTotals;
  topModels7d: ModelUsageRow[];
  providers7d: ProviderUsageRow[];
  series14d: TimeSeriesPoint[];
  activeSessions24h: number;
  trackedModels: number;
  trackedProviders: number;
  lastCollectionAt: string | null;
  costDisclaimer: string;
}

export interface SessionModelHistory {
  sessionId: string;
  project: string | null;
  models: string[];
  lastActivityAt: string | null;
}

export interface OpenCodeOverview {
  generatedAt: string;
  overall: UsageTotals;
  last7Days: UsageTotals;
  providers: ProviderUsageRow[];
  models: ModelUsageRow[];
  sessions: SessionRow[];
  series: TimeSeriesPoint[];
  /** Requests in the range made through Claude Code; also listed under Claude Code. */
  sharedWithClaudeCode: number;
  providerQuotas: ProviderQuotaBlock[];
  quotaNote: string;
  modelChangeSessions: SessionModelHistory[];
}

export interface ProviderCapabilities {
  providerReportedQuota: boolean;
  localUsageRecords: boolean;
  sessionHistory: boolean;
  modelBreakdown: boolean;
  costEstimates: boolean;
  requiresCredentials: boolean;
  requiresNetwork: boolean;
}

export interface ProviderInfo {
  providerId: string;
  displayName: string;
  toolId: string;
  enabled: boolean;
  detected: boolean;
  state: IntegrationState;
  plan: string | null;
  accountLabel: string | null;
  sources: string[];
  message: string | null;
  lastSuccessAt: string | null;
  lastAttemptAt: string | null;
  lastError: string | null;
  capabilities: ProviderCapabilities;
  description: string;
  requiresCredentials: boolean;
  requiresSecret: boolean;
  hasSecret: boolean;
  config: Record<string, string>;
  docsUrl: string | null;
}

export interface ProviderDetail {
  info: ProviderInfo;
  usage: UsageTotals;
  models: ModelUsageRow[];
  series: TimeSeriesPoint[];
  quotas: EvaluatedQuota[];
  sessions: SessionRow[];
  localConsumption: LocalConsumption[];
  quotaHistory: QuotaRecord[];
}

export interface LocalConsumption {
  providerId: string;
  label: string;
  windowType: WindowType;
  windowStart: string;
  windowEnd: string;
  windowMinutes: number;
  requests: number;
  totalTokens: number;
  estimatedCostUsd: number;
  reportedCostUsd: number;
  unpricedRequests?: number;
  source: QuotaSource;
  note: string;
}

export interface ModelDirectoryEntry {
  providerId: string;
  providerDisplayName: string;
  modelId: string;
  displayName: string;
  family: string;
  firstSeenAt: string | null;
  lastSeenAt: string | null;
  requests: number;
  totalTokens: number;
  inputTokens: number;
  outputTokens: number;
  cacheReadTokens: number;
  cacheWriteTokens: number;
  estimatedCostUsd: number;
  reportedCostUsd: number;
  unpricedRequests: number;
  tools: string[];
  hasPrice: boolean;
}

export interface SyncHistoryRow {
  id: number;
  providerId: string;
  trigger: string;
  startedAt: string;
  finishedAt: string | null;
  ok: boolean;
  recordsAdded: number;
  quotasAdded: number;
  durationMs: number | null;
  error: string | null;
}

export interface NotificationRow {
  id: number;
  dedupeKey: string;
  providerId: string | null;
  kind: string;
  threshold: number | null;
  title: string;
  body: string;
  createdAt: string;
  delivered: boolean;
  readAt: string | null;
}

export interface AlertConfigRow {
  id: string;
  providerId: string | null;
  kind: string;
  threshold: number | null;
  enabled: boolean;
  cooldownMinutes: number;
}

export interface AppSettings {
  refreshIntervalSecs: number;
  staleAfterSecs: number;
  startWithWindows: boolean;
  startMinimized: boolean;
  closeToTray: boolean;
  theme: "light" | "dark" | "system";
  showCostEstimates: boolean;
  currency: string;
  overlay: {
    enabled: boolean;
    compact: boolean;
    alwaysOnTop: boolean;
    anchor: "bottom-right" | "bottom-left" | "bottom-center";
    monitor: "primary" | "follow-cursor";
    opacity: number;
    showResetTimes: boolean;
    showProgressBars: boolean;
    hiddenProviders: string[];
    scale: number;
  };
  notifications: {
    enabled: boolean;
    thresholds: number[];
    notifyOnReset: boolean;
    notifyOnDisconnect: boolean;
    notifyOnCollectionFailure: boolean;
    notifyOnStaleData: boolean;
    cooldownMinutes: number;
  };
  retention: {
    usageDays: number;
    quotaDays: number;
    historyDays: number;
  };
  disabledProviders: string[];
  keepHistoryOnDisconnect: boolean;
  logLevel: string;
  claudeDirOverride: string | null;
  codexDirOverride: string | null;
  opencodeDirOverride: string | null;
}

export interface MonitorStatus {
  running: boolean;
  collecting: boolean;
  lastRunAt: string | null;
  lastRunDurationMs: number | null;
  lastError: string | null;
  refreshIntervalSecs: number;
  nextRunAt: string | null;
  providersActive: number;
  providersTotal: number;
  schemaVersion: number;
  databasePath: string | null;
  collectingProviders: string[];
}

export interface CollectSummary {
  startedAt: string;
  finishedAt: string;
  durationMs: number;
  trigger: string;
  providers: Array<{
    providerId: string;
    displayName: string;
    state: IntegrationState;
    detected: boolean;
    usageAdded: number;
    quotasAdded: number;
    sessionsAdded: number;
    modelsAdded: number;
    message: string | null;
    error: string | null;
    durationMs: number;
  }>;
  notifications: Array<{
    dedupeKey: string;
    providerId: string | null;
    kind: string;
    threshold: number | null;
    title: string;
    body: string;
  }>;
  totalUsageAdded: number;
  totalQuotasAdded: number;
}

export interface OverlayData {
  overview: QuotaOverview;
  compact: boolean;
  showResetTimes: boolean;
  showProgressBars: boolean;
  hiddenProviders: string[];
  status: MonitorStatus;
  updatedAt: string;
}

export interface Diagnostics {
  appVersion: string;
  schemaVersion: number;
  databasePath: string;
  databaseSizeBytes: number;
  integrityCheck: string;
  appDataDir: string;
  appConfigDir: string;
  logPath: string | null;
  secretStore: string;
  secretStorePersistent: boolean;
  platform: string;
  probes: Array<{ label: string; path: string; exists: boolean; isDir: boolean }>;
  tableCounts: Array<{ table: string; count: number }>;
  cursorCount: number;
}

export interface PriceRow {
  id: number;
  providerId: string;
  modelPattern: string;
  effectiveFrom: string;
  inputPerMtok: number;
  outputPerMtok: number;
  cacheWritePerMtok: number;
  cacheReadPerMtok: number;
  source: string;
  note: string | null;
}

export interface AnalyticsResponse {
  totals: UsageTotals;
  previousTotals: UsageTotals;
  series: TimeSeriesPoint[];
  byModel: ModelUsageRow[];
  byProvider: ProviderUsageRow[];
  modelSeries: ModelSeries[];
  range: { from: string; to: string; days: number };
}

export interface UsageFilter {
  from?: string | null;
  to?: string | null;
  providerId?: string | null;
  toolId?: string | null;
  modelId?: string | null;
  sessionId?: string | null;
}
