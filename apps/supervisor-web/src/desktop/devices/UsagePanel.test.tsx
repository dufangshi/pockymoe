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
  expect(document.querySelector('.pd-table-empty')).toHaveTextContent('too old to count usage by time');
  expect(document.querySelector('.pd-usage-missing')).toHaveTextContent('2 devices have no statistics');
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
  expect(screen.getByText('This device has no model breakdown')).toBeVisible();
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
it('shows a distinct worded empty state when settled devices have zero usage in the range', () => {
  const empty = usageSource('a', 0);
  render(panel([empty], {
    loading: { total: 1, done: 1, pendingIds: new Set(), pendingNames: [], refreshingIds: new Set() },
  }));
  expect(screen.getByTestId('usage-empty')).toBeVisible();
  expect(screen.getByTestId('usage-empty')).toHaveTextContent('No recorded usage in this range');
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
  // Single mixed fleet notice at the top of the statistics section names the old device.
  expect(document.querySelectorAll('.pd-fleet-notice')).toHaveLength(1);
  expect(screen.getByTestId('fleet-old-devices-notice')).toHaveTextContent('Device old');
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

  // Single top-level notice explains the fallback from Last 24 hours to Today and names Old Box.
  expect(document.querySelectorAll('.pd-fleet-notice')).toHaveLength(1);
  expect(screen.getByTestId('fleet-range-fallback-note')).toHaveTextContent('Old Box');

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
