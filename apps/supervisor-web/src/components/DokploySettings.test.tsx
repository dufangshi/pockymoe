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
  isolatedEnvironment,
  requestFixture,
  signInOptionsFixture,
  sshMissingSignInOptionFixture,
  sshSignInOptionsFixture,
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
  createEnvironment: vi.fn(),
  fetchEnvironmentRequests: vi.fn(),
  saveEnvironmentConnection: vi.fn(),
  saveEnvironmentBudget: vi.fn(),
  testEnvironmentConnection: vi.fn(),
  actOnEnvironment: vi.fn(),
}));

beforeEach(() => {
  vi.clearAllMocks();
  localStorage.clear();
  setLocale('en', false);
  vi.mocked(api.fetchEnvironmentRequests).mockResolvedValue([]);
  vi.mocked(api.fetchEnvironments).mockResolvedValue(environmentsFixture());
  vi.mocked(api.fetchDokployStatus).mockResolvedValue(dokployStatusFixture());
  vi.mocked(api.fetchSignInOptions).mockResolvedValue(signInOptionsFixture());
  vi.mocked(api.connectDokploy).mockResolvedValue(environmentConnection);
  vi.mocked(api.saveEnvironmentConnection).mockResolvedValue(environmentConnection);
  vi.mocked(api.testEnvironmentConnection).mockResolvedValue({ ok: true, detail: 'redacted' });
  vi.mocked(api.createEnvironment).mockResolvedValue({
    ...isolatedEnvironment,
    id: 'env-new',
    name: 'pockymoe-1234',
    threadId: '',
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
  vi.mocked(api.actOnEnvironment).mockImplementation(async (_id, action) => ({
    ...isolatedEnvironment,
    state: action === 'destroy' ? 'destroyed' : action === 'stop' ? 'stopped' : 'starting',
  }));
});

async function open() {
  render(
    <MemoryRouter>
      <SettingsDialog
        open
        onOpenChange={() => {}}
        sections={[{ id: 'environments', label: 'Isolated environments', content: <DokploySettings /> }]}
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
    environments: [],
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

it('creates an environment with all fields left blank, validates extra directories, allows outside roots, and picks sign-in mounts', async () => {
  await open();
  fireEvent.click(screen.getByRole('button', { name: 'New isolated environment' }));
  const dialog = within(await screen.findByRole('dialog', { name: 'New isolated environment' }));

  // Antigravity keyring limitation is plainly shown and cannot be checked.
  expect(dialog.getByText(/Uses OS keyring \/ Keychain/)).toBeVisible();
  const antigravityRow = dialog.getByText('Antigravity').closest('li')!;
  expect(within(antigravityRow).getByRole('checkbox')).toBeDisabled();

  // Clicking Create with nothing filled in works directly.
  fireEvent.click(dialog.getByRole('button', { name: 'Create' }));
  await waitFor(() =>
    expect(api.createEnvironment).toHaveBeenCalledWith(
      { connectionId: 'dokploy-local' },
      null,
    ),
  );
  await waitFor(() =>
    expect(screen.queryByRole('dialog', { name: 'New isolated environment' })).toBeNull(),
  );

  // Open again to test outside-root one-click allow + sign-in mount pick.
  vi.mocked(api.validateEnvironmentPath).mockResolvedValueOnce({
    status: 'outsideAllowedRoots',
    canonicalPath: '/srv/datasets',
    canAllowRoot: true,
    detail: null,
  });
  fireEvent.click(screen.getByRole('button', { name: 'New isolated environment' }));
  const dialog2 = within(await screen.findByRole('dialog', { name: 'New isolated environment' }));
  fireEvent.click(dialog2.getByRole('button', { name: 'Add directory' }));
  fireEvent.change(dialog2.getByPlaceholderText('/path/to/directory'), {
    target: { value: '/srv/datasets' },
  });
  await waitFor(() => expect(dialog2.getByText('Outside allowed mount roots.')).toBeVisible());
  fireEvent.click(dialog2.getByRole('button', { name: 'Allow this directory' }));
  const allowConfirm = within(await screen.findByRole('dialog', { name: 'Allow mounting this directory?' }));
  fireEvent.click(allowConfirm.getByRole('button', { name: 'Allow directory' }));
  await waitFor(() =>
    expect(api.allowEnvironmentRoot).toHaveBeenCalledWith('dokploy-local', '/srv/datasets', null),
  );
  await waitFor(() => expect(dialog2.getByText('Directory exists and is allowed.')).toBeVisible());

  // Pick Codex sign-in mount (defaults to RO) and submit.
  const codexRow = dialog2.getByText('Codex').closest('li')!;
  fireEvent.click(within(codexRow).getByRole('checkbox'));
  fireEvent.click(dialog2.getByRole('button', { name: 'Create' }));
  await waitFor(() =>
    expect(api.createEnvironment).toHaveBeenLastCalledWith(
      {
        connectionId: 'dokploy-local',
        extraMounts: [{ source: '/srv/datasets', readOnly: true }],
        signInPicks: [{ harness: 'codex', readOnly: true }],
      },
      null,
    ),
  );
});

it('shows agent-created badge and mounted sign-in badges on environment cards', async () => {
  vi.mocked(api.fetchEnvironments).mockResolvedValue({
    ...environmentsFixture(),
    environments: [
      {
        ...isolatedEnvironment,
        id: 'env-agent',
        name: 'agent-sandbox',
        createdBy: 'agent',
        signInMounts: [
          {
            harness: 'codex',
            source: '/home/owner/.codex/auth.json',
            target: '/pockymoe/state/codex/auth.json',
            readOnly: true,
          },
        ],
      },
    ],
  });
  await open();
  const card = within(screen.getByRole('article', { name: 'agent-sandbox' }));
  expect(card.getByText('Created by agent')).toBeVisible();
  expect(card.getByText('Codex sign-in mounted')).toBeVisible();
  act(() => setLocale('zh-CN', false));
  expect(card.getByText('智能体创建')).toBeVisible();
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

it('validates budget reserves and reports the actual lifecycle after explicit destroy confirmation', async () => {
  await open();
  openAdvanced();
  fireEvent.click(screen.getByRole('button', { name: 'Edit budget' }));
  const budget = within(screen.getByRole('dialog', { name: 'Edit budget' }));
  fireEvent.change(budget.getByLabelText('Reserved CPU (cores)'), { target: { value: '999' } });
  expect(budget.getByRole('button', { name: 'Save' })).toBeDisabled();
  fireEvent.change(budget.getByLabelText('Reserved CPU (cores)'), { target: { value: '2' } });
  vi.mocked(api.saveEnvironmentBudget).mockResolvedValue({ ...environmentsFixture().budget, reservedCpu: 2 });
  fireEvent.click(budget.getByRole('button', { name: 'Save' }));
  await screen.findByText('Saved');
  const env = within(screen.getByRole('article', { name: 'Feature worktree' }));
  fireEvent.click(env.getByRole('button', { name: 'Destroy' }));
  expect(api.actOnEnvironment).not.toHaveBeenCalled();
  const confirm = within(screen.getByRole('dialog', { name: 'Destroy this environment?' }));
  expect(confirm.getByText(/Keep project files, the original working copy and environment state/)).toBeVisible();
  fireEvent.click(confirm.getByRole('button', { name: 'Destroy' }));
  await waitFor(() => expect(api.actOnEnvironment).toHaveBeenCalledWith('env-one', 'destroy', null));
  await env.findByText('Destroyed');
  act(() => setLocale('zh-CN', false));
  expect(env.getByText('已销毁')).toBeVisible();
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
        sections={[{ id: 'environments', label: 'Isolated environments', content: <DokploySettings /> }]}
      />
    </MemoryRouter>,
  );
  expect(screen.getByTestId('settings-skeleton')).toBeVisible();
  expect(await screen.findByRole('article', { name: 'Feature worktree' })).toBeVisible();
  first.unmount();

  markDeviceResourceCacheStale();
  render(
    <MemoryRouter>
      <SettingsDialog
        open
        onOpenChange={() => {}}
        sections={[{ id: 'environments', label: 'Isolated environments', content: <DokploySettings /> }]}
      />
    </MemoryRouter>,
  );
  expect(screen.queryByTestId('settings-skeleton')).toBeNull();
  expect(screen.getByRole('article', { name: 'Feature worktree' })).toBeVisible();
  await act(async () => { resolveRefresh(environmentsFixture()); });
});

it('never offers a sandbox-only connection for thread environments, but lists it under Advanced', async () => {
  const sandboxOnly = {
    ...environmentConnection,
    id: 'dokploy-sandbox',
    name: 'Org Sandboxes',
    purposes: ['sandboxes'] as api.ConnectionPurpose[],
  };
  const shared = {
    ...environmentConnection,
    id: 'dokploy-shared',
    name: 'Shared Dokploy',
    purposes: ['environments', 'sandboxes'] as api.ConnectionPurpose[],
  };
  vi.mocked(api.fetchEnvironments).mockResolvedValueOnce({
    ...environmentsFixture(),
    connections: [sandboxOnly],
    environments: [],
  });
  const first = render(<DokploySettings />);
  await screen.findByTestId('dokploy-status-card');
  expect(screen.getByRole('button', { name: 'New isolated environment' })).toBeDisabled();
  fireEvent.click(within(screen.getByTestId('env-advanced-settings')).getByRole('button', { name: /Advanced settings/ }));
  // Advanced lists every connection so a sandbox one can be edited and designated;
  // it just never counts as a place to create a thread environment.
  expect(screen.getByRole('article', { name: 'Org Sandboxes' })).toBeVisible();
  first.unmount();
  markDeviceResourceCacheStale();

  vi.mocked(api.fetchEnvironments).mockResolvedValueOnce({
    ...environmentsFixture(),
    connections: [sandboxOnly, shared],
    environments: [],
  });
  render(<DokploySettings />);
  await waitFor(() =>
    expect(screen.getByRole('button', { name: 'New isolated environment' })).toBeEnabled(),
  );
  fireEvent.click(within(screen.getByTestId('env-advanced-settings')).getByRole('button', { name: /Advanced settings/ }));
  expect(screen.getByRole('article', { name: 'Shared Dokploy' })).toBeVisible();
  expect(screen.getByRole('article', { name: 'Org Sandboxes' })).toBeVisible();
});

it('keeps pending legacy isolation requests visible and reviewable in Settings', async () => {
  vi.mocked(api.fetchEnvironmentRequests).mockResolvedValue([requestFixture()]);
  render(<DokploySettings />);
  const requests = await screen.findByTestId('environment-requests');
  const row = within(requests).getByRole('button', { name: /Agent proposal/ });
  expect(row).toBeVisible();
  fireEvent.click(row);
  const dialog = await screen.findByRole('dialog', { name: 'Agent proposal' });
  expect(within(dialog).getByText('Native file login')).toBeVisible();
  expect(within(dialog).getByRole('button', { name: 'Approve and migrate when idle' })).toBeEnabled();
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
      egressHosts: [],
      inDefaultImage: false,
      noteKey: 'antigravityKeyring',
      detail: null,
    },
  ]);
  const first = render(<DokploySettings />);
  await screen.findByTestId('dokploy-status-card');
  fireEvent.click(screen.getByRole('button', { name: 'New isolated environment' }));
  const d1 = within(await screen.findByRole('dialog', { name: 'New isolated environment' }));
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
      egressHosts: [],
      inDefaultImage: false,
      noteKey: 'antigravityNative',
      detail: null,
    },
  ]);
  render(<DokploySettings />);
  await screen.findByTestId('dokploy-status-card');
  fireEvent.click(screen.getByRole('button', { name: 'New isolated environment' }));
  const d2 = within(await screen.findByRole('dialog', { name: 'New isolated environment' }));
  const row = d2.getByText('Google Antigravity').closest('li')!;
  const checkbox = within(row).getByRole('checkbox');
  expect(checkbox).toBeEnabled();
  fireEvent.click(checkbox);
  // Read-only only: no RW toggle button appears.
  expect(within(row).queryByRole('button', { name: 'RW' })).toBeNull();
  fireEvent.click(d2.getByRole('button', { name: 'Create' }));
  await waitFor(() =>
    expect(api.createEnvironment).toHaveBeenCalledWith(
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
  fireEvent.click(screen.getByRole('button', { name: 'New isolated environment' }));
  const dialog = within(await screen.findByRole('dialog', { name: 'New isolated environment' }));
  const rows = dialog.getAllByText('SSH key for Git');
  expect(rows).toHaveLength(1);
  const row = within(rows[0]!.closest('li')!);
  expect(row.getByText('Read-only')).toBeVisible();
  expect(row.getByText(/Keys with a passphrase are refused/)).toBeVisible();
  expect(row.getByText(/Agents in the environment can read and copy this key, so use a dedicated deploy key/)).toBeVisible();
  expect(row.getByText('SHA256:id_ed25519Fingerprint0123456789abcdefABCDEF012345')).toBeVisible();
  // The unusable key is named; its reason sits behind the mark.
  fireEvent.click(row.getByRole('button', { name: 'Why it is unavailable' }));
  expect(await screen.findByText("id_rsa can't be mounted")).toBeVisible();
  expect(screen.getByText(/run chmod 600/)).toBeVisible();

  fireEvent.click(row.getByRole('combobox', { name: 'SSH key' }));
  fireEvent.click(await screen.findByRole('option', { name: 'id_ecdsa' }));
  expect(row.getByText('SHA256:id_ecdsaFingerprint0123456789abcdefABCDEF012345')).toBeVisible();
  fireEvent.click(row.getByRole('checkbox'));
  fireEvent.click(dialog.getByRole('button', { name: 'Create' }));
  await waitFor(() =>
    expect(api.createEnvironment).toHaveBeenCalledWith(
      { connectionId: 'dokploy-local', signInPicks: [{ harness: 'ssh', readOnly: true, keyPath: '/home/owner/.ssh/id_ecdsa' }] },
      null,
    ),
  );
});

it('disables the SSH key row when ~/.ssh has no key', async () => {
  vi.mocked(api.fetchSignInOptions).mockResolvedValue(sshMissingSignInOptionFixture());
  await open();
  fireEvent.click(screen.getByRole('button', { name: 'New isolated environment' }));
  const dialog = within(await screen.findByRole('dialog', { name: 'New isolated environment' }));
  const row = within(dialog.getByText('SSH key for Git').closest('li')!);
  expect(row.getByRole('checkbox')).toBeDisabled();
  expect(row.getByText('No SSH key in ~/.ssh')).toBeVisible();
  act(() => setLocale('zh-CN', false));
  expect(row.getByText('~/.ssh 中没有 SSH 密钥')).toBeVisible();
});

it('shows one SSH badge for the key and known_hosts, and names each file', async () => {
  vi.mocked(api.fetchEnvironments).mockResolvedValue({
    ...environmentsFixture(),
    environments: [{
      ...isolatedEnvironment,
      id: 'env-ssh',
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
