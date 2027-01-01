import { act, cleanup, renderHook, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { announcePortsChanged, publishPortMappingCount, usablePortCount, usePortMappingCount } from './portMappingCount';
import { fetchPortMappings, type PortMapping } from './portPreview';
import { clearDeviceResourceCache } from './useDeviceResource';

vi.mock('./portPreview', () => ({ fetchPortMappings: vi.fn() }));
const hidden = vi.spyOn(document, 'hidden', 'get');
const answer = (count: number) => vi.mocked(fetchPortMappings).mockResolvedValue({ mappings: Array.from({ length: count }, (_, id) => ({ id: String(id), active: true }) as PortMapping) });
beforeEach(() => { vi.clearAllMocks(); clearDeviceResourceCache(); hidden.mockReturnValue(false); answer(2); });
afterEach(cleanup);
const start = (props: Partial<Parameters<typeof usePortMappingCount>[1]> = {}) =>
  renderHook(value => usePortMappingCount('device', value), { initialProps: { enabled: true, paused: false, refreshKey: 'running', ...props } });

it('reads once, again when the turn state changes, and not for a fresh second reader', async () => {
  const view = start();
  await waitFor(() => expect(view.result.current).toBe(2));
  start();
  expect(fetchPortMappings).toHaveBeenCalledTimes(1);
  answer(3);
  view.rerender({ enabled: true, paused: false, refreshKey: 'idle' });
  await waitFor(() => expect(view.result.current).toBe(3));
  expect(fetchPortMappings).toHaveBeenCalledTimes(2);
});

it('leaves reading to the open manager and does not read again when it closes', () => {
  const view = start({ paused: true });
  act(() => publishPortMappingCount('device', 4));
  expect(view.result.current).toBe(4);
  view.rerender({ enabled: true, paused: false, refreshKey: 'running' });
  expect(fetchPortMappings).not.toHaveBeenCalled();
});

it('reads nothing on a hidden page until it is shown, or while disabled', async () => {
  start({ enabled: false });
  hidden.mockReturnValue(true);
  const view = start();
  expect(fetchPortMappings).not.toHaveBeenCalled();
  hidden.mockReturnValue(false);
  document.dispatchEvent(new Event('visibilitychange'));
  await waitFor(() => expect(view.result.current).toBe(2));
  expect(fetchPortMappings).toHaveBeenCalledTimes(1);
});

it('counts what can be used now once, whoever may open it, and says when it does not know', () => {
  const list = (...items: Partial<PortMapping>[]) => ({ mappings: items.map((item, id) => ({ id: String(id), ...item }) as PortMapping) });
  expect(usablePortCount(list(
    { active: true, sharing: { canShare: true, mode: 'public' } }, { active: true }, { id: '0', active: true },
    { active: false, health: 'online' }, { active: false, paused: { reason: 'serviceChanged', since: 1 } },
  ))).toBe(2);
  // Before long-term mappings: the health it reports.
  expect(usablePortCount(list({ health: 'online' }, { health: 'starting' }, { health: 'unreachable' }))).toBe(1);
  // Older still: a mapping alone does not say that it works.
  expect(usablePortCount(list({}))).toBeNull();
  expect(usablePortCount(list())).toBe(0);
  expect(usablePortCount({ ...list({ active: true }), activeCount: null })).toBeNull();
});

it('reads at once when the device announces a change, also one heard during a read or while hidden', async () => {
  const view = start();
  await waitFor(() => expect(view.result.current).toBe(2));
  let finish!: (value: { mappings: PortMapping[] }) => void;
  vi.mocked(fetchPortMappings).mockReturnValueOnce(new Promise(resolve => { finish = resolve; }));
  act(() => announcePortsChanged('another device'));
  expect(fetchPortMappings).toHaveBeenCalledTimes(1);
  act(() => announcePortsChanged('device'));
  act(() => announcePortsChanged('device'));
  expect(fetchPortMappings).toHaveBeenCalledTimes(2);
  answer(4);
  await act(async () => finish({ mappings: [] }));
  await waitFor(() => expect(view.result.current).toBe(4));
  expect(fetchPortMappings).toHaveBeenCalledTimes(3);
  hidden.mockReturnValue(true);
  answer(1);
  act(() => announcePortsChanged('device'));
  expect(fetchPortMappings).toHaveBeenCalledTimes(3);
  hidden.mockReturnValue(false);
  document.dispatchEvent(new Event('visibilitychange'));
  await waitFor(() => expect(view.result.current).toBe(1));
});

it('never passes an old number off as the present one', async () => {
  const view = start();
  expect(view.result.current).toBeUndefined();
  await waitFor(() => expect(view.result.current).toBe(2));
  view.rerender({ enabled: true, offline: true, paused: false, refreshKey: 'running' });
  expect(view.result.current).toBeNull();
  vi.mocked(fetchPortMappings).mockRejectedValue(new Error('offline'));
  view.rerender({ enabled: true, paused: false, refreshKey: 'idle' });
  await waitFor(() => expect(view.result.current).toBeNull());
  // Hidden for long: unknown from the moment it is shown until the answer.
  answer(3);
  act(() => announcePortsChanged('device'));
  await waitFor(() => expect(view.result.current).toBe(3));
  const now = Date.now();
  const clock = vi.spyOn(Date, 'now').mockReturnValue(now + 10 * 60_000);
  vi.mocked(fetchPortMappings).mockReturnValue(new Promise(() => {}));
  act(() => { document.dispatchEvent(new Event('visibilitychange')); });
  expect(view.result.current).toBeNull();
  clock.mockRestore();
});
