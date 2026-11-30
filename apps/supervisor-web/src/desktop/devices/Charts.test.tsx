import { fireEvent, render, screen } from '@testing-library/react';
import { afterEach, expect, it } from 'vitest';
import { setLocale } from '@pockymoe/thread-ui/i18n';
import { ExcludedDevices } from './Charts';
import { UsageTrends } from './UsageTrends';
import { UsageColors } from './UsageColors';
import type { StatsSummary } from './model';
import type { DesktopIndex } from '../data/types';
import type { UsageSource } from './usage';

afterEach(() => {
  window.sessionStorage.clear();
  setLocale('en', false);
});

const emptyIndex: DesktopIndex = {
  accountId: 'a',
  devices: [],
  workspaces: [],
  threads: [],
  activity: {},
  extras: {},
  pulseKeys: [],
  hydrated: true,
  refreshing: false,
  error: null,
};

function makeTrendSummary(): StatsSummary {
  return {
    range: '7d',
    generatedAt: '2026-11-29T20:00:00Z',
    activeThreads: 0,
    runningTurns: 0,
    totals: {
      turns: 10,
      completed: 9,
      failed: 1,
      interrupted: 0,
      avgDurationMs: 60000,
      p50DurationMs: 50000,
      durationSamples: 10,
      inputTokens: 10000,
      cachedTokens: 8000,
      outputTokens: 2000,
      tokens: 12000,
      costUsd: 6,
      speedTurns: 4,
      speedOutputTokens: 2000,
      speedOutputTimeMs: 25000,
    },
    daily: [],
    byModel: [
      { model: 'claude-fable-5-2', turns: 6, tokens: 7000, inputTokens: 6000, cachedTokens: 5400, outputTokens: 1000, costUsd: 4 },
      { model: 'gemini-4-neon', turns: 4, tokens: 5000, inputTokens: 4000, cachedTokens: 2600, outputTokens: 1000, costUsd: 2 },
    ],
    byWorkspace: [],
    longestThreads: [],
    byThread: [
      {
        threadId: 't1',
        title: 'Main polish',
        workspaceId: 'w1',
        workspaceLabel: 'remoteCodex',
        provider: 'claude',
        agentId: 'claude',
        parentThreadId: null,
        rootThreadId: null,
        lastActivityAt: '2026-11-29T19:00:00Z',
        turns: 6,
        tokens: 7000,
        inputTokens: 6000,
        cachedTokens: 5400,
        outputTokens: 1000,
        costUsd: 4,
        models: [{ model: 'claude-fable-5-2', tokens: 7000, turns: 6 }],
        series: [
          { key: '2026-11-25', tokens: 2000, costUsd: 1, turns: 2 },
          { key: '2026-11-26', tokens: 2000, costUsd: 1, turns: 2 },
          { key: '2026-11-28', tokens: 3000, costUsd: 2, turns: 2 },
        ],
      },
    ],
    seriesGranularity: 'day',
    series: [
      {
        key: '2026-11-25', turns: 2, tokens: 3000, inputTokens: 2500, cachedTokens: 2000, cacheWriteTokens: 0, outputTokens: 500, costUsd: 1.5, unpricedTokens: 0,
        byModel: [{ model: 'claude-fable-5-2', turns: 2, tokens: 3000, inputTokens: 2500, cachedTokens: 2000, cacheWriteTokens: 0, outputTokens: 500, costUsd: 1.5, unpricedTokens: 0 }],
        byFamily: [{ family: 'claude', turns: 2, tokens: 3000, inputTokens: 2500, cachedTokens: 2000, cacheWriteTokens: 0, outputTokens: 500, costUsd: 1.5, unpricedTokens: 0 }],
      },
      {
        key: '2026-11-26', turns: 2, tokens: 3000, inputTokens: 2500, cachedTokens: 2250, cacheWriteTokens: 0, outputTokens: 500, costUsd: 1.5, unpricedTokens: 0,
        byModel: [{ model: 'claude-fable-5-2', turns: 2, tokens: 3000, inputTokens: 2500, cachedTokens: 2250, cacheWriteTokens: 0, outputTokens: 500, costUsd: 1.5, unpricedTokens: 0 }],
        byFamily: [{ family: 'claude', turns: 2, tokens: 3000, inputTokens: 2500, cachedTokens: 2250, cacheWriteTokens: 0, outputTokens: 500, costUsd: 1.5, unpricedTokens: 0 }],
      },
      {
        // Zero-input gap day for Claude (Gemini has usage only).
        key: '2026-11-27', turns: 2, tokens: 2500, inputTokens: 2000, cachedTokens: 1200, cacheWriteTokens: 0, outputTokens: 500, costUsd: 1, unpricedTokens: 0,
        byModel: [{ model: 'gemini-4-neon', turns: 2, tokens: 2500, inputTokens: 2000, cachedTokens: 1200, cacheWriteTokens: 0, outputTokens: 500, costUsd: 1, unpricedTokens: 0 }],
        byFamily: [{ family: 'gemini', turns: 2, tokens: 2500, inputTokens: 2000, cachedTokens: 1200, cacheWriteTokens: 0, outputTokens: 500, costUsd: 1, unpricedTokens: 0 }],
      },
      {
        key: '2026-11-28', turns: 2, tokens: 2000, inputTokens: 1500, cachedTokens: 1350, cacheWriteTokens: 0, outputTokens: 500, costUsd: 1, unpricedTokens: 0,
        byModel: [{ model: 'claude-fable-5-2', turns: 2, tokens: 2000, inputTokens: 1500, cachedTokens: 1350, cacheWriteTokens: 0, outputTokens: 500, costUsd: 1, unpricedTokens: 0 }],
        byFamily: [{ family: 'claude', turns: 2, tokens: 2000, inputTokens: 1500, cachedTokens: 1350, cacheWriteTokens: 0, outputTokens: 500, costUsd: 1, unpricedTokens: 0 }],
      },
      {
        key: '2026-11-29', turns: 2, tokens: 1500, inputTokens: 1500, cachedTokens: 1200, cacheWriteTokens: 0, outputTokens: 0, costUsd: 1, unpricedTokens: 0,
        byModel: [{ model: 'claude-fable-5-2', turns: 2, tokens: 1500, inputTokens: 1500, cachedTokens: 1200, cacheWriteTokens: 0, outputTokens: 0, costUsd: 1, unpricedTokens: 0 }],
        byFamily: [{ family: 'claude', turns: 2, tokens: 1500, inputTokens: 1500, cachedTokens: 1200, cacheWriteTokens: 0, outputTokens: 0, costUsd: 1, unpricedTokens: 0 }],
      },
    ],
    activity: Array.from({ length: 7 }, (_, d) => Array.from({ length: 24 }, (_, h) => (d === 0 && h === 14 ? 5 : 0))),
    efficiency: [
      {
        model: 'claude-fable-5-2',
        turns: 6,
        completed: 6,
        failed: 0,
        interrupted: 0,
        durationSamples: 6,
        avgDurationMs: 45000,
        p50DurationMs: 40000,
        speedTurns: 4,
        speedOutputTokens: 2000,
        speedOutputTimeMs: 25000,
        firstTokenMsSum: 3600,
        firstTokenRequests: 3,
      },
      {
        model: 'gemini-4-neon',
        turns: 4,
        completed: 3,
        failed: 1,
        interrupted: 0,
        durationSamples: 4,
        avgDurationMs: 80000,
        p50DurationMs: 75000,
        speedTurns: 0,
        speedOutputTokens: 0,
        speedOutputTimeMs: 0,
        firstTokenMsSum: 0,
        firstTokenRequests: 0,
      },
    ],
    previous: {
      turns: 8,
      completed: 8,
      failed: 0,
      interrupted: 0,
      tokens: 9000,
      inputTokens: 8000,
      cachedTokens: 6000,
      cacheWriteTokens: 0,
      outputTokens: 1000,
      reasoningTokens: 0,
      costUsd: 4.5,
      unpricedTokens: 0,
      usageTurns: 8,
      partialUsageTurns: 0,
      durationSamples: 8,
      avgDurationMs: 50000,
      p50DurationMs: 50000,
      speedTurns: 2,
      speedOutputTokens: 1000,
      speedOutputTimeMs: 15000,
      byFamily: [{ family: 'claude', inputTokens: 5000, cachedTokens: 4000, tokens: 6000, costUsd: 3 }],
      byModel: [{ model: 'claude-fable-5-2', inputTokens: 5000, cachedTokens: 4000, tokens: 6000, costUsd: 3 }],
    },
  };
}

it('uses English singular/plural and names omitted devices in an Info bubble', () => {
  setLocale('en', false);
  const view = render(<ExcludedDevices names={['Legacy laptop']} />);
  expect(screen.getByText('1 device is running an older version and is not included')).toBeVisible();
  fireEvent.click(screen.getByRole('button'));
  expect(screen.getByText('Legacy laptop', { selector: '.error-mark-bubble *' })).toBeVisible();
  view.rerender(<ExcludedDevices names={['Legacy laptop', 'Old server']} />);
  expect(screen.getByText('2 devices are running older versions and are not included')).toBeVisible();
  view.rerender(<ExcludedDevices names={[]} />);
  expect(document.querySelector('.pd-chart-excluded')).toBeNull();
});

it('renders stacked trends, cache hit curve with zero-input gaps, activity heatmap and trustworthy efficiency table', () => {
  setLocale('en', false);
  const updated: UsageSource = { deviceId: 'u', name: 'Updated Mac', summary: makeTrendSummary() };
  const legacy: UsageSource = {
    deviceId: 'old',
    name: 'Legacy Box',
    summary: {
      range: '7d',
      generatedAt: '2026-11-29T20:00:00Z',
      activeThreads: 0,
      runningTurns: 0,
      totals: { turns: 1, completed: 1, failed: 0, interrupted: 0, avgDurationMs: 1000, p50DurationMs: 1000, inputTokens: 100, outputTokens: 50, cachedTokens: 0, costUsd: 0.1 },
      daily: [],
      byModel: [],
      byWorkspace: [],
      longestThreads: [],
    },
  };

  render(
    <UsageColors deviceIds={['u', 'old']} metrics={{ u: { summaries: { '7d': updated.summary! }, unavailable: false, partial: false, checkedAt: '2026-11-29T20:00:00Z' } }}>
      <UsageTrends sources={[updated, legacy]} index={emptyIndex} range="7d" metric="tokens" origin="" timeZone="UTC" />
    </UsageColors>,
  );

  // Mixed-fleet omission inside each trend panel is a compact Info mark (not a repeated banner).
  const trendPanel = screen.getByTestId('trend-stacked-panel');
  expect(document.querySelectorAll('.pd-fleet-notice')).toHaveLength(0);
  const partialInfo = trendPanel.querySelector('header .pd-info') as HTMLButtonElement;
  expect(partialInfo).not.toBeNull();
  expect(partialInfo).toHaveAttribute('title', expect.stringContaining('Legacy Box'));

  // Legend order matches stack order; switching stack mode to Thread works.
  const legendIds = Array.from(screen.getByTestId('trend-stacked-legend').querySelectorAll('[data-legend-id]')).map(el => el.getAttribute('data-legend-id'));
  expect(legendIds).toEqual(['claude-fable-5-2', 'gemini-4-neon']);
  fireEvent.click(trendPanel.querySelector('[aria-label="Stack by"] button:nth-child(3)')!);
  expect(screen.getByTestId('trend-stacked-legend')).toHaveTextContent('Main polish');

  // Cache hit rate curve splits Claude into 2 distinct SVG path elements across the zero-input gap day (2026-11-27).
  const cachePanel = screen.getByTestId('cache-hit-panel');
  const claudeGroup = cachePanel.querySelector('[data-cache-series="claude"]');
  expect(claudeGroup).toHaveAttribute('data-segment-count', '2');
  expect(claudeGroup?.querySelectorAll('path')).toHaveLength(2);
  // No point marker rendered on gap bucket index 2 for Claude.
  expect(cachePanel.querySelector('[data-cache-point="claude:2"]')).toBeNull();
  // Point marker IS rendered on bucket index 2 for Gemini (single isolated point, 0 path segments).
  expect(cachePanel.querySelector('[data-cache-point="gemini:2"]')).not.toBeNull();
  expect(cachePanel.querySelector('[data-cache-series="gemini"]')).toHaveAttribute('data-segment-count', '0');

  // Hovering gap bucket displays crosshair, "No input" for Claude, and Gemini's rate + sample count + low-sample mark.
  const hitTargets = cachePanel.querySelectorAll('svg rect[role="button"]');
  fireEvent.mouseEnter(hitTargets[2]!);
  expect(screen.getByTestId('cache-crosshair')).toBeVisible();
  expect(screen.getByTestId('cache-hit-readout')).toHaveTextContent('No input');
  expect(screen.getByTestId('cache-hit-readout')).toHaveTextContent('60.0%');
  expect(screen.getByTestId('cache-hit-readout')).toHaveTextContent('2 turns');
  expect(screen.getByTestId('cache-hit-readout')).toHaveTextContent('low sample');
  // Low-sample point is drawn hollow with data-low-sample="true", and no colliding SVG end labels are rendered.
  expect(cachePanel.querySelector('[data-cache-point="gemini:2"]')).toHaveAttribute('data-low-sample', 'true');
  expect(cachePanel.querySelector('.pd-end-label-text')).toBeNull();

  // Cache-hit legend highlights and toggles series visibility.
  const cacheLegend = screen.getByTestId('cache-hit-legend');
  const geminiLegendBtn = cacheLegend.querySelector('[data-legend-id="gemini"]') as HTMLButtonElement;
  fireEvent.mouseEnter(geminiLegendBtn);
  expect(cachePanel.querySelector('[data-cache-series="gemini"]')).toHaveAttribute('data-highlighted', 'true');
  expect(cachePanel.querySelector('[data-cache-series="claude"]')).toHaveAttribute('data-dimmed', 'true');
  fireEvent.click(geminiLegendBtn);
  expect(cachePanel.querySelector('[data-cache-series="gemini"]')).toBeNull();
  fireEvent.click(cacheLegend.querySelector('.pd-legend-reset')!);
  expect(cachePanel.querySelector('[data-cache-series="gemini"]')).not.toBeNull();

  // Side summary table shows whole-range hit rate and neutral delta vs previous period.
  expect(cachePanel.querySelector('.pd-cache-side-table')).toHaveTextContent('85.0%'); // 6800 / 8000
  expect(cachePanel.querySelector('.pd-cache-side-table')).toHaveTextContent('↑ 5.0 pp'); // 85% vs 80%

  // Toggle cache curve to Model mode and Data table mode.
  fireEvent.click(cachePanel.querySelector('[aria-label="Group by"] button:nth-child(2)')!);
  expect(cachePanel.querySelector('[data-cache-series="claude-fable-5-2"]')).toHaveAttribute('data-segment-count', '2');
  fireEvent.click(cachePanel.querySelector('.pd-table-toggle')!);
  expect(cachePanel.querySelector('.pd-chart-data-table')).toBeVisible();

  // Activity heatmap renders 7x24=168 accessible cells, interactive intensity legend, and updates readout on click.
  const heatmap = screen.getByTestId('activity-heatmap-panel');
  const cells = heatmap.querySelectorAll('.pd-heatmap-cell');
  expect(cells).toHaveLength(168);
  const mon14 = heatmap.querySelector('[aria-label="Mon 14:00 — 5 turns"]')!;
  fireEvent.click(mon14);
  expect(screen.getByTestId('heatmap-readout')).toHaveTextContent('Mon 14:00 — 5 turns');
  const actLegend = screen.getByTestId('activity-legend');
  const zeroBandBtn = actLegend.querySelector('[data-legend-id="level-0"]') as HTMLButtonElement;
  fireEvent.focus(zeroBandBtn);
  expect(mon14).toHaveAttribute('data-dimmed', 'true');
  fireEvent.blur(zeroBandBtn);

  // Separate efficiency table is merged into the model breakdown table and no longer duplicated in UsageTrends.
  expect(screen.queryByTestId('efficiency-panel')).toBeNull();
});

it('lists folded models in the Other tooltip and toggles stacked trend series via legend', () => {
  setLocale('en', false);
  // Create 14 distinct models so models past the 12-slot palette fold into "__other__".
  const modelEntries = Array.from({ length: 14 }, (_, i) => ({
    model: `m-${String(i).padStart(2, '0')}-model`,
    turns: 1,
    tokens: 1000 * (14 - i),
    inputTokens: 800 * (14 - i),
    cachedTokens: 0,
    cacheWriteTokens: 0,
    outputTokens: 200 * (14 - i),
    costUsd: 0.1 * (14 - i),
    unpricedTokens: 0,
  }));
  const summary: StatsSummary = {
    ...makeTrendSummary(),
    byModel: modelEntries,
    series: [{
      key: '2026-11-29',
      turns: 14,
      tokens: modelEntries.reduce((s, m) => s + m.tokens, 0),
      inputTokens: modelEntries.reduce((s, m) => s + m.inputTokens, 0),
      cachedTokens: 0,
      cacheWriteTokens: 0,
      outputTokens: modelEntries.reduce((s, m) => s + m.outputTokens, 0),
      costUsd: 10,
      unpricedTokens: 0,
      byModel: modelEntries,
      byFamily: [],
    }],
  };
  const source: UsageSource = { deviceId: 'u', name: 'Mac', summary };
  render(
    <UsageColors deviceIds={['u']} metrics={{ u: { summaries: { '7d': summary }, unavailable: false, partial: false } }}>
      <UsageTrends sources={[source]} index={emptyIndex} range="7d" metric="tokens" origin="" timeZone="UTC" />
    </UsageColors>,
  );

  const legend = screen.getByTestId('trend-stacked-legend');
  const otherBtn = legend.querySelector('[data-legend-id="__other__"]') as HTMLButtonElement;
  expect(otherBtn).not.toBeNull();
  fireEvent.focus(otherBtn);
  expect(screen.getByRole('tooltip')).toHaveTextContent('Includes 3 items:');
  expect(screen.getByRole('tooltip')).toHaveTextContent('m-11-model');
  expect(screen.getByRole('tooltip')).toHaveTextContent('m-12-model');
  expect(screen.getByRole('tooltip')).toHaveTextContent('m-13-model');

  // Toggle top model off and confirm its bar segment disappears.
  const firstBtn = legend.querySelector('[data-legend-id="m-00-model"]') as HTMLButtonElement;
  expect(document.querySelector('[data-trend-segment="m-00-model"]')).not.toBeNull();
  fireEvent.click(firstBtn);
  expect(document.querySelector('[data-trend-segment="m-00-model"]')).toBeNull();
});

it('renders single-row activity strip, Now tick and partial last bucket for rolling 24h and 1h windows', () => {
  setLocale('en');
  const rolling24: UsageSource = {
    deviceId: 'u',
    name: 'Ubuntu Box',
    summary: {
      range: '24h',
      generatedAt: '2026-11-30T05:07:00Z',
      activeThreads: 0,
      runningTurns: 0,
      totals: { turns: 5, completed: 5, failed: 0, interrupted: 0, avgDurationMs: 1000, p50DurationMs: 1000, inputTokens: 2000, outputTokens: 400, cachedTokens: 1500, costUsd: 1.0 },
      daily: [{ date: '2026-11-29', turns: 4, failed: 0, tokens: 1800, costUsd: 0.8 }, { date: '2026-11-30', turns: 1, failed: 0, tokens: 600, costUsd: 0.2 }],
      byModel: [{ model: 'claude-fable-5-2', turns: 5, tokens: 2400, costUsd: 1.0 }],
      byWorkspace: [],
      longestThreads: [],
      seriesGranularity: 'hour',
      series: Array.from({ length: 24 }, (_, i) => {
        const start = new Date(Date.parse('2026-11-29T06:00:00Z') + i * 3_600_000).toISOString().replace(/\.\d{3}Z$/, 'Z');
        const end = i === 23 ? '2026-11-30T05:07:00Z' : new Date(Date.parse(start) + 3_600_000).toISOString().replace(/\.\d{3}Z$/, 'Z');
        const active = i === 22 || i === 23;
        return {
          key: start,
          start,
          end,
          ...(i === 23 ? { partial: true } : {}),
          turns: i === 22 ? 4 : i === 23 ? 1 : 0,
          tokens: i === 22 ? 1800 : i === 23 ? 600 : 0,
          inputTokens: i === 22 ? 1500 : i === 23 ? 500 : 0,
          cachedTokens: i === 22 ? 1200 : i === 23 ? 300 : 0,
          cacheWriteTokens: 0,
          outputTokens: i === 22 ? 300 : i === 23 ? 100 : 0,
          costUsd: i === 22 ? 0.8 : i === 23 ? 0.2 : 0,
          unpricedTokens: 0,
          byModel: active ? [{ model: 'claude-fable-5-2', turns: i === 22 ? 4 : 1, tokens: i === 22 ? 1800 : 600, inputTokens: i === 22 ? 1500 : 500, cachedTokens: i === 22 ? 1200 : 300, cacheWriteTokens: 0, outputTokens: i === 22 ? 300 : 100, costUsd: i === 22 ? 0.8 : 0.2, unpricedTokens: 0 }] : [],
          byFamily: active ? [{ family: 'claude' as const, turns: i === 22 ? 4 : 1, tokens: i === 22 ? 1800 : 600, inputTokens: i === 22 ? 1500 : 500, cachedTokens: i === 22 ? 1200 : 300, cacheWriteTokens: 0, outputTokens: i === 22 ? 300 : 100, costUsd: i === 22 ? 0.8 : 0.2, unpricedTokens: 0 }] : [],
        };
      }),
      activity: Array.from({ length: 7 }, () => Array<number>(24).fill(0)),
      efficiency: [],
    },
  };

  render(
    <UsageColors deviceIds={['u']} metrics={{ u: { summaries: { '24h': rolling24.summary! }, unavailable: false, partial: false } }}>
      <UsageTrends sources={[rolling24]} index={emptyIndex} range="24h" metric="tokens" origin="" timeZone="America/Toronto" />
    </UsageColors>,
  );

  // Stacked trend marks the partial last bucket and labels the right end with "Now" (and midnight date boundary).
  const trendPanel = screen.getByTestId('trend-stacked-panel');
  expect(trendPanel.querySelectorAll('[data-partial-bucket="true"]')).toHaveLength(1);
  expect(trendPanel).toHaveTextContent('Now');
  expect(trendPanel).toHaveTextContent('Dashed bar = current partial bucket');

  // Short window (24h) renders the single-row activity strip (24 cells) instead of the 7x24 weekday grid.
  const strip = screen.getByTestId('activity-strip');
  expect(strip.querySelectorAll('.pd-strip-cell')).toHaveLength(24);
  expect(strip.querySelectorAll('.pd-strip-cell.is-partial')).toHaveLength(1);
  expect(strip).toHaveTextContent('Weekday × hour heatmap appears for 7 days and longer.');
  expect(screen.getByTestId('activity-heatmap-panel').querySelector('.pd-heatmap-grid')).toBeNull();
});
