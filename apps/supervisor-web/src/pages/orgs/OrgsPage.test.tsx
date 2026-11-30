import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { MemoryRouter, Route, Routes } from 'react-router-dom';
import { beforeEach, expect, it, vi } from 'vitest';
import { setLocale } from '@pockymoe/thread-ui/i18n';
import type { OrgTrust } from '../../lib/orgActions';
import type { OrgSummary } from '../../lib/orgApi';
import { OrgsPage } from './OrgsPage';

const h = vi.hoisted(() => ({
  trust: null as unknown,
  org: null as unknown,
  list: { orgs: [] as unknown[], invitations: [] as unknown[] },
  members: [] as unknown[],
  projects: [] as unknown[],
  invitations: [] as unknown[],
  channels: [] as unknown[],
  actions: { acceptInvitation: vi.fn(async () => ({})), signGenesis: vi.fn(async () => ({})), resignPendingRevocations: vi.fn(async () => ({})),
    openChannel: vi.fn(async () => ({})), revokeChannel: vi.fn(async () => ({})), resignChannel: vi.fn(async () => ({})) },
}));
vi.mock('../../lib/api', () => ({
  ApiError: class extends Error {},
  relayModeActive: () => true,
  request: vi.fn(),
  fetchRelaySession: async () => ({ authenticated: true, user: { id: 'me', username: 'alice' } }),
}));
vi.mock('../../lib/accountVault', () => ({
  currentAccount: async () => ({ userId: 'me', accountKeyId: 'KEY-ME', accountPublicKey: 'PUB' }),
  safetyCode: async (key: string) => `CODE ${key.slice(0, 4)} 0000`,
  orgRosterPins: async () => ({}),
}));
vi.mock('../../desktop/WorkspacesFrame', () => ({ useDesktopWorkspaceLayout: () => false, WorkspacesFrame: ({ children }: { children: unknown }) => children }));
vi.mock('../../desktop/data', () => ({ useDesktopSelector: () => null }));
vi.mock('../../components/ProductHeader', () => ({ ProductHeader: ({ title }: { title: string }) => <header>{title}</header> }));
vi.mock('../../lib/orgApi', async (original) => ({
  ...(await original<typeof import('../../lib/orgApi')>()),
  orgApi: {
    list: async () => h.list,
    org: async () => h.org,
    members: async () => ({ members: h.members }),
    projects: async () => ({ projects: h.projects }),
    invitations: async () => ({ invitations: h.invitations }),
    projectMembers: async () => ({ members: [] }),
    audit: async () => ({ items: [] }),
    channels: async () => ({ channels: h.channels }),
  },
}));
vi.mock('../../lib/orgActions', async (original) => {
  const real = await original<typeof import('../../lib/orgActions')>();
  return { loadOrgTrust: async () => ({ trust: h.trust }), channelEnds: real.channelEnds, sameChannel: real.sameChannel, ...h.actions };
});

const org = (extra: Partial<OrgSummary> = {}): OrgSummary => ({ id: 'org-1', name: 'Acme', role: 'member', state: 'active', awaitingGenesis: false, rosterRevision: 2, rosterHash: 'h',
  frozenAtRevision: null, closedAt: null, disabledAt: null, requireSafetyCode: true, createdAt: '2026-01-01T00:00:00Z', ...extra });
const trust = (extra: Partial<OrgTrust> = {}): OrgTrust => ({
  chain: { head: { admins: [{ userId: 'boss', accountKeyId: 'KEY-BOSS' }] } } as never,
  pin: null, pinStatus: 'pinned', forkedAt: null, revocations: [], pendingRevocations: [], admin: false, channels: [], ...extra,
});

beforeEach(() => {
  setLocale('en', false);
  h.org = org(); h.trust = trust(); h.list = { orgs: [], invitations: [] };
  h.members = [{ userId: 'me', username: 'alice', role: 'member' }, { userId: 'boss', username: 'boss', role: 'admin' }];
  h.projects = [{ id: 'p1', name: 'Web', myRole: 'contributor' }];
  h.invitations = [];
  h.channels = [];
  for (const fn of Object.values(h.actions)) fn.mockClear();
});

const renderAt = (path: string) => render(<MemoryRouter initialEntries={[path]}><Routes>
  <Route path="/desktop/orgs" element={<OrgsPage />} /><Route path="/desktop/orgs/:orgId" element={<OrgsPage />} />
</Routes></MemoryRouter>);

it('a member sees projects and members, but no admin controls or activity', async () => {
  renderAt('/desktop/orgs/org-1');
  expect(await screen.findByRole('heading', { name: 'Acme', level: 1 })).toBeInTheDocument();
  const tabs = screen.getByRole('tablist');
  expect(within(tabs).getAllByRole('tab').map((t) => t.textContent)).toEqual(['Projects', 'Members']);
  expect(screen.getByText('Web')).toBeInTheDocument();
  expect(screen.queryByRole('button', { name: 'New project' })).toBeNull();
  expect(screen.queryByRole('button', { name: /More actions for Web/ })).toBeNull();
  fireEvent.click(within(tabs).getByRole('tab', { name: 'Members' }));
  await waitFor(() => expect(screen.getAllByTestId('org-member')).toHaveLength(2));
  expect(screen.queryByTestId('org-invite-form')).toBeNull();
  expect(screen.queryByRole('button', { name: /More actions for boss/ })).toBeNull();
  expect(screen.getByRole('button', { name: 'Leave organization' })).toBeEnabled();
});

it('an admin of the verified head gets the admin controls; the relay saying "admin" is not enough', async () => {
  h.org = org({ role: 'admin' });
  renderAt('/desktop/orgs/org-1');
  await screen.findByRole('heading', { name: 'Acme', level: 1 });
  expect(screen.queryByRole('button', { name: 'New project' })).toBeNull();
  expect(screen.getAllByRole('tab')).toHaveLength(2);
});

it('an admin sees New project, Activity, invitations and member menus', async () => {
  h.org = org({ role: 'admin' });
  h.trust = trust({ admin: true, chain: { head: { admins: [{ userId: 'me', accountKeyId: 'KEY-ME' }, { userId: 'boss', accountKeyId: 'KEY-BOSS' }] } } as never });
  h.invitations = [{ id: 'i1', login: 'carol', role: 'member', projects: [], status: 'sent', createdAt: '', acceptedAt: null, approvedAt: null, verifiedAt: null, inviteeVerifiedAt: null, expiresAt: '', invitedByUsername: 'alice', userId: null, username: null }];
  renderAt('/desktop/orgs/org-1?tab=members');
  await screen.findByRole('heading', { name: 'Acme', level: 1 });
  expect(screen.getAllByRole('tab').map((t) => t.textContent)).toEqual(['Projects', 'Members', 'Sandboxes', 'Activity']);
  expect(await screen.findByTestId('org-invite-form')).toBeInTheDocument();
  expect(screen.getByTestId('org-invitation-row')).toHaveTextContent('carol');
  fireEvent.click(screen.getByRole('button', { name: 'More actions for boss' }));
  expect(screen.getByRole('menuitem', { name: 'Remove as admin…' })).toBeEnabled();
  expect(screen.getByRole('menuitem', { name: 'Remove from organization…' })).toBeInTheDocument();
  fireEvent.click(screen.getByRole('tab', { name: 'Projects' }));
  expect(await screen.findByRole('button', { name: 'New project' })).toBeInTheDocument();
});

it('a frozen org says what happened, what still works and links the explanation', async () => {
  h.org = org({ role: 'admin', state: 'frozen', frozenAtRevision: 3 });
  h.trust = trust({ admin: true, forkedAt: 3, chain: { head: { admins: [{ userId: 'me', accountKeyId: 'KEY-ME' }, { userId: 'boss', accountKeyId: 'KEY-BOSS' }] } } as never });
  renderAt('/desktop/orgs/org-1?tab=members');
  const banner = await screen.findByTestId('org-frozen');
  expect(banner).toHaveTextContent('This organization is frozen');
  expect(banner).toHaveTextContent('revision 3');
  expect(banner).toHaveTextContent('Removing people, closing projects and other revocations still work');
  expect(within(banner).getByRole('link', { name: /How forks work/ })).toHaveAttribute('href', expect.stringContaining('orgs-and-projects.md#forks'));
  fireEvent.click(await screen.findByRole('button', { name: 'More actions for boss' }));
  expect(screen.getByRole('menuitem', { name: 'Remove as admin…' })).toBeDisabled();
});

it('a pin the relay rolled back stops everything with a warning', async () => {
  h.trust = trust({ pinStatus: 'rollback', pin: { revision: 4, rosterHash: 'x' } });
  renderAt('/desktop/orgs/org-1');
  expect(await screen.findByTestId('org-pin-mismatch')).toHaveTextContent('older than revision 4');
});

it('admins see revocations of former admins and sign them again', async () => {
  h.org = org({ role: 'admin' });
  h.trust = trust({ admin: true, pendingRevocations: [{} as never, {} as never] });
  renderAt('/desktop/orgs/org-1');
  const banner = await screen.findByTestId('org-pending-revocations');
  expect(banner).toHaveTextContent('2 revocations were signed by former admins');
  fireEvent.click(within(banner).getByRole('button', { name: 'Sign again' }));
  await waitFor(() => expect(h.actions.resignPendingRevocations).toHaveBeenCalledWith('org-1'));
});

it('lists invitations with the admin code check and the genesis waiting for me', async () => {
  h.list = {
    orgs: [org({ id: 'org-2', name: 'Beta', awaitingGenesis: true, namedFirstAdmin: true, role: null, state: 'awaitingGenesis' }), org()],
    invitations: [{ id: 'inv', orgId: 'org-3', orgName: 'Gamma', role: 'member', status: 'sent', invitedByUsername: 'zed', expiresAt: '', requireSafetyCode: true,
      admins: [{ userId: 'zed', username: 'zed', label: 'zed', accountKeyId: 'ZEDKEY', accountPublicKey: 'P' }], rosterPin: { revision: 1, rosterHash: 'h' } }],
  };
  renderAt('/desktop/orgs');
  const invitation = await screen.findByTestId('org-invitation');
  expect(invitation).toHaveTextContent('zed invited you to Gamma');
  await waitFor(() => expect(within(invitation).getByText('CODE ZEDK 0000')).toBeInTheDocument());
  fireEvent.click(within(invitation).getByRole('button', { name: 'They match, confirm' }));
  await waitFor(() => expect(h.actions.acceptInvitation).toHaveBeenCalledWith(expect.objectContaining({ id: 'inv' }), 'ZEDKEY', 'CODE ZEDK 0000'));
  const genesis = screen.getByTestId('org-genesis');
  expect(genesis).toHaveTextContent('Beta is waiting for its first admin list');
  fireEvent.click(within(genesis).getByRole('button', { name: 'Sign as first admin' }));
  await waitFor(() => expect(h.actions.signGenesis).toHaveBeenCalledWith(expect.objectContaining({ id: 'org-2' }), 'alice'));
  // Orgs waiting for their genesis are not listed as mine yet.
  expect(screen.getAllByRole('link', { name: /Acme/ })).toHaveLength(1);
  expect(screen.queryByRole('link', { name: /Beta/ })).toBeNull();
});

// ---------------------------------------------------------------------------
// Channels between projects

const P = '3c9d2e14-8a7b-4c6d-a5e4-f30112233445', Q = '7e1f0a2b-3c4d-4e5f-8a9b-0c1d2e3f4a5b';
const record = (extra: Record<string, unknown> = {}) => ({ version: 1, channelId: 'c1', orgId: 'org-1', projectA: P, projectB: Q, direction: 'both', createdAt: 1, rosterRevision: 2, signerAccountKeyId: 'KEY-ME', signature: '', ...extra });
const listed = (extra: Record<string, unknown> = {}) => ({ channelId: 'c1', projectA: P, projectAName: 'Web', projectB: Q, projectBName: 'API', direction: 'both', createdAt: 1, status: 'live', ...extra });
const asAdmin = (channels: unknown[] = []) => {
  h.org = org({ role: 'admin' });
  h.projects = [{ id: P, name: 'Web', myRole: null }, { id: Q, name: 'API', myRole: null }];
  h.trust = trust({ admin: true, channels: channels as never, chain: { head: { admins: [{ userId: 'me', accountKeyId: 'KEY-ME' }] } } as never });
};
const openDialog = async () => {
  fireEvent.click(await screen.findByRole('button', { name: 'Open channel…' }));
  return screen.findByRole('dialog', { name: 'Open a channel between projects' });
};

it('opening a channel: both ways by default, one way says it carries no replies, and the same project or an open channel cannot be signed', async () => {
  asAdmin([{ record: record(), revoked: false, signerCurrent: true }]);
  h.channels = [listed()];
  renderAt('/desktop/orgs/org-1');
  expect(await screen.findByTestId('org-channel')).toHaveTextContent('Web ↔ API');
  const dialog = await openDialog();
  const sign = within(dialog).getByRole('button', { name: 'Sign and open' });
  // Web and API both ways is already open.
  expect(within(dialog).getByRole('radio', { name: 'Both ways' })).toHaveAttribute('aria-checked', 'true');
  expect(within(dialog).getByTestId('channel-exists')).toHaveTextContent('This channel is already open.');
  expect(sign).toBeDisabled();
  fireEvent.click(within(dialog).getByRole('radio', { name: 'Only Web → API' }));
  expect(within(dialog).queryByTestId('channel-exists')).toBeNull();
  expect(within(dialog).getByTestId('channel-direction-hint')).toHaveTextContent('Threads of Web can write to threads of API, but API cannot answer: a one-way channel carries no replies.');
  expect(sign).toBeEnabled();
  fireEvent.click(sign);
  await waitFor(() => expect(h.actions.openChannel).toHaveBeenCalledWith('org-1', P, Q, 'aToB'));
});

it('the same project twice is refused in the form', async () => {
  asAdmin();
  renderAt('/desktop/orgs/org-1');
  const dialog = await openDialog();
  expect(within(dialog).getByTestId('channel-direction-hint')).toHaveTextContent('Threads of Web and of API can write to each other, and answer.');
  const second = within(dialog).getByRole('combobox', { name: 'Other project' });
  fireEvent.click(second);
  fireEvent.click(await screen.findByRole('option', { name: 'Web' }));
  expect(within(dialog).getByTestId('channel-same')).toHaveTextContent('Choose two different projects.');
  expect(within(dialog).getByRole('button', { name: 'Sign and open' })).toBeDisabled();
});

it('with one open project there is nothing to link, and the reason is on the mark', async () => {
  asAdmin();
  h.projects = [{ id: P, name: 'Web', myRole: null }];
  renderAt('/desktop/orgs/org-1');
  expect(await screen.findByRole('button', { name: 'Open channel…' })).toBeDisabled();
});

it('revoking a channel asks first, and cancelling signs nothing', async () => {
  asAdmin([{ record: record({ direction: 'aToB' }), revoked: false, signerCurrent: true }]);
  h.channels = [listed({ direction: 'aToB' }), listed({ channelId: 'c2', status: 'revoked' })];
  renderAt('/desktop/orgs/org-1');
  const row = (await screen.findAllByTestId('org-channel')).find((r) => r.dataset.status === 'live')!;
  expect(row).toHaveTextContent('Web → API');
  expect(row).toHaveTextContent('One way, no replies from API');
  expect(screen.getByTestId('org-channels-ended')).toHaveTextContent('Revoked');
  const revoke = async () => {
    fireEvent.click(within(row).getByRole('button', { name: 'More actions for Web → API' }));
    fireEvent.click(screen.getByRole('menuitem', { name: 'Revoke channel…' }));
    return screen.findByRole('alertdialog', { name: 'Revoke the channel Web → API?' }).catch(() => screen.findByRole('dialog', { name: 'Revoke the channel Web → API?' }));
  };
  let confirm = await revoke();
  fireEvent.click(within(confirm).getByRole('button', { name: 'Cancel' }));
  await waitFor(() => expect(screen.queryByRole('button', { name: 'Revoke' })).toBeNull());
  expect(h.actions.revokeChannel).not.toHaveBeenCalled();
  confirm = await revoke();
  fireEvent.click(within(confirm).getByRole('button', { name: 'Revoke' }));
  await waitFor(() => expect(h.actions.revokeChannel).toHaveBeenCalledWith('org-1', 'c1'));
});

it('a channel whose signer left the admins is offered for signing again', async () => {
  asAdmin([{ record: record(), revoked: false, signerCurrent: false }]);
  h.channels = [listed()];
  renderAt('/desktop/orgs/org-1');
  const note = await screen.findByText(/Signed by someone who is no longer an admin/);
  fireEvent.click(within(note).getByRole('button', { name: 'Sign again' }));
  await waitFor(() => expect(h.actions.resignChannel).toHaveBeenCalledWith('org-1', 'c1'));
});

it('a member sees the live channels of their projects, without admin controls', async () => {
  h.channels = [listed()];
  renderAt('/desktop/orgs/org-1');
  expect(await screen.findByTestId('org-channel')).toHaveTextContent('Web ↔ API');
  expect(screen.queryByRole('button', { name: 'Open channel…' })).toBeNull();
  expect(screen.queryByRole('button', { name: /More actions for Web ↔ API/ })).toBeNull();
});
