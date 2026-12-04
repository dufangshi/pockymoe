import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { request } from '../../lib/api';
import { fetchDeviceResource } from '../../lib/useDeviceResource';
import type { DesktopDevice } from '../data/types';
import { clearMetrics, readMetrics, warmMetrics, writeMetrics } from './cache';
import {
  dateKey,
  isUnsupported,
  supportsHourly,
  supportsStats,
  type DeviceMetrics,
  type StatsRange,
  type StatsSummary,
  type StatsWindowSpec,
  type TurnOrigin,
} from './model';
import {
  buildStatsSummaryQuery,
  nearestCalendarRange,
  normalizeWindowSpec,
  windowStorageKey,
} from './windowing';

interface RoundProgress {
  key: string;
  pending: ReadonlySet<string>;
  settled: ReadonlySet<string>;
}

function isBadRequest(error: unknown): boolean {
  return typeof error === 'object' && error !== null && 'statusCode' in error && Number(error.statusCode) === 400;
}

function isRollingOrCustom(range: StatsRange): boolean {
  return range === '1h' || range === '24h' || range === 'custom';
}

/**
 * Statistics, version and latency of the account's devices. The first round reads
 * every online device; the 60 s refresh, a completion and a return to the tab read
 * only `pollOnly` when it is set (a device's own page), so a device the reader is
 * not looking at is not polled. Each round reads `/healthz` once per device, which
 * gives the latency; there is no separate latency poll.
 */
export function useDeviceStats(
  accountId: string,
  devices: readonly DesktopDevice[],
  rangeInput: StatsRange | StatsWindowSpec,
  completedAt: string,
  refreshActivity: (deviceId: string) => Promise<void>,
  origin: TurnOrigin | '' = '',
  pollOnly?: string,
) {
  const spec = useMemo(() => normalizeWindowSpec(rangeInput), [rangeInput]);
  const activeKey = windowStorageKey(spec);
  const timeZone = Intl.DateTimeFormat().resolvedOptions().timeZone || 'UTC';
  const [metrics, setMetrics] = useState<Record<string, DeviceMetrics>>(() => warmMetrics(accountId, timeZone));
  const latest = useRef(metrics); latest.current = metrics;
  const [hydrated, setHydrated] = useState(false);
  const [skeleton, setSkeleton] = useState(false);
  const [epoch, setEpoch] = useState(0);
  const refresh = useCallback(() => setEpoch(value => value + 1), []);
  const refreshRef = useRef<() => void>(() => {});
  const activityRef = useRef(refreshActivity); activityRef.current = refreshActivity;
  const pollOnlyRef = useRef(pollOnly); pollOnlyRef.current = pollOnly;
  const previousCompletion = useRef(completedAt);
  const signature = devices.map(d => `${d.id}:${d.connected}`).join('|');
  const roundKey = `${accountId}|${timeZone}|${activeKey}|${origin}|${epoch}|${signature}`;
  const [progress, setProgress] = useState<RoundProgress>(() => ({ key: '', pending: new Set(), settled: new Set() }));

  useEffect(() => {
    let disposed = false;
    void readMetrics(accountId, timeZone).then(value => { if (!disposed) { setMetrics(value); setHydrated(true); } });
    const logout = () => { disposed = true; latest.current = {}; setMetrics({}); void clearMetrics(accountId); };
    window.addEventListener('pockymoe-account-logout', logout);
    return () => { disposed = true; window.removeEventListener('pockymoe-account-logout', logout); };
  }, [accountId, timeZone]);

  useEffect(() => { const timer = setTimeout(() => setSkeleton(true), 200); return () => clearTimeout(timer); }, []);

  useEffect(() => {
    if (!hydrated) return;
    let stopped = false;
    let hasFetchedForeground = false;
    const pending = new Set<string>();
    const activePending = new Set<string>();
    const activeSettled = new Set<string>();
    const health = new Map<string, { capabilities?: { statsSummary?: boolean } }>();
    const controllers = new Set<AbortController>();
    const syncProgress = () => {
      if (stopped) return;
      setProgress({ key: roundKey, pending: new Set(activePending), settled: new Set(activeSettled) });
    };
    const settle = (id: string, foreground: boolean) => {
      if (!foreground || !activePending.delete(id)) return;
      activeSettled.add(id);
      syncProgress();
    };
    const patch = (id: string, value: Partial<DeviceMetrics>) => {
      if (stopped) return;
      const next = { ...latest.current, [id]: { summaries: {}, ...latest.current[id], ...value } };
      latest.current = next; setMetrics(next); void writeMetrics(accountId, timeZone, next);
    };
    const read = <T,>(id: string, path: string, signal: AbortSignal) => request<T>(`relay/devices/${encodeURIComponent(id)}/${path}`, { signal, cache: 'no-store' });

    const probe = async (device: DesktopDevice, stats: boolean, foreground = false, roundNow = new Date()) => {
      const key = `${device.id}:${stats}`;
      if (stopped || document.hidden || !device.connected || pending.has(key)) {
        if (stats) settle(device.id, foreground);
        return;
      }
      pending.add(key);
      const controller = new AbortController(); controllers.add(controller);
      const timeout = setTimeout(() => controller.abort(), 12_000);
      try {
        let capability = health.get(device.id);
        if (stats || !capability) {
          const start = performance.now();
          const result = await read<{ version?: string; capabilities?: { statsSummary?: boolean } }>(device.id, 'healthz', controller.signal);
          capability = result; health.set(device.id, result);
          patch(device.id, { latencyMs: Math.round(performance.now() - start), ...(result.version ? { version: result.version } : {}), checkedAt: new Date().toISOString(), unavailable: false });
        }
        if (!stats) return;
        const management = fetchDeviceResource(
          device.id,
          'management/supervisor',
          () => request<{ runningVersion?: string; latestVersion?: string; canUpdate?: boolean }>(
            `relay/devices/${encodeURIComponent(device.id)}/api/management/supervisor`,
            { cache: 'no-store' },
          ).then(status => ({ ...status, observedAt: performance.now() })),
        ).then(status => {
          patch(device.id, { ...(status.runningVersion ? { version: status.runningVersion } : {}), ...(status.latestVersion ? { latestVersion: status.latestVersion } : {}) });
        }).catch(() => undefined);
        let unsupported = !supportsStats(capability!);
        const fetchOrigin = async (effectiveSpec: StatsWindowSpec, fallbackFrom?: StatsRange) => {
          const base = latest.current[device.id]?.summaries[activeKey];
          if (!unsupported && origin && Array.isArray(base?.byOrigin)) {
            try {
              const summary = await read<StatsSummary>(device.id, buildStatsSummaryQuery(effectiveSpec, timeZone, origin, roundNow), controller.signal);
              // Older endpoints can ignore unknown query parameters. Never cache
              // their unfiltered totals as a selected origin's usage.
              if (summary.origin === origin) {
                const stored: StatsSummary = fallbackFrom ? { ...summary, fallbackFromRange: fallbackFrom } : summary;
                patch(device.id, {
                  originSummaries: {
                    ...latest.current[device.id]?.originSummaries,
                    [origin]: { ...latest.current[device.id]?.originSummaries?.[origin], [activeKey]: stored },
                  },
                });
              }
            } catch { /* Keep the previous selected-origin snapshot in place. */ }
          }
        };
        if (!unsupported) {
          const targets = new Map<string, StatsWindowSpec>();
          const baseline: StatsRange = spec.range === 'today' ? 'today' : '24h';
          targets.set(baseline, { range: baseline });
          targets.set('30d', { range: '30d' });
          targets.set('all', { range: 'all' });
          targets.set(activeKey, spec);

          await Promise.all([...targets.entries()].map(async ([targetKey, targetSpec]) => {
            try {
              const summary = await read<StatsSummary>(device.id, buildStatsSummaryQuery(targetSpec, timeZone, '', roundNow), controller.signal);
              patch(device.id, {
                summaries: { ...latest.current[device.id]?.summaries, [targetKey]: summary },
                partial: false,
                unavailable: false,
                ...(targetSpec.range === 'all' ? { allUnsupported: false } : {}),
              });
              if (targetKey === activeKey) {
                if (origin) await fetchOrigin(targetSpec);
                settle(device.id, foreground);
              }
            } catch (error) {
              if (isRollingOrCustom(targetSpec.range) && isBadRequest(error)) {
                // Older Supervisor does not recognize rolling/custom ranges: fall back to the nearest calendar range.
                const fallbackRange = nearestCalendarRange(targetSpec);
                try {
                  const fallbackSummary = await read<StatsSummary>(device.id, buildStatsSummaryQuery(fallbackRange, timeZone, '', roundNow), controller.signal);
                  const annotated: StatsSummary = { ...fallbackSummary, fallbackFromRange: targetSpec.range };
                  patch(device.id, {
                    summaries: {
                      ...latest.current[device.id]?.summaries,
                      [targetKey]: annotated,
                      [fallbackRange]: fallbackSummary,
                    },
                    partial: false,
                    unavailable: false,
                  });
                  if (targetKey === activeKey) {
                    if (origin) await fetchOrigin({ range: fallbackRange }, targetSpec.range);
                    settle(device.id, foreground);
                  }
                } catch (fallbackError) {
                  if (fallbackRange === 'all' && (isBadRequest(fallbackError) || isUnsupported(fallbackError))) {
                    patch(device.id, { allUnsupported: true });
                    if (targetKey === activeKey) settle(device.id, foreground);
                  } else if (isUnsupported(fallbackError)) {
                    unsupported = true;
                    if (targetKey === activeKey) settle(device.id, foreground);
                  } else {
                    if (targetKey === activeKey) settle(device.id, foreground);
                    throw fallbackError;
                  }
                }
              } else if (targetSpec.range === 'all' && (isBadRequest(error) || isUnsupported(error))) {
                patch(device.id, { allUnsupported: true });
                if (targetKey === activeKey) settle(device.id, foreground);
              } else if (isUnsupported(error)) {
                unsupported = true;
                if (targetKey === activeKey) settle(device.id, foreground);
              } else {
                if (targetKey === activeKey) settle(device.id, foreground);
                throw error;
              }
            }
          }));
        }
        if (unsupported) {
          patch(device.id, { partial: true });
          settle(device.id, foreground);
        }
        await management;
      } catch { if (!stopped) patch(device.id, { unavailable: true, latencyMs: undefined }); }
      finally {
        clearTimeout(timeout); controllers.delete(controller); pending.delete(key);
        if (stats) settle(device.id, foreground);
      }
    };

    const all = async (foreground = false) => {
      if (document.hidden) {
        if (foreground) { activePending.clear(); activeSettled.clear(); syncProgress(); }
        return;
      }
      if (foreground) {
        hasFetchedForeground = true;
        activePending.clear(); activeSettled.clear();
        for (const device of devices) if (device.connected) activePending.add(device.id);
        syncProgress();
      }
      const only = foreground ? undefined : pollOnlyRef.current;
      const roundDevices = devices.filter(d => d.connected && (!only || d.id === only));
      const roundNow = new Date();
      await Promise.allSettled(roundDevices.map(d => probe(d, true, foreground, roundNow)));
      if (stopped || document.hidden) return;
      const today = dateKey(new Date(), timeZone);
      const runtimeFallback = (spec.range === 'today' || spec.range === '24h' || spec.range === '1h') && devices.some(d => {
        const activeSummary = latest.current[d.id]?.summaries[activeKey];
        if (spec.range !== 'today' && activeSummary?.range !== 'today') return false;
        return !supportsHourly(activeSummary) || activeSummary.daily[0]?.date !== today;
      });
      await Promise.allSettled(
        roundDevices
          .filter(d => runtimeFallback || latest.current[d.id]?.partial || spec.range === 'all' && latest.current[d.id]?.allUnsupported)
          .map(d => activityRef.current(d.id)),
      );
    };

    refreshRef.current = () => { void all(false); };
    void all(true);
    const statsTimer = setInterval(() => { void all(false); }, 60_000);
    const visible = () => { if (!document.hidden) void all(!hasFetchedForeground); };
    const stop = () => { stopped = true; clearInterval(statsTimer); controllers.forEach(c => c.abort()); };
    document.addEventListener('visibilitychange', visible); window.addEventListener('pockymoe-account-logout', stop);
    return () => { stop(); refreshRef.current = () => {}; document.removeEventListener('visibilitychange', visible); window.removeEventListener('pockymoe-account-logout', stop); };
    // Only identity/presence changes should restart transport, never a name-only update.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [accountId, activeKey, epoch, hydrated, origin, signature, timeZone]);

  useEffect(() => {
    if (previousCompletion.current === completedAt) return;
    previousCompletion.current = completedAt;
    const timer = setTimeout(() => refreshRef.current(), 2000);
    return () => clearTimeout(timer);
  }, [completedAt]);

  // Before IndexedDB hydrates or before the new round's effect starts, treat
  // connected devices as pending so the UI never flashes empty/zeros between ranges.
  const { pendingIds, settledIds } = useMemo(() => {
    if (hydrated && progress.key === roundKey) return { pendingIds: progress.pending, settledIds: progress.settled };
    return { pendingIds: new Set(devices.filter(d => d.connected).map(d => d.id)), settledIds: new Set<string>() };
  }, [devices, hydrated, progress, roundKey]);

  return { metrics, hydrated, skeleton, timeZone, refresh, pendingIds, settledIds };
}
