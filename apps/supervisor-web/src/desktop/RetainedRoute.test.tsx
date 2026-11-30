import { act, cleanup, render, screen } from '@testing-library/react';
import { MemoryRouter, Route, Routes, useNavigate, useParams } from 'react-router-dom';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import {
  getOpeningThread,
  resetOpeningThreadForTests,
  THREAD_OPEN_COMMIT_BOUND_MS,
  useOpeningThread,
} from '../lib/openingThread';
import { DesktopSurfaceContext } from './context';
import { BoundedThreadOutlet, RetainedDesktopRoute } from './RetainedRoute';

const preparedSet = new Set<string>();
const prepareCalls: Array<{ threadId: string; deviceId: string | null }> = [];
const deferreds = new Map<string, { resolve: () => void; reject: (err: Error) => void }>();

vi.mock('../pages/ThreadDetailPage', () => ({
  hasPreparedThread: (threadId: string, deviceId: string | null) =>
    preparedSet.has(`${deviceId ?? 'local'}:${threadId}`),
  prepareDesktopThread: (threadId: string, deviceId: string | null) => {
    const key = `${deviceId ?? 'local'}:${threadId}`;
    prepareCalls.push({ threadId, deviceId });
    if (preparedSet.has(key)) return Promise.resolve();
    return new Promise<void>((resolve, reject) => {
      deferreds.set(key, {
        resolve: () => {
          preparedSet.add(key);
          resolve();
        },
        reject,
      });
    });
  },
}));

vi.mock('../lib/hostCapabilities', () => ({
  HostCapabilitiesProvider: ({ children }: { children: React.ReactNode }) => <>{children}</>,
}));

vi.mock('../components/HostScopeRouteGate', () => ({
  HostScopeRouteGate: ({ children }: { children: React.ReactNode }) => <>{children}</>,
}));

vi.mock('../components/AppShellSettingsDialog', () => ({
  AppShellSettingsDialog: () => null,
}));

vi.mock('../components/DeviceSettingsDialog', () => ({
  DeviceSettingsDialog: () => null,
}));

let navFn: ReturnType<typeof useNavigate>;
function NavHarness() {
  navFn = useNavigate();
  const opening = useOpeningThread();
  return (
    <div data-testid="opening-state">
      {opening ? `${opening.key}:${opening.committed ? 'committed' : 'waiting'}` : 'idle'}
    </div>
  );
}

function ThreadView() {
  const { id } = useParams();
  const key = `device-0:${id}`;
  return (
    <div data-testid="thread-page">
      {preparedSet.has(key) ? `loaded:${id}` : `skeleton:${id}`}
    </div>
  );
}

function renderDesktop(initial = '/', onReady = vi.fn()) {
  const surface = {
    multiWindow: false,
    routeReady: onReady,
    workspaceControlsEnabled: true,
    openMap: vi.fn(),
    revealInMap: vi.fn(),
    railLeading: null,
    railBottomLeading: null,
    renderActivity: () => null,
  };
  return render(
    <MemoryRouter initialEntries={[initial]}>
      <DesktopSurfaceContext.Provider value={surface}>
        <NavHarness />
        <Routes>
          <Route element={<RetainedDesktopRoute />}>
            <Route path="/" element={<div data-testid="map-page">map</div>} />
            <Route path="/desktop/devices" element={<div data-testid="devices-page">devices</div>} />
            <Route path="/devices/:relayDeviceId/threads/:id" element={<ThreadView />} />
          </Route>
        </Routes>
      </DesktopSurfaceContext.Provider>
    </MemoryRouter>,
  );
}

function renderNonDesktop(initial = '/workspaces') {
  return render(
    <MemoryRouter initialEntries={[initial]}>
      <NavHarness />
      <Routes>
        <Route element={<BoundedThreadOutlet />}>
          <Route path="/workspaces" element={<div data-testid="workspaces-page">workspaces</div>} />
          <Route path="/devices/:relayDeviceId/threads/:id" element={<ThreadView />} />
        </Route>
      </Routes>
    </MemoryRouter>,
  );
}

beforeEach(() => {
  vi.useFakeTimers();
  preparedSet.clear();
  prepareCalls.length = 0;
  deferreds.clear();
  resetOpeningThreadForTests();
});

afterEach(() => {
  cleanup();
  vi.useRealTimers();
  resetOpeningThreadForTests();
});

describe('RetainedDesktopRoute bounded thread opening', () => {
  it('holds the old page briefly for fast loads (< 200ms) and commits directly without showing a skeleton', async () => {
    const onReady = vi.fn();
    renderDesktop('/', onReady);

    act(() => { navFn('/devices/device-0/threads/t-fast'); });
    // Opening feedback starts on frame 1; route has not committed yet.
    expect(screen.getByTestId('opening-state').textContent).toBe('device-0:t-fast:waiting');
    expect(screen.queryByTestId('thread-page')).toBeNull();

    await act(async () => {
      vi.advanceTimersByTime(50);
      deferreds.get('device-0:t-fast')!.resolve();
      await Promise.resolve();
    });

    expect(screen.getByTestId('thread-page').textContent).toBe('loaded:t-fast');
    expect(screen.getByTestId('opening-state').textContent).toBe('idle');
    expect(onReady).toHaveBeenCalledWith('/devices/device-0/threads/t-fast');
  });

  it('commits slow loads at the 200ms bound into the loading thread page without waiting for detail', async () => {
    const onReady = vi.fn();
    renderDesktop('/', onReady);

    act(() => { navFn('/devices/device-0/threads/t-slow'); });
    expect(screen.getByTestId('opening-state').textContent).toBe('device-0:t-slow:waiting');
    expect(screen.queryByTestId('thread-page')).toBeNull();

    // Still waiting at 150ms.
    act(() => { vi.advanceTimersByTime(150); });
    expect(screen.queryByTestId('thread-page')).toBeNull();
    expect(getOpeningThread()).toEqual({ key: 'device-0:t-slow', path: '/devices/device-0/threads/t-slow', committed: false });

    // At 200ms bound, route commits into the thread's loading skeleton.
    act(() => { vi.advanceTimersByTime(THREAD_OPEN_COMMIT_BOUND_MS - 150); });
    expect(screen.getByTestId('thread-page').textContent).toBe('skeleton:t-slow');
    expect(screen.getByTestId('opening-state').textContent).toBe('device-0:t-slow:committed');
    expect(onReady).toHaveBeenCalledWith('/devices/device-0/threads/t-slow');
  });

  it('opens cached threads immediately with zero wait or opening indicator', () => {
    preparedSet.add('device-0:t-cached');
    renderDesktop('/');

    act(() => { navFn('/devices/device-0/threads/t-cached'); });
    expect(screen.getByTestId('thread-page').textContent).toBe('loaded:t-cached');
    expect(screen.getByTestId('opening-state').textContent).toBe('idle');
    expect(prepareCalls).toHaveLength(0);
  });

  it('supersedes an in-flight open when another thread is clicked so the earlier response never wins', async () => {
    renderDesktop('/');

    act(() => { navFn('/devices/device-0/threads/t-first'); });
    expect(screen.getByTestId('opening-state').textContent).toBe('device-0:t-first:waiting');

    // Click a second thread before the first resolves or hits 200ms.
    act(() => { vi.advanceTimersByTime(80); });
    act(() => { navFn('/devices/device-0/threads/t-second'); });
    expect(screen.getByTestId('opening-state').textContent).toBe('device-0:t-second:waiting');

    // Earlier request finishes first — must NOT win the route.
    await act(async () => {
      deferreds.get('device-0:t-first')!.resolve();
      await Promise.resolve();
    });
    expect(screen.queryByTestId('thread-page')).toBeNull();
    expect(screen.getByTestId('opening-state').textContent).toBe('device-0:t-second:waiting');

    // Second request resolves and commits cleanly.
    await act(async () => {
      deferreds.get('device-0:t-second')!.resolve();
      await Promise.resolve();
    });
    expect(screen.getByTestId('thread-page').textContent).toBe('loaded:t-second');
    expect(screen.getByTestId('opening-state').textContent).toBe('idle');
  });

  it('preserves the original 200ms bound if the same opening path is navigated again', () => {
    renderDesktop('/');

    act(() => { navFn('/devices/device-0/threads/t-dup'); });
    act(() => { vi.advanceTimersByTime(140); });
    // Duplicate navigation to the same thread at 140ms.
    act(() => { navFn('/devices/device-0/threads/t-dup'); });
    // Remaining bound is 60ms, not a fresh 200ms.
    act(() => { vi.advanceTimersByTime(60); });
    expect(screen.getByTestId('thread-page').textContent).toBe('skeleton:t-dup');
  });

  it('commits cleanly on prepare failure so the thread page reaches its error state', async () => {
    renderDesktop('/');

    act(() => { navFn('/devices/device-0/threads/t-fail'); });
    await act(async () => {
      deferreds.get('device-0:t-fail')!.reject(new Error('500'));
      await Promise.resolve();
    });
    expect(screen.getByTestId('thread-page').textContent).toBe('skeleton:t-fail');
    expect(screen.getByTestId('opening-state').textContent).toBe('idle');
  });
});

describe('BoundedThreadOutlet (non-desktop / phone layout)', () => {
  it('gives browser and phone layouts immediate opening feedback and 200ms bounded commit without desktop wrappers', () => {
    const { container } = renderNonDesktop('/workspaces');
    expect(screen.getByTestId('workspaces-page')).toBeTruthy();

    act(() => { navFn('/devices/device-0/threads/t-mobile'); });
    // Immediate feedback while old page holds briefly.
    expect(screen.getByTestId('workspaces-page')).toBeTruthy();
    expect(screen.getByTestId('opening-state').textContent).toBe('device-0:t-mobile:waiting');

    // At 200ms commits to loading thread page.
    act(() => { vi.advanceTimersByTime(THREAD_OPEN_COMMIT_BOUND_MS); });
    expect(screen.getByTestId('thread-page').textContent).toBe('skeleton:t-mobile');
    expect(screen.getByTestId('opening-state').textContent).toBe('device-0:t-mobile:committed');
    expect(container.querySelector('[data-desktop-surface], .desktop-route')).toBeNull();
  });
});
