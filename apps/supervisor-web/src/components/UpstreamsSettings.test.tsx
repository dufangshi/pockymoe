import { changeControl, selectOptions } from '../test/formControls';
import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from '@testing-library/react';
import { beforeEach, expect, it, vi } from 'vitest';
import { MemoryRouter, useNavigate } from 'react-router-dom';
import { UpstreamsSettings } from './UpstreamsSettings';
import { markDeviceResourceCacheStale } from '../lib/useDeviceResource';
import { relayModeActive, request } from '../lib/api';
import { chooseSettingsDevice } from '../lib/settingsDevice';
vi.mock('../lib/api', () => ({
  request: vi.fn(),
  relayModeActive: vi.fn(),
  ApiError: class extends Error {},
}));
beforeEach(() => {
  vi.mocked(request).mockReset();
  vi.mocked(relayModeActive).mockReturnValue(false);
});
const catalog = {
  connections: [
    {
      id: 'work',
      name: 'Work API',
      protocol: 'openai_responses',
      baseUrl: 'https://work.test/v1',
      model: 'model-a',
      hasApiKey: true,
      revision: 'r1',
      local: true,
      sources: [],
    },
    {
      id: 'claude-only',
      name: 'Anthropic Direct',
      protocol: 'anthropic',
      baseUrl: 'https://anthropic.test',
      model: 'sonnet',
      hasApiKey: true,
      revision: 'r1',
      local: true,
      sources: [],
    },
  ],
  bindings: { codex: { connectionId: 'work', model: 'model-a' } },
  deviceId: 'a',
  catalogAvailable: true,
};
const inventory = [
  { id: 'codex', name: 'OpenAI Codex', base: { installed: true } },
  { id: 'claude', name: 'Claude Agent', base: { path: '/isolated/claude' } },
  {
    id: 'deepseek',
    name: 'DSH',
    base: { installed: false },
    adapter: { installed: true },
  },
  { id: 'gemini', name: 'Gemini CLI', base: null },
];
const options = (select: HTMLElement) =>
  selectOptions(select)
    .map((o) => o.textContent);

it('lists connections on their own and applies them per installed harness below', async () => {
  vi.mocked(relayModeActive).mockReturnValue(true);
  vi.mocked(request).mockImplementation(async (path) => {
    if (String(path).endsWith('/harnesses')) return inventory;
    if (String(path).endsWith('/management/connections')) return catalog;
    return { profiles: [], active: {}, backups: [] };
  });
  render(
    <MemoryRouter initialEntries={['/devices/a/workspaces']}>
      <UpstreamsSettings />
    </MemoryRouter>,
  );
  // Connections come first and carry no harness actions.
  const work = await screen.findByRole('listitem', { name: 'Work API' });
  expect(await within(work).findByText('OpenAI Codex')).toBeVisible();
  expect(within(work).queryByRole('button', { name: /apply/i })).toBeNull();
  expect(screen.queryByRole('group', { name: 'Choose harness' })).toBeNull();

  const harnesses = screen.getByRole('region', { name: 'Use in harnesses' });
  const codex = await within(harnesses).findByRole('listitem', {
    name: 'OpenAI Codex',
  });
  expect(within(codex).getByTestId('harness-current')).toHaveTextContent(
    'Work API · model-a',
  );
  expect(
    options(within(codex).getByLabelText('Connection for OpenAI Codex')),
  ).toEqual(['Choose a connection', 'Work API']);
  expect(
    within(codex).getByRole('button', {
      name: 'Reapply Work API to OpenAI Codex',
    }),
  ).toBeEnabled();
  const claude = within(harnesses).getByRole('listitem', {
    name: 'Claude Agent',
  });
  expect(
    options(within(claude).getByLabelText('Connection for Claude Agent')),
  ).toEqual(['Choose a connection', 'Anthropic Direct']);
  // Uninstalled harnesses stay out of the way until asked for.
  expect(within(harnesses).queryByRole('listitem', { name: 'DSH' })).toBeNull();
  fireEvent.click(screen.getByRole('checkbox', { name: 'Show uninstalled' }));
  const dsh = within(harnesses).getByRole('listitem', { name: 'DSH' });
  expect(within(dsh).getByText('Not installed')).toBeVisible();
  changeControl(within(dsh).getByLabelText('Connection for DSH'), {
    target: { value: 'claude-only' },
  });
  expect(
    within(dsh).getByRole('button', { name: 'Apply Anthropic Direct to DSH' }),
  ).toBeDisabled();
  // Native tools stay available per harness, but only load when opened.
  expect(request).not.toHaveBeenCalledWith(
    'relay/devices/a/api/management/upstreams',
    expect.anything(),
  );
  fireEvent.click(
    within(codex).getByRole('button', {
      name: 'OpenAI Codex native configuration',
    }),
  );
  expect(
    await within(codex).findByRole('button', { name: 'Import config' }),
  ).toBeVisible();
  expect(request).toHaveBeenCalledWith(
    'relay/devices/a/api/management/connections',
    expect.anything(),
  );
});

it('adds connections without any harness and when the harness inventory fails', async () => {
  let inventoryResult: () => Promise<unknown> = async () => [];
  let saved = false;
  const lab = { ...catalog.connections[1], id: 'new', name: 'Lab' };
  vi.mocked(request).mockImplementation(async (path, init) => {
    if (String(path).endsWith('/harnesses')) return inventoryResult();
    if (
      String(path).endsWith('/management/connections') &&
      init?.method === 'POST'
    ) {
      saved = true;
      return lab;
    }
    return {
      ...catalog,
      connections: saved ? [lab] : [],
      bindings: {},
    };
  });
  render(
    <MemoryRouter>
      <UpstreamsSettings />
    </MemoryRouter>,
  );
  expect(await screen.findByText(/No harnesses are installed/)).toBeVisible();
  expect(await screen.findByText(/No connections yet/)).toBeVisible();
  inventoryResult = async () => {
    throw new Error('offline');
  };
  fireEvent.click(screen.getByRole('button', { name: 'Refresh' }));
  const harnesses = screen.getByRole('region', { name: 'Use in harnesses' });
  expect(await within(harnesses).findByRole('alert')).toHaveTextContent(
    'Unable to check installed harnesses',
  );
  // The inventory failure is confined to the harness section.
  const add = screen.getByRole('button', { name: 'Add connection' });
  await waitFor(() => expect(add).toBeEnabled());
  fireEvent.click(add);
  const dialog = await screen.findByRole('dialog', { name: 'Add connection' });
  changeControl(within(dialog).getByLabelText('Name'), {
    target: { value: 'Lab' },
  });
  changeControl(within(dialog).getByLabelText('Base URL'), {
    target: { value: 'https://lab.test/v1' },
  });
  changeControl(within(dialog).getByLabelText('API key'), {
    target: { value: 'k' },
  });
  fireEvent.click(
    within(dialog).getByRole('button', { name: 'Save connection' }),
  );
  expect(await screen.findByRole('listitem', { name: 'Lab' })).toBeVisible();
  expect(
    vi
      .mocked(request)
      .mock.calls.some(([path]) => String(path).includes('/apply')),
  ).toBe(false);
});

it('ignores an old inventory response after switching devices', async () => {
  vi.mocked(relayModeActive).mockReturnValue(true);
  let resolveA!: (value: unknown) => void;
  vi.mocked(request).mockImplementation(async (path) => {
    if (
      String(path).includes('/devices/a/') &&
      String(path).endsWith('/harnesses')
    )
      return new Promise((resolve) => {
        resolveA = resolve;
      });
    if (String(path).endsWith('/harnesses'))
      return [
        { id: 'claude', name: 'Claude Agent', base: { installed: true } },
      ];
    return { ...catalog, connections: [], bindings: {} };
  });
  function View() {
    const navigate = useNavigate();
    return (
      <>
        <button onClick={() => navigate('/devices/b/workspaces')}>
          Device B
        </button>
        <UpstreamsSettings />
      </>
    );
  }
  render(
    <MemoryRouter initialEntries={['/devices/a/workspaces']}>
      <View />
    </MemoryRouter>,
  );
  await waitFor(() => expect(resolveA).toBeTypeOf('function'));
  fireEvent.click(screen.getByRole('button', { name: 'Device B' }));
  await screen.findByRole('listitem', { name: 'Claude Agent' });
  resolveA([{ id: 'codex', name: 'OpenAI Codex', base: { installed: true } }]);
  await waitFor(() =>
    expect(request).toHaveBeenCalledWith(
      'relay/devices/b/api/management/connections',
      expect.anything(),
    ),
  );
  expect(screen.queryByRole('listitem', { name: 'OpenAI Codex' })).toBeNull();
});

it('lists nothing on relay home until a device is chosen, then lists that device', async () => {
  vi.mocked(relayModeActive).mockReturnValue(true);
  vi.mocked(request).mockImplementation(async (path) => String(path).endsWith('/harnesses') ? [] : { ...catalog, connections: [], bindings: {} });
  localStorage.setItem('remote-codex-relay-device-id', 'remembered-device');
  try {
    const view = render(
      <MemoryRouter initialEntries={['/workspaces']}>
        <UpstreamsSettings />
      </MemoryRouter>,
    );
    // The settings window asks for the device above this panel (SettingsDeviceBar).
    expect(view.container).toBeEmptyDOMElement();
    expect(request).not.toHaveBeenCalled();
    act(() => chooseSettingsDevice('chosen'));
    await waitFor(() => expect(request).toHaveBeenCalledWith('relay/devices/chosen/api/management/harnesses', expect.anything()));
    expect(vi.mocked(request).mock.calls.every(([path]) => String(path).startsWith('relay/devices/chosen/'))).toBe(true);
  } finally {
    act(() => chooseSettingsDevice(null));
    localStorage.removeItem('remote-codex-relay-device-id');
  }
});

it('acts on the device its owner names, whatever the page', async () => {
  vi.mocked(relayModeActive).mockReturnValue(true);
  vi.mocked(request).mockImplementation(async (path) => String(path).endsWith('/harnesses') ? [] : { ...catalog, connections: [], bindings: {} });
  render(
    <MemoryRouter initialEntries={['/devices/a/workspaces']}>
      <UpstreamsSettings deviceId="named" />
    </MemoryRouter>,
  );
  await waitFor(() => expect(request).toHaveBeenCalledWith('relay/devices/named/api/management/harnesses', expect.anything()));
  expect(vi.mocked(request).mock.calls.every(([path]) => String(path).startsWith('relay/devices/named/'))).toBe(true);
});

it('offers a connection to every harness whose format its upstream serves', async () => {
  const served = {
    ...catalog,
    connections: [
      {
        ...catalog.connections[0],
        catalog: {
          checkedAt: '2026-10-19T00:00:00Z',
          protocols: ['openai_chat', 'openai_responses'],
          models: [{ id: 'model-a', name: 'Model A', contextWindow: 200192 }],
        },
      },
      catalog.connections[1],
    ],
  };
  vi.mocked(request).mockImplementation(async (path) => {
    if (String(path).endsWith('/harnesses')) return inventory;
    if (String(path).endsWith('/management/connections')) return served;
    return { profiles: [], active: {}, backups: [] };
  });
  render(
    <MemoryRouter initialEntries={['/devices/a/workspaces']}>
      <UpstreamsSettings />
    </MemoryRouter>,
  );
  const work = await screen.findByRole('listitem', { name: 'Work API' });
  // The line shortens the URL in the middle; its button carries the whole line.
  expect(
    within(work).getByRole('button', {
      name: 'Responses + Chat · work.test/v1 · model-a · Context window 200K',
    }),
  ).toBeVisible();
  fireEvent.click(screen.getByRole('checkbox', { name: 'Show uninstalled' }));
  const harnesses = screen.getByRole('region', { name: 'Use in harnesses' });
  const dsh = within(harnesses).getByRole('listitem', { name: 'DSH' });
  expect(options(within(dsh).getByLabelText('Connection for DSH'))).toEqual([
    'Choose a connection',
    'Work API',
    'Anthropic Direct',
  ]);
});

it('shows skeletons on first load and renders cached connections and harnesses immediately on remount', async () => {
  let resolveConnections!: (value: unknown) => void;
  let resolveHarnesses!: (value: unknown) => void;
  let calls = 0;
  vi.mocked(request).mockImplementation((path) => {
    calls += 1;
    if (calls <= 2) {
      return String(path).endsWith('/harnesses')
        ? Promise.resolve(inventory)
        : Promise.resolve(catalog);
    }
    return String(path).endsWith('/harnesses')
      ? new Promise((resolve) => { resolveHarnesses = resolve; })
      : new Promise((resolve) => { resolveConnections = resolve; });
  });

  const first = render(<MemoryRouter><UpstreamsSettings /></MemoryRouter>);
  expect(await screen.findByRole('listitem', { name: 'Work API' })).toBeVisible();
  expect(await screen.findByRole('listitem', { name: 'OpenAI Codex' })).toBeVisible();
  first.unmount();

  // Remounting after staleness hits cache synchronously while background refreshes stay pending.
  markDeviceResourceCacheStale();
  render(<MemoryRouter><UpstreamsSettings /></MemoryRouter>);
  expect(screen.queryByTestId('settings-skeleton')).toBeNull();
  expect(screen.getByRole('listitem', { name: 'Work API' })).toBeVisible();
  expect(screen.getByRole('listitem', { name: 'OpenAI Codex' })).toBeVisible();
  await act(async () => {
    resolveConnections(catalog);
    resolveHarnesses(inventory);
  });
});
