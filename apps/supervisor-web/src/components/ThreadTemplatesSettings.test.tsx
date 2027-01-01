import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { beforeEach, expect, it, vi } from 'vitest';
import { setLocale } from '@pockymoe/thread-ui/i18n';
import { confirmAsync } from '@pockymoe/thread-ui';
import { request, fetchAgentBackendAgents } from '../lib/api';
import { clearDeviceResourceCache } from '../lib/useDeviceResource';
import { changeControl, selectOptions } from '../test/formControls';
import { ThreadTemplatesSettings } from './ThreadTemplatesSettings';

vi.mock('@pockymoe/thread-ui', async original => ({ ...await original<typeof import('@pockymoe/thread-ui')>(), confirmAsync: vi.fn() }));
vi.mock('../lib/api', async original => ({ ...await original<typeof import('../lib/api')>(), request: vi.fn(), fetchAgentBackendAgents: vi.fn() }));
vi.mock('./SettingsDeviceBar', async original => ({
  ...await original<typeof import('./SettingsDeviceBar')>(),
  usePortalDevices: () => ({ data: [
    { id: 'here', name: 'Local', owned: true, connected: true },
    { id: 'away', name: 'Laptop', owned: true, connected: true },
    { id: 'other', name: 'Shared', owned: false, connected: true },
  ] }),
}));

const item = { provider: 'acp', name: 'Research', description: 'Read papers', agentId: 'deepseek', model: 'papers', reasoningEffort: 'high', runMode: 'plugin:notes' };
const path = 'api/management/thread-templates';

const posts = () => vi.mocked(request).mock.calls.filter(([, init]) => init?.method === 'POST').map(([, init]) => JSON.parse(String(init?.body)));

beforeEach(() => {
  setLocale('en', false);
  clearDeviceResourceCache();
  vi.resetAllMocks();
});

it('saves a template on a device from before preset prompts with the selected model effort and registered plugin mode', async () => {
  vi.mocked(fetchAgentBackendAgents).mockResolvedValue([{ model: 'deepseek', displayName: 'DSH' }] as never);
  vi.mocked(request).mockImplementation(async url => String(url).includes('/options?') ? {
    models: [{ id: 'p', model: 'papers', displayName: 'Papers', supportedReasoningEfforts: [{ reasoningEffort: 'high' }] }],
    modes: [{ id: 'plugin:notes', name: 'Notes' }, { id: 'missing', broken: 'missing plugin' }],
  } : { templates: [] });
  render(<ThreadTemplatesSettings deviceId="here" />);
  const add = screen.getByRole('button', { name: 'New template' });
  await waitFor(() => expect(add).toBeEnabled());
  fireEvent.click(add);
  fireEvent.change(screen.getByLabelText('Template name'), { target: { value: item.name } });
  fireEvent.change(screen.getByLabelText('One-line description'), { target: { value: item.description } });
  const agent = screen.getByRole('combobox', { name: 'Harness' });
  await waitFor(() => expect(agent).toBeEnabled());
  changeControl(agent, { target: { value: item.agentId } });
  changeControl(await screen.findByRole('combobox', { name: 'Model' }), { target: { value: item.model } });
  changeControl(screen.getByRole('combobox', { name: /reasoning effort/i }), { target: { value: 'high' } });
  const modes = screen.getByRole('combobox', { name: /run mode/i });
  expect(selectOptions(modes).find(option => option.dataset.value === 'missing')).toBeDisabled();
  changeControl(modes, { target: { value: 'plugin:notes' } });
  fireEvent.click(screen.getByRole('button', { name: 'Save' }));
  await waitFor(() => expect(request).toHaveBeenCalledWith(path, expect.objectContaining({ method: 'POST' }), { deviceId: 'here' }));
  const post = vi.mocked(request).mock.calls.find(([, init]) => init?.method === 'POST');
  expect(JSON.parse(String(post?.[1]?.body))).toEqual({ action: 'create', template: item });

});

it('confirms a same-name replacement on a device that cannot tell copies apart', async () => {
  const previous = { ...item, description: 'Original' };
  vi.mocked(request).mockImplementation(async (_url, _init, target) => ({ templates: [target?.deviceId === 'here' ? previous : item], modelNames: { papers: 'Papers Pro' } }));
  render(<ThreadTemplatesSettings deviceId="here" />);
  await screen.findByText('Original');
  expect(screen.getByText(/Papers Pro/)).toBeVisible();
  expect(request).toHaveBeenCalledTimes(1);
  const source = screen.getByRole('combobox', { name: 'Sync from another device' });
  expect(selectOptions(source).map(option => option.dataset.value)).toEqual(['', 'away']);
  changeControl(source, { target: { value: 'away' } });
  await screen.findByText(item.description);
  const sync = screen.getByRole('button', { name: /sync.*research/i });
  vi.mocked(confirmAsync).mockResolvedValueOnce(false).mockResolvedValueOnce(true);
  fireEvent.click(sync);
  await waitFor(() => expect(confirmAsync).toHaveBeenCalledTimes(1));
  expect(request).toHaveBeenCalledTimes(2);
  fireEvent.click(sync);
  await waitFor(() => expect(posts()).toEqual([{ action: 'update', previous, template: item }]));
});

const stored = { ...item, id: 't1', revision: 4, prompt: 'Cite sources.' };
const list = (templates: unknown[], deviceId = 'here-id') => ({ schemaVersion: 2, deviceId, templates, modelNames: {} });

it('sends only the edited fields with the revision, and keeps an unusable template editable', async () => {
  const problem = { field: 'runMode', value: 'plugin:notes', state: 'missing', available: ['code'] };
  vi.mocked(fetchAgentBackendAgents).mockResolvedValue([{ model: 'deepseek', displayName: 'DSH' }] as never);
  vi.mocked(request).mockImplementation(async (url, init) => {
    if (String(url).includes('/options?')) return { models: [], modes: [{ id: 'code', name: 'Code' }] };
    return init?.method === 'POST' ? { template: stored, runnable: false, problems: [problem] } : list([stored]);
  });
  render(<ThreadTemplatesSettings deviceId="here" />);
  fireEvent.click(await screen.findByRole('button', { name: /Research/ }));
  fireEvent.click(await screen.findByRole('menuitem', { name: 'Edit template' }));
  const prompt = screen.getByLabelText('Preset prompt');
  expect(prompt).toHaveValue('Cite sources.');
  // The plugin and the model are gone here: named, and not in the way.
  const marks = await screen.findAllByRole('button', { name: /unavailable/i });
  expect(marks).toHaveLength(2);
  expect(screen.getAllByText('Not on this device')).toHaveLength(2);
  fireEvent.click(marks[1]!);
  expect(screen.getByText(/Local doesn’t have the DSH run mode plugin:notes that template “Research” uses\. Available: .*Install its plugin/)).toBeInTheDocument();
  fireEvent.keyDown(window, { key: 'Escape' });
  fireEvent.change(prompt, { target: { value: 'Cite sources.\nBe brief.' } });
  fireEvent.change(screen.getByLabelText('One-line description'), { target: { value: '' } });
  fireEvent.click(screen.getByRole('button', { name: 'Save' }));
  await waitFor(() => expect(posts()).toEqual([
    { action: 'update', id: 't1', revision: 4, changes: { prompt: 'Cite sources.\nBe brief.', description: null } },
  ]));
  await waitFor(() => expect(screen.queryByLabelText('Preset prompt')).toBeNull());
  fireEvent.click(screen.getByRole('button', { name: /unavailable/i }));
  expect(screen.getByText(/Available: code/)).toBeInTheDocument();
});

it('lets the device place a copy and asks which version to keep when both were edited', async () => {
  const theirs = { ...stored, id: 'r1', prompt: 'Theirs' };
  const copy = { ...stored, id: 'c1', name: 'Research (Laptop)', prompt: 'Mine', source: { deviceId: 'away-id', deviceName: 'Laptop', templateId: 'r1' } };
  vi.mocked(request).mockImplementation(async (_url, init, target) => {
    if (init?.method !== 'POST') return target?.deviceId === 'here' ? list([copy]) : list([theirs, { ...theirs, id: 'r2', name: 'Writer' }], 'away-id');
    const body = JSON.parse(String(init.body));
    if (body.template.name === 'Writer') return { status: 'created', template: { ...theirs, id: 'c2', name: 'Writer (Laptop)' }, differences: [] };
    return body.resolve ? { status: 'updated', template: { ...copy, prompt: 'Theirs' }, differences: [] }
      : { status: 'conflict', template: copy, differences: [{ field: 'prompt', local: 'Mine', source: 'Theirs' }] };
  });
  render(<ThreadTemplatesSettings deviceId="here" />);
  await screen.findByText(/From Laptop/);
  changeControl(screen.getByRole('combobox', { name: 'Sync from another device' }), { target: { value: 'away' } });
  fireEvent.click(await screen.findByRole('button', { name: /sync.*writer/i }));
  expect(await screen.findByText(/saved as “Writer \(Laptop\)”/)).toBeVisible();
  fireEvent.click(screen.getByRole('button', { name: /sync.*research/i }));
  const dialog = await screen.findByRole('dialog', { name: 'Edited on both devices' });
  expect(dialog).toHaveTextContent('Mine');
  expect(dialog).toHaveTextContent('Theirs');
  fireEvent.click(screen.getByRole('button', { name: 'Use Laptop’s' }));
  await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
  expect(confirmAsync).not.toHaveBeenCalled();
  const source = { deviceId: 'away-id', deviceName: 'Laptop' };
  expect(posts().slice(1)).toEqual([
    { action: 'sync', source, template: theirs },
    { action: 'sync', source, template: theirs, resolve: 'source' },
  ]);
});
