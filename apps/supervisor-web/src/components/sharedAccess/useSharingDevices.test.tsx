import { act, renderHook, waitFor } from '@testing-library/react';
import { beforeEach, expect, it, vi } from 'vitest';
import type { RelayPortalSummaryDto } from '@pockymoe/shared';

const state = vi.hoisted(() => ({ account: vi.fn(), browser: vi.fn(), devices: vi.fn() }));
vi.mock('../../lib/accountVault', () => ({ currentAccount: state.account, currentBrowser: state.browser }));
vi.mock('../../lib/sharedDeviceTrust', () => ({ sharingGrantDevices: state.devices }));
import { useSharingDevices } from './useSharingDevices';

const portal = (devices: Array<{ id: string; name: string; connected: boolean }>) =>
  ({ devices, sharedByMe: [], grantsByMe: [] }) as unknown as RelayPortalSummaryDto;

beforeEach(() => {
  state.account.mockReset().mockResolvedValue({ userId: 'me', accountKeyId: 'k', accountPublicKey: 'p' });
  state.browser.mockReset().mockResolvedValue({ browserId: 'b' });
  state.devices.mockReset().mockResolvedValue(['desk', 'old-mac', 'gone']);
});

it('names the protected devices the relay shows offline, from the vault, not the relay list', async () => {
  const { result } = renderHook(() => useSharingDevices(portal([
    { id: 'desk', name: 'Desk', connected: true },
    { id: 'old-mac', name: 'Old Mac', connected: false },
    { id: 'plain', name: 'Unprotected', connected: false },
  ])));
  await waitFor(() => expect(result.current.protectedIds.size).toBe(3));
  expect(result.current.locked).toBe(false);
  // Not protected → not needed; not listed → not called offline.
  expect(result.current.offline).toEqual([{ deviceId: 'old-mac', name: 'Old Mac' }]);
});

it('is locked, once for the account, when this browser has no account or browser key', async () => {
  state.browser.mockResolvedValue(null);
  const { result } = renderHook(() => useSharingDevices(portal([{ id: 'old-mac', name: 'Old Mac', connected: false }])));
  await waitFor(() => expect(result.current.locked).toBe(true));
  expect(result.current.offline).toEqual([]);
  expect(state.devices).not.toHaveBeenCalled();
  // An unlock reads the vault again.
  state.browser.mockResolvedValue({ browserId: 'b' });
  act(() => window.dispatchEvent(new CustomEvent('remote-codex-owner-unlocked', { detail: { deviceIds: [] } })));
  await waitFor(() => expect(result.current.locked).toBe(false));
  expect(result.current.offline).toEqual([{ deviceId: 'old-mac', name: 'Old Mac' }]);
});

it('reads nothing before the portal arrives', async () => {
  const { result } = renderHook(() => useSharingDevices(null));
  await act(async () => { await new Promise((done) => setTimeout(done, 10)); });
  expect(state.account).not.toHaveBeenCalled();
  expect(result.current.locked).toBe(false);
});
