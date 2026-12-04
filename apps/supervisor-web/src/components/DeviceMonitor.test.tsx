import { Profiler } from 'react';
import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import type { DeviceMetricsDto, HarnessProcessesDto, LoadedThreadDto } from '@pockymoe/shared';
import { AppShellNavContext, type AppShellNavContextValue } from './AppShellNavContext';
import { DeviceMonitor } from './DeviceMonitor';
import { harnessState } from './harnessResourceModel';
import { ApiError, fetchHarnessProcesses, releaseThread, request } from '../lib/api';
import { announceHarnessRuntimeEvent } from '../lib/harnessRuntimeEvents';

vi.mock('../lib/api', () => {
  class ApiError extends Error {
    constructor(public statusCode: number, public payload: { code?: string; message: string } = { message: 'failed' }) {
      super(payload.message);
    }
  }
  return { ApiError, request: vi.fn(), fetchHarnessProcesses: vi.fn(), releaseThread: vi.fn() };
});

const GIB = 2 ** 30;
const metrics: DeviceMetricsDto = {
  sampledAt: new Date().toISOString(),
  sampleWindowMs: 1000,
  platform: 'linux',
  environment: 'native',
  cpu: { model: 'Test CPU', usagePercent: 10, logicalCoreCount: 1, cores: [{ index: 0, usagePercent: 10 }] },
  memory: { totalBytes: 8 * GIB, usedBytes: 4 * GIB, availableBytes: 4 * GIB, usagePercent: 50 },
  swap: { totalBytes: 0, usedBytes: 0, availableBytes: 0, usagePercent: null },
  cpuPower: { watts: null, source: null, reason: null },
  gpus: [],
  hardwareSampledAt: new Date().toISOString(),
  hardwareNotes: [],
  limits: null,
};
const thread = (patch: Partial<LoadedThreadDto>): LoadedThreadDto => ({
  threadId: 'idle-id',
  title: 'Idle thread',
  workspaceId: 'w',
  provider: 'claude',
  agentId: null,
  loadReason: 'view',
  loadedAt: new Date(Date.now() - 20 * 60_000).toISOString(),
  lastActivityAt: new Date(Date.now() - 12 * 60_000).toISOString(),
  displayed: false,
  busy: [],
  sharesProcessWith: [],
  rootPid: 10,
  bytes: 300 * 2 ** 20,
  processes: [
    { pid: 10, role: 'adapter', name: 'claude-agent-acp', bytes: 60 * 2 ** 20 },
    { pid: 11, role: 'mcp', name: 'bitget-agent-mcp', bytes: 65 * 2 ** 20 },
  ],
  ...patch,
});
const processes = (threads: LoadedThreadDto[] = [thread({}), thread({ threadId: 'busy-id', title: 'Busy thread', provider: 'codex', busy: ['turn'] })]): HarnessProcessesDto => ({
  sampledAt: new Date().toISOString(),
  metric: 'pss',
  supervisorPid: 1,
  supervisorBytes: 80 * 2 ** 20,
  harnessBytes: 600 * 2 ** 20,
  totalBytes: 680 * 2 ** 20,
  settings: { idleReleaseMinutes: 10, maxLoadedThreads: null, maxHarnessMemoryBytes: null },
  overThreadLimit: false,
  overMemoryLimit: false,
  threads,
  other: [],
});

beforeEach(() => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
  vi.mocked(request).mockReset().mockResolvedValue(metrics);
  vi.mocked(fetchHarnessProcesses).mockReset().mockResolvedValue(processes());
  vi.mocked(releaseThread).mockReset().mockResolvedValue({ threadId: 'x', released: true, alsoReleased: [] });
  Object.defineProperty(document, 'hidden', { configurable: true, value: false });
});
afterEach(() => {
  delete (document as unknown as { hidden?: boolean }).hidden;
  delete document.documentElement.dataset.pockymoeRendering;
  vi.useRealTimers();
});

function visibility(hidden: boolean) {
  act(() => {
    Object.defineProperty(document, 'hidden', { configurable: true, value: hidden });
    document.dispatchEvent(new Event('visibilitychange'));
  });
}

it('keeps closed reads at fifteen seconds and open reads at five without a one-second clock', async () => {
  const committed = vi.fn();
  render(<Profiler id="monitor" onRender={committed}><DeviceMonitor /></Profiler>);
  await act(() => vi.advanceTimersByTimeAsync(0));
  expect(request).toHaveBeenCalledTimes(1);
  committed.mockClear();
  await act(() => vi.advanceTimersByTimeAsync(14_900));
  expect(request).toHaveBeenCalledTimes(1);
  expect(committed).not.toHaveBeenCalled();
  await act(() => vi.advanceTimersByTimeAsync(100));
  expect(request).toHaveBeenCalledTimes(2);
  fireEvent.click(screen.getByRole('button', { name: 'Device monitor' }));
  await act(() => vi.advanceTimersByTimeAsync(0));
  const opened = vi.mocked(request).mock.calls.length;
  await act(() => vi.advanceTimersByTimeAsync(4_900));
  expect(request).toHaveBeenCalledTimes(opened);
  await act(() => vi.advanceTimersByTimeAsync(100));
  expect(request).toHaveBeenCalledTimes(opened + 1);
});

it('has no monitor timers or commits while hidden, then refreshes on visibility', async () => {
  fireEvent.click(await openMonitor());
  await act(() => vi.advanceTimersByTimeAsync(0));
  visibility(true);
  const readings = vi.mocked(request).mock.calls.length;
  const breakdowns = vi.mocked(fetchHarnessProcesses).mock.calls.length;
  expect(vi.getTimerCount()).toBe(0);
  act(() => announceHarnessRuntimeEvent({ type: 'thread.runtime.released', threadId: 'x', timestamp: '', payload: {} } as never));
  await act(() => vi.advanceTimersByTimeAsync(60_000));
  expect(request).toHaveBeenCalledTimes(readings);
  expect(fetchHarnessProcesses).toHaveBeenCalledTimes(breakdowns);
  expect(vi.getTimerCount()).toBe(0);
  visibility(false);
  await act(() => vi.advanceTimersByTimeAsync(0));
  expect(request).toHaveBeenCalledTimes(readings + 1);
  expect(fetchHarnessProcesses).toHaveBeenCalledTimes(breakdowns + 1);
});

it('cancels in-flight metrics and their timeout when hidden', async () => {
  vi.mocked(request).mockImplementation(() => new Promise(() => {}));
  const { unmount } = render(<DeviceMonitor />);
  const signal = vi.mocked(request).mock.calls[0]![1]!.signal!;
  expect(signal.aborted).toBe(false);
  visibility(true);
  expect(signal.aborted).toBe(true);
  expect(vi.getTimerCount()).toBe(0);
  unmount();
});

it('stops for the desktop rendering gate while browser visibility stays active', async () => {
  render(<DeviceMonitor />);
  await act(() => vi.advanceTimersByTimeAsync(0));
  act(() => {
    document.documentElement.dataset.pockymoeRendering = 'paused';
    window.dispatchEvent(new Event('pockymoe-rendering-change'));
  });
  const reads = vi.mocked(request).mock.calls.length;
  expect(document.hidden).toBe(false);
  expect(vi.getTimerCount()).toBe(0);
  await act(() => vi.advanceTimersByTimeAsync(60_000));
  expect(request).toHaveBeenCalledTimes(reads);
  act(() => {
    delete document.documentElement.dataset.pockymoeRendering;
    window.dispatchEvent(new Event('pockymoe-rendering-change'));
  });
  await act(() => vi.advanceTimersByTimeAsync(0));
  expect(request).toHaveBeenCalledTimes(reads + 1);
});

async function openMonitor(nav?: Partial<AppShellNavContextValue>) {
  render(
    <AppShellNavContext.Provider value={(nav ?? null) as AppShellNavContextValue | null}>
      <DeviceMonitor />
    </AppShellNavContext.Provider>,
  );
  fireEvent.click(screen.getByRole('button', { name: 'Device monitor' }));
  return screen.findByRole('button', { name: /^Memory/ });
}

it('requests the breakdown only while the memory row is expanded, every 3 s and on runtime events', async () => {
  const memoryRow = await openMonitor();
  expect(fetchHarnessProcesses).not.toHaveBeenCalled();
  expect(memoryRow).toHaveAttribute('aria-expanded', 'false');
  fireEvent.click(memoryRow);
  expect(await screen.findByText('Supervisor 680 MiB')).toBeVisible();
  expect(screen.getByText(/harnesses 600 MiB/)).toBeVisible();
  expect(screen.getByRole('img', { name: /^PSS/ })).toBeInTheDocument();
  expect(fetchHarnessProcesses).toHaveBeenCalledTimes(1);
  await act(() => vi.advanceTimersByTimeAsync(3_000));
  expect(fetchHarnessProcesses).toHaveBeenCalledTimes(2);
  act(() => announceHarnessRuntimeEvent({ type: 'thread.runtime.released', threadId: 'x', timestamp: '', payload: { reason: 'idle' } } as never));
  await waitFor(() => expect(fetchHarnessProcesses).toHaveBeenCalledTimes(3));
  // Other socket events do not refresh the list.
  act(() => announceHarnessRuntimeEvent({ type: 'thread.updated', threadId: 'x', timestamp: '', payload: {} } as never));
  fireEvent.click(memoryRow);
  await act(() => vi.advanceTimersByTimeAsync(10_000));
  expect(fetchHarnessProcesses).toHaveBeenCalledTimes(3);
});

it('shows each loaded thread with its state and per-process memory', async () => {
  fireEvent.click(await openMonitor());
  const idle = (await screen.findByText('Idle thread')).closest('li')!;
  expect(within(idle).getByText('Idle 12 min')).toBeVisible();
  expect(within(idle).getByText('300 MiB')).toBeVisible();
  expect(within(idle).queryByText('bitget-agent-mcp')).toBeNull();
  fireEvent.click(within(idle).getByRole('button', { name: 'Processes of Idle thread' }));
  expect(within(idle).getByText('bitget-agent-mcp')).toBeVisible();
  expect(within(idle).getByText('MCP')).toBeVisible();
  const busy = screen.getByText('Busy thread').closest('li')!;
  expect(within(busy).getByText('Running')).toBeVisible();
});

it('ends an idle thread directly and asks before interrupting a busy one', async () => {
  fireEvent.click(await openMonitor());
  fireEvent.click(await screen.findByRole('button', { name: 'End Idle thread' }));
  await waitFor(() => expect(releaseThread).toHaveBeenCalledWith('idle-id', {}));
  expect(screen.queryByText('Interrupt and end?')).toBeNull();

  fireEvent.click(screen.getByRole('button', { name: 'End Busy thread' }));
  const dialog = await screen.findByRole('dialog', { name: 'Interrupt and end?' });
  expect(releaseThread).toHaveBeenCalledTimes(1);
  fireEvent.click(within(dialog).getByRole('button', { name: 'Cancel' }));
  expect(await screen.findByText('Busy thread')).toBeVisible();
  expect(releaseThread).toHaveBeenCalledTimes(1);

  fireEvent.click(screen.getByRole('button', { name: 'End Busy thread' }));
  fireEvent.click(within(await screen.findByRole('dialog', { name: 'Interrupt and end?' })).getByRole('button', { name: 'End' }));
  await waitFor(() => expect(releaseThread).toHaveBeenLastCalledWith('busy-id', { interrupt: true }));
  await waitFor(() => expect(screen.queryByRole('dialog', { name: 'Interrupt and end?' })).toBeNull());
});

it('asks for confirmation when an idle-looking thread started a turn meanwhile', async () => {
  vi.mocked(releaseThread).mockRejectedValueOnce(new ApiError(409, { code: 'turn_running', message: 'A turn is running' } as never));
  fireEvent.click(await openMonitor());
  fireEvent.click(await screen.findByRole('button', { name: 'End Idle thread' }));
  expect(await screen.findByRole('dialog', { name: 'Interrupt and end?' })).toBeVisible();
});

it('keeps the memory row a plain reading on a Supervisor without the breakdown', async () => {
  vi.mocked(fetchHarnessProcesses).mockRejectedValue(new ApiError(404, { code: 'not_found', message: 'Not found' } as never));
  fireEvent.click(await openMonitor());
  await waitFor(() => expect(screen.queryByRole('button', { name: /^Memory/ })).toBeNull());
  expect(screen.getByText('Memory')).toBeVisible();
  expect(screen.queryByRole('alert')).toBeNull();
  await act(() => vi.advanceTimersByTimeAsync(10_000));
  expect(fetchHarnessProcesses).toHaveBeenCalledTimes(1);
});

it('opens the resources settings from the gear', async () => {
  const openSettingsSection = vi.fn();
  fireEvent.click(await openMonitor({ openSettingsSection }));
  fireEvent.click(await screen.findByRole('button', { name: 'Resource settings' }));
  expect(openSettingsSection).toHaveBeenCalledWith('resources', undefined);
  await waitFor(() => expect(screen.queryByText('Supervisor 680 MiB')).toBeNull());
});

it('labels busy, viewed and recently active threads', () => {
  const now = Date.now();
  expect(harnessState(thread({ busy: ['pendingRequest'] }), now)).toBe('Awaiting reply');
  expect(harnessState(thread({ busy: ['goal', 'turn'] }), now)).toBe('Running');
  expect(harnessState(thread({ displayed: true }), now)).toBe('Viewing');
  expect(harnessState(thread({ lastActivityAt: new Date(now - 30_000).toISOString() }), now)).toBe('Idle');
});

// A phone's device cards show this monitor (issue #115): an answer without
// readings must not take the page down with it.
it('keeps a malformed metrics answer from crashing the page', async () => {
  vi.mocked(request).mockReset().mockResolvedValue({});
  render(<DeviceMonitor />);
  await act(() => vi.advanceTimersByTimeAsync(0));
  fireEvent.click(screen.getByRole('button', { name: 'Device monitor' }));
  expect(await screen.findByText('Device metrics unavailable; showing the last sample')).toBeTruthy();
});

/** An IntersectionObserver the test moves: `show(false)` scrolls the readout away
    or collapses the sidebar around it. */
function observeScreen() {
  const observers: Array<{ callback: IntersectionObserverCallback; target: Element | null }> = [];
  class FakeObserver {
    entry: { callback: IntersectionObserverCallback; target: Element | null };
    constructor(callback: IntersectionObserverCallback) { this.entry = { callback, target: null }; observers.push(this.entry); }
    observe(target: Element) { this.entry.target = target; }
    disconnect() { this.entry.target = null; }
    unobserve() {}
    takeRecords() { return []; }
  }
  vi.stubGlobal('IntersectionObserver', FakeObserver);
  return (shown: boolean) => act(() => {
    for (const { callback, target } of observers) if (target) {
      callback([{ target, isIntersecting: shown, intersectionRatio: shown ? 1 : 0 } as unknown as IntersectionObserverEntry], {} as IntersectionObserver);
    }
  });
}

it('reads a closed readout only while it shows, and keeps its clock when shown again soon', async () => {
  const show = observeScreen();
  try {
    render(<DeviceMonitor deviceId="mac" />);
    await act(() => vi.advanceTimersByTimeAsync(0));
    // Not yet observed: nothing is read for a readout that may be off screen.
    expect(request).not.toHaveBeenCalled();
    show(true);
    await act(() => vi.advanceTimersByTimeAsync(0));
    expect(request).toHaveBeenCalledTimes(1);
    expect(request).toHaveBeenLastCalledWith('api/device/metrics', expect.anything(), { deviceId: 'mac' });
    show(false);
    await act(() => vi.advanceTimersByTimeAsync(60_000));
    expect(request).toHaveBeenCalledTimes(1);
    expect(vi.getTimerCount()).toBe(0);
    // Shown again after a full interval: one read at once.
    show(true);
    await act(() => vi.advanceTimersByTimeAsync(0));
    expect(request).toHaveBeenCalledTimes(2);
    // Hidden and shown within the interval: the clock continues.
    show(false); show(true);
    await act(() => vi.advanceTimersByTimeAsync(0));
    expect(request).toHaveBeenCalledTimes(2);
    await act(() => vi.advanceTimersByTimeAsync(15_000));
    expect(request).toHaveBeenCalledTimes(3);
    // The open dialog reads even when its button is clipped away.
    show(false);
    fireEvent.click(screen.getByRole('button', { name: 'Device monitor' }));
    await act(() => vi.advanceTimersByTimeAsync(0));
    expect(request).toHaveBeenCalledTimes(4);
    await act(() => vi.advanceTimersByTimeAsync(5_000));
    expect(request).toHaveBeenCalledTimes(5);
  } finally {
    vi.unstubAllGlobals();
  }
});

it('reads a device card at its slower cadence without marking the sample stale', async () => {
  render(<DeviceMonitor deviceId="mac" idlePollMs={60_000} />);
  await act(() => vi.advanceTimersByTimeAsync(0));
  expect(request).toHaveBeenCalledTimes(1);
  await act(() => vi.advanceTimersByTimeAsync(59_000));
  expect(request).toHaveBeenCalledTimes(1);
  expect(screen.getByRole('button', { name: 'Device monitor' })).not.toHaveAttribute('data-stale');
  await act(() => vi.advanceTimersByTimeAsync(1_000));
  expect(request).toHaveBeenCalledTimes(2);
});
