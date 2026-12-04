import { renderHook } from '@testing-library/react';
import { expect, it, vi } from 'vitest';
import { useFocusedDevices, useRouteDevice } from './focus';
import type { DesktopIndexStore } from './store';

function fakeStore() {
  const releases = new Map<string, ReturnType<typeof vi.fn>>();
  const store = {
    focusDevices: vi.fn((ids: string[]) => { const release = vi.fn(); releases.set(ids.join(','), release); return release; }),
    probeDevice: vi.fn(async () => true),
  };
  return { store, releases, typed: store as unknown as DesktopIndexStore };
}

it('checks the routed device once per visit and keeps it live while routed', () => {
  const { store, releases, typed } = fakeStore();
  const hook = renderHook(({ path }) => useRouteDevice(typed, path), { initialProps: { path: '/devices/mac/threads/one' } });
  expect(store.probeDevice).toHaveBeenCalledTimes(1);
  expect(store.probeDevice).toHaveBeenLastCalledWith('mac');
  expect(store.focusDevices).toHaveBeenLastCalledWith(['mac']);
  // Another thread on the same device is the same visit.
  hook.rerender({ path: '/devices/mac/threads/two' });
  expect(store.probeDevice).toHaveBeenCalledTimes(1);
  expect(releases.get('mac')).not.toHaveBeenCalled();
  hook.rerender({ path: '/devices/nas/workspaces' });
  expect(store.probeDevice).toHaveBeenLastCalledWith('nas');
  expect(releases.get('mac')).toHaveBeenCalled();
  // A page without a device asks nothing and releases the last one.
  hook.rerender({ path: '/desktop/devices' });
  expect(store.probeDevice).toHaveBeenCalledTimes(2);
  expect(releases.get('nas')).toHaveBeenCalled();
  hook.unmount();
});

it('declares each device once, ignoring order, repeats and this browser\'s local device', () => {
  const { store, typed } = fakeStore();
  const hook = renderHook(({ ids }) => useFocusedDevices(typed, ids), { initialProps: { ids: ['nas', 'mac', 'nas', 'local', null] as (string | null)[] } });
  expect(store.focusDevices).toHaveBeenCalledTimes(1);
  expect(store.focusDevices).toHaveBeenLastCalledWith(['mac', 'nas']);
  hook.rerender({ ids: ['mac', 'nas'] });
  expect(store.focusDevices).toHaveBeenCalledTimes(1);
  expect(store.probeDevice).not.toHaveBeenCalled();
  hook.unmount();
});
