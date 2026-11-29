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
  actions: { acceptInvitation: vi.fn(async () => ({})), signGenesis: vi.fn(async () => ({})), resignPendingRevocations: vi.fn(async () => ({})) },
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
  },
}));
vi.mock('../../lib/orgActions', () => ({ loadOrgTrust: async () => ({ trust: h.trust }), ...h.actions }));

const org = (extra: Partial<OrgSummary> = {}): OrgSummary => ({ id: 'org-1', name: 'Acme', role: 'member', state: 'active', awaitingGenesis: false, rosterRevision: 2, rosterHash: 'h',
  frozenAtRevision: null, closedAt: null, disabledAt: null, requireSafetyCode: true, createdAt: '2026-01-01T00:00:00Z', ...extra });
const trust = (extra: Partial<OrgTrust> = {}): OrgTrust => ({
  chain: { head: { admins: [{ userId: 'boss', accountKeyId: 'KEY-BOSS' }] } } as never,
  pin: null, pinStatus: 'pinned', forkedAt: null, revocations: [], pendingRevocations: [], admin: false, ...extra,
});

beforeEach(() => {
  setLocale('en', false);
  h.org = org(); h.trust = trust(); h.list = { orgs: [], invitations: [] };
  h.members = [{ userId: 'me', username: 'alice', role: 'member' }, { userId: 'boss', username: 'boss', role: 'admin' }];
  h.projects = [{ id: 'p1', name: 'Web', myRole: 'contributor' }];
  h.invitations = [];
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
  expect(screen.getAllByRole('tab').map((t) => t.textContent)).toEqual(['Projects', 'Members', 'Activity']);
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
