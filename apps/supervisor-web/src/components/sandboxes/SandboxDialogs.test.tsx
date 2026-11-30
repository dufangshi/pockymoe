import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { beforeEach, expect, it, vi } from 'vitest';
import { setLocale } from '@pockymoe/thread-ui/i18n';
import type { OrgMember, OrgSummary } from '../../lib/orgApi';
import type { OrgProvisioner, SandboxView } from '../../lib/sandboxApi';
import type { SandboxData } from './SandboxPanel';

const h = vi.hoisted(() => ({
  create: vi.fn(async (_org: string, _input: unknown, _p: unknown, onStep: (s: string) => void) => { onStep('relay'); onStep('sign'); onStep('provisioner'); return { sandbox: {}, sentToProvisioner: true }; }),
  signReassign: vi.fn(async () => ({ revision: 3, signed: 'reassign' })),
  signHandOff: vi.fn(async () => ({ revision: 3, signed: 'handoff' })),
  submit: vi.fn(async () => ({ sandbox: {}, sentToProvisioner: true })),
  base: vi.fn(async () => ({ source: 'signatures', head: { projects: [{ projectId: 'p1', ceiling: { threadAccess: 'control', workspaceAccess: 'write', canCreateThreads: false } }],
    spec: { preset: 'small', cpuMillis: 2000, memoryBytes: 4 * 2 ** 30, image: 'ghcr.io/dufangshi/pockymoe-sandbox:1.0.0' } } })),
}));
vi.mock('../../lib/sandboxActions', async (original) => ({ ...(await original<typeof import('../../lib/sandboxActions')>()),
  createSandbox: h.create, signReassign: h.signReassign, signHandOffRecord: h.signHandOff, submitRecord: h.submit, reassignBase: h.base, provisionerVersion: async () => '1.2.3',
  provisionerCaps: async () => ({ cpuMillis: 3000, memoryBytes: 6 * 2 ** 30 }),
  handOffTargets: async () => [{ account: { userId: 'carol', label: 'carol', accountKeyId: 'K', accountPublicKey: 'P' }, certificate: null }] }));
vi.mock('../../lib/api', () => ({ ApiError: class extends Error {}, request: vi.fn(), deviceRequest: vi.fn(), relayModeActive: () => true }));
vi.mock('../RelaySecurity', () => ({ SecurityVerification: () => null }));
vi.mock('../../lib/orgApi', async (original) => ({ ...(await original<typeof import('../../lib/orgApi')>()), orgApi: { projects: async () => ({ projects: [{ id: 'p1', name: 'Web' }] }), list: async () => ({ orgs: [] }) } }));

const { CreateSandboxDialog, ReassignDialog } = await import('./SandboxDialogs');

const org = { id: 'org', name: 'Acme' } as OrgSummary;
const confirmed = (userId: string): OrgMember => ({ userId, username: userId, role: 'member', accountKeyId: `K-${userId}`, currentAccountKeyId: `K-${userId}`, accountPublicKey: 'P' });
const provisioner = { deviceId: 'dev-p', deviceName: 'build-server', connectionLabel: 'dokploy', online: true } as OrgProvisioner;

beforeEach(() => { setLocale('en', false); for (const fn of Object.values(h)) fn.mockClear(); });

it('New sandbox: choices, a review that says what signing means, then Sign and create', async () => {
  const onClose = vi.fn();
  render(<CreateSandboxDialog org={org} provisioner={provisioner} sandboxes={[]} onClose={onClose}
    members={[confirmed('bob'), { userId: 'dave', username: 'dave', role: 'member', accountKeyId: null }]} projects={[{ id: 'p1', name: 'Web', myRole: null }]} />);
  const choose = await screen.findByTestId('sandbox-create-choose');
  fireEvent.change(within(choose).getByLabelText('Name'), { target: { value: 'api-bob' } });
  // A member without a confirmed key is listed but cannot be chosen.
  fireEvent.click(within(choose).getByRole('combobox', { name: 'Assignee' }));
  expect(screen.getByRole('option', { name: 'dave · needs confirmation' })).toBeDisabled();
  fireEvent.click(screen.getByRole('option', { name: 'bob' }));
  fireEvent.click(within(choose).getByRole('radio', { name: 'Medium' }));
  // The provisioner's connection caps lower Medium (4 CPU, 8 GiB) and the window says so.
  await waitFor(() => expect(choose).toHaveTextContent("Medium · 3 CPU · 6 GiB · lowered to the connection's limits"));
  fireEvent.click(within(choose).getByRole('checkbox', { name: 'Web' }));
  fireEvent.click(within(choose).getByRole('radio', { name: 'Work' }));
  // The image of a provisioner the admin owns, by its runtime version.
  await waitFor(() => expect(within(choose).getByLabelText(/^Image/)).toHaveValue('ghcr.io/dufangshi/pockymoe-sandbox:1.2.3'));
  fireEvent.click(within(choose).getByRole('button', { name: 'Review' }));
  const lines = await screen.findByTestId('sandbox-review-lines');
  expect(lines).toHaveTextContent('bob will own sandbox api-bob and sign in with their own accounts.');
  expect(lines).toHaveTextContent('Members of Web get work access');
  expect(lines).toHaveTextContent('Whoever controls the Dokploy connection controls this sandbox.');
  expect(h.create).not.toHaveBeenCalled();
  fireEvent.click(screen.getByRole('button', { name: 'Sign and create' }));
  await waitFor(() => expect(h.create).toHaveBeenCalled());
  expect(h.create.mock.calls[0]![1]).toMatchObject({ caps: { cpuMillis: 3000 }, name: 'api-bob', preset: 'medium', image: 'ghcr.io/dufangshi/pockymoe-sandbox:1.2.3',
    projects: [{ projectId: 'p1', ceiling: { threadAccess: 'control', workspaceAccess: 'write', canCreateThreads: false }, requireApproval: false }] });
  expect(await screen.findByTestId('sandbox-create-progress')).toHaveTextContent('Waiting for bob to finish setup.');
});

it('a taken name cannot be reviewed', async () => {
  render(<CreateSandboxDialog org={org} provisioner={provisioner} members={[confirmed('bob')]} projects={[]} onClose={() => {}}
    sandboxes={[{ name: 'api-bob', deletedAt: null } as SandboxView]} />);
  fireEvent.change(await screen.findByLabelText('Name'), { target: { value: 'api-bob' } });
  expect(screen.getByText('A sandbox of this organization already has this name.')).toBeInTheDocument();
  expect(screen.getByRole('button', { name: 'Review' })).toBeDisabled();
});

const data = (admin: boolean): SandboxData => ({
  view: { id: 'S', orgId: 'org', name: 'api-bob', assignee: { userId: 'bob', username: 'bob' } } as SandboxView,
  orgName: 'Acme', audit: [], provisioner, trust: null, members: [confirmed('bob'), confirmed('carol')], me: { userId: admin ? 'admin' : 'bob', accountKeyId: null }, admin, assignee: !admin,
});

it('an admin reassigns starting fresh by default, or keeps the repositories with the warning', async () => {
  render(<ReassignDialog data={data(true)} onClose={() => {}} />);
  const choose = await screen.findByTestId('sandbox-reassign-choose');
  expect(within(choose).getByRole('radio', { name: /Start fresh/ })).toBeChecked();
  expect(within(choose).getByText(/credentials written into .git\/config/)).toBeInTheDocument();
  fireEvent.click(within(choose).getByRole('combobox'));
  fireEvent.click(screen.getByRole('option', { name: 'carol' }));
  fireEvent.click(within(choose).getByRole('button', { name: 'Review' }));
  const lines = await screen.findByTestId('sandbox-reassign-lines');
  expect(lines).toHaveTextContent('Repositories are deleted too.');
  // What it keeps, from the verified base: projects with access, size and image, and the warning.
  await waitFor(() => expect(lines).toHaveTextContent('Members of Web get work access'));
  expect(lines).toHaveTextContent('It keeps size Small · 2 CPU · 4 GiB.');
  expect(lines).toHaveTextContent('Image ghcr.io/dufangshi/pockymoe-sandbox:1.0.0.');
  expect(lines).toHaveTextContent('Only its signatures were checked');
  // The relay refuses once; the retry sends the same signed record, signed once.
  h.submit.mockRejectedValueOnce(Object.assign(new Error('x'), { code: 'sandbox_record_conflict' }));
  fireEvent.click(screen.getByRole('button', { name: 'Sign and reassign' }));
  await waitFor(() => expect(h.submit).toHaveBeenCalledTimes(1));
  fireEvent.click(await screen.findByRole('button', { name: 'Sign and reassign' }));
  await waitFor(() => expect(h.submit).toHaveBeenCalledTimes(2));
  expect(h.signReassign).toHaveBeenCalledTimes(1);
  expect((h.signReassign.mock.calls[0] as unknown[])[3]).toBe(false);
  expect((h.submit.mock.calls[1] as unknown[])[1]).toBe((h.submit.mock.calls[0] as unknown[])[1]);
});

it('the assignee hands off, choosing like an admin whether to keep the repositories', async () => {
  render(<ReassignDialog data={data(false)} onClose={() => {}} />);
  const choose = await screen.findByTestId('sandbox-reassign-choose');
  expect(within(choose).getByRole('radio', { name: /Start fresh/ })).toBeChecked();
  fireEvent.click(within(choose).getByTestId('sandbox-keep-repositories'));
  await waitFor(() => expect(within(choose).getByRole('combobox')).toBeInTheDocument());
  fireEvent.click(within(choose).getByRole('combobox'));
  fireEvent.click(screen.getByRole('option', { name: 'carol' }));
  fireEvent.click(within(choose).getByRole('button', { name: 'Review' }));
  expect(await screen.findByTestId('sandbox-reassign-lines')).toHaveTextContent('You lose access at once');
  fireEvent.click(screen.getByRole('button', { name: 'Sign and hand off' }));
  await waitFor(() => expect(h.submit).toHaveBeenCalled());
  expect((h.signHandOff.mock.calls[0] as unknown[])[2]).toBe(true);
  expect((h.submit.mock.calls[0] as unknown[])[1]).toMatchObject({ signed: 'handoff' });
});
