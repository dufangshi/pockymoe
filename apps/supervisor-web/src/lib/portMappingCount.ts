import { useCallback, useEffect, useRef, useSyncExternalStore } from 'react';
import { fetchPortMappings, type PortMapping } from './portPreview';
import { sessionRevision } from './sessionActor';
import { onDeviceResourceCacheClear } from './useDeviceResource';

const REFRESH_MS = 60_000;
/** Two missed reads: the number says nothing about now. */
const STALE_MS = 150_000;
const readings = new Map<string, { count: number | null; at: number }>();
const listeners = new Set<() => void>();
const notify = () => { for (const listener of listeners) listener(); };
const subscribe = (listener: () => void) => { listeners.add(listener); return () => { listeners.delete(listener); }; };
onDeviceResourceCacheClear(() => { readings.clear(); notify(); });

const changes = new Set<(deviceId: string) => void>();
/** The device said that its mappings or their state changed (`device.ports.changed`). */
export function announcePortsChanged(deviceId: string | null | undefined) {
  if (deviceId) for (const listener of [...changes]) listener(deviceId);
}
export function onPortsChanged(deviceId: string, run: () => void) {
  const listener = (changed: string) => { if (changed === deviceId) run(); };
  changes.add(listener);
  return () => { changes.delete(listener); };
}

/**
 * How many mappings can be used now, whoever may open them: the one definition
 * behind the Ports entry, the panel and the CLI's `activeCount`. `null`: unknown.
 * A Supervisor before long-term mappings only reports `health`; an older one
 * reports neither, and a mapping alone does not say that it works.
 */
export function usablePortCount({ mappings, activeCount }: { mappings: PortMapping[]; activeCount?: number | null }): number | null {
  if (activeCount === null || mappings.some(mapping => mapping.active === undefined && !mapping.health)) return null;
  return new Set(mappings.filter(mapping => mapping.active ?? mapping.health === 'online').map(mapping => mapping.id)).size;
}

export function publishPortMappingCount(deviceId: string, count: number | null) {
  readings.set(deviceId, { count, at: Date.now() });
  notify();
}

/**
 * The count for the rail: `null` when it is not known, `undefined` before the
 * first answer. Only the number is kept, never the mappings or their guest
 * links. Reads while the page is visible: when the device announces a change,
 * when `refreshKey` changes, and once a minute in case an announcement was
 * lost; `paused` while the manager is open, which publishes its own readings.
 */
export function usePortMappingCount(deviceId: string | null | undefined, { enabled, offline = false, paused, refreshKey }: {
  enabled: boolean;
  offline?: boolean;
  paused: boolean;
  refreshKey: string;
}): number | null | undefined {
  const count = useSyncExternalStore(subscribe, useCallback(() => (deviceId ? readings.get(deviceId)?.count : undefined), [deviceId]));
  const readFor = useRef(refreshKey);
  const reads = enabled && !offline;
  useEffect(() => {
    if (!deviceId || !reads || paused) return;
    const controller = new AbortController();
    let pending = false;
    let again = false;
    const refresh = (changed = false) => {
      const last = readings.get(deviceId);
      if (!document.hidden && typeof last?.count === 'number' && Date.now() - last.at > STALE_MS) publishPortMappingCount(deviceId, null);
      // A change heard meanwhile is read next, or when the page is shown.
      if (pending || document.hidden) { again ||= changed; return; }
      if (!changed && !again && readFor.current === refreshKey && last && Date.now() - last.at < REFRESH_MS) return;
      const revision = sessionRevision();
      pending = true;
      again = false;
      void fetchPortMappings(deviceId, controller.signal).then(list => {
        if (controller.signal.aborted || sessionRevision() !== revision) return;
        readFor.current = refreshKey;
        publishPortMappingCount(deviceId, usablePortCount(list));
      }).catch(() => {
        if (!controller.signal.aborted && sessionRevision() === revision) publishPortMappingCount(deviceId, null);
      }).finally(() => {
        pending = false;
        if (again && !controller.signal.aborted) refresh(true);
      });
    };
    refresh();
    const shown = () => refresh();
    const timer = window.setInterval(shown, REFRESH_MS);
    document.addEventListener('visibilitychange', shown);
    const stop = onPortsChanged(deviceId, () => refresh(true));
    return () => { controller.abort(); stop(); window.clearInterval(timer); document.removeEventListener('visibilitychange', shown); };
  }, [deviceId, reads, paused, refreshKey]);
  if (!enabled) return undefined;
  return offline ? null : count;
}
