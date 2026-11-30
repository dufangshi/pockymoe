import { render, screen } from '@testing-library/react';
import { MemoryRouter } from 'react-router-dom';
import { beforeEach, expect, it, vi } from 'vitest';
import { setLocale } from '@pockymoe/thread-ui/i18n';
import { hasThreadDockContext } from './context';
import { ShellRail } from './ShellRail';

vi.mock('./data', () => ({
  useDesktopSelector: (selector: (index: { devices: []; workspaces: []; threads: [] }) => unknown) =>
    selector({ devices: [], workspaces: [], threads: [] }),
}));

beforeEach(() => {
  setLocale('en', false);
});

function renderRail(path: string, mapVisible = false) {
  return render(
    <MemoryRouter initialEntries={[path]}>
      <ShellRail openMap={() => {}} mapVisible={mapVisible} />
    </MemoryRouter>,
  );
}

it('hides the global Schedules rail entry on thread routes where the right dock owns Schedules', () => {
  for (const path of ['/threads/t-1', '/devices/mac/threads/t-1', '/devices/mac/threads/t-1/']) {
    expect(hasThreadDockContext(path, false)).toBe(true);
    const view = renderRail(path);
    expect(screen.getByRole('button', { name: 'Map' })).toBeVisible();
    expect(screen.getByRole('button', { name: 'Devices' })).toBeVisible();
    expect(screen.queryByRole('button', { name: 'Schedules' })).toBeNull();
    view.unmount();
  }
});

it('keeps the global Schedules rail entry on pages without a thread dock (Devices, Workspaces, Map, Schedules, Account)', () => {
  for (const [path, mapVisible] of [
    ['/desktop/devices', false],
    ['/desktop/devices/mac', false],
    ['/devices/mac/workspaces', false],
    ['/schedules', false],
    ['/relay-account', false],
    ['/threads/new', false],
    ['/threads/import', false],
    ['/threads?workspaceId=w-1', false],
    ['/devices/mac/threads/t-1', true],
  ] as const) {
    expect(hasThreadDockContext(path, mapVisible)).toBe(false);
    const view = renderRail(path, mapVisible);
    const btn = screen.getByRole('button', { name: 'Schedules' });
    expect(btn).toBeVisible();
    expect(btn).toHaveAttribute('aria-pressed', path === '/schedules' ? 'true' : 'false');
    view.unmount();
  }
});
