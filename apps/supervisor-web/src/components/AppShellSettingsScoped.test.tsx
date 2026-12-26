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

it('marks only fully account-scoped tabs', () => {
  expect(appSettingsSections().filter(s => s.account).map(s => s.id)).toEqual(['notifications']);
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
