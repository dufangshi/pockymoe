import { expect, test, type Page } from '@playwright/test';
import { hardware, seed } from './fixtures';
import type { SeriesGranularity, StatsRange, StatsSummary } from '../../apps/supervisor-web/src/desktop/devices/model';

const evidence = process.env.DESKTOP_EVIDENCE_DIR ?? '.scratch/usage-stats';
const shotsDir = process.env.USAGE_SHOTS_DIR ?? '.scratch/shots';
const windowShotsDir = process.env.WINDOW_SHOTS_DIR ?? '.scratch/shots-windows';

// Just after midnight in America/Toronto (2026-11-30 00:07:23 EST, UTC-5):
// proves rolling 1h/24h/7d stay populated across the midnight boundary instead of resetting empty.
const FIXED_NOW_ISO = '2026-11-30T05:07:23Z';
const FIXED_NOW_MS = Date.parse(FIXED_NOW_ISO);
const EST_OFFSET_MS = -5 * 3600_000;

const richAccount = { id: 'usage-rich', username: 'Alex', role: 'user', enabled: true, createdAt: '2026-10-01T00:00:00Z' };

function isoSec(ms: number): string {
  return new Date(ms).toISOString().replace(/\.\d{3}Z$/, 'Z');
}

function estDateKey(ms: number): string {
  return new Date(ms + EST_OFFSET_MS).toISOString().slice(0, 10);
}

interface MockBucketSpec {
  key: string;
  start: string;
  end: string;
  partial?: boolean;
}

function buildMockWindow(
  range: StatsRange,
  customStartIso?: string | null,
  customEndIso?: string | null,
): {
  granularity: SeriesGranularity;
  buckets: MockBucketSpec[];
  dates: string[];
  windowMeta?: StatsSummary['window'];
} {
  const endMs = range === 'custom' && customEndIso ? Date.parse(customEndIso) : FIXED_NOW_MS;
  const endIso = isoSec(endMs);

  const subDay = (startMs: number, stepMs: number, granularity: SeriesGranularity, kind: 'rolling' | 'custom') => {
    const buckets: MockBucketSpec[] = [];
    for (let t = startMs; t < endMs; t += stepMs) {
      const next = Math.min(t + stepMs, endMs);
      const isPartial = next < t + stepMs;
      buckets.push({
        key: isoSec(t),
        start: isoSec(t),
        end: isoSec(next),
        ...(isPartial ? { partial: true } : {}),
      });
    }
    const span = endMs - startMs;
    const dates = [...new Set(buckets.map(b => estDateKey(Date.parse(b.start))))];
    return {
      granularity,
      buckets,
      dates,
      windowMeta: {
        kind,
        start: isoSec(startMs),
        end: endIso,
        previousStart: isoSec(startMs - span),
        previousEnd: isoSec(startMs),
        timeZone: 'America/Toronto',
      },
    };
  };

  if (range === '1h') {
    // 12 × 5m buckets: 23:10..00:07 EST (last bucket 00:05..00:07 partial, crosses midnight at 00:00)
    const cur5m = Math.floor(endMs / 300_000) * 300_000;
    return subDay(cur5m - 11 * 300_000, 300_000, '5m', 'rolling');
  }
  if (range === '24h') {
    // 24 × 1h buckets: 11/29 01:00 .. 11/30 00:07 EST (last bucket 00:00..00:07 partial)
    const curHour = Math.floor(endMs / 3600_000) * 3600_000;
    return subDay(curHour - 23 * 3600_000, 3600_000, 'hour', 'rolling');
  }
  if (range === '7d') {
    // 28 × 6h buckets aligned to 00/06/12/18 EST (UTC 05/11/17/23): 11/23 06:00 .. 11/30 00:07 EST
    const localMs = endMs + EST_OFFSET_MS;
    const cur6hLocal = Math.floor(localMs / (6 * 3600_000)) * (6 * 3600_000);
    const cur6hUtc = cur6hLocal - EST_OFFSET_MS;
    return subDay(cur6hUtc - 27 * 6 * 3600_000, 6 * 3600_000, '6h', 'rolling');
  }
  if (range === 'custom') {
    const startMs = customStartIso ? Date.parse(customStartIso) : endMs - 6 * 3600_000;
    const spanSecs = Math.max(300, Math.round((endMs - startMs) / 1000));
    if (spanSecs <= 2 * 3600) {
      const aligned = Math.floor(startMs / 300_000) * 300_000;
      return subDay(aligned, 300_000, '5m', 'custom');
    }
    if (spanSecs <= 48 * 3600) {
      const aligned = Math.floor(startMs / 3600_000) * 3600_000;
      return subDay(aligned, 3600_000, 'hour', 'custom');
    }
    if (spanSecs <= 14 * 86400) {
      const localStart = startMs + EST_OFFSET_MS;
      const aligned = Math.floor(localStart / (6 * 3600_000)) * (6 * 3600_000) - EST_OFFSET_MS;
      return subDay(aligned, 6 * 3600_000, '6h', 'custom');
    }
    const days = Math.max(1, Math.min(365, Math.ceil(spanSecs / 86400)));
    const dates = Array.from({ length: days }, (_, i) => estDateKey(endMs - (days - 1 - i) * 86_400_000));
    const buckets: MockBucketSpec[] = dates.map((d, i) => {
      const dayStart = Date.parse(`${d}T05:00:00Z`);
      const next = i === dates.length - 1 ? endMs : dayStart + 86_400_000;
      return { key: d, start: isoSec(dayStart), end: isoSec(next), ...(i === dates.length - 1 ? { partial: true } : {}) };
    });
    return {
      granularity: 'day',
      buckets,
      dates,
      windowMeta: {
        kind: 'custom',
        start: isoSec(startMs),
        end: endIso,
        previousStart: isoSec(startMs - (endMs - startMs)),
        previousEnd: isoSec(startMs),
        timeZone: 'America/Toronto',
      },
    };
  }
  if (range === 'today') {
    const todayDate = estDateKey(endMs);
    const dayStart = Date.parse(`${todayDate}T05:00:00Z`);
    const buckets: MockBucketSpec[] = Array.from({ length: 24 }, (_, h) => ({
      key: String(h).padStart(2, '0'),
      start: isoSec(dayStart + h * 3600_000),
      end: isoSec(dayStart + (h + 1) * 3600_000),
    }));
    return { granularity: 'hour', buckets, dates: [todayDate] };
  }

  const count = range === '30d' ? 30 : 14;
  const dates = Array.from({ length: count }, (_, i) => estDateKey(endMs - (count - 1 - i) * 86_400_000));
  const buckets: MockBucketSpec[] = dates.map((d, i) => {
    const dayStart = Date.parse(`${d}T05:00:00Z`);
    const next = i === dates.length - 1 ? endMs : dayStart + 86_400_000;
    return {
      key: d,
      start: isoSec(dayStart),
      end: isoSec(next),
      ...(i === dates.length - 1 ? { partial: true } : {}),
    };
  });
  const firstDayStart = Date.parse(`${dates[0]!}T05:00:00Z`);
  return {
    granularity: 'day',
    buckets,
    dates,
    ...(range === '30d'
      ? {
          windowMeta: {
            kind: 'rolling',
            start: isoSec(firstDayStart),
            end: endIso,
            previousStart: isoSec(firstDayStart - (endMs - firstDayStart)),
            previousEnd: isoSec(firstDayStart),
            timeZone: 'America/Toronto',
          },
        }
      : {}),
  };
}

function richSummary(
  range: StatsRange,
  deviceIndex: number,
  customStartIso?: string | null,
  customEndIso?: string | null,
): StatsSummary {
  const now = new Date(FIXED_NOW_MS);
  const isToday = range === 'today';
  const plan = buildMockWindow(range, customStartIso, customEndIso);
  const { dates, buckets, granularity, windowMeta } = plan;
  const count = dates.length;
  const scale = range === '1h' ? 0.22 : range === '24h' || isToday ? 0.9 : range === 'custom' ? 0.7 : range === '7d' ? 1.8 : range === '30d' ? 9 : 16;

  // Device 2 is an older Supervisor (no byThread/byFamily/series/activity/efficiency; only accepts calendar ranges).
  if (deviceIndex === 2) {
    const daily = dates.map(date => ({ date, turns: 3, failed: 0, tokens: 950_000, costUsd: 1.2 }));
    const hourly = isToday ? Array.from({ length: 24 }, (_, hour) => ({ hour, turns: hour === 0 ? 3 : 0, failed: 0, tokens: hour === 0 ? 950_000 : 0, costUsd: hour === 0 ? 1.2 : 0 })) : undefined;
    return {
      range,
      generatedAt: now.toISOString(),
      activeThreads: 1,
      runningTurns: 0,
      totals: {
        turns: 3 * count,
        completed: 3 * count,
        failed: 0,
        interrupted: 0,
        avgDurationMs: 42_000,
        p50DurationMs: 38_000,
        durationSamples: 3 * count,
        inputTokens: 820_000 * count,
        cachedTokens: 540_000 * count,
        outputTokens: 130_000 * count,
        tokens: 950_000 * count,
        costUsd: 1.2 * count,
      },
      daily,
      ...(hourly ? { hourly } : {}),
      byModel: [
        { model: 'gpt-6.1-sol', turns: 3 * count, tokens: 950_000 * count, inputTokens: 820_000 * count, cachedTokens: 540_000 * count, outputTokens: 130_000 * count, costUsd: 1.2 * count },
      ],
      byWorkspace: [
        { workspaceId: 'w-legacy', label: 'legacy-ops', turns: 3 * count, tokens: 950_000 * count, costUsd: 1.2 * count, lastActivityAt: now.toISOString() },
      ],
      longestThreads: [],
    };
  }

  const m = deviceIndex === 0 ? 1 : 0.55;
  const mul = (v: number, factor = 1) => Math.round(v * m * scale * factor);
  const fmul = (v: number, factor = 1) => Number((v * m * scale * factor).toFixed(2));

  const series = buckets.map((spec, idx) => {
    // Realistic activity patterns per window, with explicit zero buckets kept intact (not dropped)
    // and a visibly smaller partial final bucket right after midnight.
    const active = range === '1h'
      ? idx !== 2 && idx !== 7
      : range === '24h'
        ? idx === 0 || (idx >= 6 && idx <= 23)
        : isToday
          ? idx >= 9 && idx <= 21
          : true;
    const shapeFactor = spec.partial
      ? 0.34
      : range === '24h'
        ? 0.55 + 0.65 * Math.abs(Math.sin((idx + 2) * 0.42))
        : range === '1h'
          ? 0.5 + 0.7 * Math.abs(Math.cos(idx * 0.55))
          : 0.65 + 0.5 * ((idx * 3) % 5) / 4;
    // Intentional zero-input gap for Claude on bucket index 3 (in 7d/30d) and hour 13 (24h/today)
    // so the cache hit rate curve visibly breaks instead of interpolating through missing data.
    const claudeGap = isToday ? idx === 13 || idx === 14 : range === '24h' ? idx === 12 || idx === 13 : range === '1h' ? idx === 5 : idx === 3;
    const geminiGap = isToday ? idx === 11 : range === '24h' ? idx === 9 : range === '1h' ? idx === 4 : idx === 1;
    const gptActive = active && (isToday ? idx % 2 === 0 : range === '24h' ? idx !== 8 && idx !== 15 : idx !== 2);

    const claudeIn = active && !claudeGap ? mul(8_500_000, shapeFactor) : 0;
    const claudeCached = Math.round(claudeIn * (0.82 + ((idx % 4) * 0.03)));
    const claudeOut = active && !claudeGap ? mul(900_000, shapeFactor) : 0;
    const claudeCost = active && !claudeGap ? fmul(4.8, shapeFactor) : 0;

    const geminiIn = active && !geminiGap ? mul(12_000_000, shapeFactor) : 0;
    const geminiCached = Math.round(geminiIn * (0.74 + ((idx % 3) * 0.05)));
    const geminiOut = active && !geminiGap ? mul(1_200_000, shapeFactor) : 0;
    const geminiCost = active && !geminiGap ? fmul(3.1, shapeFactor) : 0;

    const gptIn = gptActive ? mul(4_000_000, shapeFactor) : 0;
    const gptCached = Math.round(gptIn * (0.64 + ((idx % 5) * 0.04)));
    const gptOut = gptActive ? mul(500_000, shapeFactor) : 0;
    const gptCost = gptActive ? fmul(1.6, shapeFactor) : 0;

    const byModel = [
      ...(claudeIn > 0 ? [{ model: 'claude-fable-5-2', turns: Math.max(1, Math.round(2 * m)), tokens: claudeIn + claudeOut, inputTokens: claudeIn, cachedTokens: claudeCached, cacheWriteTokens: Math.round(claudeIn * 0.06), outputTokens: claudeOut, costUsd: claudeCost, unpricedTokens: 0 }] : []),
      ...(geminiIn > 0 ? [{ model: 'gemini-4-neon', turns: Math.max(1, Math.round(3 * m)), tokens: geminiIn + geminiOut, inputTokens: geminiIn, cachedTokens: geminiCached, cacheWriteTokens: Math.round(geminiIn * 0.04), outputTokens: geminiOut, costUsd: geminiCost, unpricedTokens: 0 }] : []),
      ...(gptIn > 0 ? [{ model: 'gpt-6.1-sol', turns: 1, tokens: gptIn + gptOut, inputTokens: gptIn, cachedTokens: gptCached, cacheWriteTokens: 0, outputTokens: gptOut, costUsd: gptCost, unpricedTokens: 0 }] : []),
    ];
    const byFamily = [
      ...(gptIn > 0 ? [{ family: 'gpt' as const, turns: 1, tokens: gptIn + gptOut, inputTokens: gptIn, cachedTokens: gptCached, cacheWriteTokens: 0, outputTokens: gptOut, costUsd: gptCost, unpricedTokens: 0 }] : []),
      ...(claudeIn > 0 ? [{ family: 'claude' as const, turns: Math.max(1, Math.round(2 * m)), tokens: claudeIn + claudeOut, inputTokens: claudeIn, cachedTokens: claudeCached, cacheWriteTokens: Math.round(claudeIn * 0.06), outputTokens: claudeOut, costUsd: claudeCost, unpricedTokens: 0 }] : []),
      ...(geminiIn > 0 ? [{ family: 'gemini' as const, turns: Math.max(1, Math.round(3 * m)), tokens: geminiIn + geminiOut, inputTokens: geminiIn, cachedTokens: geminiCached, cacheWriteTokens: Math.round(geminiIn * 0.04), outputTokens: geminiOut, costUsd: geminiCost, unpricedTokens: 0 }] : []),
    ];
    const totTurns = byModel.reduce((s, r) => s + r.turns, 0);
    const totIn = claudeIn + geminiIn + gptIn;
    const totCached = claudeCached + geminiCached + gptCached;
    const totCw = byModel.reduce((s, r) => s + r.cacheWriteTokens, 0);
    const totOut = claudeOut + geminiOut + gptOut;
    const totCost = Number((claudeCost + geminiCost + gptCost).toFixed(2));
    return {
      key: spec.key,
      start: spec.start,
      end: spec.end,
      ...(spec.partial ? { partial: true } : {}),
      turns: totTurns,
      tokens: totIn + totOut,
      inputTokens: totIn,
      cachedTokens: totCached,
      cacheWriteTokens: totCw,
      outputTokens: totOut,
      costUsd: totCost,
      unpricedTokens: 0,
      byModel,
      byFamily,
    };
  });

  const totTurns = series.reduce((s, b) => s + b.turns, 0);
  const totIn = series.reduce((s, b) => s + b.inputTokens, 0);
  const totCached = series.reduce((s, b) => s + b.cachedTokens, 0);
  const totCw = series.reduce((s, b) => s + b.cacheWriteTokens, 0);
  const totOut = series.reduce((s, b) => s + b.outputTokens, 0);
  const totTokens = totIn + totOut;
  const totCost = Number(series.reduce((s, b) => s + (b.costUsd ?? 0), 0).toFixed(2));

  const sumFamily = (fam: 'gpt' | 'claude' | 'gemini') => {
    const rows = series.flatMap(b => b.byFamily.filter(f => f.family === fam));
    return {
      family: fam,
      turns: rows.reduce((s, r) => s + r.turns, 0),
      tokens: rows.reduce((s, r) => s + r.tokens, 0),
      inputTokens: rows.reduce((s, r) => s + r.inputTokens, 0),
      cachedTokens: rows.reduce((s, r) => s + r.cachedTokens, 0),
      cacheWriteTokens: rows.reduce((s, r) => s + r.cacheWriteTokens, 0),
      outputTokens: rows.reduce((s, r) => s + r.outputTokens, 0),
      costUsd: Number(rows.reduce((s, r) => s + (r.costUsd ?? 0), 0).toFixed(2)),
      lastActivityAt: now.toISOString(),
    };
  };
  const fGpt = sumFamily('gpt');
  const fClaude = sumFamily('claude');
  const fGemini = sumFamily('gemini');

  const rootSelfTok = Math.round(totTokens * 0.34);
  const kid1Tok = Math.round(totTokens * 0.32);
  const kid2Tok = Math.round(totTokens * 0.19);
  const soloTok = Math.max(1000, totTokens - rootSelfTok - kid1Tok - kid2Tok);

  const threadSeries = (share: number) => series
    .filter(b => b.tokens > 0)
    .map(b => ({ key: b.key, tokens: Math.round(b.tokens * share), costUsd: Number(((b.costUsd ?? 0) * share).toFixed(2)), turns: Math.max(1, Math.round(b.turns * share)) }));

  const activity = Array.from({ length: 7 }, (_, d) =>
    Array.from({ length: 24 }, (_, h) => (h >= 10 && h <= 22 ? Math.max(0, ((d + h) % 6) + (h >= 14 && h <= 19 ? 4 : 1)) : 0)),
  );

  return {
    range,
    generatedAt: now.toISOString(),
    activeThreads: 2,
    runningTurns: 1,
    totals: {
      turns: totTurns,
      completed: Math.max(0, totTurns - 2),
      failed: 2,
      interrupted: 0,
      avgDurationMs: deviceIndex === 0 ? 462_000 : 284_000,
      p50DurationMs: deviceIndex === 0 ? 252_000 : 185_000,
      durationSamples: totTurns,
      inputTokens: totIn,
      cachedTokens: totCached,
      cacheWriteTokens: totCw,
      outputTokens: totOut,
      reasoningTokens: Math.round(totOut * 0.28),
      tokens: totTokens,
      costUsd: totCost,
      cacheSavingsUsd: Number((totCost * 2.4).toFixed(2)),
      unpricedTokens: deviceIndex === 0 ? Math.round(totTokens * 0.04) : 0,
      speedTurns: Math.max(2, Math.round(totTurns * 0.4)),
      speedOutputTokens: Math.round(totOut * 0.35),
      speedOutputTimeMs: Math.round((totOut * 0.35) / 76 * 1000),
      firstTokenMsSum: 9600,
      firstTokenRequests: 4,
    },
    daily: dates.map((date, idx) => ({
      date,
      turns: Math.max(1, Math.round(totTurns / dates.length)),
      failed: idx === dates.length - 1 ? 1 : 0,
      tokens: Math.round(totTokens / dates.length),
      costUsd: Number((totCost / dates.length).toFixed(2)),
    })),
    ...(isToday ? {
      hourly: series.map((b, hour) => ({ hour, turns: b.turns, failed: 0, tokens: b.tokens, costUsd: b.costUsd })),
    } : {}),
    byModel: [
      { model: 'gemini-4-neon', turns: fGemini.turns, tokens: fGemini.tokens, inputTokens: fGemini.inputTokens, cachedTokens: fGemini.cachedTokens, cacheWriteTokens: fGemini.cacheWriteTokens, outputTokens: fGemini.outputTokens, reasoningTokens: Math.round(fGemini.outputTokens * 0.3), costUsd: fGemini.costUsd, lastActivityAt: now.toISOString() },
      { model: 'claude-fable-5-2', turns: fClaude.turns, tokens: fClaude.tokens, inputTokens: fClaude.inputTokens, cachedTokens: fClaude.cachedTokens, cacheWriteTokens: fClaude.cacheWriteTokens, outputTokens: fClaude.outputTokens, reasoningTokens: Math.round(fClaude.outputTokens * 0.25), costUsd: fClaude.costUsd, lastActivityAt: now.toISOString() },
      { model: 'gpt-6.1-sol', turns: fGpt.turns, tokens: fGpt.tokens, inputTokens: fGpt.inputTokens, cachedTokens: fGpt.cachedTokens, cacheWriteTokens: 0, outputTokens: fGpt.outputTokens, reasoningTokens: Math.round(fGpt.outputTokens * 0.35), costUsd: fGpt.costUsd, unpricedTokens: deviceIndex === 0 ? Math.round(fGpt.tokens * 0.1) : 0, lastActivityAt: now.toISOString() },
    ],
    byFamily: [fGemini, fClaude, fGpt],
    byAgent: [
      { agent: 'antigravity', turns: fGemini.turns, tokens: fGemini.tokens, inputTokens: fGemini.inputTokens, cachedTokens: fGemini.cachedTokens, outputTokens: fGemini.outputTokens, costUsd: fGemini.costUsd, lastActivityAt: now.toISOString() },
      { agent: 'claude', turns: fClaude.turns, tokens: fClaude.tokens, inputTokens: fClaude.inputTokens, cachedTokens: fClaude.cachedTokens, outputTokens: fClaude.outputTokens, costUsd: fClaude.costUsd, lastActivityAt: now.toISOString() },
      { agent: 'codex', turns: fGpt.turns, tokens: fGpt.tokens, inputTokens: fGpt.inputTokens, cachedTokens: fGpt.cachedTokens, outputTokens: fGpt.outputTokens, costUsd: fGpt.costUsd, lastActivityAt: now.toISOString() },
    ],
    byOrigin: [
      { origin: 'owner', turns: Math.round(totTurns * 0.52), tokens: Math.round(totTokens * 0.52), inputTokens: Math.round(totIn * 0.52), cachedTokens: Math.round(totCached * 0.52), outputTokens: Math.round(totOut * 0.52), costUsd: Number((totCost * 0.52).toFixed(2)), lastActivityAt: now.toISOString() },
      { origin: 'agent', turns: Math.round(totTurns * 0.42), tokens: Math.round(totTokens * 0.42), inputTokens: Math.round(totIn * 0.42), cachedTokens: Math.round(totCached * 0.42), outputTokens: Math.round(totOut * 0.42), costUsd: Number((totCost * 0.42).toFixed(2)), lastActivityAt: now.toISOString() },
      { origin: 'automation', turns: Math.max(1, totTurns - Math.round(totTurns * 0.94)), tokens: Math.round(totTokens * 0.06), inputTokens: Math.round(totIn * 0.06), cachedTokens: Math.round(totCached * 0.06), outputTokens: Math.round(totOut * 0.06), costUsd: Number((totCost * 0.06).toFixed(2)), lastActivityAt: now.toISOString() },
    ],
    byWorkspace: [
      { workspaceId: `ws-main-${deviceIndex}`, label: deviceIndex === 0 ? 'remoteCodex' : 'pockymoe-thread-ui', turns: Math.round(totTurns * 0.8), tokens: Math.round(totTokens * 0.8), inputTokens: Math.round(totIn * 0.8), cachedTokens: Math.round(totCached * 0.8), outputTokens: Math.round(totOut * 0.8), costUsd: Number((totCost * 0.8).toFixed(2)), lastActivityAt: now.toISOString() },
      { workspaceId: `ws-lab-${deviceIndex}`, label: 'docs-and-qa', turns: Math.max(1, totTurns - Math.round(totTurns * 0.8)), tokens: Math.round(totTokens * 0.2), inputTokens: Math.round(totIn * 0.2), cachedTokens: Math.round(totCached * 0.2), outputTokens: Math.round(totOut * 0.2), costUsd: Number((totCost * 0.2).toFixed(2)), lastActivityAt: now.toISOString() },
    ],
    byThread: [
      {
        threadId: `root-${deviceIndex}`,
        title: deviceIndex === 0 ? 'thread ui优化' : '主题包与移动端适配',
        workspaceId: `ws-main-${deviceIndex}`,
        workspaceLabel: deviceIndex === 0 ? 'remoteCodex' : 'pockymoe-thread-ui',
        provider: 'claude',
        agentId: 'claude',
        parentThreadId: null,
        rootThreadId: null,
        lastActivityAt: now.toISOString(),
        turns: Math.max(2, Math.round(totTurns * 0.34)),
        tokens: rootSelfTok,
        inputTokens: Math.round(rootSelfTok * 0.88),
        cachedTokens: Math.round(rootSelfTok * 0.76),
        cacheWriteTokens: Math.round(rootSelfTok * 0.04),
        outputTokens: Math.round(rootSelfTok * 0.12),
        reasoningTokens: Math.round(rootSelfTok * 0.03),
        costUsd: Number((totCost * 0.38).toFixed(2)),
        models: [
          { model: 'claude-fable-5-2', tokens: Math.round(rootSelfTok * 0.82), turns: Math.max(1, Math.round(totTurns * 0.25)) },
          { model: 'gpt-6.1-sol', tokens: Math.round(rootSelfTok * 0.18), turns: 1 },
        ],
        series: threadSeries(0.34),
      },
      {
        threadId: `kid1-${deviceIndex}`,
        title: deviceIndex === 0 ? 'usage-stats' : 'theme-tokens',
        workspaceId: `ws-main-${deviceIndex}`,
        workspaceLabel: deviceIndex === 0 ? 'remoteCodex' : 'pockymoe-thread-ui',
        provider: 'acp',
        agentId: 'antigravity',
        parentThreadId: `root-${deviceIndex}`,
        rootThreadId: `root-${deviceIndex}`,
        lastActivityAt: now.toISOString(),
        turns: Math.max(2, Math.round(totTurns * 0.32)),
        tokens: kid1Tok,
        inputTokens: Math.round(kid1Tok * 0.9),
        cachedTokens: Math.round(kid1Tok * 0.78),
        cacheWriteTokens: Math.round(kid1Tok * 0.03),
        outputTokens: Math.round(kid1Tok * 0.1),
        reasoningTokens: Math.round(kid1Tok * 0.03),
        costUsd: Number((totCost * 0.28).toFixed(2)),
        models: [{ model: 'gemini-4-neon', tokens: kid1Tok, turns: Math.max(2, Math.round(totTurns * 0.32)) }],
        series: threadSeries(0.32),
      },
      {
        threadId: `kid2-${deviceIndex}`,
        title: deviceIndex === 0 ? 'schedules-ui' : 'mobile-sheet-qa',
        workspaceId: `ws-main-${deviceIndex}`,
        workspaceLabel: deviceIndex === 0 ? 'remoteCodex' : 'pockymoe-thread-ui',
        provider: 'codex',
        agentId: 'codex',
        parentThreadId: `root-${deviceIndex}`,
        rootThreadId: `root-${deviceIndex}`,
        lastActivityAt: now.toISOString(),
        turns: Math.max(1, Math.round(totTurns * 0.19)),
        tokens: kid2Tok,
        inputTokens: Math.round(kid2Tok * 0.86),
        cachedTokens: Math.round(kid2Tok * 0.62),
        outputTokens: Math.round(kid2Tok * 0.14),
        costUsd: Number((totCost * 0.18).toFixed(2)),
        models: [{ model: 'gpt-6.1-sol', tokens: kid2Tok, turns: Math.max(1, Math.round(totTurns * 0.19)) }],
        series: threadSeries(0.19),
      },
      {
        threadId: `solo-${deviceIndex}`,
        title: deviceIndex === 0 ? '分析不读内存与构建提速' : '发布流水线排障',
        workspaceId: `ws-lab-${deviceIndex}`,
        workspaceLabel: 'docs-and-qa',
        provider: 'claude',
        agentId: 'claude',
        parentThreadId: null,
        rootThreadId: null,
        lastActivityAt: new Date(now.getTime() - 2 * 3600_000).toISOString(),
        turns: Math.max(1, Math.round(totTurns * 0.15)),
        tokens: soloTok,
        inputTokens: Math.round(soloTok * 0.88),
        cachedTokens: Math.round(soloTok * 0.72),
        outputTokens: Math.round(soloTok * 0.12),
        costUsd: Number((totCost * 0.16).toFixed(2)),
        models: [{ model: 'claude-fable-5-2', tokens: soloTok, turns: Math.max(1, Math.round(totTurns * 0.15)) }],
        series: threadSeries(0.15),
      },
    ],
    longestThreads: [],
    ...(windowMeta ? { window: windowMeta } : {}),
    seriesGranularity: granularity,
    series,
    activity,
    efficiency: [
      { model: 'gemini-4-neon', turns: fGemini.turns, completed: Math.max(0, fGemini.turns - 1), failed: 1, interrupted: 0, durationSamples: fGemini.turns, avgDurationMs: 482_000, p50DurationMs: 360_000, speedTurns: Math.max(1, Math.round(fGemini.turns * 0.5)), speedOutputTokens: 86_000, speedOutputTimeMs: 1_000_000, firstTokenMsSum: 21_600, firstTokenRequests: 4 },
      { model: 'claude-fable-5-2', turns: fClaude.turns, completed: fClaude.turns, failed: 0, interrupted: 0, durationSamples: fClaude.turns, avgDurationMs: 640_000, p50DurationMs: 490_000, speedTurns: Math.max(1, Math.round(fClaude.turns * 0.6)), speedOutputTokens: 124_000, speedOutputTimeMs: 1_000_000, firstTokenMsSum: 9_500, firstTokenRequests: 5 },
      { model: 'gpt-6.1-sol', turns: fGpt.turns, completed: Math.max(0, fGpt.turns - 1), failed: 1, interrupted: 0, durationSamples: fGpt.turns, avgDurationMs: 372_000, p50DurationMs: 310_000, speedTurns: 0, speedOutputTokens: 0, speedOutputTimeMs: 0, firstTokenMsSum: 0, firstTokenRequests: 0 },
    ],
    previous: range === 'all' ? null : {
      turns: Math.max(1, Math.round(totTurns * 0.72)),
      completed: Math.max(1, Math.round(totTurns * 0.68)),
      failed: 1,
      interrupted: 0,
      tokens: Math.round(totTokens * 0.65),
      inputTokens: Math.round(totIn * 0.65),
      cachedTokens: Math.round(totCached * 0.58),
      cacheWriteTokens: Math.round(totCw * 0.6),
      outputTokens: Math.round(totOut * 0.7),
      reasoningTokens: Math.round(totOut * 0.18),
      costUsd: Number((totCost * 0.68).toFixed(2)),
      unpricedTokens: 0,
      usageTurns: Math.max(1, Math.round(totTurns * 0.72)),
      partialUsageTurns: 0,
      durationSamples: Math.max(1, Math.round(totTurns * 0.72)),
      avgDurationMs: 410_000,
      p50DurationMs: 280_000,
      speedTurns: 3,
      speedOutputTokens: 60_000,
      speedOutputTimeMs: 1_000_000,
      byFamily: [
        { family: 'gemini', inputTokens: Math.round(fGemini.inputTokens * 0.7), cachedTokens: Math.round(fGemini.cachedTokens * 0.65), tokens: Math.round(fGemini.tokens * 0.7), costUsd: Number((fGemini.costUsd * 0.7).toFixed(2)) },
        { family: 'claude', inputTokens: Math.round(fClaude.inputTokens * 0.7), cachedTokens: Math.round(fClaude.cachedTokens * 0.72), tokens: Math.round(fClaude.tokens * 0.7), costUsd: Number((fClaude.costUsd * 0.7).toFixed(2)) },
        { family: 'gpt', inputTokens: Math.round(fGpt.inputTokens * 0.7), cachedTokens: Math.round(fGpt.cachedTokens * 0.68), tokens: Math.round(fGpt.tokens * 0.7), costUsd: Number((fGpt.costUsd * 0.7).toFixed(2)) },
      ],
      byModel: [
        { model: 'gemini-4-neon', inputTokens: Math.round(fGemini.inputTokens * 0.7), cachedTokens: Math.round(fGemini.cachedTokens * 0.65), tokens: Math.round(fGemini.tokens * 0.7), costUsd: Number((fGemini.costUsd * 0.7).toFixed(2)) },
        { model: 'claude-fable-5-2', inputTokens: Math.round(fClaude.inputTokens * 0.7), cachedTokens: Math.round(fClaude.cachedTokens * 0.72), tokens: Math.round(fClaude.tokens * 0.7), costUsd: Number((fClaude.costUsd * 0.7).toFixed(2)) },
        { model: 'gpt-6.1-sol', inputTokens: Math.round(fGpt.inputTokens * 0.7), cachedTokens: Math.round(fGpt.cachedTokens * 0.68), tokens: Math.round(fGpt.tokens * 0.7), costUsd: Number((fGpt.costUsd * 0.7).toFixed(2)) },
      ],
    },
  };
}

async function seedRichFleet(
  page: Page,
  pack: string,
  dark: boolean,
  options: { holdStats?: boolean; initialRange?: StatsRange } = {},
) {
  await page.clock.setFixedTime(new Date(FIXED_NOW_ISO));
  const devices = [
    { id: 'dev-0', ownerUserId: richAccount.id, name: 'Ubuntu Workstation', connected: true, lastHeartbeatAt: FIXED_NOW_ISO },
    { id: 'dev-1', ownerUserId: richAccount.id, name: 'MacBook Pro', connected: true, lastHeartbeatAt: FIXED_NOW_ISO },
    { id: 'dev-2', ownerUserId: richAccount.id, name: 'Legacy Box', connected: true, lastHeartbeatAt: FIXED_NOW_ISO },
  ];
  const pendingResolvers: { deviceId: string; range: StatsRange; release: () => void }[] = [];
  const releasedDevices = new Set<string>();
  let allReleased = false;

  await page.addInitScript(({ pack, dark }) => {
    localStorage.setItem('remote-codex-theme-mode', dark ? 'dark' : 'light');
    localStorage.setItem('pockymoe-theme-preset', pack);
    localStorage.setItem('remote-codex.locale', 'zh-CN');
    for (const acc of ['relay:usage-rich', 'local:Alex', 'local:owner']) {
      localStorage.setItem(`pockymoe.onboarding.v1:${JSON.stringify([location.origin, acc])}`, JSON.stringify({ welcomeDismissed: true, completed: [], resume: {} }));
    }
    const url = new URL(location.href);
    url.searchParams.set('desktopMockHost', '1');
    history.replaceState(null, '', url);
  }, { pack, dark });

  await page.routeWebSocket(/^ws:\/\/127\.0\.0\.1:\d+\/\?token=/, socket => socket.onMessage(() => undefined));
  await page.route('**/src/components/AccountSessionGate.tsx*', route => route.fulfill({ contentType: 'application/javascript', body: 'export function AccountSessionGate({children}) { return children; }' }));
  await page.route('**/api/auth/session', route => route.fulfill({ json: { authenticated: true, authRequired: false, username: 'Alex', mode: 'local' } }));
  await page.route('**/api/config/runtime', route => route.fulfill({ json: { defaultBackend: 'acp' } }));
  await page.route('**/relay/auth/session', route => route.fulfill({ json: { authenticated: true, user: richAccount } }));
  await page.route('**/relay/portal', route => route.fulfill({ json: { user: richAccount, devices, sharedWithMe: [], sharedByMe: [] } }));
  await page.route('**/relay/devices/*/healthz', route => {
    const isLegacy = route.request().url().includes('/dev-2/');
    return route.fulfill({ json: { version: isLegacy ? '0.13.40' : '0.14.11', capabilities: { statsSummary: true } } });
  });
  await page.route('**/relay/devices/*/presence', route => route.fulfill({ json: { connected: true } }));
  await page.route('**/relay/devices/*/api/**', async route => {
    const url = new URL(route.request().url());
    const deviceId = url.pathname.split('/')[3]!;
    const idx = Number(deviceId.split('-').at(-1));
    if (url.pathname.endsWith('/transport/key')) { await route.fulfill({ status: 404, json: { code: 'not_found' } }); return; }
    if (url.pathname.endsWith('/stats/summary')) {
      const range = (url.searchParams.get('range') ?? 'today') as StatsRange;
      if (options.holdStats && !allReleased && !releasedDevices.has(deviceId)) {
        await new Promise<void>(resolve => {
          pendingResolvers.push({ deviceId, range, release: resolve });
        });
      }
      // Legacy Box (0.13.40) only accepts calendar ranges (today/7d/30d/all) and rejects rolling/custom windows.
      if (idx === 2 && (range === '1h' || range === '24h' || range === 'custom')) {
        await route.fulfill({ status: 400, json: { code: 'bad_request', message: 'range must be today, 7d, 30d or all' } });
        return;
      }
      await route.fulfill({
        json: richSummary(range, idx, url.searchParams.get('start'), url.searchParams.get('end')),
      });
      return;
    }
    if (url.pathname.endsWith('/management/supervisor')) { await route.fulfill({ json: { runningVersion: idx === 2 ? '0.13.40' : '0.14.11', installedVersion: '0.14.11', latestVersion: '0.14.11', canUpdate: false } }); return; }
    if (url.pathname.endsWith('/config/runtime')) { await route.fulfill({ json: { appName: 'pockymoe', appVersion: '0.14.11', mode: 'relay', environment: 'production', host: '127.0.0.1', port: 45679, workspaceRoot: '/fixture', defaultBackend: 'acp' } }); return; }
    if (url.pathname.endsWith('/device/metrics')) { await route.fulfill({ json: hardware(idx) }); return; }
    if (url.pathname.endsWith('/api/workspaces')) { await route.fulfill({ json: [{ id: `ws-main-${idx}`, hostId: 'host', absPath: '/fixture', label: idx === 0 ? 'remoteCodex' : 'pockymoe-thread-ui', isFavorite: true, createdAt: FIXED_NOW_ISO, lastOpenedAt: null }] }); return; }
    if (url.pathname.endsWith('/api/threads')) { await route.fulfill({ json: [] }); return; }
    if (url.pathname.endsWith('/thread-activity')) { await route.fulfill({ json: { since: new Date(FIXED_NOW_MS - 86_400_000).toISOString(), hours: 24, threads: [] } }); return; }
    await route.fulfill({ json: {} });
  });
  await page.route('**/api/plugins*', route => route.fulfill({ json: [] }));
  await page.routeWebSocket(/\/relay\/devices\/.*\/ws/, socket => socket.onMessage(() => undefined));

  const query = options.initialRange ? `?desktopMockHost=1&range=${options.initialRange}` : '?desktopMockHost=1';
  await page.goto(`/desktop/devices${query}`);
  await expect(page.getByTestId('desktop-devices')).toBeVisible();

  return {
    releaseDevices(filter: (entry: { deviceId: string; range: StatsRange }) => boolean) {
      for (let i = pendingResolvers.length - 1; i >= 0; i--) {
        const entry = pendingResolvers[i]!;
        if (filter(entry)) {
          releasedDevices.add(entry.deviceId);
          pendingResolvers.splice(i, 1);
          entry.release();
        }
      }
    },
    releaseAll() {
      allReleased = true;
      while (pendingResolvers.length) pendingResolvers.pop()!.release();
    },
  };
}

for (const pack of ['classic', 'plum-pocket', 'terminal']) for (const dark of [false, true]) for (const width of [1440, 390]) {
  test(`usage statistics ${pack} ${dark ? 'dark' : 'light'} ${width}`, async ({ page }) => {
    await page.setViewportSize({ width, height: 1100 });
    await seed(page, pack, dark, false, false, true, true);
    await expect(page.locator('.pd-device-card')).toHaveCount(12);
    // A narrow page lists its devices first and folds the statistics below them (issue #115).
    if (width < 640) await page.locator('details.pd-stats-fold > summary').click();
    const captions = page.locator('.pd-chart-excluded');
    await expect(captions).toHaveCount(2);
    await expect(captions.first()).toContainText('1 台设备版本较旧，未计入');
    await expect(page.getByRole('group', { name: '今日每小时轮数，按设备堆叠', exact: true })).toBeVisible();
    await expect(page.getByRole('group', { name: '今日每小时 tokens', exact: true }).locator('[data-chart-bar]')).toHaveCount(24);
    await expect(page.locator('.pd-longest')).toHaveCount(0);
    const table = page.locator('.pd-account-models .pd-usage-table');
    await expect(table.locator('tfoot td').first()).toHaveText('218');
    await expect(table.getByRole('rowheader', { name: 'grok-4.7', exact: true })).toHaveCount(1);
    await expect(table.getByRole('rowheader', { name: '系统生成', exact: true })).toBeVisible();
    await expect(table).not.toContainText('remote-codex');
    await page.locator('.pd-account-models').scrollIntoViewIfNeeded();
    await page.screenshot({ path: `${evidence}/${pack}-${dark ? 'dark' : 'light'}-${width}-account.png` });
    const row = page.locator('.pd-usage-device-row').filter({ hasText: 'MacBook Pro' });
    await row.scrollIntoViewIfNeeded();
    const before = (await row.boundingBox())!.y;
    await row.locator('b').click();
    await expect(row).toHaveAttribute('aria-expanded', 'true');
    expect(Math.abs((await row.boundingBox())!.y - before)).toBeLessThanOrEqual(1);
    const details = row.locator('..').locator('.pd-device-details');
    await expect(details.getByRole('heading', { name: '模型', exact: true })).toHaveCount(0);
    await expect(details.getByRole('columnheader', { name: '模型', exact: true })).toHaveCount(1);
    await expect(details.getByRole('heading', { name: '工作区', exact: true })).toBeVisible();
    await expect(details.getByRole('rowheader', { name: 'grok-4.7', exact: true })).toHaveCount(1);
    expect(await details.evaluate(el => el.scrollWidth <= el.clientWidth + 1)).toBe(true);
    const rightEdges = await details.locator('.pd-device-models tbody td:last-child .pd-usage-number > span:first-child').evaluateAll(elements => elements.map(el => el.getBoundingClientRect().right));
    expect(Math.max(...rightEdges) - Math.min(...rightEdges)).toBeLessThanOrEqual(1);
    await details.screenshot({ path: `${evidence}/${pack}-${dark ? 'dark' : 'light'}-${width}-models.png` });
    const expandedTop = (await row.boundingBox())!.y;
    await row.click();
    await expect(row).toHaveAttribute('aria-expanded', 'false');
    expect(Math.abs((await row.boundingBox())!.y - expandedTop)).toBeLessThanOrEqual(1);
    await page.getByRole('button', { name: '按费用', exact: true }).click();
    await expect(captions).toHaveCount(2);
    await expect(page.getByRole('group', { name: '今日每小时估算费用', exact: true }).locator('[data-chart-bar]')).toHaveCount(24);
    await page.locator('.pd-statistics').scrollIntoViewIfNeeded();
    await page.locator('.pd-statistics').screenshot({ path: `${evidence}/${pack}-${dark ? 'dark' : 'light'}-${width}-charts.png` });
    await page.getByRole('button', { name: '7 天', exact: true }).click();
    await expect(table.locator('tfoot td').first()).toHaveText('2436');
    await expect(page.locator('.pd-legend span')).toHaveCount(12);
    const colors = await page.locator('.pd-legend i').evaluateAll(elements => elements.map(el => getComputedStyle(el).backgroundColor));
    expect(new Set(colors).size).toBe(12);
    await page.locator('.pd-statistics').scrollIntoViewIfNeeded();
    await page.locator('.pd-statistics').screenshot({ path: `${evidence}/${pack}-${dark ? 'dark' : 'light'}-${width}-palette.png` });
    expect(await page.locator('.pd-page').evaluate(el => el.scrollWidth <= el.clientWidth + 1)).toBe(true);
  });
}

test('loading state shows skeletons and determinate progress bar while slow devices answer', async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 860 });
  const gate = await seedRichFleet(page, 'classic', true, { holdStats: true });
  await expect(page.getByTestId('usage-skeleton')).toBeVisible();
  await expect(page.getByTestId('usage-charts-skeleton')).toBeVisible();
  await expect(page.getByRole('progressbar', { name: '正在读取设备统计' })).toBeVisible();
  await expect(page.locator('.pd-reading-status')).toContainText('正在读取 3 台设备 · 已返回 0 台');
  await page.locator('.pd-account-usage').scrollIntoViewIfNeeded();
  await page.screenshot({ path: `${shotsDir}/loading-classic-dark-1280.png` });

  // Release 2 devices while holding the slow 3rd device: answered devices appear at once.
  gate.releaseDevices(entry => entry.deviceId !== 'dev-1');
  await expect(page.getByTestId('usage-kpis')).toBeVisible();
  await expect(page.locator('.pd-reading-status')).toContainText('正在读取 3 台设备 · 已返回 2 台');

  // Release remaining slow device: loading bar disappears.
  gate.releaseAll();
  await expect(page.getByRole('progressbar', { name: '正在读取设备统计' })).toHaveCount(0);
  await expect(page.getByTestId('usage-trends')).toBeVisible();
});

for (const pack of ['classic', 'plum-pocket', 'terminal']) for (const dark of [false, true]) {
  test(`rich usage suite ${pack} ${dark ? 'dark' : 'light'} desktop and phone`, async ({ page }) => {
    const tag = `${pack}-${dark ? 'dark' : 'light'}`;
    await page.setViewportSize({ width: 1280, height: 860 });
    await seedRichFleet(page, pack, dark, { initialRange: '7d' });
    await expect(page.getByTestId('usage-kpis')).toBeVisible();
    await expect(page.getByTestId('usage-trends')).toBeVisible();

    // 1. KPIs + Model breakdown (default)
    await page.locator('.pd-account-usage').scrollIntoViewIfNeeded();
    if (pack === 'classic' && dark) {
      await page.screenshot({ path: `${shotsDir}/${tag}-1280-group-model.png` });
    }

    // 2. Thread breakdown expanded + inline detail card + single top-level mixed fleet notice naming Legacy Box
    const groupBar = page.locator('.pd-breakdown').getByRole('group', { name: '分组', exact: true });
    await groupBar.getByRole('button', { name: '线程', exact: true }).click();
    await expect(page.locator('.pd-fleet-notice')).toHaveCount(1);
    await expect(page.getByTestId('fleet-old-devices-notice')).toContainText('Legacy Box');
    // Every thread row keeps its meta + up to 3 model chips on ONE single non-wrapping line (strictly 2 lines tall).
    const firstRowSubLine = page.locator('.pd-thread-row .pd-thread-sub-line').first();
    const chipTops = await firstRowSubLine.locator('.pd-model-chip').evaluateAll(els => els.map(el => Math.round(el.getBoundingClientRect().top)));
    expect(chipTops.length).toBeGreaterThanOrEqual(2);
    expect(Math.max(...chipTops) - Math.min(...chipTops)).toBeLessThanOrEqual(2);
    const metaTop = await firstRowSubLine.locator('.pd-thread-meta').evaluate(el => Math.round(el.getBoundingClientRect().top));
    expect(Math.abs(chipTops[0]! - metaTop)).toBeLessThanOrEqual(3);
    await page.getByRole('button', { name: '展开子线程' }).first().click();
    await expect(page.getByText('usage-stats')).toBeVisible();
    await page.getByRole('rowheader', { name: 'thread ui优化' }).locator('..').locator('td.pd-col-turns').click();
    await expect(page.getByTestId('thread-detail-card')).toBeVisible();
    await page.locator('.pd-account-usage').scrollIntoViewIfNeeded();
    await page.screenshot({ path: `${shotsDir}/${tag}-1280-threads-expanded.png` });

    // Spot-check all other groupings in classic-dark
    if (pack === 'classic' && dark) {
      for (const [label, slug] of [['工作区', 'workspace'], ['设备', 'device'], ['智能体', 'agent'], ['渠道', 'family'], ['来源', 'origin']] as const) {
        await groupBar.getByRole('button', { name: label, exact: true }).click();
        await expect(page.locator('.pd-breakdown-table tbody tr').first()).toBeVisible();
        await page.screenshot({ path: `${shotsDir}/${tag}-1280-group-${slug}.png` });
      }
      await groupBar.getByRole('button', { name: '线程', exact: true }).click();
    }

    // 3. Usage Map (nested delegates + ranked side list + hover readout)
    await page.getByRole('group', { name: '视图', exact: true }).getByRole('button', { name: '地图', exact: true }).click();
    await expect(page.getByTestId('usage-map')).toBeVisible();
    await expect(page.getByTestId('usage-map-group').first()).toBeVisible();
    await page.locator('.pd-ranked-row').first().hover();
    await expect(page.getByTestId('usage-map-readout')).toContainText('%');
    await page.locator('.pd-map-layout').scrollIntoViewIfNeeded();
    await page.screenshot({ path: `${shotsDir}/${tag}-1280-map.png` });

    // Switch back to Table before checking Trends
    await page.getByRole('group', { name: '视图', exact: true }).getByRole('button', { name: '表格', exact: true }).click();

    // 4. Trends: stacked bars + heatmap + cache hit curve with visible gap + efficiency table
    const trendPanel = page.getByTestId('trend-stacked-panel');
    await trendPanel.scrollIntoViewIfNeeded();
    // Verify legend order matches first active bar's bottom-to-top segment order.
    const legendIds = await page.getByTestId('trend-stacked-legend').locator('[data-legend-id]').evaluateAll(els => els.map(e => e.getAttribute('data-legend-id')));
    const firstBarSegIds = await trendPanel.locator('svg g[tabindex]').first().locator('[data-trend-segment]').evaluateAll(els => els.map(e => e.getAttribute('data-trend-segment')));
    expect(firstBarSegIds).toEqual(legendIds.filter(id => firstBarSegIds.includes(id)));
    await page.screenshot({ path: `${shotsDir}/${tag}-1280-trends-top.png` });

    const cachePanel = page.getByTestId('cache-hit-panel');
    await cachePanel.scrollIntoViewIfNeeded();
    // Verify Claude line is split into 2 segments across the zero-input gap day!
    await expect(cachePanel.locator('[data-cache-series="claude"]')).toHaveAttribute('data-segment-count', '2');
    // Hover the gap bucket (index 3) to capture crosshair & "无输入" readout.
    await cachePanel.locator('svg rect[role="button"]').nth(3).hover();
    await expect(page.getByTestId('cache-crosshair')).toBeAttached();
    await expect(page.getByTestId('cache-hit-readout')).toContainText('无输入');
    await page.screenshot({ path: `${shotsDir}/${tag}-1280-cache-gap.png` });

    const effPanel = page.getByTestId('efficiency-panel');
    await effPanel.scrollIntoViewIfNeeded();
    await expect(effPanel).toContainText('tok/s');
    await page.screenshot({ path: `${shotsDir}/${tag}-1280-efficiency.png` });

    // Zero horizontal overflow on desktop
    expect(await page.locator('.pd-page').evaluate(el => el.scrollWidth <= el.clientWidth + 1)).toBe(true);

    // 5. Phone width 390x844
    await page.setViewportSize({ width: 390, height: 844 });
    const fold = page.locator('details.pd-stats-fold > summary');
    if (await fold.isVisible()) await fold.click();
    await expect(page.getByTestId('usage-kpis')).toBeVisible();
    await page.locator('.pd-account-usage').scrollIntoViewIfNeeded();
    await page.screenshot({ path: `${shotsDir}/${tag}-390-phone-table.png` });

    await page.getByRole('group', { name: '视图', exact: true }).getByRole('button', { name: '地图', exact: true }).click();
    await expect(page.locator('.pd-map-stage')).toBeHidden();
    await expect(page.locator('.pd-map-ranked')).toBeVisible();
    await page.locator('.pd-map-layout').scrollIntoViewIfNeeded();
    await page.screenshot({ path: `${shotsDir}/${tag}-390-phone-map.png` });

    await cachePanel.scrollIntoViewIfNeeded();
    await page.screenshot({ path: `${shotsDir}/${tag}-390-phone-cache.png` });

    // Zero horizontal overflow on phone!
    expect(await page.locator('.pd-page').evaluate(el => el.scrollWidth <= el.clientWidth + 1)).toBe(true);
  });
}

test('category colours persist across range, metric and device filters', async ({ page }) => {
  await seed(page, 'classic', false, false, false, true, true);
  const row = page.locator('.pd-usage-device-row').filter({ hasText: 'MacBook Pro' });
  const model = page.locator('.pd-account-models .pd-usage-table').getByRole('rowheader', { name: 'gpt-6.1-sol', exact: true });
  const deviceColor = await row.locator('.pd-horizontal-track i').evaluate(el => getComputedStyle(el).backgroundColor);
  const modelColor = await model.locator('i').evaluate(el => getComputedStyle(el).backgroundColor);
  await page.getByRole('button', { name: '7 天', exact: true }).click();
  await page.getByRole('button', { name: '按费用', exact: true }).click();
  await expect.poll(() => row.locator('.pd-horizontal-track i').evaluate(el => getComputedStyle(el).backgroundColor)).toBe(deviceColor);
  await expect.poll(() => model.locator('i').evaluate(el => getComputedStyle(el).backgroundColor)).toBe(modelColor);
  await page.getByRole('combobox', { name: '统计范围', exact: true }).click();
  await page.getByRole('option', { name: 'MacBook Pro', exact: true }).click();
  await expect(page.locator('.pd-device-card')).toHaveCount(1);
  await expect.poll(() => row.locator('.pd-horizontal-track i').evaluate(el => getComputedStyle(el).backgroundColor)).toBe(deviceColor);
  await expect.poll(() => model.locator('i').evaluate(el => getComputedStyle(el).backgroundColor)).toBe(modelColor);
});

test('rolling windows: 1h, 24h, 7d, 30d, all, custom, persistence, and old-device fallback', async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 860 });
  await seedRichFleet(page, 'classic', true);
  await expect(page.getByTestId('usage-kpis')).toBeVisible();
  await expect(page.getByTestId('usage-trends')).toBeVisible();

  const rangeBar = page.getByRole('group', { name: '统计时间范围', exact: true });
  const trendPanel = page.getByTestId('trend-stacked-panel');
  const bars = trendPanel.locator('svg g[tabindex]');

  // 1. Default window is rolling 24h (even at 00:07 right after midnight, 24 hourly buckets stay populated).
  await expect(rangeBar.getByRole('button', { name: '24 小时', exact: true })).toHaveAttribute('aria-pressed', 'true');
  await expect(bars).toHaveCount(24);
  await expect(bars.last()).toHaveAttribute('data-partial-bucket', 'true');
  await expect(trendPanel.locator('.pd-partial-bar-outline')).toHaveCount(1);
  await expect(trendPanel.locator('svg text.pd-axis-label.is-now')).toContainText('现在');
  await expect(trendPanel.locator('svg text.pd-axis-label.is-now')).toContainText('11/30');
  // 24h uses the single-row intensity strip (24 cells, no 7x24 weekday grid).
  await expect(page.getByTestId('activity-strip')).toBeVisible();
  await expect(page.getByTestId('activity-strip').locator('.pd-strip-cell')).toHaveCount(24);
  await expect(page.locator('.pd-heatmap-grid')).toHaveCount(0);
  // Single top-level notice combining older-schema + range-fallback for Legacy Box.
  await expect(page.locator('.pd-fleet-notice')).toHaveCount(1);
  await expect(page.getByTestId('fleet-range-fallback-note')).toContainText('Legacy Box');
  await expect(page.getByTestId('fleet-range-fallback-note')).toContainText('今天');

  // 2. Switch to rolling 1h -> 12 five-minute buckets crossing midnight + 12-cell strip + browser persistence.
  await rangeBar.getByRole('button', { name: '1 小时', exact: true }).click();
  await expect(rangeBar.getByRole('button', { name: '1 小时', exact: true })).toHaveAttribute('aria-pressed', 'true');
  await expect(bars).toHaveCount(12);
  await expect(bars.last()).toHaveAttribute('data-partial-bucket', 'true');
  await expect(trendPanel.locator('svg text.pd-axis-label.is-now')).toContainText('现在');
  await expect(page.getByTestId('activity-strip').locator('.pd-strip-cell')).toHaveCount(12);
  await expect(page.getByTestId('fleet-range-fallback-note')).toContainText('过去 1 小时');
  await expect(page.getByTestId('fleet-range-fallback-note')).toContainText('Legacy Box');

  // Navigating back without ?range= restores 1h from localStorage.
  await page.goto('/desktop/devices?desktopMockHost=1');
  await expect(page.getByTestId('usage-trends')).toBeVisible();
  await expect(rangeBar.getByRole('button', { name: '1 小时', exact: true })).toHaveAttribute('aria-pressed', 'true');
  await expect(bars).toHaveCount(12);

  // 3. Switch to rolling 7d -> 28 six-hour buckets + full 7x24 weekday heatmap, no range-fallback note.
  await rangeBar.getByRole('button', { name: '7 天', exact: true }).click();
  await expect(bars).toHaveCount(28);
  await expect(bars.last()).toHaveAttribute('data-partial-bucket', 'true');
  await expect(trendPanel.locator('svg text.pd-axis-label.is-now')).toContainText('现在');
  await expect(page.locator('.pd-heatmap-grid')).toBeVisible();
  await expect(page.locator('.pd-heatmap-grid .pd-heatmap-cell')).toHaveCount(168);
  await expect(page.getByTestId('activity-strip')).toHaveCount(0);
  await expect(page.getByTestId('fleet-range-fallback-note')).toHaveCount(0);
  await expect(page.locator('.pd-fleet-notice')).toHaveCount(1);

  // 4. Switch to 30d and all.
  await rangeBar.getByRole('button', { name: '30 天', exact: true }).click();
  await expect(bars).toHaveCount(30);
  await expect(page.locator('.pd-heatmap-grid')).toBeVisible();

  await rangeBar.getByRole('button', { name: '全部', exact: true }).click();
  await expect(bars).toHaveCount(14);
  await expect(page.locator('.pd-heatmap-grid')).toBeVisible();

  // 5. Custom window dialog: validation (2 minutes rejected) + valid 6 hours applied & persisted.
  await rangeBar.getByRole('button', { name: '自定义…', exact: true }).click();
  const popover = page.getByTestId('custom-window-popover');
  await expect(popover).toBeVisible();
  const durationInput = popover.getByRole('spinbutton', { name: '窗口时长', exact: true });
  await durationInput.fill('2');
  await popover.getByRole('combobox', { name: '单位', exact: true }).click();
  await page.getByRole('option', { name: '分钟', exact: true }).click();
  await expect(popover.getByRole('alert')).toBeVisible();
  await expect(popover.getByRole('button', { name: '应用', exact: true })).toBeDisabled();

  await durationInput.fill('6');
  await popover.getByRole('combobox', { name: '单位', exact: true }).click();
  await page.getByRole('option', { name: '小时', exact: true }).click();
  await expect(popover.getByRole('button', { name: '应用', exact: true })).toBeEnabled();
  await popover.getByRole('button', { name: '应用', exact: true }).click();
  await expect(popover).toHaveCount(0);

  await expect(rangeBar.getByRole('button', { name: '6 小时', exact: true })).toHaveAttribute('aria-pressed', 'true');
  await expect(bars).toHaveCount(6);
  await expect(page.getByTestId('activity-strip').locator('.pd-strip-cell')).toHaveCount(6);
  await expect(page.getByTestId('fleet-range-fallback-note')).toContainText('Legacy Box');

  // Persists custom 6h window across a clean visit without URL query params.
  await page.goto('/desktop/devices?desktopMockHost=1');
  await expect(page.getByTestId('usage-trends')).toBeVisible();
  await expect(rangeBar.getByRole('button', { name: '6 小时', exact: true })).toHaveAttribute('aria-pressed', 'true');
  await expect(bars).toHaveCount(6);
});

for (const pack of ['classic', 'plum-pocket', 'terminal']) for (const dark of [false, true]) {
  test(`rolling windows visual ${pack} ${dark ? 'dark' : 'light'} 1h 24h 7d desktop and phone`, async ({ page }) => {
    const tag = `${pack}-${dark ? 'dark' : 'light'}`;
    await page.setViewportSize({ width: 1280, height: 860 });
    await seedRichFleet(page, pack, dark);
    await expect(page.getByTestId('usage-trends')).toBeVisible();

    const rangeBar = page.getByRole('group', { name: '统计时间范围', exact: true });
    const trendPanel = page.getByTestId('trend-stacked-panel');
    const bars = trendPanel.locator('svg g[tabindex]');
    const waitSettled = async () => {
      await expect(page.getByRole('progressbar', { name: '正在读取设备统计' })).toHaveCount(0);
    };

    // Desktop 24h (default, right after midnight 00:07 EST)
    await expect(bars).toHaveCount(24);
    await waitSettled();
    await page.locator('.pd-page-header').scrollIntoViewIfNeeded();
    await page.screenshot({ path: `${windowShotsDir}/${tag}-1280-24h-top.png` });
    await trendPanel.scrollIntoViewIfNeeded();
    await page.screenshot({ path: `${windowShotsDir}/${tag}-1280-24h-trends.png` });
    expect(await page.locator('.pd-page').evaluate(el => el.scrollWidth <= el.clientWidth + 1)).toBe(true);

    // Desktop 1h (12 x 5m buckets crossing midnight)
    await page.locator('.pd-page-header').scrollIntoViewIfNeeded();
    await rangeBar.getByRole('button', { name: '1 小时', exact: true }).click();
    await expect(bars).toHaveCount(12);
    await waitSettled();
    await trendPanel.scrollIntoViewIfNeeded();
    await page.screenshot({ path: `${windowShotsDir}/${tag}-1280-1h-trends.png` });
    expect(await page.locator('.pd-page').evaluate(el => el.scrollWidth <= el.clientWidth + 1)).toBe(true);

    // Desktop 7d (28 x 6h buckets + 7x24 heatmap)
    await page.locator('.pd-page-header').scrollIntoViewIfNeeded();
    await rangeBar.getByRole('button', { name: '7 天', exact: true }).click();
    await expect(bars).toHaveCount(28);
    await waitSettled();
    await trendPanel.scrollIntoViewIfNeeded();
    await page.screenshot({ path: `${windowShotsDir}/${tag}-1280-7d-trends.png` });
    expect(await page.locator('.pd-page').evaluate(el => el.scrollWidth <= el.clientWidth + 1)).toBe(true);

    // Phone 390x844 across 1h, 24h, 7d
    await page.setViewportSize({ width: 390, height: 844 });
    const fold = page.locator('details.pd-stats-fold > summary');
    if (await fold.isVisible()) await fold.click();
    await expect(trendPanel).toBeVisible();
    await waitSettled();

    // Phone 7d
    await trendPanel.scrollIntoViewIfNeeded();
    await page.screenshot({ path: `${windowShotsDir}/${tag}-390-7d-trends.png` });
    expect(await page.locator('.pd-page').evaluate(el => el.scrollWidth <= el.clientWidth + 1)).toBe(true);

    // Phone 24h
    await rangeBar.scrollIntoViewIfNeeded();
    await rangeBar.getByRole('button', { name: '24 小时', exact: true }).click();
    await expect(bars).toHaveCount(24);
    await waitSettled();
    await page.locator('.pd-stats-toolbar').scrollIntoViewIfNeeded();
    await page.screenshot({ path: `${windowShotsDir}/${tag}-390-24h-top.png` });
    await trendPanel.scrollIntoViewIfNeeded();
    await page.screenshot({ path: `${windowShotsDir}/${tag}-390-24h-trends.png` });
    expect(await page.locator('.pd-page').evaluate(el => el.scrollWidth <= el.clientWidth + 1)).toBe(true);

    // Phone 1h
    await rangeBar.scrollIntoViewIfNeeded();
    await rangeBar.getByRole('button', { name: '1 小时', exact: true }).click();
    await expect(bars).toHaveCount(12);
    await waitSettled();
    await trendPanel.scrollIntoViewIfNeeded();
    await page.screenshot({ path: `${windowShotsDir}/${tag}-390-1h-trends.png` });
    expect(await page.locator('.pd-page').evaluate(el => el.scrollWidth <= el.clientWidth + 1)).toBe(true);
  });
}
