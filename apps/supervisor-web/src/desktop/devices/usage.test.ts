import { afterEach, expect, it } from 'vitest';
import { setLocale } from '@pockymoe/thread-ui/i18n';
import type { DesktopIndex } from '../data/types';
import { accountUsage, buildThreadTree, compositionSegments, costLabel, mergeAccountActivity, mergeAccountBreakdowns, mergeAccountEfficiency, mergeAccountKpis, mergeAccountSeries, mergeModelDeviceBreakdown, modelFamily, normalizeModelName, shortModelLabel } from './usage';
import { cacheHitRate, entityColor, formatDeltaPct, formatDeltaPoints, money, categoryColor, partialSummary, selectTopSeriesIds, type StatsSummary } from './model';
import { buildUsageColorInventory } from './UsageColors';
const index = { accountId: 'a', devices: [], workspaces: [], threads: [], activity: {}, extras: {}, pulseKeys: [], hydrated: true, refreshing: false, error: null } as DesktopIndex;
const summary = (): StatsSummary => ({ ...partialSummary(index, 'a', 'today', 'UTC'), totals: { turns: 5, completed: 4, failed: 1, interrupted: 0, inputTokens: 8000, outputTokens: 2000, cachedTokens: 3000, avgDurationMs: 100, p50DurationMs: 100, costUsd: 6, unpricedTokens: 2000 }, byModel: [{ model: 'Fast', turns: 4, tokens: 8000, costUsd: 1 }, { model: 'Premium', turns: 1, tokens: 2000, costUsd: 5, unpricedTokens: 2000 }], byWorkspace: [{ workspaceId: 'same', label: 'Code', turns: 5, tokens: 10000, costUsd: 6, lastActivityAt: '2026-11-01' }] });
afterEach(() => setLocale('en', false));
it('sorts models, devices and workspaces by the chosen metric while preserving model colors', () => {
  const first = summary(), second = summary(); second.totals.inputTokens = 18000; second.totals.costUsd = 1;
  const sources = [{ deviceId: 'a', name: 'A', summary: first }, { deviceId: 'b', name: 'B', summary: second }];
  const tokens = accountUsage(sources, index, 'today', 'tokens'), cost = accountUsage(sources, index, 'today', 'cost');
  expect(tokens.models.map(row => row.id)).toEqual(['Fast', 'Premium']); expect(cost.models.map(row => row.id)).toEqual(['Premium', 'Fast']);
  expect(tokens.total.tokens).toBe(30000);
  expect(tokens.devices.map(row => row.id)).toEqual(['b', 'a']); expect(cost.devices.map(row => row.id)).toEqual(['a', 'b']);
  expect(tokens.devices.flatMap(row => row.workspaces)).toHaveLength(2);
  expect(categoryColor(tokens.models[0]!.id, ["Fast", "Premium"])).toBe(categoryColor(cost.models[1]!.id, ["Fast", "Premium"]));
  expect(categoryColor('GPT-6.1', ['GPT-6.1', 'Claude Sonnet 4.6'])).not.toBe(categoryColor('Claude Sonnet 4.6', ['GPT-6.1', 'Claude Sonnet 4.6']));
});
it('keeps known cost when some models are unpriced, distinguishing unknown from free usage', () => {
  const stats = summary(); stats.byModel.push({ model: 'Fast', turns: 1, tokens: 2000, costUsd: null });
  const usage = accountUsage([{ deviceId: 'a', name: 'A', summary: stats }], index, 'today', 'cost');
  const fast = usage.models.find(row => row.id === 'Fast')!;
  expect(fast.costUsd).toBe(1); expect(fast.unpricedTokens).toBe(2000); expect(costLabel(fast)).toBe('≥ $1.00');
  expect(costLabel({ costUsd: null })).toBe('—'); expect(costLabel({ costUsd: 0 })).toBe('$0.00');
  expect(costLabel(usage.total)).toBe('≥ $6.00');
});
it('does not invent per-model or range usage from lifetime activity and includes threads missing from the index', () => {
  const source = { deviceId: 'old', name: 'Old', activity: { since: '2026-11-01', hours: 24, threads: [{ threadId: 'not-indexed', turns: 50, activeMs: 100, totalMs: 200, tokenUsage: { inputTokens: 2000, outputTokens: 1000, totalTokens: 3000, cachedInputTokens: 0, reasoningOutputTokens: 0 }, priceEstimate: { currency: 'USD' as const, inputUsd: 1, outputUsd: 1, cachedInputUsd: 0, cacheWriteInputUsd: 0, totalUsd: 2 }, pricePartial: true }] } };
  const today = accountUsage([source], index, 'today', 'tokens'), all = accountUsage([source], index, 'all', 'tokens');
  expect(today.total.tokens).toBe(0); expect(today.partial).toBe(true);
  expect(all.total.tokens).toBe(3000); expect(all.models[0]!.inputTokens).toBe(2000); expect(all.models[0]!.outputTokens).toBe(1000); expect(all.total.turns).toBe(50); expect(all.models.map(row => row.id)).toEqual(['unknown']); expect(costLabel(all.total)).toBe('≥ $2.00');
});
it('excludes unsupported origin detail rather than attributing all turns to the selected origin', () => {
  const stats = summary();
  expect(accountUsage([{ deviceId: 'a', name: 'A', summary: stats }], index, 'today', 'tokens', 'guest').total.tokens).toBe(0);
  stats.origin = 'guest';
  stats.totals.turns = 1; stats.totals.inputTokens = 1000; stats.totals.outputTokens = 1000;
  stats.byModel = [{ model: 'Fast', turns: 1, tokens: 2000, costUsd: 2 }];
  const scoped = accountUsage([{ deviceId: 'a', name: 'A', summary: stats }], index, 'today', 'tokens', 'guest');
  expect(scoped.total.turns).toBe(1); expect(scoped.models[0]!.tokens).toBe(2000);
});
it('uses the locale compact notation for large prices and never formats an unknown estimate', () => {
  setLocale('en', false); expect(money(3070)).toBe('$3.07K'); expect(money(3070000)).toBe('$3.07M');
  setLocale('zh-CN', false); expect(money(307000000)).toBe('$3.07亿'); expect(money(null)).toBe('—');
});
it('distinguishes missing legacy token evidence from a recorded zero even when costs exist', () => {
  const source = { deviceId: 'old', name: 'Legacy', activity: { since: '2026-11-01', hours: 24, threads: [{ threadId: 't', turns: 17, activeMs: 0, totalMs: 100, priceEstimate: { currency: 'USD' as const, totalUsd: 207.58, inputUsd: 100, outputUsd: 107.58, cachedInputUsd: 0, cacheWriteInputUsd: 0 } }] } };
  const data = accountUsage([source], index, 'all', 'tokens');
  expect(data.total.tokenUnknown).toBe(true); expect(data.models[0]!.tokenUnknown).toBe(true);
  expect(data.total.costUsd).toBe(207.58); expect(data.devices[0]!.workspaces[0]!.tokenUnknown).toBe(true);
});
it('uses execution totals instead of summing overlapping per-model turn counts', () => {
  const stats = summary(); stats.totals.turns = 2; stats.byModel.forEach(model => { model.turns = 2; });
  const data = accountUsage([{ deviceId: 'a', name: 'A', summary: stats }], index, 'today', 'tokens');
  expect(data.models.reduce((sum, row) => sum + row.turns, 0)).toBe(4); expect(data.total.turns).toBe(2);
});
it('does not treat an empty device zero as evidence of known pricing for unpriced usage', () => {
  const unpriced = summary(); unpriced.totals.costUsd = null; unpriced.totals.unpricedTokens = 10000; unpriced.byModel.forEach(row => { row.costUsd = null; });
  const empty = summary(); empty.totals.turns = 0; empty.totals.inputTokens = 0; empty.totals.outputTokens = 0; empty.totals.costUsd = 0; empty.totals.unpricedTokens = 0; empty.byModel = []; empty.byWorkspace = [];
  const sources = [{ deviceId: 'a', name: 'A', summary: unpriced }, { deviceId: 'empty', name: 'Empty', summary: empty }];
  expect(costLabel(accountUsage(sources, index, 'today', 'cost').total)).toBe('—');
  expect(costLabel(accountUsage([sources[1]!], index, 'today', 'cost').total)).toBe('$0.00');
});
it('recovers known model subtotals from legacy null aggregate pricing without losing unknown coverage', () => {
  const stats = summary(); stats.totals.costUsd = null; delete stats.totals.unpricedTokens;
  stats.byModel.push({ model: 'Unpriced', turns: 1, tokens: 300, costUsd: null });
  const data = accountUsage([{ deviceId: 'a', name: 'A', summary: stats }], index, 'today', 'cost');
  expect(data.total.costUsd).toBe(6); expect(data.total.unpricedTokens).toBe(2300); expect(costLabel(data.total)).toBe('≥ $6.00');
});
it('marks partial native subagent evidence as a lower bound even when parent tokens are priced', () => {
  const stats = summary(); stats.totals.unpricedTokens = 0; stats.totals.usageTurns = stats.totals.turns; stats.totals.partialUsageTurns = 1;
  stats.byModel[0]!.partialUsageTurns = 1;
  const data = accountUsage([{ deviceId: 'a', name: 'A', summary: stats }], index, 'today', 'cost');
  expect(data.total.tokenUnknown).toBe(true); expect(costLabel(data.total)).toBe('≥ $6.00');
  expect(data.models.find(row => row.id === 'Fast')!.partial).toBe(true);
});

it('normalizes array labels, merges both account and device models and retains synthetic counts', () => {
  const stats = summary();
  stats.byModel = [
    { model: '["remote-codex","grok-4.7"]', turns: 1, tokens: 120, costUsd: 1 },
    { model: 'grok-4.7', turns: 2, tokens: 80, costUsd: null },
    { model: '<synthetic>', turns: 1, tokens: 10, costUsd: 0 },
  ];
  const data = accountUsage([{ deviceId: 'a', name: 'A', summary: stats }], index, 'today', 'tokens');
  expect(data.devices[0]!.models).toEqual(data.models);
  expect(data.models[0]).toMatchObject({ id: 'grok-4.7', turns: 3, tokens: 200, costUsd: 1, unpricedTokens: 80, partial: true });
  expect(data.models[1]).toMatchObject({ id: '<synthetic>', label: 'System generated', turns: 1, tokens: 10 });
  expect(normalizeModelName('[]')).toBe('[]'); expect(normalizeModelName('[1,2]')).toBe('[1,2]');
  expect(normalizeModelName('[bad')).toBe('[bad'); expect(normalizeModelName('plain')).toBe('plain');
  expect(accountUsage([{ deviceId: 'a', name: 'A', activity: { since: '', hours: 24, threads: [] } }], index, 'all', 'tokens').devices[0]).toMatchObject({ models: [], modelHistory: false });
});
it('assigns twelve distinct categories in stable ID order and varies reused hues beyond twelve', () => {
  const ids = Array.from({ length: 30 }, (_, i) => `device-${String(i).padStart(2, '0')}`);
  const colors = ids.map(id => categoryColor(id, ids));
  expect(new Set(colors).size).toBe(30);
  expect(new Set(colors.slice(0, 12)).size).toBe(12);
  expect(categoryColor(ids[5]!, [...ids].reverse())).toBe(colors[5]);
});

it('mirrors Rust modelFamily classification across providers, aliases and tuples', () => {
  const cases: [string, string][] = [
    ['gpt-6.1-sol', 'gpt'],
    ['o1-preview', 'gpt'],
    ['o3-mini', 'gpt'],
    ['o4-mini', 'gpt'],
    ['codex-mini', 'gpt'],
    ['openai/gpt-6-astra', 'gpt'],
    ['claude-opus-5-5', 'claude'],
    ['claude-fable-5-2', 'claude'],
    ['sonnet[1m]', 'claude'],
    ['opus', 'claude'],
    ['haiku', 'claude'],
    ['fable', 'claude'],
    ['gemini-4-neon', 'gemini'],
    ['google/gemini-3.1-pro-preview', 'gemini'],
    ['deepseek-v4-flash', 'deepseek'],
    ['d4-pro', 'deepseek'],
    ['["remote-codex","grok-4.7"]', 'grok'],
    ['glm-5.1', 'other'],
    ['<synthetic>', 'other'],
    ['unknown', 'other'],
  ];
  for (const [raw, expected] of cases) expect(modelFamily(raw)).toBe(expected);
});

it('computes cache hit rate as cached/input with null for zero input and neutral deltas', () => {
  expect(cacheHitRate(800, 1000)).toBeCloseTo(0.8);
  expect(cacheHitRate(0, 1000)).toBe(0);
  expect(cacheHitRate(0, 0)).toBeNull();
  expect(cacheHitRate(50, 0)).toBeNull();
  expect(cacheHitRate(undefined, 1000)).toBeNull();
  expect(formatDeltaPct(200, 100)).toEqual({ arrow: '↑', text: '100%' });
  expect(formatDeltaPct(75, 100)).toEqual({ arrow: '↓', text: '25.0%' });
  expect(formatDeltaPct(100, 0)).toBeNull();
  expect(formatDeltaPoints(0.85, 0.8)).toEqual({ arrow: '↑', text: '5.0 pp' });
  expect(formatDeltaPoints(0.7, null)).toBeNull();
  expect(compositionSegments({ inputTokens: 1000, cachedTokens: 600, cacheWriteTokens: 100, outputTokens: 200, reasoningTokens: 50 }))
    .toEqual({ uncachedInput: 300, cacheRead: 600, cacheWrite: 100, output: 150, reasoning: 50, total: 1200 });
});

it('rolls up multi-depth thread lineages including zero-turn root ancestors across devices', () => {
  const devA = summary();
  devA.byThread = [
    { threadId: 'child', title: 'token-stats', workspaceId: 'w1', workspaceLabel: 'remoteCodex', provider: 'acp', agentId: 'antigravity', parentThreadId: 'root', rootThreadId: 'root', lastActivityAt: '2026-11-29T15:00:00Z', turns: 3, tokens: 9000, inputTokens: 8000, cachedTokens: 7000, outputTokens: 1000, costUsd: 3, models: [{ model: 'gemini-4-neon', tokens: 9000, turns: 3 }], series: [{ key: '15', tokens: 9000, costUsd: 3, turns: 3 }] },
    { threadId: 'grand', title: 'leaf-check', workspaceId: 'w1', workspaceLabel: 'remoteCodex', provider: 'codex', agentId: null, parentThreadId: 'child', rootThreadId: 'root', lastActivityAt: '2026-11-29T16:00:00Z', turns: 1, tokens: 1000, inputTokens: 800, cachedTokens: 400, outputTokens: 200, costUsd: 1, models: [{ model: 'gpt-6.1-sol', tokens: 1000, turns: 1 }], series: [{ key: '16', tokens: 1000, costUsd: 1, turns: 1 }] },
  ];
  devA.threadAncestors = [
    { threadId: 'root', title: 'thread ui优化', workspaceId: 'w1', workspaceLabel: 'remoteCodex', provider: 'claude', agentId: 'claude', parentThreadId: null, rootThreadId: null },
  ];
  const devOld = summary(); // no byThread -> old device
  const tree = buildThreadTree([{ deviceId: 'a', name: 'Ubuntu', summary: devA }, { deviceId: 'old', name: 'OldMac', summary: devOld }], index, 'tokens');
  expect(tree.supportedCount).toBe(1);
  expect(tree.unsupported).toEqual(['OldMac']);
  expect(tree.roots).toHaveLength(1);
  const root = tree.roots[0]!;
  expect(root.title).toBe('thread ui优化');
  expect(root.descendantCount).toBe(2);
  expect(root.total.tokens).toBe(10000);
  expect(root.self.tokens).toBe(0);
  expect(root.models.map(m => m.model)).toEqual(['gemini-4-neon', 'gpt-6.1-sol']);
  expect(root.children).toHaveLength(1);
  expect(root.children[0]!.children).toHaveLength(1);
  expect(root.children[0]!.total.tokens).toBe(10000);
});

it('merges series (coarsening mixed granularities), activity, efficiency and KPIs across devices', () => {
  const s1 = summary();
  s1.totals.cacheSavingsUsd = 10;
  s1.totals.speedTurns = 2; s1.totals.speedOutputTokens = 1000; s1.totals.speedOutputTimeMs = 10000;
  s1.byFamily = [{ family: 'gpt', turns: 4, tokens: 8000, inputTokens: 6000, cachedTokens: 3000, outputTokens: 2000, costUsd: 1 }];
  s1.byAgent = [{ agent: 'codex', turns: 4, tokens: 8000, costUsd: 1 }];
  s1.seriesGranularity = 'day';
  s1.series = [{ key: '2026-11-29', turns: 4, tokens: 8000, inputTokens: 6000, cachedTokens: 3000, cacheWriteTokens: 0, outputTokens: 2000, costUsd: 1, unpricedTokens: 0, byModel: [{ model: 'gpt-6.1-sol', turns: 4, tokens: 8000, inputTokens: 6000, cachedTokens: 3000, cacheWriteTokens: 0, outputTokens: 2000, costUsd: 1, unpricedTokens: 0 }], byFamily: [{ family: 'gpt', turns: 4, tokens: 8000, inputTokens: 6000, cachedTokens: 3000, cacheWriteTokens: 0, outputTokens: 2000, costUsd: 1, unpricedTokens: 0 }] }];
  s1.efficiency = [{ model: 'gpt-6.1-sol', turns: 4, completed: 3, failed: 1, interrupted: 0, durationSamples: 4, avgDurationMs: 4000, p50DurationMs: 3000, speedTurns: 2, speedOutputTokens: 1000, speedOutputTimeMs: 10000, firstTokenMsSum: 800, firstTokenRequests: 4 }];
  s1.activity = Array.from({ length: 7 }, (_, d) => Array.from({ length: 24 }, (_, h) => (d === 6 && h === 18 ? 4 : 0)));
  s1.previous = { turns: 2, completed: 2, failed: 0, interrupted: 0, tokens: 5000, inputTokens: 4000, cachedTokens: 1000, cacheWriteTokens: 0, outputTokens: 1000, reasoningTokens: 0, costUsd: 0.5, unpricedTokens: 0, usageTurns: 2, partialUsageTurns: 0, durationSamples: 2, avgDurationMs: 2000, p50DurationMs: 2000, speedTurns: 1, speedOutputTokens: 200, speedOutputTimeMs: 4000, byFamily: [{ family: 'gpt', inputTokens: 4000, cachedTokens: 1000, tokens: 5000, costUsd: 0.5 }], byModel: [] };

  const s2 = summary();
  s2.totals.speedTurns = 1; s2.totals.speedOutputTokens = 3000; s2.totals.speedOutputTimeMs = 10000;
  s2.seriesGranularity = 'month';
  s2.series = [{ key: '2026-11', turns: 1, tokens: 2000, inputTokens: 1000, cachedTokens: 0, cacheWriteTokens: 0, outputTokens: 1000, costUsd: 2, unpricedTokens: 0, byModel: [], byFamily: [{ family: 'gpt', turns: 1, tokens: 2000, inputTokens: 1000, cachedTokens: 0, cacheWriteTokens: 0, outputTokens: 1000, costUsd: 2, unpricedTokens: 0 }] }];
  s2.efficiency = [{ model: 'gpt-6.1-sol', turns: 1, completed: 1, failed: 0, interrupted: 0, durationSamples: 1, avgDurationMs: 9000, p50DurationMs: 9000, speedTurns: 1, speedOutputTokens: 3000, speedOutputTimeMs: 10000, firstTokenMsSum: 200, firstTokenRequests: 1 }];

  const sources = [{ deviceId: 'a', name: 'A', summary: s1 }, { deviceId: 'b', name: 'B', summary: s2 }];
  const kpis = mergeAccountKpis(sources);
  // Weighted speed: (1000 + 3000) * 1000 / (10000 + 10000) = 200 tok/s (NOT average of 100 and 300 if times differed).
  expect(kpis.combinedSpeedTokPerSec).toBeCloseTo(200);
  expect(kpis.cacheSavingsUsd).toBe(10);
  expect(kpis.previous.hasData).toBe(true);
  expect(kpis.previous.byFamily.get('gpt')?.cachedTokens).toBe(1000);

  const series = mergeAccountSeries(sources, 'all');
  expect(series.granularity).toBe('month');
  expect(series.buckets).toHaveLength(1);
  expect(series.buckets[0]!.key).toBe('2026-11');
  expect(series.buckets[0]!.tokens).toBe(10000);

  const eff = mergeAccountEfficiency(sources);
  expect(eff.rows[0]!.avgDurationMs).toBeCloseTo(5000); // (4000*4 + 9000*1)/5
  expect(eff.rows[0]!.avgFirstTokenMs).toBeCloseTo(200); // (800 + 200) / (4 + 1)
  expect(eff.rows[0]!.combinedSpeedTokPerSec).toBeCloseTo(200);

  const act = mergeAccountActivity(sources);
  expect(act.supportedCount).toBe(1);
  expect(act.unsupported).toEqual(['B']);
  expect(act.matrix[6]![18]).toBe(4);

  const bd = mergeAccountBreakdowns(sources, index, 'today', 'tokens');
  expect(bd.familiesSupported).toBe(1);
  expect(bd.familiesUnsupported).toEqual(['B']);
  expect(bd.agentsSupported).toBe(1);
});

it('shortModelLabel strips provider prefix, claude- prefix and date suffixes while preserving core ids', () => {
  expect(shortModelLabel('claude-fable-5-2')).toBe('fable-5-2');
  expect(shortModelLabel('anthropic/claude-sonnet-4-6-20250929')).toBe('sonnet-4-6');
  expect(shortModelLabel('gemini-4-neon')).toBe('gemini-4-neon');
  expect(shortModelLabel('gpt-6.1-sol-2026-11-02')).toBe('gpt-6.1-sol');
});

it('merges rolling ISO 24h series with fallback legacy today buckets and coarsens 6h + day cleanly', () => {
  const mkEntry = (tokens: number) => ({
    turns: 1,
    tokens,
    inputTokens: tokens,
    cachedTokens: 0,
    cacheWriteTokens: 0,
    outputTokens: 0,
    costUsd: 0.1,
    unpricedTokens: 0,
  });
  const rolling: StatsSummary = {
    ...summary(),
    range: '24h',
    seriesGranularity: 'hour',
    series: [
      { key: '2026-11-30T04:00:00Z', start: '2026-11-30T04:00:00Z', end: '2026-11-30T05:00:00Z', ...mkEntry(100), byModel: [], byFamily: [] },
      { key: '2026-11-30T05:00:00Z', start: '2026-11-30T05:00:00Z', end: '2026-11-30T05:07:00Z', partial: true, ...mkEntry(200), byModel: [], byFamily: [] },
    ],
  };
  const fallbackToday: StatsSummary = {
    ...summary(),
    range: 'today',
    fallbackFromRange: '24h',
    daily: [{ date: '2026-11-30', turns: 1, failed: 0, tokens: 50, costUsd: 0.05 }],
    seriesGranularity: 'hour',
    series: [
      { key: '00', ...mkEntry(50), byModel: [], byFamily: [] }, // 00:00 EST in America/Toronto == 2026-11-30T05:00:00Z
    ],
  };
  const merged = mergeAccountSeries(
    [{ deviceId: 'new', name: 'New', summary: rolling }, { deviceId: 'old', name: 'Old', summary: fallbackToday }],
    '24h',
    '',
    'America/Toronto',
  );
  expect(merged.granularity).toBe('hour');
  expect(merged.buckets).toHaveLength(2);
  expect(merged.buckets[1]!.key).toBe('2026-11-30T05:00:00Z');
  expect(merged.buckets[1]!.partial).toBe(true);
  expect(merged.buckets[1]!.tokens).toBe(250);

  // 6h rolling + legacy day coarsens to local dates in America/Toronto.
  const s6h: StatsSummary = {
    ...summary(),
    range: '7d',
    seriesGranularity: '6h',
    series: [
      { key: '2026-11-30T05:00:00Z', start: '2026-11-30T05:00:00Z', end: '2026-11-30T05:07:00Z', partial: true, ...mkEntry(300), byModel: [], byFamily: [] },
    ],
  };
  const sDay: StatsSummary = {
    ...summary(),
    range: '7d',
    seriesGranularity: 'day',
    series: [{ key: '2026-11-30', ...mkEntry(100), byModel: [], byFamily: [] }],
  };
  const mixed7 = mergeAccountSeries(
    [{ deviceId: 'new', name: 'New', summary: s6h }, { deviceId: 'old', name: 'Old', summary: sDay }],
    '7d',
    '',
    'America/Toronto',
  );
  expect(mixed7.granularity).toBe('day');
  expect(mixed7.buckets).toHaveLength(1);
  expect(mixed7.buckets[0]!.key).toBe('2026-11-30');
  expect(mixed7.buckets[0]!.tokens).toBe(400);
});

it('assigns colour slots by all-time usage order, keeps them stable across window changes, and selects top N by current-view metric', () => {
  const allSummary = summary();
  allSummary.range = 'all';
  allSummary.byModel = [
    { model: 'gpt-6.2-astra', turns: 80, tokens: 900_000_000, costUsd: 1000 },
    { model: 'gpt-6.2-sol', turns: 50, tokens: 700_000_000, costUsd: 800 },
    { model: 'claude-haiku-5-5', turns: 2, tokens: 100_000, costUsd: 0.1 },
  ];
  const shortSummary = summary();
  shortSummary.range = '24h';
  shortSummary.byModel = [
    { model: 'claude-haiku-5-5', turns: 2, tokens: 50_000, costUsd: 0.05 },
    { model: 'gpt-6.2-sol', turns: 1, tokens: 10_000, costUsd: 0.01 },
  ];
  const invWithAll = buildUsageColorInventory(['a'], { a: { summaries: { all: allSummary, '24h': shortSummary } } });
  const invOnlyAll = buildUsageColorInventory(['a'], { a: { summaries: { all: allSummary } } });
  expect(invWithAll.models).toEqual(['gpt-6.2-astra', 'gpt-6.2-sol', 'claude-haiku-5-5']);
  expect(invWithAll.models).toEqual(invOnlyAll.models);
  // First slot goes to heaviest all-time model regardless of alphabet; sentinel IDs get --usage-other.
  expect(entityColor('gpt-6.2-astra', invWithAll.models)).toBe('var(--usage-category-1)');
  expect(entityColor('gpt-6.2-sol', invWithAll.models)).toBe('var(--usage-category-2)');
  expect(entityColor('__other__', invWithAll.models)).toBe('var(--usage-other)');
  expect(entityColor('unknown', invWithAll.models)).toBe('var(--usage-other)');
  // Models outside the first 12 all-time slots still get a real deterministic shade when not folded.
  const many = Array.from({ length: 15 }, (_, i) => `model-${i}`);
  expect(entityColor('model-13', many)).toContain('color-mix');
  expect(entityColor('model-13', many)).not.toBe('var(--usage-other)');
  // Top-N selector ranks by current-view metric, ignoring alphabetical order and sentinels.
  const viewTotals = new Map([['claude-a', 100], ['claude-b', 200], ['gpt-z', 900_000], ['unknown', 500_000]]);
  expect([...selectTopSeriesIds(viewTotals, 2)]).toEqual(['gpt-z', 'claude-b']);
});

it('keeps partial-device speed coverage across updated and older devices and splits per-device model metrics', () => {
  const updated = summary();
  updated.byModel = [{ model: 'gpt-6.2-astra', turns: 2, tokens: 40_000, costUsd: 1.5, unpricedTokens: 0 }];
  updated.efficiency = [{
    model: 'gpt-6.2-astra',
    turns: 2, completed: 2, failed: 0, interrupted: 0,
    durationSamples: 2, avgDurationMs: 12000, p50DurationMs: 12000,
    speedTurns: 2, speedOutputTokens: 1460, speedOutputTimeMs: 20000,
    firstTokenMsSum: 1000, firstTokenRequests: 2,
  }];
  updated.series = [];

  const olderA = summary(); // no efficiency[], no series[]
  olderA.byModel = [{ model: 'gpt-6.2-astra', turns: 50, tokens: 500_000_000, costUsd: null, unpricedTokens: 500_000_000, unpricedReason: 'noCatalog' }];
  const olderB = summary(); // has efficiency[] with 0 measured speed turns
  olderB.byModel = [{ model: 'gpt-6.2-astra', turns: 35, tokens: 300_000_000, costUsd: 100, unpricedTokens: 150_000_000, unpricedReason: 'unknownModel' }];
  olderB.efficiency = [{
    model: 'gpt-6.2-astra',
    turns: 35, completed: 35, failed: 0, interrupted: 0,
    durationSamples: 35, avgDurationMs: 20000, p50DurationMs: 18000,
    speedTurns: 0, speedOutputTokens: 0, speedOutputTimeMs: 0,
    firstTokenMsSum: 0, firstTokenRequests: 0,
  }];

  const sources = [
    { deviceId: 'dev-1', name: 'Updated Linux', summary: updated, version: '0.14.13', latestVersion: '0.14.13', connected: true },
    { deviceId: 'dev-2', name: 'Mac mini', summary: olderA, version: '0.14.6', latestVersion: '0.14.13', connected: true },
    { deviceId: 'dev-3', name: 'Old Server', summary: olderB, version: '0.14.10', latestVersion: '0.14.13', connected: true },
  ];
  const eff = mergeAccountEfficiency(sources);
  const astraEff = eff.rows.find(r => r.model === 'gpt-6.2-astra')!;
  expect(astraEff.combinedSpeedTokPerSec).toBeCloseTo(73);
  expect(astraEff.measuredDevices).toBe(1);
  expect(astraEff.totalDevices).toBe(3);
  expect(astraEff.speedTurns).toBe(2);
  expect(astraEff.totalModelTurns).toBe(87);
  expect(astraEff.devicesWithoutEfficiency).toBe(1);

  const split = mergeModelDeviceBreakdown(sources, 'tokens');
  const astraDevices = split.byModel.get('gpt-6.2-astra')!;
  expect(astraDevices.map(d => d.deviceName)).toEqual(['Mac mini', 'Old Server', 'Updated Linux']);
  expect(astraDevices[0]!.unpricedTokens).toBe(500_000_000);
  expect(astraDevices[0]!.unpricedReasons).toContain('noCatalog');
  expect(astraDevices[0]!.combinedSpeedTokPerSec).toBeNull();
  expect(astraDevices[0]!.needsUpdate).toBe(true);
  expect(astraDevices[2]!.combinedSpeedTokPerSec).toBeCloseTo(73);
  expect(astraDevices[2]!.needsUpdate).toBe(false);
});
