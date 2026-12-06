import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { MemoryRouter } from 'react-router-dom';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { setLocale } from '@pockymoe/thread-ui/i18n';
import { attachReview } from './attachReview';
import { DeviceSwitcher, switcherOrgDevices, switcherProjectDevices } from '../DeviceSwitcher';
import { deviceActions } from '../managed/deviceActions';

const h = vi.hoisted(() => ({
  orgs: [] as unknown[],
  projects: {} as Record<string, unknown[]>,
  device: null as unknown,
  trust: null as unknown,
  members: [] as unknown[],
  bound: true,
  attach: vi.fn(),
}));
vi.mock('../../lib/api', async (original) => ({
  ...(await original<typeof import('../../lib/api')>()),
  relayModeActive: () => true,
  request: vi.fn(),
  deviceRequest: vi.fn(async () => [{ id: 'w1', label: 'api' }, { id: 'w2', label: 'web' }]),
}));
vi.mock('../../lib/orgApi', async (original) => ({
  ...(await original<typeof import('../../lib/orgApi')>()),
  orgApi: {
    list: async () => ({ orgs: h.orgs, invitations: [] }),
    projects: async (orgId: string) => ({ projects: h.projects[orgId] ?? [] }),
    projectMembers: async () => ({ members: h.members }),
  },
}));
vi.mock('../../lib/orgActions', () => ({ loadOrgTrust: async () => ({ trust: h.trust }), trusted: () => true }));
vi.mock('../../lib/sharedDeviceTrust', () => ({ isProtectedSharingDevice: async () => h.bound }));
vi.mock('../../lib/projectApi', async (original) => ({
  ...(await original<typeof import('../../lib/projectApi')>()),
  projectApi: { deviceAttachments: async () => h.device },
}));
vi.mock('../../lib/projectActions', async (original) => ({ ...(await original<typeof import('../../lib/projectActions')>()), attachDevice: h.attach }));
const { AttachDialog } = await import('./AttachDialog');

const acme = { id: 'org-1', name: 'Acme', state: 'active', awaitingGenesis: false };
const trust = (extra: Record<string, unknown> = {}) => ({
  chain: { head: { admins: [{ label: 'alice' }, { label: 'bob' }] }, closed: false, frozen: false }, pinStatus: 'pinned', forkedAt: null, ...extra,
});
const review = (extra: Partial<Parameters<typeof attachReview>[0]> = {}) => attachReview({
  device: 'mac', org: 'Acme', project: 'Web', memberCount: 4, admins: ['alice', 'bob'], scope: 'workspace', workspaces: ['API'],
  ceiling: { threadAccess: 'control', workspaceAccess: 'read', canCreateThreads: false }, requireApproval: false, expiresAt: null, bound: true, ...extra,
});

beforeEach(() => {
  setLocale('en', false);
  h.orgs = [acme];
  h.projects = { 'org-1': [{ id: 'p1', name: 'Web', myRole: null }] };
  h.device = { deviceId: 'd1', capabilities: ['projects'], projectsSupported: true, orgId: null, attachments: [] };
  h.trust = trust();
  h.members = [{ userId: 'u1', username: 'carol', role: 'viewer' }, { userId: 'u2', username: 'dave', role: 'contributor' }];
  h.bound = true;
  h.attach.mockReset();
});

describe('the review', () => {
  it('says plainly that the admins choose who gets in, themselves included', () => {
    const text = review().map((l) => l.text);
    expect(text[0]).toBe('Everyone the admins of Acme add to Web, now 4 people, can read and work in the conversations of API on mac.');
    expect(text).toContain('Attaching means trusting the admins of Acme: alice and bob. They can add anyone to Web, themselves included, and those people then get this access.');
    expect(text).toContain('Previews and terminals follow the existing rules: nobody but you gets a terminal, and previews, files and the device\'s settings follow the same rules as a share.');
    expect(text).toContain('Because others can then work with its agents, this device can no longer reach your other devices.');
    expect(text).toContain('You are told when someone joins, and you can detach at any time.');
  });

  it('words read access, approval, expiry, an unprotected device and a widening change', () => {
    const lines = review({ scope: 'device', memberCount: null, ceiling: { threadAccess: 'read', workspaceAccess: 'none', canCreateThreads: false }, requireApproval: true,
      expiresAt: Date.UTC(2027, 0, 2, 12), bound: false, change: { widens: true, approvalsBefore: true } });
    const ids = lines.map((l) => l.id);
    expect(lines[0]!.text).toBe('Everyone the admins of Acme add to Web can read the conversations of every workspace on mac.');
    expect(ids).not.toContain('control');
    expect(lines.find((l) => l.id === 'files')!.text).toBe('They cannot open its files.');
    expect(lines.find((l) => l.id === 'approval')!.text).toMatch(/^New members need your approval/);
    expect(lines.find((l) => l.id === 'expiry')!.text).toMatch(/^It ends on /);
    expect(lines.find((l) => l.id === 'unbound')!.text).toMatch(/not protected/);
    expect(lines.find((l) => l.id === 'reapprove')!.text).toBe('This gives more than before: members you approved need your approval again.');
  });

  it('is in Chinese too', () => {
    setLocale('zh-CN', false);
    expect(review().find((l) => l.id === 'trust')!.text).toContain('包括他们自己');
  });
});

describe('the attach dialog', () => {
  const open = () => render(<MemoryRouter><AttachDialog device={{ id: 'd1', name: 'mac', connected: true }} onClose={vi.fn()} /></MemoryRouter>);
  const chooseWeb = async () => {
    fireEvent.click(await screen.findByRole('combobox', { name: 'Project' }));
    fireEvent.click(await screen.findByRole('option', { name: 'Web' }));
  };

  it('goes from the choices to the review, and only "Sign and attach" signs', async () => {
    h.attach.mockResolvedValue([]);
    open();
    await chooseWeb();
    fireEvent.click(screen.getByRole('radio', { name: 'Work' }));
    fireEvent.click(screen.getByRole('checkbox', { name: /New members need my approval/ }));
    fireEvent.click(screen.getByRole('button', { name: 'Review' }));
    const step = await screen.findByTestId('attach-review');
    expect(within(step).getByText(/Attaching means trusting the admins of Acme: alice and bob/)).toBeInTheDocument();
    expect(within(step).getByText(/now 2 people/)).toBeInTheDocument();
    expect(h.attach).not.toHaveBeenCalled();
    fireEvent.click(within(step).getByRole('button', { name: 'Sign and attach' }));
    await waitFor(() => expect(h.attach).toHaveBeenCalledTimes(1));
    expect(h.attach.mock.calls[0]![1]).toMatchObject({ orgId: 'org-1', projectId: 'p1', scope: 'device', requireApproval: true, ceiling: { threadAccess: 'control', workspaceAccess: 'read', canCreateThreads: false } });
  });

  it('tells the owner to update an older Supervisor first, and offers nothing to sign', async () => {
    h.device = { deviceId: 'd1', capabilities: [], projectsSupported: false, orgId: null, attachments: [] };
    open();
    expect(await screen.findByTestId('attach-update-required')).toHaveTextContent('Update this device first');
    await chooseWeb();
    expect(screen.getByRole('button', { name: 'Review' })).toBeDisabled();
  });

  it('says when the device already serves another organization, and greys that org\'s projects', async () => {
    h.device = { deviceId: 'd1', capabilities: ['projects'], projectsSupported: true, orgId: 'org-2', attachments: [] };
    open();
    expect(await screen.findByTestId('attach-other-org')).toHaveTextContent('already in a project of another organization');
    fireEvent.click(await screen.findByRole('combobox', { name: 'Project' }));
    expect(await screen.findByRole('option', { name: 'Web' })).toBeDisabled();
  });

  it('refuses to sign over a frozen org, and says why', async () => {
    h.trust = trust({ forkedAt: 3, chain: { head: { admins: [{ label: 'alice' }] }, closed: false, frozen: true } });
    open();
    await chooseWeb();
    fireEvent.click(screen.getByRole('button', { name: 'Review' }));
    expect(await screen.findByTestId('attach-blocked')).toHaveTextContent('Two admin lists were signed for the same revision');
    expect(screen.getByRole('button', { name: 'Sign and attach' })).toBeDisabled();
  });

  it('shows the device\'s refusal and that the relay\'s copy went again', async () => {
    h.attach.mockRejectedValue(Object.assign(new Error('x'), { code: 'device_in_other_org', deviceRefused: true }));
    open();
    await chooseWeb();
    fireEvent.click(screen.getByRole('button', { name: 'Review' }));
    fireEvent.click(await screen.findByRole('button', { name: 'Sign and attach' }));
    await waitFor(() => expect(document.body.textContent).toContain('The device refused it, so the relay\'s copy was removed again'));
  });
});

describe('device menus and the switcher', () => {
  it('offers "Add to project…" after Share… only when it can lead somewhere', () => {
    const device = { id: 'd1', name: 'mac', connected: true };
    const ids = (extra = {}) => deviceActions(device, { navigate: vi.fn(), newThread: vi.fn(), manage: vi.fn(), ...extra }).map((a) => a.id);
    expect(ids()).not.toContain('project');
    const withProjects = ids({ addToProject: vi.fn() });
    expect(withProjects.slice(withProjects.indexOf('share'), withProjects.indexOf('share') + 3)).toEqual(['share', 'project', 'isolate']);
  });

  const entry = (project: string, device: string, extra: Record<string, unknown> = {}) => ({
    attachmentId: `${project}-${device}`, role: 'contributor' as const, approvalPending: false, deviceId: device, deviceName: device, ownerUsername: 'olga', scope: 'device' as const, deviceConnected: true,
    via: { orgId: 'org-1', orgName: 'Acme', projectId: project, projectName: project, attachmentId: `${project}-${device}` }, ...extra,
  });

  it('lists devices reached through projects in one group per project, never a pending one', async () => {
    const projects = switcherProjectDevices([entry('Web', 'mac'), entry('Web', 'linux'), entry('Api', 'mac'), (({ deviceId: _hidden, ...rest }) => ({ ...rest, approvalPending: true }))(entry('Ops', 'x'))]);
    expect(projects.map((p) => `${p.projectName}/${p.name}`)).toEqual(['Api/mac', 'Web/linux', 'Web/mac']);
    render(<DeviceSwitcher devices={[{ id: 'own', name: 'laptop', connected: true }]} projects={projects} currentId="own" hrefFor={(id) => `/devices/${id}/workspaces`} navigate={vi.fn()} />);
    fireEvent.click(screen.getByRole('button', { name: /laptop/ }));
    const items = await screen.findAllByRole('menuitemradio');
    expect(items.map((i) => `${i.querySelector('.managed-menu-label')!.textContent}|${i.querySelector('.managed-menu-detail')?.textContent ?? ''}`)).toEqual(['laptop|', 'mac|Api · Acme · olga', 'linux|Web · Acme · olga', 'mac|Web · Acme · olga']);
    const rows = items.map((i) => i.closest('.managed-menu-row')!.getAttribute('data-separated'));
    expect(rows).toEqual([null, 'true', 'true', null]);
  });

  it('labels an org sandbox of mine "Sandbox · Acme", in the menu and on the switcher', async () => {
    setLocale('en', false);
    render(<DeviceSwitcher devices={[{ id: 'sbx', name: 'api-bob', connected: true, sandboxOrg: 'Acme' }, { id: 'own', name: 'laptop', connected: true }]} currentId="sbx" hrefFor={(id) => id} navigate={vi.fn()} />);
    expect(screen.getByRole('button', { name: /api-bob/ })).toHaveTextContent('Sandbox · Acme');
    fireEvent.click(screen.getByRole('button', { name: /api-bob/ }));
    const items = await screen.findAllByRole('menuitemradio');
    expect(items.map((i) => `${i.querySelector('.managed-menu-label')!.textContent}|${i.querySelector('.managed-menu-detail')?.textContent ?? ''}`)).toEqual(['api-bob|Sandbox · Acme', 'laptop|']);
  });

  it('a sandbox device offers no share, project or removal from the account, each with its reason', () => {
    setLocale('en', false);
    const items = deviceActions({ id: 'sbx', name: 'api-bob', connected: true, sandbox: { sandboxId: 's', orgId: 'o', orgName: 'Acme' } }, { navigate: vi.fn(), newThread: vi.fn(), manage: vi.fn(), addToProject: vi.fn() });
    expect(items.map((i) => i.id)).not.toContain('project');
    expect(items.find((i) => i.id === 'share')).toMatchObject({ disabled: true, disabledReason: expect.stringContaining('cannot be shared') });
    expect(items.find((i) => i.id === 'remove')).toMatchObject({ disabled: true, disabledReason: expect.stringContaining('Close…') });
  });

  it('folds many projects into "Projects…"', async () => {
    const navigate = vi.fn();
    const projects = switcherProjectDevices(['A', 'B', 'C', 'D'].map((p) => entry(p, 'mac')));
    render(<DeviceSwitcher devices={[]} projects={projects} currentId={null} hrefFor={(id) => id} navigate={navigate} />);
    fireEvent.click(screen.getByRole('button'));
    expect(screen.queryAllByRole('menuitemradio')).toHaveLength(0);
    fireEvent.click(await screen.findByRole('menuitem', { name: /Projects…/ }));
    expect(navigate).toHaveBeenCalledWith('/desktop/orgs');
  });

  it('opens a workspace attachment at that workspace', async () => {
    const navigate = vi.fn();
    render(<DeviceSwitcher devices={[]} projects={switcherProjectDevices([entry('Web', 'mac', { scope: 'workspace', workspaceId: 'w1' })])} currentId={null} hrefFor={(id) => id} navigate={navigate} />);
    fireEvent.click(screen.getByRole('button'));
    fireEvent.click(await screen.findByRole('menuitemradio', { name: /mac/ }));
    expect(navigate).toHaveBeenCalledWith('/devices/mac/threads?workspaceId=w1');
  });

  it('lists regular org devices cleanly alongside own and project devices in DeviceSwitcher', async () => {
    const navigate = vi.fn();
    const orgDevices = switcherOrgDevices([{
      orgDeviceId: 'od-1',
      deviceId: 'dev-build',
      deviceName: 'Build Mac',
      ownerUserId: 'boss',
      ownerUsername: 'boss',
      scope: 'device',
      workspaceId: null,
      workspaceLabel: null,
      visibility: 'allMembers',
      threadAccess: 'control',
      workspaceAccess: 'read',
      canCreateThreads: true,
      allowTerminal: true,
      deviceConnected: true,
      via: { orgId: 'org-1', orgName: 'Acme', kind: 'orgDevice', orgDeviceId: 'od-1' },
    }]);
    render(<DeviceSwitcher devices={[{ id: 'own', name: 'laptop', connected: true }]} orgDevices={orgDevices} currentId="dev-build" hrefFor={(id) => `/devices/${id}/workspaces`} navigate={navigate} />);
    expect(screen.getByRole('button', { name: /Build Mac/ })).toHaveTextContent('Acme');
    fireEvent.click(screen.getByRole('button', { name: /Build Mac/ }));
    const items = await screen.findAllByRole('menuitemradio');
    expect(items.map((i) => `${i.querySelector('.managed-menu-label')!.textContent}|${i.querySelector('.managed-menu-detail')?.textContent ?? ''}`)).toEqual(['laptop|', 'Build Mac|Acme · boss']);
    fireEvent.click(items[1]!);
    expect(navigate).toHaveBeenCalledWith('/devices/dev-build/workspaces');
  });
});
