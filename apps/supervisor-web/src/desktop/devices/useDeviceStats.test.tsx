import { act, renderHook, waitFor } from '@testing-library/react';
import { beforeEach, expect, it, vi } from 'vitest';
import { request } from '../../lib/api';
import { clearMetrics, readMetrics, warmMetrics, writeMetrics } from './cache';
import { useDeviceStats } from './useDeviceStats';
import type { StatsSummary } from './model';

vi.mock('../../lib/api', () => ({ request: vi.fn() }));
vi.mock('./cache', () => ({ clearMetrics: vi.fn(), readMetrics: vi.fn(), warmMetrics: vi.fn(), writeMetrics: vi.fn() }));
const devices = [{ id: 'mac', name: 'Mac', connected: true, lastHeartbeatAt: null }];
const summary = { range: 'today', generatedAt: new Date().toISOString(), totals: { turns: 10 }, daily: [] } as unknown as StatsSummary;
beforeEach(() => {
  vi.resetAllMocks();
  vi.mocked(warmMetrics).mockReturnValue({}); vi.mocked(readMetrics).mockResolvedValue({});
  vi.mocked(request).mockImplementation(async (path: RequestInfo) => String(path).endsWith('/healthz') ? { version: '0.13.41', capabilities: { statsSummary: true } } : String(path).includes('management') ? { runningVersion: '0.13.41' } : summary);
});
it('keeps good cached values in place and scopes every request to the explicit device', async () => {
  const cached = { mac: { summaries: { today: summary } } };
  vi.mocked(warmMetrics).mockReturnValue(cached); vi.mocked(readMetrics).mockResolvedValue(cached);
  const fallback = vi.fn().mockResolvedValue(undefined);
  const hook = renderHook(() => useDeviceStats('owner', devices, '7d', '', fallback));
  expect(hook.result.current.metrics.mac?.summaries.today).toBe(summary);
  await waitFor(() => expect(hook.result.current.metrics.mac?.summaries['7d']).toBe(summary));
  expect(vi.mocked(request).mock.calls.every(([path]: Parameters<typeof request>) => String(path).startsWith('relay/devices/mac/'))).toBe(true);
  expect(fallback).not.toHaveBeenCalled(); expect(writeMetrics).toHaveBeenCalled(); hook.unmount();
});
it('uses the shared activity refresh when summaries are unsupported or 404, retaining last good stats', async () => {
  vi.mocked(readMetrics).mockResolvedValue({ mac: { summaries: { today: summary } } });
  vi.mocked(request).mockImplementation(async (path: RequestInfo) => {
    if (String(path).endsWith('/healthz')) return { capabilities: { statsSummary: true } };
    if (String(path).includes('/stats/')) throw { statusCode: 404 };
    return {};
  });
  const fallback = vi.fn().mockResolvedValue(undefined);
  const hook = renderHook(() => useDeviceStats('owner', devices, '7d', '', fallback));
  await waitFor(() => expect(fallback).toHaveBeenCalledWith('mac'));
  expect(hook.result.current.metrics.mac?.partial).toBe(true);
  expect(hook.result.current.metrics.mac?.summaries.today).toBe(summary); hook.unmount();
});
it('restores offline snapshots without network reads', async () => {
  vi.mocked(readMetrics).mockResolvedValue({ mac: { summaries: { today: summary } } });
  const hook = renderHook(() => useDeviceStats('owner', [{ ...devices[0]!, connected: false }], 'today', '', vi.fn()));
  await waitFor(() => expect(hook.result.current.metrics.mac?.summaries.today).toBe(summary));
  expect(request).not.toHaveBeenCalled(); hook.unmount();
});
it('stops late responses and clears account metrics on the upstream logout event', async () => {
  let resolve!: (value: unknown) => void;
  vi.mocked(request).mockImplementation(() => new Promise(done => { resolve = done; }));
  const hook = renderHook(() => useDeviceStats('owner', devices, 'today', '', vi.fn()));
  await waitFor(() => expect(request).toHaveBeenCalled());
  await act(async () => { window.dispatchEvent(new Event('pockymoe-account-logout')); resolve({ capabilities: { statsSummary: true } }); });
  expect(clearMetrics).toHaveBeenCalledWith('owner'); expect(hook.result.current.metrics).toEqual({}); hook.unmount();
});
it('pauses hidden probes, reads stats and their latency every 60s, and debounces completions without an extra initial read', async () => {
  vi.useFakeTimers();
  const hidden = vi.spyOn(document, 'hidden', 'get').mockReturnValue(false);
  const hook = renderHook(({ completed }) => useDeviceStats('owner', devices, 'today', completed, vi.fn()), { initialProps: { completed: '' } });
  const statReads = () => vi.mocked(request).mock.calls.filter(([path]: Parameters<typeof request>) => String(path).includes('/stats/')).length;
  const healthReads = () => vi.mocked(request).mock.calls.filter(([path]: Parameters<typeof request>) => String(path).endsWith('/healthz')).length;
  try {
    await act(async () => { await vi.advanceTimersByTimeAsync(0); });
    expect(statReads()).toBe(3); expect(healthReads()).toBe(1);
    // No separate latency poll: the device is not asked between rounds.
    await act(async () => { await vi.advanceTimersByTimeAsync(30_000); });
    expect(statReads()).toBe(3); expect(healthReads()).toBe(1);
    await act(async () => { await vi.advanceTimersByTimeAsync(30_000); });
    expect(statReads()).toBe(6); expect(healthReads()).toBe(2);
    hidden.mockReturnValue(true);
    await act(async () => { await vi.advanceTimersByTimeAsync(60_000); });
    expect(statReads()).toBe(6); expect(healthReads()).toBe(2);
    hidden.mockReturnValue(false);
    hook.rerender({ completed: '2026-11-01T00:00:00Z' });
    await act(async () => { await vi.advanceTimersByTimeAsync(2000); });
    expect(statReads()).toBe(9);
  } finally { hook.unmount(); hidden.mockRestore(); vi.useRealTimers(); }
});
it('reads every device first, then refreshes only the device whose page is open', async () => {
  vi.useFakeTimers();
  const hidden = vi.spyOn(document, 'hidden', 'get').mockReturnValue(false);
  const two = [...devices, { id: 'nas', name: 'NAS', connected: true, lastHeartbeatAt: null }];
  const hook = renderHook(() => useDeviceStats('owner', two, 'today', '', vi.fn(), '', 'nas'));
  const reads = (device: string) => vi.mocked(request).mock.calls.filter(([path]: Parameters<typeof request>) => String(path).startsWith(`relay/devices/${device}/`)).length;
  try {
    await act(async () => { await vi.advanceTimersByTimeAsync(0); });
    const mac = reads('mac'), nas = reads('nas');
    expect(mac).toBeGreaterThan(0); expect(nas).toBeGreaterThan(0);
    await act(async () => { await vi.advanceTimersByTimeAsync(60_000); });
    expect(reads('mac')).toBe(mac);
    expect(reads('nas')).toBeGreaterThan(nas);
  } finally { hook.unmount(); hidden.mockRestore(); vi.useRealTimers(); }
});
it('keeps All time unsupported separate from finite summaries and requests the lifetime fallback', async () => {
  vi.mocked(request).mockImplementation(async (path: RequestInfo) => {
    if (String(path).endsWith('/healthz')) return { capabilities: { statsSummary: true } };
    if (String(path).includes('range=all')) throw { statusCode: 400 };
    return summary;
  });
  const fallback = vi.fn().mockResolvedValue(undefined);
  const hook = renderHook(() => useDeviceStats('owner', devices, 'all', '', fallback));
  await waitFor(() => expect(fallback).toHaveBeenCalledWith('mac'));
  expect(hook.result.current.metrics.mac?.allUnsupported).toBe(true);
  expect(hook.result.current.metrics.mac?.summaries['24h']).toBe(summary);
  expect(hook.result.current.metrics.mac?.unavailable).toBe(false); hook.unmount();
});
it('caches origins separately and rejects legacy responses that silently ignore the origin query', async () => {
  let echo = false;
  const base = { ...summary, byOrigin: [{ origin: 'guest', turns: 1, tokens: 10, costUsd: 1 }] };
  vi.mocked(request).mockImplementation(async (path: RequestInfo) => {
    if (String(path).endsWith('/healthz')) return { capabilities: { statsSummary: true } };
    if (String(path).includes('origin=guest')) return { ...base, origin: echo ? 'guest' : 'all' };
    return base;
  });
  const hook = renderHook(() => useDeviceStats('owner', devices, '7d', '', vi.fn(), 'guest'));
  await waitFor(() => expect(request).toHaveBeenCalledWith(expect.stringContaining('origin=guest'), expect.anything()));
  expect(hook.result.current.metrics.mac?.originSummaries?.guest).toBeUndefined();
  echo = true; act(() => hook.result.current.refresh());
  await waitFor(() => expect(hook.result.current.metrics.mac?.originSummaries?.guest?.['7d']?.origin).toBe('guest'));
  expect(hook.result.current.metrics.mac?.summaries['7d']).toBe(base); hook.unmount();
});
it('tracks per-device pending and settled progress as devices answer incrementally', async () => {
  const two = [
    { id: 'fast', name: 'Fast', connected: true, lastHeartbeatAt: null },
    { id: 'slow', name: 'Slow', connected: true, lastHeartbeatAt: null },
  ];
  let resolveSlow!: (value: unknown) => void;
  vi.mocked(request).mockImplementation(async (path: RequestInfo) => {
    const url = String(path);
    if (url.endsWith('/healthz')) return { version: '0.14.6', capabilities: { statsSummary: true } };
    if (url.includes('management')) return { runningVersion: '0.14.6' };
    if (url.startsWith('relay/devices/slow/') && url.includes('range=today')) {
      return new Promise(resolve => { resolveSlow = resolve; });
    }
    return summary;
  });
  const hook = renderHook(() => useDeviceStats('owner', two, 'today', '', vi.fn()));
  // Before hydration completes, connected devices are already marked pending.
  expect(hook.result.current.pendingIds.has('fast')).toBe(true);
  expect(hook.result.current.pendingIds.has('slow')).toBe(true);
  // Fast settles while slow is still pending.
  await waitFor(() => expect(hook.result.current.settledIds.has('fast')).toBe(true));
  expect(hook.result.current.pendingIds.has('fast')).toBe(false);
  expect(hook.result.current.pendingIds.has('slow')).toBe(true);
  await act(async () => { resolveSlow(summary); });
  await waitFor(() => expect(hook.result.current.pendingIds.size).toBe(0));
  expect(hook.result.current.settledIds.has('slow')).toBe(true);
  hook.unmount();
});
it('falls back to nearest calendar range when an older device rejects rolling 24h or custom with 400', async () => {
  const todaySummary = { ...summary, range: 'today' as const, daily: [{ date: '2026-11-30', turns: 4, failed: 0, tokens: 400, costUsd: 0.2 }] };
  const sevenSummary = { ...summary, range: '7d' as const };
  vi.mocked(request).mockImplementation(async (path: RequestInfo) => {
    const url = String(path);
    if (url.endsWith('/healthz')) return { version: '0.14.10', capabilities: { statsSummary: true } };
    if (url.includes('management')) return { runningVersion: '0.14.10' };
    if (url.includes('range=24h') || url.includes('range=custom')) throw { statusCode: 400 };
    if (url.includes('range=today')) return todaySummary;
    if (url.includes('range=7d')) return sevenSummary;
    return summary;
  });
  const hook = renderHook(() => useDeviceStats('owner', devices, '24h', '', vi.fn()));
  await waitFor(() => expect(hook.result.current.metrics.mac?.summaries['24h']?.range).toBe('today'));
  expect(hook.result.current.metrics.mac?.summaries['24h']?.fallbackFromRange).toBe('24h');
  expect(hook.result.current.metrics.mac?.unavailable).toBe(false);
  hook.unmount();

  const customHook = renderHook(() => useDeviceStats('owner', devices, { range: 'custom', custom: { value: 5, unit: 'd' } }, '', vi.fn()));
  await waitFor(() => expect(customHook.result.current.metrics.mac?.summaries['custom:5d']?.range).toBe('7d'));
  expect(customHook.result.current.metrics.mac?.summaries['custom:5d']?.fallbackFromRange).toBe('custom');
  customHook.unmount();
});
