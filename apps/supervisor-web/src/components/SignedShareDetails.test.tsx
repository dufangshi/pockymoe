import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { beforeEach, expect, it, vi } from 'vitest';
import vectors from '../lib/fixtures/accountKeyVectors.json';
import type {
  RelaySessionShareDto,
  RelayPortalSummaryDto,
} from '@pockymoe/shared';
const state = vi.hoisted(() => ({
  sync: vi.fn(),
  revoke: vi.fn(),
  paired: vi.fn(),
  grants: vi.fn(),
  account: vi.fn(),
  ownerKey: vi.fn(),
  announce: vi.fn(),
  vaultDevices: vi.fn(async () => ['device']),
  reconciliation: 'missing',
}));
const account = { accountKeyId: vectors.account.accountKeyId, accountPublicKey: vectors.account.accountPublicKey };
vi.mock('../lib/sharedDeviceTrust', () => ({
  isProtectedSharingDevice: state.paired,
  sharingGrantDevices: () => state.vaultDevices(),
  sharingOwnerAccountKeyId: state.ownerKey,
}));
vi.mock('../lib/accountVault', () => ({ currentAccount: state.account }));
vi.mock('../lib/relayTransportCrypto', () => ({
  clearTransportKeyCache: vi.fn(),
}));
vi.mock('../lib/sharePending', async (actual) => ({
  ...(await actual<typeof import('../lib/sharePending')>()),
  announceSharingChanged: state.announce,
}));
vi.mock('../lib/signedSharing', () => ({
  RecipientAccountMissingError: class extends Error {},
  recipientAccount: state.account,
  deviceGrants: state.grants,
  reconcileGrants: (rows: any[]) => [
    { ...rows[0], state: state.reconciliation },
  ],
  syncDeviceGrant: state.sync,
  deleteDeviceGrant: state.revoke,
}));
import {
  SignedShareDetails,
  OrphanDeviceGrants,
} from './SignedShareDetails';
const row = {
  id: 'share',
  deviceId: 'device',
  deviceName: 'Laptop',
  targetUserId: 'recipient',
  targetUsername: 'Recipient',
  threadId: 'thread',
  threadAccess: 'control',
  workspaceAccess: 'none',
  deviceConnected: true,
} as RelaySessionShareDto;
beforeEach(() => {
  for (const mock of [
    state.sync,
    state.revoke,
    state.paired,
    state.grants,
    state.account,
    state.ownerKey,
    state.announce,
  ])
    mock.mockReset();
  state.paired.mockResolvedValue(true);
  state.account.mockResolvedValue(account);
  state.grants.mockResolvedValue([]);
  state.sync.mockResolvedValue({});
  state.revoke.mockResolvedValue(undefined);
  state.ownerKey.mockResolvedValue(account.accountKeyId);
  state.reconciliation = 'missing';
  state.vaultDevices.mockReset().mockResolvedValue(['device']);
  Object.defineProperty(navigator, 'clipboard', {
    configurable: true,
    value: { writeText: vi.fn().mockResolvedValue(undefined) },
  });
});

it('waits for the recipient to accept, with nothing for the owner to do', async () => {
  render(<SignedShareDetails kind="share" row={{ ...row, acceptanceState: 'pending' }} />);
  expect(await screen.findByText('Waiting for Recipient to accept')).toBeInTheDocument();
  await screen.findByRole('button', { name: 'Copy invite link' });
  expect(screen.getAllByRole('button')).toHaveLength(1);
});



it('says nothing about an accepted share that needs nothing', async () => {
  state.reconciliation = 'active';
  const { container, rerender } = render(<SignedShareDetails kind="share" row={row} />);
  await screen.findByRole('button', { name: 'Copy invite link' });
  await waitFor(() => expect(state.grants).toHaveBeenCalled());
  expect(container.querySelector('.signed-share-state')).toBeNull();
  // An unprotected device holds no grants to compare.
  state.paired.mockResolvedValue(false);
  state.grants.mockClear();
  rerender(<SignedShareDetails kind="share" row={{ ...row, threadAccess: 'read' }} />);
  await waitFor(() => expect(state.paired).toHaveBeenCalledTimes(2));
  expect(container.querySelector('.signed-share-state')).toBeNull();
  expect(state.grants).not.toHaveBeenCalled();
});

it('says once why the recipient cannot open a share the device has not signed, and fixes it with one action', async () => {
  render(<SignedShareDetails kind="share" row={row} />);
  expect(await screen.findByText('Recipient can\'t open this now')).toBeVisible();
  expect(screen.getByText(/Laptop is protected and only accepts shares you signed for it/)).toBeVisible();
  fireEvent.click(screen.getByRole('button', { name: 'Sign onto device' }));
  await waitFor(() => expect(state.sync).toHaveBeenCalledWith('share', row));
  await waitFor(() => expect(state.announce).toHaveBeenCalled());
});

it.each([
  ['changed', "Recipient's account key changed", 'Sign onto device'],
  ['different', 'Laptop still has the old permissions', 'Sign current permissions'],
])('signs a %s grant with one button', async (reconciliation, title, action) => {
  state.reconciliation = reconciliation;
  render(<SignedShareDetails kind="share" row={row} />);
  expect(await screen.findByText(title)).toBeVisible();
  fireEvent.click(screen.getByRole('button', { name: action }));
  await waitFor(() => expect(state.sync).toHaveBeenCalledWith('share', row));
});



it('asks an offline protected device nothing and offers no invite link for it', async () => {
  render(<SignedShareDetails kind="share" row={{ ...row, deviceConnected: false }} />);
  await waitFor(() => expect(state.account).toHaveBeenCalled());
  await act(async () => { await new Promise((done) => setTimeout(done, 20)); });
  expect(state.grants).not.toHaveBeenCalled();
  expect(screen.queryByRole('button', { name: 'Copy invite link' })).not.toBeInTheDocument();
});

it('does not clear or reload the details when a refresh brings an equal share', async () => {
  const rendered = render(<SignedShareDetails kind="share" row={row} />);
  expect(await screen.findByText('Recipient can\'t open this now')).toBeVisible();
  await screen.findByRole('button', { name: 'Copy invite link' });
  const loads = [state.grants.mock.calls.length, state.account.mock.calls.length, state.paired.mock.calls.length, state.ownerKey.mock.calls.length];
  // A portal refresh builds new row objects with the same content.
  for (let poll = 0; poll < 3; poll += 1) {
    rendered.rerender(<SignedShareDetails kind="share" row={{ ...row, lastAccessedAt: `2026-10-2${poll}T00:00:00Z` } as RelaySessionShareDto} />);
    expect(screen.getByText('Recipient can\'t open this now')).toBeVisible();
    expect(screen.getByRole('button', { name: 'Copy invite link' })).toBeVisible();
  }
  await act(async () => { await new Promise((done) => setTimeout(done, 20)); });
  expect([state.grants.mock.calls.length, state.account.mock.calls.length, state.paired.mock.calls.length, state.ownerKey.mock.calls.length]).toEqual(loads);
  // A real change checks again, and the last result stays until it answers.
  let answer!: (value: unknown[]) => void;
  state.grants.mockReturnValueOnce(new Promise((done) => { answer = done; }));
  rendered.rerender(<SignedShareDetails kind="share" row={{ ...row, threadAccess: 'read' }} />);
  await waitFor(() => expect(state.grants.mock.calls.length).toBe(loads[0]! + 1));
  expect(screen.getByText('Recipient can\'t open this now')).toBeVisible();
  await act(async () => answer([]));
});

it('copies a fragment-only identity-pinned thread invite', async () => {
  render(<SignedShareDetails kind="share" row={row} />);
  fireEvent.click(await screen.findByRole('button', { name: 'Copy invite link' }));
  await waitFor(() =>
    expect(navigator.clipboard.writeText).toHaveBeenCalledWith(
      `http://localhost:3000/shared#v=2&device=device&owner=${account.accountKeyId}&thread=thread`,
    ),
  );
  expect(
    await screen.findByRole('button', { name: 'Invite link copied' }),
  ).toBeVisible();
});

it('shows orphan device authorization and revokes it even when its relay row has disappeared', async () => {
  state.grants.mockResolvedValue([
    {
      grantId: 'orphan',
      relayRef: { kind: 'share', id: 'gone' },
      grantee: { label: 'Recipient' },
      expiresAt: null,
    },
  ]);
  const portal = {
    devices: [], // hidden by a compromised relay
    sharedByMe: [],
    grantsByMe: [],
  } as unknown as RelayPortalSummaryDto;
  const rendered = render(<OrphanDeviceGrants portal={portal} kind="share" />);
  // The relay does not list the device: the vault still names it, by its short ID.
  expect(await screen.findByText('The share with Recipient has ended, but unlisted device device still holds their signed grant.')).toBeVisible();
  // An equal portal from the next refresh reads no device again.
  const loads = state.grants.mock.calls.length;
  rendered.rerender(<OrphanDeviceGrants portal={{ ...portal, devices: [] }} kind="share" />);
  await act(async () => { await new Promise((done) => setTimeout(done, 20)); });
  expect(state.grants.mock.calls.length).toBe(loads);
  fireEvent.click(screen.getByRole('button', { name: 'Revoke' }));
  await waitFor(() =>
    expect(state.revoke).toHaveBeenCalledWith('device', 'orphan', 'unlisted device device'),
  );
});


it('hides copy invite when the handshake has no certificate-verified fingerprint', async () => {
  state.ownerKey.mockRejectedValue(new Error('Certificate required'));
  render(<SignedShareDetails kind="share" row={row} />);
  await screen.findByText('Recipient can\'t open this now');
  expect(screen.queryByRole('button', { name: 'Copy invite link' })).not.toBeInTheDocument();
});

it('refreshes reconciliation and orphan inventory after account browser unlock completes', async () => {
  const portal = { devices: [], sharedByMe: [], grantsByMe: [] } as unknown as RelayPortalSummaryDto;
  render(<><SignedShareDetails kind="share" row={row} /><OrphanDeviceGrants portal={portal} kind="share" /></>);
  await screen.findByText('Recipient can\'t open this now');
  const loaded = state.grants.mock.calls.length;
  state.reconciliation = 'active';
  act(() => window.dispatchEvent(new CustomEvent('remote-codex-owner-unlocked', { detail: { deviceIds: ['device'] } })));
  await waitFor(() => expect(screen.queryByText('Recipient can\'t open this now')).not.toBeInTheDocument());
  await waitFor(() => expect(state.grants.mock.calls.length).toBeGreaterThanOrEqual(loaded + 2));
});

it('shows why signing failed after its button', async () => {
  state.sync.mockRejectedValue(new Error('Device refused'));
  render(<SignedShareDetails kind="share" row={row} />);
  fireEvent.click(await screen.findByRole('button', { name: 'Sign onto device' }));
  fireEvent.click(await screen.findByRole('button', { name: 'Why it failed' }));
  expect(within(screen.getByRole('dialog', { name: 'Why it failed' })).getByText('Device refused')).toBeVisible();
});

it('reads each device once for shares and grants, skips one the relay shows offline, and says nothing for one that does not answer', async () => {
  state.vaultDevices.mockResolvedValue(['desk', 'old-mac', 'busy']);
  state.grants.mockImplementation(async (deviceId: string) => {
    if (deviceId === 'busy') throw new Error('busy is not answering. Try again when it is online.');
    return [
      { grantId: 'left-share', relayRef: { kind: 'share', id: 'gone' }, grantee: { label: 'Joe' }, expiresAt: null },
      { grantId: 'left-grant', relayRef: { kind: 'grant', id: 'gone-too' }, grantee: { label: 'Ann' }, expiresAt: null },
      { grantId: 'kept', relayRef: { kind: 'grant', id: 'live' }, grantee: { label: 'Bo' }, expiresAt: null },
    ];
  });
  const portal = {
    devices: [
      { id: 'desk', name: 'Desk', connected: true },
      { id: 'old-mac', name: 'Old Mac', connected: false },
      { id: 'busy', name: 'Busy box', connected: true },
    ],
    sharedByMe: [],
    grantsByMe: [{ id: 'live', deviceId: 'desk' }],
  } as unknown as RelayPortalSummaryDto;
  render(<OrphanDeviceGrants portal={portal} />);
  expect(await screen.findByText('The share with Joe has ended, but Desk still holds their signed grant.')).toBeVisible();
  expect(screen.getByText('The share with Ann has ended, but Desk still holds their signed grant.')).toBeVisible();
  expect(screen.queryByText(/Bo has ended/)).toBeNull();
  expect(state.grants.mock.calls.map(([id]) => id).sort()).toEqual(['busy', 'desk']);
  // No anonymous page-level mark for a background check.
  expect(screen.queryByText('Unavailable')).toBeNull();
  expect(screen.queryByRole('button', { name: 'Why it failed' })).toBeNull();
});

it('renders nothing when no device holds a leftover grant', async () => {
  const portal = { devices: [{ id: 'device', name: 'Laptop', connected: true }], sharedByMe: [], grantsByMe: [] } as unknown as RelayPortalSummaryDto;
  const { container } = render(<OrphanDeviceGrants portal={portal} />);
  await waitFor(() => expect(state.grants).toHaveBeenCalled());
  expect(container).toBeEmptyDOMElement();
});

it('names the device a share check could not reach instead of a bare Unavailable', async () => {
  state.grants.mockRejectedValue(new Error('Laptop is not answering. Try again when it is online.'));
  render(<SignedShareDetails kind="share" row={row} />);
  expect(await screen.findByText("Can't check on Laptop")).toBeVisible();
  fireEvent.click(screen.getByRole('button', { name: 'Why it failed' }));
  expect(within(screen.getByRole('dialog', { name: 'Why it failed' })).getByText('Laptop is not answering. Try again when it is online.')).toBeVisible();
});

it('leaves a check that failed for a locked account to the page notice', async () => {
  state.paired.mockRejectedValue(new Error('certificate'));
  state.account.mockResolvedValue(null);
  render(<SignedShareDetails kind="share" row={row} quietWhenLocked />);
  await waitFor(() => expect(state.paired).toHaveBeenCalled());
  await act(async () => { await new Promise((done) => setTimeout(done, 20)); });
  expect(screen.queryByText("Can't check on Laptop")).toBeNull();
});
