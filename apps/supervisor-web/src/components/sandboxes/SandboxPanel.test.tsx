import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { MemoryRouter } from 'react-router-dom';
import { beforeEach, expect, it, vi } from 'vitest';
import { setLocale } from '@pockymoe/thread-ui/i18n';
import type { SandboxView } from '../../lib/sandboxApi';
import { fakeOpenSshKey } from '../../test/sshKeyFixtures';

const h = vi.hoisted(() => ({
  me: { userId: 'bob', accountKeyId: 'KEY-BOB' },
  admins: new Set<string>(['KEY-ADMIN']),
  view: null as unknown as SandboxView,
  git: vi.fn(async () => ({
    identity: { name: 'Bob', email: 'bob@example.com' }, githubCli: { installed: true, accounts: [] }, credentialHelpers: [], savedTokens: [],
    sshKeys: [{ type: 'ssh-ed25519', comment: 'pockymoe-sandbox', fingerprint: 'SHA256:abc', publicKey: 'ssh-ed25519 AAAA pockymoe-sandbox', hasPrivateKey: true, path: '~/.ssh/id_ed25519.pub' }],
    repositories: [{ path: '/pockymoe/workspace/api', label: 'api', workspaceId: null, branch: 'main', upstream: 'origin/main', ahead: 1, behind: 0, dirty: 2, lastCommitAt: null }],
  })),
  saveToken: vi.fn(async () => ({})),
  importKey: vi.fn(async (..._args: [string, string, boolean]) => ({}) as unknown),
  actions: { sandboxLifecycle: vi.fn(async () => ({})), revokeSandbox: vi.fn(async () => ({ admin: false, sentToProvisioner: true })), deleteSandboxData: vi.fn(async () => ({})),
    finishSandboxSetup: vi.fn(async () => true), sendToProvisioner: vi.fn(async () => true), provisionedSandbox: vi.fn(async () => null),
    verifiedHead: vi.fn(async () => ({})) },
  confirm: vi.fn(async (_options: { title: string; description: string }) => true),
}));
vi.mock('@pockymoe/thread-ui', async (original) => ({ ...(await original<typeof import('@pockymoe/thread-ui')>()), confirmAsync: h.confirm }));
vi.mock('../../lib/api', () => ({ ApiError: class extends Error {}, fetchRelaySession: async () => ({ user: { id: h.me.userId } }), request: vi.fn(), deviceRequest: vi.fn(), relayModeActive: () => true }));
vi.mock('../../lib/accountVault', () => ({ currentAccount: async () => h.me }));
vi.mock('../../lib/orgActions', () => ({ loadOrgTrust: async () => ({ trust: { chain: { orgId: 'org', isAdmin: (k: string) => h.admins.has(k) } } }) }));
vi.mock('../../lib/orgApi', async (original) => ({ ...(await original<typeof import('../../lib/orgApi')>()),
  orgApi: { org: async () => ({ name: 'Acme' }), members: async () => ({ members: [{ userId: 'admin', username: 'alice', role: 'admin' }] }) } }));
vi.mock('../../lib/sandboxApi', async (original) => ({ ...(await original<typeof import('../../lib/sandboxApi')>()),
  sandboxApi: { get: async () => ({ sandbox: h.view, audit: [] }), list: async () => ({ sandboxes: [h.view], provisioner: { deviceId: 'dev-p', deviceName: 'build-server', connectionLabel: 'dokploy', online: true, delegation: {} } }), redeliverToken: vi.fn() } }));
vi.mock('../../lib/sandboxActions', async (original) => ({ ...(await original<typeof import('../../lib/sandboxActions')>()), ...h.actions }));
vi.mock('../../lib/gitStateApi', () => ({ gitStateApi: { get: h.git, saveGitHubToken: h.saveToken, setIdentity: vi.fn(), generateSshKey: vi.fn(), importSshKey: h.importKey } }));
vi.mock('../HarnessSignInDialog', () => ({ HarnessSignInDialog: ({ agentId }: { agentId: string }) => <div role="dialog" data-testid="sign-in-window">{agentId}</div> }));
vi.mock('../projects/DeviceProjectsPanel', () => ({ DeviceProjectsPanel: ({ sandbox }: { sandbox?: boolean }) => <section data-testid="device-projects" data-sandbox={String(!!sandbox)} /> }));

const { SandboxPanel } = await import('./SandboxPanel');

const sandbox = (extra: Partial<SandboxView> = {}): SandboxView => ({
  id: 'SBX', orgId: 'org', name: 'api-bob', provider: 'dokploy', deviceId: 'dev-sbx', deviceName: 'api-bob', online: true,
  provisionerDeviceId: 'dev-p', provisionerOnline: true, assignee: { userId: 'bob', username: 'bob' }, assigneeAccountKeyId: 'KEY-BOB', recordRevision: 1,
  record: { spec: { preset: 'small', cpuMillis: 2000, memoryBytes: 4 * 2 ** 30, pids: 4096, nofile: 65536, image: 'img:1' }, projects: [] } as never, history: [],
  handOffsFrozen: false, revocation: null, providerState: 'running', providerError: null, operation: null,
  status: { enrolled: true, harnesses: [{ id: 'codex', signIn: 'needed' }, { id: 'claude', signIn: 'signedIn' }], git: { identity: true, credentials: ['ssh'], repositories: 3 } },
  enrolled: true, tokenPending: false, createdByUserId: 'admin', createdAt: 'c', updatedAt: 'u', deletedAt: null, ...extra,
});

beforeEach(() => {
  setLocale('en', false);
  h.me = { userId: 'bob', accountKeyId: 'KEY-BOB' };
  h.view = sandbox();
  for (const fn of [...Object.values(h.actions), h.git, h.saveToken, h.confirm, h.importKey]) fn.mockClear();
});

const show = (context: 'org' | 'device' = 'device') => render(<MemoryRouter><SandboxPanel sandboxId="SBX" context={context} /></MemoryRouter>);

it('the assignee gets Stop, Close (data stays), sign-in buttons, live git and the project approvals', async () => {
  show();
  const panel = await screen.findByTestId('sandbox-panel');
  expect(panel).toHaveAttribute('data-role', 'assignee');
  expect(within(screen.getByTestId('sandbox-lifecycle')).getByRole('button', { name: 'Stop' })).toBeEnabled();
  const close = screen.getByTestId('sandbox-delete');
  expect(close).toHaveTextContent('Close…');
  fireEvent.click(close);
  await waitFor(() => expect(h.confirm).toHaveBeenCalled());
  expect(h.confirm.mock.calls[0]![0]).toMatchObject({ title: 'Close sandbox api-bob?' });
  expect((h.confirm.mock.calls[0]![0] as { description: string }).description).toMatch(/data stays/);
  await waitFor(() => expect(h.actions.revokeSandbox).toHaveBeenCalled());
  // One sign-in row per harness; the assignee signs in through the existing window.
  const codex = document.querySelector('[data-harness="codex"]')!;
  expect(codex).toHaveAttribute('data-sign-in', 'needed');
  fireEvent.click(within(codex as HTMLElement).getByRole('button', { name: 'Sign in' }));
  expect(screen.getByTestId('sign-in-window')).toHaveTextContent('codex');
  expect(await screen.findByTestId('sandbox-git-live')).toBeInTheDocument();
  expect(screen.getByRole('button', { name: 'Copy public key' })).toBeInTheDocument();
  expect(screen.getByTestId('device-projects')).toHaveAttribute('data-sandbox', 'true');
  expect(screen.getByTestId('sandbox-authority')).toHaveTextContent('Whoever controls the Dokploy connection controls this sandbox.');
});

it('an admin sees only the coarse status, deletes (data too) and reassigns; no sign-in buttons or live git', async () => {
  h.me = { userId: 'admin', accountKeyId: 'KEY-ADMIN' };
  show('org');
  const panel = await screen.findByTestId('sandbox-panel');
  expect(panel).toHaveAttribute('data-role', 'admin');
  expect(screen.queryByRole('button', { name: 'Sign in' })).toBeNull();
  expect(screen.getByTestId('sandbox-git-summary')).toHaveTextContent('SSH key');
  expect(screen.getByTestId('sandbox-git-summary')).toHaveTextContent('3 repositories');
  expect(screen.queryByTestId('sandbox-git-live')).toBeNull();
  expect(h.git).not.toHaveBeenCalled();
  expect(screen.queryByTestId('device-projects')).toBeNull();
  expect(screen.getByTestId('sandbox-reassign')).toHaveTextContent('Reassign…');
  fireEvent.click(screen.getByTestId('sandbox-delete'));
  await waitFor(() => expect(h.confirm).toHaveBeenCalled());
  expect((h.confirm.mock.calls[0]![0] as { description: string }).description).toMatch(/both of its volumes are removed/);
});

it('the assignee hands off instead of reassigning', async () => {
  show();
  expect(await screen.findByTestId('sandbox-reassign')).toHaveTextContent('Hand off…');
});

it('a closed sandbox: no lifecycle for its admin, but Delete data for the kept volumes', async () => {
  h.me = { userId: 'admin', accountKeyId: 'KEY-ADMIN' };
  // The relay keeps no state frame after the deletion: the assignee's revocation says it was closed.
  h.view = sandbox({ providerState: 'running', deletedAt: 'd', revocation: { signerAccountKeyId: 'KEY-BOB' } as never });
  h.actions.provisionedSandbox.mockResolvedValueOnce({ closed: true, volumesDeleted: false } as never);
  show('org');
  await screen.findByTestId('sandbox-panel');
  expect(screen.getByTestId('sandbox-state')).toHaveTextContent('Closed');
  expect(screen.queryByTestId('sandbox-lifecycle')).toBeNull();
  // The button appears once the provisioner's answer (kept volumes) has arrived.
  fireEvent.click(await screen.findByTestId('sandbox-delete-data'));
  await waitFor(() => expect(h.actions.deleteSandboxData).toHaveBeenCalled());
});

it('while the provisioner waits for the token, nothing starts and it says why', async () => {
  h.view = sandbox({ providerState: 'creating', tokenPending: true, enrolled: false });
  show();
  await screen.findByTestId('sandbox-panel');
  expect(screen.getByTestId('sandbox-state')).toHaveTextContent('Waiting for the provisioner');
  expect(within(screen.getByTestId('sandbox-lifecycle')).getByRole('button', { name: 'Start' })).toBeDisabled();
});

it('an unenrolled sandbox asks its assignee to finish setup, and finishing calls the enrolment', async () => {
  h.view = sandbox({ enrolled: false, record: { spec: null, projects: [] } as never });
  show();
  expect(await screen.findByTestId('sandbox-setup-notice')).toHaveTextContent('Acme assigned you sandbox api-bob.');
  fireEvent.click(screen.getByTestId('sandbox-finish-setup'));
  await waitFor(() => expect(h.actions.finishSandboxSetup).toHaveBeenCalled());
});

it('the GitHub token form sends only through the encrypted git-state call and clears the field', async () => {
  show();
  await screen.findByTestId('sandbox-git-live');
  fireEvent.click(screen.getByText('Paste a token instead'));
  const field = screen.getByLabelText('GitHub token');
  expect(field).toHaveAttribute('type', 'password');
  fireEvent.change(field, { target: { value: 'ghp_secret' } });
  fireEvent.click(screen.getByRole('button', { name: 'Save token' }));
  await waitFor(() => expect(h.saveToken).toHaveBeenCalledWith('dev-sbx', 'ghp_secret', undefined));
  await waitFor(() => expect(field).toHaveValue(''));
});

it('kept repositories are flagged with whose they were', async () => {
  const history = [{ assignee: { userId: 'carol', label: 'carol', accountKeyId: 'KEY-CAROL' } }, { assignee: { userId: 'bob', label: 'bob', accountKeyId: 'KEY-BOB' } }];
  h.actions.provisionedSandbox.mockResolvedValue({ workspaceInheritedFrom: { userId: 'carol', accountKeyId: 'KEY-CAROL' }, history } as never);
  show();
  expect(await screen.findByTestId('sandbox-workspace-inherited')).toHaveTextContent('The repositories were inherited from carol.');
  h.actions.provisionedSandbox.mockResolvedValue(null);
});

it('a name only from a history that verifies; otherwise "a previous assignee"', async () => {
  h.actions.verifiedHead.mockResolvedValue(null as never);
  h.actions.provisionedSandbox.mockResolvedValue({ workspaceInheritedFrom: { userId: 'mallory', accountKeyId: 'KEY-M' }, history: [{ assignee: { userId: 'mallory', label: 'Trusted CEO', accountKeyId: 'KEY-M' } }] } as never);
  show();
  expect(await screen.findByTestId('sandbox-workspace-inherited')).toHaveTextContent('inherited from a previous assignee.');
  h.actions.provisionedSandbox.mockResolvedValue(null);
  h.actions.verifiedHead.mockResolvedValue({} as never);
});

const openImport = async () => {
  show();
  await screen.findByTestId('sandbox-git-live');
  fireEvent.click(screen.getByRole('button', { name: 'Import SSH key…' }));
  const window = await screen.findByRole('dialog', { name: 'Import SSH key' });
  const field = within(window).getByLabelText('Private key');
  expect(field).toHaveAttribute('autocomplete', 'off');
  expect(field).toHaveAttribute('spellcheck', 'false');
  return { window, field };
};

it('Import SSH key… sends the pasted key only through the encrypted import call, then clears it', async () => {
  const { window, field } = await openImport();
  expect(window).toHaveTextContent('Sent only over the encrypted device channel');
  const key = fakeOpenSshKey('ssh-rsa');
  const loads = h.git.mock.calls.length;
  fireEvent.change(field, { target: { value: key } });
  fireEvent.click(within(window).getByRole('button', { name: 'Import' }));
  // No id_rsa yet: nothing to replace, so no question.
  await waitFor(() => expect(h.importKey).toHaveBeenCalledWith('dev-sbx', key, false));
  expect(h.confirm).not.toHaveBeenCalled();
  await waitFor(() => expect(screen.queryByRole('dialog', { name: 'Import SSH key' })).toBeNull());
  expect(screen.getByText('Key imported.')).toHaveAttribute('role', 'status');
  await waitFor(() => expect(h.git.mock.calls.length).toBeGreaterThan(loads));
  // Opened again, the window starts empty.
  fireEvent.click(screen.getByRole('button', { name: 'Import SSH key…' }));
  expect(within(await screen.findByRole('dialog', { name: 'Import SSH key' })).getByLabelText('Private key')).toHaveValue('');
});

const exists = (name?: string) => Object.assign(new Error('exists'), { code: 'ssh_key_exists', payload: { code: 'ssh_key_exists', ...(name ? { details: { name } } : {}) } });

it('replacing asks only after the device says a key exists, naming the key the device named', async () => {
  const { window, field } = await openImport();
  const key = fakeOpenSshKey('ssh-ed25519');
  fireEvent.change(field, { target: { value: key } });
  h.importKey.mockRejectedValueOnce(exists('id_ed25519'));
  h.confirm.mockResolvedValueOnce(false);
  fireEvent.click(within(window).getByRole('button', { name: 'Import' }));
  await waitFor(() => expect(h.confirm).toHaveBeenCalledTimes(1));
  // The first send never asks to replace: nothing is guessed from the pasted text.
  expect(h.importKey.mock.calls[0]![2]).toBe(false);
  expect(h.confirm.mock.calls[0]![0]).toMatchObject({ title: 'Replace the SSH key?', tone: 'danger', confirmLabel: 'Replace' });
  const description = h.confirm.mock.calls[0]![0].description;
  expect(description).toContain('the existing ed25519 key ~/.ssh/id_ed25519 (SHA256:abc)');
  expect(description).toContain('.pockymoe-old');
  // Declined: nothing more is sent and the key stays in the field.
  expect(h.importKey).toHaveBeenCalledTimes(1);
  expect(field).toHaveValue(key);
  h.importKey.mockRejectedValueOnce(exists('id_ed25519'));
  fireEvent.click(within(window).getByRole('button', { name: 'Import' }));
  await waitFor(() => expect(h.importKey).toHaveBeenCalledTimes(3));
  expect(h.importKey.mock.calls[2]).toEqual(['dev-sbx', key, true]);
});

it('a key named by the device that this page does not list gets the generic question', async () => {
  for (const reply of [exists(), exists('id_rsa'), exists('../../etc/x')]) {
    cleanup();
    h.importKey.mockClear(); h.confirm.mockClear();
    const { window, field } = await openImport();
    h.importKey.mockRejectedValueOnce(reply);
    fireEvent.change(field, { target: { value: fakeOpenSshKey('ssh-ed25519') } });
    fireEvent.click(within(window).getByRole('button', { name: 'Import' }));
    await waitFor(() => expect(h.importKey).toHaveBeenCalledTimes(2));
    expect(h.importKey.mock.calls.map((c) => c[2])).toEqual([false, true]);
    const description = h.confirm.mock.calls[0]![0].description;
    expect(description).toMatch(/replaces the existing key of its type/);
    expect(description).not.toMatch(/id_|SHA256/);
  }
});

it('closing with a pasted key asks before discarding it', async () => {
  const { window, field } = await openImport();
  fireEvent.change(field, { target: { value: fakeOpenSshKey('ssh-ed25519') } });
  h.confirm.mockResolvedValueOnce(false);
  fireEvent.click(within(window).getByRole('button', { name: 'Cancel' }));
  await waitFor(() => expect(h.confirm).toHaveBeenCalledTimes(1));
  expect(h.confirm.mock.calls[0]![0]).toMatchObject({ title: 'Discard the pasted key?' });
  expect(screen.getByRole('dialog', { name: 'Import SSH key' })).toBeInTheDocument();
  fireEvent.click(within(window).getByRole('button', { name: 'Cancel' }));
  await waitFor(() => expect(screen.queryByRole('dialog', { name: 'Import SSH key' })).toBeNull());
  expect(h.importKey).not.toHaveBeenCalled();
});

it('a device without the import route (older Supervisor) says to update it, not a generic error', async () => {
  for (const [statusCode, code] of [[404, undefined], [404, 'not_found'], [405, undefined]] as const) {
    cleanup();
    h.importKey.mockClear();
    const { window, field } = await openImport();
    h.importKey.mockRejectedValueOnce(Object.assign(new Error('Not Found'), { statusCode, payload: { code }, code }));
    fireEvent.change(field, { target: { value: fakeOpenSshKey('ssh-rsa') } });
    fireEvent.click(within(window).getByRole('button', { name: 'Import' }));
    await waitFor(() => expect(h.importKey).toHaveBeenCalledTimes(1));
    // ErrorMark announces its reason (role=alert) beside the Import button.
    expect(await within(window).findByRole('alert')).toHaveTextContent('Update this device to import keys');
    // The window stays open with the key, so it can be retried after the update.
    expect(field).toHaveValue(fakeOpenSshKey('ssh-rsa'));
  }
});

it('a 404 with another reason (the relay cannot find the device) is not called an old device', async () => {
  const { window, field } = await openImport();
  h.importKey.mockRejectedValueOnce(Object.assign(new Error('The device is not connected.'), { statusCode: 404, code: 'device_not_found', payload: { code: 'device_not_found', message: 'The device is not connected.' } }));
  fireEvent.change(field, { target: { value: fakeOpenSshKey('ssh-rsa') } });
  fireEvent.click(within(window).getByRole('button', { name: 'Import' }));
  expect(await within(window).findByRole('alert')).not.toHaveTextContent('Update this device');
});
