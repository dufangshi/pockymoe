import { fireEvent, render, screen } from '@testing-library/react';
import { MemoryRouter } from 'react-router-dom';
import { expect, it, vi } from 'vitest';
import { UsagePanel } from './UsagePanel';
import { WindowRangeControl } from './WindowRangeControl';
import { partialSummary } from './model';
import type { DesktopIndex } from '../data/types';
const index = { accountId: 'a', devices: [], workspaces: [], threads: [], activity: {}, extras: {}, pulseKeys: [], hydrated: true, refreshing: false, error: null } as unknown as DesktopIndex;
it('dismisses a focused model tooltip when a new range no longer contains that model', () => {
  const summary = partialSummary(index, 'a', 'today', 'UTC');
  summary.byModel = [{ model: 'Model A', turns: 2, tokens: 1200000, costUsd: 3070 }];
  const props = { sources: [{ deviceId: 'a', name: 'Device A', summary }], index, range: 'today' as const, metric: 'tokens' as const, onMetric: () => {}, origin: '' as const };
  const view = render(<MemoryRouter><UsagePanel {...props} /></MemoryRouter>);
  fireEvent.focus(screen.getByRole('group', { name: 'Model distribution' }).querySelector('circle[tabindex]')!);
  expect(screen.getByRole('tooltip')).toHaveTextContent('1,200,000');
  view.rerender(<MemoryRouter><UsagePanel {...props} sources={[]} /></MemoryRouter>);
  expect(screen.queryByRole('tooltip')).toBeNull();
  expect(screen.getByRole('region', { name: 'Account usage' })).toBeVisible();
});
it('shows unavailable tokens instead of zero for legacy activity with price but no token evidence', () => {
  const sources = [{ deviceId: 'old', name: 'Legacy', activity: { since: '2026-11-01', hours: 24, threads: [{ threadId: 't', turns: 17, activeMs: 0, totalMs: 100, priceEstimate: { currency: 'USD' as const, totalUsd: 207.58, inputUsd: 100, outputUsd: 107.58, cachedInputUsd: 0, cacheWriteInputUsd: 0 } }] } }];
  render(<MemoryRouter><UsagePanel sources={sources} index={index} range="all" metric="tokens" onMetric={() => {}} origin="" /></MemoryRouter>);
  expect(document.querySelector('.pd-usage-table tfoot td:nth-child(3)')).toHaveTextContent('—');
  expect(document.querySelector('.pd-usage-table tfoot')).toHaveTextContent('≥ $207.58');
  expect(document.querySelector('.pd-donut-value')).toHaveTextContent('—');
});
it('keeps an unpriced model share unavailable rather than presenting it as zero cost', () => {
  const summary = partialSummary(index, 'a', 'today', 'UTC');
  summary.totals.costUsd = 1; summary.totals.turns = 2; summary.totals.inputTokens = 200; summary.totals.unpricedTokens = 100;
  summary.byModel = [{ model: 'Priced', turns: 1, tokens: 100, costUsd: 1 }, { model: 'Unpriced', turns: 1, tokens: 100, costUsd: null }];
  render(<MemoryRouter><UsagePanel sources={[{ deviceId: 'a', name: 'A', summary }]} index={index} range="today" metric="cost" onMetric={() => {}} origin="" /></MemoryRouter>);
  expect(screen.getByRole('rowheader', { name: 'Unpriced' }).closest('tr')!.querySelector('[data-col="share"]')).toHaveTextContent('—');
});
function usageSource(id: string, tokens: number) {
  const summary = partialSummary(index, id, 'today', 'UTC');
  summary.totals.turns = tokens ? 1 : 0; summary.totals.inputTokens = tokens; summary.totals.tokens = tokens; summary.totals.costUsd = tokens / 1000;
  return { deviceId: id, name: `Device ${id}`, summary };
}
const panel = (sources: Parameters<typeof UsagePanel>[0]['sources'], extra = {}) => <MemoryRouter><UsagePanel sources={sources} index={index} range="today" metric="tokens" onMetric={() => {}} origin="" {...extra} /></MemoryRouter>;
it('lists only devices with usage, highest first, one page at a time', () => {
  const sources = [...Array.from({ length: 10 }, (_, i) => usageSource(String(i), (i + 1) * 1000)), usageSource('idle', 0)];
  render(panel(sources));
  const names = () => Array.from(document.querySelectorAll('.pd-usage-label')).map(row => row.textContent);
  expect(names()).toEqual(['Device 9', 'Device 8', 'Device 7', 'Device 6', 'Device 5', 'Device 4', 'Device 3', 'Device 2']);
  expect(names()).not.toContain('Device idle');
  fireEvent.click(screen.getByRole('button', { name: 'Next page' }));
  expect(names()).toEqual(['Device 1', 'Device 0']);
  expect(screen.getByRole('button', { name: 'Next page' })).toBeDisabled();
});
it('explains devices without statistics instead of showing an empty table', () => {
  const onShowAll = vi.fn();
  render(panel([{ deviceId: 'old', name: 'Old' }, { deviceId: 'older', name: 'Older' }], { onShowAll }));
  expect(screen.getByTestId('usage-empty')).toHaveTextContent('too old to count usage by time');
  expect(document.querySelector('.pd-breakdown')).toBeNull();
  expect(document.querySelectorAll('.pd-usage-device')).toHaveLength(0);
  fireEvent.click(screen.getByRole('button', { name: 'Show all time' }));
  expect(onShowAll).toHaveBeenCalled();
});
it('expands device models before workspaces and explains missing activity model history', () => {
  const source = usageSource('a', 1000);
  source.summary.byModel = [{ model: '["remote-codex","grok-4.7"]', turns: 2, tokens: 1000, costUsd: null }];
  const view = render(panel([source]));
  fireEvent.click(screen.getByRole('button', { name: 'Device a · 1,000 Tokens' }));
  const details = document.querySelector('.pd-device-details')!;
  expect(details.querySelectorAll('h4')).toHaveLength(1);
  expect(details.querySelector('h4')).toHaveTextContent('Workspace');
  expect(details.querySelector('.pd-device-models thead th')).toHaveTextContent('Model');
  expect(details.querySelector('.pd-device-models')).toHaveTextContent('grok-4.7');
  expect(details.querySelector('.pd-device-models')).toHaveTextContent('—');
  view.unmount();
  const activity = { since: '2026-11-01', hours: 24, threads: [{ threadId: 't', turns: 1, activeMs: 0, totalMs: 0, tokenUsage: { totalTokens: 1000, inputTokens: 1000, outputTokens: 0, cachedInputTokens: 0, reasoningOutputTokens: 0 } }] };
  render(panel([{ deviceId: 'old', name: 'Old', activity }], { range: 'all' }));
  fireEvent.click(screen.getByRole('button', { name: 'Old · 1,000 Tokens' }));
  expect(screen.getByText(/no model breakdown/)).toBeVisible();
  expect(screen.getByRole('link', { name: 'Update' })).toHaveAttribute('href', expect.stringContaining('/desktop/devices/old'));
  expect(document.querySelector('.pd-device-models')).toBeNull();
});
it('makes a full long model name readable from its Info mark', () => {
  const source = usageSource('a', 1000);
  const name = 'provider-a-very-long-model-name-with-specialized-reasoning-2026-11-02';
  source.summary.byModel = [{ model: name, turns: 1, tokens: 1000, costUsd: 1 }];
  render(panel([source]));
  fireEvent.click(screen.getByRole('button', { name: 'Full model name' }));
  expect(screen.getByRole('dialog', { name: 'Full model name' })).toHaveTextContent(name);
});
it('shows skeleton and determinate progress while first answers are pending', () => {
  render(panel([{ deviceId: 'a', name: 'Alpha' }, { deviceId: 'b', name: 'Beta' }], {
    loading: { total: 2, done: 0, pendingIds: new Set(['a', 'b']), pendingNames: ['Alpha', 'Beta'], refreshingIds: new Set() },
  }));
  expect(screen.getByTestId('usage-skeleton')).toBeVisible();
  const bar = screen.getByRole('progressbar', { name: 'Loading device statistics' });
  expect(bar).toHaveAttribute('aria-valuenow', '0');
  expect(bar).toHaveAttribute('aria-valuemax', '2');
  expect(screen.getByText('Reading 2 devices · 0 returned')).toBeVisible();
  expect(document.querySelector('.pd-usage-missing')).toBeNull();
});
it('shows answered and cached devices immediately with Updating dim state while remaining devices load', () => {
  const cached = usageSource('a', 5000);
  cached.summary.byModel = [{ model: 'gpt-6.1-sol', turns: 2, tokens: 5000, costUsd: 1 }];
  render(panel([cached, { deviceId: 'b', name: 'Beta' }], {
    loading: { total: 2, done: 0, pendingIds: new Set(['a', 'b']), pendingNames: ['Device a', 'Beta'], refreshingIds: new Set(['a']) },
  }));
  expect(screen.queryByTestId('usage-skeleton')).toBeNull();
  expect(document.querySelector('.pd-account-models')).toHaveAttribute('data-refreshing', 'true');
  expect(document.querySelector('.pd-usage-device[data-refreshing="true"]')).not.toBeNull();
  expect(screen.getAllByText('Updating').length).toBeGreaterThanOrEqual(1);
  expect(document.querySelector('.pd-usage-missing')).toBeNull();
});
it('says why nothing is counted, offers the next step and leaves the charts out', () => {
  const zero = usageSource('a', 0);
  const next = { onShowAll: vi.fn(), onAllOrigins: vi.fn(), onNewThread: vi.fn(), onOpenUpdateAll: vi.fn() };
  const view = render(panel([zero], { ...next, children: <p>charts</p> }));
  const note = () => screen.getByTestId('usage-empty');
  expect(note()).toHaveTextContent('No turns ran in this time.');
  expect(screen.queryByText('charts')).toBeNull();
  fireEvent.click(screen.getByRole('button', { name: 'Show all time' }));
  expect(next.onShowAll).toHaveBeenCalledTimes(1);

  view.rerender(panel([zero], { ...next, range: 'all' }));
  expect(note()).toHaveTextContent('No turns yet.');
  fireEvent.click(screen.getByRole('button', { name: 'New thread' }));
  expect(next.onNewThread).toHaveBeenCalledTimes(1);

  view.rerender(panel([{ ...zero, summary: { ...zero.summary, origin: 'guest' as const } }], { ...next, origin: 'guest' }));
  expect(note()).toHaveTextContent('No turns started by “Guest”');
  fireEvent.click(screen.getByRole('button', { name: 'All origins' }));
  expect(next.onAllOrigins).toHaveBeenCalledTimes(1);

  view.rerender(panel([{ deviceId: 'a', name: 'A', connected: false }], next));
  expect(note()).toHaveTextContent('The device is offline');
  expect(screen.queryByRole('button', { name: 'Update all' })).toBeNull();

  view.rerender(panel([{ deviceId: 'a', name: 'A', connected: true }], next));
  expect(screen.getByRole('link', { name: 'Update' })).toHaveAttribute('href', expect.stringContaining('/desktop/devices/a'));

  view.rerender(panel([{ deviceId: 'a', name: 'A', connected: true }, { deviceId: 'b', name: 'B', connected: false }], next));
  fireEvent.click(screen.getByRole('button', { name: 'Update all' }));
  expect(next.onOpenUpdateAll).toHaveBeenCalledTimes(1);

  view.rerender(panel([usageSource('a', 100)], { children: <p>charts</p> }));
  expect(screen.queryByTestId('usage-empty')).toBeNull();
  expect(screen.getByText('charts')).toBeVisible();
});
it('names the missing breakdown, and links to prices when none of the models has one', () => {
  const source = usageSource('a', 1000);
  source.summary.totals.costUsd = null; source.summary.byAgent = [];
  source.summary.byModel = [{ model: 'local-model', turns: 1, tokens: 1000, costUsd: null }];
  render(panel([source], { metric: 'cost' }));
  expect(screen.getByRole('link', { name: 'Set model prices' })).toHaveAttribute('href', '/relay-account#model-pricing');
  fireEvent.click(screen.getByRole('button', { name: 'Agent' }));
  expect(document.querySelector('.pd-table-empty')).toHaveTextContent('1 turn has no recorded Agent.');
});
it('switches breakdown dimensions, expands rolled-up thread delegates with model chips, sorts, searches and opens detail card', () => {
  const updated = usageSource('u', 15000);
  updated.summary.byModel = [
    { model: 'gemini-4-neon', turns: 3, tokens: 9000, inputTokens: 8000, cachedTokens: 7000, outputTokens: 1000, costUsd: 3 },
    { model: 'claude-fable-5-2', turns: 2, tokens: 6000, inputTokens: 5000, cachedTokens: 4000, outputTokens: 1000, costUsd: 5 },
  ];
  updated.summary.byFamily = [
    { family: 'gemini', turns: 3, tokens: 9000, inputTokens: 8000, cachedTokens: 7000, outputTokens: 1000, costUsd: 3 },
    { family: 'claude', turns: 2, tokens: 6000, inputTokens: 5000, cachedTokens: 4000, outputTokens: 1000, costUsd: 5 },
  ];
  updated.summary.byThread = [
    { threadId: 'root', title: 'Main polish', workspaceId: 'w1', workspaceLabel: 'remoteCodex', provider: 'claude', agentId: 'claude', parentThreadId: null, rootThreadId: null, lastActivityAt: '2026-11-29T18:00:00Z', turns: 2, tokens: 6000, inputTokens: 5000, cachedTokens: 4000, outputTokens: 1000, costUsd: 5, models: [{ model: 'claude-fable-5-2', tokens: 6000, turns: 2 }], series: [{ key: '18', tokens: 6000, costUsd: 5, turns: 2 }] },
    { threadId: 'kid', title: 'usage-stats', workspaceId: 'w1', workspaceLabel: 'remoteCodex', provider: 'acp', agentId: 'antigravity', parentThreadId: 'root', rootThreadId: 'root', lastActivityAt: '2026-11-29T19:00:00Z', turns: 3, tokens: 9000, inputTokens: 8000, cachedTokens: 7000, outputTokens: 1000, costUsd: 3, models: [{ model: 'gemini-4-neon', tokens: 9000, turns: 3 }], series: [{ key: '19', tokens: 9000, costUsd: 3, turns: 3 }] },
  ];
  const oldDev = usageSource('old', 1000); // lacks byThread & byFamily
  render(panel([updated, oldDev]));
  // Sort by name ascending in Model view.
  const tableHeaderSort = document.querySelector('thead th button') as HTMLButtonElement;
  fireEvent.click(tableHeaderSort);
  expect(tableHeaderSort.closest('th')).toHaveAttribute('aria-sort', 'ascending');
  // Switch to Thread view.
  fireEvent.click(screen.getByRole('group', { name: 'Group by' }).querySelectorAll('button')[1]!);
  // Single compact fleet notice at the top shows count and reveals the old device + update link on disclosure.
  expect(document.querySelectorAll('.pd-fleet-notice')).toHaveLength(1);
  expect(screen.getByTestId('fleet-old-devices-notice')).toHaveTextContent('1 older device');
  fireEvent.click(screen.getByRole('button', { name: 'Show devices' }));
  expect(screen.getByTestId('fleet-stale-devices-list')).toHaveTextContent('Device old');
  expect(screen.getByTestId('fleet-stale-devices-list').querySelector('a')?.getAttribute('href')).toBe('/desktop/devices/old?tab=settings&section=device');
  fireEvent.click(screen.getByRole('button', { name: 'Hide' }));
  // Root thread rolls up delegate and shows both models as short chips with full ID in title.
  expect(screen.getByText('Main polish')).toBeVisible();
  expect(screen.getByText('incl. 1 delegate')).toBeVisible();
  expect(screen.getByText('gemini-4-neon')).toBeVisible();
  const claudeChip = screen.getByText('fable-5-2').closest('.pd-model-chip');
  expect(claudeChip).toHaveAttribute('title', expect.stringContaining('claude-fable-5-2'));
  // Expand delegate row.
  fireEvent.click(screen.getByRole('button', { name: 'Expand delegates' }));
  expect(screen.getByText('usage-stats')).toBeVisible();
  // Click root row to open detail card.
  fireEvent.click(screen.getByRole('rowheader', { name: 'Main polish' }).closest('tr')!);
  expect(screen.getByTestId('thread-detail-card')).toBeVisible();
  expect(screen.getByTestId('thread-detail-card')).toHaveTextContent('84.6%'); // 11000 / 13000
  // Filter by search.
  fireEvent.change(screen.getByRole('searchbox', { name: 'Filter by name…' }), { target: { value: 'nonexistent' } });
  expect(screen.getByText('No matching items')).toBeVisible();
});

it('renders KPI cards with neutral deltas and cache savings, and toggles squarified usage map with nested delegates', () => {
  const src = usageSource('a', 20000);
  src.summary.totals = {
    ...src.summary.totals,
    turns: 10,
    completed: 9,
    failed: 1,
    interrupted: 0,
    tokens: 20000,
    inputTokens: 16000,
    cachedTokens: 12000,
    outputTokens: 4000,
    costUsd: 12.5,
    cacheSavingsUsd: 4.2,
    avgDurationMs: 120000,
    p50DurationMs: 65000,
    durationSamples: 10,
    speedTurns: 4,
    speedOutputTokens: 3200,
    speedOutputTimeMs: 40000,
  };
  src.summary.previous = {
    turns: 5,
    completed: 5,
    failed: 0,
    interrupted: 0,
    tokens: 10000,
    inputTokens: 8000,
    cachedTokens: 4000,
    cacheWriteTokens: 0,
    outputTokens: 2000,
    reasoningTokens: 0,
    costUsd: 6.25,
    unpricedTokens: 0,
    usageTurns: 5,
    partialUsageTurns: 0,
    durationSamples: 5,
    avgDurationMs: 100000,
    p50DurationMs: 80000,
    speedTurns: 2,
    speedOutputTokens: 1000,
    speedOutputTimeMs: 20000,
    byFamily: [],
    byModel: [],
  };
  src.summary.byThread = [
    { threadId: 'root', title: 'Polish lead', workspaceId: 'w1', workspaceLabel: 'remoteCodex', provider: 'claude', agentId: 'claude', parentThreadId: null, rootThreadId: null, lastActivityAt: '2026-11-29T18:00:00Z', turns: 4, tokens: 8000, inputTokens: 6000, cachedTokens: 4500, outputTokens: 2000, costUsd: 6, models: [{ model: 'claude-fable-5-2', tokens: 8000, turns: 4 }], series: [] },
    { threadId: 'child', title: 'usage-stats', workspaceId: 'w1', workspaceLabel: 'remoteCodex', provider: 'acp', agentId: 'antigravity', parentThreadId: 'root', rootThreadId: 'root', lastActivityAt: '2026-11-29T19:00:00Z', turns: 6, tokens: 12000, inputTokens: 10000, cachedTokens: 7500, outputTokens: 2000, costUsd: 6.5, models: [{ model: 'gemini-4-neon', tokens: 12000, turns: 6 }], series: [] },
  ];
  render(panel([src]));
  const kpis = screen.getByTestId('usage-kpis');
  expect(kpis).toHaveTextContent('20K');
  expect(kpis).toHaveTextContent('↑ 100% vs yesterday');
  expect(kpis).toHaveTextContent('75.0%');
  expect(kpis).toHaveTextContent('Saved ≈ $4.20');
  expect(kpis).toHaveTextContent('↑ 25.0 pp vs yesterday');
  expect(kpis).toHaveTextContent('80 tok/s');
  expect(kpis).toHaveTextContent('Parent agent, excl. tools');

  // Switch to Thread dimension and Map view.
  fireEvent.click(screen.getByRole('group', { name: 'Group by' }).querySelectorAll('button')[1]!);
  fireEvent.click(screen.getByRole('button', { name: 'Map' }));
  expect(screen.getByTestId('usage-map')).toBeVisible();
  // Root thread with delegate renders a nested group containing both tiles.
  expect(screen.getByTestId('usage-map-group')).toBeVisible();
  expect(screen.getAllByText('usage-stats').length).toBeGreaterThanOrEqual(1);
  // Hovering a ranked item updates the map readout.
  const rankedRow = screen.getByLabelText('Top usage').querySelector('.pd-ranked-row')!;
  fireEvent.mouseEnter(rankedRow);
  expect(screen.getByTestId('usage-map-readout')).toHaveTextContent('75.0%');
  // Switching back to Table restores the breakdown table.
  fireEvent.click(screen.getByRole('button', { name: 'Table' }));
  expect(screen.queryByTestId('usage-map')).toBeNull();
  expect(screen.getByRole('rowheader', { name: 'Polish lead' })).toBeVisible();
});

it('shows one top-level range fallback notice for older devices and validates custom window input', () => {
  const onChange = vi.fn();
  const fallbackSummary = {
    ...partialSummary(index, 'old', 'today', 'UTC'),
    range: 'today' as const,
    fallbackFromRange: '24h' as const,
  };
  fallbackSummary.totals.turns = 2;
  fallbackSummary.totals.inputTokens = 1000;
  fallbackSummary.byModel = [{ model: 'gpt-6.1-sol', turns: 2, tokens: 1000, costUsd: 0.5 }];
  render(
    <MemoryRouter>
      <WindowRangeControl value={{ range: '24h' }} onChange={onChange} />
      <UsagePanel
        sources={[{ deviceId: 'old', name: 'Old Box', summary: fallbackSummary }]}
        index={index}
        range="24h"
        windowSpec={{ range: '24h' }}
        metric="tokens"
        onMetric={() => {}}
        origin=""
      />
    </MemoryRouter>,
  );

  // Single compact notice summarizes the fallback count and reveals Old Box + update link on disclosure.
  expect(document.querySelectorAll('.pd-fleet-notice')).toHaveLength(1);
  expect(screen.getByTestId('fleet-old-devices-notice')).toHaveTextContent('1 older device');
  fireEvent.click(screen.getByRole('button', { name: 'Show devices' }));
  expect(screen.getByTestId('fleet-stale-devices-list')).toHaveTextContent('Old Box');
  expect(screen.getByTestId('fleet-stale-devices-list')).toHaveTextContent('No Last 24 hours; fell back to Today');
  expect(screen.getByTestId('fleet-stale-devices-list').querySelector('a')?.getAttribute('href')).toBe('/desktop/devices/old?tab=settings&section=device');

  // Custom window popover validates 5m..365d and applies valid input.
  fireEvent.click(screen.getByRole('button', { name: 'Custom…' }));
  const popover = screen.getByTestId('custom-window-popover');
  const input = popover.querySelector('input[type="number"]') as HTMLInputElement;
  fireEvent.change(input, { target: { value: '0' } });
  expect(screen.getByRole('button', { name: 'Apply' })).toBeDisabled();
  fireEvent.change(input, { target: { value: '12' } });
  expect(screen.getByRole('button', { name: 'Apply' })).not.toBeDisabled();
  fireEvent.click(screen.getByRole('button', { name: 'Apply' }));
  expect(onChange).toHaveBeenCalledWith({ range: 'custom', custom: { value: 12, unit: 'h' } });
});

it('merges model efficiency into the model table with sortable speed, rich expanded speed details, and labelled responsive cells', () => {
  window.sessionStorage.clear();
  const src = usageSource('a', 350000);
  src.summary.byModel = [
    { model: 'claude-fable-5-2', turns: 57, tokens: 350000, inputTokens: 300000, cachedTokens: 280000, outputTokens: 50000, costUsd: 150.7 },
    { model: 'gemini-4-neon', turns: 20, tokens: 120000, inputTokens: 100000, cachedTokens: 90000, outputTokens: 20000, costUsd: 40.0 },
  ];
  src.summary.efficiency = [
    {
      model: 'claude-fable-5-2',
      turns: 57,
      completed: 56,
      failed: 1,
      interrupted: 0,
      durationSamples: 57,
      avgDurationMs: 750000,
      p50DurationMs: 420000,
      speedTurns: 40,
      speedOutputTokens: 39000,
      speedOutputTimeMs: 500000,
      firstTokenMsSum: 222000,
      firstTokenRequests: 30,
      llmRequests: 112,
      burstRequests: 6,
      subagentOutputTokens: 11000,
      llmTimeMs: 650000,
      prefillTokens: 250000,
      prefillTimeMs: 200000,
      decodeTokens: 36000,
      decodeTimeMs: 400000,
      excludedUntrustedTurns: 3,
      excludedToolOrEmptyTurns: 7,
      excludedSubagentTurns: 5,
      excludedNoSampleTurns: 2,
      method: 'parentStreamedRequests',
    },
    {
      model: 'gemini-4-neon',
      turns: 20,
      completed: 20,
      failed: 0,
      interrupted: 0,
      durationSamples: 20,
      avgDurationMs: 60000,
      p50DurationMs: 50000,
      speedTurns: 10,
      speedOutputTokens: 10000,
      speedOutputTimeMs: 100000,
      firstTokenMsSum: 0,
      firstTokenRequests: 0,
    },
  ];
  src.summary.totals.speedTurns = 50;
  src.summary.totals.speedOutputTokens = 49000;
  src.summary.totals.speedOutputTimeMs = 600000;

  render(panel([src]));

  // Model table includes Output speed column alongside Model, Tokens, Cost, etc., and every body cell has a data-label.
  const table = document.querySelector('.pd-breakdown-table.is-models')!;
  expect(table).not.toBeNull();
  const speedHeader = screen.getByRole('button', { name: 'Output speed' });
  expect(speedHeader).toBeVisible();
  expect(table.querySelector('[data-col="speed"]')).toHaveTextContent('78 tok/s');

  const fableRow = screen.getByRole('rowheader', { name: 'claude-fable-5-2' }).closest('tr')!;
  const bodyCells = Array.from(fableRow.querySelectorAll('td'));
  expect(bodyCells.every(td => Boolean(td.getAttribute('data-label')))).toBe(true);
  expect(fableRow.querySelector('.pd-col-speed')).toHaveTextContent('78 tok/s');

  // Sorting by Output speed puts faster model (gemini 100 tok/s) first.
  fireEvent.click(speedHeader);
  const rowNames = Array.from(table.querySelectorAll('tbody tr th[scope="row"]')).map(el => el.getAttribute('aria-label'));
  expect(rowNames).toEqual(['gemini-4-neon', 'claude-fable-5-2']);

  // Expand claude-fable-5-2 row via keyboard Enter and inspect speed + exclusion + method details.
  fableRow.focus();
  fireEvent.keyDown(fableRow, { key: 'Enter' });
  const detail = screen.getByTestId('model-detail-claude-fable-5-2');
  expect(detail).toHaveTextContent('78 tok/s');
  expect(detail).toHaveTextContent('7.4 s'); // 222000 / 30
  expect(detail).toHaveTextContent('1250 tok/s'); // prefill 250000 * 1000 / 200000
  expect(detail).toHaveTextContent('90 tok/s'); // decode 36000 * 1000 / 400000
  expect(detail).toHaveTextContent('98.2%'); // 56 / 57
  expect(detail).toHaveTextContent('40 turns measured');
  expect(detail).toHaveTextContent('112 requests');
  expect(detail).toHaveTextContent('17 turns excluded');
  expect(detail).toHaveTextContent('sub-agents 5');
  expect(detail).toHaveTextContent('tools/no output 7');
  expect(detail).toHaveTextContent('untrusted 3');
  expect(detail).toHaveTextContent('no record 2');
  expect(detail).toHaveTextContent('6 burst requests excluded');
  expect(detail).toHaveTextContent('11K sub-agent output tokens excluded');
  expect(detail).toHaveTextContent('Parent-agent streamed request intervals');

  // Donut legend highlights and toggles model slices.
  const donutLegend = screen.getByTestId('donut-legend');
  const gemBtn = donutLegend.querySelector('[data-legend-id="gemini-4-neon"]') as HTMLButtonElement;
  fireEvent.mouseEnter(gemBtn);
  expect(document.querySelector('[data-donut-slice="gemini-4-neon"]')).toHaveAttribute('data-highlighted', 'true');
  expect(document.querySelector('[data-donut-slice="claude-fable-5-2"]')).toHaveAttribute('data-dimmed', 'true');
  fireEvent.click(gemBtn);
  expect(document.querySelector('[data-donut-slice="gemini-4-neon"]')).toBeNull();
  fireEvent.click(screen.getByRole('button', { name: 'Show all' }));
  expect(document.querySelector('[data-donut-slice="gemini-4-neon"]')).not.toBeNull();

  // Switching to Device grouping removes the model-only Output speed column.
  fireEvent.click(screen.getByRole('group', { name: 'Group by' }).querySelectorAll('button')[3]!);
  expect(document.querySelector('.pd-breakdown-table.is-models')).toBeNull();
  expect(document.querySelector('.pd-col-speed')).toBeNull();
});

it('suppresses noisy KPI percentage deltas on near-zero baselines and shows New when prior window had zero activity', () => {
  const spike = usageSource('a', 1_900_000_000);
  spike.summary.totals = { ...spike.summary.totals, turns: 130, completed: 129, failed: 1, tokens: 1_900_000_000, inputTokens: 1_800_000_000, cachedTokens: 1_750_000_000, outputTokens: 100_000_000, costUsd: 608.61 };
  spike.summary.previous = {
    turns: 2, completed: 2, failed: 0, interrupted: 0,
    tokens: 28_000_000, inputTokens: 25_000_000, cachedTokens: 20_000_000, cacheWriteTokens: 0, outputTokens: 3_000_000, reasoningTokens: 0,
    costUsd: 0.2, unpricedTokens: 0, usageTurns: 2, partialUsageTurns: 0, durationSamples: 2, avgDurationMs: 5000, p50DurationMs: 5000,
    speedTurns: 1, speedOutputTokens: 500, speedOutputTimeMs: 10000, byFamily: [], byModel: [],
  };
  const view = render(panel([spike], { range: '24h' }));
  const kpis = screen.getByTestId('usage-kpis');
  const cards = kpis.querySelectorAll('.pd-kpi-card');
  // 6679% token spike, below-min-base cost ($0.20) & turns (2) are suppressed while valid 25M-input cache pp delta remains.
  expect(cards[0]).not.toHaveTextContent('6679%');
  expect(cards[0]).not.toHaveTextContent('vs prior 24h');
  expect(cards[1]).not.toHaveTextContent('vs prior 24h');
  expect(cards[2]).not.toHaveTextContent('vs prior 24h');
  expect(cards[3]).toHaveTextContent('↑ 17.2 pp vs prior 24h');
  view.unmount();

  const fresh = usageSource('b', 50000);
  fresh.summary.totals = { ...fresh.summary.totals, turns: 5, completed: 5, tokens: 50000, inputTokens: 40000, outputTokens: 10000, costUsd: 2.5 };
  fresh.summary.previous = {
    turns: 0, completed: 0, failed: 0, interrupted: 0,
    tokens: 0, inputTokens: 0, cachedTokens: 0, cacheWriteTokens: 0, outputTokens: 0, reasoningTokens: 0,
    costUsd: 0, unpricedTokens: 0, usageTurns: 0, partialUsageTurns: 0, durationSamples: 0, avgDurationMs: null, p50DurationMs: null,
    speedTurns: 0, speedOutputTokens: 0, speedOutputTimeMs: 0, byFamily: [], byModel: [],
  };
  render(panel([fresh], { range: '24h' }));
  expect(screen.getAllByText('New').length).toBeGreaterThanOrEqual(2);
});

it('supports device usage legend hover highlight and session toggle', () => {
  window.sessionStorage.clear();
  render(panel([usageSource('a', 4000), usageSource('b', 2000)]));
  const devLegend = screen.getByTestId('device-usage-legend');
  const devABtn = devLegend.querySelector('[data-legend-id="a"]') as HTMLButtonElement;
  fireEvent.mouseEnter(devABtn);
  expect(document.querySelectorAll('.pd-usage-device[data-highlighted="true"]')).toHaveLength(1);
  expect(document.querySelectorAll('.pd-usage-device[data-dimmed="true"]')).toHaveLength(1);
  fireEvent.click(devABtn);
  expect(Array.from(document.querySelectorAll('.pd-usage-label')).map(el => el.textContent)).toEqual(['Device b']);
  fireEvent.click(screen.getByRole('button', { name: 'Show all' }));
  expect(Array.from(document.querySelectorAll('.pd-usage-label')).map(el => el.textContent)).toEqual(['Device a', 'Device b']);
});

it('shows partial-device speed with coverage tooltip, rich unpriced cost popover with update links, and expanded per-device split', () => {
  window.sessionStorage.clear();
  const onOpenUpdateAll = vi.fn();

  const updated = usageSource('dev-1', 40_000);
  updated.name = 'Updated Box';
  updated.summary.byModel = [
    { model: 'gpt-6.2-astra', turns: 2, tokens: 40_000, inputTokens: 32_000, cachedTokens: 20_000, outputTokens: 8_000, costUsd: 1.2, unpricedTokens: 0 },
    { model: 'claude-fable-5-2', turns: 4, tokens: 20_000, inputTokens: 16_000, cachedTokens: 12_000, outputTokens: 4_000, costUsd: 0.8, unpricedTokens: 0 },
  ];
  updated.summary.efficiency = [
    {
      model: 'gpt-6.2-astra',
      turns: 2, completed: 2, failed: 0, interrupted: 0,
      durationSamples: 2, avgDurationMs: 15000, p50DurationMs: 15000,
      speedTurns: 2, speedOutputTokens: 1460, speedOutputTimeMs: 20000,
      firstTokenMsSum: 1000, firstTokenRequests: 2,
    },
    {
      model: 'claude-fable-5-2',
      turns: 4, completed: 4, failed: 0, interrupted: 0,
      durationSamples: 4, avgDurationMs: 12000, p50DurationMs: 12000,
      speedTurns: 4, speedOutputTokens: 2400, speedOutputTimeMs: 30000,
      firstTokenMsSum: 2000, firstTokenRequests: 4,
    },
  ];
  updated.summary.series = [];

  const oldMac = usageSource('dev-2', 500_000_000);
  oldMac.name = 'Mac mini';
  oldMac.summary.byModel = [
    { model: 'gpt-6.2-astra', turns: 50, tokens: 500_000_000, inputTokens: 450_000_000, cachedTokens: 400_000_000, outputTokens: 50_000_000, costUsd: null, unpricedTokens: 500_000_000, unpricedReason: 'noCatalog' },
    { model: 'gpt-6.1-sol', turns: 10, tokens: 20_000_000, inputTokens: 18_000_000, cachedTokens: 15_000_000, outputTokens: 2_000_000, costUsd: null, unpricedTokens: 20_000_000 },
  ];

  const oldLinux = usageSource('dev-3', 300_000_000);
  oldLinux.name = 'Old Linux';
  oldLinux.summary.byModel = [
    { model: 'gpt-6.2-astra', turns: 35, tokens: 300_000_000, inputTokens: 270_000_000, cachedTokens: 240_000_000, outputTokens: 30_000_000, costUsd: 1336.68, unpricedTokens: 150_000_000, unpricedReason: 'unknownModel' },
  ];

  render(
    panel(
      [
        { ...updated, version: '0.14.13', latestVersion: '0.14.13', connected: true },
        { ...oldMac, version: '0.14.6', latestVersion: '0.14.13', connected: true },
        { ...oldLinux, version: '0.14.9', latestVersion: '0.14.13', connected: true },
      ],
      { onOpenUpdateAll },
    ),
  );

  // 1. gpt-6.2-astra shows measured speed (73 tok/s) from the 1 updated device with coverage tooltip (NOT "—").
  const astraRow = screen.getByRole('rowheader', { name: 'gpt-6.2-astra' }).closest('tr')!;
  const astraSpeedCell = astraRow.querySelector('.pd-col-speed')!;
  expect(astraSpeedCell).toHaveTextContent('73 tok/s');
  expect(astraSpeedCell.getAttribute('title')).toContain('Measured on 1 of 3 devices, 2 of 87 turns');
  const speedInfoBtn = astraSpeedCell.querySelector('button.error-mark') as HTMLButtonElement;
  expect(speedInfoBtn).not.toBeNull();

  // 2. gpt-6.1-sol (no device measured speed) shows "—" and explains why via Info.
  const solRow = screen.getByRole('rowheader', { name: 'gpt-6.1-sol' }).closest('tr')!;
  expect(solRow.querySelector('.pd-col-speed')).toHaveTextContent('—');
  expect(solRow.querySelector('.pd-col-speed')!.getAttribute('title')).toContain('No device measured output speed');

  // 3. Clicking the "≥" cost Info button names offending devices, unpriced counts, reasons, links to each device, and Update all.
  const costInfoBtn = astraRow.querySelector('.pd-col-cost button.error-mark') as HTMLButtonElement;
  expect(costInfoBtn).not.toBeNull();
  fireEvent.click(costInfoBtn);
  const priceDetails = screen.getByTestId('price-coverage-details');
  expect(priceDetails).toHaveTextContent('Mac mini');
  expect(priceDetails).toHaveTextContent('500M unpriced');
  expect(priceDetails).toHaveTextContent('missing pricing catalog');
  expect(priceDetails).toHaveTextContent('Old Linux');
  expect(priceDetails).toHaveTextContent('150M unpriced');
  expect(priceDetails).toHaveTextContent('model not in device price list');
  expect(priceDetails).not.toHaveTextContent('Updated Box');
  const deviceLinks = Array.from(priceDetails.querySelectorAll('a')).map(a => a.getAttribute('href'));
  expect(deviceLinks).toEqual([
    '/desktop/devices/dev-2?tab=settings&section=device',
    '/desktop/devices/dev-3?tab=settings&section=device',
  ]);
  const updateAllBtn = document.querySelector('.error-mark-bubble .error-mark-retry') as HTMLButtonElement;
  expect(updateAllBtn).toHaveTextContent('Update all');
  fireEvent.click(updateAllBtn);
  expect(onOpenUpdateAll).toHaveBeenCalledOnce();

  // 4. Expanding multi-device gpt-6.2-astra renders the per-device split table with turns, tokens, cost, and speed.
  fireEvent.click(astraRow);
  const split = screen.getByTestId('model-device-split');
  expect(split).toHaveTextContent('By device');
  expect(split).toHaveTextContent('3 devices');
  expect(split.querySelector('[data-model-device="dev-1"]')).toHaveTextContent('73 tok/s');
  expect(split.querySelector('[data-model-device="dev-2"]')).toHaveTextContent('Mac mini');
  expect(split.querySelector('[data-model-device="dev-2"]')).toHaveTextContent('500M');
  expect(split.querySelector('[data-model-device="dev-2"]')).toHaveTextContent('—');
  expect(split.querySelector('[data-model-device="dev-3"]')).toHaveTextContent('Old Linux');
  expect(split.querySelector('[data-model-device="dev-3"]')).toHaveTextContent('≥ $1.34K');

  // 5. Expanding single-device claude-fable-5-2 does NOT render the per-device split table.
  const fableRow = screen.getByRole('rowheader', { name: 'claude-fable-5-2' }).closest('tr')!;
  fireEvent.click(fableRow);
  expect(screen.queryByTestId('model-device-split')).toBeNull();
});
