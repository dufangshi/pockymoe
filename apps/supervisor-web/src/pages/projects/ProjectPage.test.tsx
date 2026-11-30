import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { MemoryRouter, Route, Routes } from 'react-router-dom';
import { beforeEach, expect, it, vi } from 'vitest';
import { setLocale } from '@pockymoe/thread-ui/i18n';
import { ProjectPage } from './ProjectPage';
import { DeviceProjectsPanel } from '../../components/projects/DeviceProjectsPanel';

const h = vi.hoisted(() => ({
  orgs: [] as unknown[],
  projects: [] as unknown[],
  admin: false,
  members: null as unknown[] | null,
  attachments: null as unknown[] | null,
  projectDevices: [] as unknown[],
  deviceAttachments: null as unknown,
  approve: vi.fn(),
  revoke: vi.fn(),
  channels: [] as unknown[],
}));
const denied = () => Object.assign(new Error('denied'), { code: 'project_member_required' });
vi.mock('../../lib/api', async (original) => ({
  ...(await original<typeof import('../../lib/api')>()),
  relayModeActive: () => true,
  fetchRelaySession: async () => ({ authenticated: true, user: { id: 'me', username: 'alice' } }),
}));
vi.mock('../../desktop/WorkspacesFrame', () => ({ useDesktopWorkspaceLayout: () => false, WorkspacesFrame: ({ children }: { children: unknown }) => children }));
vi.mock('../../components/ProductHeader', () => ({ ProductHeader: ({ title }: { title: string }) => <header>{title}</header> }));
vi.mock('../../lib/orgApi', async (original) => ({
  ...(await original<typeof import('../../lib/orgApi')>()),
  orgApi: {
    list: async () => ({ orgs: h.orgs, invitations: [] }),
    projects: async () => ({ projects: h.projects }),
    projectMembers: async () => { if (!h.members) throw denied(); return { members: h.members }; },
    channels: async () => ({ channels: h.channels }),
  },
}));
vi.mock('../../lib/orgActions', () => ({
  loadOrgTrust: async () => ({ trust: { admin: h.admin, chain: { frozen: false }, pinStatus: 'pinned', forkedAt: null } }),
  revokeAttachment: h.revoke, trusted: () => true,
}));
vi.mock('../../lib/sharedDeviceTrust', () => ({ isProtectedSharingDevice: async () => false }));
vi.mock('../../lib/projectApi', async (original) => ({
  ...(await original<typeof import('../../lib/projectApi')>()),
  projectApi: {
    projectAttachments: async () => { if (!h.attachments) throw denied(); return { attachments: h.attachments }; },
    devices: async () => ({ projectDevices: h.projectDevices }),
    deviceAttachments: async () => h.deviceAttachments,
  },
}));
vi.mock('../../lib/projectActions', async (original) => ({
  ...(await original<typeof import('../../lib/projectActions')>()),
  signableChain: () => ({ frozen: false }),
  approvable: async (_c: unknown, _a: unknown, members: { userId: string; approved: boolean }[]) => members.filter((m) => !m.approved),
  approveMembers: h.approve,
}));

const via = { orgId: 'org-1', orgName: 'Acme', projectId: 'p1', projectName: 'Web', attachmentId: 'a1' };
const attachment = (extra: Record<string, unknown> = {}) => ({
  id: 'a1', orgId: 'org-1', projectId: 'p1', deviceId: 'dev-mac', ownerUserId: 'olga', scope: 'device', workspaceId: null, workspaceLabel: null,
  ceiling: { threadAccess: 'control', workspaceAccess: 'read', canCreateThreads: true }, requireApproval: false, expiresAt: null,
  createdAt: '', updatedAt: '', revokedAt: null, deviceName: 'mac', ownerUsername: 'olga', deviceConnected: true, ...extra,
});

beforeEach(() => {
  setLocale('en', false);
  h.orgs = [{ id: 'org-1', name: 'Acme', awaitingGenesis: false, state: 'active' }];
  h.projects = [{ id: 'p1', name: 'Web', myRole: 'contributor' }];
  h.admin = false;
  h.members = [{ userId: 'me', username: 'alice', role: 'contributor' }, { userId: 'u2', username: 'bob', role: 'viewer' }];
  h.attachments = [attachment()];
  h.projectDevices = [{ attachmentId: 'a1', role: 'contributor', approvalPending: false, deviceId: 'dev-mac', deviceName: 'mac', ownerUsername: 'olga', scope: 'device', threadAccess: 'control', workspaceAccess: 'read', canCreateThreads: true, deviceConnected: true, via }];
  h.approve.mockReset(); h.revoke.mockReset();
  h.channels = [];
});

const renderAt = (path: string, element = <ProjectPage />) => render(<MemoryRouter initialEntries={[path]}><Routes><Route path="/desktop/projects/:projectId" element={element} /><Route path="*" element={element} /></Routes></MemoryRouter>);

it('a member sees the project, its members and the devices they can open, with their own access', async () => {
  renderAt('/desktop/projects/p1');
  expect(await screen.findByRole('heading', { name: 'Web', level: 1 })).toBeInTheDocument();
  expect(screen.getByRole('link', { name: 'Acme' })).toHaveAttribute('href', '/desktop/orgs/org-1');
  const device = await screen.findByTestId('project-device');
  expect(device).toHaveTextContent('Owner olga · Whole device · Work · Files: Read · Can start threads');
  expect(await within(device).findByTestId('project-device-access')).toHaveTextContent('You: Work · Files: Read · Can start threads');
  expect(within(device).getByRole('link', { name: 'Open' })).toHaveAttribute('href', '/devices/dev-mac/workspaces');
  expect(screen.getAllByTestId('project-page-member').map((m) => m.dataset.member)).toEqual(['alice', 'bob']);
  // Members do not detach other people's devices, and see no admin link.
  expect(screen.queryByRole('button', { name: /More actions for mac/ })).toBeNull();
  expect(screen.queryByText(/Manage members in Acme/)).toBeNull();
});

it('an org member outside the project sees its name but not its members or devices', async () => {
  h.projects = [{ id: 'p1', name: 'Web', myRole: null }];
  h.members = null; h.attachments = null; h.projectDevices = [];
  renderAt('/desktop/projects/p1');
  expect(await screen.findByRole('heading', { name: 'Web', level: 1 })).toBeInTheDocument();
  expect(screen.getByText("Only the project's members and the organization's admins see who is in it.")).toBeInTheDocument();
  expect(screen.getByText("Only the project's members and the organization's admins see its devices.")).toBeInTheDocument();
  expect(screen.queryByTestId('project-device')).toBeNull();
});

it('a member waiting for approval learns only that a device waits', async () => {
  h.attachments = [];
  h.projectDevices = [{ attachmentId: 'a1', role: 'contributor', approvalPending: true, via }];
  renderAt('/desktop/projects/p1');
  expect(await screen.findByTestId('project-device-pending')).toHaveTextContent('A device waits for its owner to approve you');
});

it('an admin may detach someone else\'s device with a signed revocation; an owner manages their own on the device', async () => {
  h.admin = true;
  h.attachments = [attachment(), attachment({ id: 'a2', deviceId: 'dev-mine', deviceName: 'laptop', ownerUserId: 'me', ownerUsername: 'alice' })];
  renderAt('/desktop/projects/p1');
  const [theirs, mine] = await screen.findAllByTestId('project-device');
  expect(within(mine!).getByRole('link', { name: 'Access' })).toHaveAttribute('href', '/desktop/devices/dev-mine?tab=access');
  expect(within(mine!).queryByRole('button', { name: /More actions/ })).toBeNull();
  expect(screen.getByRole('link', { name: 'Manage members in Acme' })).toBeInTheDocument();
  fireEvent.click(within(theirs!).getByRole('button', { name: 'More actions for mac' }));
  expect(await screen.findByRole('menuitem', { name: 'Detach…' })).toBeInTheDocument();
});

it('says when the project is not in any of the reader\'s orgs', async () => {
  h.projects = [];
  renderAt('/desktop/projects/p9');
  expect(await screen.findByTestId('project-missing')).toBeInTheDocument();
});

it('the device\'s Access tab lists its attachments with members, and approves a waiting one', async () => {
  const certificate = { member: { userId: 'u2' } };
  h.deviceAttachments = { deviceId: 'dev-mac', capabilities: ['projects'], projectsSupported: true, orgId: 'org-1', attachments: [{
    ...attachment({ requireApproval: true, status: 'live', projectName: 'Web', orgName: 'Acme' }),
    members: [
      { userId: 'olga', username: 'olga', role: 'contributor', threadAccess: 'control', workspaceAccess: 'read', canCreateThreads: true, certificate, certificateHash: 'h0', approved: false, signerCurrent: true, live: false },
      { userId: 'u1', username: 'carol', role: 'viewer', threadAccess: 'read', workspaceAccess: 'read', canCreateThreads: false, certificate, certificateHash: 'h1', approved: true, signerCurrent: true, live: true },
      { userId: 'u2', username: 'bob', role: 'contributor', threadAccess: 'control', workspaceAccess: 'read', canCreateThreads: true, certificate, certificateHash: 'h2', approved: false, signerCurrent: true, live: false },
    ],
  }] };
  h.approve.mockResolvedValue([]);
  render(<MemoryRouter><DeviceProjectsPanel device={{ id: 'dev-mac', name: 'mac', connected: true }} /></MemoryRouter>);
  const card = await screen.findByTestId('device-attachment');
  expect(card).toHaveTextContent('New members need your approval');
  const rows = within(card).getAllByTestId('attachment-member');
  expect(rows.map((r) => [r.dataset.member, r.dataset.state])).toEqual([['olga', 'owner'], ['carol', 'live'], ['bob', 'pending']]);
  expect(rows[2]).toHaveTextContent('Waiting for your approval');
  fireEvent.click(within(rows[2]!).getByRole('button', { name: 'Approve' }));
  expect(h.approve).toHaveBeenCalledTimes(1);
  expect(h.approve.mock.calls[0]![1].map((m: { userId: string }) => m.userId)).toEqual(['u2']);
});

it('the project page says which projects its threads can write to, and in which direction', async () => {
  const channel = (id: string, a: [string, string], b: [string, string], direction: string, status = 'live') =>
    ({ channelId: id, projectA: a[0], projectAName: a[1], projectB: b[0], projectBName: b[1], direction, createdAt: 1, status });
  h.channels = [
    channel('c1', ['p1', 'Web'], ['p2', 'API'], 'both'),
    channel('c2', ['p1', 'Web'], ['p3', 'Docs'], 'aToB'),
    channel('c3', ['p4', 'Ops'], ['p1', 'Web'], 'aToB'),
    channel('c4', ['p1', 'Web'], ['p5', 'Old'], 'both', 'revoked'),
    channel('c5', ['p6', 'Else'], ['p7', 'Other'], 'both'),
  ];
  renderAt('/desktop/projects/p1');
  const section = await screen.findByTestId('project-messaging');
  await waitFor(() => expect(within(section).getAllByTestId('project-channel')).toHaveLength(3));
  expect(within(section).getAllByTestId('project-channel').map((c) => [c.dataset.direction, c.textContent])).toEqual([
    ['both', 'Both ways with API'],
    ['sends', 'Writes to DocsOne way, no replies'],
    ['receives', 'Receives from OpsOne way, no replies'],
  ]);
  expect(section).toHaveTextContent('pockymoe project threads');
  // Members do not manage channels.
  expect(within(section).queryByRole('link', { name: /Manage channels/ })).toBeNull();
});

it('without channels the project messages only itself', async () => {
  renderAt('/desktop/projects/p1');
  expect(await screen.findByTestId('project-messaging')).toHaveTextContent('No channels: threads here can message only threads of Web.');
});
