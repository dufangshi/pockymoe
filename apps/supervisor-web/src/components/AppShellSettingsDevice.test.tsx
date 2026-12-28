import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { useRef, useState } from 'react';
import { MemoryRouter, useLocation } from 'react-router-dom';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { setLocale, translate } from '@pockymoe/thread-ui/i18n';
import { AppShellNavContext, PluginProvider, SettingsDialog } from '@pockymoe/thread-ui';
import { AppShellSettingsDialog, appSettingsSections, DEVICE_SETTINGS_SECTIONS, deviceSettingsSections } from './AppShellSettingsDialog';
import { DeviceSettingsDialog } from './DeviceSettingsDialog';
import { fetchRelayPortal } from '../lib/api';
import { chooseSettingsDevice } from '../lib/settingsDevice';
import { encryptedBrowserFetch } from '../lib/relayTransport';
import { markDeviceResourceCacheStale } from '../lib/useDeviceResource';

// Issue #112: the settings window read and saved the device remembered in
// localStorage (device-1) while the reader was on another device's page.
// Issue #115: in Relay mode a device's own tabs are its page's Settings tab
// (deviceSettingsSections); the window keeps Plugins, still for one named device.
vi.mock('../lib/relayTransport', async original => ({
  ...await original<typeof import('../lib/relayTransport')>(),
  encryptedBrowserFetch: vi.fn(),
}));
// The portal read also records owned devices in IndexedDB, which jsdom lacks.
vi.mock('../lib/api', async original => ({
  ...await original<typeof import('../lib/api')>(),
  fetchRelayPortal: vi.fn(),
}));

const DEVICE_TABS = ['harnesses', 'upstreams', 'templates', 'resources', 'environments', 'device', 'workspace'];
const devices = [
  { id: 'device-0', name: 'MacBook Pro', connected: true },
  { id: 'device-1', name: 'Windows Studio', connected: false },
];
let portalDevices = devices;
/** Every request a device answered, as `METHOD device path`. */
let deviceRequests: string[] = [];

/** What a Supervisor answers; `device` names whose values these are. */
function answer(path: string, init: RequestInit, device: string) {
  if (path === 'api/config/workspace-settings') {
    return { workspaceRoot: `/root-of-${device}`, devHome: `/dev-of-${device}`, ...(init.method === 'PATCH' ? JSON.parse(String(init.body)) : {}) };
  }
  if (path === 'api/environments') return { connections: [], environments: [], budget: { maxRunning: 3, maxCpu: 8, maxMemoryBytes: 8 * 1024 ** 3, reservedCpu: 0, reservedMemoryBytes: 0 } };
  return path.endsWith('/harnesses') || path === 'api/plugins' || path.startsWith('api/environment-requests') ? [] : {};
}

beforeEach(() => {
  setLocale('en', false);
  localStorage.setItem('remote-codex-relay-mode', 'true');
  localStorage.setItem('remote-codex-relay-device-id', 'device-1');
  portalDevices = devices;
  deviceRequests = [];
  vi.mocked(fetchRelayPortal).mockReset().mockImplementation(async () => ({ user: { id: 'u', username: 'alex' }, devices: portalDevices, sharedWithMe: [], sharedByMe: [] }) as never);
  vi.mocked(encryptedBrowserFetch).mockReset().mockImplementation(async (url, init) => {
    const { pathname } = new URL(String(url), 'http://relay.test');
    const [, device = '', path = ''] = /\/relay\/devices\/([^/]+)\/(.*)$/.exec(pathname) ?? [];
    deviceRequests.push(`${init.method ?? 'GET'} ${device} ${path}`);
    return Response.json(answer(path, init, device));
  });
  vi.stubGlobal('fetch', vi.fn(async (url: string | URL, init: RequestInit = {}) => Response.json(answer(new URL(String(url), 'http://local.test').pathname.slice(1), init, 'local'))));
});
afterEach(() => {
  act(() => chooseSettingsDevice(null));
  localStorage.clear();
  vi.unstubAllGlobals();
});

function open(path: string, section: string, sections = appSettingsSections()) {
  return render(<MemoryRouter initialEntries={[path]}><PluginProvider adapter={{ fetchPlugins: () => [] }} builtinPlugins={[]}>
    <SettingsDialog open onOpenChange={() => {}} sections={sections} initialId={section} />
  </PluginProvider></MemoryRouter>);
}
/** A device page's Settings tab, for `device`, opened on `path`. */
const devicePage = (path: string, section: string, device = 'device-0') => open(path, section, deviceSettingsSections(device, null));
const devicesAsked = () => [...new Set(deviceRequests.map(entry => entry.split(' ')[1]))];

it('keeps the browser and the account in the window: a device\'s own tabs are on its page', () => {
  open('/desktop/devices/device-0', 'preferences');
  expect(screen.getAllByRole('tab').map(tab => tab.textContent)).toEqual(['Preferences', 'Notifications', 'Plugins']);
});

it('heads each tab of the window with where it is kept, naming the device Plugins act on', async () => {
  open('/desktop/devices/device-0', 'preferences');
  expect(await screen.findByText(': MacBook Pro')).toBeVisible();
  expect(screen.getAllByRole('tab').map(tab => tab.getAttribute('aria-describedby')).map(id => document.getElementById(id!)!.textContent))
    .toEqual(['This browser', 'Account', 'Device: MacBook Pro']);
});

it('needs no heading where every tab is one device\'s', () => {
  devicePage('/desktop/devices/device-0', 'general');
  expect(screen.getAllByRole('tab').length).toBeGreaterThan(5);
  expect(document.querySelector('.settings-group-label')).toBeNull();
});

it('reads and saves workspace defaults on the device whose page is open, not the remembered one', async () => {
  devicePage('/desktop/devices/device-0', 'workspace');
  const field = await screen.findByLabelText('Dev home');
  await waitFor(() => expect(field).toHaveValue('/dev-of-device-0'));
  expect(deviceRequests).toEqual(['GET device-0 api/config/workspace-settings']);
  fireEvent.change(field, { target: { value: '/elsewhere' } });
  fireEvent.click(screen.getByRole('button', { name: 'Save workspace defaults' }));
  await waitFor(() => expect(deviceRequests).toContain('PATCH device-0 api/config/workspace-settings'));
  expect(devicesAsked()).toEqual(['device-0']);
  // The page names the device: no bar offers another.
  expect(screen.queryByRole('group', { name: 'Device these settings apply to' })).toBeNull();
});

it.each(DEVICE_TABS)('keeps the %s tab of a device page on that device', async section => {
  devicePage('/desktop/devices/device-0', section);
  await waitFor(() => expect(deviceRequests.length).toBeGreaterThan(0));
  expect(devicesAsked()).toEqual(['device-0']);
});

it('names the device and its connection state beside its plugins', async () => {
  open('/desktop/devices/device-0', 'plugins');
  const bar = await screen.findByRole('group', { name: 'Device these settings apply to' });
  expect(await within(bar).findByText('MacBook Pro')).toBeVisible();
  expect(within(bar).getByText('Online')).toBeVisible();
  // The page names the device: the window offers no other.
  expect(within(bar).queryByRole('combobox')).toBeNull();
  await waitFor(() => expect(devicesAsked()).toEqual(['device-0']));
});

it('keeps the plugins tab on the routed device under /devices/:id', async () => {
  open('/devices/device-0/workspaces', 'plugins');
  expect(await within(await screen.findByRole('group', { name: 'Device these settings apply to' })).findByText('MacBook Pro')).toBeVisible();
  // Plugins on a routed page are the page's own, already read by its provider.
  expect(devicesAsked().filter(device => device !== 'device-0')).toEqual([]);
});

// The map and the account pages show no single device.
it.each(['/', '/desktop/devices', '/relay-account'])('asks which device\'s plugins on %s instead of a dead end, then acts on the chosen one', async path => {
  open(path, 'plugins');
  const bar = await screen.findByRole('group', { name: 'Device these settings apply to' });
  const choice = await within(bar).findByRole('combobox');
  expect(choice).toHaveTextContent('Choose device');
  expect(screen.getByText('These settings belong to one device. Choose the device to manage.')).toBeVisible();
  expect(deviceRequests).toEqual([]);
  fireEvent.click(choice);
  fireEvent.click(await screen.findByRole('option', { name: 'MacBook Pro' }));
  await waitFor(() => expect(deviceRequests).toContain('GET device-0 api/plugins'));
  expect(devicesAsked()).toEqual(['device-0']);
  expect(within(bar).getByRole('combobox')).toHaveTextContent('MacBook Pro');
  expect(within(bar).getByText('Online')).toBeVisible();
});

it('uses the account\'s only device without asking, and names it', async () => {
  portalDevices = [devices[1]!];
  open('/desktop/devices', 'plugins');
  await waitFor(() => expect(deviceRequests).toEqual(['GET device-1 api/plugins']));
  const bar = screen.getByRole('group', { name: 'Device these settings apply to' });
  expect(within(bar).getByRole('combobox')).toHaveTextContent('Windows Studio');
  expect(within(bar).getByText('Offline')).toBeVisible();
});

it('keeps the settings of an owner that names the device on that device, without a second name', async () => {
  const { AppShellSettingsDialog } = await import('./AppShellSettingsDialog');
  render(<MemoryRouter initialEntries={['/desktop/devices/device-1']}><AppShellSettingsDialog embedded section="workspace" deviceId="device-0" /></MemoryRouter>);
  await waitFor(() => expect(deviceRequests).toEqual(['GET device-0 api/config/workspace-settings']));
  expect(screen.queryByRole('group', { name: 'Device these settings apply to' })).toBeNull();
});

it('shows no device bar for a local Supervisor', async () => {
  localStorage.removeItem('remote-codex-relay-mode');
  open('/workspaces', 'workspace');
  expect(await screen.findByLabelText('Dev home')).toBeVisible();
  expect(screen.queryByRole('group', { name: 'Device these settings apply to' })).toBeNull();
  expect(deviceRequests).toEqual([]);
});

function ShellHarness({ initialPath, initialSettingsOpen = false }: { initialPath: string; initialSettingsOpen?: boolean }) {
  const [settingsOpen, setSettingsOpen] = useState(initialSettingsOpen);
  const [settingsSection, setSettingsSection] = useState<string | null>(null);
  const [deviceSettings, setDeviceSettings] = useState<{ open: boolean; deviceId: string | null; section: string | null; token: number }>({
    open: false, deviceId: null, section: null, token: 0,
  });
  const closeParentRef = useRef<(() => void) | null>(null);
  const nav = {
    navOpen: false,
    openNav: () => {},
    toggleNav: () => {},
    closeNav: () => {},
    settingsOpen,
    settingsSection,
    openSettings: () => { setSettingsSection(null); setSettingsOpen(true); },
    openSettingsSection: (sectionId: string, deviceId?: string | null) => {
      if (DEVICE_SETTINGS_SECTIONS.has(sectionId)) {
        closeParentRef.current = null;
        setDeviceSettings(current => ({ open: true, deviceId: deviceId ?? null, section: sectionId, token: current.token + 1 }));
        return;
      }
      setSettingsSection(sectionId);
      setSettingsOpen(true);
    },
    closeSettings: () => setSettingsOpen(false),
    deviceSettingsOpen: deviceSettings.open,
    deviceSettingsDeviceId: deviceSettings.deviceId,
    deviceSettingsSection: deviceSettings.section,
    deviceSettingsToken: deviceSettings.token,
    openDeviceSettings: (deviceId?: string | null, section?: string, options?: { closeParent?: () => void }) => {
      closeParentRef.current = options?.closeParent ?? null;
      setDeviceSettings(current => ({ open: true, deviceId: deviceId ?? null, section: section ?? null, token: current.token + 1 }));
    },
    closeDeviceSettings: () => {
      closeParentRef.current = null;
      setDeviceSettings(current => ({ ...current, open: false }));
    },
    closeAllSettings: () => {
      const closeParent = closeParentRef.current;
      closeParentRef.current = null;
      setDeviceSettings(current => ({ ...current, open: false }));
      setSettingsOpen(false);
      closeParent?.();
    },
    themeMode: 'dark' as const,
    setThemeMode: () => {},
    effectiveTheme: 'dark' as const,
    defaultBackend: 'acp' as const,
    setDefaultBackend: () => {},
  };
  function PathDisplay() {
    const loc = useLocation();
    return <span data-testid="current-path">{loc.pathname}{loc.search}</span>;
  }
  return (
    <MemoryRouter initialEntries={[initialPath]}>
      <AppShellNavContext.Provider value={nav}>
        <PluginProvider adapter={{ fetchPlugins: () => [] }} builtinPlugins={[]}>
          <PathDisplay />
          <button type="button" onClick={() => nav.openSettingsSection('workspace')}>Open workspace settings</button>
          <AppShellSettingsDialog />
          <DeviceSettingsDialog />
        </PluginProvider>
      </AppShellNavContext.Provider>
    </MemoryRouter>
  );
}

it('opens the device settings window stacked over Settings, switches devices and restores focus on Escape', async () => {
  render(<ShellHarness initialPath="/devices/device-0/threads/t-1" initialSettingsOpen />);
  const settings = screen.getByTestId('settingsDialog');
  const row = await within(settings).findByTestId('settings-device-link');
  expect(row.tagName).toBe('BUTTON');
  expect(row).toHaveTextContent('Device settings · MacBook Pro');

  fireEvent.click(row);
  const deviceDialog = await screen.findByTestId('deviceSettingsDialog');
  // Stacks above Settings without changing the page URL.
  expect(screen.getByTestId('settingsDialog')).toBeInTheDocument();
  expect(screen.getByTestId('current-path')).toHaveTextContent('/devices/device-0/threads/t-1');
  expect(within(deviceDialog).getByRole('heading', { name: 'Device settings · MacBook Pro' })).toBeVisible();
  expect(within(deviceDialog).getByText('Online')).toBeVisible();

  // Switch to the Workspace tab, then switch devices in the header Select.
  fireEvent.click(within(deviceDialog).getByRole('tab', { name: 'Workspace' }));
  const devHome = await within(deviceDialog).findByLabelText('Dev home');
  await waitFor(() => expect(devHome).toHaveValue('/dev-of-device-0'));

  const select = within(deviceDialog).getByRole('combobox');
  fireEvent.click(select);
  fireEvent.click(await screen.findByRole('option', { name: 'Windows Studio' }));
  expect(within(deviceDialog).getByRole('heading', { name: 'Device settings · Windows Studio' })).toBeVisible();
  expect(within(deviceDialog).getByText('Offline')).toBeVisible();
  const nextDevHome = await within(deviceDialog).findByLabelText('Dev home');
  await waitFor(() => expect(nextDevHome).toHaveValue('/dev-of-device-1'));

  // Escape closes only the device settings window and returns focus to the row button.
  fireEvent.keyDown(deviceDialog, { key: 'Escape' });
  await waitFor(() => expect(screen.queryByTestId('deviceSettingsDialog')).toBeNull());
  expect(screen.getByTestId('settingsDialog')).toBeVisible();
  await waitFor(() => expect(row).toHaveFocus());
});

it('opens device-level sections directly in the device settings window and closes both on Open device page', async () => {
  render(<ShellHarness initialPath="/devices/device-0/threads/t-1" />);
  fireEvent.click(screen.getByRole('button', { name: 'Open workspace settings' }));
  const deviceDialog = await screen.findByTestId('deviceSettingsDialog');
  // Account settings window was not opened underneath.
  expect(screen.queryByTestId('settingsDialog')).toBeNull();
  const workspaceTab = within(deviceDialog).getByRole('tab', { name: 'Workspace' });
  const generalTab = within(deviceDialog).getByRole('tab', { name: 'General' });
  // Opening at a section focuses that section's tab and marks only that tab selected.
  expect(workspaceTab).toHaveAttribute('aria-selected', 'true');
  expect(workspaceTab).toHaveAttribute('tabindex', '0');
  expect(generalTab).toHaveAttribute('aria-selected', 'false');
  expect(generalTab).toHaveAttribute('tabindex', '-1');
  expect(within(deviceDialog).getAllByRole('tab', { selected: true })).toHaveLength(1);
  await waitFor(() => expect(workspaceTab).toHaveFocus());
  const devHome = await within(deviceDialog).findByLabelText('Dev home');
  await waitFor(() => expect(devHome).toHaveValue('/dev-of-device-0'));
  expect(screen.getByTestId('current-path')).toHaveTextContent('/devices/device-0/threads/t-1');

  fireEvent.click(within(deviceDialog).getByTestId('device-settings-open-page'));
  await waitFor(() => expect(screen.queryByTestId('deviceSettingsDialog')).toBeNull());
  expect(screen.getByTestId('current-path')).toHaveTextContent('/desktop/devices/device-0?tab=settings&section=workspace');
});

it('never shows the previous device data even for one frame when switching device via Select', async () => {
  let resolveDevice1!: (value: Response) => void;
  vi.mocked(encryptedBrowserFetch).mockImplementation(async (url, init) => {
    const { pathname } = new URL(String(url), 'http://relay.test');
    const [, device = '', path = ''] = /\/relay\/devices\/([^/]+)\/(.*)$/.exec(pathname) ?? [];
    deviceRequests.push(`${init.method ?? 'GET'} ${device} ${path}`);
    if (device === 'device-1' && path === 'api/config/workspace-settings') {
      return new Promise<Response>(resolve => { resolveDevice1 = resolve; });
    }
    return Response.json(answer(path, init, device));
  });

  render(<ShellHarness initialPath="/devices/device-0/threads/t-1" />);
  fireEvent.click(screen.getByRole('button', { name: 'Open workspace settings' }));
  const deviceDialog = await screen.findByTestId('deviceSettingsDialog');
  await waitFor(() => expect(within(deviceDialog).getByLabelText('Dev home')).toHaveValue('/dev-of-device-0'));

  // Switch to device-1 while device-1's fetch stays pending: device-0's value is gone immediately.
  fireEvent.click(within(deviceDialog).getByRole('combobox'));
  fireEvent.click(await screen.findByRole('option', { name: 'Windows Studio' }));
  expect(within(deviceDialog).queryByDisplayValue('/dev-of-device-0')).toBeNull();
  expect(within(deviceDialog).getByTestId('settings-skeleton')).toBeVisible();

  await act(async () => {
    resolveDevice1(Response.json({ workspaceRoot: '/root-of-device-1', devHome: '/dev-of-device-1' }));
  });
  await waitFor(() => expect(within(deviceDialog).getByLabelText('Dev home')).toHaveValue('/dev-of-device-1'));
});

it('skips a shared device page and shows an add-device notice when the account owns no devices', async () => {
  vi.mocked(fetchRelayPortal).mockImplementation(async () => ({
    user: { id: 'u', username: 'alex' },
    devices: [devices[0]!],
    sharedDevicesWithMe: [{ deviceId: 'shared-9', deviceName: 'Peer Box', deviceConnected: true }],
    sharedWithMe: [],
    sharedByMe: [],
  }) as never);
  const first = render(<ShellHarness initialPath="/devices/shared-9/threads/t-1" />);
  fireEvent.click(screen.getByRole('button', { name: 'Open workspace settings' }));
  const dialog = await screen.findByTestId('deviceSettingsDialog');
  expect(await within(dialog).findByRole('heading', { name: 'Device settings · MacBook Pro' })).toBeVisible();
  // Only one owned device: no Select needed.
  expect(within(dialog).queryByRole('combobox')).toBeNull();
  expect(devicesAsked()).not.toContain('shared-9');
  first.unmount();

  portalDevices = [];
  vi.mocked(fetchRelayPortal).mockImplementation(async () => ({
    user: { id: 'u', username: 'alex' }, devices: [], sharedWithMe: [], sharedByMe: [],
  }) as never);
  const { clearDeviceResourceCache } = await import('../lib/useDeviceResource');
  clearDeviceResourceCache();
  render(<ShellHarness initialPath="/desktop/devices" />);
  fireEvent.click(screen.getByRole('button', { name: 'Open workspace settings' }));
  const emptyDialog = await screen.findByTestId('deviceSettingsDialog');
  expect(await within(emptyDialog).findByRole('link', { name: 'Add device' })).toBeVisible();
  // The header says it once; the window shrinks to that line and its one action.
  expect(within(emptyDialog).getAllByText('No device to manage yet.')).toHaveLength(1);
  expect(within(emptyDialog).queryByText('Your workspace, connected device, and personal preferences.')).toBeNull();
  expect(emptyDialog).toHaveClass('is-empty');
});

it('names the empty scope on the Settings row when the account owns no device', async () => {
  portalDevices = [];
  const { clearDeviceResourceCache } = await import('../lib/useDeviceResource');
  clearDeviceResourceCache();
  render(<ShellHarness initialPath="/desktop/devices" initialSettingsOpen />);
  const row = await within(screen.getByTestId('settingsDialog')).findByTestId('settings-device-link');
  await waitFor(() => expect(row).toHaveTextContent('Device settings · No devices of your own yet'));
  expect(row).not.toHaveTextContent('All devices');
});

// The row and the window tell apart: still reading, not readable, and none of your own.
it('says the list is loading on the Settings row and in the window, never "All devices" or Add device', async () => {
  let finish!: () => void;
  vi.mocked(fetchRelayPortal).mockImplementation(() => new Promise(resolve => {
    finish = () => resolve({ user: { id: 'u', username: 'alex' }, devices: [], sharedWithMe: [], sharedByMe: [] } as never);
  }));
  const { clearDeviceResourceCache } = await import('../lib/useDeviceResource');
  clearDeviceResourceCache();
  render(<ShellHarness initialPath="/desktop/devices" initialSettingsOpen />);
  const row = await within(screen.getByTestId('settingsDialog')).findByTestId('settings-device-link');
  expect(row).toHaveTextContent(`Device settings · ${translate('files.loading')}`);
  expect(row).not.toHaveTextContent('All devices');
  fireEvent.click(row);
  const dialog = await screen.findByTestId('deviceSettingsDialog');
  expect(within(dialog).queryByRole('link', { name: 'Add device' })).toBeNull();
  expect(dialog.querySelector('[aria-busy="true"]')).not.toBeNull();
  expect(dialog).not.toHaveClass('is-empty');
  await act(async () => { finish(); });
  expect(await within(dialog).findByRole('link', { name: 'Add device' })).toBeVisible();
  expect(dialog).toHaveClass('is-empty');
  await waitFor(() => expect(row).toHaveTextContent('Device settings · No devices of your own yet'));
});

it('says the list could not be read, without Add device, and reads it again on Retry', async () => {
  vi.mocked(fetchRelayPortal)
    .mockRejectedValueOnce(new Error('Relay unreachable'))
    .mockRejectedValueOnce(new Error('Relay unreachable'))
    .mockImplementation(async () => ({ user: { id: 'u', username: 'alex' }, devices, sharedWithMe: [], sharedByMe: [] }) as never);
  const { clearDeviceResourceCache } = await import('../lib/useDeviceResource');
  clearDeviceResourceCache();
  render(<ShellHarness initialPath="/desktop/devices" initialSettingsOpen />);
  const row = await within(screen.getByTestId('settingsDialog')).findByTestId('settings-device-link');
  await waitFor(() => expect(row).toHaveTextContent('Device settings · Unavailable'));
  fireEvent.click(row);
  const dialog = await screen.findByTestId('deviceSettingsDialog');
  await waitFor(() => expect(within(dialog).getAllByText('Unavailable').length).toBeGreaterThan(0));
  expect(within(dialog).queryByRole('link', { name: 'Add device' })).toBeNull();
  expect(dialog).not.toHaveClass('is-empty');
  fireEvent.click(within(dialog).getByRole('button', { expanded: false }));
  fireEvent.click(await screen.findByRole('button', { name: 'Retry' }));
  expect(await within(dialog).findByRole('heading', { name: /^Device settings · / })).toBeVisible();
  expect(within(dialog).queryByRole('link', { name: 'Add device' })).toBeNull();
});

it('treats an account with only shared devices as having none of its own and returns focus to the row on Escape', async () => {
  vi.mocked(fetchRelayPortal).mockImplementation(async () => ({
    user: { id: 'u', username: 'alex' }, devices: [], sharedWithMe: [], sharedByMe: [],
    sharedDevicesWithMe: [{ deviceId: 'shared-9', deviceName: 'Bob Studio', deviceConnected: true }],
  }) as never);
  const { clearDeviceResourceCache } = await import('../lib/useDeviceResource');
  clearDeviceResourceCache();
  render(<ShellHarness initialPath="/desktop/devices" initialSettingsOpen />);
  const row = await within(screen.getByTestId('settingsDialog')).findByTestId('settings-device-link');
  await waitFor(() => expect(row).toHaveTextContent('Device settings · No devices of your own yet'));
  expect(row).not.toHaveTextContent('Bob Studio');
  fireEvent.click(row);
  const dialog = await screen.findByTestId('deviceSettingsDialog');
  expect(await within(dialog).findByRole('link', { name: 'Add device' })).toBeVisible();
  expect(within(dialog).queryByText('Bob Studio')).toBeNull();
  expect(devicesAsked()).not.toContain('shared-9');
  // Escape closes only the device window; Settings stays and the row has focus again.
  fireEvent.keyDown(dialog, { key: 'Escape' });
  await waitFor(() => expect(screen.queryByTestId('deviceSettingsDialog')).toBeNull());
  expect(screen.getByTestId('settingsDialog')).toBeVisible();
  await waitFor(() => expect(row).toHaveFocus());
});

it('renders cached workspace defaults on remount without overwriting unsaved edits during background refresh', async () => {
  let resolveSecond!: (value: Response) => void;
  let workspaceReads = 0;
  vi.mocked(encryptedBrowserFetch).mockImplementation(async (url, init) => {
    const { pathname } = new URL(String(url), 'http://relay.test');
    const [, device = '', path = ''] = /\/relay\/devices\/([^/]+)\/(.*)$/.exec(pathname) ?? [];
    if (path === 'api/config/workspace-settings') {
      workspaceReads += 1;
      if (workspaceReads === 2) {
        return new Promise<Response>(resolve => { resolveSecond = resolve; });
      }
      return Response.json({ workspaceRoot: `/root-of-${device}`, devHome: '/initial-dev' });
    }
    return Response.json(answer(path, init, device));
  });

  const first = devicePage('/desktop/devices/device-0', 'workspace');
  expect(screen.getByTestId('settings-skeleton')).toBeVisible();
  const field = await screen.findByLabelText('Dev home');
  expect(field).toHaveValue('/initial-dev');
  first.unmount();

  markDeviceResourceCacheStale('device-0', 'config/workspace-settings');
  devicePage('/desktop/devices/device-0', 'workspace');
  expect(screen.queryByTestId('settings-skeleton')).toBeNull();
  const reopened = screen.getByLabelText('Dev home');
  expect(reopened).toHaveValue('/initial-dev');
  fireEvent.change(reopened, { target: { value: '/unsaved-draft' } });

  await act(async () => {
    resolveSecond(Response.json({ workspaceRoot: '/root-of-device-0', devHome: '/remote-changed' }));
  });
  // Unsaved draft is preserved while background refresh lands.
  expect(screen.getByLabelText('Dev home')).toHaveValue('/unsaved-draft');
});

it('renders cached device plugins immediately on remount instead of a loading skeleton', async () => {
  let pluginReads = 0;
  const reported = [{
    id: 'example.cached',
    name: 'Cached Plugin',
    version: '1.0.0',
    description: 'Cached description',
    remoteCodex: '>=0.13.0',
    enabled: true,
    available: true,
    capabilities: { artifactTypes: [], timelineRenderers: [], threadPanels: [], actions: [] },
  }];
  vi.mocked(encryptedBrowserFetch).mockImplementation(async (url, init) => {
    const { pathname } = new URL(String(url), 'http://relay.test');
    const [, device = '', path = ''] = /\/relay\/devices\/([^/]+)\/(.*)$/.exec(pathname) ?? [];
    if (path === 'api/plugins') {
      pluginReads += 1;
      if (pluginReads === 2) return new Promise<Response>(() => {});
      return Response.json(reported);
    }
    return Response.json(answer(path, init, device));
  });

  const first = open('/desktop/devices/device-0', 'plugins');
  expect(await screen.findByText('Cached Plugin')).toBeVisible();
  first.unmount();

  open('/desktop/devices/device-0', 'plugins');
  expect(screen.queryByTestId('settings-skeleton')).toBeNull();
  expect(screen.getByText('Cached Plugin')).toBeVisible();
});

it('prefetches cheap settings once when DeviceSettingsDialog opens for an online device, and skips prefetch when offline', async () => {
  vi.mocked(encryptedBrowserFetch).mockImplementation(async (url, init) => {
    const { pathname } = new URL(String(url), 'http://relay.test');
    const [, device = '', path = ''] = /\/relay\/devices\/([^/]+)\/(.*)$/.exec(pathname) ?? [];
    deviceRequests.push(`${init.method ?? 'GET'} ${device} ${path}`);
    if (path === 'api/management/harnesses') {
      return Response.json([
        { id: 'codex', name: 'Codex', transport: 'acp', base: { installed: true, path: '/bin/codex', resolvedPath: '/bin/codex', manager: 'npm', canUpdate: false }, adapter: null },
        { id: 'opencode', name: 'OpenCode', transport: 'acp', base: { installed: true, path: '/bin/opencode', resolvedPath: '/bin/opencode', manager: 'npm', canUpdate: false }, adapter: null },
      ]);
    }
    if (path === 'api/management/supervisor') {
      return Response.json({ runningVersion: '0.14.6', canUpdate: true });
    }
    return Response.json(answer(path, init, device));
  });

  // Opening for online device-0 warms harnesses and supervisor in the background once.
  const first = render(<ShellHarness initialPath="/devices/device-0/threads/t-1" initialSettingsOpen />);
  const row = await within(screen.getByTestId('settingsDialog')).findByTestId('settings-device-link');
  fireEvent.click(row);
  const dialog = await screen.findByTestId('deviceSettingsDialog');
  await waitFor(() => {
    expect(deviceRequests).toContain('GET device-0 api/management/harnesses');
    expect(deviceRequests).toContain('GET device-0 api/management/supervisor');
  });

  // Switching to Harness draws from cache synchronously with no skeleton and no duplicate read.
  fireEvent.click(within(dialog).getByRole('tab', { name: 'Harnesses' }));
  expect(within(dialog).queryByTestId('settings-skeleton')).toBeNull();
  expect(within(dialog).getByRole('button', { name: 'OpenCode' })).toBeVisible();
  expect(deviceRequests.filter(r => r === 'GET device-0 api/management/harnesses')).toHaveLength(1);
  expect(deviceRequests.filter(r => r === 'GET device-0 api/management/supervisor')).toHaveLength(1);

  // Switching to offline device-1 does not run background prefetch.
  deviceRequests = [];
  fireEvent.click(within(dialog).getByRole('combobox'));
  fireEvent.click(await screen.findByRole('option', { name: 'Windows Studio' }));
  await new Promise(resolve => setTimeout(resolve, 30));
  // Only the active Harnesses tab itself asked device-1; Supervisor and other tabs were not prefetched.
  expect(deviceRequests.filter(r => r === 'GET device-1 api/management/supervisor')).toHaveLength(0);
  expect(deviceRequests.filter(r => r === 'GET device-1 api/config/workspace-settings')).toHaveLength(0);
  first.unmount();
});
