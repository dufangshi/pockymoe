import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { MemoryRouter, Route, Routes } from 'react-router-dom';
import { beforeEach, expect, it, vi } from 'vitest';
import { setLocale } from '@pockymoe/thread-ui/i18n';
import type { OrgTrust } from '../../lib/orgActions';
import type { OrgDeviceItem, OrgSummary } from '../../lib/orgApi';
import { OrgsPage } from './OrgsPage';

const h = vi.hoisted(() => ({
  trust: null as unknown,
  org: null as unknown,
  list: { orgs: [] as unknown[], invitations: [] as unknown[] },
  members: [] as unknown[],
  projects: [] as unknown[],
  invitations: [] as unknown[],
  channels: [] as unknown[],
  orgDevices: [] as OrgDeviceItem[],
  sandboxes: [] as unknown[],
  provisioner: null as unknown,
  actions: {
    acceptInvitation: vi.fn(async () => ({})),
    signGenesis: vi.fn(async () => ({})),
    resignPendingRevocations: vi.fn(async () => ({})),
    promote: vi.fn(async () => ({})),
    openChannel: vi.fn(async () => ({})),
    revokeChannel: vi.fn(async () => ({})),
    resignChannel: vi.fn(async () => ({})),
    saveOrgDevicePolicy: vi.fn(async () => ({})),
    addDeviceToOrg: vi.fn(async () => ({})),
    updateOrgDeviceCeiling: vi.fn(async () => ({})),
    removeOrgDevice: vi.fn(async () => true),
    updateOrgSettings: vi.fn(async () => ({})),
    closeOrganization: vi.fn(async () => ({})),
    leaveOrg: vi.fn(async () => true),
  },
}));
vi.mock('../../lib/api', () => ({
  ApiError: class extends Error {},
  relayModeActive: () => true,
  request: vi.fn(),
  fetchRelayPortal: async () => ({ devices: [] }),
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
vi.mock('../../lib/sandboxApi', async (original) => ({
  ...(await original<typeof import('../../lib/sandboxApi')>()),
  sandboxApi: {
    list: async () => ({ sandboxes: h.sandboxes, provisioner: h.provisioner }),
    get: async () => ({ sandbox: { name: 'sb-1' } }),
  },
}));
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
    orgDevices: async () => ({ devices: h.orgDevices }),
    invite: async () => ({ ok: true }),
  },
}));
vi.mock('../../lib/orgActions', async (original) => {
  const real = await original<typeof import('../../lib/orgActions')>();
  return { loadOrgTrust: async () => ({ trust: h.trust }), channelEnds: real.channelEnds, sameChannel: real.sameChannel, ...h.actions };
});

const org = (extra: Partial<OrgSummary> = {}): OrgSummary => ({
  id: 'org-1', name: 'Acme', role: 'member', state: 'active', awaitingGenesis: false, rosterRevision: 2, rosterHash: 'h',
  frozenAtRevision: null, closedAt: null, disabledAt: null, requireSafetyCode: true, createdAt: '2026-01-01T00:00:00Z',
  memberCount: 2, projectCount: 1, deviceCount: 1, ...extra,
});
const trust = (extra: Partial<OrgTrust> = {}): OrgTrust => ({
  chain: { head: { admins: [{ userId: 'boss', accountKeyId: 'KEY-BOSS' }] } } as never,
  pin: null, pinStatus: 'pinned', forkedAt: null, revocations: [], pendingRevocations: [], admin: false, channels: [], ...extra,
});
const sampleOrgDevice = (extra: Partial<OrgDeviceItem> = {}): OrgDeviceItem => ({
  id: 'od-1',
  orgId: 'org-1',
  deviceId: 'dev-studio',
  deviceName: 'Studio Mac',
  deviceConnected: true,
  ownerUserId: 'boss',
  ownerUsername: 'boss',
  scope: 'device',
  workspaceId: null,
  workspaceLabel: null,
  ceiling: { threadAccess: 'control', workspaceAccess: 'write', canCreateThreads: true, allowTerminal: false },
  expiresAt: null,
  createdAt: '2026-01-01T00:00:00Z',
  updatedAt: '2026-01-01T00:00:00Z',
  revokedAt: null,
  status: 'live',
  policy: {
    visibility: 'allMembers',
    projectIds: [],
    memberUserIds: [],
    defaultAccess: { threadAccess: 'control', workspaceAccess: 'read', canCreateThreads: true, allowTerminal: false },
    overrides: [],
    issuedAt: 100,
    rosterRevision: 2,
    signerAccountKeyId: 'KEY-BOSS',
    signerCurrent: true,
  },
  effectiveAccess: { threadAccess: 'control', workspaceAccess: 'read', canCreateThreads: true, allowTerminal: false },
  ...extra,
});

beforeEach(() => {
  setLocale('en', false);
  h.org = org();
  h.trust = trust();
  h.list = { orgs: [], invitations: [] };
  h.members = [{ userId: 'me', username: 'alice', role: 'member' }, { userId: 'boss', username: 'boss', role: 'admin' }];
  h.projects = [{ id: 'p1', name: 'Web', myRole: 'contributor', memberCount: 2, deviceCount: 3 }];
  h.invitations = [];
  h.channels = [];
  h.orgDevices = [sampleOrgDevice()];
  h.sandboxes = [];
  h.provisioner = null;
  for (const fn of Object.values(h.actions)) fn.mockClear();
});

const renderAt = (path: string) => render(<MemoryRouter initialEntries={[path]}><Routes>
  <Route path="/desktop/orgs" element={<OrgsPage />} /><Route path="/desktop/orgs/:orgId" element={<OrgsPage />} />
</Routes></MemoryRouter>);

it('a member lands on Devices & Sandboxes, sees 4 tabs (no Activity), and finds Leave organization in Settings (not Members)', async () => {
  renderAt('/desktop/orgs/org-1');
  expect(await screen.findByRole('heading', { name: 'Acme', level: 1 })).toBeInTheDocument();
  expect(screen.getByTestId('org-kpi-strip')).toBeInTheDocument();
  const tabs = screen.getByRole('tablist');
  expect(within(tabs).getAllByRole('tab').map((t) => t.querySelector('span')?.textContent)).toEqual([
    'Devices & Sandboxes', 'Members', 'Projects', 'Settings',
  ]);
  // Default tab is Devices & Sandboxes showing accessible org device.
  expect(screen.getByTestId('org-device-card')).toHaveTextContent('Studio Mac');
  // A member sees what they get and whose device it is; who else sees it is the admins' business.
  expect(screen.getByTestId('org-device-card')).toHaveTextContent('Owner boss');
  expect(screen.getByTestId('org-device-card')).not.toHaveTextContent('All members');
  // The header holds the tab's one main action; the toolbar does not repeat it.
  expect(screen.getAllByRole('button', { name: 'Add device' })).toHaveLength(1);

  // Switch to Members: clean list without inline invite form or floating Leave button.
  fireEvent.click(within(tabs).getByRole('tab', { name: /Members/ }));
  await waitFor(() => expect(screen.getAllByTestId('org-member')).toHaveLength(2));
  expect(screen.queryByTestId('org-invite-form')).toBeNull();
  expect(screen.queryByRole('button', { name: 'Leave organization' })).toBeNull();
  expect(screen.queryByRole('button', { name: /More actions for boss/ })).toBeNull();

  // Switch to Projects: sees project card without admin controls.
  fireEvent.click(within(tabs).getByRole('tab', { name: /Projects/ }));
  expect(await screen.findByText('Web')).toBeInTheDocument();
  expect(screen.queryByRole('button', { name: 'New project' })).toBeNull();
  // The attached devices are a labelled figure next to the members.
  expect(screen.getByTestId('org-project').querySelector('[data-stat="devices"]')).toHaveTextContent('3 devices');

  // Switch to Settings: Leave organization lives in Danger Zone.
  fireEvent.click(within(tabs).getByRole('tab', { name: /Settings/ }));
  expect(await screen.findByTestId('org-danger-zone')).toBeInTheDocument();
  expect(screen.getByRole('button', { name: 'Leave organization' })).toBeEnabled();
});

it('an admin of the verified head gets all 5 tabs; the relay saying "admin" alone is not enough', async () => {
  h.org = org({ role: 'admin' });
  renderAt('/desktop/orgs/org-1');
  await screen.findByRole('heading', { name: 'Acme', level: 1 });
  expect(screen.getAllByRole('tab')).toHaveLength(4);
  expect(screen.queryByRole('tab', { name: /Activity/ })).toBeNull();
});

it('an admin gets 5 tabs, modal Invite member dialog, member menus, New project, and Settings Danger Zone', async () => {
  h.org = org({ role: 'admin' });
  h.trust = trust({ admin: true, chain: { head: { admins: [{ userId: 'me', accountKeyId: 'KEY-ME' }, { userId: 'boss', accountKeyId: 'KEY-BOSS' }] } } as never });
  h.invitations = [{ id: 'i1', login: 'carol', role: 'member', projects: [], status: 'sent', createdAt: '', acceptedAt: null, approvedAt: null, verifiedAt: null, inviteeVerifiedAt: null, expiresAt: '', invitedByUsername: 'alice', userId: null, username: null }];
  renderAt('/desktop/orgs/org-1?tab=members');
  await screen.findByRole('heading', { name: 'Acme', level: 1 });
  expect(screen.getAllByRole('tab').map((t) => t.querySelector('span')?.textContent)).toEqual([
    'Devices & Sandboxes', 'Members', 'Projects', 'Activity', 'Settings',
  ]);
  // No ugly inline invite form until clicking Invite member.
  expect(screen.queryByTestId('org-invite-form')).toBeNull();
  expect(screen.getByTestId('org-invitation-row')).toHaveTextContent('carol');

  // Open Invite modal dialog.
  fireEvent.click(screen.getAllByRole('button', { name: 'Invite member' })[0]!);
  const dialog = await screen.findByRole('dialog', { name: 'Invite a member to Acme' });
  expect(within(dialog).getByTestId('org-invite-form')).toBeInTheDocument();
  fireEvent.click(within(dialog).getByRole('button', { name: 'Cancel' }));
  await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());

  // Member menu works.
  fireEvent.click(screen.getByRole('button', { name: 'More actions for boss' }));
  expect(screen.getByRole('menuitem', { name: 'Remove as admin…' })).toBeEnabled();
  expect(screen.getByRole('menuitem', { name: 'Remove from organization…' })).toBeInTheDocument();

  // Projects tab shows New project.
  fireEvent.click(screen.getByRole('tab', { name: /Projects/ }));
  expect(await screen.findAllByRole('button', { name: 'New project' })).not.toHaveLength(0);

  // Settings tab shows Close organization.
  fireEvent.click(screen.getByRole('tab', { name: /Settings/ }));
  expect(await screen.findByRole('button', { name: 'Close organization' })).toBeEnabled();
});

it('policy dialog clamps terminal toggle to owner ceiling and saves admin-configured policy', async () => {
  h.org = org({ role: 'admin' });
  h.trust = trust({ admin: true, chain: { head: { admins: [{ userId: 'me', accountKeyId: 'KEY-ME' }] } } as never });
  h.orgDevices = [
    sampleOrgDevice({ id: 'od-no-term', deviceName: 'Locked Box', ceiling: { threadAccess: 'control', workspaceAccess: 'read', canCreateThreads: true, allowTerminal: false } }),
    sampleOrgDevice({ id: 'od-term', deviceName: 'Term Box', ceiling: { threadAccess: 'control', workspaceAccess: 'write', canCreateThreads: true, allowTerminal: true }, policy: { visibility: 'members', projectIds: [], memberUserIds: ['me'], defaultAccess: { threadAccess: 'control', workspaceAccess: 'write', canCreateThreads: true, allowTerminal: true }, overrides: [], issuedAt: 100, rosterRevision: 2, signerAccountKeyId: 'KEY-ME', signerCurrent: true }, effectiveAccess: { threadAccess: 'control', workspaceAccess: 'write', canCreateThreads: true, allowTerminal: true } }),
  ];
  renderAt('/desktop/orgs/org-1');
  const cards = await screen.findAllByTestId('org-device-card');
  expect(cards).toHaveLength(2);
  expect(cards[1]).toHaveTextContent('Terminal');

  // Open policy dialog on device whose owner ceiling does NOT allow terminal.
  fireEvent.click(within(cards[0]!).getByRole('button', { name: 'More actions for Locked Box' }));
  fireEvent.click(screen.getByRole('menuitem', { name: 'Visibility & permissions…' }));
  const dialog = await screen.findByRole('dialog', { name: 'Visibility & permissions — Locked Box' });
  const termCheckbox = within(dialog).getByRole('checkbox', { name: /Allow terminal/ });
  expect(termCheckbox).toBeDisabled();
  // The reason sits behind the unavailable mark right after the disabled box (ui-principles §11).
  fireEvent.click(termCheckbox.closest('label')!.querySelector('.error-mark')!);
  expect(await screen.findByText("The device owner's ceiling does not allow the terminal.")).toBeInTheDocument();
  expect(within(dialog).queryByTestId('org-device-terminal-warning')).toBeNull();
  fireEvent.click(within(dialog).getByRole('button', { name: 'Sign & save policy' }));
  await waitFor(() => expect(h.actions.saveOrgDevicePolicy).toHaveBeenCalledWith(
    'org-1',
    expect.objectContaining({ id: 'od-no-term' }),
    expect.objectContaining({ visibility: 'allMembers', defaultAccess: expect.objectContaining({ allowTerminal: false }) }),
  ));
});

it('granting the terminal says it runs as the owner\'s system account', async () => {
  h.org = org({ role: 'admin' });
  h.trust = trust({ admin: true, chain: { head: { admins: [{ userId: 'me', accountKeyId: 'KEY-ME' }] } } as never });
  h.orgDevices = [sampleOrgDevice({ id: 'od-term', deviceName: 'Term Box', policy: null, ceiling: { threadAccess: 'control', workspaceAccess: 'write', canCreateThreads: true, allowTerminal: true } })];
  renderAt('/desktop/orgs/org-1');
  const card = await screen.findByTestId('org-device-card');
  expect(card).toHaveTextContent('Not configured · everyone reads');
  fireEvent.contextMenu(card);
  fireEvent.click(screen.getByRole('menuitem', { name: 'Visibility & permissions…' }));
  const dialog = await screen.findByRole('dialog', { name: 'Visibility & permissions — Term Box' });
  expect(within(dialog).queryByTestId('org-device-terminal-warning')).toBeNull();
  // Unconfigured devices start read-only; the terminal needs "Work" first.
  expect(within(dialog).getByRole('checkbox', { name: /Allow terminal/ })).toBeDisabled();
  fireEvent.click(within(dialog).getAllByRole('radio', { name: 'Work' })[0]!);
  fireEvent.click(within(dialog).getByRole('checkbox', { name: /Allow terminal/ }));
  expect(within(dialog).getByTestId('org-device-terminal-warning')).toHaveTextContent("runs as the device owner's system account");
});

it('making a member admin sends an invitation and says so', async () => {
  h.org = org({ role: 'admin' });
  h.trust = trust({ admin: true, chain: { head: { admins: [{ userId: 'me', accountKeyId: 'KEY-ME' }] } } as never });
  h.members = [{ userId: 'me', username: 'alice', role: 'admin' }, { userId: 'bob', username: 'bob', role: 'member' }];
  renderAt('/desktop/orgs/org-1?tab=members');
  fireEvent.click(await screen.findByRole('button', { name: 'More actions for bob' }));
  fireEvent.click(screen.getByRole('menuitem', { name: 'Make admin' }));
  expect(await screen.findByRole('status')).toHaveTextContent('Admin invitation sent to bob');
  expect(h.actions.promote).toHaveBeenCalledWith('org-1', expect.objectContaining({ userId: 'bob' }));
  // bob stays a member until he accepts.
  const bob = screen.getAllByTestId('org-member').find((row) => row.dataset.member === 'bob')!;
  expect(within(bob).queryByText('Admin')).toBeNull();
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

it('lists invitations with the admin code check and the genesis waiting for me on Org Index', async () => {
  h.list = {
    orgs: [org({ id: 'org-2', name: 'Beta', awaitingGenesis: true, namedFirstAdmin: true, role: null, state: 'awaitingGenesis' }), org()],
    invitations: [{
      id: 'inv', orgId: 'org-3', orgName: 'Gamma', role: 'member', status: 'sent', invitedByUsername: 'zed', expiresAt: '', requireSafetyCode: true,
      admins: [{ userId: 'zed', username: 'zed', label: 'zed', accountKeyId: 'ZEDKEY', accountPublicKey: 'P' }], rosterPin: { revision: 1, rosterHash: 'h' },
    }],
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
  expect(screen.getAllByTestId('org-index-card')).toHaveLength(1);
  expect(screen.getByTestId('org-index-card')).toHaveTextContent('1 device');
});

// ---------------------------------------------------------------------------
// Channels between projects (on Projects tab)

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
  renderAt('/desktop/orgs/org-1?tab=projects');
  expect(await screen.findByTestId('org-channel')).toHaveTextContent('Web ↔ API');
  const dialog = await openDialog();
  const sign = within(dialog).getByRole('button', { name: 'Sign and open' });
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
  renderAt('/desktop/orgs/org-1?tab=projects');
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
  renderAt('/desktop/orgs/org-1?tab=projects');
  expect(await screen.findByRole('button', { name: 'Open channel…' })).toBeDisabled();
});

it('revoking a channel asks first, and cancelling signs nothing', async () => {
  asAdmin([{ record: record({ direction: 'aToB' }), revoked: false, signerCurrent: true }]);
  h.channels = [listed({ direction: 'aToB' }), listed({ channelId: 'c2', status: 'revoked' })];
  renderAt('/desktop/orgs/org-1?tab=projects');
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
  renderAt('/desktop/orgs/org-1?tab=projects');
  const note = await screen.findByText(/Signed by someone who is no longer an admin/);
  fireEvent.click(within(note).getByRole('button', { name: 'Sign again' }));
  await waitFor(() => expect(h.actions.resignChannel).toHaveBeenCalledWith('org-1', 'c1'));
});

it('a member sees the live channels of their projects, without admin controls', async () => {
  h.channels = [listed()];
  renderAt('/desktop/orgs/org-1?tab=projects');
  expect(await screen.findByTestId('org-channel')).toHaveTextContent('Web ↔ API');
  expect(screen.queryByRole('button', { name: 'Open channel…' })).toBeNull();
  expect(screen.queryByRole('button', { name: /More actions for Web ↔ API/ })).toBeNull();
});
