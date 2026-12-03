import { expect, test, type Page } from '@playwright/test';
import { mkdir } from 'node:fs/promises';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import {
  dokployStatusFixture,
  environmentsFixture,
  isolatedEnvironment,
  requestFixture,
  signInOptionsFixture,
} from '../src/test/environmentFixtures';
import type { DokployStatusDto, EnvironmentDto, EnvironmentRequestDto } from '../src/lib/environmentApi';
import { progressStorageKey } from '../src/components/onboarding/tourStorage';

const screenshots = fileURLToPath(new URL('../../../.scratch/shots/', import.meta.url));
const workspace = { id: 'workspace-one', hostId: 'test-device', label: 'Environment UI', absPath: '/projects/pockymoe', isFavorite: false, createdAt: '2026-11-07', lastOpenedAt: null };
const makeThread = () => ({ id: 'thread-one', workspaceId: workspace.id, provider: 'codex', agentId: 'codex', providerSessionId: 'existing-native-session', parentThreadId: null as string | null, source: 'created', title: 'Dokploy environment flow', model: 'gpt-6.1-sol', reasoningEffort: 'max', collaborationMode: 'default', approvalMode: 'yolo', status: 'idle', summaryText: null, lastError: null, activeTurnId: null, isLoaded: true, isPinned: false, createdAt: '2026-11-07', updatedAt: '2026-11-07', lastTurnStartedAt: null, lastTurnCompletedAt: null });

async function mockApi(
  page: Page,
  {
    acp = false,
    missingCreatedModels = false,
    proposals = [] as EnvironmentRequestDto[],
    dokployStatus: statusOverrides = {} as Partial<DokployStatusDto>,
  } = {},
) {
  const snapshot = environmentsFixture();
  let dokployStatus = dokployStatusFixture(statusOverrides);
  const signInOptions = signInOptionsFixture();
  let binding: EnvironmentDto | null = null;
  const writes: { path: string; body: Record<string, unknown> | null }[] = [];
  const requests: { path: string; method: string }[] = [];
  const thread = makeThread();
  let createdThread: ReturnType<typeof makeThread> | null = null;
  let failTest = false;
  let failStart = false;
  await page.routeWebSocket('**/ws*', socket => socket.onMessage(() => {}));
  await page.route('**/healthz', route => route.fulfill({ json: { status: 'ok', timestamp: '2026-11-07', activeTurnCount: 0 } }));
  await page.route('**/api/**', async route => {
    const request = route.request(), url = new URL(request.url()), p = url.pathname;
    requests.push({ path: p, method: request.method() });
    const body = request.postData() ? request.postDataJSON() as Record<string, unknown> : null;
    if (request.method() !== 'GET') writes.push({ path: p, body });
    let result: unknown = {};
    if (p === '/api/threads/start') {
      createdThread = { ...thread, id: 'created-thread', title: String(body?.title || 'New isolated thread'),
        provider: String(body?.provider ?? thread.provider), agentId: String(body?.agentId ?? thread.agentId),
        model: String(body?.model ?? thread.model), providerSessionId: '', isLoaded: false };
      if (body?.environmentConnectionId) {
        binding = { ...isolatedEnvironment, id: 'new-thread-env', threadId: createdThread.id, connectionId: String(body.environmentConnectionId), state: 'stopped' };
        snapshot.environments.push(binding);
      }
      result = createdThread;
    } else if (p === '/api/environment-requests') result = proposals;
    else if (p.startsWith('/api/environment-requests/')) {
      const proposal = proposals.find(value => value.id === p.split('/')[3])!;
      if (body?.digest !== proposal.digest || Object.keys(body).length !== 1) { await route.fulfill({ status: 409, json: { code: 'digest_mismatch' } }); return; }
      proposal.state = p.endsWith('/approve') ? 'waitingIdle' : 'rejected'; result = proposal;
    } else if (p === '/api/environments/dokploy/status' && request.method() === 'GET') {
      result = dokployStatus;
    } else if (p === '/api/environments/dokploy/connect' && request.method() === 'POST') {
      const next = { ...environmentsFixture().connections[0]!, baseUrl: String(body?.baseUrl ?? 'http://127.0.0.1:3000'), configured: true };
      snapshot.connections = [next];
      dokployStatus = { ...dokployStatus, connected: true, connectedConnectionId: next.id };
      result = next;
    } else if (p === '/api/environments/dokploy/install' && request.method() === 'POST') {
      const job = { state: 'succeeded' as const, action: 'install' as const, command: dokployStatus.installCommand, logs: 'Dokploy installed (mocked)', startedAt: '2026-11-30T00:00:00Z', finishedAt: '2026-11-30T00:00:05Z' };
      dokployStatus = { ...dokployStatus, state: 'running', version: 'v0.30.6', canInstall: false, job };
      result = job;
    } else if (p === '/api/environments/dokploy/update' && request.method() === 'POST') {
      const job = { state: 'succeeded' as const, action: 'update' as const, command: dokployStatus.updateCommand ?? 'docker service update --force --image dokploy/dokploy:v0.30.6 dokploy', logs: 'service converged (mocked)', startedAt: '2026-11-30T00:00:00Z', finishedAt: '2026-11-30T00:00:05Z' };
      dokployStatus = { ...dokployStatus, version: dokployStatus.recommendedVersion, updateAvailable: false, state: 'running', job };
      result = job;
    } else if (p === '/api/environments/dokploy/pull-image' && request.method() === 'POST') {
      const job = { state: 'succeeded' as const, action: 'pullImage' as const, command: dokployStatus.pullImageCommand, logs: 'Image is up to date (mocked)', startedAt: '2026-11-30T00:00:00Z', finishedAt: '2026-11-30T00:00:03Z' };
      dokployStatus = { ...dokployStatus, defaultImagePulled: true, job };
      result = job;
    } else if (p === '/api/environments/sign-in-options' && request.method() === 'GET') {
      result = signInOptions;
    } else if (p === '/api/environments/validate-path' && request.method() === 'POST') {
      const raw = String(body?.path ?? '').trim();
      const allowed = snapshot.connections[0]?.allowedRoots ?? [];
      if (raw === '/srv/missing') result = { status: 'notFound', canonicalPath: null, canAllowRoot: false, detail: null };
      else if (raw === '/root/.ssh') result = { status: 'forbidden', canonicalPath: raw, canAllowRoot: false, detail: 'forbidden' };
      else if (allowed.some(root => raw === root || raw.startsWith(`${root}/`))) result = { status: 'exists', canonicalPath: raw, canAllowRoot: false, detail: null };
      else if (raw.startsWith('/')) result = { status: 'outsideAllowedRoots', canonicalPath: raw, canAllowRoot: true, detail: null };
      else result = { status: 'invalid', canonicalPath: null, canAllowRoot: false, detail: null };
    } else if (p.endsWith('/allow-root') && request.method() === 'POST') {
      const pathToAdd = String(body?.path ?? '');
      const conn = snapshot.connections[0]!;
      if (!conn.allowedRoots.includes(pathToAdd)) conn.allowedRoots.push(pathToAdd);
      result = conn;
    } else if (p === '/api/environments' && request.method() === 'GET') result = snapshot;
    else if (p === '/api/environments' && request.method() === 'POST') {
      const env: EnvironmentDto = {
        ...isolatedEnvironment,
        id: `created-env-${snapshot.environments.length + 1}`,
        name: String(body?.name || 'pockymoe-env'),
        threadId: String(body?.threadId ?? ''),
        state: 'stopped',
        extraMounts: (body?.extraMounts as EnvironmentDto['extraMounts']) ?? [],
        signInMounts: ((body?.signInPicks as { harness: string; readOnly?: boolean }[]) ?? []).map(pick => ({
          harness: pick.harness,
          source: `/home/owner/.${pick.harness}`,
          target: `/credentials/${pick.harness}`,
          readOnly: pick.readOnly ?? true,
        })),
      };
      snapshot.environments.push(env); result = env;
    } else if (p.endsWith('/environment')) {
      if (request.method() === 'PUT') {
        binding = snapshot.environments.find(env => env.id === body?.environmentId) ?? null;
        if (body?.resetSession) thread.providerSessionId = '';
      }
      result = { environment: binding, supportedHarnesses: ['codex'], limitations: [] };
    } else if (p === '/api/environments/budget') { snapshot.budget = body as unknown as typeof snapshot.budget; result = snapshot.budget; }
    else if (p.endsWith('/test')) result = { ok: !failTest, detail: failTest ? 'Mock connection refused' : 'Connected' };
    else if (p.includes('/environments/connections/')) {
      const { apiKey, ...fields } = body!;
      const next = { ...snapshot.connections[0]!, ...fields, configured: true };
      snapshot.connections = [next]; result = next;
    } else if (p.startsWith('/api/environments/')) {
      const id = p.split('/')[3], action = p.split('/').at(-1);
      if (action === 'start' && failStart) { failStart = false; await route.fulfill({ status: 502, json: { code: 'environment_start_failed', message: 'Mock environment startup unavailable' } }); return; }
      const env = snapshot.environments.find(env => env.id === id)!;
      env.state = action === 'destroy' ? 'destroyed' : action === 'stop' ? 'stopped' : 'running';
      if (env.state === 'running') env.observedLimits = env.limits;
      result = env;
    } else if (p === '/api/auth/session') result = { authenticated: true, authRequired: false, username: null, expiresAt: null, mode: 'local' };
    else if (p === '/api/config/runtime') result = { appName: 'Pockymoe', appVersion: 'test', mode: 'local', host: 'localhost', port: 1, workspaceRoot: '/projects', environment: 'test', hostMode: 'standalone', capabilities: { terminal: false, tmux: false, managedSignals: false, windowsTaskScheduler: false } };
    else if (p === '/api/config/workspace-settings') result = { devHome: '/projects' };
    else if (p === '/api/workspaces') result = [workspace];
    else if (p === '/api/workspaces/workspace-one') result = workspace;
    else if (p.endsWith('/files/tree')) result = { path: '', name: 'pockymoe', kind: 'directory', children: [] };
    else if (p === '/api/storage') result = { deviceName: 'Mock device', scan: null, threads: [] };
    else if (p === '/api/threads' || p.endsWith('/threads') || p.endsWith('/group')) result = [thread];
    else if (p === '/api/threads/thread-one') result = { thread, workspace, workspacePathStatus: 'present', turns: [], pendingRequests: [], pendingSteers: [], totalTurnCount: 0 };
    else if (p === '/api/threads/created-thread') result = { thread: createdThread, workspace, workspacePathStatus: 'present', turns: [], pendingRequests: [], pendingSteers: [], totalTurnCount: 0 };
    else if (p.endsWith('/capabilities')) result = { availability: 'available', effectiveCapabilities: null, toolboxItems: [] };
    else if (p === '/api/agent-runtimes') result = ['codex', 'opencode', ...(acp ? ['acp'] : [])].map(provider => ({ provider, displayName: provider === 'codex' ? 'Codex' : provider === 'acp' ? 'ACP' : 'OpenCode', enabled: true, capabilities: { sessions: { resume: true }, turns: { start: true } }, installation: { installed: true }, status: {} }));
    else if (p === '/api/threads/created-thread/models' && missingCreatedModels) {
      await route.fulfill({ status: 404, json: { code: 'fixture_models_unavailable', message: 'Mock thread models unavailable' } }); return;
    }
    else if (p.endsWith('/models')) result = [{ id: 'model-a', model: 'model-a', displayName: 'Model A', isDefault: true, supportedReasoningEfforts: [], defaultReasoningEffort: null }];
    else if (p === '/api/agent-runtimes/acp/agents' && acp) result = [{ id: 'codex', model: 'codex', displayName: 'OpenAI Codex', isDefault: true, selectionKind: 'agent', acpAgent: { availability: 'ready', statusMessage: 'Ready', transport: 'stdio' } }];
    else if (p.endsWith('/agents') || p.endsWith('/plugins') || p.endsWith('/favorites')) result = [];
    else if (p.endsWith('/status')) result = { id: 'codex', name: 'Codex', status: { available: true, connected: true, installed: true, authenticated: true }, capabilities: { controls: {} } };
    else if (p.endsWith('/subscription-usage')) result = { usage: null };
    else if (p === '/api/thread-activity') result = { since: '2026-11-07', hours: 24, threads: [] };
    else if (p.includes('/context')) result = { enabled: false, supported: false, availability: 'unsupported', snapshot: null };
    else if (p.includes('/subagents')) result = { agents: [] };
    else if (p.includes('/watches')) result = [];
    else { await route.fulfill({ status: 404, json: { code: 'not_found', message: 'Mock endpoint unavailable' } }); return; }
    await route.fulfill({ json: result });
  });
  return {
    snapshot,
    writes,
    requests,
    thread,
    setDokployStatus: (next: Partial<DokployStatusDto>) => { dokployStatus = { ...dokployStatus, ...next }; },
    bindEnvironment: (environment: EnvironmentDto) => { binding = environment; },
    failConnectionTest: () => { failTest = true; },
    failNextStart: () => { failStart = true; },
  };
}
async function openSettings(page: Page, locale: 'en' | 'zh-CN' = 'en') {
  await page.goto('/workspaces');
  await page.getByRole('button', { name: locale === 'zh-CN' ? '打开导航' : 'Open Navigation', exact: true }).click();
  await page.getByRole('button', { name: locale === 'zh-CN' ? '设置' : 'Settings', exact: true }).click();
  const settings = page.getByTestId('settingsDialog');
  await settings.getByRole('tab', { name: locale === 'zh-CN' ? '隔离环境' : 'Isolated environments', exact: true }).click();
  await expect(settings.getByTestId('dokploy-status-card')).toBeVisible();
  return settings;
}
async function openThreadEnvironment(page: Page, locale: 'en' | 'zh-CN' = 'en', mobile = false) {
  await page.goto('/threads/thread-one');
  if (mobile) {
    await page.getByRole('button', { name: locale === 'zh-CN' ? '线程工具' : 'Thread tools', exact: true }).click();
  }
  // One rail entry opens the dock; the environments view is chosen in its switch.
  await page.getByRole('button', { name: locale === 'zh-CN' ? /^线程侧栏/ : /^Thread panel/ }).first().click();
  await page.getByTestId('inspector-switch').getByRole('button', { name: locale === 'zh-CN' ? /隔离环境/ : /Isolated environments|Environments/ }).click();
  return page.getByTestId('thread-environment');
}
async function openNewThread(page: Page) {
  await page.goto('/threads/thread-one');
  await page.getByRole('button', { name: 'New thread', exact: true }).last().click();
  const dialog = page.getByTestId('create-thread-dialog');
  await expect(dialog).toHaveCount(1);
  await expect(dialog).toBeVisible();
  await expect(dialog.getByRole('combobox', { name: 'Execution environment' })).toBeEnabled();
  return dialog;
}
test.beforeEach(async ({ page, baseURL }) => {
  await page.addInitScript(() => { localStorage.setItem('remote-codex-locale', 'en'); localStorage.setItem('pockymoe.phoneDock', 'off'); });
  await page.addInitScript(key => localStorage.setItem(key, JSON.stringify({ welcomeDismissed: true, completed: [], resume: {} })), progressStorageKey('local:owner', new URL(baseURL!).origin));
});

test('simplified Dokploy setup, mocked update, three-field create with path check, allow-root and sign-in picks', async ({ page }) => {
  const mock = await mockApi(page, {
    dokployStatus: {
      connected: false,
      connectedConnectionId: null,
      version: 'v0.30.2',
      recommendedVersion: 'v0.30.6',
      updateAvailable: true,
      canUpdate: true,
    },
  });
  mock.snapshot.connections = [];
  mock.snapshot.environments = [];
  const settings = await openSettings(page);
  const statusCard = settings.getByTestId('dokploy-status-card');
  await expect(statusCard.getByText('Running', { exact: true })).toBeVisible();
  await expect(statusCard.getByText('Version v0.30.2')).toBeVisible();
  await statusCard.getByRole('button', { name: 'Connect', exact: true }).click();
  const connectDialog = page.getByRole('dialog', { name: 'Connect local Dokploy', exact: true });
  await connectDialog.getByLabel('Dokploy API key', { exact: false }).fill('synthetic-e2e-key');
  await connectDialog.getByRole('button', { name: 'Connect', exact: true }).click();
  await expect(connectDialog).toBeHidden();
  await expect(statusCard.getByText('Connected', { exact: true })).toBeVisible();

  // Mocked Dokploy update job warns about restarts.
  await statusCard.getByRole('button', { name: /Update to v0.30.6/ }).click();
  const updateConfirm = page.getByRole('dialog', { name: 'Update local Dokploy to v0.30.6?' });
  await expect(updateConfirm).toContainText('may restart during the update');
  await updateConfirm.getByRole('button', { name: 'Update Dokploy', exact: true }).click();
  await expect(statusCard.getByTestId('dokploy-job')).toBeVisible();

  // Create environment with all fields blank works immediately.
  await settings.getByRole('button', { name: 'New isolated environment', exact: true }).click();
  const createDialog = page.getByRole('dialog', { name: 'New isolated environment', exact: true });
  await createDialog.getByRole('button', { name: 'Create', exact: true }).click();
  await expect(createDialog).toBeHidden();
  await expect(settings.getByRole('article', { name: 'pockymoe-env' })).toBeVisible();

  // Create environment with extra directory outside allowedRoots -> one-click allow + sign-in pick.
  await settings.getByRole('button', { name: 'New isolated environment', exact: true }).click();
  await createDialog.getByLabel('Name (optional)', { exact: true }).fill('Data lab');
  await createDialog.getByRole('button', { name: 'Add directory', exact: true }).click();
  await createDialog.getByPlaceholder('/path/to/directory').fill('/srv/datasets');
  await expect(createDialog.getByText('Outside allowed mount roots.')).toBeVisible();
  await createDialog.getByRole('button', { name: 'Allow this directory', exact: true }).click();
  const allowConfirm = page.getByRole('dialog', { name: 'Allow mounting this directory?' });
  await allowConfirm.getByRole('button', { name: 'Allow directory', exact: true }).click();
  await expect(createDialog.getByText('Directory exists and is allowed.')).toBeVisible();
  const codexItem = createDialog.locator('li[data-harness="codex"]');
  await codexItem.getByRole('checkbox').check();
  await expect(createDialog.locator('li[data-harness="antigravity"]').getByRole('checkbox')).toBeDisabled();
  await createDialog.getByRole('button', { name: 'Create', exact: true }).click();
  await expect(createDialog).toBeHidden();
  const dataLab = settings.getByRole('article', { name: 'Data lab' });
  await expect(dataLab).toBeVisible();
  await expect(dataLab.getByText('Codex sign-in mounted')).toBeVisible();
});

test('saved connection, write-only replacement, budget and lifecycle follow the actual UI', async ({ page }) => {
  const mock = await mockApi(page);
  const settings = await openSettings(page);
  await settings.getByTestId('env-advanced-settings').getByRole('button', { name: /Advanced settings/ }).click();
  const connection = settings.getByRole('article', { name: 'Local Dokploy' });
  await connection.getByRole('button', { name: 'Edit', exact: true }).click();
  const editor = page.getByRole('dialog', { name: 'Edit connection', exact: true });
  await expect(editor.getByLabel('API key', { exact: false })).toHaveValue('');
  await expect(editor.getByLabel('Allowed outbound domains', { exact: false })).toHaveCount(0);
  await editor.getByLabel('Name', { exact: true }).fill('Changed connection');
  await editor.getByRole('button', { name: 'Cancel', exact: true }).click();
  const discard = page.getByRole('dialog', { name: 'Discard unsaved changes?' });
  await expect(discard.getByRole('button', { name: 'Cancel', exact: true })).toBeFocused();
  await discard.getByRole('button', { name: 'Cancel', exact: true }).click();
  await expect(editor.getByLabel('Name', { exact: true })).toHaveValue('Changed connection');
  await editor.getByRole('button', { name: 'Save', exact: true }).click();
  await expect(editor).toBeHidden();
  expect(mock.writes.find(write => write.path.includes('/connections/'))!.body).not.toHaveProperty('apiKey');
  const changed = settings.getByRole('article', { name: 'Changed connection' });
  await changed.getByRole('button', { name: 'Edit', exact: true }).click();
  await editor.getByLabel('API key', { exact: false }).fill('synthetic-browser-key');
  await editor.getByRole('button', { name: 'Save', exact: true }).click();
  await expect(editor).toBeHidden();
  expect(await page.evaluate(() => JSON.stringify(localStorage))).not.toContain('synthetic-browser-key');
  expect(await page.locator('body').innerText()).not.toContain('synthetic-browser-key');
  await changed.getByRole('button', { name: 'Test connection' }).click();
  await expect(changed.getByText('Connection successful')).toBeVisible();
  mock.failConnectionTest();
  await changed.getByRole('button', { name: 'Test connection' }).click();
  await changed.getByRole('button', { name: 'Why it failed' }).click();
  await expect(page.locator('.error-mark-bubble')).toContainText('Connection test failed');
  await page.keyboard.press('Escape');
  await settings.getByRole('button', { name: 'Edit budget' }).click();
  const budget = page.getByRole('dialog', { name: 'Edit budget', exact: true });
  await budget.getByLabel('Reserved CPU (cores)').fill('99');
  await expect(budget.getByRole('button', { name: 'Save' })).toBeDisabled();
  await budget.getByLabel('Reserved CPU (cores)').fill('2');
  await budget.getByRole('button', { name: 'Save' }).click();
  await expect(budget).toBeHidden();
  expect(mock.snapshot.budget.reservedCpu).toBe(2);
  const env = settings.getByRole('article', { name: 'Feature worktree' });
  await env.getByRole('button', { name: 'Start', exact: true }).click();
  await expect(env.getByText('Running', { exact: true })).toBeVisible();
  await env.getByRole('button', { name: 'Stop', exact: true }).click();
  await expect(env.getByText('Stopped', { exact: true })).toBeVisible();
  await env.getByRole('button', { name: 'Rebuild', exact: true }).click();
  const rebuild = page.getByRole('dialog', { name: 'Rebuild this environment?' });
  await expect(rebuild).toContainText('keeping project files and environment state');
  await rebuild.getByRole('button', { name: 'Rebuild', exact: true }).click();
  await expect(env.getByText('Running', { exact: true })).toBeVisible();
  await env.getByRole('button', { name: 'Destroy', exact: true }).click();
  const confirm = page.getByRole('dialog', { name: 'Destroy this environment?' });
  await expect(confirm).toContainText('Keep project files, the original working copy and environment state');
  await expect(confirm.getByRole('button', { name: 'Cancel', exact: true })).toBeFocused();
  expect(mock.writes.filter(write => write.path.endsWith('/destroy'))).toHaveLength(0);
  await confirm.getByRole('button', { name: 'Destroy', exact: true }).click();
  await expect(env.getByText('Destroyed', { exact: true })).toBeVisible();
});

test('thread entry creates and binds only after explicit native-session release', async ({ page }) => {
  const mock = await mockApi(page);
  // A thread owns at most one environment; start from a thread that has none.
  mock.snapshot.environments = [];
  const window = await openThreadEnvironment(page);
  await window.getByRole('button', { name: /New isolated environment/ }).click();
  const createDialog = page.getByRole('dialog', { name: 'New isolated environment', exact: true });
  await createDialog.getByLabel('Name (optional)', { exact: true }).fill('Thread sandbox');
  await createDialog.getByRole('button', { name: 'Create and switch', exact: true }).click();
  const confirm = page.getByRole('dialog', { name: 'Switch where this thread runs?' });
  expect(mock.writes.filter(write => write.path === '/api/environments')).toHaveLength(0);
  await confirm.getByRole('button', { name: 'Cancel', exact: true }).click();
  await expect(createDialog.getByLabel('Name (optional)', { exact: true })).toHaveValue('Thread sandbox');
  await createDialog.getByRole('button', { name: 'Create and switch', exact: true }).click();
  await confirm.getByRole('button', { name: 'Switch', exact: true }).click();
  await expect(window.getByText('Switched')).toBeVisible();
  expect(mock.writes.find(write => write.path.endsWith('/environment'))!.body).toEqual({ environmentId: 'created-env-1', resetSession: true });
  await expect(window.getByRole('listitem').filter({ hasText: 'Thread sandbox' }).first()).toBeVisible();
});

test('child thread keeps inherited isolation and explains the disabled controls', async ({ page }) => {
  const mock = await mockApi(page);
  mock.thread.parentThreadId = 'parent-thread';
  mock.bindEnvironment({ ...isolatedEnvironment, id: 'inherited-env', threadId: 'parent-thread', name: 'Inherited environment' });
  const window = await openThreadEnvironment(page);
  await expect(window.locator('li[aria-current="true"]')).toContainText('Inherited environment');
  await expect(window.getByRole('button', { name: 'Run on this device' })).toBeDisabled();
  await expect(window.getByRole('button', { name: /New isolated environment/ })).toHaveCount(0);
  await expect(window.getByRole('button', { name: 'Start', exact: true })).toBeDisabled();
  await expect(window.getByTestId('environment-blocked')).toContainText('Inherited from the parent thread');
  expect(mock.writes.filter(write => write.path.includes('environment'))).toHaveLength(0);
});

test('New Chat buttons open one accessible dialog and restore focus to each trigger', async ({ page }) => {
  await mockApi(page);
  await page.goto('/threads/thread-one');
  const triggers = page.getByRole('button', { name: 'New thread', exact: true });
  await expect(triggers).toHaveCount(2);
  for (const index of [0, 1]) {
    const trigger = triggers.nth(index);
    await trigger.click();
    const dialog = page.getByTestId('create-thread-dialog');
    await expect(dialog).toHaveCount(1);
    await expect(dialog).toBeVisible();
    await expect(dialog).toHaveAccessibleName('New thread');
    if (index === 0) await page.keyboard.press('Escape');
    else await dialog.getByRole('button', { name: 'Cancel', exact: true }).click();
    await expect(dialog).toBeHidden();
    await expect(trigger).toBeFocused();
  }
});

test('new thread isolation is submitted before startup and a failed startup never creates twice', async ({ page }) => {
  const mock = await mockApi(page); mock.failNextStart();
  const dialog = await openNewThread(page);
  await dialog.getByRole('combobox', { name: 'Execution environment' }).click();
  const probesBefore = mock.requests.filter(request => /\/agent-runtimes\/.+\/(models|agents|harness|status|install|restart)$/.test(request.path)).length;
  await page.getByRole('option', { name: 'Local Dokploy', exact: true }).click();
  await dialog.getByRole('textbox', { name: 'Model', exact: true }).fill('environment-model');
  await expect(dialog.getByText('Installed', { exact: true })).toHaveCount(0);
  await expect(dialog.getByText('ACP is not enabled on this supervisor.', { exact: false })).toHaveCount(0);
  await expect(dialog.getByText('Not yet verified in this environment.', { exact: false })).toBeVisible();
  // Changing a Harness after choosing isolation must not probe the Host.
  await dialog.locator('[id$="-thread-backend"]').click();
  await page.getByRole('option', { name: 'OpenCode', exact: true }).click();
  await expect(dialog.getByRole('button', { name: 'New thread', exact: true })).toBeDisabled();
  await dialog.locator('[id$="-thread-backend"]').click();
  await page.getByRole('option', { name: 'Codex', exact: true }).click();
  await expect(dialog.getByRole('textbox', { name: 'Model', exact: true })).toHaveValue('environment-model');
  await dialog.getByLabel('Title', { exact: true }).fill('Created in isolation');
  await dialog.getByRole('button', { name: 'New thread', exact: true }).click();
  await expect(dialog.getByRole('button', { name: 'Retry environment startup' })).toBeEnabled();
  await expect(dialog.getByRole('combobox', { name: 'Execution environment' })).toBeDisabled();
  await expect(dialog.getByLabel('Title', { exact: true })).toBeDisabled();
  await dialog.getByRole('button', { name: 'Why it failed' }).click();
  await expect(page.locator('.error-mark-bubble')).toContainText('The thread was created, but its environment did not start');
  expect(mock.writes.filter(write => write.path === '/api/threads/start')).toHaveLength(1);
  expect(mock.writes.find(write => write.path === '/api/threads/start')!.body).toMatchObject({ title: 'Created in isolation', model: 'environment-model', environmentConnectionId: 'dokploy-local' });
  expect(mock.requests.filter(request => /\/agent-runtimes\/.+\/(models|agents|harness|status|install|restart)$/.test(request.path))).toHaveLength(probesBefore);
  const sequence = mock.requests.filter(request => request.path === '/api/threads/start' || request.path === '/api/threads/created-thread/environment' || request.path === '/api/environments/new-thread-env/start');
  expect(sequence.map(request => `${request.method} ${request.path}`)).toEqual(['POST /api/threads/start', 'GET /api/threads/created-thread/environment', 'POST /api/environments/new-thread-env/start']);
  await page.keyboard.press('Escape');
  await dialog.getByRole('button', { name: 'Retry environment startup' }).click();
  await expect(dialog).toBeHidden();
  await expect(page).toHaveURL(/\/threads\/created-thread$/);
  await expect(page.getByTestId('primary-pane')).toBeVisible();
  expect(mock.writes.filter(write => write.path === '/api/threads/start')).toHaveLength(1);
  expect(mock.writes.filter(write => write.path === '/api/environments/new-thread-env/start')).toHaveLength(2);
});

test('isolated ACP navigation from New Chat does not probe Host agents or models', async ({ page }) => {
  const mock = await mockApi(page, { acp: true, missingCreatedModels: true });
  const dialog = await openNewThread(page);
  await dialog.locator('[id$="-thread-backend"]').click();
  await page.getByRole('option', { name: 'ACP', exact: true }).click();
  await expect(dialog.getByRole('radio', { name: /OpenAI Codex/ })).toBeChecked();
  await expect(dialog.getByRole('combobox', { name: 'Model', exact: true })).toContainText('Model A');
  await dialog.getByRole('combobox', { name: 'Execution environment' }).click();
  const hostProbes = () => mock.requests.filter(request => /\/agent-runtimes\/.+\/(agents|models|harness|status|install|restart)$/.test(request.path));
  const probesBeforeSelection = hostProbes().length;
  await page.getByRole('option', { name: 'Local Dokploy', exact: true }).click();
  await dialog.getByRole('textbox', { name: 'Model', exact: true }).fill('isolated-acp-model');
  const threadModelResponse = page.waitForResponse(response => new URL(response.url()).pathname === '/api/threads/created-thread/models' && response.status() === 404);
  await dialog.getByRole('button', { name: 'New thread', exact: true }).click();
  await expect(dialog).toBeHidden();
  await expect(page).toHaveURL(/\/threads\/created-thread$/);
  await threadModelResponse;
  await expect(page.getByTestId('primary-pane')).toBeVisible();
  // Read the live binding in the navigated thread, after its context requests.
  await page.getByRole('button', { name: /^Thread panel/ }).first().click();
  await page.getByTestId('inspector-switch').getByRole('button', { name: /Isolated environments|Environments/ }).click();
  const environment = page.getByTestId('thread-environment');
  await expect(environment.locator('.env-now-card[data-state="running"]')).toBeVisible();
  await expect(environment.locator('li[aria-current="true"]')).toContainText('Feature worktree');
  expect(mock.writes.filter(write => write.path === '/api/threads/start')).toHaveLength(1);
  expect(mock.writes.find(write => write.path === '/api/threads/start')!.body).toMatchObject({ provider: 'acp', agentId: 'codex', model: 'isolated-acp-model', environmentConnectionId: 'dokploy-local' });
  expect(mock.requests.filter(request => request.path === '/api/threads/created-thread/environment').length).toBeGreaterThanOrEqual(3);
  expect(hostProbes()).toHaveLength(probesBeforeSelection);
});

test('unsupported environment download surfaces the server reason in the actual thread UI', async ({ page }) => {
  const mock = await mockApi(page);
  mock.bindEnvironment({ ...isolatedEnvironment, threadId: mock.thread.id });
  await page.route('**/api/workspaces/workspace-one/files/tree*', route => route.fulfill({ json: { path: '', name: 'pockymoe', kind: 'directory', children: [{ path: 'docs', name: 'docs', kind: 'directory', hasChildren: false, children: [] }] } }));
  await page.route('**/api/workspaces/workspace-one/files/download*', route => route.fulfill({ status: 501, json: { code: 'environment_unsupported', message: 'Archive downloads are unsupported in this isolated environment.' } }));
  await page.goto('/threads/thread-one');
  await page.getByRole('navigation', { name: 'Workspace tools', exact: true }).getByRole('button', { name: 'Toggle Explorer', exact: true }).click();
  const row = page.getByRole('treeitem').filter({ hasText: 'docs' });
  await row.click({ button: 'right' });
  await page.getByRole('menuitem', { name: /Download/ }).click();
  const failure = page.getByRole('button', { name: 'Why it failed' });
  await expect(failure).toBeVisible(); await failure.click();
  await expect(page.locator('.error-mark-bubble')).toContainText('Archive downloads are unsupported in this isolated environment.');
});

for (const theme of ['classic', 'plum-pocket', 'terminal']) for (const mode of ['light', 'dark']) {
  test(`new thread theme ${theme} ${mode}`, async ({ page }, testInfo) => {
    await page.addInitScript(({ theme, mode }) => { localStorage.setItem('pockymoe-theme-preset', theme); localStorage.setItem('remote-codex-theme-mode', mode); }, { theme, mode });
    await mockApi(page);
    const dialog = await openNewThread(page);
    await dialog.getByRole('combobox', { name: 'Execution environment' }).click();
    await page.getByRole('option', { name: 'Local Dokploy', exact: true }).click();
    await expect(page.locator('html')).toHaveAttribute('data-theme-preset', theme);
    await expect(page.locator('html')).toHaveAttribute('data-theme-effective', mode);
    const directory = path.join(screenshots, 'new-chat-dialog', testInfo.project.name);
    await mkdir(directory, { recursive: true });
    const environment = dialog.getByRole('combobox', { name: 'Execution environment' });
    await environment.scrollIntoViewIfNeeded();
    await page.screenshot({ path: path.join(directory, `${theme}-${mode}-selection.png`), animations: 'disabled', fullPage: true });
    const box = (await environment.boundingBox())!;
    expect(box.x).toBeGreaterThanOrEqual(0); expect(box.x + box.width).toBeLessThanOrEqual(page.viewportSize()!.width);
    await expect(dialog.getByRole('button', { name: 'New thread', exact: true })).toBeInViewport();
    const dialogBox = (await dialog.boundingBox())!;
    expect(dialogBox.y).toBeGreaterThanOrEqual(0);
    expect(dialogBox.y + dialogBox.height).toBeLessThanOrEqual(page.viewportSize()!.height + 1);
    if (testInfo.project.name === 'mobile-chromium') {
      expect(dialogBox.y + dialogBox.height).toBeCloseTo(page.viewportSize()!.height, 0);
      expect((await dialog.getByRole('button', { name: 'Close', exact: true }).boundingBox())!.height).toBeGreaterThanOrEqual(40);
    }
    await dialog.locator('[id$="-thread-backend"]').click();
    await page.getByRole('option', { name: 'OpenCode', exact: true }).click();
    await environment.click();
    await expect(page.getByRole('option', { name: 'Local Dokploy', exact: true })).toBeDisabled();
    await page.keyboard.press('Escape');
    await dialog.getByRole('button', { name: 'Why it is unavailable' }).click();
    await expect(page.locator('.error-mark-bubble')).toContainText('This Harness can’t run isolated; Codex, Claude and custom ACP can.');
    await expect(page.locator('.error-mark-bubble')).toBeVisible();
    await page.screenshot({ path: path.join(directory, `${theme}-${mode}-unsupported.png`), animations: 'disabled' });
  });
}

for (const theme of ['classic', 'plum-pocket', 'terminal']) for (const mode of ['light', 'dark']) {
  test(`theme inspection ${theme} ${mode}`, async ({ page }, testInfo) => {
    await page.addInitScript(({ theme, mode }) => {
      localStorage.setItem('pockymoe-theme-preset', theme);
      localStorage.setItem('remote-codex-theme-mode', mode);
      localStorage.setItem('remote-codex.locale', 'zh-CN');
      localStorage.setItem('remote-codex-locale', 'zh-CN');
    }, { theme, mode });
    const mock = await mockApi(page, {
      dokployStatus: {
        version: 'v0.30.2',
        recommendedVersion: 'v0.30.6',
        updateAvailable: true,
        canUpdate: true,
        defaultImagePulled: false,
      },
    });
    mock.snapshot.environments = [
      {
        ...isolatedEnvironment,
        id: 'env-agent',
        name: 'codex-sandbox-a1b2',
        state: 'running',
        createdBy: 'agent',
        observedLimits: isolatedEnvironment.limits,
        extraMounts: [{ source: '/projects/shared-data', readOnly: true }],
        signInMounts: [{ harness: 'codex', source: '/home/owner/.codex/auth.json', target: '/pockymoe/state/codex/auth.json', readOnly: true }],
      },
      {
        ...isolatedEnvironment,
        id: 'env-one',
        name: 'Feature worktree',
        state: 'stopped',
      },
    ];
    const isMobile = testInfo.project.name.startsWith('mobile');
    await page.setViewportSize(isMobile ? { width: 390, height: 844 } : { width: 1440, height: 860 });
    const settings = await openSettings(page, 'zh-CN');
    await expect(page.locator('html')).toHaveAttribute('data-theme-preset', theme);
    await expect(page.locator('html')).toHaveAttribute('data-theme-effective', mode);
    const directory = path.join(screenshots, isMobile ? 'phone-390x844' : 'desktop-1440x860');
    await mkdir(directory, { recursive: true });
    await settings.getByTestId('env-advanced-settings').getByRole('button', { name: /高级设置/ }).click();
    await page.screenshot({ path: path.join(directory, `${theme}-${mode}-settings.png`), animations: 'disabled' });
    const settingsOverflow = await settings.evaluate(node => node.scrollWidth > node.clientWidth + 1);
    expect(settingsOverflow).toBe(false);

    // Capture the three-field Create Environment dialog with an outside path + harness picks (including Antigravity keyring note).
    await settings.getByRole('button', { name: '新建隔离环境', exact: true }).click();
    const createDialog = page.getByRole('dialog', { name: '新建隔离环境', exact: true });
    await createDialog.getByRole('button', { name: '添加目录', exact: true }).click();
    await createDialog.getByPlaceholder('/绝对路径/目录').fill('/srv/datasets');
    await expect(createDialog.getByText('不在允许挂载的根目录内。')).toBeVisible();
    await createDialog.locator('li[data-harness="codex"]').getByRole('checkbox').check();
    const box = (await createDialog.boundingBox())!;
    expect(box.x).toBeGreaterThanOrEqual(0);
    expect(box.x + box.width).toBeLessThanOrEqual(page.viewportSize()!.width + 1);
    await page.screenshot({ path: path.join(directory, `${theme}-${mode}-create-dialog.png`), animations: 'disabled' });
    await page.keyboard.press('Escape');
    const discard = page.getByRole('dialog', { name: '放弃未保存的修改？' });
    if (await discard.isVisible()) {
      await discard.getByRole('button', { name: '放弃修改', exact: true }).click();
    }

    // Capture the one-step Connect dialog when Dokploy is running locally but not connected.
    if (theme === 'classic' && mode === 'light') {
      mock.setDokployStatus({ connected: false, connectedConnectionId: null });
      mock.snapshot.connections = [];
      await settings.getByTestId('dokploy-status-card').getByRole('button', { name: '刷新', exact: true }).click();
      await settings.getByTestId('dokploy-status-card').getByRole('button', { name: '一键连接', exact: true }).click();
      const connectDialog = page.getByRole('dialog', { name: '一键连接本机 Dokploy', exact: true });
      await expect(connectDialog).toBeVisible();
      await page.screenshot({ path: path.join(directory, `${theme}-${mode}-connect-dialog.png`), animations: 'disabled' });
      await page.keyboard.press('Escape');
    }

    // Capture the thread dock view with scope details expanded so the network line is visible.
    const threadWindow = await openThreadEnvironment(page, 'zh-CN', isMobile);
    await expect(threadWindow).toBeVisible();
    const scopeSummary = threadWindow.locator('details.env-scope > summary');
    if (await scopeSummary.isVisible()) {
      await scopeSummary.click();
    }
    await page.screenshot({ path: path.join(directory, `${theme}-${mode}-thread-dock.png`), animations: 'disabled' });
    const overflow = await threadWindow.evaluate(node => node.scrollWidth > node.clientWidth + 1);
    expect(overflow).toBe(false);
  });
}

for (const theme of ['classic', 'plum-pocket', 'terminal']) for (const mode of ['light', 'dark']) {
  test(`agent proposal review ${theme} ${mode}`, async ({ page }, testInfo) => {
    await page.addInitScript(({ theme, mode }) => { localStorage.setItem('pockymoe-theme-preset', theme); localStorage.setItem('remote-codex-theme-mode', mode); }, { theme, mode });
    const proposal = requestFixture();
    const mock = await mockApi(page, { proposals: [proposal] });
    const settings = await openSettings(page);
    const requestRow = settings.getByTestId('environment-requests').getByRole('button', { name: /Agent proposal/ });
    await expect(requestRow).toBeVisible();
    await requestRow.click();
    const reviewDialog = page.getByRole('dialog', { name: 'Agent proposal', exact: true });
    await expect(reviewDialog).toBeVisible();
    await expect(reviewDialog.getByText('Native file login')).toBeVisible();
    for (const value of ['/private/native-codex', '/credentials/codex', '/private/service-file', '/outside/linked-worktree']) await expect(reviewDialog.getByTitle(value).first()).toBeVisible();
    expect(mock.writes.filter(write => write.path.includes('environment-requests'))).toHaveLength(0);
    const directory = path.join(screenshots, 'agent-proposal', testInfo.project.name);
    await mkdir(directory, { recursive: true });
    await reviewDialog.locator('.env-grants').scrollIntoViewIfNeeded();
    await page.screenshot({ path: path.join(directory, `${theme}-${mode}-grants.png`), animations: 'disabled' });
    const approve = reviewDialog.getByRole('button', { name: 'Approve and migrate when idle' });
    await approve.scrollIntoViewIfNeeded();
    await expect(page.locator('html')).toHaveAttribute('data-theme-preset', theme);
    await expect(page.locator('html')).toHaveAttribute('data-theme-effective', mode);
    expect(await reviewDialog.evaluate(node => node.scrollWidth > node.clientWidth + 1)).toBe(false);
    const bounds = await approve.boundingBox(); expect(bounds!.x).toBeGreaterThanOrEqual(0); expect(bounds!.x + bounds!.width).toBeLessThanOrEqual(page.viewportSize()!.width + 1);
    await page.screenshot({ path: path.join(directory, `${theme}-${mode}-decision.png`), animations: 'disabled' });
    await approve.click();
    await expect(reviewDialog.getByText('Approved, waiting for the current turn to exit', { exact: true })).toBeVisible();
    expect(mock.writes.find(write => write.path.endsWith('/approve'))!.body).toEqual({ digest: proposal.digest });
    await expect(approve).toHaveCount(0);
  });
}
