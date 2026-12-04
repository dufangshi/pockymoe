import { act, renderHook } from '@testing-library/react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import type { RelayPortalSummaryDto } from '@pockymoe/shared';
import { fetchRelayPortal } from '../../lib/api';
import { SHARE_ATTENTION_REFRESH_MS, useAccountShareAttention } from './useAccountShareAttention';

vi.mock('../../lib/api', () => ({ fetchRelayPortal: vi.fn(), relayModeActive: () => true }));
vi.mock('./useShareAttention', () => ({ useShareAttention: () => ({ attention: new Map(), refresh: () => {} }) }));

function visibility(hidden: boolean) {
  act(() => {
    Object.defineProperty(document, 'hidden', { configurable: true, value: hidden });
    document.dispatchEvent(new Event('visibilitychange'));
  });
}

beforeEach(() => {
  vi.useFakeTimers();
  vi.mocked(fetchRelayPortal).mockReset().mockResolvedValue({ devices: [], sharedWithMe: [], sharedByMe: [] } as unknown as RelayPortalSummaryDto);
  Object.defineProperty(document, 'hidden', { configurable: true, value: false });
});
afterEach(() => {
  delete (document as unknown as { hidden?: boolean }).hidden;
  vi.useRealTimers();
});

it('reads the portal every 30 s only while the page is visible, and again on return', async () => {
  const hook = renderHook(() => useAccountShareAttention());
  await act(() => vi.advanceTimersByTimeAsync(0));
  expect(fetchRelayPortal).toHaveBeenCalledTimes(1);
  await act(() => vi.advanceTimersByTimeAsync(SHARE_ATTENTION_REFRESH_MS));
  expect(fetchRelayPortal).toHaveBeenCalledTimes(2);
  visibility(true);
  await act(() => vi.advanceTimersByTimeAsync(5 * SHARE_ATTENTION_REFRESH_MS));
  expect(fetchRelayPortal).toHaveBeenCalledTimes(2);
  expect(vi.getTimerCount()).toBe(0);
  visibility(false);
  await act(() => vi.advanceTimersByTimeAsync(0));
  expect(fetchRelayPortal).toHaveBeenCalledTimes(3);
  hook.unmount();
});
