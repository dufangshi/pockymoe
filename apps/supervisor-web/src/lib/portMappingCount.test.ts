import { act, cleanup, renderHook, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { publishPortMappingCount, usePortMappingCount } from './portMappingCount';
import { fetchPortMappings, type PortMapping } from './portPreview';
import { clearDeviceResourceCache } from './useDeviceResource';

vi.mock('./portPreview', () => ({ fetchPortMappings: vi.fn() }));
const hidden = vi.spyOn(document, 'hidden', 'get');
const answer = (count: number) => vi.mocked(fetchPortMappings).mockResolvedValue({ mappings: Array(count).fill({}) as PortMapping[] });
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
