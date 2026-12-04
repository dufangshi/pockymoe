import { useEffect } from 'react';
import { relayDeviceIdFromPath } from '../../lib/relayRoutes';
import type { DesktopIndexStore } from './store';

/** Keeps these devices' event sockets open while the calling page is mounted
 *  (see `LiveDevices`). Order and repeats do not matter. */
export function useFocusedDevices(store: DesktopIndexStore | null | undefined, ids: readonly (string | null | undefined)[]) {
  const key = [...new Set(ids.filter((id): id is string => Boolean(id) && id !== 'local'))].sort().join('\n');
  useEffect(() => (store && key ? store.focusDevices(key.split('\n')) : undefined), [store, key]);
}

/** A device the reader went to: live while shown, and checked for real once
 *  each time they go to it (the relay rate-limits checks per device). */
export function useVisitedDevice(store: DesktopIndexStore | null | undefined, deviceId: string | null | undefined) {
  useFocusedDevices(store, [deviceId]);
  useEffect(() => { if (store && deviceId) void store.probeDevice(deviceId); }, [store, deviceId]);
}

/** The device the address names (`/devices/:id/…`): its workspaces, threads or a thread on it. */
export function useRouteDevice(store: DesktopIndexStore | null | undefined, pathname: string) {
  useVisitedDevice(store, relayDeviceIdFromPath(pathname));
}
