import { DesktopStoreContext } from '../desktop/data/context';
import type { DesktopIndexStore, DesktopIndex } from '../desktop/data';
import { act, renderHook, waitFor } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { ThreadDto, WorkspaceDto } from '@pockymoe/shared';
import { relayModeActive, request } from '../lib/api';
import { createIndexMapper, indexListState, mapDevice, useThreadMapDevices } from './ThreadMapHost';

vi.mock('../lib/api', () => ({ request: vi.fn(), relayModeActive: vi.fn(() => true) }));

const thread = (id: string, extra: Partial<ThreadDto> = {}): ThreadDto => ({
  id, workspaceId: 'w1', provider: 'codex', title: id, status: 'idle', ...extra,
}) as ThreadDto;
const workspaces = [{ id: 'w1', label: 'app', absPath: '/src/app' }] as WorkspaceDto[];

describe('mapDevice', () => {
  it('folds agent threads into their root and sums their activity', () => {
    const device = mapDevice('laptop', 'Laptop', workspaces, [
      thread('root', { agentId: 'claude-code', model: 'opus', createdAt: '2026-10-01T00:00:00Z', lastTurnCompletedAt: '2026-10-15T08:00:00Z' }),
      thread('child', { parentThreadId: 'root', rootThreadId: 'root', status: 'running', lastTurnStartedAt: '2026-10-16T09:00:00Z' }),
      thread('grandchild', { parentThreadId: 'child', rootThreadId: 'root' }),
      thread('orphan', { parentThreadId: 'gone', rootThreadId: 'gone', workspaceId: 'w2' }),
    ], { since: '', hours: 24, threads: [
      { threadId: 'root', turns: 10, activeMs: 60_000, totalMs: 600_000, hourlyMs: [0, 60_000], lastPrompt: 'ship it',
        tokenUsage: { totalTokens: 1000, inputTokens: 900, cachedInputTokens: 500, outputTokens: 100, reasoningOutputTokens: 0 },
        priceEstimate: { currency: 'USD', totalUsd: 1, inputUsd: 0.5, cachedInputUsd: 0.25, outputUsd: 0.25 } },
      { threadId: 'child', turns: 3, activeMs: 120_000, totalMs: 120_000, hourlyMs: [120_000, 0], lastPrompt: 'agent prompt',
        tokenUsage: { totalTokens: 200, inputTokens: 150, cachedInputTokens: 0, outputTokens: 50, reasoningOutputTokens: 10 },
        priceEstimate: { currency: 'USD', totalUsd: 0.5, inputUsd: 0.2, cachedInputUsd: 0, outputUsd: 0.3 }, pricePartial: true },
    ] });
    // The sidebar can list the orphan, but there is no root to put on the map.
    expect(device.workspaces.map(workspace => workspace.label)).toEqual(['app']);
    expect(device.href).toBe('/devices/laptop/workspaces');
    expect(device.workspaces[0]?.href).toBe('/devices/laptop/threads?workspaceId=w1');
    expect(device.workspaces[0]!.threads).toEqual([expect.objectContaining({
      key: 'laptop:root', href: '/devices/laptop/threads/root', agent: 'claude', agentName: 'Claude',
      running: true, turns: 13, activeMs: 180_000, agentThreads: 2,
      // Totals and the hourly strip add up the family; the prompt and dates are the person's thread.
      totalMs: 720_000, hourlyMs: [120_000, 60_000], model: 'opus', lastPrompt: 'ship it',
      createdAt: '2026-10-01T00:00:00Z', lastActiveAt: '2026-10-16T09:00:00Z',
      tokenUsage: { totalTokens: 1200, inputTokens: 1050, cachedInputTokens: 500, cacheWriteInputTokens: 0, outputTokens: 150, reasoningOutputTokens: 10 },
      priceEstimate: { totalUsd: 1.5, inputUsd: 0.7, cachedInputUsd: 0.25, cacheWriteInputUsd: 0, outputUsd: 0.55 },
      pricePartial: true,
    })]);
    // Opening the tile up shows each agent thread on its own.
    expect(device.workspaces[0]!.threads[0]!.children!.map(child => [child.key, child.turns, child.priceEstimate?.totalUsd])).toEqual([
      ['laptop:child', 3, 0.5], ['laptop:grandchild', 0, undefined],
    ]);
  });

  it('folds agent threads working in another workspace into their conversation, like the sidebar', () => {
    const device = mapDevice(null, 'This device', [...workspaces, { id: 'w2', label: 'docs', absPath: '/src/docs' }] as WorkspaceDto[], [
      thread('root', { title: 'Rebuild the home page' }),
      thread('beside', { parentThreadId: 'root', rootThreadId: 'root' }),
      thread('docs', { parentThreadId: 'root', rootThreadId: 'root', workspaceId: 'w2', title: 'Update docs' }),
      thread('docs-helper', { parentThreadId: 'docs', rootThreadId: 'root', workspaceId: 'w2' }),
      thread('back-home', { parentThreadId: 'docs', rootThreadId: 'root' }),
      // A conversation started in docs is that workspace's only tile.
      thread('docs-root', { workspaceId: 'w2', title: 'Proofread' }),
    ], { since: '', hours: 24, threads: [
      { threadId: 'root', turns: 2, activeMs: 1000, totalMs: 1000 },
      { threadId: 'docs', turns: 5, activeMs: 50_000, totalMs: 50_000 },
      { threadId: 'docs-helper', turns: 1, activeMs: 7000, totalMs: 7000 },
      { threadId: 'back-home', turns: 1, activeMs: 3000, totalMs: 3000 },
    ] });
    const [app, docs] = device.workspaces;
    expect(app!.threads.map(tile => [tile.key, tile.turns, tile.activeMs, tile.agentThreads, tile.from])).toEqual([
      ['local:root', 9, 61_000, 4, undefined],
    ]);
    expect(app!.threads[0]!.children!.map(child => child.key)).toEqual(['local:beside', 'local:docs', 'local:docs-helper', 'local:back-home']);
    expect(docs!.threads.map(tile => tile.key)).toEqual(['local:docs-root']);
  });

  it('lists the same conversations as the sidebar: roots of the workspace, never agent threads', () => {
    const list = [
      ...Array.from({ length: 8 }, (_, index) => thread(`root-${index}`)),
      // A busy conversation, its agent threads mostly closed, two working elsewhere.
      ...Array.from({ length: 30 }, (_, index) => thread(`agent-${index}`, { parentThreadId: 'root-0', rootThreadId: 'root-0',
        workspaceId: index < 2 ? 'w2' : 'w1', closedAt: index % 3 ? '2026-11-01' : null })),
      // Agent threads of a deleted conversation and of one started in another workspace.
      ...Array.from({ length: 12 }, (_, index) => thread(`left-${index}`, { parentThreadId: 'deleted', rootThreadId: 'deleted' })),
      thread('elsewhere'), thread('visitor', { parentThreadId: 'elsewhere', rootThreadId: 'elsewhere', workspaceId: 'w1' }),
    ].map(item => item.id === 'elsewhere' ? { ...item, workspaceId: 'w2' } : item);
    const device = mapDevice(null, 'This device', workspaces, list, null);
    const app = device.workspaces.find(workspace => workspace.id === 'w1')!;
    expect(app.threads.map(tile => tile.key)).toEqual(Array.from({ length: 8 }, (_, index) => `local:root-${index}`));
    // Every agent thread of the conversation counts, closed ones and those working elsewhere included.
    expect(app.threads[0]).toMatchObject({ agentThreads: 30 });
    expect(app.threads[0]!.children).toHaveLength(30);
    expect(device.workspaces.find(workspace => workspace.id === 'w2')!.threads.map(tile => [tile.key, tile.agentThreads])).toEqual([['local:elsewhere', 1]]);
  });

  it('leaves turns and run time unknown without activity', () => {
    const device = mapDevice(null, 'This device', workspaces, [thread('a')], null);
    expect(device.workspaces[0]!.threads[0]).toMatchObject({ key: 'local:a', href: '/threads/a', turns: null, activeMs: null });
  });
});

/** What the relay lists: this account's devices, unless another owner is named. */
const portal = (...devices: { id: string; name?: string; connected?: boolean; ownerUserId?: string }[]) => ({ user: { id: 'me' },
  devices: devices.map(device => ({ ownerUserId: 'me', name: device.id, connected: true, ...device })) });
const never = () => new Promise<never>(() => {});
const states = (devices: { id: string; state: string }[]) => devices.map(device => [device.id, device.state]);

describe('useThreadMapDevices', () => {
  beforeEach(() => {
    vi.mocked(request).mockReset();
    vi.mocked(relayModeActive).mockReturnValue(true);
  });

  it('reads online devices once opened, keeps offline ones unread, leaves out those of other people and tolerates old Supervisors', async () => {
    vi.mocked(request).mockImplementation(async (path) => {
      const url = String(path);
      if (url === 'relay/portal') return portal({ id: 'laptop', name: 'Laptop' }, { id: 'old', name: 'Old' }, { id: 'server', name: 'Server', connected: false }, { id: 'theirs', ownerUserId: 'someone' });
      if (url.endsWith('/api/workspaces')) return workspaces;
      if (url.includes('/api/threads?')) return [thread(url.includes('/old/') ? 'b' : 'a')];
      if (url.includes('/old/')) throw new Error('404');
      return { since: '', hours: 24, threads: [{ threadId: 'a', turns: 5, activeMs: 1000 }] };
    });
    const { result, rerender } = renderHook(({ open }) => useThreadMapDevices(open), { initialProps: { open: false } });
    expect(request).not.toHaveBeenCalled();
    rerender({ open: true });
    await waitFor(() => expect(result.current.devices.filter(device => device.state === 'ready')).toHaveLength(2));
    expect(result.current.devices.map(device => [device.id, device.state])).toEqual([['laptop', 'ready'], ['old', 'ready'], ['server', 'offline']]);
    await waitFor(() => expect(result.current.devices[0]!.workspaces[0]!.threads[0]).toMatchObject({ turns: 5, activeMs: 1000 }));
    expect(result.current.devices[1]!.workspaces[0]!.threads[0]).toMatchObject({ turns: null, activeMs: null });
    expect(vi.mocked(request).mock.calls.map(([path]) => path)).toContain('relay/devices/laptop/api/thread-activity?hours=24');
    expect(vi.mocked(request).mock.calls.some(([path]) => String(path).includes('/server/') || String(path).includes('/theirs/'))).toBe(false);
  });

  it('lands devices that answer together in one change, so the map does not rearrange once per device', async () => {
    vi.mocked(request).mockImplementation(async (path) => {
      const url = String(path);
      if (url === 'relay/portal') return portal({ id: 'a' }, { id: 'b' }, { id: 'c' });
      return url.includes('thread-activity') ? { threads: [] } : [];
    });
    const seen: string[] = [];
    const { result } = renderHook(() => { const value = useThreadMapDevices(true); seen.push(value.devices.map(device => device.state).join()); return value; });
    await waitFor(() => expect(result.current.devices.map(device => device.state)).toEqual(['ready', 'ready', 'ready']));
    expect(new Set(seen.filter(Boolean))).toEqual(new Set(['loading,loading,loading', 'ready,ready,ready']));
  });
  it('draws the threads before a slow activity read answers', async () => {
    vi.mocked(request).mockImplementation(async (path) => {
      const url = String(path);
      if (url === 'relay/portal') return portal({ id: 'a' });
      if (url.includes('thread-activity')) return new Promise(() => {});
      if (url.endsWith('/api/workspaces')) return workspaces;
      return [thread('a')];
    });
    const { result } = renderHook(() => useThreadMapDevices(true));
    await waitFor(() => expect(result.current.devices.map(device => device.state)).toEqual(['ready']));
    expect(result.current.devices[0]!.workspaces.flatMap(workspace => workspace.threads)).toHaveLength(1);
  });
  it('shows a fast device at once beside the shell of a slow one', async () => {
    vi.mocked(request).mockImplementation(async (path) => {
      const url = String(path);
      if (url === 'relay/portal') return portal({ id: 'a' }, { id: 'b', name: 'Slow' });
      if (url.includes('/b/')) return never();
      if (url.endsWith('/api/workspaces')) return workspaces;
      return url.includes('thread-activity') ? { threads: [] } : [thread('a')];
    });
    const { result } = renderHook(() => useThreadMapDevices(true));
    await waitFor(() => expect(states(result.current.devices)).toEqual([['a', 'ready'], ['b', 'loading']]), { timeout: 500 });
    expect(result.current.devices[1]).toMatchObject({ name: 'Slow', href: '/devices/b/workspaces', workspaces: [] });
    expect(result.current.listState).toBe('ready');
  });
  it('shows threads without waiting long for the workspace list, and names them when it comes', async () => {
    let name: (rows: WorkspaceDto[]) => void = () => {};
    vi.mocked(request).mockImplementation(async (path) => {
      const url = String(path);
      if (url === 'relay/portal') return portal({ id: 'a' });
      if (url.endsWith('/api/workspaces')) return new Promise(resolve => { name = resolve; });
      return url.includes('thread-activity') ? { threads: [] } : [thread('one')];
    });
    const { result } = renderHook(() => useThreadMapDevices(true));
    await waitFor(() => expect(result.current.devices[0]?.state).toBe('ready'), { timeout: 2_000 });
    expect(result.current.devices[0]!.workspaces[0]).toMatchObject({ id: 'w1', label: 'w1' });
    name(workspaces);
    await waitFor(() => expect(result.current.devices[0]!.workspaces[0]).toMatchObject({ label: 'app', path: '/src/app' }));
    expect(result.current.devices[0]!.workspaces[0]!.threads).toHaveLength(1);
  });
  it('shows the threads when the workspace list fails', async () => {
    vi.mocked(request).mockImplementation(async (path) => {
      const url = String(path);
      if (url === 'relay/portal') return portal({ id: 'a' });
      if (url.endsWith('/api/workspaces')) throw new Error('locked');
      return url.includes('thread-activity') ? { threads: [] } : [thread('one')];
    });
    const { result } = renderHook(() => useThreadMapDevices(true));
    await waitFor(() => expect(result.current.devices[0]).toMatchObject({ state: 'ready', workspaces: [{ id: 'w1' }] }));
  });
  it('says the device list failed, and reads it again on request', async () => {
    let fail = true;
    vi.mocked(request).mockImplementation(async (path) => {
      if (path === 'relay/portal') { if (fail) throw new Error('down'); return portal({ id: 'a', connected: false }); }
      return never();
    });
    const { result } = renderHook(() => useThreadMapDevices(true));
    expect(result.current.listState).toBe('loading');
    await waitFor(() => expect(result.current.listState).toBe('error'));
    fail = false;
    act(() => result.current.retryList());
    expect(result.current.listState).toBe('loading');
    await waitFor(() => expect(states(result.current.devices)).toEqual([['a', 'offline']]));
    expect(result.current.listState).toBe('ready');
  });
  it('keeps the threads of a device that fails later, and shows them as loading while it is retried', async () => {
    let mode: 'ok' | 'fail' | 'hang' = 'ok';
    vi.mocked(request).mockImplementation(async (path) => {
      const url = String(path);
      if (url === 'relay/portal') return portal({ id: 'a' });
      if (mode === 'fail') throw new Error('locked');
      if (mode === 'hang') return never();
      if (url.endsWith('/api/workspaces')) return workspaces;
      return url.includes('thread-activity') ? { threads: [] } : [thread('one')];
    });
    const { result, rerender } = renderHook(({ open }) => useThreadMapDevices(open), { initialProps: { open: true } });
    await waitFor(() => expect(result.current.devices[0]?.state).toBe('ready'));
    expect(result.current.devices[0]).not.toHaveProperty('cachedAt');
    const kept = result.current.devices[0]!.workspaces;
    mode = 'fail'; rerender({ open: false }); rerender({ open: true });
    await waitFor(() => expect(result.current.devices[0]).toMatchObject({ state: 'error', error: 'locked', cachedAt: expect.any(String) }));
    expect(result.current.devices[0]!.workspaces).toEqual(kept);
    mode = 'hang'; act(() => result.current.retry('a'));
    expect(result.current.devices[0]).toMatchObject({ state: 'loading', cachedAt: expect.any(String) });
    expect(result.current.devices[0]).not.toHaveProperty('error');
    expect(result.current.devices[0]!.workspaces).toEqual(kept);
  });
  it('keeps every device object when a refresh changes nothing', async () => {
    vi.mocked(request).mockImplementation(async (path) => {
      const url = String(path);
      if (url === 'relay/portal') return portal({ id: 'a' });
      if (url.endsWith('/api/workspaces')) return workspaces.map(row => ({ ...row }));
      return url.includes('thread-activity') ? { threads: [{ threadId: 'one', turns: 1, activeMs: 1 }] } : [thread('one')];
    });
    const { result, rerender } = renderHook(({ open }) => useThreadMapDevices(open), { initialProps: { open: true } });
    await waitFor(() => expect(result.current.devices[0]?.workspaces[0]?.threads[0]?.turns).toBe(1));
    const before = result.current.devices, reads = vi.mocked(request).mock.calls.length;
    rerender({ open: false }); rerender({ open: true });
    await waitFor(() => expect(vi.mocked(request).mock.calls.length).toBe(reads + 4));
    await act(async () => { await new Promise(resolve => setTimeout(resolve, 100)); });
    expect(result.current.devices).toBe(before);
  });
  it('keeps a disconnected device with its cached threads, and drops one the account no longer lists on the second list', async () => {
    let connected = true, listed = true;
    vi.mocked(request).mockImplementation(async path => {
      if (path === 'relay/portal') return listed ? portal({ id: 'laptop', name: 'Laptop', connected }) : portal();
      if (String(path).endsWith('/api/workspaces')) return workspaces;
      if (String(path).includes('/api/threads?')) return [thread('a')];
      return { since: '', hours: 24, threads: [] };
    });
    const { result, rerender } = renderHook(({ open }) => useThreadMapDevices(open), { initialProps: { open: true } });
    await waitFor(() => expect(result.current.devices[0]?.state).toBe('ready'));
    connected = false;
    rerender({ open: false });
    rerender({ open: true });
    await waitFor(() => expect(result.current.devices[0]).toMatchObject({ state: 'offline', cachedAt: expect.any(String), workspaces: [{ id: 'w1' }] }));
    listed = false;
    act(() => result.current.retry('laptop'));
    await waitFor(() => expect(vi.mocked(request).mock.calls.filter(([path]) => path === 'relay/portal')).toHaveLength(3));
    expect(states(result.current.devices)).toEqual([['laptop', 'offline']]);
    await act(async () => { await Promise.resolve(); });
    act(() => result.current.retryList());
    await waitFor(() => expect(result.current.devices).toEqual([]));
  });

  it('marks a device it cannot read and retries it on request', async () => {
    let fail = true;
    vi.mocked(request).mockImplementation(async (path) => {
      const url = String(path);
      if (url === 'relay/portal') return portal({ id: 'laptop', name: 'Laptop' });
      if (fail) throw new Error('locked');
      if (url.endsWith('/api/workspaces')) return workspaces;
      if (url.includes('/api/threads?')) return [thread('a')];
      return { since: '', hours: 24, threads: [] };
    });
    const { result } = renderHook(() => useThreadMapDevices(true));
    await waitFor(() => expect(result.current.devices[0]?.state).toBe('error'));
    fail = false;
    act(() => result.current.retry('laptop'));
    await waitFor(() => expect(result.current.devices[0]?.state).toBe('ready'));
  });

  it('reads the local Supervisor outside relay mode', async () => {
    vi.mocked(relayModeActive).mockReturnValue(false);
    vi.mocked(request).mockImplementation(async (path) => String(path).includes('activity') ? { since: '', hours: 24, threads: [] } : String(path).includes('threads') ? [thread('a')] : workspaces);
    const { result } = renderHook(() => useThreadMapDevices(true));
    await waitFor(() => expect(result.current.devices[0]?.state).toBe('ready'));
    expect(result.current.devices[0]).toMatchObject({ id: 'local', name: 'This device' });
    expect(vi.mocked(request).mock.calls.map(([path]) => path)).toEqual(expect.arrayContaining(['api/workspaces', 'api/threads?includeAgentThreads=true', 'api/thread-activity?hours=24']));
  });
});

it('map agent counts include closed threads with their history and usage', () => {
  const device = mapDevice(null, 'Mac', workspaces, [thread('root'), thread('open', { rootThreadId: 'root' }), thread('closed', { rootThreadId: 'root', closedAt: '2026-11-01' })], null);
  const root = device.workspaces[0]!.threads[0]!;
  expect(root.agentThreads).toBe(2);
  expect(root.children!.map(child => child.key)).toEqual(['local:open', 'local:closed']);
});


it('maps the shell index without device polling and releases only its visibility lease', async () => {
  const index = { devices: [{ id: 'owned', name: 'Example device', connected: true, cachedAt: '2026-11-01' }],
    workspaces: workspaces.map(workspace => ({ ...workspace, deviceId: 'owned' })),
    threads: [{ ...thread('indexed'), deviceId: 'owned' }], activity: {},
  } as unknown as DesktopIndex;
  const visibility = vi.fn(), retryDevice = vi.fn(async () => undefined);
  const unsubscribe = vi.fn();
  const store = { getSnapshot: () => index, subscribe: () => unsubscribe, setMapVisible: visibility, retryDevice } as unknown as DesktopIndexStore;
  vi.mocked(request).mockClear();
  const { result, unmount } = renderHook(() => useThreadMapDevices(true), { wrapper: ({ children }) => <DesktopStoreContext.Provider value={store}>{children}</DesktopStoreContext.Provider> });
  await waitFor(() => expect(result.current.devices[0]?.workspaces[0]?.threads[0]?.key).toBe('owned:indexed'));
  await act(async () => { result.current.retry('owned'); });
  expect(retryDevice).toHaveBeenCalledWith('owned');
  expect(request).not.toHaveBeenCalled();
  unmount();
  expect(unsubscribe).toHaveBeenCalledOnce();
  expect(visibility.mock.calls).toEqual([[true], [false]]);
});

describe('createIndexMapper', () => {
  const rows = (deviceId: string, ...ids: string[]) => ids.map(id => ({ ...thread(id), key: `${deviceId}:${id}`, deviceId, requests: [], lastViewedAt: null }));
  const index = (patch: object = {}) => ({ devices: ['a', 'b'].map(id => ({ id, name: id, connected: true, lastSeenAt: null, cachedAt: '2027-01-01T00:00:00Z' })),
    workspaces: ['a', 'b'].map(deviceId => ({ ...workspaces[0], key: `${deviceId}:w1`, deviceId })), threads: [...rows('a', 'one'), ...rows('b', 'two')],
    activity: {}, extras: {}, listedDeviceIds: ['a'], listReads: {}, hydrated: true, refreshing: false, error: null, ...patch }) as unknown as DesktopIndex;

  it('tells a device read on this connection from cached, failed, retried and offline ones', () => {
    const map = createIndexMapper(), first = index();
    const [a, b] = map(first, 'en');
    expect(a).toMatchObject({ state: 'ready' }); expect(a).not.toHaveProperty('cachedAt');
    // Threads of an earlier visit stay on the map, marked as such.
    expect(b).toMatchObject({ state: 'loading', cachedAt: '2027-01-01T00:00:00Z', workspaces: [{ id: 'w1' }] });
    const failedRead = map({ ...first, listReads: { a: { state: 'error', error: 'locked' } } }, 'en');
    expect(failedRead[0]).toMatchObject({ state: 'error', error: 'locked', cachedAt: '2027-01-01T00:00:00Z' });
    expect(failedRead[0]!.workspaces).toBe(a!.workspaces);
    expect(map({ ...first, listReads: { a: { state: 'loading' } } }, 'en')[0]).toMatchObject({ state: 'loading' });
    expect(map({ ...first, devices: first.devices.map(device => ({ ...device, connected: false })) }, 'en').map(device => device.state)).toEqual(['offline', 'offline']);
  });
  it('maps only the device whose rows changed', () => {
    const map = createIndexMapper(), first = index(), before = map(first, 'en');
    expect(map({ ...first, refreshing: true, devices: first.devices.map(device => device.id === 'a' ? { ...device, cachedAt: '2027-01-02T00:00:00Z' } : device) }, 'en')).toBe(before);
    const after = map({ ...first, threads: first.threads.map(row => row.deviceId === 'a' ? { ...row, title: 'renamed' } : row) }, 'en');
    expect(after[0]!.workspaces[0]!.threads[0]!.title).toBe('renamed');
    expect(after[1]).toBe(before[1]);
  });
  it('tells an index without devices yet from an empty or unreadable list', () => {
    expect(indexListState(index({ devices: [], refreshing: true }))).toBe('loading');
    expect(indexListState(index({ devices: [], error: 'down' }))).toBe('error');
    expect(indexListState(index({ devices: [] }))).toBe('ready');
    expect(indexListState(index({ error: 'down' }))).toBe('ready');
  });
});
