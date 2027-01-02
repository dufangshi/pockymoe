import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { RelayPortalSummaryDto, ThreadActionRequestDto, ThreadDetailDto, ThreadDto, ThreadEventEnvelope } from '@pockymoe/shared';
import { DesktopIndexStore, type DesktopDataAdapter } from './store';
vi.mock('../../lib/api', () => ({ connectSupervisorEvents: vi.fn(), deviceRequest: vi.fn(), fetchRelayPortal: vi.fn(), request: vi.fn() }));
vi.mock('./cache', () => ({ readIndex: vi.fn(async () => null), writeIndex: vi.fn(async () => undefined), clearIndex: vi.fn(async () => undefined) }));

const NOW = Date.parse('2027-01-02T12:00:00Z'), RTT = 100;
const ago = (minutes: number) => new Date(NOW - minutes * 60_000).toISOString();
const wait = (ms: number) => new Promise(resolve => setTimeout(resolve, ms));
const ask = (id: string) => ({ id, kind: 'permissionRequest', title: `Run ${id}?`, description: null, createdAt: ago(1), questions: [] }) as unknown as ThreadActionRequestDto;
const row = (id: string, patch: Partial<ThreadDto> = {}) => ({ id, workspaceId: 'w', title: id, status: 'idle', createdAt: ago(9000), updatedAt: ago(5000), lastTurnStartedAt: ago(5001), lastTurnCompletedAt: ago(5000), activeTurnId: null, summaryText: null, lastError: null, ...patch }) as ThreadDto;

/** A device whose answers take `RTT`; `names`: its list names pending requests. */
function device(version: string | null, names: boolean) {
  const threads = new Map<string, ThreadDto>(), requests = new Map<string, ThreadActionRequestDto[]>();
  const sockets: EventTarget[] = [], calls: string[] = [], portal = { ids: ['d'] };
  const get = async (_device: string, path: string) => {
    calls.push(path);
    if (path === 'healthz') { await wait(RTT); if (version === null) throw Object.assign(new Error('unavailable'), { statusCode: 404 }); return { runningVersion: version }; }
    if (path === 'api/workspaces') { await wait(RTT); return []; }
    if (path.startsWith('api/threads?')) {
      const list = [...threads.values()].map(thread => {
        const asked = requests.get(thread.id) ?? [];
        return names && asked.length && thread.status === 'running' ? { ...thread, pendingRequest: { count: asked.length, kind: asked[0]!.kind, id: asked[0]!.id, createdAt: asked[0]!.createdAt } } : { ...thread };
      });
      await wait(RTT); return list;
    }
    if (path.startsWith('api/thread-activity')) return { since: '', hours: 24, threads: [] };
    const id = path.split('/')[2]!.split('?')[0]!, asked = [...(requests.get(id) ?? [])];
    await wait(RTT);
    return { thread: threads.get(id)!, turns: [{ id: `turn-${id}` }], pendingRequests: asked } as unknown as ThreadDetailDto;
  };
  const io = { get, probe: async () => ({ connected: true }),
    portal: async () => ({ devices: portal.ids.map(id => ({ id, ownerUserId: 'account', name: id, connected: true, lastSeenAt: null })) }) as RelayPortalSummaryDto,
    socket: () => { const socket = Object.assign(new EventTarget(), { close: vi.fn(), send: vi.fn(), readyState: WebSocket.CONNECTING }); sockets.push(socket); return socket; },
  } as unknown as DesktopDataAdapter;
  const store = new DesktopIndexStore('account', io);
  const at = (id: string) => store.getSnapshot().threads.find(thread => thread.id === id)!;
  return { store, threads, requests, calls, sockets, portal, at, add: (...rows: ThreadDto[]) => rows.forEach(thread => threads.set(thread.id, thread)),
    asked: (id: string) => at(id).requests.map(request => request.id),
    summaries: () => calls.filter(path => path.startsWith('api/threads/')).map(path => path.split('/')[2]!.split('?')[0]!),
    lists: () => calls.filter(path => path.startsWith('api/threads?')).length };
}
const settle = async (task: Promise<unknown>, ms = 10_000) => { await vi.advanceTimersByTimeAsync(ms); await task; };
const event = (type: string, threadId: string, payload: object, timestamp = new Date(NOW).toISOString()) => ({ type, threadId, timestamp, payload }) as unknown as ThreadEventEnvelope;
const history = (count: number) => Array.from({ length: count }, (_, i) => row(`idle-${i}`));
beforeEach(() => { vi.useFakeTimers(); vi.setSystemTime(NOW); });
afterEach(() => vi.useRealTimers());

describe('a device whose list names pending requests', () => {
  it('reads only the threads that wait or whose ended turn is shown', async () => {
    const d = device('0.14.55', true);
    d.add(...history(40), row('busy', { status: 'running', activeTurnId: 't' }), row('waiting', { status: 'running', activeTurnId: 't2' }), row('failed', { status: 'failed', updatedAt: ago(5), lastTurnCompletedAt: ago(5) }), row('old-failure', { status: 'failed' }));
    d.requests.set('waiting', [ask('a')]);
    await settle(d.store.refresh());
    expect(d.summaries().sort()).toEqual(['failed', 'waiting']);
    expect(d.asked('waiting')).toEqual(['a']);
    expect(d.at('failed').lastTurnId).toBe('turn-failed');
    expect(d.store.getSnapshot().syncedDeviceIds).toEqual(['d']);
    d.store.stop();
  });
  it('follows a request that appears and goes without a new revision or an event', async () => {
    const d = device('0.14.61', true); d.add(row('t', { status: 'running', activeTurnId: 'x' }));
    await settle(d.store.refresh()); expect(d.summaries()).toEqual([]);
    d.requests.set('t', [ask('a')]); await settle(d.store.refreshDevice('d')); expect(d.asked('t')).toEqual(['a']);
    d.requests.set('t', [ask('b')]); await settle(d.store.refreshDevice('d')); expect(d.asked('t')).toEqual(['b']);
    d.requests.delete('t'); await settle(d.store.refreshDevice('d')); expect(d.asked('t')).toEqual([]);
    d.calls.length = 0; await settle(d.store.refreshDevice('d')); expect(d.summaries()).toEqual([]);
    d.store.stop();
  });
  it('asks the version again after the connection dropped, and reads an older one in full', async () => {
    const d = device('0.14.61', true); d.add(...history(3)); await settle(d.store.refresh());
    expect(d.calls.filter(path => path === 'healthz')).toHaveLength(1); expect(d.summaries()).toEqual([]);
    await settle(d.store.refreshDevice('d')); expect(d.calls.filter(path => path === 'healthz')).toHaveLength(1);
    d.sockets[0]!.dispatchEvent(new Event('close')); await settle(d.store.refreshDevice('d'));
    expect(d.calls.filter(path => path === 'healthz')).toHaveLength(2);
    d.store.stop();
  });
});

describe.each([['0.14.54'], ['0.12.73'], [null]])('a device that does not (version %s)', version => {
  it('is listed at once, asked about every open thread, then synced', async () => {
    const d = device(version, false); d.add(...history(20), row('closed', { closedAt: ago(1) }), row('busy', { status: 'running', activeTurnId: 'x' }));
    // Its list may still call a waiting thread idle.
    d.requests.set('idle-7', [ask('late')]); d.requests.set('busy', [ask('a')]);
    const read = d.store.refresh(); await vi.advanceTimersByTimeAsync(RTT + 1);
    expect(d.store.getSnapshot().listedDeviceIds).toEqual(['d']);
    expect(d.store.getSnapshot().threads).toHaveLength(22);
    expect(d.store.getSnapshot().syncedDeviceIds).toEqual([]);
    await settle(read);
    expect(d.summaries()).toHaveLength(21); expect(d.summaries()[0]).toBe('busy'); expect(d.summaries()).not.toContain('closed');
    expect(d.asked('idle-7')).toEqual(['late']); expect(d.asked('busy')).toEqual(['a']);
    expect(d.store.getSnapshot().syncedDeviceIds).toEqual(['d']);
    d.store.stop();
  });
  it('recovers a missed request and a missed answer, without reading idle threads again', async () => {
    const d = device(version, false); d.add(...history(5), row('busy', { status: 'running', activeTurnId: 'x' }));
    await settle(d.store.refresh()); d.calls.length = 0;
    d.requests.set('busy', [ask('a')]);
    await vi.advanceTimersByTimeAsync(60_000); await settle(d.store.refreshDevice('d'));
    expect(d.asked('busy')).toEqual(['a']);
    d.requests.delete('busy');
    await vi.advanceTimersByTimeAsync(60_000); await settle(d.store.refreshDevice('d'));
    expect(d.asked('busy')).toEqual([]); expect(new Set(d.summaries())).toEqual(new Set(['busy']));
    d.store.stop();
  });
});

it('lists a thread that appears while summaries are still being read', async () => {
  const d = device(null, false); d.add(...history(120));
  const read = d.store.refresh(); await vi.advanceTimersByTimeAsync(RTT * 3);
  d.add(row('new')); void d.store.refreshDevice('d'); await vi.advanceTimersByTimeAsync(RTT + 1);
  expect(d.at('new')).toBeDefined(); expect(d.store.getSnapshot().syncedDeviceIds).toEqual([]);
  await settle(read); expect(d.summaries()).toContain('new'); expect(d.summaries()).toHaveLength(121);
  expect(d.store.getSnapshot().syncedDeviceIds).toEqual(['d']);
  d.store.stop();
});
it('reads the list again for an event that arrives during a slow read', async () => {
  const d = device('0.14.61', true); d.add(row('t')); await settle(d.store.refresh());
  const before = d.lists(); const read = d.store.refreshDevice('d');
  vi.setSystemTime(Date.now() + 3000); // the list has been under way for longer than the debounce
  d.add(row('new')); d.store.applyEvent('d', event('thread.turn.started', 'new', { turnId: 'x' }));
  await settle(read); expect(d.lists()).toBe(before + 2); expect(d.at('new')).toBeDefined();
  d.store.stop();
});
it('keeps the other request when one is answered during the summary read', async () => {
  const d = device('0.14.61', true); d.add(row('t', { status: 'running', activeTurnId: 'x' })); d.requests.set('t', [ask('a')]);
  await settle(d.store.refresh()); d.requests.set('t', [ask('a'), ask('b')]);
  const read = d.store.refreshDevice('d'); await vi.advanceTimersByTimeAsync(RTT + 1);
  d.requests.set('t', [ask('b')]); d.store.applyEvent('d', event('thread.request.resolved', 't', { requestId: 'a' }));
  expect(d.at('t').pendingRequest).toBeNull();
  await settle(read); expect(d.asked('t')).toEqual(['b']);
  d.store.stop();
});
it('releases what it kept for deleted threads and a removed device', async () => {
  const d = device(null, false); d.add(...history(30)); await settle(d.store.refresh());
  for (const id of d.threads.keys()) d.store.applyEvent('d', event('thread.turn.completed', id, { turnId: 'x', status: 'completed' }));
  const kept = () => { const s = d.store as unknown as Record<string, { size: number }>; return ['changed', 'detailAt', 'dirtyDetails', 'detailTimers', 'details'].map(name => s[name]!.size); };
  expect(kept()).toEqual([30, 30, 30, 30, 8]);
  for (let i = 1; i < 30; i++) d.threads.delete(`idle-${i}`);
  const read = d.store.refreshDevice('d'); await vi.advanceTimersByTimeAsync(RTT + 1); await read;
  expect(Math.max(...kept())).toBeLessThanOrEqual(1);
  await settle(d.store.refreshActivity('d', true)); expect(d.store.getSnapshot().activity).toHaveProperty('d');
  d.portal.ids = []; await d.store.refresh(); await d.store.refresh();
  const index = d.store.getSnapshot(), s = d.store as unknown as Record<string, { size: number }>;
  expect([index.devices, index.threads, index.syncedDeviceIds, index.listedDeviceIds, Object.keys(index.activity), Object.keys(index.extras)]).toEqual([[], [], [], [], [], []]);
  for (const name of ['changed', 'detailAt', 'dirtyDetails', 'detailTimers', 'details', 'hydration', 'listNames', 'lastList', 'lastActivity', 'pendingLists', 'activityTimers', 'retries', 'sockets', 'requests', 'detailRequests', 'controllers']) expect([name, s[name]!.size]).toEqual([name, 0]);
  d.store.stop();
});
it('keeps the same rows when a poll of the account changes nothing', async () => {
  const d = device('0.14.61', true); d.add(...history(3)); await settle(d.store.refresh());
  const before = d.store.getSnapshot();
  await (d.store as unknown as { refreshPortal(): Promise<void> }).refreshPortal();
  expect(d.store.getSnapshot()).toBe(before);
  d.store.stop();
});
