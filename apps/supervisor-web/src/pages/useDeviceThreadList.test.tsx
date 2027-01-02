import { act, renderHook, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import type { ReactNode } from 'react';
import type { ThreadDto } from '@pockymoe/shared';
import { DesktopStoreContext } from '../desktop/data/context';
import { summarizeThread, type DesktopIndex } from '../desktop/data/types';
import { ApiError, fetchThreadGroup, fetchThreads, fetchWorkspaceThreads } from '../lib/api';
import { getThreadCaches } from './threadCaches';
import { INDEX_LIST_WAIT_MS, THREAD_LIST_TIMEOUT_MS, useDeviceThreadList, useDeviceThreadListReads } from './useDeviceThreadList';

vi.mock('../lib/api', async original => ({ ...(await original<typeof import('../lib/api')>()), fetchThreads: vi.fn(), fetchWorkspaceThreads: vi.fn(), fetchThreadGroup: vi.fn() }));
const thread = (id: string, rest: Partial<ThreadDto> = {}) => ({ id, title: id, workspaceId: 'app', status: 'idle', updatedAt: '2026-12-01', ...rest }) as ThreadDto;
function deferred<T>() {
  let resolve!: (value: T) => void, reject!: (error: unknown) => void;
  const promise = new Promise<T>((yes, no) => { resolve = yes; reject = no; });
  return { promise, resolve, reject };
}
/** The account index, as far as the list reads it. */
function indexOf(device: string, rows: ThreadDto[]) {
  let state = { devices: [{ id: device, connected: true }], threads: rows.map(row => summarizeThread(device, row)), listedDeviceIds: [] } as unknown as DesktopIndex;
  const listeners = new Set<() => void>();
  return {
    listeners, getSnapshot: () => state,
    subscribe: (listener: () => void) => { listeners.add(listener); return () => { listeners.delete(listener); }; },
    list: (next: ThreadDto[]) => { state = { ...state, threads: next.map(row => summarizeThread(device, row)), listedDeviceIds: [device] }; [...listeners].forEach(listener => listener()); },
  };
}
type Props = { device: string | null; shared?: string | null; open?: ThreadDto | null };
function mount(initialProps: Props, store: ReturnType<typeof indexOf> | null = null) {
  const wrapper = ({ children }: { children: ReactNode }) => <DesktopStoreContext.Provider value={store as never}>{children}</DesktopStoreContext.Provider>;
  return renderHook(({ device, shared = null, open = null }: Props) => {
    const list = useDeviceThreadList(device);
    return { ...list, reads: useDeviceThreadListReads(list, { enabled: true, sharedWorkspaceId: shared, openThread: () => open }) };
  }, { initialProps, wrapper });
}
const ids = (view: ReturnType<typeof mount>) => view.result.current.threads.map(row => row.id);

beforeEach(() => { getThreadCaches().lastThreadLists.clear(); vi.mocked(fetchThreads).mockReset(); vi.mocked(fetchWorkspaceThreads).mockReset(); vi.mocked(fetchThreadGroup).mockReset(); });
afterEach(() => { vi.useRealTimers(); });

it('shows last visit\'s rows from the index and takes its fresh list instead of reading it again', async () => {
  const store = indexOf('mac', [thread('a'), thread('b')]);
  const view = mount({ device: 'mac' }, store);
  expect(ids(view)).toEqual(['a', 'b']);
  expect(view.result.current.state).toMatchObject({ phase: 'loading', known: true, whole: true });
  act(() => store.list([thread('a'), thread('b'), thread('c')]));
  await waitFor(() => expect(view.result.current.state.phase).toBe('ready'));
  expect(ids(view)).toEqual(['a', 'b', 'c']);
  expect(view.result.current.threads[0]).not.toHaveProperty('requests');
  expect(fetchThreads).not.toHaveBeenCalled();
  expect(store.listeners.size).toBe(0);
  view.unmount();
});

it('asks the device itself when the index stays silent', async () => {
  vi.useFakeTimers();
  vi.mocked(fetchThreads).mockResolvedValue([thread('new')]);
  const store = indexOf('mac', [thread('a')]);
  const view = mount({ device: 'mac' }, store);
  await act(() => vi.advanceTimersByTimeAsync(INDEX_LIST_WAIT_MS - 1));
  expect(fetchThreads).not.toHaveBeenCalled();
  await act(() => vi.advanceTimersByTimeAsync(1));
  expect(ids(view)).toEqual(['new']);
  expect(store.listeners.size).toBe(0);
  view.unmount();
});

it('reads at once without kept rows, and a device switch leaves nothing of the last one', async () => {
  const mac = deferred<ThreadDto[]>(), wsl = deferred<ThreadDto[]>();
  vi.mocked(fetchThreads).mockReturnValueOnce(mac.promise).mockReturnValueOnce(wsl.promise);
  const view = mount({ device: 'mac' });
  expect(view.result.current.state).toMatchObject({ phase: 'loading', known: false, whole: false });
  expect(fetchThreads).toHaveBeenCalledTimes(1);
  view.rerender({ device: 'wsl' });
  expect(ids(view)).toEqual([]);
  await act(async () => { mac.resolve([thread('mac-thread')]); });
  expect(ids(view)).toEqual([]);
  expect(view.result.current.state.phase).toBe('loading');
  await act(async () => { wsl.resolve([thread('wsl-thread')]); });
  expect(ids(view)).toEqual(['wsl-thread']);
  view.unmount();
});

it('ends in failure on a lost read or no answer, and Retry reads again', async () => {
  vi.useFakeTimers();
  vi.mocked(fetchThreads).mockReturnValueOnce(new Promise(() => {})).mockResolvedValueOnce([thread('a')]);
  const view = mount({ device: null });
  await act(() => vi.advanceTimersByTimeAsync(THREAD_LIST_TIMEOUT_MS));
  expect(view.result.current.state).toMatchObject({ phase: 'failed', known: false });
  await act(async () => { view.result.current.reads.retry(); });
  expect(view.result.current.state).toMatchObject({ phase: 'ready', known: true, whole: true, error: null });
  view.unmount();
  expect(vi.getTimerCount()).toBe(0);
});

it('drops kept rows the device now refuses, and lists the open conversation alone', async () => {
  getThreadCaches().lastThreadLists.set('mac', [thread('secret'), thread('open')]);
  vi.mocked(fetchThreads).mockRejectedValue(new ApiError(403, { code: 'forbidden', message: 'no' } as never));
  vi.mocked(fetchThreadGroup).mockResolvedValue([thread('open'), thread('helper', { rootThreadId: 'open' })]);
  const open = thread('open');
  const view = mount({ device: 'mac', open });
  await act(async () => { await view.result.current.reads.openConversation(open); });
  expect(ids(view).sort()).toEqual(['helper', 'open']);
  expect(view.result.current.state).toMatchObject({ phase: 'ready', whole: false });
  expect(getThreadCaches().lastThreadLists.has('mac')).toBe(false);
  view.unmount();
});

it('never takes a shared workspace\'s list for the device\'s', async () => {
  vi.mocked(fetchWorkspaceThreads).mockResolvedValue([thread('shared')]);
  const view = mount({ device: 'mac', shared: 'app' });
  await waitFor(() => expect(view.result.current.state).toMatchObject({ phase: 'ready', known: true, whole: false }));
  expect(ids(view)).toEqual(['shared']);
  expect(fetchThreads).not.toHaveBeenCalled();
  expect(getThreadCaches().lastThreadLists.has('mac')).toBe(false);
  view.unmount();
});

it('turns again when a refused device list becomes a shared workspace\'s', async () => {
  const shared = deferred<ThreadDto[]>();
  vi.mocked(fetchThreads).mockRejectedValue(new ApiError(403, { code: 'forbidden', message: 'no' } as never));
  vi.mocked(fetchWorkspaceThreads).mockReturnValue(shared.promise);
  const view = mount({ device: 'mac' });
  await waitFor(() => expect(view.result.current.state.phase).toBe('ready'));
  view.rerender({ device: 'mac', shared: 'app' });
  expect(view.result.current.state).toMatchObject({ phase: 'loading', known: false });
  await act(async () => { shared.resolve([thread('shared')]); });
  expect(view.result.current.state).toMatchObject({ phase: 'ready', whole: false });
  expect(ids(view)).toEqual(['shared']);
  view.unmount();
});

it('keeps a newer poll over an older read, and reuses a fresh list for the next conversation', async () => {
  const first = deferred<ThreadDto[]>();
  vi.mocked(fetchThreads).mockReturnValueOnce(first.promise).mockResolvedValue([thread('later')]);
  const view = mount({ device: null });
  act(() => { if (view.result.current.reads.settled(Date.now() + 1)) view.result.current.setThreads([thread('polled')]); });
  await act(async () => { first.resolve([thread('old')]); });
  expect(ids(view)).toEqual(['polled']);
  expect(view.result.current.reads.settled(Date.now() - 1000)).toBe(false);
  await act(async () => { await view.result.current.reads.openConversation(thread('polled')); });
  expect(fetchThreads).toHaveBeenCalledTimes(1);
  await act(async () => { await view.result.current.reads.openConversation(thread('polled'), true); });
  expect(fetchThreads).toHaveBeenCalledTimes(2);
  view.unmount();
});
