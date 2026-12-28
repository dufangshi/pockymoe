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

beforeEach(() => {
  setLocale('en', false);
  clearDeviceResourceCache();
  vi.resetAllMocks();
});

it('saves a device template with the selected model effort and registered plugin mode', async () => {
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

it('pulls only from the selected owned device and confirms same-name replacements', async () => {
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
  await waitFor(() => expect(request).toHaveBeenCalledWith(path, { method: 'POST', body: JSON.stringify({ action: 'update', previous, template: item }) }, { deviceId: 'here' }));
});
