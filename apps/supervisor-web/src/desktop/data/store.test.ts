import { afterEach, describe, expect, it, vi } from 'vitest';
import type { RelayPortalSummaryDto, ThreadDetailDto, ThreadDto, ThreadEventEnvelope, WorkspaceDto } from '@pockymoe/shared';
import { mergeRows } from './merge';
import { DesktopIndexStore, type DesktopDataAdapter } from './store';
import { plainSummary, summarizeThread, unread } from './types';
import { buildActivityItems, buildActivitySnapshot } from './activity';
vi.mock('../../lib/api', () => ({ connectSupervisorEvents: vi.fn(), deviceRequest: vi.fn(), fetchRelayPortal: vi.fn(), request: vi.fn() }));
const thread = (id: string, patch: Partial<ThreadDto> = {}): ThreadDto => ({ id, workspaceId: 'w', title: id, provider: 'codex', model: 'gpt', status: 'idle', isPinned: false, createdAt: '2026-10-01T00:00:00Z', updatedAt: '2026-10-30T00:00:00Z', lastTurnStartedAt: null, lastTurnCompletedAt: null, activeTurnId: null, summaryText: null, lastError: null, ...patch } as ThreadDto);
function setup(listed: { ids: string[] } = { ids: ['a', 'b'] }, options: ConstructorParameters<typeof DesktopIndexStore>[2] = {}) {
  const sockets: WebSocket[] = [];
  const socketDevices: string[] = [];
  const online = new Map<string, boolean>();
  const get = vi.fn(async (_device: string, path: string) => {
    if (path === 'api/workspaces') return [{ id: 'w', label: 'Project', createdAt: '', lastOpenedAt: null, isFavorite: false, hostId: 'h', absPath: '/project' } satisfies WorkspaceDto];
    if (path.startsWith('api/threads?')) return [thread('same')];
    if (path.startsWith('api/thread-activity')) return { since: '', hours: 24, threads: [] };
    if (path.startsWith('api/threads/')) return { thread: thread('same'), turns: [], pendingRequests: [{ id: 'input', kind: 'requestUserInput', title: 'Choose a path', createdAt: '2026-11-01T00:00:00Z' }] } as unknown as ThreadDetailDto;
    return {};
  });
  const probe = vi.fn(async (id: string) => ({ connected: online.get(id) ?? true }));
  const portal = vi.fn(async () => ({ devices: listed.ids.map(id => ({ id, ownerUserId: 'account', name: id, connected: online.get(id) ?? true, lastSeenAt: null })) }) as RelayPortalSummaryDto);
  const io = {
    portal, get, probe,
    socket: (deviceId: string) => { const socket = Object.assign(new EventTarget(), { close: vi.fn(), send: vi.fn(), readyState: WebSocket.CONNECTING }) as unknown as WebSocket; sockets.push(socket); socketDevices.push(deviceId); return socket; },
  };
  return { store: new DesktopIndexStore('account', io as unknown as DesktopDataAdapter, options), get, sockets, socketDevices, probe, portal, online };
}
const closed = (socket: WebSocket) => vi.mocked(socket.close).mock.calls.length > 0;
const open = (sockets: WebSocket[], devices: string[]) => devices.filter((_, index) => !closed(sockets[index]!)).sort();
afterEach(() => vi.useRealTimers());
describe('desktop cached index', () => {
  it('keeps native summaries plain, bounded and free of recognizable credentials', () => {
    expect(plainSummary('<b>Done</b>\nnext line')).toBe('Done');
    expect(plainSummary('Bearer ' + 'x'.repeat(32))).toBe('Bearer [redacted]');
    expect(plainSummary('api_key=' + 'x'.repeat(32))).toBe('api_key=[redacted]');
    expect(plainSummary('x'.repeat(200))).toHaveLength(140);
  });
  it('does not mark imported history unread on first observation, but observes a later completion', () => {
    const row = summarizeThread('a', thread('history', { lastTurnCompletedAt: '2026-10-01T00:00:00Z' }));
    expect(row.lastViewedAt).toBeNull(); expect(unread(row)).toBe(false);
    expect(unread({ ...row, lastTurnCompletedAt: '2026-11-01T00:00:00Z' })).toBe(true);
  });
  it('retains unchanged identities even when response property order differs', () => {
    const previous = [{ id: 'a', value: { x: 1, y: 2 } }];
    expect(mergeRows(previous, [{ value: { y: 2, x: 1 }, id: 'a' }], row => row.id)).toBe(previous);
    expect(mergeRows(previous, [{ id: 'a', value: { x: 2, y: 2 } }], row => row.id)[0]).not.toBe(previous[0]);
  });
  it('isolates equal thread IDs across devices and recovers cold input requests', async () => {
    const { store, get } = setup(); await store.refresh();
    expect(store.getSnapshot().threads.map(row => row.key)).toEqual(['a:same', 'b:same']);
    expect(store.getSnapshot().threads.every(row => row.requests[0]?.kind === 'input')).toBe(true);
    const previous = store.getSnapshot().threads[0]; get.mockClear(); await store.refreshDevice('a');
    expect(store.getSnapshot().threads.find(row => row.key === 'a:same')).toBe(previous);
    expect(get.mock.calls.filter(([, path]) => path.startsWith('api/threads/'))).toHaveLength(0);
    store.stop();
  });
  it('drops a device the account no longer lists, with its threads, on the second poll', async () => {
    const listed = { ids: ['a', 'b'] };
    const { store } = setup(listed); await store.refresh();
    listed.ids = ['a']; await store.refresh();
    // One poll may be a list read during a reconnect: offline, still there.
    expect(store.getSnapshot().devices.find(row => row.id === 'b')).toMatchObject({ connected: false, missingFromPortal: true });
    await store.refresh();
    expect(store.getSnapshot().devices.map(row => row.id)).toEqual(['a']);
    expect(store.getSnapshot().threads.map(row => row.key)).toEqual(['a:same']);
    expect(store.getSnapshot().workspaces.map(row => row.deviceId)).toEqual(['a']);
    // Listed again (a transient omission): it comes back as a normal device.
    listed.ids = ['a', 'b']; await store.refresh();
    expect(store.getSnapshot().devices.find(row => row.id === 'b')).toMatchObject({ connected: true, missingFromPortal: false });
    store.stop();
  });
  it('forgets a device the reader removed at once', async () => {
    const { store, sockets } = setup(); await store.refresh();
    store.forgetDevice('b');
    expect(store.getSnapshot().devices.map(row => row.id)).toEqual(['a']);
    expect(store.getSnapshot().threads.map(row => row.key)).toEqual(['a:same']);
    expect(store.getSnapshot().workspaces.map(row => row.deviceId)).toEqual(['a']);
    expect(sockets.filter(socket => vi.mocked(socket.close).mock.calls.length > 0)).toHaveLength(1);
    store.stop();
  });
  it('drops high-volume events and updates only the addressed row', async () => {
    const { store } = setup(); await store.refresh();
    const previous = store.getSnapshot().threads, notify = vi.fn(); store.subscribe(notify);
    store.applyEvent('a', { type: 'thread.output.delta', threadId: 'same' } as ThreadEventEnvelope);
    expect(notify).not.toHaveBeenCalled();
    store.applyEvent('a', { type: 'thread.turn.completed', threadId: 'same', timestamp: '2026-11-01T00:00:00Z', payload: { turnId: 'turn', status: 'completed', error: null } });
    expect(store.getSnapshot().threads[1]).toBe(previous[1]); expect(unread(store.getSnapshot().threads[0]!)).toBe(true);
    store.markRead('a:same'); expect(unread(store.getSnapshot().threads[0]!)).toBe(false); store.stop();
  });
  it('clears a cached active turn when a terminal thread update arrives', async () => {
    const { store } = setup(); await store.refresh();
    const previous = store.getSnapshot().threads[0]!;
    store.applyEvent('a', { type: 'thread.turn.started', threadId: 'same', timestamp: '2026-11-01T00:00:00Z', payload: { turnId: 'turn' } });
    expect(store.getSnapshot().threads[0]!.activeTurnId).toBe('turn');
    store.applyEvent('a', { type: 'thread.updated', threadId: 'same', timestamp: '2026-11-01T00:01:00Z', payload: { status: 'idle', turnId: 'turn' } });
    const current = store.getSnapshot().threads[0]!;
    expect(current.activeTurnId).toBeNull();
    expect(current.lastTurnId).toBe('turn');
    expect(current.lastTurnCompletedAt).toBe('2026-11-01T00:01:00Z');
    expect(current).not.toBe(previous);
    store.stop();
  });
  describe('a thread the device reports stopped', () => {
    const answer = (get: ReturnType<typeof setup>['get'], row: ThreadDto) => get.mockImplementation(async (_device: string, path: string) =>
      path.startsWith('api/threads?') ? [row] : path.startsWith('api/threads/') ? { thread: row, turns: [], pendingRequests: [] } as unknown as ThreadDetailDto : [] as never);
    const at = (second: number) => `2026-11-01T00:00:0${second}Z`;
    const running = (store: DesktopIndexStore) => store.applyEvent('a', { type: 'thread.turn.started', threadId: 'same', timestamp: at(5), payload: { turnId: 'turn' } });
    const status = (store: DesktopIndexStore) => store.getSnapshot().threads.find(row => row.key === 'a:same')!.status;
    it('replaces a row whose last event is later than the stored time', async () => {
      const { store, get } = setup(); await store.refresh(); running(store);
      answer(get, thread('same', { status: 'interrupted', updatedAt: at(2) }));
      await store.refreshDevice('a');
      expect(status(store)).toBe('interrupted'); store.stop();
    });
    it('keeps what an event said while the list was being read', async () => {
      const { store, get } = setup(); await store.refresh();
      answer(get, thread('same', { status: 'idle', updatedAt: at(2) }));
      const read = store.refreshDevice('a'); running(store); await read;
      expect(status(store)).toBe('running'); store.stop();
    });
    it('hears the stop after an approval was withdrawn, and reads the list for an event older than its row', async () => {
      const { store, get } = setup(); await store.refresh(); running(store);
      store.applyEvent('a', { type: 'thread.request.resolved', threadId: 'same', timestamp: at(7), payload: { requestId: 'input' } } as ThreadEventEnvelope);
      store.applyEvent('a', { type: 'thread.updated', threadId: 'same', timestamp: at(6), payload: { status: 'interrupted', turnId: 'turn' } });
      expect(status(store)).toBe('interrupted');
      vi.useFakeTimers(); get.mockClear();
      store.applyEvent('a', { type: 'thread.updated', threadId: 'same', timestamp: at(1), payload: { status: 'idle' } });
      expect(status(store)).toBe('interrupted');
      await vi.advanceTimersByTimeAsync(2100);
      expect(get.mock.calls.some(([, path]) => path.startsWith('api/threads?'))).toBe(true); store.stop();
    });
  });
  it('does not mark a lost backend response as a newly completed turn', async () => {
    const { store } = setup(); await store.refresh();
    const completed = store.getSnapshot().threads[0]!.lastTurnCompletedAt;
    store.applyEvent('a', { type: 'thread.turn.completed', threadId: 'same', timestamp: '2026-11-01T00:00:00Z', payload: { turnId: 'turn', status: 'recovering', error: 'Connection lost' } });
    expect(store.getSnapshot().threads[0]).toMatchObject({ status: 'recovering', activeTurnId: null, lastTurnCompletedAt: completed });
    store.stop();
  });
  it('preserves a warm tree during revalidation', async () => {
    const { store } = setup(); await store.refresh();
    const sizes: number[] = []; store.subscribe(() => sizes.push(store.getSnapshot().threads.length)); await store.refresh();
    expect(sizes.every(size => size === 2)).toBe(true); store.stop();
  });
  it('refreshes activity only while the map is visible and debounces completion by 2s', async () => {
    vi.useFakeTimers();
    const { store, get } = setup(); await store.refresh(); get.mockClear();
    store.applyEvent('a', { type: 'thread.turn.completed', threadId: 'same', timestamp: '2026-11-01T00:00:00Z', payload: { turnId: 'turn', status: 'completed', error: null } });
    await vi.advanceTimersByTimeAsync(2500);
    expect(get.mock.calls.some(([, path]) => path.startsWith('api/thread-activity'))).toBe(false);
    store.setMapVisible(true); await vi.advanceTimersByTimeAsync(0); get.mockClear();
    store.applyEvent('a', { type: 'thread.turn.completed', threadId: 'same', timestamp: '2026-11-01T00:01:00Z', payload: { turnId: 'turn2', status: 'completed', error: null } });
    await vi.advanceTimersByTimeAsync(1999); expect(get.mock.calls.some(([, path]) => path.startsWith('api/thread-activity'))).toBe(false);
    await vi.advanceTimersByTimeAsync(1); expect(get.mock.calls.filter(([, path]) => path.startsWith('api/thread-activity'))).toHaveLength(1);
    store.setMapVisible(false); get.mockClear(); await vi.advanceTimersByTimeAsync(60_000);
    expect(get.mock.calls.some(([, path]) => path.startsWith('api/thread-activity'))).toBe(false); store.stop();
  });
  it('uses the same needs-you/failed/unread order for host and map attention', async () => {
    const { store } = setup(); await store.refresh();
    store.applyEvent('a', { type: 'thread.request.resolved', threadId: 'same', timestamp: '2026-11-01T01:00:00Z', payload: { requestId: 'input' } });
    store.applyEvent('a', { type: 'thread.turn.failed', threadId: 'same', timestamp: '2026-11-01T01:01:00Z', payload: { turnId: 'failed', error: '<b>Failure</b>\nsecret second line' } });
    const items = buildActivityItems(store.getSnapshot(), Date.parse('2026-11-01T02:00:00Z'));
    expect(items.map(item => item.state)).toEqual(['needsInput', 'failed']);
    expect(items[1]?.resultSummary).toBe('Failure');
    expect(buildActivitySnapshot(store.getSnapshot(), 'a:same', false).focusedThreadKey).toBeNull(); store.stop();
  });
});

it('clears a pulse edge before another reminder on the same thread', async () => {
  vi.useFakeTimers();
  const { store } = setup(); await store.refresh(); store.setMapVisible(true);
  const pulses: string[][] = []; store.subscribe(() => pulses.push([...store.getSnapshot().pulseKeys]));
  for (const [index, timestamp] of ['2026-11-01T01:00:00Z', '2026-11-01T01:01:00Z'].entries()) store.applyEvent('a', { type: 'thread.turn.completed', threadId: 'same', timestamp, payload: { turnId: `turn${index}`, status: 'completed', error: null } });
  expect(pulses.some(keys => keys.length === 0)).toBe(true);
  await vi.advanceTimersByTimeAsync(20); expect(store.getSnapshot().pulseKeys).toContain('a:same');
  store.stop(); vi.useRealTimers();
});

it('loads current full action definitions from the addressed device on every decision', async () => {
  const { store, get } = setup(); await store.refresh(); get.mockClear();
  await store.loadRequestDetail('b', 'same'); await store.loadRequestDetail('b', 'same');
  expect(get.mock.calls.map(([device, path]) => [device, path])).toEqual([
    ['b', 'api/threads/same?view=full&limit=1'], ['b', 'api/threads/same?view=full&limit=1'],
  ]);
  store.stop();
});

it('keeps snapshot durations in milliseconds even beyond an hour', () => {
  const started = '2026-11-01T00:00:00Z', completed = '2026-11-01T01:26:10Z';
  const row = summarizeThread('a', thread('long', { status: 'idle', lastTurnStartedAt: started, lastTurnCompletedAt: completed }));
  const index = { accountId: 'account', devices: [], workspaces: [], threads: [{ ...row, firstIndexedCompletedAt: null }] } as unknown as import('./types').DesktopIndex;
  expect(buildActivitySnapshot(index, null, false).items[0]?.durationMs).toBe(5_170_000);
});

describe('presence and live sockets', () => {
  it('reads presence from the portal without asking any device', async () => {
    const { store, probe, online } = setup();
    online.set('b', false);
    await store.refresh();
    expect(probe).not.toHaveBeenCalled();
    expect(store.getSnapshot().devices.map(row => `${row.id}:${row.connected}`)).toEqual(['a:true', 'b:false']);
    store.stop();
  });
  it('checks a device for real only when asked, and follows the answer', async () => {
    const { store, probe, online, sockets, socketDevices } = setup();
    await store.refresh();
    online.set('b', false);
    expect(await store.probeDevice('b')).toBe(false);
    expect(probe).toHaveBeenCalledTimes(1);
    expect(store.getSnapshot().devices.find(row => row.id === 'b')?.connected).toBe(false);
    expect(open(sockets, socketDevices)).toEqual(['a']);
    online.set('b', true);
    expect(await store.probeDevice('b')).toBe(true);
    expect(open(sockets, socketDevices)).toEqual(['a', 'b']);
    // A device the account does not list is not asked.
    expect(await store.probeDevice('unknown')).toBe(false);
    expect(probe).toHaveBeenCalledTimes(2);
    store.stop();
  });
  it('keeps sockets only for focused devices in a browser, and for all of them while the map shows', async () => {
    vi.useFakeTimers();
    const { store, sockets, socketDevices } = setup({ ids: ['a', 'b', 'c'] }, { liveDevices: 'focused' });
    await store.refresh();
    expect(sockets).toHaveLength(0);
    const release = store.focusDevices(['b']);
    await vi.advanceTimersByTimeAsync(0);
    expect(open(sockets, socketDevices)).toEqual(['b']);
    // A release followed by the same focus in one render keeps the socket.
    release(); const again = store.focusDevices(['b']);
    await vi.advanceTimersByTimeAsync(0);
    expect(sockets).toHaveLength(1); expect(open(sockets, socketDevices)).toEqual(['b']);
    store.setMapVisible(true);
    await vi.advanceTimersByTimeAsync(0);
    expect(open(sockets, socketDevices)).toEqual(['a', 'b', 'c']);
    store.setMapVisible(false); again();
    await vi.advanceTimersByTimeAsync(29_000);
    expect(open(sockets, socketDevices)).toEqual(['a', 'b', 'c']);
    await vi.advanceTimersByTimeAsync(1_000);
    expect(open(sockets, socketDevices)).toEqual([]);
    // Nothing reopens them, not even the list refresh.
    sockets.forEach(socket => socket.dispatchEvent(new Event('close')));
    await store.refresh(); await vi.advanceTimersByTimeAsync(20_000);
    expect(sockets).toHaveLength(3);
    // A focused device whose socket drops reconnects.
    store.focusDevices(['a']); await vi.advanceTimersByTimeAsync(0);
    expect(sockets).toHaveLength(4);
    sockets[3]!.close(); sockets[3]!.dispatchEvent(new Event('close'));
    await vi.advanceTimersByTimeAsync(1_000);
    expect(open(sockets, socketDevices)).toEqual(['a']); expect(sockets).toHaveLength(5);
    store.stop();
  });
  it('keeps every online device live for the desktop and mobile hosts', async () => {
    const { store, sockets, socketDevices } = setup({ ids: ['a', 'b'] });
    await store.refresh();
    expect(open(sockets, socketDevices)).toEqual(['a', 'b']);
    store.stop();
  });
  it('pings open sockets every 15 s, not every 2 s', async () => {
    vi.useFakeTimers();
    const { store, sockets } = setup({ ids: ['a'] });
    store.start(); await vi.advanceTimersByTimeAsync(0);
    const socket = sockets[0]!;
    Object.assign(socket, { readyState: WebSocket.OPEN });
    socket.dispatchEvent(new Event('open'));
    const pings = () => vi.mocked(socket.send).mock.calls.filter(([data]) => String(data).includes('supervisor.ping')).length;
    await vi.advanceTimersByTimeAsync(14_999);
    expect(pings()).toBe(0);
    await vi.advanceTimersByTimeAsync(1);
    expect(pings()).toBe(1);
    // Answered pings keep the socket; it is replaced only after three unanswered ones.
    socket.dispatchEvent(new MessageEvent('message', { data: '{}' }));
    await vi.advanceTimersByTimeAsync(30_000);
    expect(closed(socket)).toBe(false);
    await vi.advanceTimersByTimeAsync(15_000);
    expect(closed(socket)).toBe(true);
    store.stop();
  });
});

describe('each device list', () => {
  const answers = (patch: (device: string, path: string) => Promise<unknown> | undefined, get: ReturnType<typeof setup>['get']) => {
    const original = get.getMockImplementation()!;
    get.mockImplementation(((device: string, path: string) => patch(device, path) ?? original(device, path)) as typeof original);
  };
  const reads = (store: DesktopIndexStore) => store.getSnapshot().listReads;

  it('marks only the device that could not be read, and keeps its rows through a retry', async () => {
    const { store, get } = setup(); await store.refresh();
    let fail = true;
    answers((device, path) => fail && device === 'a' && path.startsWith('api/threads?') ? Promise.reject(new Error('locked')) : undefined, get);
    await store.refresh();
    expect(reads(store)).toEqual({ a: { state: 'error', error: 'locked' } });
    expect(store.getSnapshot().threads.map(row => row.key)).toEqual(['a:same', 'b:same']);
    fail = false;
    const retried = store.retryDevice('a');
    expect(reads(store)).toEqual({ a: { state: 'loading' } });
    await retried; await store.refreshDevice('a');
    expect(reads(store)).toEqual({});
    store.stop();
  });
  it('reads a retried online device without waiting for its presence check', async () => {
    const { store, get, probe } = setup(); await store.refresh(); get.mockClear();
    probe.mockImplementation(() => new Promise(() => {}));
    void store.retryDevice('a');
    expect(get.mock.calls.some(([device, path]) => device === 'a' && path.startsWith('api/threads?'))).toBe(true);
    store.stop();
  });
  it('counts the rows of a device that came back as cached until its list is read', async () => {
    const { store, get, online } = setup(); await store.refresh();
    online.set('a', false); await store.refresh(); expect(reads(store)).toEqual({});
    let answer = () => {};
    answers((device, path) => device === 'a' && path.startsWith('api/threads?') ? new Promise(resolve => { answer = () => resolve([thread('same')]); }) : undefined, get);
    online.set('a', true); const refreshed = store.refresh();
    await vi.waitFor(() => expect(reads(store)).toEqual({ a: { state: 'loading' } }));
    answer(); await refreshed;
    expect(reads(store)).toEqual({}); store.stop();
  });
  it('clears a failed device list once the list is read, by a quiet refresh too', async () => {
    const { store, portal } = setup(); portal.mockRejectedValueOnce(new Error('down'));
    await store.refresh(false); expect(store.getSnapshot()).toMatchObject({ error: 'down', devices: [] });
    await store.refresh(false); expect(store.getSnapshot()).toMatchObject({ error: null, refreshing: false }); store.stop();
  });
  it('lists threads before a slow workspace list: at once under known names, after a moment without', async () => {
    vi.useFakeTimers();
    const { store, get } = setup({ ids: ['a'] });
    let name = () => {};
    const row = { id: 'w', label: 'Project', createdAt: '', lastOpenedAt: null, isFavorite: false, hostId: 'h', absPath: '/project' };
    let label = 'Project';
    answers((_device, path) => path === 'api/workspaces' ? new Promise(resolve => { name = () => resolve([{ ...row, label }]); }) : undefined, get);
    const first = store.refresh(); await vi.advanceTimersByTimeAsync(900);
    expect(store.getSnapshot().listedDeviceIds).toEqual([]);
    await vi.advanceTimersByTimeAsync(200);
    expect(store.getSnapshot()).toMatchObject({ listedDeviceIds: ['a'], threads: [{ key: 'a:same' }], workspaces: [] });
    expect(store.getSnapshot().devices[0]).not.toHaveProperty('workspacesListed');
    name(); await vi.advanceTimersByTimeAsync(0); await first;
    expect(store.getSnapshot().workspaces.map(workspace => workspace.label)).toEqual(['Project']);
    expect(store.getSnapshot().devices[0]).toMatchObject({ workspacesListed: true });
    const before = store.getSnapshot().devices[0]!.cachedAt; label = 'Renamed';
    await vi.advanceTimersByTimeAsync(1000);
    const second = store.refreshDevice('a'); await vi.advanceTimersByTimeAsync(0);
    expect(store.getSnapshot().devices[0]!.cachedAt).not.toBe(before);
    expect(store.getSnapshot().workspaces.map(workspace => workspace.label)).toEqual(['Project']);
    name(); await vi.advanceTimersByTimeAsync(0); await second;
    expect(store.getSnapshot().workspaces.map(workspace => workspace.label)).toEqual(['Renamed']);
    store.stop();
  });
  it('lists threads when the workspace list fails', async () => {
    const { store, get } = setup({ ids: ['a'] });
    answers((_device, path) => path === 'api/workspaces' ? Promise.reject(new Error('locked')) : undefined, get);
    await store.refresh();
    expect(store.getSnapshot()).toMatchObject({ listedDeviceIds: ['a'], listReads: {}, threads: [{ key: 'a:same' }] });
    expect(store.getSnapshot().devices[0]).not.toHaveProperty('workspacesListed'); store.stop();
  });
  it('tells a device with no workspaces from one whose workspaces were not read, through later polls and failures', async () => {
    const { store, get } = setup({ ids: ['a'] });
    let fail = false;
    answers((_device, path) => path === 'api/workspaces' ? fail ? Promise.reject(new Error('locked')) : Promise.resolve([]) : undefined, get);
    await store.refresh();
    expect(store.getSnapshot()).toMatchObject({ workspaces: [], devices: [{ workspacesListed: true }] });
    fail = true; await store.refresh();
    expect(store.getSnapshot()).toMatchObject({ workspaces: [], devices: [{ workspacesListed: true }] }); store.stop();
  });
});
