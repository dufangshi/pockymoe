import { changeControl, selectOptions, selectOption } from '../test/formControls';
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from '@testing-library/react';
import {
  builtinFrontendPlugins,
  CONTENT_QUALITY_PLUGIN_ID,
} from '@pockymoe/thread-ui/builtin-plugins';
import { SettingsDialog, type UpstreamConnectionPickerProps } from '@pockymoe/thread-ui';
import { useState } from 'react';
import { beforeEach, expect, it, vi } from 'vitest';
import { MemoryRouter } from 'react-router-dom';
import { ApiError, request } from '../lib/api';
import { ConnectionPicker } from './ConnectionPicker';
import { UpstreamsSettings } from './UpstreamsSettings';

vi.mock('../lib/api', () => ({
  request: vi.fn(),
  relayModeActive: () => false,
  ApiError: class ApiError extends Error {
    constructor(
      readonly statusCode: number,
      readonly payload: { message: string; code?: string },
    ) {
      super(payload.message);
    }
  },
}));

type Call = { path: string; method: string; body: Record<string, unknown> };
let calls: Call[] = [];
function server(route: (call: Call) => unknown) {
  calls = [];
  vi.mocked(request).mockImplementation(async (path, init) => {
    const call = {
      path: String(path),
      method: init?.method ?? 'GET',
      body: init?.body ? JSON.parse(String(init.body)) : undefined,
    };
    // The harness inventory is page plumbing, not part of what tests assert.
    if (call.path.endsWith('/management/harnesses')) return inventory;
    calls.push(call);
    return route(call);
  });
}
const inventory = [
  { id: 'codex', name: 'Codex', base: { installed: true } },
  { id: 'claude', name: 'Claude Agent', base: { installed: true } },
];
/** Settings > Upstreams: connections first, harness usage below. */
function renderPage() {
  render(
    <MemoryRouter>
      <UpstreamsSettings />
    </MemoryRouter>,
  );
}
/** A harness row in the "Use in harnesses" section. */
async function harnessRow(name: string) {
  const section = await screen.findByRole('region', {
    name: 'Use in harnesses',
  });
  return within(section).findByRole('listitem', { name });
}
function fail(status: number, code?: string, message = 'failed') {
  return new (
    ApiError as unknown as new (
      s: number,
      p: { message: string; code?: string },
    ) => Error
  )(status, { message, ...(code ? { code } : {}) });
}
const local = (over: Record<string, unknown> = {}) => ({
  id: 'work',
  name: 'Work API',
  protocol: 'openai_responses',
  baseUrl: 'https://work.test/v1',
  model: 'model-a',
  hasApiKey: true,
  revision: 'r1',
  local: true,
  sources: [],
  ...over,
});
const catalog = (
  connections: unknown[],
  over: Record<string, unknown> = {},
) => ({
  connections,
  bindings: {},
  deviceId: 'desk',
  catalogAvailable: true,
  ...over,
});

beforeEach(() => {
  vi.mocked(request).mockReset();
});

it('saves several sources beside native sign-in without applying to the device', async () => {
  server(({ method }) => method === 'GET' ? catalog([local(), local({ id: 'lab', name: 'Lab', revision: 'r2' })], {
    threadSources: { codex: { work: 'r1' } },
    native: { codex: { available: true, active: true, kind: 'oauth' } },
  }) : { ok: true });
  renderPage();
  const row = within(await harnessRow('Codex'));
  const tiles = within(row.getByRole('group', { name: 'Thread upstreams' }));
  expect(tiles.getByText('Account sign-in')).toBeVisible();
  expect(tiles.queryByRole('button', { name: /Remove Account sign-in/ })).toBeNull();
  expect(tiles.getByRole('button', { name: 'Remove Work API from thread upstreams' })).toBeVisible();
  expect(tiles.getByRole('button', { name: 'Save upstreams' })).toBeDisabled();
  changeControl(tiles.getByRole('combobox', { name: 'Add upstream' }), { target: { value: 'lab' } });
  expect(tiles.getByText('Lab')).toBeVisible();
  expect(tiles.queryByRole('combobox')).toBeNull();
  fireEvent.click(row.getByRole('button', { name: 'Save upstreams' }));
  await waitFor(() => expect(calls.filter((call) => call.method !== 'GET')).toEqual([
    expect.objectContaining({ method: 'PUT', path: expect.stringMatching(/thread-sources\/codex$/), body: { previous: { work: 'r1' }, sources: { work: 'r1', lab: 'r2' } } }),
  ]));
});

it('removes only a thread tile and preserves the pinned revision on undo', async () => {
  server(({ method }) => method === 'GET' ? catalog([local({ revision: 'r2' }), local({ id: 'empty', name: 'Empty', model: '' })], {
    threadSources: { codex: { work: 'r1' } },
  }) : { ok: true });
  renderPage();
  const row = within(await harnessRow('Codex'));
  const remove = () => fireEvent.click(row.getByRole('button', { name: 'Remove Work API from thread upstreams' }));
  const add = () => row.getByRole('combobox', { name: 'Add upstream' });
  const save = row.getByRole('button', { name: 'Save upstreams' });
  expect(selectOption(add(), { name: 'Empty' })).toBeDisabled();
  remove();
  expect(save).toBeEnabled();
  changeControl(add(), { target: { value: 'work' } });
  expect(save).toBeDisabled();
  expect(row.getByRole('button', { name: 'Use latest revision' })).toBeVisible();
  remove();
  fireEvent.click(save);
  await waitFor(() => expect(calls.filter((call) => call.method !== 'GET')).toEqual([
    expect.objectContaining({ method: 'PUT', path: expect.stringMatching(/thread-sources\/codex$/), body: { previous: { work: 'r1' }, sources: {} } }),
  ]));
});

it('previews inherited DSH settings on reapply without writing an image override', async () => {
  const model = 'deepseek-v4.1-flash-1214';
  const dshDefaults = { [model]: { acceptsImages: true, efforts: ['low', 'high', 'max'] } };
  const provider = local({ model, dshDefaults, modelPolicies: {
    codex: { modelIds: [model], defaultModel: model, overrides: dshDefaults },
  } });
  inventory.push({ id: 'deepseek', name: 'DSH', base: { installed: true } });
  try {
    server(({ path }) => {
      if (path.endsWith('/apply')) return { ok: true };
      if (path.endsWith('/models')) return { models: [{ id: model }] };
      return catalog([provider], {
        modelPoliciesSupported: true,
        bindings: { deepseek: { connectionId: 'work', model, revision: 'r1' } },
      });
    });
    renderPage();
    const row = await harnessRow('DSH');
    fireEvent.click(within(row).getByRole('button', { name: 'Reapply Work API to DSH' }));
    const dialog = within(await screen.findByRole('dialog'));
    expect(dialog.queryByRole('checkbox', { name: 'Accepts images' })).toBeNull();
    expect(dialog.getByText('Image input · Supported')).toBeVisible();
    expect(dialog.getByText('Reasoning levels · low / high / max')).toBeVisible();
    fireEvent.click(dialog.getByRole('button', { name: 'Apply' }));
    await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
    expect(calls.find((call) => call.path.endsWith('/apply'))?.body).toEqual({
      harness: 'deepseek', model, revision: 'r1', sources: {},
    });
  } finally {
    inventory.pop();
  }
});

it('saves filtered model overrides separately and pins every source on apply', async () => {
  const models = [{ id: 'model-a' }, { id: 'model-b' }];
  const codex = {
    modelIds: models.map((model) => model.id),
    defaultModel: 'model-a',
    overrides: {},
  };
  const primary = local({
    modelPolicies: { codex },
    catalog: { models, protocols: ['openai_responses'] },
  });
  const other = local({
    id: 'lab',
    name: 'Lab',
    revision: 'r3',
    modelPolicies: { codex },
  });
  server(({ path, method, body }) => {
    if (method === 'GET')
      return catalog([primary, other], { modelPoliciesSupported: true });
    if (path.endsWith('/apply')) return { ok: true };
    return Object.assign(primary, body, { revision: 'r2' });
  });
  renderPage();
  const row = await screen.findByRole('listitem', { name: 'Work API' });
  fireEvent.click(within(row).getByRole('button', { name: 'Models' }));
  const dialog = within(await screen.findByRole('dialog'));
  fireEvent.change(dialog.getByPlaceholderText('Search name or model ID'), {
    target: { value: 'model-b' },
  });
  fireEvent.click(dialog.getByRole('button', { name: /Set 1 window/ }));
  fireEvent.click(dialog.getByRole('button', { name: 'Set default model-b' }));
  fireEvent.click(dialog.getByRole('button', { name: /^model-b/ }));
  const levels = within(
    dialog.getByRole('group', { name: 'Reasoning levels' }),
  );
  const toggle = (name: string) =>
    fireEvent.click(levels.getByRole('checkbox', { name }));
  toggle('xhigh');
  toggle('persistent');
  toggle('low');
  const effort = levels.getByRole('combobox');
  expect(selectOptions(effort).map((option) => option.dataset.value)).toEqual([
    '',
    'low',
    'xhigh',
    'persistent',
  ]);
  toggle('persistent');
  changeControl(effort, { target: { value: 'xhigh' } });
  toggle('xhigh');
  expect(effort).toHaveTextContent('Auto (low)');
  toggle('low');
  expect(levels.getByRole('button', { name: 'Auto' })).toHaveAttribute(
    'aria-pressed',
    'true',
  );
  fireEvent.click(levels.getByRole('button', { name: 'Unsupported' }));
  expect(levels.queryByRole('combobox')).toBeNull();
  toggle('high');
  toggle('minimal');
  changeControl(levels.getByRole('combobox'), { target: { value: 'high' } });
  fireEvent.click(dialog.getByRole('button', { name: 'Save connection' }));
  await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
  expect(
    calls
      .filter((call) => call.method === 'POST')
      .map((call) => call.body.modelPolicies),
  ).toEqual([
    {
      codex: {
        ...codex,
        defaultModel: 'model-b',
        overrides: {
          'model-b': {
            contextWindow: 1000000,
            efforts: ['minimal', 'high'],
            defaultEffort: 'high',
          },
        },
      },
    },
  ]);
  const harness = within(await harnessRow('Codex'));
  changeControl(harness.getByLabelText('Connection for Codex'), {
    target: { value: 'work' },
  });
  fireEvent.click(
    harness.getByRole('button', { name: 'Apply Work API to Codex' }),
  );
  const apply = within(await screen.findByRole('dialog'));
  fireEvent.click(apply.getByRole('checkbox', { name: /Lab/ }));
  fireEvent.click(apply.getByRole('button', { name: 'Apply' }));
  await waitFor(() =>
    expect(calls.find((call) => call.path.endsWith('/apply'))?.body).toEqual({
      harness: 'codex',
      model: 'model-b',
      revision: 'r2',
      sources: { lab: 'r3' },
    }),
  );
});

/** Edit, Test and Remove sit in the row's More actions menu. */
async function openEdit(name: string) {
  fireEvent.click(
    await screen.findByRole('button', { name: `More actions for ${name}` }),
  );
  fireEvent.click(screen.getByRole('menuitem', { name: `Edit ${name}` }));
}

it('saves a new connection without applying it and keeps a manual model when discovery fails', async () => {
  let saved = false;
  server(({ path, method, body }) => {
    if (path === 'api/management/connections' && method === 'GET')
      return catalog(saved ? [local({ id: 'lab', name: 'Lab' })] : []);
    if (path === 'api/management/connections/models')
      throw fail(502, undefined, 'upstream refused');
    if (path === 'api/management/connections' && method === 'POST') {
      saved = true;
      return local({ ...body, id: 'lab', revision: 'r1' });
    }
    throw Error(`unexpected ${method} ${path}`);
  });
  renderPage();
  expect(await screen.findByText(/No connections yet/)).toBeVisible();
  fireEvent.click(screen.getByRole('button', { name: 'Add connection' }));
  const dialog = await screen.findByRole('dialog', { name: 'Add connection' });
  changeControl(within(dialog).getByLabelText('Name'), {
    target: { value: 'Lab' },
  });
  changeControl(within(dialog).getByLabelText('API format'), {
    target: { value: 'openai_chat' },
  });
  changeControl(within(dialog).getByLabelText('Base URL'), {
    target: { value: 'https://lab.test/v1' },
  });
  changeControl(within(dialog).getByLabelText('API key'), {
    target: { value: 'test-key' },
  });
  fireEvent.click(within(dialog).getByRole('button', { name: 'Find models' }));
  expect(
    await within(dialog).findByText(
      "Couldn't list models (upstream refused). Type the model ID instead.",
    ),
  ).toBeVisible();
  changeControl(within(dialog).getByLabelText('Default model'), {
    target: { value: 'manual-model' },
  });
  fireEvent.click(
    within(dialog).getByRole('button', { name: 'Save connection' }),
  );
  expect(
    await screen.findByText('Lab saved. Nothing was applied.'),
  ).toBeVisible();
  expect(screen.queryByRole('dialog')).toBeNull();
  expect(
    calls.find((c) => c.method === 'POST' && c.path.endsWith('/connections')),
  ).toMatchObject({
    body: {
      name: 'Lab',
      protocol: 'openai_chat',
      baseUrl: 'https://lab.test/v1',
      apiKey: 'test-key',
      model: 'manual-model',
    },
  });
  expect(calls.find((c) => c.path.endsWith('/models'))?.body).toMatchObject({
    baseUrl: 'https://lab.test/v1',
    apiKey: 'test-key',
  });
  expect(calls.some((c) => c.path.includes('/apply'))).toBe(false);
});

it('applies a local connection only through the explicit Apply dialog and survives a busy harness', async () => {
  let applied = 0;
  server(({ path, method }) => {
    if (path === 'api/management/connections' && method === 'GET')
      return catalog(
        [
          local(),
          local({ id: 'gem', name: 'Gemini Direct', protocol: 'gemini' }),
        ],
        {
          bindings: applied
            ? { codex: { connectionId: 'work', model: 'model-b' } }
            : {},
          // The Supervisor's adapter map wins over the built-in fallback.
          harnessProtocols: { codex: ['openai_responses', 'gemini'] },
        },
      );
    if (path === 'api/management/connections/work/models')
      return {
        models: [{ id: 'model-a' }, { id: 'model-b', name: 'Model B' }],
      };
    if (path === 'api/management/connections/work/apply') {
      if (!applied++) throw fail(409, 'harness_busy');
      return { ok: true, profileId: 'p1' };
    }
    throw Error(`unexpected ${method} ${path}`);
  });
  renderPage();
  const row = await screen.findByRole('listitem', { name: 'Work API' });
  expect(within(row).queryByRole('button', { name: /^Sync/ })).toBeNull();
  // Connection rows never apply; harness rows do, one explicit action each.
  expect(within(row).queryByRole('button', { name: /apply/i })).toBeNull();
  const codexRow = await harnessRow('Codex');
  expect(within(codexRow).getByTestId('harness-current')).toHaveTextContent(
    'its own sign-in or native configuration',
  );
  const pick = within(codexRow).getByLabelText('Connection for Codex');
  // The Supervisor's adapter map wins over the built-in fallback.
  expect(
    selectOptions(pick)
      .map((o) => o.textContent),
  ).toEqual(['Choose a connection', 'Work API', 'Gemini Direct']);
  expect(
    within(codexRow).getByRole('button', { name: 'Apply' }),
  ).toBeDisabled();
  changeControl(pick, { target: { value: 'work' } });
  const apply = within(codexRow).getByRole('button', {
    name: 'Apply Work API to Codex',
  });
  // Short visible label; the accessible name carries connection and harness.
  expect(apply).toHaveTextContent(/^Apply$/);
  fireEvent.click(apply);
  const dialog = await screen.findByRole('dialog', {
    name: 'Apply Work API to Codex',
  });
  const choose = await within(dialog).findByLabelText(
    'Choose a discovered model',
  );
  changeControl(choose, { target: { value: 'model-b' } });
  expect(within(dialog).getByLabelText('Default model')).toHaveValue('model-b');
  fireEvent.click(within(dialog).getByRole('button', { name: 'Apply' }));
  expect(await within(dialog).findByRole('alert')).toHaveTextContent(
    'The harness is busy',
  );
  expect(within(dialog).getByLabelText('Default model')).toHaveValue('model-b');
  fireEvent.click(within(dialog).getByRole('button', { name: 'Apply' }));
  expect(
    await screen.findByText('Codex now uses Work API · model-b.'),
  ).toBeVisible();
  expect(
    calls.filter((c) => c.path.endsWith('/apply')).map((c) => c.body),
  ).toEqual([
    { harness: 'codex', model: 'model-b' },
    { harness: 'codex', model: 'model-b' },
  ]);
  await waitFor(() =>
    expect(within(codexRow).getByTestId('harness-current')).toHaveTextContent(
      'Work API · model-b',
    ),
  );
  // The connection row now shows where it is used.
  expect(
    within(screen.getByRole('listitem', { name: 'Work API' })).getByText(
      'Codex',
    ),
  ).toBeVisible();
  expect(calls.some((c) => c.path.includes('/sync'))).toBe(false);
});

it('syncs a remote connection in two calls without applying it, with actionable failure and retry', async () => {
  let synced = false;
  let authorizations = 0;
  const remote = {
    id: 'shared',
    name: 'Shared Anthropic',
    protocol: 'anthropic',
    revision: 'r7',
    local: false,
    sources: [
      { deviceId: 'laptop', name: 'Laptop', online: true, revision: 'r7' },
    ],
  };
  server(({ path, method }) => {
    if (path === 'api/management/connections' && method === 'GET')
      return catalog([
        synced
          ? local({
              ...remote,
              local: true,
              baseUrl: 'https://a.test',
              model: 'm',
            })
          : remote,
      ]);
    if (
      path ===
      'relay/devices/laptop/api/management/connections/shared/transfer-authorizations'
    ) {
      if (!authorizations++) throw fail(403, 'peer_access_disabled');
      return { token: 'one-time', expiresAt: '2026-10-16T22:00:00Z' };
    }
    if (path === 'api/management/connections/shared/sync') {
      synced = true;
      return local({ ...remote, local: true });
    }
    throw Error(`unexpected ${method} ${path}`);
  });
  renderPage();
  const row = await screen.findByRole('listitem', { name: 'Shared Anthropic' });
  expect(within(row).getByText('Anthropic · On Laptop')).toBeVisible();
  // A remote-only connection cannot be chosen for a harness until it is synced.
  expect(
    within(await harnessRow('Claude Agent')).queryByRole('option', {
      name: 'Shared Anthropic',
    }),
  ).toBeNull();
  expect(
    within(row).queryByRole('button', { name: /^(Re)?apply/i }),
  ).toBeNull();
  expect(within(row).queryByRole('button', { name: /Edit/ })).toBeNull();
  fireEvent.click(
    within(row).getByRole('button', {
      name: 'Sync Shared Anthropic to this device',
    }),
  );
  expect(await within(row).findByRole('alert')).toHaveTextContent(
    'Device-to-device access is off',
  );
  expect(calls.some((c) => c.path.endsWith('/sync'))).toBe(false);
  fireEvent.click(
    within(row).getByRole('button', {
      name: 'Sync Shared Anthropic to this device',
    }),
  );
  expect(
    await screen.findByText('Shared Anthropic is now on this device.'),
  ).toBeVisible();
  const posts = calls.filter((c) => c.method === 'POST');
  expect(posts.map((c) => [c.path, c.body])).toEqual([
    [
      'relay/devices/laptop/api/management/connections/shared/transfer-authorizations',
      { targetDeviceId: 'desk', revision: 'r7' },
    ],
    [
      'relay/devices/laptop/api/management/connections/shared/transfer-authorizations',
      { targetDeviceId: 'desk', revision: 'r7' },
    ],
    [
      'api/management/connections/shared/sync',
      { sourceDeviceId: 'laptop', revision: 'r7', token: 'one-time' },
    ],
  ]);
  // Only now can Claude Agent choose it, and applying is still a separate step.
  const claudeRow = await harnessRow('Claude Agent');
  await waitFor(() =>
    expect(
      selectOption(claudeRow, { name: 'Shared Anthropic' }),
    ).toHaveTextContent('Shared Anthropic'),
  );
  expect(calls.some((c) => c.path.includes('/apply'))).toBe(false);
});

it('blocks offline sources and makes the user choose between differing versions without overwriting a changed local copy', async () => {
  server(({ path, method }) => {
    if (path === 'api/management/connections' && method === 'GET')
      return catalog([
        {
          id: 'gone',
          name: 'Offline One',
          protocol: 'openai_chat',
          revision: 'r1',
          local: false,
          sources: [
            { deviceId: 'nas', name: 'NAS', online: false, revision: 'r1' },
          ],
        },
        local({
          id: 'dup',
          name: 'Split',
          revision: 'r1',
          conflict: true,
          sources: [
            {
              deviceId: 'laptop',
              name: 'Laptop',
              online: true,
              revision: 'r2',
            },
            {
              deviceId: 'tablet',
              name: 'Tablet',
              online: true,
              revision: 'r3',
            },
          ],
        }),
      ]);
    if (path.endsWith('/transfer-authorizations')) return { token: 't' };
    if (path.endsWith('/dup/sync')) throw fail(409, 'sync_conflict');
    throw Error(`unexpected ${method} ${path}`);
  });
  renderPage();
  const offline = await screen.findByRole('listitem', { name: 'Offline One' });
  expect(within(offline).getByText('Offline')).toBeVisible();
  expect(within(offline).getByRole('button', { name: /^Sync/ })).toBeDisabled();
  const split = screen.getByRole('listitem', { name: 'Split' });
  expect(within(split).getByText('Versions differ')).toBeVisible();
  fireEvent.click(within(split).getByRole('button', { name: /^Sync/ }));
  const chooser = await screen.findByRole('dialog', {
    name: 'Sync from which device?',
  });
  fireEvent.click(within(chooser).getByRole('button', { name: /Tablet/ }));
  expect(await within(split).findByRole('alert')).toHaveTextContent(
    "This device's copy changed meanwhile",
  );
  expect(
    calls.filter((c) => c.method === 'POST').map((c) => [c.path, c.body]),
  ).toEqual([
    [
      'relay/devices/tablet/api/management/connections/dup/transfer-authorizations',
      { targetDeviceId: 'desk', revision: 'r3' },
    ],
    [
      'api/management/connections/dup/sync',
      {
        sourceDeviceId: 'tablet',
        revision: 'r3',
        token: 't',
        expectedRevision: 'r1',
      },
    ],
  ]);
});

it('keeps unsaved edits through close, save failure and an edit conflict until the user reloads', async () => {
  let version = 1;
  server(({ path, method }) => {
    if (path === 'api/management/connections' && method === 'GET')
      return catalog([
        local({
          name: version === 1 ? 'Work API' : 'Work (server)',
          revision: `r${version}`,
          headers: { 'X-Org': '[redacted]' },
        }),
      ]);
    if (path === 'api/management/connections' && method === 'POST') {
      version = 2;
      throw fail(409, 'edit_conflict');
    }
    throw Error(`unexpected ${method} ${path}`);
  });
  renderPage();
  await openEdit('Work API');
  const dialog = await screen.findByRole('dialog', { name: 'Edit connection' });
  const name = within(dialog).getByLabelText('Name');
  expect(
    within(dialog).getByRole('button', { name: 'Save connection' }),
  ).toBeDisabled();
  changeControl(name, { target: { value: 'Work renamed' } });
  fireEvent.keyDown(dialog, { key: 'Escape' });
  expect(
    await screen.findByRole('alertdialog', { name: 'Discard changes?' }),
  ).toBeVisible();
  fireEvent.click(screen.getByRole('button', { name: 'Keep editing' }));
  expect(within(dialog).getByLabelText('Name')).toHaveValue('Work renamed');
  // A changed endpoint needs the key again before saving.
  changeControl(within(dialog).getByLabelText('Base URL'), {
    target: { value: 'https://other.test/v1' },
  });
  expect(
    within(dialog).getByText(
      'The URL or API format changed, so enter the key again.',
    ),
  ).toBeVisible();
  expect(
    within(dialog).getByRole('button', { name: 'Save connection' }),
  ).toBeDisabled();
  changeControl(within(dialog).getByLabelText('Base URL'), {
    target: { value: 'https://work.test/v1' },
  });
  // A different wire format cannot reuse the saved key either.
  changeControl(within(dialog).getByLabelText('API format'), {
    target: { value: 'openai_chat' },
  });
  expect(within(dialog).getByLabelText('API key')).toBeRequired();
  expect(
    within(dialog).getByText(
      'The URL or API format changed, so enter the key again.',
    ),
  ).toBeVisible();
  expect(
    within(dialog).getByRole('button', { name: 'Save connection' }),
  ).toBeDisabled();
  changeControl(within(dialog).getByLabelText('API format'), {
    target: { value: 'openai_responses' },
  });
  expect(within(dialog).getByLabelText('API key')).not.toBeRequired();
  fireEvent.click(
    within(dialog).getByRole('button', { name: 'Save connection' }),
  );
  expect(await within(dialog).findByRole('alert')).toHaveTextContent(
    'Someone else changed this connection',
  );
  expect(within(dialog).getByLabelText('Name')).toHaveValue('Work renamed');
  expect(calls.find((c) => c.method === 'POST')?.body).toEqual({
    id: 'work',
    revision: 'r1',
    name: 'Work renamed',
    protocol: 'openai_responses',
    baseUrl: 'https://work.test/v1',
    model: 'model-a',
  });
  fireEvent.click(
    within(dialog).getByRole('button', { name: /Load the latest version/ }),
  );
  await waitFor(() =>
    expect(within(dialog).getByLabelText('Name')).toHaveValue('Work (server)'),
  );
  expect(within(dialog).queryByRole('alert')).toBeNull();
});

it('lets Content Quality reuse the form and picker without losing its unsaved writing preferences', async () => {
  let created = false;
  server(({ path, method, body }) => {
    if (path === 'api/management/connections' && method === 'GET')
      return catalog([
        local({
          id: 'chat',
          name: 'Chat One',
          protocol: 'openai_chat',
          model: 'c1',
        }),
        local({ id: 'resp', name: 'Responses Only' }),
        {
          id: 'far',
          name: 'Far Chat',
          protocol: 'openai_chat',
          revision: 'r1',
          local: false,
          sources: [
            {
              deviceId: 'laptop',
              name: 'Laptop',
              online: true,
              revision: 'r1',
            },
          ],
        },
        ...(created
          ? [
              local({
                id: 'new',
                name: 'Plugin Conn',
                protocol: 'openai_chat',
                model: 'p1',
              }),
            ]
          : []),
      ]);
    if (path === 'api/management/connections' && method === 'POST') {
      created = true;
      return local({ ...body, id: 'new', revision: 'r1' });
    }
    throw Error(`unexpected ${method} ${path}`);
  });
  const quality = builtinFrontendPlugins.find(
    (p) => p.manifest.id === CONTENT_QUALITY_PLUGIN_ID,
  )!;
  const save = vi.fn(async (snapshot) => ({ ...snapshot, revision: 2 }));
  render(
    <>
      {quality.settingsSections![0]!.render({
        pluginId: CONTENT_QUALITY_PLUGIN_ID,
        load: async () => ({
          revision: 1,
          values: { connectionFile: '/legacy.json', readerBackground: '' },
        }),
        save,
        connections: {
          renderPicker: (props: UpstreamConnectionPickerProps) => (
            <ConnectionPicker apiRoot="api" {...props} />
          ),
        },
      })}
    </>,
  );
  const picker = await screen.findByLabelText('Saved connection');
  // Only the saved-connection picker: no profile file path, old value kept.
  expect(screen.queryByText(/Connection profile file/)).toBeNull();
  expect(
    screen.getByLabelText('Auto-polish trigger length (characters)'),
  ).toBeVisible();
  await waitFor(() =>
    expect(
      selectOption(picker, { name: 'Chat One' }),
    ).toBeEnabled(),
  );
  expect(
    selectOption(picker, { name: 'Responses Only' }),
  ).toBeEnabled();
  expect(within(picker).queryByRole('option', { name: /Far Chat/ })).toBeNull();
  expect(screen.getByText('Far Chat')).toBeVisible();
  expect(screen.getByRole('button', { name: 'Sync' })).toBeEnabled();
  changeControl(screen.getByLabelText('Reader background'), {
    target: { value: 'Keep me' },
  });
  fireEvent.click(screen.getByRole('button', { name: 'Add connection' }));
  const dialog = await screen.findByRole('dialog', { name: 'Add connection' });
  expect(
    selectOptions(within(dialog).getByLabelText('API format'))
      .filter((o) => !(o as HTMLButtonElement).disabled),
  ).toHaveLength(4);
  changeControl(within(dialog).getByLabelText('API format'), {
    target: { value: 'openai_chat' },
  });
  changeControl(within(dialog).getByLabelText('Name'), {
    target: { value: 'Plugin Conn' },
  });
  changeControl(within(dialog).getByLabelText('Base URL'), {
    target: { value: 'https://plugin.test/v1' },
  });
  changeControl(within(dialog).getByLabelText('API key'), {
    target: { value: 'k' },
  });
  changeControl(within(dialog).getByLabelText('Default model'), {
    target: { value: 'p1' },
  });
  await act(async () => {
    fireEvent.submit(
      within(dialog).getByRole('button', { name: 'Save connection' }),
    );
  });
  await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
  // The connection form is portalled inside the plugin form; it must not submit it.
  expect(save).not.toHaveBeenCalled();
  expect(screen.getByLabelText('Reader background')).toHaveValue('Keep me');
  await waitFor(() =>
    expect(screen.getByLabelText('Saved connection')).toHaveValue('new'),
  );
  fireEvent.click(screen.getByRole('button', { name: 'Save settings' }));
  await waitFor(() => expect(save).toHaveBeenCalledTimes(1));
  expect(save.mock.calls[0]![0].values).toMatchObject({
    connectionId: 'new',
    model: 'p1',
    connectionFile: '/legacy.json',
    readerBackground: 'Keep me',
  });
  expect(calls.some((c) => c.path.includes('/apply'))).toBe(false);
});

it('limits the shared form and picker to the protocols a caller supports', async () => {
  server(({ path, method }) => {
    if (path === 'api/management/connections' && method === 'GET')
      return catalog([
        local({ id: 'chat', name: 'Chat One', protocol: 'openai_chat' }),
        local({ id: 'ant', name: 'Anthropic One', protocol: 'anthropic' }),
      ]);
    throw Error(`unexpected ${method} ${path}`);
  });
  const onChange = vi.fn();
  render(
    <ConnectionPicker
      apiRoot="api"
      connectionId=""
      model=""
      protocols={['anthropic']}
      onChange={onChange}
    />,
  );
  const picker = await screen.findByLabelText('Saved connection');
  await waitFor(() =>
    expect(
      selectOption(picker, { name: 'Anthropic One' }),
    ).toBeEnabled(),
  );
  expect(
    selectOption(picker, { name: /Chat One/ }),
  ).toBeDisabled();
  changeControl(picker, { target: { value: 'ant' } });
  expect(onChange).toHaveBeenCalledWith({
    connectionId: 'ant',
    model: 'model-a',
  });
  fireEvent.click(screen.getByRole('button', { name: 'Add connection' }));
  const dialog = await screen.findByRole('dialog', { name: 'Add connection' });
  expect(
    selectOptions(within(dialog).getByLabelText('API format'))
      .map((o) => o.textContent),
  ).toEqual(['Anthropic Messages']);
});

it('keeps Reapply on a bound connection and flags saved or synced changes until they are applied', async () => {
  let revision = 'r1';
  let applied = { revision: 'r1', model: 'model-b' };
  server(({ path, method, body }) => {
    if (path === 'api/management/connections' && method === 'GET')
      return catalog(
        [
          local({
            revision,
            sources: [
              {
                deviceId: 'laptop',
                name: 'Laptop',
                online: true,
                revision: 'r9',
              },
            ],
          }),
        ],
        {
          bindings: {
            codex: { connectionId: 'work', profileId: 'p', ...applied },
          },
        },
      );
    if (path === 'api/management/connections' && method === 'POST') {
      revision = 'r2';
      return local({ ...body, revision });
    }
    if (path.endsWith('/transfer-authorizations')) return { token: 't' };
    if (path === 'api/management/connections/work/sync') {
      revision = 'r9';
      return local({ revision });
    }
    if (path === 'api/management/connections/work/models')
      return { models: [] };
    if (path === 'api/management/connections/work/apply') {
      applied = { revision, model: String(body.model) };
      return { ok: true };
    }
    throw Error(`unexpected ${method} ${path}`);
  });
  renderPage();
  let row = await screen.findByRole('listitem', { name: 'Work API' });
  const codexRow = await harnessRow('Codex');
  // r1 is applied, but Laptop holds r9: the devices differ, the harness is current.
  expect(within(row).getByText('Versions differ')).toBeVisible();
  await waitFor(() => expect(within(row).getByText('Codex')).toBeVisible());
  expect(within(codexRow).queryByText('Not applied')).toBeNull();
  expect(within(codexRow).getByTestId('harness-current')).toHaveTextContent(
    'Work API · model-b',
  );
  const reapply = () =>
    within(codexRow).getByRole('button', { name: 'Reapply Work API to Codex' });
  expect(reapply()).toHaveTextContent(/^Reapply$/);
  expect(reapply()).toBeEnabled();
  await openEdit('Work API');
  const dialog = await screen.findByRole('dialog', { name: 'Edit connection' });
  changeControl(within(dialog).getByLabelText('Default model'), {
    target: { value: 'model-c' },
  });
  fireEvent.click(
    within(dialog).getByRole('button', { name: 'Save connection' }),
  );
  expect(
    await screen.findByText(
      'Work API saved. Harnesses using it keep the applied version until you reapply.',
    ),
  ).toBeVisible();
  row = screen.getByRole('listitem', { name: 'Work API' });
  await waitFor(() =>
    expect(within(row).getByText('Codex · not applied')).toBeVisible(),
  );
  expect(within(codexRow).getByText('Not applied')).toBeVisible();
  expect(calls.some((c) => c.path.endsWith('/apply'))).toBe(false);

  fireEvent.click(reapply());
  const apply = await screen.findByRole('dialog', {
    name: 'Apply Work API to Codex',
  });
  // The harness keeps its applied model unless the user changes it here.
  expect(within(apply).getByLabelText('Default model')).toHaveValue('model-b');
  changeControl(within(apply).getByLabelText('Default model'), {
    target: { value: 'model-c' },
  });
  fireEvent.click(within(apply).getByRole('button', { name: 'Apply' }));
  await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
  await waitFor(() =>
    expect(within(codexRow).queryByText('Not applied')).toBeNull(),
  );
  expect(
    calls.filter((c) => c.path.endsWith('/apply')).map((c) => c.body),
  ).toEqual([{ harness: 'codex', model: 'model-c' }]);

  // Syncing a newer source version also leaves the harness on the applied one.
  fireEvent.click(
    within(screen.getByRole('listitem', { name: 'Work API' })).getByRole(
      'button',
      { name: 'Sync Work API to this device' },
    ),
  );
  await waitFor(() =>
    expect(within(codexRow).getByText('Not applied')).toBeVisible(),
  );
  expect(calls.find((c) => c.path.endsWith('/work/sync'))?.body).toMatchObject({
    expectedRevision: 'r2',
    revision: 'r9',
  });
  expect(calls.filter((c) => c.path.endsWith('/apply'))).toHaveLength(1);
  expect(reapply()).toBeEnabled();
});

it('makes the picker ask which device to sync from when versions differ, and keeps one click otherwise', async () => {
  let synced: string[] = [];
  server(({ path, method }) => {
    if (path === 'api/management/connections' && method === 'GET')
      return catalog([
        {
          id: 'split',
          name: 'Split Chat',
          protocol: 'openai_chat',
          revision: 'r2',
          local: false,
          conflict: true,
          sources: [
            {
              deviceId: 'laptop',
              name: 'Laptop',
              online: true,
              revision: 'r2',
            },
            {
              deviceId: 'tablet',
              name: 'Tablet',
              online: true,
              revision: 'r3',
            },
          ],
        },
        {
          id: 'single',
          name: 'Single Chat',
          protocol: 'openai_chat',
          revision: 'r5',
          local: false,
          sources: [
            {
              deviceId: 'laptop',
              name: 'Laptop',
              online: true,
              revision: 'r5',
            },
            { deviceId: 'nas', name: 'NAS', online: true, revision: 'r5' },
          ],
        },
      ]);
    if (path.endsWith('/transfer-authorizations')) {
      synced.push(path);
      return { token: 't' };
    }
    if (path.endsWith('/sync')) return local({ id: 'x', name: 'Synced' });
    throw Error(`unexpected ${method} ${path}`);
  });
  render(
    <ConnectionPicker
      apiRoot="api"
      connectionId=""
      model=""
      onChange={vi.fn()}
    />,
  );
  const split = (await screen.findByText('Split Chat')).closest('li')!;
  fireEvent.click(
    within(split as HTMLElement).getByRole('button', { name: 'Sync' }),
  );
  const choice = within(split as HTMLElement).getByRole('group', {
    name: 'Sync from which device?',
  });
  expect(synced).toEqual([]);
  fireEvent.click(within(choice).getByRole('button', { name: /Tablet/ }));
  await waitFor(() =>
    expect(synced).toEqual([
      'relay/devices/tablet/api/management/connections/split/transfer-authorizations',
    ]),
  );
  expect(calls.find((c) => c.path.endsWith('/split/sync'))?.body).toMatchObject(
    { sourceDeviceId: 'tablet', revision: 'r3' },
  );
  synced = [];
  const single = screen.getByText('Single Chat').closest('li')!;
  fireEvent.click(
    within(single as HTMLElement).getByRole('button', { name: 'Sync' }),
  );
  await waitFor(() => expect(synced).toHaveLength(1));
  expect(
    within(single as HTMLElement).queryByRole('group', {
      name: 'Sync from which device?',
    }),
  ).toBeNull();
});

it('tells users of an older Supervisor to update instead of offering a dead Add button', async () => {
  server(() => {
    throw fail(404, undefined, 'Not Found');
  });
  // Add stays greyed; the mark after it says why.
  const why = async () => {
    fireEvent.click(
      await screen.findByRole('button', { name: 'Why it is unavailable' }),
    );
    return screen.getByRole('dialog', { name: 'Why it is unavailable' });
  };
  renderPage();
  expect(await why()).toHaveTextContent(
    'Update this Supervisor to manage shared connections.',
  );
  expect(screen.getByRole('button', { name: 'Add connection' })).toBeDisabled();
  expect(screen.queryByRole('button', { name: 'Retry' })).toBeNull();
  cleanup();
  render(
    <ConnectionPicker
      apiRoot="api"
      connectionId=""
      model=""
      onChange={vi.fn()}
    />,
  );
  expect(await why()).toHaveTextContent(
    'Update this Supervisor to manage shared connections.',
  );
  expect(screen.getByRole('button', { name: 'Add connection' })).toBeDisabled();
});

it('opens the row menu as a keyboard menu and confirms removal with Cancel focused', async () => {
  server(({ path, method }) => {
    if (path === 'api/management/connections' && method === 'GET')
      return catalog([local()]);
    if (path.endsWith('/removal')) return plan();
    throw Error(`unexpected ${method} ${path}`);
  });
  renderPage();
  const trigger = await screen.findByRole('button', {
    name: 'More actions for Work API',
  });
  fireEvent.click(trigger);
  const menu = screen.getByRole('menu', { name: 'More actions for Work API' });
  const items = within(menu).getAllByRole('menuitem');
  expect(items.map((item) => item.getAttribute('aria-label') ?? item.textContent)).toEqual([
    'Edit Work API',
    'Test connection',
    'Remove from this device',
  ]);
  expect(items[0]).toHaveFocus();
  fireEvent.keyDown(menu, { key: 'ArrowUp' });
  expect(items[2]).toHaveFocus();
  fireEvent.keyDown(menu, { key: 'Home' });
  expect(items[0]).toHaveFocus();
  fireEvent.keyDown(menu, { key: 'ArrowDown' });
  expect(items[1]).toHaveFocus();
  // Keys go to the focused item, where the menu's keyboard listens.
  fireEvent.keyDown(document.activeElement!, { key: 'Escape' });
  expect(screen.queryByRole('menu')).toBeNull();
  expect(trigger).toHaveFocus();
  fireEvent.click(trigger);
  fireEvent.click(
    screen.getByRole('menuitem', { name: 'Remove from this device' }),
  );
  const confirm = await screen.findByRole('dialog', {
    name: 'Remove connection from this device?',
  });
  expect(within(confirm).getByRole('button', { name: 'Cancel' })).toHaveFocus();
});

// §3/§4: inside the Settings window (a Radix dialog that takes Esc on the document in
// the capture phase) Esc closes only the row menu and returns focus to its ⋯; the next
// Esc closes the window.
it('closes only the row menu on Escape inside the Settings window and gives focus back to ⋯', async () => {
  server(({ path, method }) => {
    if (path === 'api/management/connections' && method === 'GET')
      return catalog([local()]);
    throw Error(`unexpected ${method} ${path}`);
  });
  function Window() {
    const [open, setOpen] = useState(true);
    return (
      <MemoryRouter>
        <SettingsDialog open={open} onOpenChange={setOpen} sections={[]} body={<UpstreamsSettings />} />
      </MemoryRouter>
    );
  }
  render(<Window />);
  const dialog = await screen.findByRole('dialog');
  const trigger = await within(dialog).findByRole('button', { name: 'More actions for Work API' });
  fireEvent.click(trigger);
  const menu = screen.getByRole('menu', { name: 'More actions for Work API' });
  const first = within(menu).getAllByRole('menuitem')[0]!;
  expect(first).toHaveFocus();
  fireEvent.keyDown(first, { key: 'Escape' });
  expect(screen.queryByRole('menu')).toBeNull();
  expect(screen.getByRole('dialog')).toBe(dialog);
  await waitFor(() => expect(trigger).toHaveFocus());
  fireEvent.keyDown(trigger, { key: 'Escape' });
  await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
});

it('offers a harness its own sign-in to restore, apart from saved connections', async () => {
  let native = {
    available: true,
    active: false,
    kind: 'oauth',
    revision: 'n1',
  };
  let bound = true;
  let busyOnce = true;
  server(({ path, method }) => {
    if (path === 'api/management/connections' && method === 'GET')
      return catalog(
        [local({ id: 'ant', name: 'Anthropic API', protocol: 'anthropic' })],
        {
          bindings: bound
            ? { claude: { connectionId: 'ant', model: 'model-a' } }
            : {},
          native: {
            claude: native,
            codex: { available: false, active: false, kind: 'config' },
          },
        },
      );
    if (path === 'api/management/upstreams/native/claude/activate') {
      if (busyOnce) {
        busyOnce = false;
        throw fail(409, 'harness_busy');
      }
      bound = false;
      native = { ...native, active: true };
      return { ok: true };
    }
    throw Error(`unexpected ${method} ${path}`);
  });
  renderPage();
  const claudeRow = await harnessRow('Claude Agent');
  const pick = within(claudeRow).getByLabelText('Connection for Claude Agent');
  await waitFor(() =>
    expect(
      selectOptions(pick)
        .map((o) => o.textContent),
    ).toEqual(['Choose a connection', 'Account sign-in', 'Anthropic API']),
  );
  // It belongs to this harness only: not a saved connection, not for Codex.
  expect(
    screen.queryByRole('listitem', { name: 'Account sign-in' }),
  ).toBeNull();
  expect(
    within(await harnessRow('Codex')).queryByRole('option', {
      name: 'Native config',
    }),
  ).toBeNull();
  const option = selectOption(pick, {
    name: 'Account sign-in',
  }) as HTMLButtonElement;
  changeControl(pick, { target: { value: option.getAttribute('data-value')! } });
  fireEvent.click(
    within(claudeRow).getByRole('button', {
      name: 'Apply Account sign-in to Claude Agent',
    }),
  );
  const dialog = await screen.findByRole('dialog', {
    name: 'Apply Account sign-in to Claude Agent',
  });
  // No model or connection fields: the harness keeps its own.
  expect(within(dialog).queryByLabelText('Default model')).toBeNull();
  fireEvent.click(within(dialog).getByRole('button', { name: 'Apply' }));
  expect(await within(dialog).findByRole('alert')).toHaveTextContent(
    'The harness is busy',
  );
  fireEvent.click(within(dialog).getByRole('button', { name: 'Apply' }));
  expect(
    await screen.findByText('Claude Agent now uses Account sign-in.'),
  ).toBeVisible();
  expect(
    calls.filter((c) => c.method === 'POST').map((c) => [c.path, c.body]),
  ).toEqual([
    ['api/management/upstreams/native/claude/activate', { revision: 'n1' }],
    ['api/management/upstreams/native/claude/activate', { revision: 'n1' }],
  ]);
  await waitFor(() =>
    expect(within(claudeRow).getByTestId('harness-current')).toHaveTextContent(
      'Account sign-in',
    ),
  );
  expect(pick).toHaveValue(option.getAttribute('data-value'));
  expect(
    within(claudeRow).getByRole('button', {
      name: 'Apply Account sign-in to Claude Agent',
    }),
  ).toBeDisabled();
  // Switching back to the API connection is the usual explicit Apply.
  changeControl(pick, { target: { value: 'ant' } });
  expect(
    within(claudeRow).getByRole('button', {
      name: 'Apply Anthropic API to Claude Agent',
    }),
  ).toBeEnabled();
});

it('keeps a native option usable without compatible connections and shows none on older runtimes', async () => {
  server(({ path, method }) => {
    if (path === 'api/management/connections' && method === 'GET')
      return catalog(
        [local({ id: 'chat', name: 'Chat API', protocol: 'openai_chat' })],
        {
          native: { codex: { available: true, active: false, kind: 'config' } },
        },
      );
    throw Error(`unexpected ${method} ${path}`);
  });
  renderPage();
  const codexPick = within(await harnessRow('Codex')).getByLabelText(
    'Connection for Codex',
  );
  await waitFor(() => expect(codexPick).toBeEnabled());
  expect(
    selectOptions(codexPick)
      .map((o) => o.textContent),
  ).toEqual(['Choose a connection', 'Native config']);
  // No native state reported for Claude (as on older runtimes): nothing assumed.
  const claudeRow = await harnessRow('Claude Agent');
  expect(
    within(claudeRow).getByLabelText('Connection for Claude Agent'),
  ).toHaveTextContent('No compatible saved connection');
  expect(within(claudeRow).getByTestId('harness-current')).toHaveTextContent(
    'its own sign-in or native configuration',
  );
});

it('keeps the list order when a harness uses a connection and shows each result on its own row', async () => {
  let applied = false;
  server(({ path, method }) => {
    if (path === 'api/management/connections' && method === 'GET')
      return catalog(
        [
          local({ id: 'alpha', name: 'Alpha' }),
          local({ id: 'beta', name: 'Beta' }),
        ],
        {
          bindings: applied
            ? { codex: { connectionId: 'beta', model: 'model-a', revision: 'r1' } }
            : {},
        },
      );
    if (path === 'api/management/connections/beta/test')
      return { ok: true, latencyMs: 12 };
    if (path === 'api/management/connections/beta/models') return { models: [] };
    if (path === 'api/management/connections/beta/apply') {
      applied = true;
      return { ok: true };
    }
    throw Error(`unexpected ${method} ${path}`);
  });
  renderPage();
  const names = () =>
    within(screen.getByRole('region', { name: 'Connections' }))
      .getAllByRole('listitem')
      .map((row) => row.getAttribute('aria-label'));
  await waitFor(() => expect(names()).toEqual(['Alpha', 'Beta']));
  const codexRow = await harnessRow('Codex');
  changeControl(within(codexRow).getByLabelText('Connection for Codex'), {
    target: { value: 'beta' },
  });
  fireEvent.click(
    within(codexRow).getByRole('button', { name: 'Apply Beta to Codex' }),
  );
  const dialog = await screen.findByRole('dialog', {
    name: 'Apply Beta to Codex',
  });
  fireEvent.click(within(dialog).getByRole('button', { name: 'Apply' }));
  // The result shows on the harness that changed.
  expect(
    await within(codexRow).findByText('Codex now uses Beta · model-a.'),
  ).toBeVisible();
  const beta = () => screen.getByRole('listitem', { name: 'Beta' });
  await waitFor(() => expect(within(beta()).getByText('Codex')).toBeVisible());
  // Used, it stays where it was, without a highlighted card.
  expect(names()).toEqual(['Alpha', 'Beta']);
  expect(beta().className).not.toContain('accent');
  fireEvent.click(
    within(beta()).getByRole('button', { name: 'More actions for Beta' }),
  );
  fireEvent.click(screen.getByRole('menuitem', { name: 'Test connection' }));
  expect(await within(beta()).findByText('Beta works (12 ms).')).toBeVisible();
});

it('lets the owner open a connection to agents from its menu, where the device supports it', async () => {
  let access = false;
  server(({ path, method, body }) => {
    if (path === 'api/management/connections' && method === 'GET')
      return catalog([
        local({ id: 'alpha', name: 'Alpha', agentAccess: access }),
        // A Supervisor from before the model proxy reports nothing.
        local({ id: 'beta', name: 'Beta' }),
      ]);
    if (path === 'api/management/connections/alpha/agent-access' && method === 'PUT') {
      access = body.enabled === true;
      return local({ id: 'alpha', name: 'Alpha', agentAccess: access });
    }
    throw Error(`unexpected ${method} ${path}`);
  });
  renderPage();
  const alpha = () => screen.getByRole('listitem', { name: 'Alpha' });
  await waitFor(() => expect(alpha()).toBeVisible());
  expect(within(alpha()).queryByText('Agents')).toBeNull();
  fireEvent.click(within(alpha()).getByRole('button', { name: 'More actions for Alpha' }));
  const item = screen.getByRole('menuitemcheckbox', { name: 'Agents can call it' });
  expect(item).toHaveAttribute('aria-checked', 'false');
  fireEvent.click(item);
  expect(
    await within(alpha()).findByText('Agents on this device can now call Alpha. They never see its key.'),
  ).toBeVisible();
  expect(within(alpha()).getByText('Agents')).toBeVisible();
  expect(calls.at(-1)).toMatchObject({ method: 'PUT', body: { enabled: true } });
  fireEvent.click(within(alpha()).getByRole('button', { name: 'More actions for Alpha' }));
  expect(screen.getByRole('menuitemcheckbox', { name: 'Agents can call it' })).toHaveAttribute('aria-checked', 'true');
  // Keys go to the focused item, where the menu's keyboard listens.
  fireEvent.keyDown(document.activeElement!, { key: 'Escape' });
  // No item where the device cannot do it.
  fireEvent.click(
    within(screen.getByRole('listitem', { name: 'Beta' })).getByRole('button', { name: 'More actions for Beta' }),
  );
  expect(screen.queryByRole('menuitemcheckbox')).toBeNull();
});

function openMenu(name: string) {
  fireEvent.click(
    within(screen.getByRole('listitem', { name })).getByRole('button', {
      name: `More actions for ${name}`,
    }),
  );
}
function plan(extra: Record<string, unknown> = {}) {
  return {
    connectionId: 'alpha',
    name: 'Alpha',
    revision: 'r1',
    inUse: false,
    dependencies: [],
    plugins: [],
    threads: [],
    moreThreads: 0,
    templates: [],
    impact: 'impact-1',
    ...extra,
  };
}

it('shows what a removal changes and carries out exactly that plan', async () => {
  let saved = [local({ id: 'alpha', name: 'Alpha' })];
  let current = plan({
    inUse: true,
    dependencies: [
      { kind: 'default', harness: 'codex', action: 'restoreNative', signInRequired: true, blocking: true },
      { kind: 'threadSource', harness: 'claude', action: 'removeSource', blocking: true },
      { kind: 'setting', setting: 'textGeneration', action: 'chooseAgain', blocking: true },
    ],
    threads: [
      { threadId: 't1', title: 'Fix login', harness: 'codex', status: 'idle', pinned: false },
      { threadId: 't2', title: 'Review', harness: 'claude', status: 'idle', pinned: true },
    ],
    moreThreads: 3,
    templates: ['Nightly'],
  });
  server(({ path, method }) => {
    if (path === 'api/management/connections' && method === 'GET') return catalog(saved);
    if (path === 'api/management/connections/alpha/removal') return current;
    if (method === 'DELETE') {
      if (path.endsWith('impact=impact-1')) {
        current = plan({ ...current, impact: 'impact-2' });
        throw new (ApiError as unknown as new (s: number, p: unknown) => Error)(409, {
          code: 'impact_changed',
          message: 'changed',
          details: { plan: current },
        });
      }
      saved = [];
      return { ok: true };
    }
    throw Error(`unexpected ${method} ${path}`);
  });
  renderPage();
  await screen.findByRole('listitem', { name: 'Alpha' });
  openMenu('Alpha');
  fireEvent.click(screen.getByRole('menuitem', { name: 'Remove from this device' }));
  const dialog = await screen.findByRole('dialog', { name: 'Remove connection from this device?' });
  expect(
    await within(dialog).findByText('Back to its own default; sign-in needed'),
  ).toBeVisible();
  expect(within(dialog).getByRole('button', { name: 'Cancel' })).toHaveFocus();
  expect(within(dialog).getByText('Claude Agent')).toBeVisible();
  expect(within(dialog).getByText('Removed from thread upstreams')).toBeVisible();
  expect(within(dialog).getByText('Commit and PR text')).toBeVisible();
  expect(within(dialog).getByText('Affected sessions (5)')).toBeVisible();
  expect(within(dialog).getByText('Needs another model')).toBeVisible();
  expect(within(dialog).getByText('3 more')).toBeVisible();
  expect(within(dialog).getByText(/missing source: Nightly/)).toBeVisible();
  const force = () =>
    within(dialog).getByRole('button', { name: 'Force remove and restore defaults' });
  fireEvent.click(force());
  // Something changed in between: nothing is removed until the new plan is agreed to.
  expect(await within(dialog).findByText('What uses it changed. Review it again.')).toBeInTheDocument();
  fireEvent.click(force());
  expect(
    await screen.findByText('Alpha was removed from this device. Codex needs sign-in.'),
  ).toBeVisible();
  expect(calls.filter((c) => c.method === 'DELETE').map((c) => c.path)).toEqual([
    'api/management/connections/alpha?force=true&impact=impact-1',
    'api/management/connections/alpha?force=true&impact=impact-2',
  ]);
});

it('removes an unused connection plainly, and not at all while a plugin uses it', async () => {
  let saved = [local({ id: 'alpha', name: 'Alpha' }), local({ id: 'beta', name: 'Beta' })];
  server(({ path, method }) => {
    if (path === 'api/management/connections' && method === 'GET') return catalog(saved);
    if (path.endsWith('/alpha/removal')) return plan();
    if (path.endsWith('/beta/removal')) return plan({ name: 'Beta', plugins: ['Plane'] });
    if (path === 'api/management/connections/alpha?force=false&impact=impact-1') {
      saved = saved.filter((c) => c.id !== 'alpha');
      return { ok: true };
    }
    throw Error(`unexpected ${method} ${path}`);
  });
  renderPage();
  await screen.findByRole('listitem', { name: 'Beta' });
  openMenu('Beta');
  fireEvent.click(screen.getByRole('menuitem', { name: 'Remove from this device' }));
  let dialog = await screen.findByRole('dialog', { name: 'Remove connection from this device?' });
  expect(await within(dialog).findByText(/The Plane plugin uses it\./)).toBeVisible();
  expect(within(dialog).getByRole('button', { name: 'Remove from this device' })).toBeDisabled();
  fireEvent.click(within(dialog).getByRole('button', { name: 'Cancel' }));
  openMenu('Alpha');
  fireEvent.click(screen.getByRole('menuitem', { name: 'Remove from this device' }));
  dialog = await screen.findByRole('dialog', { name: 'Remove connection from this device?' });
  expect(await within(dialog).findByText(/No harness or plugin uses it/)).toBeVisible();
  fireEvent.click(within(dialog).getByRole('button', { name: 'Remove from this device' }));
  expect(await screen.findByText('Alpha was removed from this device.')).toBeVisible();
});

it('keeps the plain removal on a Supervisor that cannot list what uses a connection', async () => {
  server(({ path, method }) => {
    if (path === 'api/management/connections' && method === 'GET')
      return catalog([local({ id: 'alpha', name: 'Alpha' })]);
    if (path.endsWith('/removal')) throw fail(404);
    if (method === 'DELETE') throw fail(409, 'connection_in_use');
    throw Error(`unexpected ${method} ${path}`);
  });
  renderPage();
  await screen.findByRole('listitem', { name: 'Alpha' });
  // Nor does it offer to let agents manage connections.
  expect(screen.queryByRole('switch')).toBeNull();
  openMenu('Alpha');
  fireEvent.click(screen.getByRole('menuitem', { name: 'Remove from this device' }));
  const dialog = await screen.findByRole('dialog', { name: 'Remove connection from this device?' });
  expect(await within(dialog).findByText(/plugins using it must switch first/)).toBeVisible();
  fireEvent.click(within(dialog).getByRole('button', { name: 'Remove from this device' }));
  await waitFor(() => expect(calls.at(-1)).toMatchObject({ method: 'DELETE', path: 'api/management/connections/alpha' }));
  await waitFor(() =>
    expect(within(dialog).getByRole('button', { name: 'Remove from this device' })).toBeEnabled(),
  );
  expect(screen.getByRole('dialog', { name: 'Remove connection from this device?' })).toBeVisible();
});

it('says a test may be billed, which model answered, and where a failure stopped', async () => {
  let ok = true;
  server(({ path, method }) => {
    if (path === 'api/management/connections' && method === 'GET')
      return catalog([local({ id: 'alpha', name: 'Alpha' })]);
    if (path.endsWith('/alpha/test')) {
      if (ok) return { ok: true, code: 'ok', model: 'model-a', latencyMs: 12 };
      throw new (ApiError as unknown as new (s: number, p: unknown) => Error)(400, {
        code: 'connection_test_failed',
        message: 'The upstream rejected the credentials (HTTP 401).',
        details: {
          diagnosis: { ok: false, stage: 'authentication', code: 'credentials_rejected', status: 401, latencyMs: 30, model: 'model-a' },
        },
      });
    }
    throw Error(`unexpected ${method} ${path}`);
  });
  renderPage();
  const row = await screen.findByRole('listitem', { name: 'Alpha' });
  openMenu('Alpha');
  const item = screen.getByRole('menuitem', { name: 'Test connection' });
  expect(item).toHaveAccessibleDescription(/may bill it/);
  // Nothing is sent before the owner asks for it.
  expect(calls.filter((c) => c.path.endsWith('/test'))).toEqual([]);
  fireEvent.click(item);
  expect(
    await within(row).findByText('Alpha answered with model-a (12 ms). Other models were not tested.'),
  ).toBeVisible();
  ok = false;
  openMenu('Alpha');
  fireEvent.click(screen.getByRole('menuitem', { name: 'Test connection' }));
  expect(
    await within(row).findByText(
      'The upstream rejected the credentials (HTTP 401 · model-a · 30 ms). Check the API key and the authentication type.',
    ),
  ).toBeInTheDocument();
});

it('lets the owner hand connection management to agents, and take it back', async () => {
  let enabled = false;
  let refuse = true;
  server(({ path, method, body }) => {
    if (path === 'api/management/connections' && method === 'GET')
      return { ...catalog([local({ id: 'alpha', name: 'Alpha' })]), agentManagement: enabled };
    if (path === 'api/management/connections/agent-management' && method === 'PUT') {
      if (refuse) throw fail(500, undefined, 'disk full');
      enabled = body.enabled === true;
      return { agentManagement: enabled };
    }
    throw Error(`unexpected ${method} ${path}`);
  });
  renderPage();
  const toggle = await screen.findByRole('switch', { name: 'Let agents and other devices manage upstreams' });
  expect(toggle).not.toBeChecked();
  fireEvent.click(toggle);
  expect(await screen.findByText('disk full')).toBeInTheDocument();
  await waitFor(() => expect(toggle).not.toBeChecked());
  refuse = false;
  fireEvent.click(toggle);
  await waitFor(() => expect(enabled).toBe(true));
  await waitFor(() => expect(toggle).toBeChecked());
  expect(screen.queryByText('disk full')).toBeNull();
});

it('saves a Plane credential without a model or headers and never offers it to agents', async () => {
  server(({ path, method, body }) => {
    if (path === 'api/management/connections' && method === 'GET')
      return catalog([local({ id: 'plane', name: 'Our Plane', protocol: 'plane_api', baseUrl: 'https://plane.test', model: '', agentAccess: false })]);
    if (path === 'api/management/connections' && method === 'POST')
      return local({ ...body, id: 'feed', revision: 'r2', hasApiKey: true });
    throw Error(`unexpected ${method} ${path}`);
  });
  const onChange = vi.fn();
  render(<ConnectionPicker apiRoot="api" connectionId="plane" model="" protocols={['plane_feed']} onChange={onChange} />);
  const picker = await screen.findByLabelText('Saved connection');
  // A Plane API credential is not a bridge feed credential; no model field either.
  await waitFor(() => expect(selectOption(picker, { name: /Our Plane/ })).toBeDisabled());
  expect(screen.queryByLabelText('Model')).toBeNull();
  fireEvent.click(screen.getByRole('button', { name: 'Add connection' }));
  const dialog = await screen.findByRole('dialog', { name: 'Add connection' });
  expect(selectOptions(within(dialog).getByLabelText('API format')).map((o) => o.textContent)).toEqual(['Plane bridge feed']);
  expect(within(dialog).queryByLabelText('Model')).toBeNull();
  expect(within(dialog).queryByText('Advanced')).toBeNull();
  fireEvent.change(within(dialog).getByLabelText('Name'), { target: { value: 'Bridge' } });
  fireEvent.change(within(dialog).getByLabelText('Base URL'), { target: { value: 'https://bridge.test' } });
  fireEvent.change(within(dialog).getByLabelText('Feed token'), { target: { value: 'secret-token' } });
  fireEvent.click(within(dialog).getByRole('button', { name: 'Save connection' }));
  await waitFor(() => expect(onChange).toHaveBeenCalledWith({ connectionId: 'feed', model: '' }));
  expect(calls.find((c) => c.method === 'POST')?.body).toEqual({ name: 'Bridge', protocol: 'plane_feed', baseUrl: 'https://bridge.test', apiKey: 'secret-token', model: '' });
  cleanup();

  renderPage();
  const row = await screen.findByRole('listitem', { name: 'Our Plane' });
  fireEvent.click(within(row).getByRole('button', { name: 'More actions for Our Plane' }));
  expect(screen.queryByRole('menuitemcheckbox', { name: 'Agents can call it' })).toBeNull();
});

it('defaults model image support from catalog and lets the owner override it when saving or applying', async () => {
  const discoveredModels = [
    {
      id: 'deepseek-v4-1-flash-1017',
      name: 'DeepSeek V4.1 Flash 1017',
      input: ['text', 'image'],
    },
    {
      id: 'private-vision-beta',
      name: 'Private Vision Beta',
    },
  ];
  let savedConnection = local({
    id: 'vision-conn',
    name: 'DeepSeek Proxy',
    protocol: 'openai_responses',
    baseUrl: 'https://proxy.test/v1',
    model: 'deepseek-v4-1-flash-1017',
    catalog: {
      checkedAt: '2026-10-16T22:00:00Z',
      truncated: false,
      models: discoveredModels,
    },
  });
  let appliedBody: Record<string, unknown> | null = null;
  server(({ path, method, body }) => {
    if (path === 'api/management/connections' && method === 'GET') {
      return catalog([savedConnection]);
    }
    if (path === 'api/management/connections' && method === 'POST') {
      savedConnection = local({
        ...savedConnection,
        ...body,
        revision: 'r2',
      });
      return savedConnection;
    }
    if (path === 'api/management/connections/models' && method === 'POST') {
      return { models: discoveredModels, truncated: false };
    }
    if (path === 'api/management/connections/vision-conn/apply' && method === 'POST') {
      appliedBody = body;
      return {
        applied: true,
        restartedSessions: 0,
        restartRequired: false,
      };
    }
    throw Error(`unexpected ${method} ${path}`);
  });

  renderPage();
  await openEdit('DeepSeek Proxy');
  const dialog = await screen.findByRole('dialog', {
    name: 'Edit connection',
  });
  // Catalog-backed vision model is checked automatically and marked "Default from catalog".
  const defaultCheckbox = within(dialog).getByRole('checkbox', {
    name: 'Accepts images',
  });
  expect(defaultCheckbox).toBeChecked();
  expect(within(dialog).getAllByText('Default from catalog')[0]).toBeVisible();

  // Open the per-model list and enable images for an undeclared model.
  fireEvent.click(within(dialog).getByText('Model image support (2)'));
  const customCheckbox = within(dialog).getByRole('checkbox', {
    name: 'private-vision-beta — Accepts images',
  });
  expect(customCheckbox).not.toBeChecked();
  fireEvent.click(customCheckbox);
  expect(customCheckbox).toBeChecked();

  fireEvent.click(within(dialog).getByRole('button', { name: 'Save connection' }));
  await waitFor(() =>
    expect(screen.queryByRole('dialog', { name: 'Edit connection' })).toBeNull(),
  );
  expect(
    calls.find((c) => c.path === 'api/management/connections' && c.method === 'POST')
      ?.body,
  ).toMatchObject({
    id: 'vision-conn',
    modelInputs: { 'private-vision-beta': ['text', 'image'] },
  });

  // Apply to Codex and override acceptsImages in ApplyDialog.
  const codexRow = await harnessRow('Codex');
  changeControl(
    within(codexRow).getByLabelText('Connection for Codex'),
    { target: { value: 'vision-conn' } },
  );
  fireEvent.click(
    within(codexRow).getByRole('button', {
      name: 'Apply DeepSeek Proxy to Codex',
    }),
  );
  const applyDialog = await screen.findByRole('dialog', {
    name: 'Apply DeepSeek Proxy to Codex',
  });
  await waitFor(() =>
    expect(
      within(applyDialog).getByRole('checkbox', { name: 'Accepts images' }),
    ).toBeChecked(),
  );
  fireEvent.change(within(applyDialog).getByLabelText('Default model'), {
    target: { value: 'brand-new-vision' },
  });
  const applyCheckbox = within(applyDialog).getByRole('checkbox', {
    name: 'Accepts images',
  });
  expect(applyCheckbox).not.toBeChecked();
  fireEvent.click(applyCheckbox);
  expect(applyCheckbox).toBeChecked();
  fireEvent.click(within(applyDialog).getByRole('button', { name: 'Apply' }));
  await waitFor(() =>
    expect(appliedBody).toEqual({
      harness: 'codex',
      model: 'brand-new-vision',
      acceptsImages: true,
    }),
  );
});
