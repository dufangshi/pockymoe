import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { MemoryRouter } from 'react-router-dom';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { setLocale } from '@pockymoe/thread-ui/i18n';
import { mergePluginState, pluginCapabilities } from '@pockymoe/thread-ui';
import { builtinFrontendPlugins } from '@pockymoe/thread-ui/builtin-plugins';
import type { PluginDto } from '@pockymoe/shared';
import * as api from '../lib/api';
import { useThreadInspector } from './ThreadInspector';
import { visibleWebPanels } from './webPanels';
import { WebPanelView } from './WebPanelView';

vi.mock('../lib/environmentApi', async original => ({ ...await original<typeof import('../lib/environmentApi')>(), fetchEnvironmentRequests: vi.fn().mockResolvedValue([]) }));
vi.mock('./git/ThreadGitPanel', () => ({ ThreadGitPanel: () => <p>git</p> }));
vi.mock('./EmbeddedPreview', () => ({ EmbeddedPreview: (props: { mappingId: string; path: string; title: string; lease?: { leaseId: string } }) =>
  <iframe title={props.title} data-mapping={props.mappingId} data-path={props.path} data-lease={props.lease?.leaseId ?? ''} /> }));
vi.mock('../lib/api', async original => ({ ...await original<typeof import('../lib/api')>(), openThreadWebPanel: vi.fn() }));

const panel = { pluginId: 'pockymoe.vscode', id: 'editor', label: 'VS Code', icon: 'code' };
/** The panels a conversation's plugin scope offers, from the device's answer. */
function threadPanels(enabled: boolean) {
  const vscode = builtinFrontendPlugins.find(module => module.manifest.id === 'pockymoe.vscode')!;
  const reported: PluginDto = { ...vscode.manifest, enabled, available: true,
    capabilities: { ...vscode.manifest.capabilities, webPanels: [{ id: 'editor', label: 'VS Code', icon: 'code' }] } };
  return pluginCapabilities(builtinFrontendPlugins, mergePluginState(builtinFrontendPlugins, [reported])).getWebPanels();
}

beforeEach(() => { vi.clearAllMocks(); localStorage.clear(); setLocale('en', false); });

describe('which threads get a web panel', () => {
  const show = (over: Partial<Parameters<typeof visibleWebPanels>[0]> = {}) =>
    visibleWebPanels({ panels: threadPanels(true), phone: false, owner: true, relayDevice: true, ...over });
  it('shows it to the owner on a desktop when the thread has the plugin on', () => {
    expect(show()).toEqual([panel]);
  });
  it('hides it on a phone, where the file browser stays', () => {
    expect(show({ phone: true })).toEqual([]);
  });
  it('hides it when the plugin is off for the thread or the device', () => {
    expect(show({ panels: threadPanels(false) })).toEqual([]);
  });
  it('hides it from people the thread is shared with, read or control', () => {
    expect(show({ owner: false })).toEqual([]);
  });
  it('hides it without a Relay device route', () => {
    expect(show({ relayDevice: false })).toEqual([]);
  });
});

function Harness({ webPanels }: { webPanels: typeof panel[] }) {
  const { toolPanels, inspector } = useThreadInspector({ thread: { id: 'one', title: 'Thread one', status: 'idle', provider: 'codex', agentId: 'codex', providerSessionId: null, updatedAt: '2026-11-29', parentThreadId: null },
    deviceId: 'device-a', canManage: true, gitAvailable: true, isolationAvailable: false, webPanels, filesOpen: false, closeFiles: () => {} });
  return <>
    <nav>{toolPanels.map(entry => <button key={entry.id} aria-label={entry.label} aria-pressed={entry.active} onClick={entry.onToggle}>{entry.icon}</button>)}</nav>
    {inspector && <aside aria-label={inspector.title}>{inspector.content}</aside>}
  </>;
}

describe('the dock', () => {
  it('opens a web panel at the thread and does not reopen it after a reload', async () => {
    vi.mocked(api.openThreadWebPanel).mockResolvedValue({ mappingId: 'm1', path: '/?folder=/w', leaseId: 'l1', expiresAt: Date.now() + 60_000 });
    render(<Harness webPanels={[panel]} />, { wrapper: MemoryRouter });
    fireEvent.click(screen.getByRole('button', { name: 'VS Code' }));
    const frame = await screen.findByTitle('VS Code');
    expect(frame).toHaveAttribute('data-mapping', 'm1');
    expect(frame).toHaveAttribute('data-path', '/?folder=/w');
    expect(frame).toHaveAttribute('data-lease', 'l1');
    expect(api.openThreadWebPanel).toHaveBeenCalledWith('one', 'pockymoe.vscode', 'editor', 'device-a', expect.any(AbortSignal));
    expect(localStorage.getItem('pockymoe.workbench.inspector')).toBeNull();
  });
  it('has no entry when no panel is offered', () => {
    render(<Harness webPanels={[]} />, { wrapper: MemoryRouter });
    expect(screen.queryByRole('button', { name: 'VS Code' })).toBeNull();
  });
});

describe('a panel the device will not open', () => {
  it('says so in one line and gives the reason behind the mark', async () => {
    vi.mocked(api.openThreadWebPanel).mockRejectedValue(new api.ApiError(409, { code: 'panel_not_installed', message: 'not installed' } as never));
    render(<WebPanelView deviceId="device-a" threadId="one" panel={panel} />);
    expect(await screen.findByText('VS Code is not available')).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: /why/i }));
    await waitFor(() => expect(document.body).toHaveTextContent('VS Code is not installed on this device. Install it in Settings → Plugins.'));
  });
});
