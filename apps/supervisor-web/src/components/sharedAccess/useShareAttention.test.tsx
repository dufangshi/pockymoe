import { renderHook, waitFor } from '@testing-library/react';
import { beforeEach, expect, it, vi } from 'vitest';
import type { RelayPortalSummaryDto, RelaySessionShareDto } from '@pockymoe/shared';
import { sharedItems } from './model';

const state = vi.hoisted(() => ({ paired: vi.fn(), grants: vi.fn(), account: vi.fn(), reconciliation: 'active' }));
vi.mock('../../lib/sharedDeviceTrust', () => ({ isProtectedSharingDevice: state.paired }));
vi.mock('../../lib/signedSharing', () => ({
  deviceGrants: state.grants,
  recipientAccount: state.account,
  reconcileGrants: (rows: unknown[]) => [{ ...(rows[0] as object), state: state.reconciliation }],
}));
import { useShareAttention } from './useShareAttention';

const share = (id: string, extra: Partial<RelaySessionShareDto> = {}) => ({
  id, ownerUserId: 'me', ownerUsername: 'me', targetUserId: `u-${id}`, targetUsername: id, deviceId: 'dev', deviceName: 'Laptop', deviceConnected: true,
  threadId: `t-${id}`, threadTitle: id, workspaceId: null, workspaceLabel: null, label: null, threadAccess: 'control', workspaceAccess: 'none',
  createdAt: 'now', revokedAt: null, expiresAt: null, lastAccessedAt: null, lastAccessedByUsername: null, accessEvents: [], ...extra,
}) as RelaySessionShareDto;
const items = (rows: RelaySessionShareDto[]) => sharedItems({ user: { id: 'me' }, devices: [], sharedWithMe: [], sharedByMe: rows } as unknown as RelayPortalSummaryDto, 'out');

beforeEach(() => {
  state.paired.mockReset().mockResolvedValue(true);
  state.grants.mockReset().mockResolvedValue([]);
  state.account.mockReset().mockResolvedValue({ accountKeyId: 'k', accountPublicKey: 'p' });
  state.reconciliation = 'active';
});

it('flags a share its protected device does not hold, and rechecks only when a share changes', async () => {
  state.reconciliation = 'missing';
  const rows = [share('offline', { deviceConnected: false }), share('unsigned')];
  const { result, rerender } = renderHook(({ list }) => useShareAttention(list), { initialProps: { list: items(rows) } });
  await waitFor(() => expect(result.current.attention.get('share:unsigned')).toBe('missing'));
  expect(result.current.attention.has('share:offline')).toBe(false);
  const reads = state.grants.mock.calls.length;
  const before = result.current.attention;
  // A refresh with equal content: no new checks, the same map.
  rerender({ list: items(rows.map(row => ({ ...row, lastAccessedAt: 'later' }))) });
  await new Promise(done => setTimeout(done, 20));
  expect(state.grants.mock.calls.length).toBe(reads);
  expect(result.current.attention).toBe(before);
  // An accepted share that is signed needs nothing.
  state.reconciliation = 'active';
  rerender({ list: items([rows[0]!, share('unsigned', { threadAccess: 'read' })]) });
  await waitFor(() => expect(result.current.attention.size).toBe(0));
});


it('does not flag outgoing shares whose recipient has not accepted the invitation yet', async () => {
  const { result } = renderHook(() =>
    useShareAttention(items([share('unaccepted', { acceptanceState: 'pending' })])),
  );
  await new Promise((done) => setTimeout(done, 20));
  expect(result.current.attention.size).toBe(0);
});
