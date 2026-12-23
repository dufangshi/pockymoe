import { act, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { MemoryRouter, Route, Routes, useLocation } from 'react-router-dom';
import type { RelayAccessGrantDto, RelayPortalSummaryDto, RelaySessionShareDto } from '@pockymoe/shared';

const state = vi.hoisted(() => ({ portal: vi.fn(), inbox: vi.fn(), acceptGrant: vi.fn() }));
vi.mock('../lib/api', () => ({
  enableRelayMode: vi.fn(),
  fetchRelayPortal: state.portal,
  fetchSiteInbox: state.inbox,
  acceptRelayGrant: state.acceptGrant,
  acceptRelayShare: vi.fn(),
  declineRelayGrant: vi.fn(),
  declineRelayShare: vi.fn(),
  setSelectedRelayDeviceId: vi.fn(),
  setSelectedRelayThreadId: vi.fn(),
  relayModeActive: () => true,
}));
vi.mock('../components/inbox/useSiteInbox', () => ({ announceSiteInboxChanged: vi.fn() }));
vi.mock('../components/ProductHeader', () => ({ ProductHeader: ({ title }: { title: string }) => <header>{title}</header> }));
import { SharePendingPage } from './SharePendingPage';

const grant = {
  id: 'g1', ownerUserId: 'u-owner', ownerUsername: 'alwyn', targetUserId: 'me', targetUsername: 'me', deviceId: 'dev', deviceName: 'Laptop',
  deviceConnected: true, scope: 'workspace', threadId: null, threadTitle: null, workspaceId: 'web', workspaceLabel: 'Web app',
  workspaceScope: 'all', workspaceIds: [], label: null, threadAccess: 'control', workspaceAccess: 'read', canCreateThreads: false,
  createdAt: 'now', revokedAt: null, expiresAt: null, lastAccessedAt: null, lastAccessedByUsername: null, accessEvents: [],
} as RelayAccessGrantDto;
// A thread share is repeated in sharedThreadsWithMe without a grant scope.
const share = { ...grant, id: 's1', threadId: 't1', threadTitle: 'Fix login', scope: undefined } as unknown as RelaySessionShareDto;
const portal = (rows: { grant?: Partial<RelayAccessGrantDto> | null }) => ({
  user: { id: 'me' }, devices: [], sharedByMe: [], sharedWithMe: [share], sharedDevicesWithMe: [],
  sharedThreadsWithMe: [share, ...(rows.grant === null ? [] : [{ ...grant, ...rows.grant }])],
}) as unknown as RelayPortalSummaryDto;

function Where() {
  const location = useLocation();
  return <p data-testid="where">{location.pathname + location.search}</p>;
}
function renderAt(path: string) {
  return render(
    <MemoryRouter initialEntries={[path]}>
      <Routes><Route path="/shared-pending" element={<SharePendingPage />} /><Route path="*" element={<Where />} /></Routes>
    </MemoryRouter>,
  );
}

beforeEach(() => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
  state.portal.mockReset();
  state.acceptGrant.mockReset();
  state.inbox.mockResolvedValue({ unreadCount: 0, actionableCount: 0, items: [] });
});
afterEach(() => vi.useRealTimers());

it('opens a share that is already accepted', async () => {
  state.portal.mockResolvedValue(portal({}));
  renderAt('/shared-pending?kind=grant&id=g1');
  expect(await screen.findByRole('heading', { name: 'Accepted. Opening…' })).toBeVisible();
  expect(screen.getByText('alwyn shared the workspace “Web app” on Laptop with you.')).toBeVisible();
  await act(async () => { await vi.advanceTimersByTimeAsync(800); });
  expect(screen.getByTestId('where')).toHaveTextContent('/devices/dev/threads?workspaceId=web');
});

it('names a thread share from the relay’s repeated rows, and says when a share is gone', async () => {
  state.portal.mockResolvedValue(portal({}));
  const view = renderAt('/shared-pending?kind=share&id=s1');
  expect(await screen.findByText('alwyn shared the thread “Fix login” on Laptop with you.')).toBeVisible();
  view.unmount();
  state.portal.mockResolvedValue(portal({ grant: null }));
  renderAt('/shared-pending?kind=grant&id=g1');
  expect(await screen.findByText(/This share is no longer available/)).toBeVisible();
});

it('offers to accept an invitation the portal does not list yet, then opens it', async () => {
  state.portal.mockResolvedValue(portal({ grant: null }));
  state.inbox.mockResolvedValue({
    unreadCount: 1, actionableCount: 1,
    items: [{
      id: 'grant_invite:g1', kind: 'grant_invite', status: 'pending', actionable: true, unread: true,
      createdAt: 'now', updatedAt: 'now', title: '', summary: '', actorUsername: 'alwyn',
      payload: { grantId: 'g1', scope: 'workspace', ownerUsername: 'alwyn', deviceId: 'dev', deviceName: 'Laptop', workspaceId: 'web', workspaceLabel: 'Web app' },
    }],
  });
  state.acceptGrant.mockImplementation(async () => {
    state.portal.mockResolvedValue(portal({}));
    return { id: 'g1', acceptanceState: 'accepted' };
  });
  renderAt('/shared-pending?kind=grant&id=g1');
  expect(await screen.findByRole('heading', { name: 'alwyn invited you' })).toBeVisible();
  expect(screen.getByText('alwyn shared the workspace “Web app” on Laptop with you.')).toBeVisible();
  fireEvent.click(screen.getByRole('button', { name: 'Accept' }));
  expect(await screen.findByRole('heading', { name: 'Accepted. Opening…' })).toBeVisible();
  expect(state.acceptGrant).toHaveBeenCalledWith('g1');
  await act(async () => { await vi.advanceTimersByTimeAsync(800); });
  expect(screen.getByTestId('where')).toHaveTextContent('/devices/dev/threads?workspaceId=web');
});
