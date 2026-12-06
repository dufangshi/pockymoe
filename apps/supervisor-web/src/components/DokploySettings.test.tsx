import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { MemoryRouter } from 'react-router-dom';
import { beforeEach, expect, it, vi } from 'vitest';
import { SettingsDialog } from '@pockymoe/thread-ui';
import { setLocale } from '@pockymoe/thread-ui/i18n';
import { DokploySettings } from './DokploySettings';
import * as api from '../lib/environmentApi';
import { markDeviceResourceCacheStale } from '../lib/useDeviceResource';
import {
  dokployStatusFixture,
  environmentConnection,
  environmentsFixture,
  signInOptionsFixture,
  sshMissingSignInOptionFixture,
  sshSignInOptionsFixture,
  standaloneSandbox,
} from '../test/environmentFixtures';

vi.mock('../lib/environmentApi', async original => ({
  ...await original<typeof import('../lib/environmentApi')>(),
  fetchEnvironments: vi.fn(),
  fetchDokployStatus: vi.fn(),
  connectDokploy: vi.fn(),
  installDokploy: vi.fn(),
  updateDokploy: vi.fn(),
  pullDokployImage: vi.fn(),
  validateEnvironmentPath: vi.fn(),
  allowEnvironmentRoot: vi.fn(),
  fetchSignInOptions: vi.fn(),
  createStandaloneSandbox: vi.fn(),
  saveEnvironmentConnection: vi.fn(),
  saveSandboxBudget: vi.fn(),
  testEnvironmentConnection: vi.fn(),
  actOnStandaloneSandbox: vi.fn(),
  deleteStandaloneSandbox: vi.fn(),
}));

beforeEach(() => {
  vi.clearAllMocks();
  localStorage.clear();
  setLocale('en', false);
  vi.mocked(api.fetchEnvironments).mockResolvedValue(environmentsFixture());
  vi.mocked(api.fetchDokployStatus).mockResolvedValue(dokployStatusFixture());
  vi.mocked(api.fetchSignInOptions).mockResolvedValue(signInOptionsFixture());
  vi.mocked(api.connectDokploy).mockResolvedValue(environmentConnection);
  vi.mocked(api.saveEnvironmentConnection).mockResolvedValue(environmentConnection);
  vi.mocked(api.testEnvironmentConnection).mockResolvedValue({ ok: true, detail: 'redacted' });
  vi.mocked(api.createStandaloneSandbox).mockResolvedValue({
    ...standaloneSandbox,
    id: 'sbx-new',
    name: 'sandbox-1234',
    state: 'stopped',
  });
  vi.mocked(api.validateEnvironmentPath).mockResolvedValue({
    status: 'exists',
    canonicalPath: '/projects/data',
    canAllowRoot: false,
    detail: null,
  });
  vi.mocked(api.allowEnvironmentRoot).mockResolvedValue({
    ...environmentConnection,
    allowedRoots: ['/projects', '/srv/datasets'],
  });
  vi.mocked(api.actOnStandaloneSandbox).mockImplementation(async (_id, action) => ({
    ...standaloneSandbox,
    state: action === 'stop' ? 'stopped' : 'starting',
  }));
  vi.mocked(api.deleteStandaloneSandbox).mockResolvedValue({ ...standaloneSandbox, state: 'deleted' });
});

async function open() {
  render(
    <MemoryRouter>
      <SettingsDialog
        open
        onOpenChange={() => {}}
        sections={[{ id: 'environments', label: 'Persistent sandboxes', content: <DokploySettings /> }]}
      />
    </MemoryRouter>,
  );
  await screen.findByTestId('dokploy-status-card');
}

function openAdvanced() {
  const section = screen.getByTestId('env-advanced-settings');
  const toggle = within(section).getByRole('button', { name: /Advanced settings/ });
  if (toggle.getAttribute('aria-expanded') !== 'true') {
    fireEvent.click(toggle);
  }
}

const row = () => within(screen.getByRole('article', { name: 'Local Dokploy' }));

it('shows zero-input Dokploy status and connects locally with a single API key field', async () => {
  vi.mocked(api.fetchEnvironments).mockResolvedValue({
    ...environmentsFixture(),
    connections: [],
    sandboxes: [],
  });
  vi.mocked(api.fetchDokployStatus).mockResolvedValue(
    dokployStatusFixture({ connected: false, connectedConnectionId: null }),
  );
  await open();
  const card = within(screen.getByTestId('dokploy-status-card'));
  expect(card.getByText('Running')).toBeVisible();
  expect(card.getByText('Version v0.30.6')).toBeVisible();
  expect(card.getByText('Not connected')).toBeVisible();
  fireEvent.click(card.getByRole('button', { name: 'Connect' }));

  const dialog = within(await screen.findByRole('dialog', { name: 'Connect local Dokploy' }));
  expect(dialog.getByRole('link', { name: /Create key in Dokploy/ })).toHaveAttribute(
    'href',
    'http://127.0.0.1:3000/dashboard/settings/profile',
  );
  fireEvent.change(dialog.getByLabelText(/Dokploy API key/), {
    target: { value: 'synthetic-one-click-key' },
  });
  fireEvent.click(dialog.getByRole('button', { name: 'Connect' }));
  await waitFor(() =>
    expect(api.connectDokploy).toHaveBeenCalledWith(
      { apiKey: 'synthetic-one-click-key', baseUrl: 'http://127.0.0.1:3000' },
      null,
    ),
  );
  await waitFor(() => expect(screen.queryByRole('dialog', { name: 'Connect local Dokploy' })).toBeNull());
  expect(JSON.stringify(localStorage)).not.toContain('synthetic-one-click-key');
  expect(document.body.textContent).not.toContain('synthetic-one-click-key');
});

it('creates a small standard sandbox with every field left blank', async () => {
  await open();
  fireEvent.click(screen.getByRole('button', { name: 'New persistent sandbox' }));
  const dialog = within(await screen.findByRole('dialog', { name: 'New persistent sandbox' }));
  // The keyring limitation is plainly shown and cannot be checked.
  expect(dialog.getByText(/Uses OS keyring \/ Keychain/)).toBeVisible();
  expect(within(dialog.getByText('Antigravity').closest('li')!).getByRole('checkbox')).toBeDisabled();
  expect(dialog.getByRole('radio', { name: /Standard development/ })).toBeChecked();
  fireEvent.click(dialog.getByRole('button', { name: 'Create' }));
  await waitFor(() =>
    expect(api.createStandaloneSandbox).toHaveBeenCalledWith(
      { connectionId: 'dokploy-local', size: 'small', profile: 'standard', allowTun: false, start: true },
      null,
    ),
  );
  await waitFor(() => expect(screen.queryByRole('dialog', { name: 'New persistent sandbox' })).toBeNull());
  expect(await screen.findByRole('article', { name: 'sandbox-1234' })).toBeVisible();
});

it('creates a sandbox with a profile, TUN, an allowed directory, a sign-in and a pasted Add device command', async () => {
  vi.mocked(api.validateEnvironmentPath).mockResolvedValueOnce({
    status: 'outsideAllowedRoots',
    canonicalPath: '/srv/datasets',
    canAllowRoot: true,
    detail: null,
  });
  await open();
  fireEvent.click(screen.getByRole('button', { name: 'New persistent sandbox' }));
  const dialog = within(await screen.findByRole('dialog', { name: 'New persistent sandbox' }));
  fireEvent.change(dialog.getByLabelText('Name (optional)'), { target: { value: 'gpu-box' } });
  fireEvent.click(dialog.getByRole('button', { name: /^Large/ }));

  // TUN is a standard-profile option: locking turns it off and disables it.
  const tun = dialog.getByRole('checkbox', { name: /Allow virtual network interface/ });
  fireEvent.click(tun);
  fireEvent.click(dialog.getByRole('radio', { name: /Locked/ }));
  expect(tun).toBeDisabled();
  expect(tun).not.toBeChecked();
  fireEvent.click(dialog.getByRole('radio', { name: /Standard development/ }));
  fireEvent.click(tun);

  fireEvent.click(dialog.getByRole('button', { name: 'Add directory' }));
  fireEvent.change(dialog.getByPlaceholderText('/path/to/directory'), { target: { value: '/srv/datasets' } });
  await waitFor(() => expect(dialog.getByText('Outside allowed mount roots.')).toBeVisible());
  fireEvent.click(dialog.getByRole('button', { name: 'Allow this directory' }));
  const allowConfirm = within(await screen.findByRole('dialog', { name: 'Allow mounting this directory?' }));
  fireEvent.click(allowConfirm.getByRole('button', { name: 'Allow directory' }));
  await waitFor(() => expect(api.allowEnvironmentRoot).toHaveBeenCalledWith('dokploy-local', '/srv/datasets', null));
  await waitFor(() => expect(dialog.getByText('Directory exists and is allowed.')).toBeVisible());
  fireEvent.click(within(dialog.getByText('Codex').closest('li')!).getByRole('checkbox'));

  // Local mode: the sandbox joins no account unless an Add device command is pasted (collapsed).
  expect(dialog.queryByRole('radio', { name: 'My account' })).toBeNull();
  expect(dialog.getByText('Nobody can open it until it joins an account.')).toBeVisible();
  expect(dialog.queryByPlaceholderText(/Paste the command/)).toBeNull();
  fireEvent.click(dialog.getByRole('button', { name: 'Paste an Add device command instead' }));
  const command = dialog.getByPlaceholderText(/Paste the command/);
  fireEvent.change(command, { target: { value: 'echo nothing' } });
  expect(dialog.getByRole('button', { name: 'Create' })).toBeDisabled();
  fireEvent.change(command, {
    target: { value: "curl -fsSL 'https://web.example.test/setup.sh' | POCKYMOE_ENROLL_SECRET='secret-1' sh -s -- --relay 'https://relay.example.test' --token 'rcd_0123456789abcdef0123' --port 45679 --web-origin 'https://web.example.test' --account-key 'key-1'" },
  });
  expect(dialog.getByText('Connects to relay.example.test as a device bound to the account key')).toBeVisible();
  fireEvent.click(dialog.getByRole('checkbox', { name: /Start it after creating/ }));
  fireEvent.click(dialog.getByRole('button', { name: 'Create' }));
  await waitFor(() =>
    expect(api.createStandaloneSandbox).toHaveBeenCalledWith(
      {
        connectionId: 'dokploy-local',
        name: 'gpu-box',
        size: 'large',
        profile: 'standard',
        allowTun: true,
        extraMounts: [{ source: '/srv/datasets', readOnly: true }],
        signInPicks: [{ harness: 'codex', readOnly: true }],
        relayServerUrl: 'https://relay.example.test',
        relayAgentToken: 'rcd_0123456789abcdef0123',
        webOrigin: 'https://web.example.test',
        accountKey: 'key-1',
        enrollSecret: 'secret-1',
        start: false,
      },
      null,
    ),
  );
  expect(JSON.stringify(localStorage)).not.toContain('secret-1');
}, 20_000);

it('hides host mounts for a connection on a remote Dokploy server', async () => {
  vi.mocked(api.fetchEnvironments).mockResolvedValue({
    ...environmentsFixture(),
    connections: [{ ...environmentConnection, dokployServerId: 'remote-1' }],
  });
  await open();
  fireEvent.click(screen.getByRole('button', { name: 'New persistent sandbox' }));
  const dialog = within(await screen.findByRole('dialog', { name: 'New persistent sandbox' }));
  expect(dialog.getByText(/only available on a local Dokploy connection/)).toBeVisible();
  expect(dialog.queryByRole('button', { name: 'Add directory' })).toBeNull();
});

it('shows profile, TUN, Relay and sign-in badges on sandbox cards and only offers actions for standalone ones', async () => {
  vi.mocked(api.fetchEnvironments).mockResolvedValue({
    ...environmentsFixture(),
    sandboxes: [
      { ...standaloneSandbox, allowTun: true },
      { ...standaloneSandbox, id: 'org-1', name: 'org-box', kind: 'org', profile: 'locked', relayConfigured: true },
    ],
  });
  await open();
  const card = within(screen.getByRole('article', { name: 'dev-box' }));
  expect(card.getByText('Standard · sudo')).toBeVisible();
  expect(card.getByText('TUN')).toBeVisible();
  expect(card.getByText('Codex sign-in mounted')).toBeVisible();
  expect(card.getByRole('button', { name: 'Stop' })).toBeVisible();
  const org = within(screen.getByRole('article', { name: 'org-box' }));
  expect(org.getByText('Org sandbox')).toBeVisible();
  expect(org.getByText('Locked')).toBeVisible();
  expect(org.queryByRole('button', { name: 'Stop' })).toBeNull();
  act(() => setLocale('zh-CN', false));
  expect(card.getByText('标准开发 · sudo')).toBeVisible();
  expect(card.getByText('挂载了 Codex 登录')).toBeVisible();
});

it('offers Dokploy update confirmation warning about restarts and triggers update job', async () => {
  vi.mocked(api.fetchDokployStatus).mockResolvedValue(
    dokployStatusFixture({
      version: 'v0.30.2',
      recommendedVersion: 'v0.30.6',
      updateAvailable: true,
      canUpdate: true,
    }),
  );
  vi.mocked(api.updateDokploy).mockResolvedValue({
    state: 'running',
    action: 'update',
    command: 'docker service update --force --image dokploy/dokploy:v0.30.6 dokploy',
    logs: '',
    startedAt: '2026-11-30T00:00:00Z',
  });
  await open();
  const card = within(screen.getByTestId('dokploy-status-card'));
  fireEvent.click(card.getByRole('button', { name: /Update to v0.30.6/ }));
  const confirm = within(await screen.findByRole('dialog', { name: 'Update local Dokploy to v0.30.6?' }));
  expect(confirm.getByText(/may restart during the update/)).toBeVisible();
  fireEvent.click(confirm.getByRole('button', { name: 'Update Dokploy' }));
  await waitFor(() => expect(api.updateDokploy).toHaveBeenCalledWith('v0.30.6', null));
  expect(await screen.findByTestId('dokploy-job')).toBeVisible();
});

it('edits a saved connection under Advanced settings, never prefills its key and clears it on successful save', async () => {
  await open();
  openAdvanced();
  fireEvent.click(row().getByRole('button', { name: 'Edit' }));
  const editor = within(screen.getByRole('dialog', { name: 'Edit connection' }));
  expect(editor.getByLabelText(/API key/)).toHaveValue('');
  fireEvent.change(editor.getByLabelText('Name'), { target: { value: 'Renamed' } });
  fireEvent.click(editor.getByRole('button', { name: 'Save' }));
  await waitFor(() =>
    expect(api.saveEnvironmentConnection).toHaveBeenCalledWith(
      'dokploy-local',
      expect.not.objectContaining({ apiKey: expect.anything() }),
      null,
    ),
  );
  await waitFor(() => expect(screen.queryByRole('dialog', { name: 'Edit connection' })).toBeNull());
  fireEvent.click(row().getByRole('button', { name: 'Edit' }));
  fireEvent.change(screen.getByLabelText(/API key/), { target: { value: 'synthetic-component-key' } });
  fireEvent.click(screen.getByRole('button', { name: 'Save' }));
  await screen.findByText('Saved');
  expect(JSON.stringify(localStorage)).not.toContain('synthetic-component-key');
  expect(document.body.textContent).not.toContain('synthetic-component-key');
});

it('protects edits when closing the nested connection form, and retains them on cancel', async () => {
  await open();
  openAdvanced();
  fireEvent.click(row().getByRole('button', { name: 'Edit' }));
  fireEvent.change(screen.getByLabelText('Name'), { target: { value: 'Keep this' } });
  fireEvent.click(screen.getByRole('button', { name: 'Cancel' }));
  const confirm = within(await screen.findByRole('dialog', { name: 'Discard unsaved changes?' }));
  fireEvent.click(confirm.getByRole('button', { name: 'Cancel' }));
  expect(screen.getByLabelText('Name')).toHaveValue('Keep this');
  expect(api.saveEnvironmentConnection).not.toHaveBeenCalled();
});

it('hides removed outbound egress fields in connection rows and the connection editor', async () => {
  await open();
  openAdvanced();
  expect(row().queryByText(/No outbound network|outbound hosts/i)).toBeNull();
  fireEvent.click(row().getByRole('button', { name: 'Edit' }));
  expect(screen.queryByLabelText(/Allowed outbound domains/i)).toBeNull();
  fireEvent.click(screen.getByRole('button', { name: 'Save' }));
  await waitFor(() => expect(api.saveEnvironmentConnection).toHaveBeenCalledTimes(1));
  expect(vi.mocked(api.saveEnvironmentConnection).mock.calls[0]![1]).not.toHaveProperty('allowedEgressHosts');
});

it('tests a saved connection and keeps upstream error text out of feedback', async () => {
  vi.mocked(api.testEnvironmentConnection).mockRejectedValueOnce(new Error('sensitive upstream body'));
  await open();
  openAdvanced();
  fireEvent.click(row().getByRole('button', { name: 'Test connection' }));
  await waitFor(() => expect(row().getByRole('button', { name: 'Test connection' })).toBeEnabled());
  fireEvent.click(row().getByRole('button', { name: 'Why it failed' }));
  expect(await screen.findByRole('dialog', { name: 'Why it failed' })).toHaveTextContent('Connection test failed');
  expect(document.body.textContent).not.toContain('sensitive upstream body');
  fireEvent.click(screen.getByRole('button', { name: 'Retry' }));
  await screen.findByText('Connection successful');
});

it('saves the budget and deletes a sandbox only after explicit confirmation', async () => {
  await open();
  openAdvanced();
  fireEvent.click(screen.getByRole('button', { name: 'Edit budget' }));
  const budget = within(screen.getByRole('dialog', { name: 'Edit budget' }));
  fireEvent.change(budget.getByLabelText('Total CPU budget (cores)'), { target: { value: '0' } });
  expect(budget.getByRole('button', { name: 'Save' })).toBeDisabled();
  fireEvent.change(budget.getByLabelText('Total CPU budget (cores)'), { target: { value: '12' } });
  vi.mocked(api.saveSandboxBudget).mockResolvedValue({ ...environmentsFixture().budget, maxCpu: 12 });
  fireEvent.click(budget.getByRole('button', { name: 'Save' }));
  await screen.findByText('Saved');
  expect(api.saveSandboxBudget).toHaveBeenCalledWith({ maxRunning: 3, maxCpu: 12, maxMemoryBytes: 8 * 1024 ** 3 }, null);
  const card = within(screen.getByRole('article', { name: 'dev-box' }));
  fireEvent.click(card.getByRole('button', { name: 'Delete' }));
  expect(api.deleteStandaloneSandbox).not.toHaveBeenCalled();
  const confirm = within(screen.getByRole('dialog', { name: 'Delete persistent sandbox dev-box?' }));
  fireEvent.click(confirm.getByRole('button', { name: 'Delete sandbox' }));
  await waitFor(() => expect(api.deleteStandaloneSandbox).toHaveBeenCalledWith('sbx-0123456789abcdef', null));
  await waitFor(() => expect(screen.queryByRole('article', { name: 'dev-box' })).toBeNull());
});

it('shows a skeleton on first load and renders cached environments immediately on remount', async () => {
  let resolveRefresh!: (value: ReturnType<typeof environmentsFixture>) => void;
  vi.mocked(api.fetchEnvironments)
    .mockResolvedValueOnce(environmentsFixture())
    .mockImplementationOnce(() => new Promise(resolve => { resolveRefresh = resolve; }));

  const first = render(
    <MemoryRouter>
      <SettingsDialog
        open
        onOpenChange={() => {}}
        sections={[{ id: 'environments', label: 'Persistent sandboxes', content: <DokploySettings /> }]}
      />
    </MemoryRouter>,
  );
  expect(screen.getByTestId('settings-skeleton')).toBeVisible();
  expect(await screen.findByRole('article', { name: 'dev-box' })).toBeVisible();
  first.unmount();

  markDeviceResourceCacheStale();
  render(
    <MemoryRouter>
      <SettingsDialog
        open
        onOpenChange={() => {}}
        sections={[{ id: 'environments', label: 'Persistent sandboxes', content: <DokploySettings /> }]}
      />
    </MemoryRouter>,
  );
  expect(screen.queryByTestId('settings-skeleton')).toBeNull();
  expect(screen.getByRole('article', { name: 'dev-box' })).toBeVisible();
  await act(async () => { resolveRefresh(environmentsFixture()); });
});

it('shows Antigravity file sign-in hint when off and selectable read-only mount when token file exists', async () => {
  vi.mocked(api.fetchSignInOptions).mockResolvedValueOnce([
    {
      id: 'antigravity',
      name: 'Google Antigravity',
      installed: true,
      supported: false,
      available: false,
      sourcePath: null,
      targetPath: null,
      readOnlySufficient: false,
      readOnlyMode: false,
      readOnlyOptionAvailable: false,
      readOnlySourcePath: null,
      readOnlyTargetPath: null,
      environmentVariables: [],
      inDefaultImage: false,
      noteKey: 'antigravityKeyring',
      detail: null,
    },
  ]);
  const first = render(<DokploySettings />);
  await screen.findByTestId('dokploy-status-card');
  fireEvent.click(screen.getByRole('button', { name: 'New persistent sandbox' }));
  const d1 = within(await screen.findByRole('dialog', { name: 'New persistent sandbox' }));
  expect(
    d1.getByText(/Enable file sign-in in Settings → Harnesses → Google Antigravity/),
  ).toBeVisible();
  expect(within(d1.getByText('Google Antigravity').closest('li')!).getByRole('checkbox')).toBeDisabled();
  first.unmount();
  markDeviceResourceCacheStale();

  vi.mocked(api.fetchSignInOptions).mockResolvedValueOnce([
    {
      id: 'antigravity',
      name: 'Google Antigravity',
      installed: true,
      supported: true,
      available: true,
      sourcePath: '/home/owner/.gemini/antigravity-cli/antigravity-oauth-token',
      targetPath: '/pockymoe/state/.gemini/antigravity-cli/antigravity-oauth-token',
      readOnlySufficient: true,
      readOnlyMode: true,
      readOnlyOptionAvailable: false,
      readOnlySourcePath: '/home/owner/.gemini/antigravity-cli/antigravity-oauth-token',
      readOnlyTargetPath: '/pockymoe/state/.gemini/antigravity-cli/antigravity-oauth-token',
      environmentVariables: ['AGY_CLI_FORCE_FILE_TOKEN_STORAGE'],
      inDefaultImage: false,
      noteKey: 'antigravityNative',
      detail: null,
    },
  ]);
  render(<DokploySettings />);
  await screen.findByTestId('dokploy-status-card');
  fireEvent.click(screen.getByRole('button', { name: 'New persistent sandbox' }));
  const d2 = within(await screen.findByRole('dialog', { name: 'New persistent sandbox' }));
  const row = d2.getByText('Google Antigravity').closest('li')!;
  const checkbox = within(row).getByRole('checkbox');
  expect(checkbox).toBeEnabled();
  fireEvent.click(checkbox);
  // Read-only only: no RW toggle button appears.
  expect(within(row).queryByRole('button', { name: 'RW' })).toBeNull();
  fireEvent.click(d2.getByRole('button', { name: 'Create' }));
  await waitFor(() =>
    expect(api.createStandaloneSandbox).toHaveBeenCalledWith(
      expect.objectContaining({
        connectionId: 'dokploy-local',
        signInPicks: [{ harness: 'antigravity', readOnly: true }],
      }),
      null,
    ),
  );
});

it('offers one SSH key row: a choice of usable keys, unusable ones explained, one read-only pick', async () => {
  vi.mocked(api.fetchSignInOptions).mockResolvedValue([...signInOptionsFixture(), ...sshSignInOptionsFixture()]);
  await open();
  fireEvent.click(screen.getByRole('button', { name: 'New persistent sandbox' }));
  const dialog = within(await screen.findByRole('dialog', { name: 'New persistent sandbox' }));
  const rows = dialog.getAllByText('SSH key for Git');
  expect(rows).toHaveLength(1);
  const row = within(rows[0]!.closest('li')!);
  expect(row.getByText('Read-only')).toBeVisible();
  expect(row.getByText(/Agents in the sandbox can read and copy this key, so use a dedicated deploy key/)).toBeVisible();
  expect(row.getByText('SHA256:id_ed25519Fingerprint0123456789abcdefABCDEF012345')).toBeVisible();
  fireEvent.click(row.getByRole('button', { name: 'Why it is unavailable' }));
  expect(await screen.findByText("id_rsa can't be mounted")).toBeVisible();
  expect(screen.getByText(/run chmod 600/)).toBeVisible();

  fireEvent.click(row.getByRole('combobox', { name: 'SSH key' }));
  fireEvent.click(await screen.findByRole('option', { name: 'id_ecdsa' }));
  expect(row.getByText('SHA256:id_ecdsaFingerprint0123456789abcdefABCDEF012345')).toBeVisible();
  fireEvent.click(row.getByRole('checkbox'));
  fireEvent.click(dialog.getByRole('button', { name: 'Create' }));
  await waitFor(() =>
    expect(api.createStandaloneSandbox).toHaveBeenCalledWith(
      expect.objectContaining({ signInPicks: [{ harness: 'ssh', readOnly: true, keyPath: '/home/owner/.ssh/id_ecdsa' }] }),
      null,
    ),
  );
});

it('disables the SSH key row when ~/.ssh has no key', async () => {
  vi.mocked(api.fetchSignInOptions).mockResolvedValue(sshMissingSignInOptionFixture());
  await open();
  fireEvent.click(screen.getByRole('button', { name: 'New persistent sandbox' }));
  const dialog = within(await screen.findByRole('dialog', { name: 'New persistent sandbox' }));
  const row = within(dialog.getByText('SSH key for Git').closest('li')!);
  expect(row.getByRole('checkbox')).toBeDisabled();
  expect(row.getByText('No SSH key in ~/.ssh')).toBeVisible();
  act(() => setLocale('zh-CN', false));
  expect(row.getByText('~/.ssh 中没有 SSH 密钥')).toBeVisible();
});

it('shows one SSH badge for the key and known_hosts, and names each file', async () => {
  vi.mocked(api.fetchEnvironments).mockResolvedValue({
    ...environmentsFixture(),
    sandboxes: [{
      ...standaloneSandbox,
      name: 'ssh-box',
      signInMounts: [
        { harness: 'ssh', source: '/home/owner/.ssh/id_ed25519', target: '/credentials/ssh/id', readOnly: true },
        { harness: 'ssh', source: '/home/owner/.ssh/known_hosts', target: '/credentials/ssh/known_hosts', readOnly: true },
      ],
    }],
  });
  await open();
  const card = within(screen.getByRole('article', { name: 'ssh-box' }));
  expect(card.getAllByText('SSH sign-in mounted')).toHaveLength(1);
  fireEvent.click(card.getByRole('button', { name: /ssh-box/ }));
  expect(card.getByText('SSH')).toBeVisible();
  expect(card.getByText('SSH known_hosts')).toBeVisible();
});
