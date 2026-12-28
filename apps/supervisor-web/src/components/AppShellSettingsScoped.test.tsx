import { fireEvent, render, screen } from '@testing-library/react';
import { MemoryRouter } from 'react-router-dom';
import { beforeEach, expect, it, vi } from 'vitest';
import { setLocale } from '@pockymoe/thread-ui/i18n';
import { PluginProvider, SettingsDialog } from '@pockymoe/thread-ui';
import { appSettingsSections } from './AppShellSettingsDialog';

const scope = vi.hoisted(() => ({ value: null as null | { kind: string } }));
vi.mock('../lib/hostCapabilities', async (original) => ({
  ...await original<typeof import('../lib/hostCapabilities')>(),
  useHostScope: () => scope.value,
}));

beforeEach(() => { setLocale('en', false); scope.value = null; localStorage.removeItem('remote-codex-font-size'); });

function open(scoped: boolean, initialId = 'preferences') {
  render(<MemoryRouter><PluginProvider adapter={{ fetchPlugins: () => [] }} builtinPlugins={[]}>
    <SettingsDialog open onOpenChange={() => {}} sections={appSettingsSections({ scoped })} initialId={initialId} />
  </PluginProvider></MemoryRouter>);
}

it('keeps every tab for a standalone Supervisor', () => {
  expect(appSettingsSections().map(section => section.id)).toEqual(
    ['preferences', 'notifications', 'harnesses', 'sourceControl', 'upstreams', 'templates', 'resources', 'environments', 'device', 'workspace', 'outside-agents', 'vscode', 'plugins']);
});

it('puts everything this Supervisor keeps under the device, and only the preferences under the browser', () => {
  const groups = appSettingsSections().map(section => [section.id, section.group?.id]);
  expect(groups.filter(([, group]) => group === 'browser').map(([id]) => id)).toEqual(['preferences']);
  // Without a relay the notification choices are this Supervisor's own, not a separate account's.
  expect(groups.filter(([, group]) => group === 'device')).toHaveLength(groups.length - 1);
  expect(appSettingsSections({ scoped: true }).every(section => !section.group)).toBe(true);
});

it('names the device in its heading and keeps the headings out of the tab order', async () => {
  vi.stubGlobal('fetch', vi.fn(async (url: string | URL) => Response.json(String(url).includes('storage') ? { deviceName: 'workshop' } : [])));
  try {
    open(false);
    expect(await screen.findByText(': workshop')).toHaveAttribute('title', 'workshop');
    const tabs = screen.getAllByRole('tab');
    expect(tabs[0]).toHaveAccessibleDescription('This browser');
    expect(tabs[1]).toHaveAccessibleDescription(/^Device ?: workshop$/);
    tabs[0]!.focus();
    fireEvent.keyDown(tabs[0]!, { key: 'ArrowDown' });
    expect(tabs[1]).toHaveFocus();
  } finally {
    vi.unstubAllGlobals();
  }
});

it('keeps model prices with the device that stores them', () => {
  open(false, 'upstreams');
  expect(screen.getByText('Model pricing', { selector: 'summary' })).toBeVisible();
  fireEvent.click(screen.getByRole('tab', { name: 'Preferences' }));
  expect(screen.queryByText('Model pricing')).toBeNull();
});

it('offers a Treer Agent UI only this browser\'s own preferences and hub maintenance', () => {
  scope.value = { kind: 'treerAgent' };
  expect(appSettingsSections({ scoped: true }).map(section => section.id)).toEqual(['preferences', 'device']);
  open(true);
  expect(screen.getByText('Appearance')).toBeVisible();
  expect(screen.getByLabelText('Text size')).toBeVisible();
  expect(screen.queryByText('Model pricing')).toBeNull();
  expect(screen.queryByText('Message shortcuts')).toBeNull();
});

it('keeps only Check, Update and Restart on a Treer hub\'s Device tab', async () => {
  scope.value = { kind: 'treerAgent' };
  const requested: string[] = [];
  vi.stubGlobal('fetch', vi.fn(async (url: string | URL) => {
    requested.push(String(url));
    return new Response(JSON.stringify({ runningVersion: '0.13.26', latestVersion: '0.13.27', installedVersion: '0.13.26', canUpdate: true, canRestart: true }),
      { headers: { 'content-type': 'application/json' } });
  }));
  try {
    open(true, 'device');
    expect(await screen.findByText(/0\.13\.26/)).toBeVisible();
    expect(screen.getByRole('button', { name: /Restart Supervisor/ })).toBeVisible();
    expect(screen.getByRole('button', { name: /Check updates/ })).toBeVisible();
    expect(screen.getByRole('button', { name: /^Update$/ })).toBeVisible();
    expect(requested.length).toBeGreaterThan(0);
    expect(requested.every(url => url.endsWith('api/management/supervisor'))).toBe(true);
  } finally {
    vi.unstubAllGlobals();
  }
});

it.each(['session', 'advanced', 'unknown'])('falls back from an obsolete section %s', (section) => {
  open(false, section);
  expect(screen.getByRole('tab', { name: 'Preferences' })).toHaveAttribute('aria-selected', 'true');
  expect(screen.getByText('Appearance')).toBeVisible();
  expect(screen.queryByRole('tab', { name: 'Session' })).toBeNull();
  expect(screen.queryByRole('tab', { name: 'Advanced' })).toBeNull();
});

it.each(['preferences', 'notifications', 'harnesses', 'sourceControl', 'upstreams', 'templates', 'resources', 'environments', 'device', 'workspace', 'outside-agents', 'vscode', 'plugins'])('renders a nonempty settings body for %s', id => {
  open(false, id);
  const panel = screen.getByRole('tabpanel');
  const body = panel.querySelector(':scope > header + *');
  expect(body).not.toBeNull();
  expect(body?.textContent?.trim().length).toBeGreaterThan(0);
});

it('keeps Reset off at the default text size and says the size is kept by this browser', () => {
  scope.value = { kind: 'treerAgent' };
  open(true);
  const reset = screen.getByRole('button', { name: 'Reset' });
  expect(reset).toBeDisabled();
  // The save scope is a note (§15), which a theme pack may restyle but never hide.
  expect(screen.getByText('Saved in this browser.')).toHaveClass('settings-note');
  fireEvent.change(screen.getByLabelText('Text size'), { target: { value: '18' } });
  expect(reset).toBeEnabled();
  fireEvent.click(reset);
  expect(screen.getByLabelText('Text size')).toHaveValue('16');
  expect(reset).toBeDisabled();
});
