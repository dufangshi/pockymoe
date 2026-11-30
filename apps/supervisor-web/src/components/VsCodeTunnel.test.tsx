import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { MemoryRouter } from 'react-router-dom';
import { beforeEach, expect, it, vi } from 'vitest';
import { setLocale } from '@pockymoe/thread-ui/i18n';
import { ApiError } from '../lib/api';
import { forgetVsCodeTunnel, vsCodeOpenName, vsCodeTunnelUrl, type VsCodeTunnelStatus } from '../lib/vscodeTunnel';
import { workspaceActions } from './managed/workspaceActions';
import { VsCodeOpenLink } from './VsCodeOpenLink';
import { VsCodeTunnelSettings } from './VsCodeTunnelSettings';

const api = vi.hoisted(() => ({ request: vi.fn() }));
vi.mock('../lib/api', async (original) => ({
  ...(await original<typeof import('../lib/api')>()),
  request: api.request,
  relayModeActive: () => true,
}));

const base: VsCodeTunnelStatus = {
  supported: true, platform: 'cli-alpine-x64',
  licenseUrl: 'https://aka.ms/vscode-server-license', privacyUrl: 'https://privacy.microsoft.com/en-US/privacystatement',
  licenseAcceptedAt: null, installed: null, enabled: false, state: 'notInstalled', signedIn: null, account: null,
  name: null, url: null, error: null, log: [], signInAvailable: true, cliDataDir: '/home/a/.remote-codex/vscode-tunnel/cli-data', job: null,
};
const installed = { version: '1.148.0', sha256: '2b31f4889230c5a70eeba92ff94c90a448c6c20f831c6aa542c89423b25496ae', platform: 'cli-alpine-x64', sourceUrl: 'https://vscode.download.prss.microsoft.com/x', installedAt: '2026-11-29T00:00:00Z', path: '/x/code' };
const running: VsCodeTunnelStatus = { ...base, licenseAcceptedAt: '2026-11-29T00:00:00Z', installed, enabled: true, state: 'running', signedIn: true, name: 'mac-1a2b3c', url: 'https://vscode.dev/tunnel/mac-1a2b3c' };
let status: VsCodeTunnelStatus;

beforeEach(() => {
  setLocale('en', false);
  api.request.mockReset();
  forgetVsCodeTunnel('dev-1');
  status = running;
  api.request.mockImplementation(async (path: string, init?: RequestInit) => {
    if (path.endsWith('/management/vscode-tunnel') && init?.method === 'POST') return { state: 'running' };
    if (path.endsWith('/management/vscode-tunnel')) return status;
    throw new Error(`unexpected ${path}`);
  });
});

it('builds the vscode.dev address of a folder on the device', () => {
  expect(vsCodeTunnelUrl('mac-1a2b3c', '/home/alwyn/My Project')).toBe('https://vscode.dev/tunnel/mac-1a2b3c/home/alwyn/My%20Project');
  expect(vsCodeTunnelUrl('win-9f', 'C:\\Users\\a\\repo')).toBe('https://vscode.dev/tunnel/win-9f/C:/Users/a/repo');
  expect(vsCodeTunnelUrl('mac', '/')).toBe('https://vscode.dev/tunnel/mac');
});

it('opens only for the owner and only while the tunnel runs', () => {
  expect(vsCodeOpenName(running, true)).toBe('mac-1a2b3c');
  expect(vsCodeOpenName(running, false)).toBeNull();
  for (const state of ['notInstalled', 'signedOut', 'stopped', 'starting', 'error'] as const) {
    expect(vsCodeOpenName({ ...running, state }, true)).toBeNull();
  }
  expect(vsCodeOpenName(null, true)).toBeNull();
});

it("shows the owner a new-tab link at the thread's folder", async () => {
  render(<VsCodeOpenLink deviceId="dev-1" folder="/home/a/repo/.worktrees/fix" owner />);
  const link = await screen.findByRole('link', { name: 'Open in VS Code' });
  expect(link).toHaveAttribute('href', 'https://vscode.dev/tunnel/mac-1a2b3c/home/a/repo/.worktrees/fix');
  expect(link).toHaveAttribute('target', '_blank');
  expect(link).toHaveAttribute('rel', 'noopener noreferrer');
});

it('a share recipient gets nothing and never asks the device', async () => {
  render(<VsCodeOpenLink deviceId="dev-1" folder="/home/a/repo" owner={false} />);
  await new Promise(resolve => setTimeout(resolve, 20));
  expect(screen.queryByRole('link')).toBeNull();
  expect(api.request).not.toHaveBeenCalled();
});

it('nothing to open while the tunnel is stopped, or when the device refuses or predates it', async () => {
  status = { ...running, state: 'stopped', url: null };
  const { unmount } = render(<VsCodeOpenLink deviceId="dev-1" folder="/home/a/repo" owner />);
  await waitFor(() => expect(api.request).toHaveBeenCalledTimes(1));
  await new Promise(resolve => setTimeout(resolve, 20));
  expect(screen.queryByRole('link')).toBeNull();
  unmount();
  forgetVsCodeTunnel('dev-1');
  api.request.mockRejectedValue(new ApiError(403, { code: 'forbidden', message: 'forbidden' } as never));
  render(<VsCodeOpenLink deviceId="dev-1" folder="/home/a/repo" owner />);
  await waitFor(() => expect(api.request).toHaveBeenCalledTimes(2));
  await new Promise(resolve => setTimeout(resolve, 20));
  expect(screen.queryByRole('link')).toBeNull();
});

it('the workspace menu offers VS Code right after New thread, only with an address', () => {
  const options = { navigate: vi.fn(), openHref: '/w', newThreadHref: '/w/new', manage: vi.fn() };
  expect(workspaceActions({}, options).map(action => action.id)).not.toContain('vscode');
  const items = workspaceActions({}, { ...options, vsCodeHref: 'https://vscode.dev/tunnel/mac/home/a' });
  expect(items.map(action => action.id).slice(0, 3)).toEqual(['open', 'new', 'vscode']);
  const open = vi.spyOn(window, 'open').mockReturnValue(null);
  items[2]!.onSelect();
  expect(open).toHaveBeenCalledWith('https://vscode.dev/tunnel/mac/home/a', '_blank', 'noopener,noreferrer');
  open.mockRestore();
});

it("Settings installs only after the owner accepts Microsoft's terms, and says what it runs", async () => {
  status = base;
  render(<MemoryRouter><VsCodeTunnelSettings deviceId="dev-1" /></MemoryRouter>);
  expect(await screen.findByText('Not installed')).toBeVisible();
  expect(screen.getByRole('link', { name: 'Visual Studio Code Server License Terms' })).toHaveAttribute('href', 'https://aka.ms/vscode-server-license');
  expect(screen.getByText(/full access to this device/)).toBeVisible();
  const install = screen.getByRole('button', { name: 'Install' });
  expect(install).toBeDisabled();
  fireEvent.click(screen.getByTestId('vscode-accept-license'));
  expect(install).toBeEnabled();
  fireEvent.click(install);
  await waitFor(() => expect(api.request).toHaveBeenCalledWith('relay/devices/dev-1/api/management/vscode-tunnel', expect.objectContaining({ method: 'POST', body: JSON.stringify({ action: 'install', acceptLicense: true }) })));
});

it('Settings offers GitHub and Microsoft sign-in when signed out, and Stop with the tunnel name when running', async () => {
  status = { ...running, state: 'signedOut', signedIn: false, name: null, url: null, enabled: false };
  const { unmount } = render(<MemoryRouter><VsCodeTunnelSettings deviceId="dev-1" /></MemoryRouter>);
  expect(await screen.findByRole('button', { name: 'Sign in with GitHub' })).toBeEnabled();
  expect(screen.getByRole('button', { name: 'Sign in with Microsoft' })).toBeEnabled();
  expect(screen.getByText('1.148.0')).toBeVisible();
  unmount();
  forgetVsCodeTunnel('dev-1');
  status = running;
  render(<MemoryRouter><VsCodeTunnelSettings deviceId="dev-1" /></MemoryRouter>);
  expect(await screen.findByText('Running as mac-1a2b3c')).toBeVisible();
  expect(screen.getByRole('link', { name: 'Open vscode.dev' })).toHaveAttribute('href', 'https://vscode.dev/tunnel/mac-1a2b3c');
  expect(screen.getByRole('button', { name: 'Stop' })).toBeEnabled();
});

it('shows a skeleton on first load and renders cached status immediately on remount', async () => {
  let calls = 0;
  api.request.mockImplementation(() => {
    calls += 1;
    return calls === 1 ? Promise.resolve(running) : new Promise(() => {});
  });
  const first = render(<MemoryRouter><VsCodeTunnelSettings deviceId="dev-1" /></MemoryRouter>);
  expect(screen.getByTestId('settings-skeleton')).toBeVisible();
  expect(await screen.findByText('Running as mac-1a2b3c')).toBeVisible();
  first.unmount();

  render(<MemoryRouter><VsCodeTunnelSettings deviceId="dev-1" /></MemoryRouter>);
  expect(screen.queryByTestId('settings-skeleton')).toBeNull();
  expect(screen.getByText('Running as mac-1a2b3c')).toBeVisible();
});
