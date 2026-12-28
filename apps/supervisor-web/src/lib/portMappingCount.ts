import { useCallback, useEffect, useRef, useSyncExternalStore } from 'react';
import { fetchPortMappings } from './portPreview';
import { sessionRevision } from './sessionActor';
import { onDeviceResourceCacheClear } from './useDeviceResource';

const REFRESH_MS = 60_000;
const readings = new Map<string, { count: number; at: number }>();
const listeners = new Set<() => void>();
const notify = () => { for (const listener of listeners) listener(); };
const subscribe = (listener: () => void) => { listeners.add(listener); return () => { listeners.delete(listener); }; };
onDeviceResourceCacheClear(() => { readings.clear(); notify(); });

export function publishPortMappingCount(deviceId: string, count: number) {
  readings.set(deviceId, { count, at: Date.now() });
  notify();
}

/**
 * How many ports the device has mapped, for the rail. Only the number is kept,
 * never the mappings or their guest links. Reads while the page is visible, once
 * a minute and when `refreshKey` changes; `paused` while the manager is open,
 * which publishes its own readings.
 */
export function usePortMappingCount(deviceId: string | null | undefined, { enabled, paused, refreshKey }: {
  enabled: boolean;
  paused: boolean;
  refreshKey: string;
}): number {
  const count = useSyncExternalStore(subscribe, useCallback(() => (deviceId ? readings.get(deviceId)?.count ?? 0 : 0), [deviceId]));
  const readFor = useRef(refreshKey);
  useEffect(() => {
    if (!deviceId || !enabled || paused) return;
    const controller = new AbortController();
    let pending = false;
    const refresh = () => {
      const last = readings.get(deviceId);
      if (document.hidden || pending || (readFor.current === refreshKey && last && Date.now() - last.at < REFRESH_MS)) return;
      const revision = sessionRevision();
      pending = true;
      void fetchPortMappings(deviceId, controller.signal).then(({ mappings }) => {
        if (controller.signal.aborted || sessionRevision() !== revision) return;
        readFor.current = refreshKey;
        publishPortMappingCount(deviceId, mappings.length);
      }).catch(() => {
        if (!controller.signal.aborted && readings.delete(deviceId)) notify();
      }).finally(() => { pending = false; });
    };
    refresh();
    const timer = window.setInterval(refresh, REFRESH_MS);
    document.addEventListener('visibilitychange', refresh);
    return () => { controller.abort(); window.clearInterval(timer); document.removeEventListener('visibilitychange', refresh); };
  }, [deviceId, enabled, paused, refreshKey]);
  return enabled ? count : 0;
}
