import { translate } from '@pockymoe/thread-ui/i18n';
import { displayThreadTitle, themeAgentName } from '@pockymoe/thread-ui';
import type { ThreadActivityResponseDto } from '@pockymoe/shared';
import { entityKey, type DesktopIndex } from '../data/types';
import {
  money,
  newerVersion,
  type ModelEfficiencyRow,
  type ModelFamily,
  type PreviousSummary,
  type SeriesBucket,
  type SeriesEntry,
  type SeriesGranularity,
  type StatsRange,
  type StatsSummary,
  type ThreadAncestor,
  type ThreadModelUsage,
  type ThreadSeriesPoint,
  type ThreadUsageRow,
  type TurnOrigin,
  type UsageValues,
} from './model';
import { bucketLocalDate, isIsoBucketSeries } from './windowing';

type ActivityRow = ThreadActivityResponseDto['threads'][number] & { byOrigin?: Partial<Record<TurnOrigin, number>>; usageCoverage?: { missingUsageTurns?: number; partialUsageTurns?: number; unpricedTokens?: number } };
export type UsageMetric = 'tokens' | 'cost';
export type BreakdownDimension = 'model' | 'thread' | 'workspace' | 'device' | 'agent' | 'family' | 'origin';
export interface UsageRow extends UsageValues {
  id: string;
  label: string;
  partial: boolean;
  unknown?: boolean;
  tokenUnknown?: boolean;
  hasPrice?: boolean;
  lastActivityAt?: string | null;
  deviceId?: string;
  deviceName?: string;
}
export interface DeviceUsage extends UsageRow { workspaces: UsageRow[]; models: UsageRow[]; modelHistory: boolean }
export interface UsageSource {
  deviceId: string;
  name: string;
  summary?: StatsSummary | undefined;
  activity?: ThreadActivityResponseDto | undefined;
  version?: string | undefined;
  latestVersion?: string | undefined;
  connected?: boolean | undefined;
}
export const metricValue = (row: UsageValues, metric: UsageMetric) => metric === 'tokens' ? row.tokens : row.costUsd ?? 0;
/** Historical adapters sometimes persisted a serialized provider/model tuple. */
export function normalizeModelName(raw: string): string {
  try {
    const value: unknown = JSON.parse(raw);
    if (Array.isArray(value) && value.length && typeof value.at(-1) === 'string') return value.at(-1) as string;
  } catch { /* Ordinary model IDs are already display names. */ }
  return raw;
}
export function modelLabel(id: string) {
  return id === '<synthetic>' ? translate('desktopDevices.systemGenerated') : id === 'unknown' ? translate('desktopDevices.unknownModel') : id;
}
/** Compact chip label for dense thread rows; callers put the full ID in `title`. */
export function shortModelLabel(id: string): string {
  const full = modelLabel(id);
  if (id === '<synthetic>' || id === 'unknown') return full;
  let short = (full.split('/').at(-1) ?? full).trim();
  short = short.replace(/^claude-/i, '');
  short = short.replace(/-(?:20\d{2}-\d{2}-\d{2}|20\d{6})$/, '');
  return short || full;
}
/** Mirror of Rust `usage::model_family` for client-side grouping and display. */
export function modelFamily(raw: string): ModelFamily {
  const unwrapped = normalizeModelName(raw);
  const base = (unwrapped.split('/').at(-1) ?? unwrapped).trim().toLowerCase();
  if (!base || base === '<synthetic>' || base === 'unknown') return 'other';
  const startsWord = (prefix: string, allowDigit = false) => {
    if (!base.startsWith(prefix)) return false;
    const next = base[prefix.length];
    if (next === undefined) return true;
    if ('- ._[ :'.includes(next)) return true;
    return allowDigit && next >= '0' && next <= '9';
  };
  if (
    startsWord('gpt', true)
    || startsWord('codex')
    || startsWord('chatgpt')
    || (base.startsWith('o') && base.length >= 2 && base[1]! >= '0' && base[1]! <= '9' && (base.length === 2 || '- ._ :'.includes(base[2]!)))
  ) {
    return 'gpt';
  }
  if (startsWord('claude') || startsWord('opus') || startsWord('sonnet') || startsWord('haiku') || startsWord('fable') || startsWord('mythos')) {
    return 'claude';
  }
  if (startsWord('gemini')) return 'gemini';
  if (startsWord('deepseek') || base === 'd4-flash' || base === 'd4-pro' || startsWord('ds')) return 'deepseek';
  if (startsWord('grok')) return 'grok';
  return 'other';
}
export function familyLabel(family: ModelFamily): string {
  switch (family) {
    case 'gpt': return translate('desktopDevices.familyGpt');
    case 'claude': return translate('desktopDevices.familyClaude');
    case 'gemini': return translate('desktopDevices.familyGemini');
    case 'deepseek': return translate('desktopDevices.familyDeepseek');
    case 'grok': return translate('desktopDevices.familyGrok');
    default: return translate('desktopDevices.familyOther');
  }
}
export function originLabel(origin: TurnOrigin): string {
  return translate(`desktopDevices.${origin}Origin` as const);
}
export interface CompositionSegments {
  uncachedInput: number;
  cacheRead: number;
  cacheWrite: number;
  output: number;
  reasoning: number;
  total: number;
}
export function compositionSegments(row: Pick<UsageValues, 'inputTokens' | 'cachedTokens' | 'cacheWriteTokens' | 'outputTokens' | 'reasoningTokens'>): CompositionSegments {
  const input = Math.max(0, row.inputTokens ?? 0);
  const cacheRead = Math.min(input, Math.max(0, row.cachedTokens ?? 0));
  const cacheWrite = Math.min(Math.max(0, input - cacheRead), Math.max(0, row.cacheWriteTokens ?? 0));
  const uncachedInput = Math.max(0, input - cacheRead - cacheWrite);
  const outputRaw = Math.max(0, row.outputTokens ?? 0);
  const reasoning = Math.min(outputRaw, Math.max(0, row.reasoningTokens ?? 0));
  const output = Math.max(0, outputRaw - reasoning);
  return { uncachedInput, cacheRead, cacheWrite, output, reasoning, total: uncachedInput + cacheRead + cacheWrite + output + reasoning };
}
export const costLabel = (row: Pick<UsageValues, 'costUsd' | 'unpricedTokens'> & { partial?: boolean }) => row.costUsd == null ? '—' : `${row.unpricedTokens || row.partial ? '≥ ' : ''}${money(row.costUsd)}`;
const empty = (id: string, label = id): UsageRow => ({ id, label, turns: 0, tokens: 0, costUsd: null, unpricedTokens: 0, partial: false });
const incompleteUsage = (row: UsageValues) => Boolean(row.partialUsageTurns || row.usageTurns !== undefined && row.usageTurns < row.turns);
const fields = ['inputTokens', 'cachedTokens', 'cacheWriteTokens', 'outputTokens', 'reasoningTokens'] as const;
const maxTimestamp = (a: string | null | undefined, b: string | null | undefined) => !a ? b ?? null : !b ? a : a >= b ? a : b;
function add(target: UsageRow, row: UsageValues & { hasPrice?: boolean; lastActivityAt?: string | null }, partial = false, tokenUnknown = false) {
  target.hasPrice ||= row.hasPrice ?? (row.costUsd != null && (row.turns > 0 || row.tokens > 0));
  target.tokenUnknown ||= tokenUnknown;
  target.turns += row.turns; target.tokens += row.tokens;
  if (row.costUsd != null) target.costUsd = (target.costUsd ?? 0) + row.costUsd;
  if (target.costUsd === 0 && target.turns > 0 && !target.hasPrice) target.costUsd = null;
  if (row.cacheSavingsUsd != null) target.cacheSavingsUsd = (target.cacheSavingsUsd ?? 0) + row.cacheSavingsUsd;
  target.unpricedTokens = (target.unpricedTokens ?? 0) + (row.unpricedTokens ?? (row.costUsd == null ? row.tokens : 0));
  target.partial ||= partial || row.costUsd == null && row.tokens > 0;
  for (const field of fields) if (row[field] !== undefined) target[field] = (target[field] ?? 0) + row[field]!;
  if (row.lastActivityAt) target.lastActivityAt = maxTimestamp(target.lastActivityAt, row.lastActivityAt);
}
export function accountUsage(sources: UsageSource[], index: DesktopIndex, range: StatsRange, metric: UsageMetric, origin: TurnOrigin | '' = '') {
  const models = new Map<string, UsageRow>();
  const threads = new Map(index.threads.map(thread => [thread.key, thread]));
  const workspaceLabels = new Map(index.workspaces.map(workspace => [workspace.key, workspace.label]));
  const devices: DeviceUsage[] = [];
  let partial = false;
  const origins = { owner: 0, guest: 0, agent: 0, automation: 0, unknown: 0 };
  for (const source of sources) {
    const device: DeviceUsage = { ...empty(source.deviceId, source.name), workspaces: [], models: [], modelHistory: false };
    if (source.summary && (!origin || source.summary.origin === origin)) {
      const summary = source.summary;
      const totals = { ...summary.totals, tokens: summary.totals.tokens ?? summary.totals.inputTokens + summary.totals.outputTokens };
      const pricedModels = summary.byModel.filter(row => row.costUsd != null);
      const recoveredCost = totals.costUsd == null && pricedModels.length > 0;
      if (recoveredCost) totals.costUsd = pricedModels.reduce((sum, row) => sum + row.costUsd!, 0);
      totals.unpricedTokens ??= summary.byModel.reduce((sum, row) => sum + (row.unpricedTokens ?? (row.costUsd == null ? row.tokens : 0)), 0);
      const incomplete = recoveredCost || Boolean(summary.coverage?.missingUsageTurns || summary.coverage?.partialUsageTurns || summary.totals.partialUsageTurns || summary.coverage?.excludedUndatedTurns);
      add(device, totals, incomplete, Boolean(summary.coverage?.missingUsageTurns || summary.coverage?.partialUsageTurns || summary.totals.partialUsageTurns)); partial ||= incomplete;
      device.modelHistory = true;
      const deviceModels = new Map<string, UsageRow>();
      for (const row of summary.byModel) {
        const id = normalizeModelName(row.model);
        for (const group of [models, deviceModels]) {
          const target = group.get(id) ?? empty(id, modelLabel(id));
          add(target, row, incompleteUsage(row), incompleteUsage(row)); group.set(id, target);
        }
      }
      device.models = [...deviceModels.values()].sort((a, b) => metricValue(b, metric) - metricValue(a, metric) || a.label.localeCompare(b.label));
      device.workspaces = summary.byWorkspace.map(row => {
        const target = empty(row.workspaceId, row.label);
        target.deviceId = source.deviceId;
        target.deviceName = source.name;
        add(target, row, incompleteUsage(row), incompleteUsage(row));
        device.lastActivityAt = maxTimestamp(device.lastActivityAt, row.lastActivityAt);
        return target;
      });
      for (const row of summary.byOrigin ?? []) if (row.origin in origins) origins[row.origin] += row.turns;
    } else if (!source.summary && source.activity && range === 'all' && !origin) {
      // Activity tokens are lifetime and lack per-model history. Never attribute
      // historical usage to the thread's current model, or to a finite date range.
      device.partial = true; partial = true;
      const workspaces = new Map<string, UsageRow>();
      for (const row of source.activity.threads as ActivityRow[]) {
        const thread = threads.get(entityKey(source.deviceId, row.threadId));
        const usage: UsageValues = { turns: row.turns, tokens: row.tokenUsage ? row.tokenUsage.totalTokens ?? row.tokenUsage.inputTokens + row.tokenUsage.outputTokens : 0, costUsd: row.priceEstimate?.totalUsd ?? null, ...(row.usageCoverage?.unpricedTokens !== undefined ? { unpricedTokens: row.usageCoverage.unpricedTokens } : {}), ...(row.tokenUsage ? { inputTokens: row.tokenUsage.inputTokens, outputTokens: row.tokenUsage.outputTokens, cachedTokens: row.tokenUsage.cachedInputTokens, reasoningTokens: row.tokenUsage.reasoningOutputTokens, ...(row.tokenUsage.cacheWriteInputTokens !== undefined ? { cacheWriteTokens: row.tokenUsage.cacheWriteInputTokens } : {}) } : {}) };
        const target = workspaces.get(thread?.workspaceId ?? '') ?? empty(thread?.workspaceId ?? '', (thread ? workspaceLabels.get(entityKey(source.deviceId, thread.workspaceId)) : undefined) ?? '—');
        target.deviceId = source.deviceId; target.deviceName = source.name;
        const tokenUnknown = Boolean(!row.tokenUsage || row.usageCoverage?.missingUsageTurns || row.usageCoverage?.partialUsageTurns);
        const pricePartial = Boolean(row.pricePartial) || tokenUnknown;
        const model = models.get('unknown') ?? empty('unknown', translate('desktopDevices.unknownModel'));
        add(model, usage, pricePartial, tokenUnknown); models.set('unknown', model);
        add(target, usage, pricePartial, tokenUnknown); add(device, usage, pricePartial, tokenUnknown); workspaces.set(target.id, target);
        let counted = 0;
        for (const key of Object.keys(origins) as TurnOrigin[]) { const count = row.byOrigin?.[key] ?? 0; origins[key] += count; counted += count; }
        origins.unknown += Math.max(0, row.turns - counted);
      }
      device.workspaces = [...workspaces.values()];
    } else { device.partial = true; device.unknown = true; partial = true; }
    device.workspaces.sort((a, b) => metricValue(b, metric) - metricValue(a, metric) || a.label.localeCompare(b.label));
    devices.push(device);
  }
  const ordered = [...models.values()].sort((a, b) => metricValue(b, metric) - metricValue(a, metric) || a.label.localeCompare(b.label));
  devices.sort((a, b) => metricValue(b, metric) - metricValue(a, metric) || a.label.localeCompare(b.label));
  const total = empty('total'); devices.forEach(row => add(total, row, row.partial, Boolean(row.tokenUnknown))); total.unknown = devices.every(row => row.unknown);
  return { models: ordered, devices, total, partial, origins };
}

export interface ThreadTreeNode {
  key: string;
  deviceId: string;
  deviceName: string;
  threadId: string;
  title: string;
  workspaceId: string | null;
  workspaceLabel: string | null;
  provider: string | null;
  agentId: string | null;
  parentThreadId: string | null;
  rootThreadId: string | null;
  deleted?: boolean;
  isOthers?: boolean;
  othersCount?: number;
  self: UsageRow;
  total: UsageRow;
  descendantCount: number;
  models: ThreadModelUsage[];
  selfModels: ThreadModelUsage[];
  series: ThreadSeriesPoint[];
  selfSeries: ThreadSeriesPoint[];
  lastActivityAt: string | null;
  children: ThreadTreeNode[];
}

function mergeModelsList(lists: readonly (readonly ThreadModelUsage[])[]): ThreadModelUsage[] {
  const byModel = new Map<string, ThreadModelUsage>();
  for (const list of lists) {
    for (const item of list) {
      const id = normalizeModelName(item.model);
      const existing = byModel.get(id);
      if (existing) {
        existing.tokens += item.tokens;
        existing.turns += item.turns;
      } else {
        byModel.set(id, { model: id, tokens: item.tokens, turns: item.turns });
      }
    }
  }
  return [...byModel.values()].sort((a, b) => b.tokens - a.tokens || a.model.localeCompare(b.model));
}

function mergeSeriesPoints(lists: readonly (readonly ThreadSeriesPoint[])[]): ThreadSeriesPoint[] {
  const byKey = new Map<string, ThreadSeriesPoint>();
  for (const list of lists) {
    for (const pt of list) {
      const existing = byKey.get(pt.key);
      if (existing) {
        existing.tokens += pt.tokens;
        existing.turns += pt.turns;
        if (pt.costUsd != null) existing.costUsd = (existing.costUsd ?? 0) + pt.costUsd;
      } else {
        byKey.set(pt.key, { ...pt });
      }
    }
  }
  return [...byKey.values()].sort((a, b) => a.key.localeCompare(b.key));
}

function makeThreadRow(source: UsageSource, row: ThreadUsageRow): UsageRow {
  const label = row.deleted
    ? translate('desktopDevices.deletedThreads')
    : row.isOthers
      ? translate('desktopDevices.otherThreads', { count: row.othersCount ?? 0 })
      : displayThreadTitle(row.title);
  const out = empty(row.threadId, label);
  out.deviceId = source.deviceId;
  out.deviceName = source.name;
  add(out, row, incompleteUsage(row), incompleteUsage(row));
  return out;
}

export function buildThreadTree(sources: UsageSource[], index: DesktopIndex, metric: UsageMetric, origin: TurnOrigin | '' = '') {
  const roots: ThreadTreeNode[] = [];
  const unsupported: string[] = [];
  let supportedCount = 0;
  for (const source of sources) {
    const summary = source.summary && (!origin || source.summary.origin === origin) ? source.summary : undefined;
    if (!summary) continue;
    if (!Array.isArray(summary.byThread)) {
      unsupported.push(source.name);
      continue;
    }
    supportedCount++;
    const indexThreads = new Map(index.threads.filter(t => t.deviceId === source.deviceId).map(t => [t.id, t]));
    const indexWs = new Map(index.workspaces.filter(w => w.deviceId === source.deviceId).map(w => [w.id, w.label]));
    const ancestorMap = new Map<string, ThreadAncestor>();
    for (const anc of summary.threadAncestors ?? []) ancestorMap.set(anc.threadId, anc);

    interface MutableNode {
      row: ThreadUsageRow;
      self: UsageRow;
      selfModels: ThreadModelUsage[];
      selfSeries: ThreadSeriesPoint[];
      children: MutableNode[];
    }

    const regular = new Map<string, MutableNode>();
    const specials: ThreadUsageRow[] = [];
    for (const row of summary.byThread) {
      if (row.deleted || row.isOthers) {
        specials.push(row);
        continue;
      }
      regular.set(row.threadId, {
        row,
        self: makeThreadRow(source, row),
        selfModels: mergeModelsList([row.models]),
        selfSeries: mergeSeriesPoints([row.series ?? []]),
        children: [],
      });
    }

    // Create zero-self parent placeholders for referenced ancestors so delegates stay rolled up under their real root.
    const ensureAncestor = (id: string | null | undefined, guard = new Set<string>()) => {
      if (!id || regular.has(id) || guard.has(id)) return;
      guard.add(id);
      const anc = ancestorMap.get(id);
      const idx = indexThreads.get(id);
      if (!anc && !idx) return;
      const parentThreadId = anc?.parentThreadId ?? idx?.parentThreadId ?? null;
      const rootThreadId = anc?.rootThreadId ?? idx?.rootThreadId ?? null;
      const workspaceId = anc?.workspaceId ?? idx?.workspaceId ?? null;
      const workspaceLabel = anc?.workspaceLabel ?? (workspaceId ? indexWs.get(workspaceId) ?? workspaceId : null);
      const placeholder: ThreadUsageRow = {
        threadId: id,
        title: anc?.title ?? idx?.title ?? '',
        workspaceId,
        workspaceLabel,
        provider: anc?.provider ?? idx?.provider ?? null,
        agentId: anc?.agentId ?? idx?.agentId ?? null,
        parentThreadId,
        rootThreadId,
        lastActivityAt: null,
        turns: 0,
        tokens: 0,
        costUsd: 0,
        unpricedTokens: 0,
        models: [],
        series: [],
      };
      regular.set(id, {
        row: placeholder,
        self: makeThreadRow(source, placeholder),
        selfModels: [],
        selfSeries: [],
        children: [],
      });
      ensureAncestor(parentThreadId, guard);
      ensureAncestor(rootThreadId, guard);
    };

    for (const node of [...regular.values()]) {
      ensureAncestor(node.row.parentThreadId);
      ensureAncestor(node.row.rootThreadId);
    }

    const topLevel: MutableNode[] = [];
    for (const node of regular.values()) {
      const parentId = node.row.parentThreadId && regular.has(node.row.parentThreadId) && node.row.parentThreadId !== node.row.threadId
        ? node.row.parentThreadId
        : node.row.rootThreadId && regular.has(node.row.rootThreadId) && node.row.rootThreadId !== node.row.threadId
          ? node.row.rootThreadId
          : null;
      // Guard against cycles in malformed data.
      let cyclic = false;
      if (parentId) {
        let cursor: string | null = parentId;
        const seen = new Set<string>([node.row.threadId]);
        while (cursor) {
          if (seen.has(cursor)) { cyclic = true; break; }
          seen.add(cursor);
          cursor = regular.get(cursor)?.row.parentThreadId ?? null;
        }
      }
      if (parentId && !cyclic) regular.get(parentId)!.children.push(node);
      else topLevel.push(node);
    }

    const finalize = (node: MutableNode): ThreadTreeNode => {
      const children = node.children.map(finalize).sort((a, b) => metricValue(b.total, metric) - metricValue(a.total, metric) || a.title.localeCompare(b.title));
      const total = empty(node.self.id, node.self.label);
      total.deviceId = source.deviceId;
      total.deviceName = source.name;
      if (node.self.turns > 0) add(total, node.self, node.self.partial, Boolean(node.self.tokenUnknown));
      for (const child of children) add(total, child.total, child.total.partial, Boolean(child.total.tokenUnknown));
      const descendantCount = children.reduce((sum, child) => sum + child.descendantCount + (child.self.turns > 0 ? 1 : 0), 0);
      const models = mergeModelsList([node.selfModels, ...children.map(c => c.models)]);
      const series = mergeSeriesPoints([node.selfSeries, ...children.map(c => c.series)]);
      let lastActivityAt = node.row.lastActivityAt;
      for (const child of children) lastActivityAt = maxTimestamp(lastActivityAt, child.lastActivityAt);
      total.lastActivityAt = lastActivityAt;
      return {
        key: `${source.deviceId}:${node.row.threadId}`,
        deviceId: source.deviceId,
        deviceName: source.name,
        threadId: node.row.threadId,
        title: displayThreadTitle(node.row.title),
        workspaceId: node.row.workspaceId,
        workspaceLabel: node.row.workspaceLabel,
        provider: node.row.provider,
        agentId: node.row.agentId,
        parentThreadId: node.row.parentThreadId,
        rootThreadId: node.row.rootThreadId,
        self: node.self,
        total,
        descendantCount,
        models,
        selfModels: node.selfModels,
        series,
        selfSeries: node.selfSeries,
        lastActivityAt,
        children,
      };
    };

    for (const root of topLevel) roots.push(finalize(root));
    for (const spec of specials) {
      const self = makeThreadRow(source, spec);
      const models = mergeModelsList([spec.models]);
      const series = mergeSeriesPoints([spec.series ?? []]);
      roots.push({
        key: `${source.deviceId}:${spec.threadId}`,
        deviceId: source.deviceId,
        deviceName: source.name,
        threadId: spec.threadId,
        title: self.label,
        workspaceId: null,
        workspaceLabel: null,
        provider: null,
        agentId: null,
        parentThreadId: null,
        rootThreadId: null,
        ...(spec.deleted ? { deleted: true } : {}),
        ...(spec.isOthers ? { isOthers: true, othersCount: spec.othersCount ?? 0 } : {}),
        self,
        total: self,
        descendantCount: 0,
        models,
        selfModels: models,
        series,
        selfSeries: series,
        lastActivityAt: spec.lastActivityAt,
        children: [],
      });
    }
  }
  roots.sort((a, b) => {
    if (Boolean(a.isOthers) !== Boolean(b.isOthers)) return a.isOthers ? 1 : -1;
    if (Boolean(a.deleted) !== Boolean(b.deleted)) return a.deleted ? 1 : -1;
    return metricValue(b.total, metric) - metricValue(a.total, metric) || a.title.localeCompare(b.title);
  });
  return { roots, unsupported, supportedCount };
}

export function mergeAccountBreakdowns(sources: UsageSource[], index: DesktopIndex, range: StatsRange, metric: UsageMetric, origin: TurnOrigin | '' = '') {
  const base = accountUsage(sources, index, range, metric, origin);
  const workspaces: UsageRow[] = [];
  const agentsMap = new Map<string, UsageRow>();
  const familiesMap = new Map<ModelFamily, UsageRow>();
  const originsMap = new Map<TurnOrigin, UsageRow>();
  const agentsUnsupported: string[] = [];
  const familiesUnsupported: string[] = [];
  let agentsSupported = 0;
  let familiesSupported = 0;

  for (const device of base.devices) {
    if (device.unknown) continue;
    for (const ws of device.workspaces) {
      workspaces.push({ ...ws, id: `${device.id}:${ws.id}` });
    }
  }
  workspaces.sort((a, b) => metricValue(b, metric) - metricValue(a, metric) || a.label.localeCompare(b.label));

  for (const source of sources) {
    const summary = source.summary && (!origin || source.summary.origin === origin) ? source.summary : undefined;
    if (!summary) continue;
    if (Array.isArray(summary.byAgent)) {
      agentsSupported++;
      for (const row of summary.byAgent) {
        const key = row.agent || 'unknown';
        const target = agentsMap.get(key) ?? empty(key, key === 'unknown' ? translate('desktopDevices.unknownModel') : themeAgentName(key));
        add(target, row, incompleteUsage(row), incompleteUsage(row));
        agentsMap.set(key, target);
      }
    } else {
      agentsUnsupported.push(source.name);
    }
    if (Array.isArray(summary.byFamily)) {
      familiesSupported++;
      for (const row of summary.byFamily) {
        const fam = row.family;
        const target = familiesMap.get(fam) ?? empty(fam, familyLabel(fam));
        add(target, row, incompleteUsage(row), incompleteUsage(row));
        familiesMap.set(fam, target);
      }
    } else {
      familiesUnsupported.push(source.name);
    }
    for (const row of summary.byOrigin ?? []) {
      if (row.turns <= 0 && row.tokens <= 0) continue;
      const target = originsMap.get(row.origin) ?? empty(row.origin, originLabel(row.origin));
      add(target, row, incompleteUsage(row), incompleteUsage(row));
      originsMap.set(row.origin, target);
    }
  }

  const threads = buildThreadTree(sources, index, metric, origin);
  const sortRows = (map: Map<string, UsageRow>) => [...map.values()].sort((a, b) => metricValue(b, metric) - metricValue(a, metric) || a.label.localeCompare(b.label));

  return {
    ...base,
    workspaces,
    agents: sortRows(agentsMap),
    agentsUnsupported,
    agentsSupported,
    families: sortRows(familiesMap as Map<string, UsageRow>),
    familiesUnsupported,
    familiesSupported,
    originRows: sortRows(originsMap as Map<string, UsageRow>),
    threads: threads.roots,
    threadsUnsupported: threads.unsupported,
    threadsSupported: threads.supportedCount,
  };
}

export interface MergedKpis {
  turns: number;
  completed: number;
  failed: number;
  interrupted: number;
  successRate: number | null;
  tokens: number;
  inputTokens: number;
  cachedTokens: number;
  cacheWriteTokens: number;
  outputTokens: number;
  reasoningTokens: number;
  costUsd: number | null;
  cacheSavingsUsd: number | null;
  unpricedTokens: number;
  partial: boolean;
  durationSamples: number;
  avgDurationMs: number | null;
  p50DurationMs: number | null;
  speedTurns: number;
  speedOutputTokens: number;
  speedOutputTimeMs: number;
  combinedSpeedTokPerSec: number | null;
  previous: {
    hasData: boolean;
    turns: number;
    completed: number;
    failed: number;
    interrupted: number;
    tokens: number;
    inputTokens: number;
    cachedTokens: number;
    costUsd: number | null;
    durationSamples: number;
    avgDurationMs: number | null;
    speedTurns: number;
    speedOutputTokens: number;
    speedOutputTimeMs: number;
    combinedSpeedTokPerSec: number | null;
    byFamily: Map<ModelFamily, { inputTokens: number; cachedTokens: number; tokens: number; costUsd: number | null }>;
    byModel: Map<string, { inputTokens: number; cachedTokens: number; tokens: number; costUsd: number | null }>;
  };
}

export function mergeAccountKpis(sources: UsageSource[], origin: TurnOrigin | '' = ''): MergedKpis {
  const summaries = sources
    .map(s => (s.summary && (!origin || s.summary.origin === origin) ? s.summary : undefined))
    .filter((s): s is StatsSummary => Boolean(s));
  let turns = 0, completed = 0, failed = 0, interrupted = 0;
  let tokens = 0, inputTokens = 0, cachedTokens = 0, cacheWriteTokens = 0, outputTokens = 0, reasoningTokens = 0;
  let costUsd: number | null = null, hasPrice = false, cacheSavingsUsd: number | null = null, unpricedTokens = 0, partial = false;
  let durationSamples = 0, durationSum = 0;
  let speedTurns = 0, speedOutputTokens = 0, speedOutputTimeMs = 0;
  const nonemptyDurationSummaries: StatsSummary[] = [];

  let prevHasData = false;
  let prevTurns = 0, prevCompleted = 0, prevFailed = 0, prevInterrupted = 0;
  let prevTokens = 0, prevInput = 0, prevCached = 0;
  let prevCost: number | null = null, prevHasPrice = false;
  let prevDurSamples = 0, prevDurSum = 0;
  let prevSpeedTurns = 0, prevSpeedOut = 0, prevSpeedMs = 0;
  const prevByFamily = new Map<ModelFamily, { inputTokens: number; cachedTokens: number; tokens: number; costUsd: number | null }>();
  const prevByModel = new Map<string, { inputTokens: number; cachedTokens: number; tokens: number; costUsd: number | null }>();

  for (const s of summaries) {
    const t = s.totals;
    turns += t.turns;
    completed += t.completed;
    failed += t.failed;
    interrupted += t.interrupted;
    const tok = t.tokens ?? (t.inputTokens + t.outputTokens);
    tokens += tok;
    inputTokens += t.inputTokens;
    cachedTokens += t.cachedTokens;
    cacheWriteTokens += t.cacheWriteTokens ?? 0;
    outputTokens += t.outputTokens;
    reasoningTokens += t.reasoningTokens ?? 0;
    if (t.costUsd != null) {
      costUsd = (costUsd ?? 0) + t.costUsd;
      if (t.turns > 0 || tok > 0) hasPrice = true;
    }
    if (t.cacheSavingsUsd != null) cacheSavingsUsd = (cacheSavingsUsd ?? 0) + t.cacheSavingsUsd;
    unpricedTokens += t.unpricedTokens ?? (t.costUsd == null ? tok : 0);
    partial ||= Boolean(t.unpricedTokens || t.partialUsageTurns || s.coverage?.missingUsageTurns || s.coverage?.partialUsageTurns || (t.costUsd == null && tok > 0));
    if (t.avgDurationMs != null && (t.durationSamples ?? 0) > 0) {
      durationSamples += t.durationSamples!;
      durationSum += t.avgDurationMs * t.durationSamples!;
      nonemptyDurationSummaries.push(s);
    } else if (t.avgDurationMs != null && t.turns > 0 && t.durationSamples === undefined) {
      nonemptyDurationSummaries.push(s);
    }
    speedTurns += t.speedTurns ?? 0;
    speedOutputTokens += t.speedOutputTokens ?? 0;
    speedOutputTimeMs += t.speedOutputTimeMs ?? 0;

    if (s.previous) {
      const p: PreviousSummary = s.previous;
      prevHasData = true;
      prevTurns += p.turns;
      prevCompleted += p.completed;
      prevFailed += p.failed;
      prevInterrupted += p.interrupted;
      prevTokens += p.tokens;
      prevInput += p.inputTokens;
      prevCached += p.cachedTokens;
      if (p.costUsd != null) {
        prevCost = (prevCost ?? 0) + p.costUsd;
        if (p.turns > 0 || p.tokens > 0) prevHasPrice = true;
      }
      if (p.avgDurationMs != null && p.durationSamples > 0) {
        prevDurSamples += p.durationSamples;
        prevDurSum += p.avgDurationMs * p.durationSamples;
      }
      prevSpeedTurns += p.speedTurns;
      prevSpeedOut += p.speedOutputTokens;
      prevSpeedMs += p.speedOutputTimeMs;
      for (const f of p.byFamily ?? []) {
        const cur = prevByFamily.get(f.family) ?? { inputTokens: 0, cachedTokens: 0, tokens: 0, costUsd: null };
        cur.inputTokens += f.inputTokens;
        cur.cachedTokens += f.cachedTokens;
        cur.tokens += f.tokens;
        if (f.costUsd != null) cur.costUsd = (cur.costUsd ?? 0) + f.costUsd;
        prevByFamily.set(f.family, cur);
      }
      for (const m of p.byModel ?? []) {
        const id = normalizeModelName(m.model);
        const cur = prevByModel.get(id) ?? { inputTokens: 0, cachedTokens: 0, tokens: 0, costUsd: null };
        cur.inputTokens += m.inputTokens;
        cur.cachedTokens += m.cachedTokens;
        cur.tokens += m.tokens;
        if (m.costUsd != null) cur.costUsd = (cur.costUsd ?? 0) + m.costUsd;
        prevByModel.set(id, cur);
      }
    }
  }
  if (costUsd === 0 && turns > 0 && !hasPrice) costUsd = null;
  if (prevCost === 0 && prevTurns > 0 && !prevHasPrice) prevCost = null;
  const terminal = completed + failed + interrupted;
  const avgDurationMs = durationSamples > 0
    ? durationSum / durationSamples
    : nonemptyDurationSummaries.length === 1
      ? nonemptyDurationSummaries[0]!.totals.avgDurationMs
      : null;
  // Exact median when one device contributes; weighted median approximation is avoided across devices.
  const p50DurationMs = nonemptyDurationSummaries.length === 1 ? nonemptyDurationSummaries[0]!.totals.p50DurationMs : null;

  return {
    turns,
    completed,
    failed,
    interrupted,
    successRate: terminal > 0 ? completed / terminal : null,
    tokens,
    inputTokens,
    cachedTokens,
    cacheWriteTokens,
    outputTokens,
    reasoningTokens,
    costUsd,
    cacheSavingsUsd,
    unpricedTokens,
    partial,
    durationSamples,
    avgDurationMs,
    p50DurationMs,
    speedTurns,
    speedOutputTokens,
    speedOutputTimeMs,
    combinedSpeedTokPerSec: speedTurns > 0 && speedOutputTimeMs > 0 ? (speedOutputTokens * 1000) / speedOutputTimeMs : null,
    previous: {
      hasData: prevHasData,
      turns: prevTurns,
      completed: prevCompleted,
      failed: prevFailed,
      interrupted: prevInterrupted,
      tokens: prevTokens,
      inputTokens: prevInput,
      cachedTokens: prevCached,
      costUsd: prevCost,
      durationSamples: prevDurSamples,
      avgDurationMs: prevDurSamples > 0 ? prevDurSum / prevDurSamples : null,
      speedTurns: prevSpeedTurns,
      speedOutputTokens: prevSpeedOut,
      speedOutputTimeMs: prevSpeedMs,
      combinedSpeedTokPerSec: prevSpeedTurns > 0 && prevSpeedMs > 0 ? (prevSpeedOut * 1000) / prevSpeedMs : null,
      byFamily: prevByFamily,
      byModel: prevByModel,
    },
  };
}

function weekMondayIso(dateStr: string): string {
  const d = new Date(`${dateStr}T12:00:00Z`);
  const day = (d.getUTCDay() + 6) % 7; // Mon = 0 .. Sun = 6
  d.setUTCDate(d.getUTCDate() - day);
  return d.toISOString().slice(0, 10);
}

export function coarsenBucketKey(key: string, from: SeriesGranularity, to: SeriesGranularity, timeZone = 'UTC'): string {
  if (from === to) return key;
  if (to === 'day' || to === 'week' || to === 'month') {
    const localDay = bucketLocalDate(key, timeZone);
    if (to === 'month') return localDay.slice(0, 7);
    if (to === 'week') return weekMondayIso(localDay);
    return localDay;
  }
  if (to === 'hour' && from === '5m' && key.includes('T') && Number.isFinite(Date.parse(key))) {
    const dt = new Date(key);
    dt.setUTCMinutes(0, 0, 0);
    return dt.toISOString().replace(/\.\d{3}Z$/, 'Z');
  }
  return key;
}

const GRAN_RANK: Record<SeriesGranularity, number> = {
  '5m': 0,
  hour: 1,
  '6h': 2,
  day: 3,
  week: 4,
  month: 5,
};

function emptySeriesEntry(): SeriesEntry {
  return { turns: 0, tokens: 0, inputTokens: 0, cachedTokens: 0, cacheWriteTokens: 0, outputTokens: 0, costUsd: null, unpricedTokens: 0 };
}

function mergeSeriesEntry(target: SeriesEntry, src: SeriesEntry) {
  target.turns += src.turns;
  target.tokens += src.tokens;
  target.inputTokens += src.inputTokens;
  target.cachedTokens += src.cachedTokens;
  target.cacheWriteTokens += src.cacheWriteTokens;
  target.outputTokens += src.outputTokens;
  if (src.costUsd != null) target.costUsd = (target.costUsd ?? 0) + src.costUsd;
  target.unpricedTokens += src.unpricedTokens;
}

export interface MergedSeriesBucket extends SeriesEntry {
  key: string;
  start?: string;
  end?: string;
  partial?: boolean;
  byModel: Map<string, SeriesEntry>;
  byFamily: Map<ModelFamily, SeriesEntry>;
  byDevice: Map<string, SeriesEntry>;
}

const localHourFormatterCache = new Map<string, Intl.DateTimeFormat>();
function localDateHour(iso: string, timeZone: string): { date: string; hour: string } {
  let fmt = localHourFormatterCache.get(timeZone);
  if (!fmt) {
    fmt = new Intl.DateTimeFormat('en-GB', { timeZone, year: 'numeric', month: '2-digit', day: '2-digit', hour: '2-digit', hourCycle: 'h23' });
    localHourFormatterCache.set(timeZone, fmt);
  }
  const parts = fmt.formatToParts(new Date(iso));
  const get = (type: string) => parts.find(p => p.type === type)?.value ?? '';
  const hour = get('hour') === '24' ? '00' : get('hour');
  return { date: `${get('year')}-${get('month')}-${get('day')}`, hour };
}

export function mergeAccountSeries(sources: UsageSource[], range: StatsRange, origin: TurnOrigin | '' = '', timeZone = 'UTC') {
  const unsupported: string[] = [];
  const valid: { source: UsageSource; summary: StatsSummary; gran: SeriesGranularity; isIso: boolean }[] = [];
  for (const source of sources) {
    const summary = source.summary && (!origin || source.summary.origin === origin) ? source.summary : undefined;
    if (!summary) continue;
    if (!Array.isArray(summary.series)) {
      unsupported.push(source.name);
      continue;
    }
    const gran: SeriesGranularity = summary.seriesGranularity ?? (range === 'today' || range === '24h' ? 'hour' : range === '1h' ? '5m' : range === '7d' ? '6h' : 'day');
    valid.push({ source, summary, gran, isIso: isIsoBucketSeries(summary.series) });
  }

  // If updated devices provide rolling 5m buckets (`1h`) while an older device fell back to hourly `today`,
  // omit the coarser fallback device from the 5m trend chart instead of coarsening the whole 1h chart to hours.
  const hasRolling5m = valid.some(v => v.gran === '5m' && !v.summary.fallbackFromRange);
  const filtered = hasRolling5m
    ? valid.filter(v => {
        if (v.summary.fallbackFromRange && v.gran !== '5m') {
          unsupported.push(v.source.name);
          return false;
        }
        return true;
      })
    : valid;

  let granularity: SeriesGranularity = filtered[0]?.gran ?? (range === 'today' || range === '24h' ? 'hour' : range === '1h' ? '5m' : range === '7d' ? '6h' : 'day');
  for (const item of filtered) {
    if (GRAN_RANK[item.gran] > GRAN_RANK[granularity]) granularity = item.gran;
  }

  const anyIsoHour = granularity === 'hour' && filtered.some(item => item.gran === 'hour' && item.isIso);
  const bucketsMap = new Map<string, MergedSeriesBucket>();
  const ensureBucket = (key: string, meta?: { start?: string; end?: string; partial?: boolean }) => {
    let b = bucketsMap.get(key);
    if (!b) {
      b = {
        key,
        ...(meta?.start ? { start: meta.start } : {}),
        ...(meta?.end ? { end: meta.end } : {}),
        ...(meta?.partial ? { partial: true } : {}),
        ...emptySeriesEntry(),
        byModel: new Map(),
        byFamily: new Map(),
        byDevice: new Map(),
      };
      bucketsMap.set(key, b);
    } else if (meta) {
      if (meta.start && !b.start) b.start = meta.start;
      if (meta.end && (!b.end || meta.end > b.end)) b.end = meta.end;
      if (meta.partial) b.partial = true;
    }
    return b;
  };

  if (granularity === 'hour' && !anyIsoHour) {
    for (let h = 0; h < 24; h++) ensureBucket(String(h).padStart(2, '0'));
  }

  // First pass: insert ISO-keyed / non-legacy-fallback devices so legacy `"00".."23"` fallback
  // devices can map onto today's matching rolling hourly bucket when mixed in a 24h fleet.
  const ordered = [...filtered].sort((a, b) => Number(b.isIso) - Number(a.isIso));
  const todayHourToIsoKey = new Map<string, string>();
  const recordIsoHour = (bucket: SeriesBucket) => {
    const iso = bucket.start ?? (bucket.key.includes('T') ? bucket.key : undefined);
    if (!iso || !Number.isFinite(Date.parse(iso))) return;
    const { date, hour } = localDateHour(iso, timeZone);
    todayHourToIsoKey.set(`${date}:${hour}`, bucket.key);
  };

  for (const { source, summary, gran, isIso } of ordered) {
    const legacyDay = summary.daily[0]?.date;
    for (const rawBucket of summary.series as SeriesBucket[]) {
      let key: string;
      let meta: { start?: string; end?: string; partial?: boolean } | undefined;
      if (anyIsoHour && !isIso && gran === 'hour' && legacyDay) {
        const mapped = todayHourToIsoKey.get(`${legacyDay}:${rawBucket.key.padStart(2, '0')}`);
        if (!mapped) continue;
        key = mapped;
      } else {
        key = coarsenBucketKey(rawBucket.key, gran, granularity, timeZone);
        if (gran === granularity) {
          meta = {
            ...(rawBucket.start ? { start: rawBucket.start } : {}),
            ...(rawBucket.end ? { end: rawBucket.end } : {}),
            ...(rawBucket.partial ? { partial: true } : {}),
          };
          if (anyIsoHour && isIso) recordIsoHour(rawBucket);
        } else if (rawBucket.partial) {
          meta = { partial: true };
        }
      }
      const bucket = ensureBucket(key, meta);
      mergeSeriesEntry(bucket, rawBucket);
      const devEntry = bucket.byDevice.get(source.deviceId) ?? emptySeriesEntry();
      mergeSeriesEntry(devEntry, rawBucket);
      bucket.byDevice.set(source.deviceId, devEntry);
      for (const m of rawBucket.byModel) {
        const id = normalizeModelName(m.model);
        const cur = bucket.byModel.get(id) ?? emptySeriesEntry();
        mergeSeriesEntry(cur, m);
        bucket.byModel.set(id, cur);
      }
      for (const f of rawBucket.byFamily) {
        const cur = bucket.byFamily.get(f.family) ?? emptySeriesEntry();
        mergeSeriesEntry(cur, f);
        bucket.byFamily.set(f.family, cur);
      }
    }
  }

  const buckets = [...bucketsMap.values()].sort((a, b) => (a.start ?? a.key).localeCompare(b.start ?? b.key));
  return { buckets, granularity, unsupported, supportedCount: filtered.length };
}

export function mergeAccountActivity(sources: UsageSource[], origin: TurnOrigin | '' = '') {
  const matrix: number[][] = Array.from({ length: 7 }, () => Array<number>(24).fill(0));
  const unsupported: string[] = [];
  let supportedCount = 0;
  let max = 0;
  let totalTurns = 0;
  for (const source of sources) {
    const summary = source.summary && (!origin || source.summary.origin === origin) ? source.summary : undefined;
    if (!summary) continue;
    if (!Array.isArray(summary.activity) || summary.activity.length !== 7) {
      unsupported.push(source.name);
      continue;
    }
    supportedCount++;
    for (let d = 0; d < 7; d++) {
      const row = summary.activity[d] ?? [];
      for (let h = 0; h < 24; h++) {
        const v = Number(row[h] ?? 0);
        if (Number.isFinite(v) && v > 0) {
          matrix[d]![h]! += v;
          totalTurns += v;
          if (matrix[d]![h]! > max) max = matrix[d]![h]!;
        }
      }
    }
  }
  return { matrix, max, totalTurns, unsupported, supportedCount };
}

export interface ModelDeviceBreakdown {
  deviceId: string;
  deviceName: string;
  turns: number;
  tokens: number;
  inputTokens: number;
  cachedTokens: number;
  cacheWriteTokens: number;
  outputTokens: number;
  reasoningTokens: number;
  costUsd: number | null;
  unpricedTokens: number;
  partial: boolean;
  incompleteUsage: boolean;
  unpricedReasons: string[];
  speedTurns: number;
  speedOutputTokens: number;
  speedOutputTimeMs: number;
  combinedSpeedTokPerSec: number | null;
  hasEfficiency: boolean;
  version?: string | undefined;
  latestVersion?: string | undefined;
  needsUpdate: boolean;
  connected?: boolean | undefined;
  lastActivityAt?: string | null;
}

function sourceNeedsUpdate(source: UsageSource, summary: StatsSummary): boolean {
  return Boolean(
    newerVersion(source.version, source.latestVersion)
    || !Array.isArray(summary.series)
    || !Array.isArray(summary.efficiency)
    || Boolean(summary.fallbackFromRange),
  );
}

function collectRowUnpricedReasons(row: UsageValues, target: Set<string>) {
  if (typeof row.unpricedReason === 'string' && row.unpricedReason) target.add(row.unpricedReason);
  if (Array.isArray(row.unpricedReasons)) {
    for (const reason of row.unpricedReasons) {
      if (typeof reason === 'string' && reason) target.add(reason);
    }
  }
  if (incompleteUsage(row)) target.add('partialUsage');
}

/**
 * Per-model, per-device breakdown across all settled sources in the current view.
 * Drives expanded per-device splits, partial speed coverage, and per-device unpriced cost explanations.
 */
export function mergeModelDeviceBreakdown(
  sources: UsageSource[],
  metric: UsageMetric,
  origin: TurnOrigin | '' = '',
): { byModel: Map<string, ModelDeviceBreakdown[]>; accountUnpricedDevices: ModelDeviceBreakdown[] } {
  const byModel = new Map<string, ModelDeviceBreakdown[]>();
  const accountUnpricedDevices: ModelDeviceBreakdown[] = [];

  for (const source of sources) {
    const summary = source.summary && (!origin || source.summary.origin === origin) ? source.summary : undefined;
    if (!summary) continue;
    const hasEfficiency = Array.isArray(summary.efficiency);
    const needsUpdate = sourceNeedsUpdate(source, summary);

    const effByModel = new Map<string, { turns: number; speedTurns: number; speedOutputTokens: number; speedOutputTimeMs: number }>();
    if (hasEfficiency) {
      for (const row of summary.efficiency as ModelEfficiencyRow[]) {
        const id = normalizeModelName(row.model);
        const cur = effByModel.get(id) ?? { turns: 0, speedTurns: 0, speedOutputTokens: 0, speedOutputTimeMs: 0 };
        cur.turns += row.turns;
        cur.speedTurns += row.speedTurns;
        cur.speedOutputTokens += row.speedOutputTokens;
        cur.speedOutputTimeMs += row.speedOutputTimeMs;
        effByModel.set(id, cur);
      }
    }

    const devModels = new Map<string, {
      row: UsageRow;
      incomplete: boolean;
      reasons: Set<string>;
    }>();
    const deviceReasons = new Set<string>();
    for (const raw of summary.byModel) {
      const id = normalizeModelName(raw.model);
      const entry = devModels.get(id) ?? { row: empty(id, modelLabel(id)), incomplete: false, reasons: new Set<string>() };
      const inc = incompleteUsage(raw);
      add(entry.row, raw, inc, inc);
      entry.incomplete ||= inc;
      collectRowUnpricedReasons(raw, entry.reasons);
      collectRowUnpricedReasons(raw, deviceReasons);
      devModels.set(id, entry);
    }

    // Track devices with unpriced/partial totals for the table footer explanation.
    const totalsTokens = summary.totals.tokens ?? (summary.totals.inputTokens + summary.totals.outputTokens);
    const totalsUnpriced = summary.totals.unpricedTokens
      ?? summary.byModel.reduce((sum, row) => sum + (row.unpricedTokens ?? (row.costUsd == null ? row.tokens : 0)), 0);
    const totalsIncomplete = Boolean(
      summary.coverage?.missingUsageTurns
      || summary.coverage?.partialUsageTurns
      || summary.totals.partialUsageTurns
      || summary.coverage?.excludedUndatedTurns
      || (summary.totals.usageTurns !== undefined && summary.totals.usageTurns < summary.totals.turns),
    );
    if (totalsIncomplete) deviceReasons.add('partialUsage');
    if (totalsUnpriced > 0 || totalsIncomplete || (summary.totals.costUsd == null && totalsTokens > 0)) {
      accountUnpricedDevices.push({
        deviceId: source.deviceId,
        deviceName: source.name,
        turns: summary.totals.turns,
        tokens: totalsTokens,
        inputTokens: summary.totals.inputTokens,
        cachedTokens: summary.totals.cachedTokens,
        cacheWriteTokens: summary.totals.cacheWriteTokens ?? 0,
        outputTokens: summary.totals.outputTokens,
        reasoningTokens: summary.totals.reasoningTokens ?? 0,
        costUsd: summary.totals.costUsd,
        unpricedTokens: totalsUnpriced,
        partial: Boolean(totalsUnpriced > 0 || totalsIncomplete || (summary.totals.costUsd == null && totalsTokens > 0)),
        incompleteUsage: totalsIncomplete,
        unpricedReasons: [...deviceReasons],
        speedTurns: summary.totals.speedTurns ?? 0,
        speedOutputTokens: summary.totals.speedOutputTokens ?? 0,
        speedOutputTimeMs: summary.totals.speedOutputTimeMs ?? 0,
        combinedSpeedTokPerSec:
          (summary.totals.speedTurns ?? 0) > 0 && (summary.totals.speedOutputTokens ?? 0) > 0 && (summary.totals.speedOutputTimeMs ?? 0) > 0
            ? ((summary.totals.speedOutputTokens ?? 0) * 1000) / (summary.totals.speedOutputTimeMs ?? 1)
            : null,
        hasEfficiency,
        version: source.version,
        latestVersion: source.latestVersion,
        needsUpdate,
        connected: source.connected,
      });
    }

    const modelIds = new Set<string>([...devModels.keys(), ...effByModel.keys()]);
    for (const id of modelIds) {
      const m = devModels.get(id);
      const e = effByModel.get(id);
      const turnsCount = m ? m.row.turns : (e?.turns ?? 0);
      const tokensCount = m ? m.row.tokens : 0;
      if (turnsCount <= 0 && tokensCount <= 0) continue;
      const speedTurns = e?.speedTurns ?? 0;
      const speedOutputTokens = e?.speedOutputTokens ?? 0;
      const speedOutputTimeMs = e?.speedOutputTimeMs ?? 0;
      const combinedSpeedTokPerSec = speedTurns > 0 && speedOutputTokens > 0 && speedOutputTimeMs > 0
        ? (speedOutputTokens * 1000) / speedOutputTimeMs
        : null;
      const item: ModelDeviceBreakdown = {
        deviceId: source.deviceId,
        deviceName: source.name,
        turns: turnsCount,
        tokens: tokensCount,
        inputTokens: m?.row.inputTokens ?? 0,
        cachedTokens: m?.row.cachedTokens ?? 0,
        cacheWriteTokens: m?.row.cacheWriteTokens ?? 0,
        outputTokens: m?.row.outputTokens ?? 0,
        reasoningTokens: m?.row.reasoningTokens ?? 0,
        costUsd: m ? m.row.costUsd : null,
        unpricedTokens: m?.row.unpricedTokens ?? 0,
        partial: m?.row.partial ?? false,
        incompleteUsage: m?.incomplete ?? false,
        unpricedReasons: m ? [...m.reasons] : [],
        speedTurns,
        speedOutputTokens,
        speedOutputTimeMs,
        combinedSpeedTokPerSec,
        hasEfficiency,
        version: source.version,
        latestVersion: source.latestVersion,
        needsUpdate,
        connected: source.connected,
        lastActivityAt: m?.row.lastActivityAt ?? null,
      };
      const list = byModel.get(id) ?? [];
      list.push(item);
      byModel.set(id, list);
    }
  }

  for (const list of byModel.values()) {
    list.sort((a, b) => metricValue(b, metric) - metricValue(a, metric) || b.turns - a.turns || a.deviceName.localeCompare(b.deviceName));
  }
  accountUnpricedDevices.sort((a, b) => b.unpricedTokens - a.unpricedTokens || b.tokens - a.tokens || a.deviceName.localeCompare(b.deviceName));
  return { byModel, accountUnpricedDevices };
}

export interface MergedEfficiencyRow {
  model: string;
  label: string;
  turns: number;
  totalModelTurns: number;
  totalDevices: number;
  measuredDevices: number;
  devicesWithoutEfficiency: number;
  completed: number;
  failed: number;
  interrupted: number;
  successRate: number | null;
  durationSamples: number;
  avgDurationMs: number | null;
  p50DurationMs: number | null;
  speedTurns: number;
  speedOutputTokens: number;
  speedOutputTimeMs: number;
  combinedSpeedTokPerSec: number | null;
  firstTokenMsSum: number;
  firstTokenRequests: number;
  avgFirstTokenMs: number | null;
  llmRequests: number;
  burstRequests: number;
  subagentOutputTokens: number;
  llmTimeMs: number;
  prefillTokens: number;
  prefillTimeMs: number;
  prefillSpeedTokPerSec: number | null;
  decodeTokens: number;
  decodeTimeMs: number;
  decodeSpeedTokPerSec: number | null;
  excludedTurns: number;
  hasExclusionBreakdown: boolean;
  excludedUntrustedTurns: number;
  excludedToolOrEmptyTurns: number;
  excludedSubagentTurns: number;
  excludedNoSampleTurns: number;
  method: string | null;
}

export function mergeAccountEfficiency(sources: UsageSource[], origin: TurnOrigin | '' = '') {
  const unsupported: string[] = [];
  let supportedCount = 0;
  // Track per-model total turns & devices from `byModel` across all settled sources (including older devices
  // without `efficiency[]`), without emitting efficiency rows for models that have no efficiency records at all.
  const byModelMeta = new Map<string, { turns: number; devices: Set<string>; withoutEff: Set<string> }>();
  const map = new Map<string, {
    turns: number;
    allDevices: Set<string>;
    measuredDevices: Set<string>;
    completed: number; failed: number; interrupted: number;
    durationSamples: number; durationSum: number; p50DurationMs: number | null; p50Sources: number;
    speedTurns: number; speedOutputTokens: number; speedOutputTimeMs: number;
    firstTokenMsSum: number; firstTokenRequests: number;
    llmRequests: number; burstRequests: number; subagentOutputTokens: number; llmTimeMs: number;
    prefillTokens: number; prefillTimeMs: number; decodeTokens: number; decodeTimeMs: number;
    hasExclusionBreakdown: boolean;
    excludedUntrustedTurns: number; excludedToolOrEmptyTurns: number; excludedSubagentTurns: number; excludedNoSampleTurns: number;
    method: string | null;
  }>();
  const ensure = (id: string) => {
    let cur = map.get(id);
    if (!cur) {
      cur = {
        turns: 0,
        allDevices: new Set(),
        measuredDevices: new Set(),
        completed: 0, failed: 0, interrupted: 0,
        durationSamples: 0, durationSum: 0, p50DurationMs: null, p50Sources: 0,
        speedTurns: 0, speedOutputTokens: 0, speedOutputTimeMs: 0,
        firstTokenMsSum: 0, firstTokenRequests: 0,
        llmRequests: 0, burstRequests: 0, subagentOutputTokens: 0, llmTimeMs: 0,
        prefillTokens: 0, prefillTimeMs: 0, decodeTokens: 0, decodeTimeMs: 0,
        hasExclusionBreakdown: false,
        excludedUntrustedTurns: 0, excludedToolOrEmptyTurns: 0, excludedSubagentTurns: 0, excludedNoSampleTurns: 0,
        method: null,
      };
      map.set(id, cur);
    }
    return cur;
  };
  for (const source of sources) {
    const summary = source.summary && (!origin || source.summary.origin === origin) ? source.summary : undefined;
    if (!summary) continue;
    const hasEff = Array.isArray(summary.efficiency);
    for (const m of summary.byModel) {
      if (m.turns <= 0 && m.tokens <= 0) continue;
      const id = normalizeModelName(m.model);
      let meta = byModelMeta.get(id);
      if (!meta) {
        meta = { turns: 0, devices: new Set(), withoutEff: new Set() };
        byModelMeta.set(id, meta);
      }
      meta.turns += m.turns;
      meta.devices.add(source.deviceId);
      if (!hasEff) meta.withoutEff.add(source.deviceId);
    }
    if (!hasEff) {
      unsupported.push(source.name);
      continue;
    }
    supportedCount++;
    const devSpeedByModel = new Map<string, { turns: number; out: number; ms: number }>();
    for (const row of summary.efficiency as ModelEfficiencyRow[]) {
      const id = normalizeModelName(row.model);
      const cur = ensure(id);
      cur.allDevices.add(source.deviceId);
      cur.turns += row.turns;
      cur.completed += row.completed;
      cur.failed += row.failed;
      cur.interrupted += row.interrupted;
      if (row.avgDurationMs != null && row.durationSamples > 0) {
        cur.durationSamples += row.durationSamples;
        cur.durationSum += row.avgDurationMs * row.durationSamples;
        if (row.p50DurationMs != null) {
          cur.p50Sources += 1;
          cur.p50DurationMs = cur.p50Sources === 1 ? row.p50DurationMs : null;
        }
      }
      cur.speedTurns += row.speedTurns;
      cur.speedOutputTokens += row.speedOutputTokens;
      cur.speedOutputTimeMs += row.speedOutputTimeMs;
      const ds = devSpeedByModel.get(id) ?? { turns: 0, out: 0, ms: 0 };
      ds.turns += row.speedTurns;
      ds.out += row.speedOutputTokens;
      ds.ms += row.speedOutputTimeMs;
      devSpeedByModel.set(id, ds);
      cur.firstTokenMsSum += row.firstTokenMsSum;
      cur.firstTokenRequests += row.firstTokenRequests;
      cur.llmRequests += row.llmRequests ?? 0;
      cur.burstRequests += row.burstRequests ?? 0;
      cur.subagentOutputTokens += row.subagentOutputTokens ?? 0;
      cur.llmTimeMs += row.llmTimeMs ?? 0;
      cur.prefillTokens += row.prefillTokens ?? 0;
      cur.prefillTimeMs += row.prefillTimeMs ?? 0;
      cur.decodeTokens += row.decodeTokens ?? 0;
      cur.decodeTimeMs += row.decodeTimeMs ?? 0;
      if (
        row.excludedUntrustedTurns !== undefined
        || row.excludedToolOrEmptyTurns !== undefined
        || row.excludedSubagentTurns !== undefined
        || row.excludedNoSampleTurns !== undefined
      ) {
        cur.hasExclusionBreakdown = true;
        cur.excludedUntrustedTurns += row.excludedUntrustedTurns ?? 0;
        cur.excludedToolOrEmptyTurns += row.excludedToolOrEmptyTurns ?? 0;
        cur.excludedSubagentTurns += row.excludedSubagentTurns ?? 0;
        cur.excludedNoSampleTurns += row.excludedNoSampleTurns ?? 0;
      }
      if (row.method && !cur.method) cur.method = row.method;
    }
    for (const [id, ds] of devSpeedByModel) {
      if (ds.turns > 0 && ds.out > 0 && ds.ms > 0) {
        map.get(id)?.measuredDevices.add(source.deviceId);
      }
    }
  }
  const rows: MergedEfficiencyRow[] = [...map.entries()].map(([model, v]) => {
    const meta = byModelMeta.get(model);
    const allDevices = new Set<string>([...v.allDevices, ...(meta?.devices ?? [])]);
    const terminal = v.completed + v.failed + v.interrupted;
    const totalModelTurns = Math.max(v.turns, meta?.turns ?? 0);
    const excludedTurns = Math.max(0, totalModelTurns - v.speedTurns);
    return {
      model,
      label: modelLabel(model),
      turns: v.turns,
      totalModelTurns,
      totalDevices: allDevices.size,
      measuredDevices: v.measuredDevices.size,
      devicesWithoutEfficiency: meta?.withoutEff.size ?? 0,
      completed: v.completed,
      failed: v.failed,
      interrupted: v.interrupted,
      successRate: terminal > 0 ? v.completed / terminal : null,
      durationSamples: v.durationSamples,
      avgDurationMs: v.durationSamples > 0 ? v.durationSum / v.durationSamples : null,
      p50DurationMs: v.p50DurationMs,
      speedTurns: v.speedTurns,
      speedOutputTokens: v.speedOutputTokens,
      speedOutputTimeMs: v.speedOutputTimeMs,
      combinedSpeedTokPerSec: v.speedTurns > 0 && v.speedOutputTokens > 0 && v.speedOutputTimeMs > 0 ? (v.speedOutputTokens * 1000) / v.speedOutputTimeMs : null,
      firstTokenMsSum: v.firstTokenMsSum,
      firstTokenRequests: v.firstTokenRequests,
      avgFirstTokenMs: v.firstTokenRequests > 0 && v.firstTokenMsSum > 0 ? v.firstTokenMsSum / v.firstTokenRequests : null,
      llmRequests: v.llmRequests,
      burstRequests: v.burstRequests,
      subagentOutputTokens: v.subagentOutputTokens,
      llmTimeMs: v.llmTimeMs,
      prefillTokens: v.prefillTokens,
      prefillTimeMs: v.prefillTimeMs,
      prefillSpeedTokPerSec: v.prefillTokens > 0 && v.prefillTimeMs > 0 ? (v.prefillTokens * 1000) / v.prefillTimeMs : null,
      decodeTokens: v.decodeTokens,
      decodeTimeMs: v.decodeTimeMs,
      decodeSpeedTokPerSec: v.decodeTokens > 0 && v.decodeTimeMs > 0 ? (v.decodeTokens * 1000) / v.decodeTimeMs : null,
      excludedTurns,
      hasExclusionBreakdown: v.hasExclusionBreakdown,
      excludedUntrustedTurns: v.excludedUntrustedTurns,
      excludedToolOrEmptyTurns: v.excludedToolOrEmptyTurns,
      excludedSubagentTurns: v.excludedSubagentTurns,
      excludedNoSampleTurns: v.excludedNoSampleTurns,
      method: v.method ?? (v.speedTurns > 0 || v.firstTokenRequests > 0 ? 'parentStreamedRequests' : null),
    };
  }).sort((a, b) => b.turns - a.turns || a.model.localeCompare(b.model));
  return { rows, unsupported, supportedCount };
}
