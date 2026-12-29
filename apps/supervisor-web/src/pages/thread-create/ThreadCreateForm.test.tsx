import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { MemoryRouter } from 'react-router-dom';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { ThreadCreateForm } from './ThreadCreateForm';
import { takeAutoApprovalNote } from '../../lib/autoApproval';
import { setLocale } from '@pockymoe/thread-ui/i18n';
const api = vi.hoisted(() => ({ createInWorktree: vi.fn(), create: vi.fn(), agents: vi.fn(), models: vi.fn(), install: vi.fn(), backends: vi.fn(), workspaces: vi.fn(), catalog: vi.fn(), harness: vi.fn() }));
vi.mock('../../lib/api', async original => ({
  ...(await original<typeof import('../../lib/api')>()), createThread: api.create, createThreadInWorktree: api.createInWorktree,
  fetchAgentBackendAgents: api.agents, fetchAgentBackendModelsFor: api.models,
  fetchAgentBackendModels: api.models, installOrUpdateAgentBackend: api.install,
  fetchAgentBackends: api.backends, fetchWorkspaces: api.workspaces,
  fetchAgentHarnessCatalog: api.catalog, postThreadHarnessAction: api.harness,
  relayModeActive: () => relay.on, fetchRelayAccess: relay.access,
}));
vi.mock('../../components/HarnessSignInDialog', () => ({
  HarnessSignInDialog: ({ agentId, name, deviceId, onClose }: { agentId: string; name: string; deviceId: string | null; onClose: () => void }) => (
    <div role="dialog" aria-label={`Sign in to ${name}`} data-agent={agentId} data-device={String(deviceId)}><button type="button" onClick={onClose}>Close sign-in</button></div>
  ),
}));
vi.mock('../../components/HarnessSignInDialog', () => ({
  HarnessSignInDialog: ({ agentId, name, deviceId, onClose }: { agentId: string; name: string; deviceId: string | null; onClose: () => void }) => (
    <div role="dialog" aria-label={`Sign in to ${name}`} data-agent={agentId} data-device={String(deviceId)}><button type="button" onClick={onClose}>Close sign-in</button></div>
  ),
}));
vi.mock('../../components/AppShellNavContext', () => ({ useAppShellNav: () => ({ defaultBackend: 'acp' }) }));
const host = vi.hoisted(() => ({ scoped: false }));
const relay = vi.hoisted(() => ({ on: false, access: vi.fn() }));
vi.mock('../../lib/relayRoutes', async original => ({ ...(await original<typeof import('../../lib/relayRoutes')>()), currentRelayDeviceIdFromPath: () => (relay.on ? 'dev' : null) }));
vi.mock('../../lib/hostCapabilities', () => ({ useHostScope: () => host.scoped ? { kind:'treerAgent' } : null }));
// jsdom has none; the effort slider measures itself.
vi.stubGlobal('ResizeObserver', class { observe() {} unobserve() {} disconnect() {} });
let installed: boolean;
const agent = (ready: boolean) => ({ id: 'codex', model: 'codex', displayName: 'OpenAI Codex', isDefault: true, selectionKind: 'agent', acpAgent: { availability: ready ? 'ready' : 'adapter_missing', serverCommand: 'codex-acp', installCommand: 'npm install fixture', statusMessage: 'Ready' } });
beforeEach(() => {
  vi.resetAllMocks(); setLocale('en', false); installed = false; host.scoped = false; relay.on = false;
  api.workspaces.mockResolvedValue([{ id: 'workspace-a', name: 'Project A', absPath: '/project-a' }]);
  api.backends.mockResolvedValue([{ provider: 'acp', displayName: 'ACP', enabled: true, capabilities: { sessions: { resume: true }, turns: { start: true } }, installation: { installed: true } }]);
  api.agents.mockImplementation(async () => [agent(installed)]);
  api.models.mockResolvedValue([{ id: 'model-a', model: 'model-a', displayName: 'Model A', isDefault: true, supportedReasoningEfforts: [], defaultReasoningEffort: null }]);
  api.install.mockImplementation(async () => { installed = true; });
  api.create.mockResolvedValue({ id: 'created-thread' });
});
const chip = (name: string) => screen.findByRole('combobox', { name });
/** Pick an option of a button in the row of options. */
async function choose(name: string, option: string | RegExp) {
  fireEvent.click(await chip(name));
  fireEvent.click(await screen.findByRole('option', { name: option }));
}
const notice = () => screen.findByTestId('thread-create-agent-notice');
function mount() {
  const onCreated = vi.fn();
  render(<MemoryRouter><ThreadCreateForm initialTitle="Keep my title" onCreated={onCreated} /></MemoryRouter>);
  return onCreated;
}
it('asks before installing a missing adapter and continues the original creation after success', async () => {
  const created = mount();
  const create = await screen.findByRole('button', { name: /New thread/i });
  await waitFor(() => expect(create).toBeEnabled());
  expect(api.install).not.toHaveBeenCalled(); expect(api.models).not.toHaveBeenCalled();
  fireEvent.click(create);
  const dialog = await screen.findByRole('dialog');
  expect(dialog).toHaveTextContent('OpenAI Codex is installed');
  expect(api.create).not.toHaveBeenCalled(); expect(api.install).not.toHaveBeenCalled();
  fireEvent.click(screen.getByRole('button', { name: 'Install adapter' }));
  await waitFor(() => expect(created).toHaveBeenCalledWith({ id: 'created-thread' }));
  expect(api.install).toHaveBeenCalledTimes(1);
  expect(api.install).toHaveBeenCalledWith('acp', 'install', 'codex');
  expect(api.create).toHaveBeenCalledWith(expect.objectContaining({ workspaceId: 'workspace-a', agentId: 'codex', model: 'model-a', title: 'Keep my title', approvalMode: 'yolo' }));
});
it('cancel leaves the adapter untouched; failed installation keeps the form and can be retried', async () => {
  const created = mount(); const create = await screen.findByRole('button', { name: /New thread/i });
  await waitFor(() => expect(create).toBeEnabled()); fireEvent.click(create);
  fireEvent.click(screen.getByRole('button', { name: 'Cancel' }));
  expect(api.install).not.toHaveBeenCalled(); expect(api.create).not.toHaveBeenCalled();
  api.install.mockRejectedValueOnce(new Error('Network interrupted'));
  fireEvent.click(create); fireEvent.click(screen.getByRole('button', { name: 'Install adapter' }));
  expect(await screen.findByRole('alert')).toHaveTextContent('Network interrupted');
  expect(api.create).not.toHaveBeenCalled();
  expect(screen.getByLabelText('Title')).toHaveValue('Keep my title');
  fireEvent.click(screen.getByRole('button', { name: 'Retry installation' }));
  await waitFor(() => expect(created).toHaveBeenCalledTimes(1));
  expect(api.install).toHaveBeenCalledTimes(2);
});
it('starts with full access, says so, and asks first only when chosen for this thread', async () => {
  installed = true; const created = mount();
  const create = await screen.findByRole('button', { name: /New thread/i });
  await waitFor(() => expect(create).toBeEnabled());
  fireEvent.click(screen.getByRole('button', { name: 'Permissions: Full access' }));
  expect(screen.getByRole('menuitemradio', { name: /Full access/ })).toBeChecked();
  expect(screen.getByText('Edits files and runs commands without asking')).toBeInTheDocument();
  expect(screen.getByText(/asks before network access/)).toBeInTheDocument();
  fireEvent.click(screen.getByRole('menuitemradio', { name: /Ask first/ }));
  expect(screen.queryByRole('menu')).toBeNull();
  expect(screen.getByRole('button', { name: 'Permissions: Ask first' })).toBeInTheDocument();
  fireEvent.click(create);
  await waitFor(() => expect(created).toHaveBeenCalledTimes(1));
  expect(api.create).toHaveBeenCalledWith(expect.objectContaining({ approvalMode: 'guarded' }));
});
it('offers automatic approval where the model has it, and asks first when the thread cannot have it after all', async () => {
  installed = true; mount();
  const model = { id: 'model-a', model: 'model-a', displayName: 'Model A', isDefault: true, supportedReasoningEfforts: [], defaultReasoningEffort: null };
  api.models.mockResolvedValue([{ ...model, autoApproval: true }, { ...model, id: 'model-b', model: 'model-b', displayName: 'Model B', isDefault: false, autoApproval: false }]);
  api.create.mockResolvedValue({ id: 'created-thread', approvalMode: 'guarded' });
  const create = await screen.findByRole('button', { name: /New thread/i });
  await waitFor(() => expect(create).toBeEnabled());
  fireEvent.click(screen.getByRole('button', { name: 'Permissions: Full access' }));
  fireEvent.click(await screen.findByRole('menuitemradio', { name: /Auto-approve/ }));
  expect(screen.getByRole('button', { name: 'Permissions: Auto-approve' })).toBeInTheDocument();
  fireEvent.click(create);
  await waitFor(() => expect(api.create).toHaveBeenCalledWith(expect.objectContaining({ approvalMode: 'auto' })));
  await waitFor(() => expect(takeAutoApprovalNote('created-thread')).toBe(true));
});
it('a device that reports nothing about automatic approval is not offered it', async () => {
  installed = true; mount();
  const create = await screen.findByRole('button', { name: /New thread/i });
  await waitFor(() => expect(create).toBeEnabled());
  fireEvent.click(screen.getByRole('button', { name: 'Permissions: Full access' }));
  expect(screen.getAllByRole('menuitemradio')).toHaveLength(2);
});
it('a ready adapter creates directly without prompting or reinstalling', async () => {
  installed = true; const created = mount();
  const create = await screen.findByRole('button', { name: /New thread/i });
  await waitFor(() => expect(create).toBeEnabled()); fireEvent.click(create);
  await waitFor(() => expect(created).toHaveBeenCalledTimes(1));
  expect(api.install).not.toHaveBeenCalled(); expect(screen.queryByRole('dialog')).toBeNull();
});
it('does not create a thread after navigating away during installation', async () => {
  let resolve!: () => void;
  api.install.mockImplementation(() => new Promise<void>(r => { resolve = r; }));
  const onCreated = vi.fn(); const view = render(<MemoryRouter><ThreadCreateForm onCreated={onCreated} /></MemoryRouter>);
  const create = await screen.findByRole('button', { name: /New thread/i });
  await waitFor(() => expect(create).toBeEnabled()); fireEvent.click(create);
  fireEvent.click(screen.getByRole('button', { name: 'Install adapter' }));
  view.unmount(); await act(async () => resolve());
  expect(api.create).not.toHaveBeenCalled(); expect(onCreated).not.toHaveBeenCalled();
});
it('keeps a created DSH thread when its run mode fails and retries only the mode', async () => {
  api.agents.mockResolvedValue([{ ...agent(true), id: 'deepseek', model: 'deepseek', displayName: 'DeepSeek Harness' }]);
  api.catalog.mockResolvedValue({ runModes: [{ id: 'plan', name: 'Plan', description: null, isDefault: true, broken: null }] });
  api.harness.mockRejectedValueOnce(new Error('DSH is restarting')).mockResolvedValueOnce({});
  const created = mount();
  await waitFor(() => expect(api.catalog).toHaveBeenCalled());
  const create = await screen.findByRole('button', { name: /New thread/i });
  await waitFor(() => expect(create).toBeEnabled()); fireEvent.click(create);
  expect(await screen.findByRole('alert')).toHaveTextContent('run mode was not applied: DSH is restarting');
  expect(created).not.toHaveBeenCalled();
  fireEvent.click(screen.getByRole('button', { name: 'Retry run mode' }));
  await waitFor(() => expect(created).toHaveBeenCalledWith({ id: 'created-thread' }));
  expect(api.create).toHaveBeenCalledTimes(1);
  expect(api.harness).toHaveBeenCalledTimes(2);
  expect(api.harness).toHaveBeenLastCalledWith('created-thread', { kind: 'selectRunMode', id: 'plan' });
});

it('creates a scoped thread in the same page and hides runtime administration', async () => {
  host.scoped = true; installed = true;
  api.backends.mockResolvedValue([{ provider: 'acp', displayName: 'ACP', enabled: true, capabilities: { sessions: { resume: true }, turns: { start: true } }, installation: { installed: true, updateCommand:'fixture update' } }]);
  const created = mount();
  const create = await screen.findByRole('button', { name: /New thread/i });
  await waitFor(() => expect(create).toBeEnabled());
  expect(screen.queryByRole('button', { name: /Update ACP/i })).toBeNull();
  fireEvent.click(create);
  await waitFor(() => expect(created).toHaveBeenCalledWith({ id:'created-thread' }));
  expect(api.install).not.toHaveBeenCalled(); expect(api.harness).not.toHaveBeenCalled();
});
it('does not offer denied adapter installation in a scoped form', async () => {
  host.scoped = true; mount();
  const create = await screen.findByRole('button', { name: /New thread/i });
  await waitFor(() => expect(api.agents).toHaveBeenCalled());
  expect(create).toBeDisabled(); expect(screen.queryByRole('button',{name:'Install adapter'})).toBeNull();
  expect(api.install).not.toHaveBeenCalled();
});

// A runtime where Codex and Claude run natively by default lists `harnessProtocol`.
const nativeEntry = (id: string, displayName: string, availability = 'ready') =>
  ({ id, model: id, displayName, isDefault: id === 'codex', selectionKind: 'agent', acpAgent: { transport: 'native', harnessProtocol: 'native', availability, baseCommand: id, statusMessage: 'Ready' } });
const acpEntry = (id: string, displayName: string, availability = 'ready', base?: string) =>
  ({ id, model: id, displayName, isDefault: false, selectionKind: 'agent', acpAgent: { transport: 'adapter', harnessProtocol: 'acp', availability, serverCommand: `${id}-acp`, installCommand: 'npm install fixture', statusMessage: 'Ready', ...(base ? { baseAgentId: base } : {}) } });
function protocolAgents(claude = 'ready', acpCodex = 'ready') {
  api.agents.mockResolvedValue([
    nativeEntry('codex', 'Codex'), nativeEntry('claude', 'Claude Code', claude),
    acpEntry('acp:codex', 'Codex', acpCodex, 'codex'), acpEntry('acp:claude', 'Claude Code', 'ready', 'claude'), acpEntry('opencode', 'OpenCode'),
  ]);
}
it('lists native Codex and Claude first and the ACP agents under a heading', async () => {
  protocolAgents();
  const created = mount();
  const picker = await chip('Agent');
  expect(picker).toHaveTextContent('Codex');
  // Only ACP to choose as the harness: no separate harness control.
  expect(screen.queryByRole('combobox', { name: 'Backend' })).toBeNull();
  await waitFor(() => expect(api.models).toHaveBeenCalledWith('acp', expect.objectContaining({ agentId: 'codex' })));
  fireEvent.click(picker);
  const list = await screen.findByRole('listbox');
  expect(within(list).getAllByRole('option').map(option => option.querySelector('.new-thread-option-name')?.textContent)).toEqual(['Codex', 'Claude Code', 'OpenCode']);
  expect(within(list).getAllByRole('presentation').map(heading => heading.textContent)).toEqual(['ACP agent']);
  fireEvent.click(within(list).getByRole('option', { name: 'Claude Code' }));
  await waitFor(() => expect(api.models).toHaveBeenCalledWith('acp', expect.objectContaining({ agentId: 'claude' })));
  const create = screen.getByRole('button', { name: /New thread/i });
  await waitFor(() => expect(create).toBeEnabled()); fireEvent.click(create);
  await waitFor(() => expect(created).toHaveBeenCalledTimes(1));
  expect(api.create).toHaveBeenCalledWith(expect.objectContaining({ provider: 'acp', agentId: 'claude' }));
});
it('offers only the agent list when the single-agent backends are the same agents', async () => {
  // The default device enables OpenAI Codex, Claude Agent and OpenCode beside ACP.
  api.backends.mockResolvedValue(['codex', 'claude', 'opencode', 'acp'].map(provider => ({ provider, displayName: provider, enabled: true, capabilities: { sessions: { resume: true }, turns: { start: true } }, installation: { installed: true }, status: {} })));
  protocolAgents();
  const created = mount();
  expect(await chip('Agent')).toHaveTextContent('Codex');
  expect(screen.queryByRole('combobox', { name: 'Backend' })).toBeNull();
  const create = screen.getByRole('button', { name: /New thread/i });
  await waitFor(() => expect(create).toBeEnabled()); fireEvent.click(create);
  await waitFor(() => expect(created).toHaveBeenCalledTimes(1));
  expect(api.create).toHaveBeenCalledWith(expect.objectContaining({ provider: 'acp', agentId: 'codex' }));
});
it('creates native Codex by default and says why a native agent without its CLI cannot start', async () => {
  protocolAgents('base_missing');
  const created = mount();
  await waitFor(() => expect(api.models).toHaveBeenCalled());
  const modelCalls = api.models.mock.calls.length;
  await choose('Agent', /Claude Code Not installed/);
  expect(screen.getByRole('button', { name: /New thread/i })).toBeDisabled();
  expect(api.models).toHaveBeenCalledTimes(modelCalls);
  // In words beside the options, not only a grey button.
  expect(await notice()).toHaveTextContent('Claude Code cannot start yet: claude is not installed on this device.');
  await choose('Agent', 'Codex');
  expect(screen.queryByTestId('thread-create-agent-notice')).toBeNull();
  const create = screen.getByRole('button', { name: /New thread/i });
  await waitFor(() => expect(create).toBeEnabled()); fireEvent.click(create);
  await waitFor(() => expect(created).toHaveBeenCalledTimes(1));
  expect(api.create).toHaveBeenCalledWith(expect.objectContaining({ agentId: 'codex' }));
  expect(api.install).not.toHaveBeenCalled();
});
it('still asks to install an adapter on an ACP-only device', async () => {
  api.agents.mockResolvedValue([acpEntry('acp:codex', 'Codex', 'adapter_missing', 'codex'), acpEntry('opencode', 'OpenCode')]);
  mount();
  await choose('Agent', /ACP · Codex/);
  expect(await notice()).toHaveTextContent('ACP · Codex still needs its adapter.');
  expect(within(await notice()).getByRole('button', { name: 'Install adapter' })).toBeEnabled();
  const create = screen.getByRole('button', { name: /New thread/i });
  await waitFor(() => expect(create).toBeEnabled()); fireEvent.click(create);
  expect(await screen.findByRole('dialog')).toBeVisible();
  expect(api.create).not.toHaveBeenCalled();
});
it('creates a thread in its own worktree with a branch and base, retried with the same request id', async () => {
  installed = true;
  api.createInWorktree.mockRejectedValueOnce(new Error('network blip'))
    .mockResolvedValueOnce({ thread: { id: 'worktree-thread' }, worktree: { path: '/project-a.worktrees/keep-my-title', branch: 'feature/x' }, setup: { completed: true, output: [] }, created: true });
  const created = mount();
  const create = await screen.findByRole('button', { name: /New thread/i });
  await waitFor(() => expect(create).toBeEnabled());
  // Which branch it starts from is asked only for a new worktree.
  expect(screen.queryByLabelText('New branch')).toBeNull(); expect(screen.queryByLabelText('From')).toBeNull();
  await choose('Where it works', /New worktree/);
  // Where it goes, from the title, before anything is created.
  expect(document.querySelector('form')!.textContent).toContain('/project-a.worktrees/keep-my-title');
  expect(screen.getByLabelText('New branch')).toHaveAttribute('placeholder', 'agent/keep-my-title');
  fireEvent.change(screen.getByLabelText('New branch'), { target: { value: 'feature/x' } });
  fireEvent.change(screen.getByLabelText('From'), { target: { value: 'main~1' } });
  fireEvent.click(create);
  expect(await screen.findByRole('alert')).toHaveTextContent('network blip');
  fireEvent.click(create);
  await waitFor(() => expect(created).toHaveBeenCalledWith({ id: 'worktree-thread' }));
  expect(api.create).not.toHaveBeenCalled();
  const [first, second] = api.createInWorktree.mock.calls;
  expect(first![0]).toEqual(expect.objectContaining({ workspaceId: 'workspace-a', model: 'model-a', title: 'Keep my title' }));
  expect(first![1]).toEqual({ branch: 'feature/x', base: 'main~1', clientRequestId: expect.any(String) });
  expect(second![1].clientRequestId).toBe(first![1].clientRequestId);
});

it('keeps a worktree thread whose setup failed, says why and opens it on request', async () => {
  installed = true;
  api.createInWorktree.mockResolvedValue({ thread: { id: 'worktree-thread' }, worktree: { path: '/p.worktrees/x', branch: 'agent/x' }, setup: { completed: false, error: 'Setup command 1 failed (exit status: 4)', output: ['npm ERR! missing'] }, created: true });
  const created = mount();
  const create = await screen.findByRole('button', { name: /New thread/i });
  await waitFor(() => expect(create).toBeEnabled());
  await choose('Where it works', /New worktree/);
  fireEvent.click(create);
  expect(await screen.findByRole('alert')).toHaveTextContent('The worktree is ready but the repository setup failed');
  expect(created).not.toHaveBeenCalled();
  fireEvent.click(screen.getByRole('button', { name: 'Open thread' }));
  await waitFor(() => expect(created).toHaveBeenCalledWith({ id: 'worktree-thread' }));
  expect(api.createInWorktree).toHaveBeenCalledTimes(1);
});

it('offers no worktree to a host-scoped form', async () => {
  host.scoped = true; installed = true; mount();
  await screen.findByRole('button', { name: /New thread/i });
  await chip('Agent');
  expect(screen.queryByRole('combobox', { name: 'Where it works' })).toBeNull();
});
it('marks an agent that needs a sign-in, says how, and opens the sign-in window', async () => {
  const signInMessage = 'Sign-in required: GitHub Copilot CLI is not signed in. To use it, run `copilot login --device-code` in a terminal on this machine, then try again.';
  const signedOut = [
    agent(true),
    { ...agent(true), id: 'copilot', model: 'copilot', displayName: 'GitHub Copilot CLI', isDefault: false, acpAgent: { ...agent(true).acpAgent, transport: 'native', serverCommand: 'copilot --acp', connectionStatus: 'sign_in_required', signInCommand: 'copilot login --device-code', statusMessage: signInMessage } },
    { ...agent(true), id: 'gemini', model: 'gemini', displayName: 'Gemini CLI', isDefault: false, acpAgent: { ...agent(true).acpAgent, transport: 'native', serverCommand: 'gemini --acp', connectionStatus: 'sign_in_required', signInCommand: null, statusMessage: 'Sign-in required: Gemini CLI is not signed in.' } },
  ];
  api.agents.mockResolvedValue(signedOut);
  mount();
  await choose('Agent', /Gemini CLI Sign-in needed/);
  // Without a sign-in command there is no button, only how to do it.
  expect(await notice()).toHaveTextContent("Gemini CLI is not signed in.Sign in with the agent's own command-line tool on this device, then try again.");
  expect(screen.queryByRole('button', { name: /^Sign in to / })).toBeNull();
  await choose('Agent', /GitHub Copilot CLI Sign-in needed/);
  expect(await notice()).toHaveTextContent('GitHub Copilot CLI is not signed in.');
  const agentsBefore = api.agents.mock.calls.length;
  fireEvent.click(screen.getByRole('button', { name: 'Sign in to GitHub Copilot CLI' }));
  const window = await screen.findByRole('dialog', { name: 'Sign in to GitHub Copilot CLI' });
  expect(window).toHaveAttribute('data-agent', 'copilot');
  expect(window).toHaveAttribute('data-device', 'null');
  fireEvent.click(within(window).getByRole('button', { name: 'Close sign-in' }));
  // Closing the window shows the refreshed state.
  await waitFor(() => expect(api.agents.mock.calls.length).toBeGreaterThan(agentsBefore));
  expect(screen.queryByRole('dialog', { name: /Sign in to/ })).toBeNull();
});
it('a scoped agent interface explains the sign-in but cannot open a terminal', async () => {
  host.scoped = true;
  api.agents.mockResolvedValue([agent(true), { ...agent(true), id: 'copilot', model: 'copilot', displayName: 'GitHub Copilot CLI', isDefault: false, acpAgent: { ...agent(true).acpAgent, connectionStatus: 'sign_in_required', signInCommand: 'copilot login --device-code', statusMessage: 'Sign-in required: x' } }]);
  mount();
  await choose('Agent', /GitHub Copilot CLI/);
  expect(await notice()).toHaveTextContent('Run copilot login --device-code in a terminal on this device to sign in, then try again.');
  expect(screen.queryByRole('button', { name: /^Sign in to / })).toBeNull();
});
describe('a recipient with their own sign-ins (docs/device-profiles.md#launching)', () => {
  it('sees neither Cursor and Copilot nor the native runtimes', async () => {
    const { profileHarnessShown } = await import('./ThreadCreateForm');
    const entry = (model: string, extra: object = {}) => ({ id: model, model, acpAgent: { harnessProtocol: 'acp', ...extra } }) as never;
    expect(profileHarnessShown(entry('acp:codex', { baseAgentId: 'codex' }))).toBe(true);
    expect(profileHarnessShown(entry('claude'))).toBe(true);
    expect(profileHarnessShown(entry('cursor'))).toBe(false);
    expect(profileHarnessShown(entry('acp:copilot', { baseAgentId: 'copilot' }))).toBe(false);
    expect(profileHarnessShown(entry('codex', { harnessProtocol: 'native' }))).toBe(false);
  });
});

it('draws no harness until it knows who reads the form, then hides what a holder cannot use', async () => {
  relay.on = true;
  let answer!: (access: object) => void;
  relay.access.mockImplementation(() => new Promise(resolve => { answer = resolve; }));
  installed = true;
  api.agents.mockImplementation(async () => [agent(true), { ...agent(true), id: 'cursor', model: 'cursor', displayName: 'Cursor', isDefault: false }]);
  mount();
  expect(await screen.findByTestId('thread-create-agents-loading')).toBeInTheDocument();
  expect(screen.queryByRole('combobox', { name: 'Agent' })).toBeNull();
  await act(async () => { answer({ kind: 'shared', ownProfile: true, threadAccess: 'control', workspaceAccess: 'write', shareId: null, workspaceId: null }); });
  fireEvent.click(await chip('Agent'));
  expect((await screen.findAllByRole('option')).map(option => option.textContent)).toEqual([expect.stringContaining('OpenAI Codex')]);
  expect(screen.queryByTestId('thread-create-agents-loading')).toBeNull();
});
it('says that a signed-in agent returned no models, and reads them again', async () => {
  installed = true; api.models.mockResolvedValue([]); mount();
  expect(await notice()).toHaveTextContent('OpenAI Codex returned no models.');
  expect(screen.getByRole('button', { name: /New thread/i })).toBeDisabled();
  api.models.mockResolvedValue([{ id: 'model-a', model: 'model-a', displayName: 'Model A', isDefault: true, supportedReasoningEfforts: [], defaultReasoningEffort: null }]);
  fireEvent.click(within(await notice()).getByRole('button', { name: 'Retry' }));
  await waitFor(() => expect(screen.getByRole('button', { name: /New thread/i })).toBeEnabled());
  expect(screen.queryByTestId('thread-create-agent-notice')).toBeNull();
});
it('shows the default agent with what it needs when none can start', async () => {
  protocolAgents('base_missing', 'base_missing');
  api.agents.mockResolvedValue([nativeEntry('codex', 'Codex', 'base_missing'), nativeEntry('claude', 'Claude Code', 'base_missing')]);
  mount();
  expect(await notice()).toHaveTextContent('Codex cannot start yet: codex is not installed on this device.');
  expect(await chip('Agent')).toHaveTextContent('Codex');
});
it('picks a model and its effort in the composer\'s picker', async () => {
  installed = true;
  const efforts = ['low', 'high'].map(reasoningEffort => ({ reasoningEffort, description: '' }));
  api.models.mockResolvedValue([
    { id: 'a', model: 'model-a', displayName: 'Model A', isDefault: true, supportedReasoningEfforts: efforts, defaultReasoningEffort: 'low' },
    { id: 'b', model: 'model-b', displayName: 'Model B', isDefault: false, supportedReasoningEfforts: efforts, defaultReasoningEffort: 'high' },
  ]);
  const created = mount();
  const model = await screen.findByTestId('model-chip');
  await waitFor(() => expect(model).toHaveTextContent('Model A'));
  fireEvent.click(model);
  fireEvent.click(await screen.findByRole('menuitemradio', { name: /Model B/ }));
  // Esc closes the picker alone and returns to its button.
  fireEvent.keyDown(document.activeElement!, { key: 'Escape' });
  await waitFor(() => expect(screen.queryByRole('menu')).toBeNull());
  expect(model).toHaveFocus();
  fireEvent.click(screen.getByRole('button', { name: /New thread/i }));
  await waitFor(() => expect(created).toHaveBeenCalledTimes(1));
  expect(api.create).toHaveBeenCalledWith(expect.objectContaining({ model: 'model-b', reasoningEffort: 'high' }));
});
it('puts the title first and focused, and has no prompt box', async () => {
  installed = true; const onCreated = vi.fn(); render(<MemoryRouter><ThreadCreateForm onCreated={onCreated} /></MemoryRouter>);
  const title = screen.getByLabelText('Title');
  expect(title).toHaveFocus();
  expect(screen.getAllByRole('textbox')).toEqual([title]);
  // Writing starts while the device still answers.
  fireEvent.change(title, { target: { value: 'Fix it' } });
  const create = await screen.findByRole('button', { name: 'New thread' });
  await waitFor(() => expect(create).toBeEnabled());
  fireEvent.click(create);
  await waitFor(() => expect(onCreated).toHaveBeenCalled());
  expect(api.create).toHaveBeenCalledWith(expect.objectContaining({ title: 'Fix it' }));
});
