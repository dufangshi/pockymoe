import type { ThreadActivityResponseDto } from '@pockymoe/shared';
import { formatNumber, translate } from '@pockymoe/thread-ui/i18n';
import { running, type DesktopIndex } from '../data/types';

export type PresetStatsRange = '1h' | '24h' | '7d' | '30d' | 'all';
export type StatsRange = PresetStatsRange | 'today' | 'custom';
export type CustomUnit = 'm' | 'h' | 'd';
export interface CustomWindow {
  value: number;
  unit: CustomUnit;
}
export interface StatsWindowSpec {
  range: StatsRange;
  custom?: CustomWindow | undefined;
}
export type TurnOrigin = 'owner' | 'guest' | 'agent' | 'automation' | 'unknown';
export type ModelFamily = 'gpt' | 'claude' | 'gemini' | 'deepseek' | 'grok' | 'other';
export type SeriesGranularity = '5m' | 'hour' | '6h' | 'day' | 'week' | 'month';
export type UnpricedReason = 'unknownModel' | 'noCatalog' | 'partialUsage';
export interface UsageValues {
  turns: number; tokens: number; costUsd: number | null; cacheSavingsUsd?: number | null; unpricedTokens?: number; usageTurns?: number; partialUsageTurns?: number; requests?: number | null; knownRequests?: number;
  inputTokens?: number; cachedTokens?: number; cacheWriteTokens?: number; outputTokens?: number; reasoningTokens?: number;
  unpricedReason?: UnpricedReason | string | null | undefined;
  unpricedReasons?: readonly (UnpricedReason | string)[] | undefined;
}
export interface HourBucket extends UsageValues { hour: number; failed: number }
export interface ThreadModelUsage { model: string; tokens: number; turns: number }
export interface ThreadSeriesPoint { key: string; tokens: number; costUsd: number | null; turns: number }
export interface ThreadUsageRow extends UsageValues {
  threadId: string;
  title: string;
  workspaceId: string | null;
  workspaceLabel: string | null;
  provider: string | null;
  agentId: string | null;
  parentThreadId: string | null;
  rootThreadId: string | null;
  lastActivityAt: string | null;
  models: ThreadModelUsage[];
  series?: ThreadSeriesPoint[];
  deleted?: boolean;
  isOthers?: boolean;
  othersCount?: number;
}
export interface ThreadAncestor {
  threadId: string;
  title: string;
  workspaceId: string | null;
  workspaceLabel: string | null;
  provider: string | null;
  agentId: string | null;
  parentThreadId: string | null;
  rootThreadId: string | null;
}
export interface AgentUsageRow extends UsageValues { agent: string; lastActivityAt?: string | null }
export interface FamilyUsageRow extends UsageValues { family: ModelFamily; lastActivityAt?: string | null }
export interface SeriesEntry {
  turns: number;
  tokens: number;
  inputTokens: number;
  cachedTokens: number;
  cacheWriteTokens: number;
  outputTokens: number;
  costUsd: number | null;
  unpricedTokens: number;
}
export interface SeriesBucket extends SeriesEntry {
  key: string;
  start?: string;
  end?: string;
  partial?: boolean;
  byModel: ({ model: string } & SeriesEntry)[];
  byFamily: ({ family: ModelFamily } & SeriesEntry)[];
}
export interface ModelEfficiencyRow {
  model: string;
  turns: number;
  completed: number;
  failed: number;
  interrupted: number;
  durationSamples: number;
  avgDurationMs: number | null;
  p50DurationMs: number | null;
  speedTurns: number;
  speedOutputTokens: number;
  speedOutputTimeMs: number;
  firstTokenMsSum: number;
  firstTokenRequests: number;
  llmRequests?: number;
  burstRequests?: number;
  subagentOutputTokens?: number;
  llmTimeMs?: number;
  prefillTokens?: number;
  prefillTimeMs?: number;
  decodeTokens?: number;
  decodeTimeMs?: number;
  excludedUntrustedTurns?: number;
  excludedToolOrEmptyTurns?: number;
  excludedSubagentTurns?: number;
  excludedNoSampleTurns?: number;
  method?: string | null;
}
export interface PreviousSummary {
  turns: number;
  completed: number;
  failed: number;
  interrupted: number;
  tokens: number;
  inputTokens: number;
  cachedTokens: number;
  cacheWriteTokens: number;
  outputTokens: number;
  reasoningTokens: number;
  costUsd: number | null;
  cacheSavingsUsd?: number | null;
  unpricedTokens: number;
  usageTurns: number;
  partialUsageTurns: number;
  durationSamples: number;
  avgDurationMs: number | null;
  p50DurationMs: number | null;
  speedTurns: number;
  speedOutputTokens: number;
  speedOutputTimeMs: number;
  byFamily: { family: ModelFamily; inputTokens: number; cachedTokens: number; tokens: number; costUsd: number | null }[];
  byModel: { model: string; inputTokens: number; cachedTokens: number; tokens: number; costUsd: number | null }[];
}
export interface StatsWindowMeta {
  kind: 'rolling' | 'calendar' | 'custom' | 'all';
  start: string | null;
  end: string;
  previousStart: string | null;
  previousEnd: string | null;
  timeZone: string;
}
export interface StatsSummary {
  range: StatsRange;
  generatedAt: string;
  origin?: TurnOrigin | 'all';
  window?: StatsWindowMeta;
  /** Set client-side when an older device rejected a rolling/custom window and fell back to `range`. */
  fallbackFromRange?: StatsRange;
  coverage?: { missingUsageTurns?: number; partialUsageTurns?: number; undatedTurns?: number; unknownOriginTurns?: number; excludedUndatedTurns?: number; excludedHistoryCopies?: number };
  totals: {
    turns: number; completed: number; failed: number; interrupted: number;
    avgDurationMs: number | null; p50DurationMs: number | null; durationSamples?: number | undefined;
    inputTokens: number; outputTokens: number; cachedTokens: number; costUsd: number | null; cacheSavingsUsd?: number | null; unpricedTokens?: number; tokens?: number; usageTurns?: number; partialUsageTurns?: number; cacheWriteTokens?: number; reasoningTokens?: number; knownRequests?: number; requests?: number | null;
    speedTurns?: number; speedOutputTokens?: number; speedOutputTimeMs?: number; firstTokenMsSum?: number; firstTokenRequests?: number;
  };
  daily: ({ date: string; failed: number } & UsageValues)[];
  hourly?: HourBucket[];
  byModel: ({ model: string; lastActivityAt?: string | null } & UsageValues)[];
  byFamily?: FamilyUsageRow[];
  byAgent?: AgentUsageRow[];
  byThread?: ThreadUsageRow[];
  threadAncestors?: ThreadAncestor[];
  byWorkspace: ({ workspaceId: string; label: string; lastActivityAt: string | null } & UsageValues)[];
  longestThreads: { threadId: string; title: string; workspaceId: string; durationMs: number }[];
  byOrigin?: ({ origin: TurnOrigin; lastActivityAt?: string | null } & UsageValues)[];
  seriesGranularity?: SeriesGranularity;
  series?: SeriesBucket[];
  efficiency?: ModelEfficiencyRow[];
  activity?: number[][];
  previous?: PreviousSummary | null;
  activeThreads: number;
  runningTurns: number;
}
export interface DeviceMetrics {
  summaries: Partial<Record<string, StatsSummary>>;
  originSummaries?: Partial<Record<TurnOrigin, Partial<Record<string, StatsSummary>>>>;
  partial?: boolean;
  unavailable?: boolean;
  allUnsupported?: boolean;
  version?: string | undefined;
  latestVersion?: string | undefined;
  latencyMs?: number | undefined;
  checkedAt?: string;
  activity?: ThreadActivityResponseDto;
}
export const compact = (value: number | null | undefined) => value == null ? '—' : formatNumber(value, { notation: 'compact', maximumFractionDigits: 1 });
export const exact = (value: number) => formatNumber(value);
export const money = (value: number | null | undefined) => value == null ? '—' : `$${formatNumber(value, { ...(Math.abs(value) >= 1000 ? { notation: 'compact' as const } : {}), minimumFractionDigits: 2, maximumFractionDigits: 2 })}`;
export const turns = (value: number) => translate('desktopDevices.turnCount', { count: value, value: exact(value) });
/** Cache hit rate = cachedInputTokens / inputTokens; null when input is zero or missing. */
export function cacheHitRate(cached: number | null | undefined, input: number | null | undefined): number | null {
  if (input == null || input <= 0 || cached == null || !Number.isFinite(cached) || !Number.isFinite(input)) return null;
  return Math.min(1, Math.max(0, cached / input));
}
export function formatPercent(ratio: number | null | undefined, digits = 1): string {
  if (ratio == null || !Number.isFinite(ratio)) return '—';
  return `${(ratio * 100).toFixed(digits)}%`;
}
export function formatDeltaPct(
  current: number | null | undefined,
  previous: number | null | undefined,
  options?: { minBase?: number; maxPct?: number },
): { arrow: '↑' | '↓' | '→'; text: string } | null {
  if (current == null || previous == null || !Number.isFinite(current) || !Number.isFinite(previous) || previous <= 0) return null;
  if (options?.minBase != null && previous < options.minBase) return null;
  const pct = ((current - previous) / previous) * 100;
  if (options?.maxPct != null && Math.abs(pct) > options.maxPct) return null;
  if (Math.abs(pct) < 0.5) return { arrow: '→', text: '0%' };
  const abs = Math.abs(pct);
  return { arrow: pct > 0 ? '↑' : '↓', text: `${abs >= 100 ? Math.round(abs) : abs.toFixed(1)}%` };
}
export function formatDeltaPoints(currentRatio: number | null | undefined, previousRatio: number | null | undefined): { arrow: '↑' | '↓' | '→'; text: string } | null {
  if (currentRatio == null || previousRatio == null || !Number.isFinite(currentRatio) || !Number.isFinite(previousRatio)) return null;
  const pp = (currentRatio - previousRatio) * 100;
  if (Math.abs(pp) < 0.05) return { arrow: '→', text: '0.0 pp' };
  return { arrow: pp > 0 ? '↑' : '↓', text: `${Math.abs(pp).toFixed(1)} pp` };
}
export function duration(value: number | null | undefined) {
  if (value == null) return '—';
  const seconds = Math.round(value / 1000);
  return seconds < 60 ? translate('desktopDevices.durationSeconds', { seconds }) : seconds < 3600 ? translate('desktopDevices.durationMinutes', { minutes: Math.floor(seconds / 60), seconds: seconds % 60 }) : translate('desktopDevices.durationHours', { hours: Math.floor(seconds / 3600), minutes: Math.floor(seconds % 3600 / 60) });
}
export function age(value: string | null | undefined, now = Date.now()) {
  if (!value || !Number.isFinite(Date.parse(value))) return translate('desktopDevices.unknownTime');
  const minutes = Math.max(0, Math.floor((now - Date.parse(value)) / 60_000));
  return minutes < 1 ? translate('desktopDevices.justNow') : minutes < 60 ? translate('desktopDevices.minutesAgo', { count: minutes }) : minutes < 1440 ? translate('desktopDevices.hoursAgo', { count: Math.floor(minutes / 60) }) : translate('desktopDevices.daysAgo', { count: Math.floor(minutes / 1440) });
}
const dateFormats = new Map<string, Intl.DateTimeFormat>();
export function dateKey(value: Date, timeZone: string) {
  let formatter = dateFormats.get(timeZone);
  if (!formatter) { formatter = new Intl.DateTimeFormat('en-US', { timeZone, year: 'numeric', month: '2-digit', day: '2-digit' }); dateFormats.set(timeZone, formatter); }
  const parts = formatter.formatToParts(value);
  const part = (type: string) => parts.find(p => p.type === type)!.value;
  return `${part('year')}-${part('month')}-${part('day')}`;
}
export function calendarDays(range: StatsRange, timeZone: string, now = new Date(), customMs?: number) {
  const today = dateKey(now, timeZone);
  const count = range === 'today' || range === '1h' || range === '24h'
    ? 1
    : range === '7d'
      ? 7
      : range === 'custom' && customMs != null
        ? Math.max(1, Math.min(365, Math.ceil(customMs / 86_400_000)))
        : 30;
  const end = new Date(`${today}T12:00:00Z`);
  return Array.from({ length: count }, (_, i) => {
    const day = new Date(end); day.setUTCDate(day.getUTCDate() - count + i + 1);
    return day.toISOString().slice(0, 10);
  });
}
export function deviceCounts(index: Pick<DesktopIndex, 'threads' | 'workspaces' | 'listedDeviceIds' | 'syncedDeviceIds'>, deviceId: string) {
  const threads = index.threads.filter(t => t.deviceId === deviceId);
  const open = threads.filter(t => !t.closedAt);
  const conversation = (thread: typeof threads[number]) => thread.rootThreadId || thread.parentThreadId || thread.id;
  // A partial list may be missing a root. Only count open roots once the full list arrives.
  const count = (index.listedDeviceIds ?? index.syncedDeviceIds)?.includes(deviceId)
    ? open.filter(t => !t.rootThreadId && !t.parentThreadId).length
    : new Set(threads.map(conversation)).size;
  return { running: new Set(open.filter(running).map(conversation)).size, attention: new Set(open.filter(t => t.requests.length > 0).map(conversation)).size,
    workspaces: index.workspaces.filter(w => w.deviceId === deviceId).length, threads: count };
}
/** The index only knows the latest turn per thread. Never present it as full history. */
export function partialSummary(index: DesktopIndex, deviceId: string, range: StatsRange, timeZone: string, now = new Date(), customMs?: number): StatsSummary {
  const rollingMs = range === '1h' ? 3_600_000 : range === '24h' ? 86_400_000 : range === '7d' ? 7 * 86_400_000 : range === '30d' ? 30 * 86_400_000 : range === 'custom' && customMs != null ? customMs : null;
  const rollingStartMs = rollingMs != null ? +now - rollingMs : null;
  const dates = range === 'all'
    ? [...new Set(index.threads.filter(t => t.deviceId === deviceId && t.lastTurnStartedAt && Number.isFinite(Date.parse(t.lastTurnStartedAt))).map(t => dateKey(new Date(t.lastTurnStartedAt!), timeZone)))].sort()
    : rollingStartMs != null
      ? (() => {
          const out: string[] = [];
          const first = dateKey(new Date(rollingStartMs), timeZone);
          const last = dateKey(now, timeZone);
          const cursor = new Date(`${first}T12:00:00Z`);
          const limit = new Date(`${last}T12:00:00Z`);
          while (cursor <= limit) {
            out.push(cursor.toISOString().slice(0, 10));
            cursor.setUTCDate(cursor.getUTCDate() + 1);
          }
          return out;
        })()
      : calendarDays(range, timeZone, now, customMs);
  const daily = dates.map(date => ({ date, turns: 0, failed: 0, tokens: 0, costUsd: null as number | null }));
  const threads = index.threads.filter(t => t.deviceId === deviceId);
  let completed = 0, failed = 0, interrupted = 0;
  const workspaces = new Map<string, StatsSummary['byWorkspace'][number]>();
  for (const thread of threads) {
    const start = thread.lastTurnStartedAt && new Date(thread.lastTurnStartedAt);
    if (!start || !Number.isFinite(+start) || +start > +now) continue;
    if (rollingStartMs != null && +start < rollingStartMs) continue;
    const day = daily.find(day => day.date === dateKey(start, timeZone));
    if (!day) continue;
    day.turns++;
    const ended = thread.lastTurnCompletedAt && Date.parse(thread.lastTurnCompletedAt) >= +start;
    if (ended && (thread.status === 'failed' || thread.status === 'system_error')) { failed++; day.failed++; }
    else if (ended && thread.status === 'interrupted') interrupted++;
    else if (ended && !running(thread) && thread.status !== 'recovering') completed++;
    const row = workspaces.get(thread.workspaceId) ?? { workspaceId: thread.workspaceId, label: index.workspaces.find(w => w.deviceId === deviceId && w.id === thread.workspaceId)?.label ?? translate('desktopDevices.workspace'), turns: 0, tokens: 0, costUsd: null, lastActivityAt: thread.lastTurnStartedAt! };
    row.turns++; row.lastActivityAt = (row.lastActivityAt ?? '') > thread.updatedAt ? row.lastActivityAt : thread.updatedAt;
    workspaces.set(row.workspaceId, row);
  }
  return { range, generatedAt: now.toISOString(), daily, totals: { turns: daily.reduce((n, d) => n + d.turns, 0), completed, failed, interrupted, avgDurationMs: null, p50DurationMs: null, inputTokens: 0, outputTokens: 0, cachedTokens: 0, costUsd: null }, byModel: [], byWorkspace: [...workspaces.values()].sort((a, b) => b.turns - a.turns), longestThreads: [], activeThreads: threads.filter(running).length, runningTurns: threads.filter(t => running(t) && t.activeTurnId).length };
}
const sumCost = (values: (number | null)[]) => values.some(v => v == null) ? null : values.reduce<number>((n, v) => n + v!, 0);
const pricePartial = (rows: UsageValues[]) => rows.some(row => row.costUsd == null || row.unpricedTokens || row.partialUsageTurns || row.usageTurns !== undefined && row.usageTurns < row.turns);
function bucketCost(rows: UsageValues[]) {
  const known = rows.filter(row => row.costUsd != null);
  const evidence = known.some(row => row.turns > 0 || row.tokens > 0 || row.costUsd! > 0);
  return known.length && (evidence || known.length === rows.length) ? known.reduce((sum, row) => sum + row.costUsd!, 0) : null;
}
export function aggregate(sources: { deviceId: string; summary: StatsSummary }[]) {
  const summaries = sources.map(s => s.summary);
  const sum = (key: 'turns' | 'completed' | 'failed' | 'interrupted' | 'inputTokens' | 'outputTokens' | 'cachedTokens') => summaries.reduce((n, s) => n + s.totals[key], 0);
  const terminal = sum('completed') + sum('failed') + sum('interrupted');
  const nonempty = summaries.filter(s => s.totals.turns > 0);
  const samples = summaries.reduce((n, s) => n + (s.totals.durationSamples ?? 0), 0);
  const mean = nonempty.length === 1 ? nonempty[0]!.totals.avgDurationMs : nonempty.every(s => s.totals.durationSamples !== undefined) && samples > 0 ? summaries.reduce((n, s) => n + (s.totals.avgDurationMs ?? 0) * (s.totals.durationSamples ?? 0), 0) / samples : null;
  const daily = [...new Set(summaries.flatMap(s => s.daily.map(d => d.date)))].sort().map(date => {
    const rows = summaries.flatMap(s => s.daily.filter(d => d.date === date));
    return { date, turns: rows.reduce((n, d) => n + d.turns, 0), tokens: rows.reduce((n, d) => n + d.tokens, 0), costUsd: bucketCost(rows), pricePartial: pricePartial(rows) };
  });
  const models = new Map<string, { model: string; turns: number; tokens: number }>();
  summaries.flatMap(s => s.byModel).forEach(row => { const old = models.get(row.model); models.set(row.model, { model: row.model, turns: (old?.turns ?? 0) + row.turns, tokens: (old?.tokens ?? 0) + row.tokens }); });
  return { turns: sum('turns'), successRate: terminal ? sum('completed') / terminal : null, avgDurationMs: mean,
    tokens: sum('inputTokens') + sum('outputTokens'), cachedTokens: sum('cachedTokens'), costUsd: sumCost(summaries.map(s => s.totals.costUsd)), daily,
    models: [...models.values()].sort((a, b) => b.turns - a.turns),
    workspaces: sources.flatMap(s => s.summary.byWorkspace.map(w => ({ ...w, deviceId: s.deviceId }))).sort((a, b) => b.turns - a.turns).slice(0, 5) };
}
export function supportsStats(health: { capabilities?: { statsSummary?: boolean } }) { return health.capabilities?.statsSummary === true; }
export function supportsHourly(summary: StatsSummary | undefined): summary is StatsSummary & { hourly: HourBucket[] } {
  const rows = summary?.hourly;
  return summary?.range === 'today' && Array.isArray(rows) && rows.length === 24 && Array.from(rows).every(row => row && Number.isInteger(row.hour) && row.hour >= 0 && row.hour < 24 && [row.turns, row.failed, row.tokens].every(value => Number.isFinite(value) && value >= 0) && (row.costUsd === null || Number.isFinite(row.costUsd) && row.costUsd >= 0)) && new Set(rows.map(row => row.hour)).size === 24;
}
export function aggregateHourly(sources: { summary: StatsSummary }[]) {
  return Array.from({ length: 24 }, (_, hour) => {
    const rows = sources.flatMap(source => supportsHourly(source.summary) ? [source.summary.hourly.find(row => row.hour === hour)!] : []);
    const known = rows.length > 0;
    return { hour, tokens: known ? rows.reduce((sum, row) => sum + row.tokens, 0) : null,
      costUsd: known ? bucketCost(rows) : null, pricePartial: known && pricePartial(rows) };
  });
}

/** Activity bins roll from `since`, rather than from local clock boundaries.
 *  Overlap weighting is an explicit estimate, never used as turn/token usage. */
export function runtimeHours(activity: ThreadActivityResponseDto | undefined, timeZone: string, now = new Date()): (number | null)[] {
  if (!activity || !Number.isFinite(Date.parse(activity.since)) || !Number.isInteger(activity.hours) || activity.hours < 1 || activity.hours > 168) return Array(24).fill(null);
  const since = Date.parse(activity.since), end = Math.min(+now, since + activity.hours * 3_600_000);
  if (end <= since || activity.threads.some(row => row.activeMs > 0 && (!row.hourlyMs || row.hourlyMs.length !== activity.hours || row.hourlyMs.some(ms => !Number.isFinite(ms) || ms < 0)))) return Array(24).fill(null);
  const today = dateKey(now, timeZone);
  const values: (number | null)[] = Array(24).fill(null);
  const clock = new Intl.DateTimeFormat('en-GB', { timeZone, hour: '2-digit', hourCycle: 'h23', minute: '2-digit', second: '2-digit' });
  for (let bin = 0; bin < activity.hours; bin++) {
    const from = since + bin * 3_600_000, to = Math.min(end, from + 3_600_000);
    if (to <= from) continue;
    const total = activity.threads.reduce((sum, row) => sum + Math.max(0, row.hourlyMs?.[bin] ?? 0), 0);
    for (let at = from; at < to;) {
      const parts = clock.formatToParts(new Date(at));
      const minutes = Number(parts.find(part => part.type === 'minute')!.value), seconds = Number(parts.find(part => part.type === 'second')!.value);
      const next = Math.min(to, at + (60 - minutes) * 60_000 - seconds * 1000 - new Date(at).getUTCMilliseconds());
      if (dateKey(new Date(at), timeZone) === today) {
        const hour = Number(parts.find(part => part.type === 'hour')!.value);
        values[hour] = (values[hour] ?? 0) + total * (next - at) / 3_600_000;
      }
      at = next;
    }
  }
  return values;
}
export function isUnsupported(error: unknown) { return typeof error === 'object' && error !== null && 'statusCode' in error && error.statusCode === 404; }
export function newerVersion(current: string | undefined, latest: string | undefined) {
  const parse = (value: string | undefined) => value?.replace(/^v/, '').match(/^(\d+)\.(\d+)\.(\d+)$/)?.slice(1).map(Number);
  const a = parse(current), b = parse(latest);
  if (!a || !b) return false;
  for (let i = 0; i < 3; i++) { if (a[i] !== b[i]) return b[i]! > a[i]!; }
  return false;
}

/** thread-activity exposes lifetime usage, even when its runtime window is short. */
export function lifetimeActivity(index: DesktopIndex, deviceId: string, activity: ThreadActivityResponseDto) {
  const known = new Map(index.threads.filter(t => t.deviceId === deviceId).map(t => [t.id, t]));
  const rows = activity.threads.filter(row => known.has(row.threadId));
  const workspaces = new Map<string, { id: string; label: string; turns: number }>();
  rows.forEach(row => {
    const thread = known.get(row.threadId)!;
    const old = workspaces.get(thread.workspaceId) ?? { id: thread.workspaceId, label: index.workspaces.find(w => w.deviceId === deviceId && w.id === thread.workspaceId)?.label ?? translate('desktopDevices.workspace'), turns: 0 };
    old.turns += row.turns; workspaces.set(old.id, old);
  });
  return { turns: rows.reduce((n, row) => n + row.turns, 0),
    tokens: rows.some(row => !row.tokenUsage) ? null : rows.reduce((n, row) => n + row.tokenUsage!.inputTokens + row.tokenUsage!.outputTokens, 0),
    costUsd: rows.some(row => row.pricePartial || !row.priceEstimate) ? null : rows.reduce((n, row) => n + row.priceEstimate!.totalUsd, 0),
    workspaces: [...workspaces.values()].sort((a, b) => b.turns - a.turns).slice(0, 5) };
}
/** Index the full account inventory, never a metric-sorted or filtered subset. */
export function categoryColor(id: string, ids: readonly string[]) {
  const position = Math.max(0, [...new Set(ids)].sort().indexOf(id));
  const base = `var(--usage-category-${position % 12 + 1})`;
  const cycle = Math.floor(position / 12);
  return cycle ? `color-mix(in oklch, ${base} ${100 / (cycle + 1)}%, var(--theme-fg))` : base;
}

/** Fixed model-family order; colour follows the family, never its rank. */
export const FAMILY_ORDER: readonly ModelFamily[] = ['gpt', 'claude', 'gemini', 'deepseek', 'grok', 'other'];

const FAMILY_COLORS: Record<ModelFamily, string> = {
  gpt: 'var(--usage-category-1)',
  claude: 'var(--usage-category-3)',
  gemini: 'var(--usage-category-6)',
  deepseek: 'var(--usage-category-7)',
  grok: 'var(--usage-category-5)',
  other: 'var(--usage-other)',
};

const ORIGIN_COLORS: Record<TurnOrigin, string> = {
  owner: 'var(--usage-category-1)',
  agent: 'var(--usage-category-3)',
  automation: 'var(--usage-category-5)',
  guest: 'var(--usage-category-4)',
  unknown: 'var(--usage-other)',
};

export const MAX_PALETTE_SLOTS = 12;

export function familyColor(family: ModelFamily): string {
  return FAMILY_COLORS[family] ?? 'var(--usage-other)';
}

export function originColor(origin: TurnOrigin): string {
  return ORIGIN_COLORS[origin] ?? 'var(--usage-other)';
}

export const OTHER_ENTITY_IDS = new Set([
  '__other__',
  '__others__',
  '__deleted__',
  'other',
  'unknown',
  '<synthetic>',
]);

function stableHashSlot(id: string): number {
  let hash = 2166136261;
  for (let i = 0; i < id.length; i++) {
    hash ^= id.charCodeAt(i);
    hash = Math.imul(hash, 16777619);
  }
  return (hash >>> 0) % MAX_PALETTE_SLOTS;
}

/**
 * Single unified colour function for models, devices, agents, workspaces and threads.
 * Slots follow the usage-ordered all-time inventory (not alphabetical), so an entity
 * keeps the exact same colour across the table, donut, map and every chart, even when
 * the window, metric or top-N membership changes. Only folded/sentinel IDs receive
 * `--usage-other`.
 */
export function entityColor(id: string, orderedInventory: readonly string[]): string {
  if (!id || OTHER_ENTITY_IDS.has(id)) return 'var(--usage-other)';
  const seen = new Set<string>();
  let position = 0;
  for (const item of orderedInventory) {
    if (!item || OTHER_ENTITY_IDS.has(item) || seen.has(item)) continue;
    if (item === id) {
      const base = `var(--usage-category-${(position % MAX_PALETTE_SLOTS) + 1})`;
      const cycle = Math.floor(position / MAX_PALETTE_SLOTS);
      return cycle ? `color-mix(in oklch, ${base} ${Math.round(100 / (cycle + 1))}%, var(--theme-fg))` : base;
    }
    seen.add(item);
    position++;
  }
  return `var(--usage-category-${stableHashSlot(id) + 1})`;
}

/**
 * Pick the top N non-sentinel entities in the current view by the active chart metric
 * (tie-broken alphabetically) so heavy entities always keep their own series and light
 * tail entities fold into `__other__`.
 */
export function selectTopSeriesIds(
  totals: ReadonlyMap<string, number>,
  maxNamed: number = MAX_PALETTE_SLOTS,
): Set<string> {
  const candidates: [string, number][] = [];
  for (const [id, total] of totals) {
    if (total <= 0 || !id || OTHER_ENTITY_IDS.has(id)) continue;
    candidates.push([id, total]);
  }
  candidates.sort((a, b) => b[1] - a[1] || a[0].localeCompare(b[0]));
  return new Set(candidates.slice(0, maxNamed).map(([id]) => id));
}

/** @deprecated Prefer `entityColor` with a usage-ordered inventory. */
export const fixedEntityColor = entityColor;
