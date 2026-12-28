import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { MemoryRouter, Route, Routes, useLocation } from 'react-router-dom';
import { beforeEach, expect, it, vi } from 'vitest';
import { setLocale } from '@pockymoe/thread-ui/i18n';
import { clearDeviceResourceCache } from '../../lib/useDeviceResource';
import { CreateWindowsProvider, useCreateWindows } from './CreateWindows';
import { NewThreadRoute, NewWorkspaceRoute } from './CreateRoutes';

const api = vi.hoisted(() => ({
  portal: vi.fn(), workspaces: vi.fn(), backends: vi.fn(), agents: vi.fn(), models: vi.fn(), create: vi.fn(),
  createWorkspace: vi.fn(), settings: vi.fn(), access: vi.fn(),
}));
vi.mock('../../lib/api', async original => ({
  ...(await original<typeof import('../../lib/api')>()),
  relayModeActive: () => true,
  readSelectedRelayDeviceId: () => null,
  fetchRelayPortal: api.portal, fetchWorkspaces: api.workspaces, fetchAgentBackends: api.backends,
  fetchAgentBackendAgents: api.agents, fetchAgentBackendModelsFor: api.models, fetchAgentBackendModels: api.models,
  createThread: api.create, createWorkspace: api.createWorkspace, fetchWorkspaceSettings: api.settings, fetchRelayAccess: api.access,
}));
vi.mock('../../lib/hostCapabilities', () => ({ HostCapabilitiesProvider: ({ children }: { children: React.ReactNode }) => children, useHostScope: () => null }));
vi.mock('../HarnessSignInDialog', () => ({ HarnessSignInDialog: () => null }));

const agent = { id: 'codex', model: 'codex', displayName: 'Codex', isDefault: true, selectionKind: 'agent', acpAgent: { availability: 'ready', serverCommand: 'codex-acp', statusMessage: 'Ready' } };
const workspacesOf: Record<string, { id: string; label: string; absPath: string }[]> = {
  'dev-a': [{ id: 'wa', label: 'Alpha', absPath: '/home/me/alpha' }],
  'dev-b': [{ id: 'wb', label: 'Beta', absPath: '/home/me/beta' }],
};

beforeEach(() => {
  vi.resetAllMocks(); setLocale('en', false); clearDeviceResourceCache();
  api.portal.mockResolvedValue({
    user: { id: 'me' }, sharedWithMe: [], sharedByMe: [],
    devices: [
      { id: 'dev-a', ownerUserId: 'me', name: 'Laptop', connected: true },
      { id: 'dev-b', ownerUserId: 'me', name: 'Server', connected: true },
      { id: 'dev-c', ownerUserId: 'me', name: 'Old box', connected: false },
    ],
  });
  api.access.mockResolvedValue({ kind: 'owner' });
  api.workspaces.mockImplementation(async (device: string) => workspacesOf[device] ?? []);
  api.backends.mockResolvedValue([{ provider: 'acp', displayName: 'ACP', enabled: true, capabilities: { sessions: { resume: true }, turns: { start: true } }, installation: { installed: true } }]);
  api.agents.mockResolvedValue([agent]);
  api.models.mockResolvedValue([{ id: 'm', model: 'm', displayName: 'Model', isDefault: true, supportedReasoningEfforts: [], defaultReasoningEffort: null }]);
  api.create.mockResolvedValue({ id: 'new-thread' });
  api.settings.mockResolvedValue({ devHome: '/home/me/dev' });
});

function Where() { const location = useLocation(); return <output data-testid="where">{location.pathname}{location.search}</output>; }
function Opener() {
  const { openNewThread, openNewWorkspace } = useCreateWindows();
  return <>
    <button type="button" onClick={() => openNewThread({ workspaceId: 'wa' })}>open new thread</button>
    <button type="button" onClick={() => openNewWorkspace()}>open workspace window</button>
  </>;
}
function mount(path: string) {
  // The page's device is read from the address bar, as BrowserRouter keeps it.
  window.history.replaceState({}, '', path);
  return render(<MemoryRouter initialEntries={[path]}>
    <CreateWindowsProvider shellNav={{ defaultBackend: 'acp' } as never}>
      <Routes>
        <Route path="/devices/:relayDeviceId/threads/new" element={<NewThreadRoute />} />
        <Route path="/devices/:relayDeviceId/workspaces/new" element={<NewWorkspaceRoute />} />
        <Route path="*" element={<Opener />} />
      </Routes>
      <Where />
    </CreateWindowsProvider>
  </MemoryRouter>);
}
const windowNamed = (name: string) => screen.findByRole('dialog', { name: new RegExp(`^${name}$`, 'i') });

it('opens on the page device and workspace, switches device keeping the words, and lands on the thread there', async () => {
  mount('/devices/dev-a/threads');
  fireEvent.click(screen.getByRole('button', { name: 'open new thread' }));
  const dialog = await windowNamed('New thread');
  const prompt = await within(dialog).findByLabelText(/First prompt/);
  fireEvent.change(prompt, { target: { value: 'Fix the build' } });
  fireEvent.change(within(dialog).getByLabelText('Title'), { target: { value: 'Build' } });
  expect(within(dialog).getByRole('combobox', { name: 'Workspace' })).toHaveTextContent('Alpha');
  expect(api.workspaces).toHaveBeenCalledWith('dev-a');

  const picker = within(dialog).getByRole('combobox', { name: 'Device' });
  await waitFor(() => expect(picker).toBeEnabled());
  expect(picker).toHaveTextContent('Laptop');
  fireEvent.click(picker);
  const list = await screen.findByRole('listbox');
  // Offline: listed, greyed, with the reason.
  expect(within(list).getByRole('option', { name: /Old box/ })).toBeDisabled();
  expect(within(list).getByRole('option', { name: /Old box/ })).toHaveAccessibleDescription(/offline/i);
  fireEvent.click(within(list).getByRole('option', { name: /Server/ }));

  await waitFor(() => expect(api.workspaces).toHaveBeenCalledWith('dev-b'));
  expect(await within(dialog).findByRole('combobox', { name: 'Workspace' })).toHaveTextContent('Beta');
  expect(within(dialog).getByLabelText(/First prompt/)).toHaveValue('Fix the build');
  expect(within(dialog).getByLabelText('Title')).toHaveValue('Build');

  const create = within(dialog).getByRole('button', { name: 'Create and send' });
  await waitFor(() => expect(create).toBeEnabled());
  fireEvent.click(create);
  await waitFor(() => expect(api.create).toHaveBeenCalledWith(expect.objectContaining({ workspaceId: 'wb', title: 'Build' }), 'dev-b'));
  await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
  expect(screen.getByTestId('where')).toHaveTextContent('/devices/dev-b/threads/new-thread');
});

it('asks before closing over a prompt that was written', async () => {
  mount('/devices/dev-a/threads');
  fireEvent.click(screen.getByRole('button', { name: 'open new thread' }));
  const dialog = await windowNamed('New thread');
  fireEvent.change(await within(dialog).findByLabelText(/First prompt/), { target: { value: 'Half a thought' } });
  fireEvent.click(within(dialog).getByRole('button', { name: 'Cancel' }));
  const ask = await windowNamed('Close the new thread\\?');
  expect(ask).toHaveTextContent('The prompt you wrote will be lost.');
  fireEvent.click(within(ask).getByRole('button', { name: 'Cancel' }));
  await waitFor(() => expect(screen.queryByRole('dialog', { name: 'Close the new thread?' })).toBeNull());
  expect(screen.getByLabelText(/First prompt/)).toHaveValue('Half a thought');
  fireEvent.click(within(dialog).getByRole('button', { name: 'Cancel' }));
  fireEvent.click(within(await windowNamed('Close the new thread\\?')).getByRole('button', { name: 'Close' }));
  await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
});

it('a /threads/new link opens the window over the workspace page with its prompt, and leaves no history entry', async () => {
  mount('/devices/dev-a/threads/new?workspaceId=wa&title=PR%20%237&prompt=Why%3F');
  const dialog = await windowNamed('New thread');
  expect(screen.getByTestId('where')).toHaveTextContent('/devices/dev-a/threads?workspaceId=wa');
  expect(await within(dialog).findByLabelText(/First prompt/)).toHaveValue('Why?');
  expect(within(dialog).getByLabelText('Title')).toHaveValue('PR #7');
  fireEvent.click(within(dialog).getByRole('button', { name: 'Cancel' }));
  await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
  expect(screen.getByTestId('where')).toHaveTextContent('/devices/dev-a/threads?workspaceId=wa');
});

it('adds a workspace from the new-thread window, stacked, and selects it there', async () => {
  api.createWorkspace.mockResolvedValue({ id: 'w-new', label: 'gamma', absPath: '/home/me/dev/gamma' });
  mount('/devices/dev-a/threads');
  fireEvent.click(screen.getByRole('button', { name: 'open new thread' }));
  const dialog = await windowNamed('New thread');
  fireEvent.click(await within(dialog).findByRole('button', { name: 'Add workspace' }));
  const workspace = await windowNamed('Add a workspace');
  // Esc closes only the window on top.
  fireEvent.keyDown(within(workspace).getByLabelText('Folder name'), { key: 'Escape' });
  await waitFor(() => expect(screen.queryByRole('dialog', { name: 'Add a workspace' })).toBeNull());
  expect(screen.getByRole('dialog', { name: /new thread/i })).toBeInTheDocument();

  fireEvent.click(within(dialog).getByRole('button', { name: 'Add workspace' }));
  const again = await windowNamed('Add a workspace');
  fireEvent.change(within(again).getByLabelText('Folder name'), { target: { value: 'gamma' } });
  fireEvent.click(within(again).getByRole('button', { name: 'Create folder' }));
  await waitFor(() => expect(api.createWorkspace).toHaveBeenCalledWith({ absPath: '/home/me/dev/gamma', label: 'gamma' }, 'dev-a'));
  await waitFor(() => expect(screen.queryByRole('dialog', { name: 'Add a workspace' })).toBeNull());
  expect(within(screen.getByRole('dialog', { name: /new thread/i })).getByRole('combobox', { name: 'Workspace' })).toHaveTextContent('gamma');
});

it('the workspace window validates in place, and a link to it opens it over the workspaces', async () => {
  api.createWorkspace.mockRejectedValue(new Error('Folder exists'));
  mount('/devices/dev-a/workspaces/new');
  const dialog = await windowNamed('Add a workspace');
  expect(screen.getByTestId('where')).toHaveTextContent('/devices/dev-a/workspaces');
  expect(within(dialog).getByText('On Laptop', { exact: false })).toBeInTheDocument();
  fireEvent.click(within(dialog).getByRole('radio', { name: 'Existing path' }));
  const path = within(dialog).getByLabelText('Absolute path');
  fireEvent.change(path, { target: { value: 'relative/path' } });
  fireEvent.blur(path);
  expect(within(dialog).getByRole('alert')).toHaveTextContent(/absolute path/i);
  expect(path).toHaveAttribute('aria-invalid', 'true');
  fireEvent.change(path, { target: { value: '/srv/app' } });
  expect(within(dialog).queryByRole('alert')).toBeNull();
  await act(async () => { fireEvent.click(within(dialog).getByRole('button', { name: 'Add workspace' })); });
  // A refused save keeps the window, with the reason on a mark after the button.
  expect(api.createWorkspace).toHaveBeenCalledWith({ absPath: '/srv/app', label: 'app' }, 'dev-a');
  expect(await within(dialog).findByRole('button', { name: /why/i })).toBeInTheDocument();
});

it('a workspace added on its own opens that workspace\'s threads', async () => {
  api.createWorkspace.mockResolvedValue({ id: 'w-new', label: 'repo', absPath: '/home/me/dev/repo' });
  mount('/devices/dev-a/workspaces');
  fireEvent.click(screen.getByRole('button', { name: 'open workspace window' }));
  const dialog = await windowNamed('Add a workspace');
  fireEvent.click(within(dialog).getByRole('radio', { name: 'Git repository' }));
  fireEvent.change(within(dialog).getByLabelText('Repository URL'), { target: { value: 'https://github.com/o/repo.git' } });
  fireEvent.click(within(dialog).getByRole('button', { name: 'Clone repository' }));
  await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
  expect(api.createWorkspace).toHaveBeenCalledWith({ gitUrl: 'https://github.com/o/repo.git', label: 'repo' }, 'dev-a');
  expect(screen.getByTestId('where')).toHaveTextContent('/devices/dev-a/threads?workspaceId=w-new');
});

it('steps aside for Settings and comes back as it was', async () => {
  const page = (settingsOpen: boolean) => <MemoryRouter initialEntries={['/devices/dev-a/threads']}>
    <CreateWindowsProvider shellNav={{ defaultBackend: 'acp', deviceSettingsOpen: settingsOpen } as never}><Opener /></CreateWindowsProvider>
  </MemoryRouter>;
  window.history.replaceState({}, '', '/devices/dev-a/threads');
  const view = render(page(false));
  fireEvent.click(screen.getByRole('button', { name: 'open new thread' }));
  const dialog = await windowNamed('New thread');
  fireEvent.change(within(dialog).getByLabelText(/First prompt/), { target: { value: 'Half a thought' } });
  fireEvent.click(await within(dialog).findByRole('button', { name: 'Permissions: Full access' }));
  fireEvent.click(within(dialog).getByRole('menuitemradio', { name: /Ask first/ }));
  view.rerender(page(true));
  expect(screen.queryByRole('dialog')).toBeNull();
  view.rerender(page(false));
  const back = await windowNamed('New thread');
  expect(within(back).getByLabelText(/First prompt/)).toHaveValue('Half a thought');
  expect(await within(back).findByRole('button', { name: 'Permissions: Ask first' })).toBeInTheDocument();
  expect(within(back).getByRole('combobox', { name: 'Workspace' })).toHaveTextContent('Alpha');
});
