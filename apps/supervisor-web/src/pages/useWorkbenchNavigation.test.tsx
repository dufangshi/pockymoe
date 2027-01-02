import type { DesktopIndexStore, DesktopIndex } from '../desktop/data';
import { DesktopStoreContext } from '../desktop/data/context';
import { browserStateKey } from '../lib/browserStateScope';
import { HostCapabilitiesProvider } from '../lib/hostCapabilities';
import type { ReactNode } from 'react';
import type { RuntimeConfigDto } from '@pockymoe/shared';
import { act, renderHook, waitFor } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { ThreadDetailDto, ThreadDto, WorkspaceDto } from '@pockymoe/shared';
import { useWorkbenchNavigation, workbenchThreadStatus } from './useWorkbenchNavigation';
import { ApiError, request, fetchRuntimeConfig, relayModeActive } from '../lib/api';
import { useScopedState } from './useScopedState';

vi.mock('../lib/api', async original => ({
  ...(await original<typeof import('../lib/api')>()),
  request: vi.fn(),
  fetchRuntimeConfig: vi.fn(),
  relayModeActive: vi.fn(() => true),
}));

describe('account thread navigation', () => {
  it('lists a workspace before any thread is selected and follows workspace switches', async () => {
    vi.mocked(request).mockImplementation(async url => {
      if (url === 'relay/account/workbench') return { threads: [], notifications: [] };
      throw new Error(`Unexpected URL: ${url}`);
    });
    const root = { id: 'root', workspaceId: 'app', title: 'Root', status: 'idle' } as ThreadDto;
    const worker = { ...root, id: 'worker', workspaceId: 'docs', parentThreadId: root.id, rootThreadId: root.id };
    const other = { ...root, id: 'other', workspaceId: 'docs' };
    const { result, rerender, unmount } = renderHook(({ workspace }) =>
      useWorkbenchNavigation(null, [root, worker, other], 'laptop', undefined, { workspace, sharesDeviceThreads: true }), {
        initialProps: { workspace: { id: 'app', label: 'App' } as WorkspaceDto },
      });
    await waitFor(() => expect(result.current.navigationReady).toBe(true));
    expect(result.current.currentKey).toBe('laptop:');
    expect(result.current.workspaceThreads.map(thread => thread.key)).toEqual(['laptop:root', 'laptop:worker']);
    expect(result.current.workspaceThreads[0]?.subtitle).toBe('App');
    rerender({ workspace: { id: 'docs', label: 'Docs' } as WorkspaceDto });
    expect(result.current.workspaceThreads.map(thread => thread.key)).toEqual(['laptop:other', 'laptop:root', 'laptop:worker']);
    expect(result.current.currentKey).toBe('laptop:');
    unmount();
  });
  it('saves a shortcut order for the account and shows it before the relay answers', async () => {
    const reference = (threadId: string, favoriteOrder?: number) => ({
      deviceId: 'wsl', threadId, title: threadId.toUpperCase(), workspaceLabel: 'Research', favorite: true,
      visitedAt: '2026-10-16T00:00:00Z', ...(favoriteOrder === undefined ? {} : { favoriteOrder }),
    });
    let saved: unknown = null;
    vi.mocked(request).mockImplementation(async (url, init) => {
      if (url === 'relay/account/workbench') return { threads: [reference('a'), reference('b')], notifications: [] };
      if (url === 'relay/account/workbench/shortcuts') {
        saved = JSON.parse(String(init?.body));
        return { threads: [reference('a', 1), reference('b', 0)], notifications: [] };
      }
      return { thread: { id: String(url).split('/threads/')[1]?.split('?')[0], status: 'idle' } };
    });
    const { result, unmount } = renderHook(() => useWorkbenchNavigation(null, [], 'wsl'));
    await waitFor(() => expect(result.current.threads.map(thread => thread.key)).toEqual(['wsl:a', 'wsl:b']));
    expect(result.current.threads.every(thread => thread.shortcutOrder === undefined)).toBe(true);
    await act(async () => { result.current.onReorderShortcuts(['wsl:b', 'wsl:a']); });
    expect(saved).toEqual({ order: [{ deviceId: 'wsl', threadId: 'b' }, { deviceId: 'wsl', threadId: 'a' }] });
    await waitFor(() => expect(Object.fromEntries(result.current.threads.map(thread => [thread.key, thread.shortcutOrder]))).toEqual({ 'wsl:a': 1, 'wsl:b': 0 }));
    unmount();
  });


  it('loads complete sidebar families without selecting them, deduplicates visits and replaces polled children', async () => {
    const parent = { id: 'root', workspaceId: 'research', title: 'Reaxys', status: 'idle' } as ThreadDto;
    const children = Array.from({ length: 8 }, (_, index) => ({
      ...parent, id: `agent-${index}`, title: `Agent ${index}`, workspaceId: index === 7 ? 'other-workspace' : parent.workspaceId,
      parentThreadId: index === 7 ? 'agent-0' : parent.id, rootThreadId: parent.id,
    }));
    let family = [parent, ...children];
    let offline = false;
    let groupRequests = 0;
    const references = [parent, children[0]!].map(thread => ({ deviceId: 'wsl', threadId: thread.id, title: thread.title, workspaceLabel: 'Research', favorite: false }));
    vi.mocked(request).mockImplementation(async url => {
      if (url === 'relay/account/workbench') return { threads: references, notifications: [] };
      if (offline) throw new ApiError(503, { code: 'service_unavailable', message: 'Device offline' });
      if (String(url).includes('includeAgentThreads')) throw new ApiError(403, { code: 'forbidden', message: 'Thread-scoped access' });
      if (String(url).endsWith('/root/group')) { groupRequests++; return family; }
      const id = String(url).split('/threads/')[1]?.split('?')[0];
      return { thread: family.find(thread => thread.id === id) };
    });
    const mac = { thread: { ...parent, id: 'mac-root' }, workspace: { label: 'App' } } as ThreadDetailDto;
    const wsl = { thread: parent, workspace: { label: 'Research' } } as ThreadDetailDto;
    const { result, rerender, unmount } = renderHook(({ detail, threads, device }) =>
      useWorkbenchNavigation(detail, threads, device), {
        initialProps: { detail: mac, threads: [mac.thread], device: 'mac' },
      });
    const agents = () => result.current.threads.filter(thread => thread.rootKey === 'wsl:root');
    await waitFor(() => expect(agents()).toHaveLength(8));
    expect(groupRequests).toBe(1); // Root and previously visited child share one query.
    expect(agents().find(thread => thread.key === 'wsl:agent-7')).toMatchObject({ parentKey: 'wsl:agent-0' });
    rerender({ detail: wsl, threads: family, device: 'wsl' });
    expect(agents()).toHaveLength(8);
    await waitFor(() => expect(groupRequests).toBe(2));
    rerender({ detail: mac, threads: [mac.thread], device: 'mac' });
    expect(agents()).toHaveLength(8);
    await waitFor(() => expect(groupRequests).toBe(3));
    family = [parent, ...children.slice(0, 7)];
    act(() => document.dispatchEvent(new Event('visibilitychange')));
    await waitFor(() => expect(agents()).toHaveLength(7));
    offline = true;
    act(() => document.dispatchEvent(new Event('visibilitychange')));
    await waitFor(() => expect(result.current.threads.find(thread => thread.key === 'wsl:root')?.status).toBe('unknown'));
    expect(agents()).toHaveLength(7);
    // An unreachable device is left alone for a while instead of on every refresh.
    const before = vi.mocked(request).mock.calls.filter(([url]) => String(url).includes('relay/devices/wsl/')).length;
    act(() => document.dispatchEvent(new Event('visibilitychange')));
    await waitFor(() => expect(vi.mocked(request).mock.calls.filter(([url]) => url === 'relay/account/workbench').length).toBeGreaterThan(3));
    await new Promise(resolve => setTimeout(resolve, 50));
    expect(vi.mocked(request).mock.calls.filter(([url]) => String(url).includes('relay/devices/wsl/')).length).toBe(before);
    expect(result.current.threads.find(thread => thread.key === 'wsl:root')?.status).toBe('unknown');
    unmount();
    offline = false;
    const reloaded = renderHook(() => useWorkbenchNavigation(mac, [mac.thread], 'mac'));
    await waitFor(() => expect(reloaded.result.current.threads.filter(thread => thread.rootKey === 'wsl:root')).toHaveLength(7));
    reloaded.unmount();
  });

  it('fills recent families from every local workspace, independently of workspace tabs', async () => {
    const selected = { id: 'selected', workspaceId: 'app', title: 'App', status: 'idle' } as ThreadDto;
    const root = { ...selected, id: 'research-root', workspaceId: 'research' };
    const children = Array.from({ length: 8 }, (_, index) => ({ ...root, id: `research-${index}`, parentThreadId: root.id, rootThreadId: root.id }));
    vi.mocked(request).mockImplementation(async url => url === 'relay/account/workbench'
      ? { threads: [{ deviceId: 'wsl', threadId: root.id, title: root.title, favorite: false }], notifications: [] }
      : { thread: root });
    const detail = { thread: selected, workspace: { label: 'App' } } as ThreadDetailDto;
    const { result, unmount } = renderHook(() => useWorkbenchNavigation(detail, [selected, root, ...children], 'wsl'));
    await waitFor(() => expect(result.current.navigationReady).toBe(true));
    expect(result.current.workspaceThreads.map(thread => thread.key)).toEqual(['wsl:selected']);
    expect(result.current.threads.filter(thread => thread.rootKey === 'wsl:research-root')).toHaveLength(8);
    unmount();
  });

  it('batches complete lists per device and keeps same-ID families separate', async () => {
    const refs = ['mac', 'wsl'].flatMap(deviceId => ['root', 'child'].map(threadId => ({ deviceId, threadId, title: threadId, favorite: false })));
    const root = { id: 'root', workspaceId: 'app', title: 'Root', status: 'idle' } as ThreadDto;
    const child = { ...root, id: 'child', parentThreadId: 'root', rootThreadId: 'root' };
    const calls: string[] = [];
    vi.mocked(request).mockImplementation(async url => {
      calls.push(String(url));
      if (url === 'relay/account/workbench') return { threads: refs, notifications: [] };
      if (String(url).includes('/mac/api/threads?')) return [root, child];
      if (String(url).includes('/wsl/api/threads?')) return [root, child, { ...child, id: 'another-child' }];
      throw new Error(`Unexpected URL: ${url}`);
    });
    const { result, unmount } = renderHook(() => useWorkbenchNavigation(null, [], 'elsewhere'));
    await waitFor(() => expect(result.current.threads).toHaveLength(5));
    expect(result.current.threads.filter(thread => thread.rootKey === 'mac:root')).toHaveLength(1);
    expect(result.current.threads.filter(thread => thread.rootKey === 'wsl:root')).toHaveLength(2);
    expect(calls).toEqual([
      'relay/account/workbench',
      'relay/devices/mac/api/threads?includeAgentThreads=true',
      'relay/devices/wsl/api/threads?includeAgentThreads=true',
    ]);
    unmount();
  });

  it('lists running threads from every device it reads, opened before or not', async () => {
    const refs = [
      { deviceId: 'mac', threadId: 'root', title: 'Root', favorite: false, workspaceId: 'app', workspaceLabel: 'app', deviceName: 'Mac' },
      // Opened at 10:00, answered at 11:00: unread.
      { deviceId: 'mac', threadId: 'done', title: 'Done', favorite: false, workspaceId: 'app', workspaceLabel: 'app', deviceName: 'Mac', readCompletedAt: '2026-10-16T10:00:00Z' },
    ];
    const root = { id: 'root', workspaceId: 'app', title: 'Root', status: 'idle' } as ThreadDto;
    const automation = { ...root, id: 'nightly', title: 'Nightly check', status: 'running' } as ThreadDto;
    const worker = { ...root, id: 'worker', title: 'Worker', status: 'running', parentThreadId: 'root', rootThreadId: 'root' } as ThreadDto;
    vi.mocked(request).mockImplementation(async url => {
      if (url === 'relay/account/workbench') return { threads: refs, notifications: [] };
      if (String(url).includes('/mac/api/threads?')) return [root, automation, worker,
        { ...root, id: 'done', title: 'Done', lastTurnCompletedAt: '2026-10-16T11:00:00Z' },
        // Finished but never opened: not unread.
        { ...root, id: 'old', title: 'Old', lastTurnCompletedAt: '2026-10-01T11:00:00Z' }];
      throw new Error(`Unexpected URL: ${url}`);
    });
    const own = { ...root, id: 'here', title: 'Here', status: 'running' } as ThreadDto;
    const { result, unmount } = renderHook(() => useWorkbenchNavigation(null, [own, { ...root, id: 'quiet' }], 'wsl'));
    await waitFor(() => expect(result.current.activeThreads.map(thread => `${thread.key}:${thread.status}`))
      .toEqual(['wsl:here:running', 'mac:nightly:running', 'mac:worker:running', 'mac:done:unread', 'mac:root:idle']));
    expect(result.current.activeThreads[1]).toMatchObject({ title: 'Nightly check', subtitle: 'Mac · app', status: 'running', href: '/devices/mac/threads/nightly' });
    expect(result.current.activeThreads[2]).toMatchObject({ rootKey: 'mac:root' });
    unmount();
  });

  it('reuses the page thread list for its own device and fetches only other devices', async () => {
    const refs = ['mac', 'wsl'].flatMap(deviceId => ['root', 'child'].map(threadId => ({ deviceId, threadId, title: threadId, favorite: false })));
    const root = { id: 'root', workspaceId: 'app', title: 'Root', status: 'idle' } as ThreadDto;
    const child = { ...root, id: 'child', parentThreadId: 'root', rootThreadId: 'root' };
    const calls: string[] = [];
    vi.mocked(request).mockImplementation(async url => {
      calls.push(String(url));
      if (url === 'relay/account/workbench') return { threads: refs, notifications: [] };
      if (String(url).includes('/mac/api/threads?')) return [root, child];
      throw new Error(`Unexpected URL: ${url}`);
    });
    const { result, rerender, unmount } = renderHook(({ threads }) =>
      useWorkbenchNavigation(null, threads, 'wsl', undefined, { sharesDeviceThreads: true }),
    { initialProps: { threads: [] as ThreadDto[] } });
    // Before the page list loads, its device's references wait instead of
    // fetching one summary each.
    await waitFor(() => expect(result.current.navigationReady).toBe(true));
    await waitFor(() => expect(calls).toHaveLength(2));
    expect(calls).toEqual(['relay/account/workbench', 'relay/devices/mac/api/threads?includeAgentThreads=true']);
    rerender({ threads: [root, { ...child, status: 'running' }] });
    await waitFor(() => expect(result.current.threads.find(thread => thread.key === 'wsl:child')?.status).toBe('running'));
    expect(calls.some(url => url.includes('/wsl/'))).toBe(false);
    unmount();
  });

  it('retains account navigation during device switches without recording the previous device transcript', async () => {
    const focus = vi.spyOn(document, 'hasFocus').mockReturnValue(true);
    const refs = ['mac', 'wsl'].map(deviceId => ({ deviceId, threadId: `${deviceId}-thread`, title: deviceId, workspaceLabel: 'App', favorite: false, visitedAt: '' }));
    const writes: { deviceId: string; threadId: string }[] = [];
    vi.mocked(request).mockImplementation(async (url, init) => {
      if (url === 'relay/account/workbench') {
        if (init?.method === 'POST') writes.push(JSON.parse(String(init.body)));
        return { threads: refs, notifications: [] };
      }
      return { thread: { status: 'idle' } };
    });
    const mac = { thread: { id: 'mac-thread', workspaceId: 'app', title: 'Mac', status: 'idle' }, workspace: { label: 'App', absPath: '/mac/app' } } as ThreadDetailDto;
    const { result, rerender, unmount } = renderHook(({ device }) => {
      const [detail, setDetail] = useScopedState<ThreadDetailDto | null>(device, null);
      return { setDetail, nav: useWorkbenchNavigation(detail, detail ? [detail.thread] : [], device, `${device}-thread`) };
    }, { initialProps: { device: 'mac' } });
    act(() => result.current.setDetail(mac));
    await waitFor(() => expect(writes).toContainEqual(expect.objectContaining({ deviceId: 'mac', threadId: 'mac-thread' })));
    const oldSetter = result.current.setDetail;
    rerender({ device: 'wsl' });
    expect(result.current.nav.threads).toHaveLength(2);
    expect(result.current.nav.navigationReady).toBe(true);
    expect(result.current.nav.workspaceThreads[0]?.href).toBe('/devices/mac/threads/mac-thread');
    act(() => window.dispatchEvent(new Event('focus')));
    act(() => oldSetter(mac));
    expect(writes.some(w => w.deviceId === 'wsl' && w.threadId === 'mac-thread')).toBe(false);
    act(() => result.current.setDetail({ ...mac, thread: { ...mac.thread, id: 'wsl-thread', title: 'WSL' } }));
    await waitFor(() => expect(writes).toContainEqual(expect.objectContaining({ deviceId: 'wsl', threadId: 'wsl-thread' })));
    expect(result.current.nav.workspaceThreads[0]?.key).toBe('wsl:wsl-thread');
    unmount(); focus.mockRestore();
  });
  it('removes only confirmed missing thread references, retaining offline and denied devices', async () => {
    const refs = ['missing', 'offline', 'denied'].map(deviceId => ({ deviceId, threadId: 'old-thread', title: deviceId }));
    const deletes: unknown[] = [];
    vi.mocked(request).mockImplementation(async (url, init) => {
      if (url === 'relay/account/workbench') {
        if (init?.method === 'DELETE') deletes.push(JSON.parse(String(init.body)));
        return { threads: refs, notifications: [] };
      }
      if (String(url).includes('/missing/')) throw new ApiError(404, { code: 'not_found', message: 'Thread not found' });
      if (String(url).includes('/offline/')) throw new ApiError(503, { code: 'unavailable', message: 'Device offline' } as never);
      throw new ApiError(404, { code: 'not_found', message: 'Device not found' });
    });
    const { result, unmount } = renderHook(() => useWorkbenchNavigation(null, [], 'missing'));
    await waitFor(() => expect(deletes).toEqual([{ deviceId: 'missing', threadId: 'old-thread' }]));
    await waitFor(() => expect(result.current.threads.map(t => t.key)).toEqual(['offline:old-thread', 'denied:old-thread']));
    unmount();
  });
  it('uses every current-workspace thread for tabs, independently of account recents and active tab', async () => {
    vi.mocked(request).mockResolvedValue({ threads: [{ deviceId: 'wsl', threadId: 'elsewhere', title: 'Recent elsewhere', favorite: false }], notifications: [] });
    const detail = { thread: { id: 'second', workspaceId: 'app', title: 'Second', status: 'running', createdAt: '2026-09-02' }, workspace: { label: 'App' } } as ThreadDetailDto;
    const threads = [detail.thread, { ...detail.thread, id: 'first', createdAt: '2026-09-01' }, { ...detail.thread, id: 'other', workspaceId: 'another' }];
    const { result, rerender, unmount } = renderHook(({ current }) => useWorkbenchNavigation(current, threads, 'wsl'), { initialProps: { current: detail } });
    await waitFor(() => expect(result.current.navigationReady).toBe(true));
    expect(result.current.workspaceThreads.map(t => t.key)).toEqual(['wsl:first', 'wsl:second']);
    expect(result.current.threads.map(t => t.key)).toContain('wsl:elsewhere');
    rerender({ current: { ...detail, thread: threads[1]! } });
    expect(result.current.workspaceThreads.map(t => t.key)).toEqual(['wsl:first', 'wsl:second']);
    unmount();
  });
  it('lists the whole visible family in every workspace where a member works', async () => {
    vi.mocked(request).mockResolvedValue({ threads: [], notifications: [] });
    const detail = { thread: { id: 'here', workspaceId: 'elagente', title: 'Here', status: 'idle', createdAt: '2026-10-01' }, workspace: { label: 'ElAgente' } } as ThreadDetailDto;
    const slack = { id: 'slack', workspaceId: 'slack', title: 'slack', status: 'idle', createdAt: '2026-10-02' } as ThreadDto;
    const threads = [detail.thread, slack,
      { ...slack, id: 'slack-worker', parentThreadId: 'slack', rootThreadId: 'slack', workspaceId: 'elagente', createdAt: '2026-10-03' } as ThreadDto,
      { ...slack, id: 'slack-helper', parentThreadId: 'slack', rootThreadId: 'slack', createdAt: '2026-10-04' } as ThreadDto,
      // An agent thread a conversation here started in another workspace stays in its family.
      { ...slack, id: 'here-elsewhere', parentThreadId: 'here', rootThreadId: 'here', createdAt: '2026-10-05' } as ThreadDto];
    const { result, unmount } = renderHook(() => useWorkbenchNavigation(detail, threads, 'wsl'));
    await waitFor(() => expect(result.current.navigationReady).toBe(true));
    // The worker is discoverable even before anyone has opened it.
    const expected = ['wsl:here', 'wsl:slack', 'wsl:slack-worker', 'wsl:slack-helper', 'wsl:here-elsewhere'];
    expect(result.current.workspaceThreads.map(t => t.key)).toEqual(expected);
    expect(result.current.openTabs.map(t => t.key)).not.toContain('wsl:slack');
    unmount();
    // Open, its whole conversation shows, so the agent count stays the same.
    const open = { ...detail, thread: threads[2]! } as ThreadDetailDto;
    const opened = renderHook(() => useWorkbenchNavigation(open, threads, 'wsl'));
    await waitFor(() => expect(opened.result.current.navigationReady).toBe(true));
    expect(opened.result.current.workspaceThreads.map(t => t.key)).toEqual(expected);
    expect(opened.result.current.workspaceThreads[2]!.rootKey).toBe('wsl:slack');
    opened.unmount();
  });
  it('counts every agent thread of a conversation while one of them, closed and working in another workspace, is open', async () => {
    vi.mocked(request).mockImplementation(async url => {
      if (url === 'relay/account/workbench') return { threads: [], notifications: [] };
      if (String(url).endsWith('/api/workspaces')) return [];
      throw new Error(`Unexpected URL: ${url}`);
    });
    const root = { id: 'root', workspaceId: 'main', title: 'Root', status: 'idle', createdAt: '2026-12-01' } as ThreadDto;
    const agents = Array.from({ length: 23 }, (_, index) => ({
      ...root, id: `agent-${index}`, title: `Agent ${index}`, workspaceId: `worktree-${index}`,
      parentThreadId: index === 22 ? 'agent-0' : 'root', rootThreadId: 'root',
      ...(index < 13 ? { closedAt: '2026-12-02T00:00:00Z' } : {}),
    } as ThreadDto));
    const neighbour = { ...root, id: 'neighbour', workspaceId: 'worktree-3' } as ThreadDto;
    const stranger = { ...neighbour, id: 'stranger', workspaceId: 'main', parentThreadId: 'neighbour-elsewhere', rootThreadId: 'neighbour-elsewhere' } as ThreadDto;
    const list = [root, ...agents, neighbour, stranger];
    const detailOf = (thread: ThreadDto) => ({ thread, workspace: { id: thread.workspaceId, label: thread.workspaceId } }) as ThreadDetailDto;
    const { result, rerender, unmount } = renderHook(({ detail, route }) => useWorkbenchNavigation(detail, list, 'count-device', route), {
      initialProps: { detail: detailOf(root) as ThreadDetailDto | null, route: 'root' },
    });
    const counts = () => [result.current.workspaceThreads, result.current.openTabs].map(rows => {
      const children = rows.filter(row => row.rootKey === 'count-device:root');
      return [children.length, children.filter(row => row.closedAt).length];
    });
    const whole = [[23, 13], [23, 13]];
    await waitFor(() => expect(counts()).toEqual(whole));
    // The switch first renders with no detail, then with the closed thread's own.
    rerender({ detail: null, route: 'agent-3' });
    expect(counts()).toEqual(whole);
    rerender({ detail: detailOf(agents[3]!), route: 'agent-3' });
    expect(counts()).toEqual(whole);
    expect(result.current.workspaceThreads.map(row => row.key)).toContain('count-device:neighbour');
    expect(result.current.workspaceThreads.map(row => row.key)).not.toContain('count-device:stranger');
    rerender({ detail: detailOf(root), route: 'root' });
    expect(counts()).toEqual(whole);
    unmount();
    // Opened from its address, on a fresh page.
    const direct = renderHook(() => useWorkbenchNavigation(detailOf(agents[3]!), list, 'count-device', 'agent-3'));
    expect(direct.result.current.workspaceThreads.filter(row => row.rootKey === 'count-device:root')).toHaveLength(23);
    expect(direct.result.current.openTabs.filter(row => row.rootKey === 'count-device:root')).toHaveLength(23);
    direct.unmount();
  });
  it('reads the whole family when the page\'s own list holds only the opened agent thread', async () => {
    const root = { id: 'root', workspaceId: 'main', title: 'Root', status: 'idle', createdAt: '2026-12-01' } as ThreadDto;
    const agents = Array.from({ length: 23 }, (_, index) => ({ ...root, id: `agent-${index}`, parentThreadId: 'root', rootThreadId: 'root', closedAt: '2026-12-02T00:00:00Z' } as ThreadDto));
    vi.mocked(request).mockImplementation(async url => {
      if (url === 'relay/account/workbench') return { threads: [{ deviceId: 'partial-device', threadId: 'agent-3', title: 'Agent', workspaceLabel: 'Main', favorite: false }], notifications: [] };
      if (url === 'relay/devices/partial-device/api/threads/root/group') return [root, ...agents];
      if (String(url).endsWith('/api/workspaces')) return [];
      throw new Error(`Unexpected URL: ${url}`);
    });
    // After a reload the opened thread's detail arrives before the device's list.
    const detail = { thread: agents[3]!, workspace: { id: 'main', label: 'Main' } } as ThreadDetailDto;
    const { result, unmount } = renderHook(() => useWorkbenchNavigation(detail, [agents[3]!], 'partial-device', 'agent-3', { sharesDeviceThreads: true }));
    await waitFor(() => expect(result.current.openTabs.filter(row => row.rootKey === 'partial-device:root')).toHaveLength(23));
    unmount();
  });
  it('labels each tab with its own workspace, read from the device when nothing else names it', async () => {
    const calls: string[] = [];
    vi.mocked(request).mockImplementation(async url => {
      calls.push(String(url));
      if (url === 'relay/devices/wsl/api/workspaces') return [{ id: 'site', label: 'Site' }, { id: 'docs', label: 'Docs' }];
      return { threads: [], notifications: [] };
    });
    const root = { id: 'root', workspaceId: 'site', title: 'Rebuild', status: 'idle', createdAt: '2026-10-01' } as ThreadDto;
    const child = { ...root, id: 'child', workspaceId: 'docs', title: 'Update docs', parentThreadId: 'root', rootThreadId: 'root', createdAt: '2026-10-02' } as ThreadDto;
    const detail = { thread: child, workspace: { id: 'docs', label: 'Docs' } } as ThreadDetailDto;
    const { result, unmount } = renderHook(() => useWorkbenchNavigation(detail, [root, child], 'wsl'));
    // The open child's workspace is known at once; its conversation's is read once.
    expect(result.current.workspaceThreads.map(t => [t.key, t.subtitle])).toEqual([['wsl:root', ''], ['wsl:child', 'Docs']]);
    await waitFor(() => expect(result.current.workspaceThreads.map(t => t.subtitle)).toEqual(['Site', 'Docs']));
    expect(result.current.workspaceLabel('site')).toBe('Site');
    expect(calls.filter(url => url.endsWith('/api/workspaces'))).toHaveLength(1);
    unmount();
  });
  it('brings the conversation of a running agent thread along, for grouping', async () => {
    vi.mocked(request).mockResolvedValue({ threads: [], notifications: [] });
    const detail = { thread: { id: 'here', workspaceId: 'w', title: 'Here', status: 'idle', createdAt: '2026-10-01' }, workspace: { label: 'W' } } as ThreadDetailDto;
    const root = { id: 'root', workspaceId: 'w2', title: 'Root', status: 'idle', createdAt: '2026-10-02' } as ThreadDto;
    const worker = { ...root, id: 'worker', title: 'Worker', status: 'running', parentThreadId: 'root', rootThreadId: 'root', activeTurnId: 't' } as ThreadDto;
    const { result, unmount } = renderHook(() => useWorkbenchNavigation(detail, [detail.thread, root, worker], 'wsl'));
    await waitFor(() => expect(result.current.navigationReady).toBe(true));
    const active = result.current.activeThreads;
    expect(active.find(t => t.key === 'wsl:worker')?.status).toBe('running');
    expect(active.find(t => t.key === 'wsl:root')).toMatchObject({ title: 'Root', status: 'idle' });
    unmount();
  });
  it('shows a rename or deletion made from the sidebar before the thread list catches up', async () => {
    vi.mocked(request).mockResolvedValue({ threads: [], notifications: [] });
    const detail = { thread: { id: 'here', workspaceId: 'w', title: 'Here', status: 'idle', createdAt: '2026-10-01' }, workspace: { label: 'W' } } as ThreadDetailDto;
    const threads = [detail.thread, { ...detail.thread, id: 'old', title: 'Old name', createdAt: '2026-10-02' } as ThreadDto,
      { ...detail.thread, id: 'gone', title: 'Gone', createdAt: '2026-10-03' } as ThreadDto];
    const { result, rerender, unmount } = renderHook(({ list }) => useWorkbenchNavigation(detail, list, 'wsl'), { initialProps: { list: threads } });
    await waitFor(() => expect(result.current.navigationReady).toBe(true));
    await act(async () => { await result.current.onThreadRenamed('wsl:old', 'New name'); await result.current.onThreadRemoved('wsl:gone'); });
    expect(result.current.workspaceThreads.map(t => t.title)).toEqual(['Here', 'New name']);
    // A later rename elsewhere shows once the list has it.
    rerender({ list: [detail.thread, { ...threads[1]!, title: 'Renamed elsewhere' }] });
    expect(result.current.workspaceThreads.map(t => t.title)).toEqual(['Here', 'Renamed elsewhere']);
    unmount();
  });
  it('loads notification titles and reply previews using the notification device, even without a saved shortcut', async () => {
    const completed = '2026-09-19T14:00:00Z';
    const snapshot = { threads: [], notifications: [{ id: 'event', title: '1 completed', href: '/devices/mac/threads/review', occurredAt: completed }] };
    vi.mocked(request).mockImplementation(async url => {
      if (url === 'relay/account/workbench') return snapshot;
      if (url === 'relay/devices/mac/api/threads/review?view=summary&limit=10&compact=1') return {
        thread: { title: 'Fix the image preview' }, turns: [{ status: 'completed', completedAt: completed, items: [{ kind: 'agentMessage', text: 'The image now loads correctly. ' + 'Details '.repeat(50) }] }],
      };
      throw new Error(`Unexpected URL: ${url}`);
    });
    const { result, unmount } = renderHook(() => useWorkbenchNavigation(null, [], 'wsl'));
    await waitFor(() => expect(result.current.notifications).toHaveLength(1));
    act(() => result.current.onReadNotifications());
    await waitFor(() => expect(result.current.notifications[0]?.title).toBe('Fix the image preview · Completed'));
    expect(result.current.notifications[0]?.summary).toMatch(/^The image now loads correctly/);
    expect(Array.from(result.current.notifications[0]!.summary!)).toHaveLength(181);
    expect(result.current.notifications[0]?.summary).toMatch(/…$/);
    unmount();
  });
  it('passes device-scoped lineage to tabs and preserves it while selecting a child', async () => {
    vi.mocked(request).mockResolvedValue({threads: [], notifications: []});
    const parent = {id:'root',workspaceId:'app',title:'Root',status:'idle',createdAt:'2026-09-01'} as ThreadDto;
    const child = {...parent,id:'child',title:'Child',closedAt:'2026-11-01T00:00:00Z',parentThreadId:'root',rootThreadId:'root',createdAt:'2026-09-02'};
    const detail = {thread:child, workspace:{label:'App'}} as ThreadDetailDto;
    const {result,unmount} = renderHook(() => useWorkbenchNavigation(detail,[parent,child],'wsl'));
    expect(result.current.workspaceThreads.find(t=>t.key==='wsl:child')).toMatchObject({parentKey:'wsl:root',rootKey:'wsl:root',closedAt:'2026-11-01T00:00:00Z'});
    unmount();
  });
  it('distinguishes running, unread completion, read idle, failure and unavailable states', () => {
    const completed = '2026-09-19T14:00:00Z';
    const activity = { status: 'idle', lastTurnCompletedAt: completed };
    expect(workbenchThreadStatus({ ...activity, status: 'running' })).toBe('running');
    expect(workbenchThreadStatus(activity)).toBe('unread');
    expect(workbenchThreadStatus(activity, completed)).toBe('idle');
    expect(workbenchThreadStatus({ ...activity, lastTurnCompletedAt: '2026-09-19T15:00:00Z' }, completed)).toBe('unread');
    expect(workbenchThreadStatus({ ...activity, status: 'failed' }, completed)).toBe('failed');
    expect(workbenchThreadStatus({ ...activity, status: 'system_error' })).toBe('failed');
    expect(workbenchThreadStatus({ status: 'idle' })).toBe('idle');
    expect(workbenchThreadStatus({ status: 'not_loaded' })).toBe('unknown');
    expect(workbenchThreadStatus({ status: 'recovering', lastTurnCompletedAt: completed })).toBe('unknown');
    expect(workbenchThreadStatus({ status: 'interrupted', lastTurnCompletedAt: completed })).toBe('interrupted');
    expect(workbenchThreadStatus(undefined)).toBe('unknown');
    // Never opened: only a turn finished after the browser first listed it is unread.
    expect(workbenchThreadStatus(activity, undefined, activity.lastTurnCompletedAt!)).toBe('idle');
    expect(workbenchThreadStatus({ ...activity, lastTurnCompletedAt: '2026-09-19T15:00:00Z' }, undefined, completed)).toBe('unread');
    expect(workbenchThreadStatus(activity, undefined, '')).toBe('unread');
    // Opened but never read keeps counting as unread.
    expect(workbenchThreadStatus(activity, null, completed)).toBe('unread');
  });

  it('acknowledges a completed turn only while the thread is focused, and never through a favorite write', async () => {
    const focus = vi.spyOn(document, 'hasFocus').mockReturnValue(false);
    const completion = '2026-09-19T14:00:00Z';
    let ref = { deviceId: 'mac', threadId: 'read-test', title: 'Read state', workspaceLabel: 'App', favorite: false, visitedAt: '', readCompletedAt: null as string | null };
    vi.mocked(request).mockClear();
    vi.mocked(request).mockImplementation(async (_url, init) => {
      if (init?.method === 'POST') ref = { ...ref, ...JSON.parse(String(init.body)) };
      return { threads: [ref], notifications: [] };
    });
    const detail = { thread: { id: 'read-test', title: 'Read state', status: 'idle', lastTurnCompletedAt: completion }, workspace: { label: 'App' } } as ThreadDetailDto;
    const { result, unmount } = renderHook(() => useWorkbenchNavigation(detail, [detail.thread], 'mac'));
    await waitFor(() => expect(result.current.threads[0]?.status).toBe('unread'));
    act(() => result.current.onToggleFavorite());
    await waitFor(() => expect(result.current.favorite).toBe(true));
    expect(ref.readCompletedAt).toBeNull();
    expect(result.current.threads[0]?.status).toBe('unread');
    focus.mockReturnValue(true);
    act(() => window.dispatchEvent(new Event('focus')));
    await waitFor(() => expect(result.current.threads[0]?.status).toBe('idle'));
    expect(ref.readCompletedAt).toBe(completion);
    unmount();
    focus.mockRestore();
  });
  it('keeps same-ID threads on different devices separate and monitors shared threads with explicit URLs', async () => {
    const references = [
      {
        deviceId: 'mac',
        threadId: 'same-id',
        title: 'Mac review',
        workspaceLabel: 'App',
        favorite: false,
        visitedAt: '2026-09-19',
      },
      {
        deviceId: 'wsl',
        threadId: 'same-id',
        title: 'WSL review',
        workspaceLabel: 'Server',
        favorite: true,
        visitedAt: '2026-09-18',
      },
      {
        deviceId: 'shared-device',
        threadId: 'shared-thread',
        title: 'Shared review',
        workspaceLabel: 'Team',
        favorite: true,
        visitedAt: '2026-09-18',
      },
    ];
    vi.mocked(request).mockImplementation(async (url, init) => {
      if (url === 'relay/account/workbench') {
        if (init?.method === 'POST') {
          const visit = JSON.parse(String(init.body));
          if (visit.favorite !== undefined)
            references.find(
              (r) =>
                r.deviceId === visit.deviceId && r.threadId === visit.threadId,
            )!.favorite = visit.favorite;
        }
        return { threads: structuredClone(references), notifications: [] };
      }
      if (String(url).includes('/shared-device/'))
        return { thread: { status: 'running' } };
      return { thread: { status: 'idle' } };
    });
    const detail = {
      thread: {
        id: 'same-id',
        workspaceId: 'app',
        title: 'Mac review',
        status: 'idle',
      },
      workspace: { label: 'App' },
    } as ThreadDetailDto;
    const { result } = renderHook(() =>
      useWorkbenchNavigation(detail, [detail.thread], 'mac'),
    );
    await waitFor(() => expect(result.current.threads).toHaveLength(3));
    await waitFor(() =>
      expect(
        result.current.threads.find(
          (t) => t.key === 'shared-device:shared-thread',
        )?.status,
      ).toBe('running'),
    );
    expect(
      result.current.threads.find((t) => t.key === 'wsl:same-id')?.href,
    ).toBe('/devices/wsl/threads/same-id');
    expect(result.current.favorite).toBe(false);
    act(() => result.current.onToggleFavorite());
    await waitFor(() => expect(result.current.favorite).toBe(true));
    expect(request).toHaveBeenCalledWith(
      'relay/devices/shared-device/api/threads/shared-thread?view=summary&limit=1&compact=1',
      expect.anything(),
    );
    const writes = vi
      .mocked(request)
      .mock.calls.filter(([, init]) => init?.method === 'POST')
      .map(([, init]) => JSON.parse(String(init?.body)));
    expect(writes.at(-1)).toMatchObject({
      deviceId: 'mac',
      threadId: 'same-id',
      favorite: true,
    });
    expect(references.find((t) => t.deviceId === 'wsl')?.favorite).toBe(true);
    await act(async () => result.current.onToggleThreadFavorite('wsl:same-id'));
    expect(references.find((t) => t.deviceId === 'wsl')?.favorite).toBe(false);
    expect(references.find((t) => t.deviceId === 'mac')?.favorite).toBe(true);
    expect(request).toHaveBeenLastCalledWith('relay/account/workbench', expect.objectContaining({
      method: 'POST', body: expect.stringContaining('"deviceId":"wsl"'),
    }));
  });
});

it('opens saved threads from every bound Agent on this hub and silently drops forbidden/missing references', async () => {
  localStorage.clear();
  // A Treer hub serves its Web UI locally, not through a relay.
  vi.mocked(relayModeActive).mockReturnValue(false);
  const scope = { kind: 'treerAgent', boundThreadId: 'root', hubId: 'hub-one' } as NonNullable<RuntimeConfigDto['hostScope']>;
  const root = { id: 'root', workspaceId: 'project', title: 'Root', status: 'idle' } as ThreadDto;
  const child = { ...root, id: 'child', parentThreadId: 'root', rootThreadId: 'root', workspaceId: 'child-project' };
  const other = { ...root, id: '333', title: 'Other bound Agent' };
  const key = browserStateKey('remote-codex.local-workbench.v1', scope);
  const stored = { threads: [root,child,other,{...root,id:'forbidden'},{...root,id:'missing'}].map(thread => ({
    deviceId: null, threadId: thread.id, title: thread.title, workspaceLabel: 'Project', favorite: true,
  })), notifications: [] };
  localStorage.setItem(key, JSON.stringify(stored));
  localStorage.setItem('remote-codex.local-workbench.v1', JSON.stringify({ threads: [{ deviceId:null,threadId:'leaked-old-state' }],notifications:[] }));
  vi.mocked(fetchRuntimeConfig).mockResolvedValue({ hostScope: scope } as RuntimeConfigDto);
  vi.mocked(request).mockImplementation(async path => {
    if (String(path).includes('forbidden')) throw new ApiError(403, { code:'thread_scope_forbidden',message:'Denied' });
    if (String(path).includes('missing')) throw new ApiError(404, { code:'not_found',message:'Missing' });
    throw new Error(`Unexpected request ${path}`);
  });
  const detail = { thread: child, workspace: { label: 'Child project' } } as ThreadDetailDto;
  const wrapper = ({ children }: { children: ReactNode }) => <HostCapabilitiesProvider scope="local">{children}</HostCapabilitiesProvider>;
  const { result, unmount } = renderHook(() => useWorkbenchNavigation(detail, [root, child, other], null), { wrapper });
  await waitFor(() => expect(result.current?.navigationReady).toBe(true));
  expect(result.current.threads.map(thread => thread.key).sort()).toEqual(['local:333','local:child','local:root']);
  expect(result.current.threads.find(thread => thread.key === 'local:333')).toMatchObject({href:'/threads/333',favorite:true});
  expect(JSON.parse(localStorage.getItem(key)!).threads.map((r: {threadId:string}) => r.threadId)).toEqual(['root','child','333']);
  expect(result.current.error).toBeNull();
  unmount();
  const otherScope = { ...scope, hubId:'different-hub',boundThreadId:'other-root' };
  const otherRoot = { ...root,id:'other-root' };
  localStorage.setItem(browserStateKey('remote-codex.local-workbench.v1',otherScope), JSON.stringify({threads:[{
    deviceId:null,threadId:otherRoot.id,title:'Other hub',workspaceLabel:'Other hub',favorite:true,
  }],notifications:[]}));
  vi.mocked(fetchRuntimeConfig).mockResolvedValue({hostScope:otherScope} as RuntimeConfigDto);
  const otherHub = renderHook(() => useWorkbenchNavigation(null,[otherRoot],null),{wrapper});
  await waitFor(() => expect(otherHub.result.current?.navigationReady).toBe(true));
  expect(otherHub.result.current.threads.map(thread => thread.key)).toEqual(['local:other-root']);
  expect(otherHub.result.current.threads[0]?.favorite).toBe(true);
  otherHub.unmount(); localStorage.clear();
  vi.mocked(relayModeActive).mockReturnValue(true);
});

it('isolates navigation by hub and mount without importing legacy shortcuts', () => {
  const scope = { kind:'treerAgent',boundThreadId:'x',hubId:'hub-a' } as NonNullable<RuntimeConfigDto['hostScope']>;
  const key = (hubId: string, mount: string) => browserStateKey('remote-codex.local-workbench.v1',{...scope,hubId},mount);
  expect(new Set([key('hub-a','/agent-a/'),key('hub-a','/agent-b/'),key('hub-b','/agent-a/')]).size).toBe(3);
  expect(key('hub-a','/agent-a/')).not.toBe('remote-codex.local-workbench.v1');
  expect(browserStateKey('test',null)).toBe('test');
});

describe('thread switch', () => {
  it('keeps the workspace tabs while the switched-to thread is still loading', async () => {
    vi.mocked(request).mockImplementation(async url => {
      if (url === 'relay/account/workbench') return { threads: [], notifications: [] };
      return { thread: { id: String(url).split('/threads/')[1]?.split('?')[0], status: 'idle' } };
    });
    const thread = (id: string, createdAt: string) => ({ id, workspaceId: 'research', title: id, status: 'idle', createdAt }) as ThreadDto;
    const list = [thread('a', '2026-10-01'), thread('b', '2026-10-02'), thread('c', '2026-10-03')];
    // The page remounts on a switch: no detail yet, only the route and the device's list.
    const { result, unmount } = renderHook(() => useWorkbenchNavigation(null, list, 'wsl', 'b'));
    expect(result.current.workspaceThreads.map(tab => tab.key)).toEqual(['wsl:a', 'wsl:b', 'wsl:c']);
    expect(result.current.currentKey).toBe('wsl:b');
    unmount();
  });
});


it('uses the shell index for owned sidebar threads without another device read', async () => {
  const thread = { id: 'indexed-thread', workspaceId: 'app', title: 'Live indexed thread', status: 'running', deviceId: 'indexed-device', key: 'indexed-device:indexed-thread' } as DesktopIndex['threads'][number];
  let index = { devices: [{ id: 'indexed-device', connected: true }], threads: [thread], syncedDeviceIds: ['indexed-device'] } as unknown as DesktopIndex;
  let notify = () => {};
  const focusDevices = vi.fn<DesktopIndexStore["focusDevices"]>(() => () => {});
  const store = { getSnapshot: () => index, subscribe: (listener: () => void) => { notify = listener; return () => {}; }, focusDevices } as unknown as DesktopIndexStore;
  vi.mocked(request).mockClear();
  vi.mocked(request).mockImplementation(async url => {
    if (url === 'relay/account/workbench') return { threads: [{ deviceId: 'indexed-device', threadId: thread.id, title: thread.title, workspaceLabel: 'App', favorite: true }], notifications: [] };
    throw new Error(`Unexpected device read: ${url}`);
  });
  const { result, unmount } = renderHook(() => useWorkbenchNavigation(null, [], 'other-device'), {
    wrapper: ({ children }) => <DesktopStoreContext.Provider value={store}>{children}</DesktopStoreContext.Provider>,
  });
  await waitFor(() => expect(result.current.threads.find(row => row.key === thread.key)?.status).toBe('running'));
  act(() => { index = { ...index, threads: [{ ...thread, status: 'idle' }] }; notify(); });
  await waitFor(() => expect(result.current.threads.find(row => row.key === thread.key)?.status).toBe('idle'));
  expect(vi.mocked(request).mock.calls.every(([url]) => url === 'relay/account/workbench')).toBe(true);
  unmount();
});

describe('open tabs of deleted threads', () => {
  const OPEN_TABS = 'pockymoe.open-tabs.v2';
  const thread = (id: string, extra: Partial<ThreadDto> = {}) => ({ id, workspaceId: 'research', title: id, status: 'idle', createdAt: `2026-10-0${id.length}`, ...extra }) as ThreadDto;
  const tab = (device: string, id: string) => ({ key: `${device}:${id}`, title: id, subtitle: 'Research', href: `/devices/${device}/threads/${id}` });
  const stored = () => (JSON.parse(localStorage.getItem(OPEN_TABS) ?? '{"items":[]}').items as { key: string }[]).map(entry => entry.key);
  const answer = (summary: (url: string) => unknown) => vi.mocked(request).mockImplementation(async url => {
    if (url === 'relay/account/workbench') return { threads: [], notifications: [] };
    return summary(String(url));
  });

  it('keeps the devices of open tabs live in the account index, and only those', async () => {
    localStorage.setItem(OPEN_TABS, JSON.stringify({ items: [tab('wsl', 'f1'), tab('mac', 'f2'), tab('wsl', 'f3'), tab('local', 'f4')] }));
    answer(() => { throw new Error('no device reads'); });
    const release = vi.fn();
    const focusDevices = vi.fn<DesktopIndexStore["focusDevices"]>(() => release);
    const index = { devices: [], threads: [], syncedDeviceIds: [] } as unknown as DesktopIndex;
    const store = { getSnapshot: () => index, subscribe: () => () => {}, focusDevices } as unknown as DesktopIndexStore;
    const page = renderHook(() => useWorkbenchNavigation(null, [], 'wsl', 'f1'), {
      wrapper: ({ children }) => <DesktopStoreContext.Provider value={store}>{children}</DesktopStoreContext.Provider>,
    });
    await waitFor(() => expect(focusDevices).toHaveBeenLastCalledWith(['mac', 'wsl']));
    page.unmount();
    expect(release).toHaveBeenCalled();
  });

  it('closes a deleted thread\'s tab at once, also when its page unmounts right after (it left the deleted thread)', async () => {
    localStorage.removeItem(OPEN_TABS);
    answer(() => { throw new Error('no device reads'); });
    const list = [thread('a1'), thread('b1')];
    const page = renderHook(({ route }) => useWorkbenchNavigation(null, list, 'wsl', route), { initialProps: { route: 'a1' } });
    page.rerender({ route: 'b1' });
    await waitFor(() => expect(stored()).toEqual(['wsl:a1', 'wsl:b1']));
    // The menu deletes the open thread, navigates away, and the page unmounts.
    act(() => { void page.result.current.onThreadRemoved('wsl:b1'); page.unmount(); });
    expect(stored()).toEqual(['wsl:a1']);
    const next = renderHook(() => useWorkbenchNavigation(null, [list[0]!], 'wsl', 'a1'));
    expect(next.result.current.openTabs.map(entry => entry.key)).toEqual(['wsl:a1']);
    next.unmount();
  });

  it('keeps the files opened from a conversation with its tab, through a rename, and drops them with it', async () => {
    const files = [{ thread: '/devices/wsl/threads/f1', path: 'src/cart.js' }, { broken: true }];
    localStorage.setItem(OPEN_TABS, JSON.stringify({ items: [{ ...tab('wsl', 'fa'), files }, tab('wsl', 'fb')] }));
    answer(() => { throw new Error('no device reads'); });
    const list = [thread('fa', { title: 'Renamed' }), thread('fb')];
    const page = renderHook(() => useWorkbenchNavigation(null, list, 'wsl', 'fa'));
    const saved = () => (JSON.parse(localStorage.getItem(OPEN_TABS)!).items as { key: string; title: string; files?: unknown }[]);
    await waitFor(() => expect(saved()[0]).toMatchObject({ title: 'Renamed', files: [files[0]] }));
    act(() => page.result.current.updateOpenFiles(open => [...open, { thread: '/devices/wsl/threads/fa', path: 'docs/a b.md' }]));
    expect(page.result.current.openTabs[0]!.files).toEqual([
      expect.objectContaining({ path: 'src/cart.js', name: 'cart.js', href: '/devices/wsl/threads/f1?file=src%2Fcart.js' }),
      expect.objectContaining({ path: 'docs/a b.md', name: 'a b.md', href: '/devices/wsl/threads/fa?file=docs%2Fa+b.md' }),
    ]);
    act(() => page.result.current.onCloseFile(page.result.current.openTabs[0]!.files![0]!));
    expect(page.result.current.openTabs[0]!.files!.map(file => file.path)).toEqual(['docs/a b.md']);
    act(() => page.result.current.onCloseTab('wsl:fa'));
    page.unmount();
    expect(saved().filter(entry => entry.files)).toEqual([]);
  });

  it('removes the tab in every navigation on the page and never adds it back while a stale list names it', async () => {
    localStorage.setItem(OPEN_TABS, JSON.stringify({ items: [tab('wsl', 'a2'), tab('wsl', 'b2')] }));
    answer(() => { throw new Error('no device reads'); });
    const list = [thread('a2'), thread('b2'), thread('b2-agent', { parentThreadId: 'b2', rootThreadId: 'b2' })];
    const page = renderHook(() => useWorkbenchNavigation(null, list, 'wsl', 'b2'));
    const frame = renderHook(() => useWorkbenchNavigation(null, list, 'wsl'));
    expect(frame.result.current.openTabs.map(entry => entry.key)).toEqual(['wsl:a2', 'wsl:b2', 'wsl:b2-agent']);
    await act(async () => { await frame.result.current.onThreadRemoved('wsl:b2'); });
    // Its agent threads go with the conversation's tab.
    expect(page.result.current.openTabs.map(entry => entry.key)).toEqual(['wsl:a2']);
    expect(frame.result.current.openTabs.map(entry => entry.key)).toEqual(['wsl:a2']);
    page.rerender();
    expect(stored()).toEqual(['wsl:a2']);
    page.unmount(); frame.unmount();
  });

  it('says where deleting the open thread leads, as closing its tab does', async () => {
    localStorage.setItem(OPEN_TABS, JSON.stringify({ items: [tab('wsl', 'a3'), tab('wsl', 'b3'), tab('wsl', 'c3')] }));
    answer(() => { throw new Error('no device reads'); });
    const list = [thread('a3'), thread('b3'), thread('c3'), thread('b3-agent', { parentThreadId: 'b3', rootThreadId: 'b3' })];
    const { result, rerender, unmount } = renderHook(({ route }) => useWorkbenchNavigation(null, list, 'wsl', route), { initialProps: { route: 'b3' } });
    expect(result.current.hrefAfterRemoving('wsl:b3')).toBe('/devices/wsl/threads/c3');
    expect(result.current.hrefAfterRemoving('wsl:a3')).toBeNull();
    rerender({ route: 'c3' });
    expect(result.current.hrefAfterRemoving('wsl:c3')).toBe('/devices/wsl/threads/b3');
    // Inside a conversation: deleting the agent thread returns to it; deleting the
    // conversation leaves for the next tab.
    rerender({ route: 'b3-agent' });
    expect(result.current.hrefAfterRemoving('wsl:b3-agent')).toBe('/devices/wsl/threads/b3');
    expect(result.current.hrefAfterRemoving('wsl:b3')).toBe('/devices/wsl/threads/c3');
    unmount();
    localStorage.setItem(OPEN_TABS, JSON.stringify({ items: [tab('wsl', 'a3')] }));
    const only = renderHook(() => useWorkbenchNavigation(null, list, 'wsl', 'a3'));
    expect(only.result.current.hrefAfterRemoving('wsl:a3')).toBe('/devices/wsl/threads?workspaceId=research');
    only.unmount();
    const workspace = renderHook(() => useWorkbenchNavigation(null, list, 'wsl'));
    expect(workspace.result.current.hrefAfterRemoving('wsl:a3')).toBeNull();
    workspace.unmount();
  });

  it('keeps a conversation\'s folder across its agent threads and its title, and goes to its neighbour there when it is deleted', () => {
    localStorage.setItem(OPEN_TABS, JSON.stringify({ items: [tab('wsl', 'x6'), { folder: 'f', name: 'Work', tabs: [tab('wsl', 'a6'), tab('mac', 'b6')] }, tab('wsl', 'y6')] }));
    answer(() => { throw new Error('no device reads'); });
    const list = [thread('x6'), thread('a6', { title: 'Renamed' }), thread('a6-agent', { parentThreadId: 'a6', rootThreadId: 'a6' }), thread('y6'), thread('new6')];
    const { result, rerender, unmount } = renderHook(({ route }) => useWorkbenchNavigation(null, list, 'wsl', route), { initialProps: { route: 'a6-agent' } });
    const folders = () => result.current.tabFolders;
    expect(folders().order).toEqual(['wsl:x6', 'folder:f', 'wsl:y6']);
    expect(folders().list).toEqual([{ key: 'folder:f', name: 'Work', tabs: ['wsl:a6', 'mac:b6'] }]);
    expect(result.current.openTabs.map(entry => entry.key)).toEqual(['wsl:x6', 'wsl:a6', 'wsl:a6-agent', 'mac:b6', 'wsl:y6']);
    expect(result.current.hrefAfterRemoving('wsl:a6')).toBe('/devices/mac/threads/b6');
    // A conversation opened from there stands beside the folder.
    rerender({ route: 'new6' });
    expect(folders().order).toEqual(['wsl:x6', 'folder:f', 'wsl:new6', 'wsl:y6']);
    act(() => folders().onMove('wsl:new6', 'folder:f'));
    act(() => folders().onRename('folder:f', 'Research'));
    act(() => folders().onCreate('Other', 'wsl:y6'));
    expect(folders().list.map(({ name, tabs }) => ({ name, tabs }))).toEqual([{ name: 'Research', tabs: ['wsl:a6', 'mac:b6', 'wsl:new6'] }, { name: 'Other', tabs: ['wsl:y6'] }]);
    act(() => result.current.onReorderOpenTabs(['folder:f', 'wsl:x6']));
    expect(folders().order.slice(0, 2)).toEqual(['folder:f', 'wsl:x6']);
    // Closing the open one takes it out at once, before the next page opens.
    act(() => result.current.onCloseTab('wsl:new6'));
    expect(result.current.openTabs.map(entry => entry.key)).not.toContain('wsl:new6');
    act(() => folders().onDissolve('folder:f'));
    expect(result.current.openTabs.map(entry => entry.key)).toEqual(['wsl:a6', 'wsl:a6-agent', 'mac:b6', 'wsl:x6', 'wsl:y6']);
    // One tab dropped onto another: both go into the new folder, in the other's place.
    act(() => folders().onCreate('Pair', 'mac:b6', 'wsl:x6'));
    expect(folders().list.find(folder => folder.name === 'Pair')!.tabs).toEqual(['mac:b6', 'wsl:x6']);
    expect(folders().order).toEqual(['wsl:a6', ...['Pair', 'Other'].map(name => folders().list.find(folder => folder.name === name)!.key)]);
    unmount();
  });

  it('drops tabs of threads deleted elsewhere once their device confirms, keeping unreachable ones and the open one', async () => {
    localStorage.setItem(OPEN_TABS, JSON.stringify({ items: [tab('wsl', 'live4'), tab('wsl', 'gone4'), tab('wsl', 'offline4'), tab('wsl', 'open4'), tab('away', 'unlisted4')] }));
    const reads: string[] = [];
    answer(url => {
      reads.push(url);
      if (url.includes('/gone4') || url.includes('/open4')) throw new ApiError(404, { code: 'not_found', message: 'thread not found' });
      if (url.includes('/offline4')) throw new ApiError(503, { code: 'service_unavailable', message: 'Device offline' });
      throw new Error(`Unexpected URL: ${url}`);
    });
    // The device's live list no longer names the deleted thread, the unreachable one or the open one.
    const { result, unmount } = renderHook(() => useWorkbenchNavigation(null, [thread('live4')], 'wsl', 'open4'));
    await waitFor(() => expect(result.current.openTabs.map(entry => entry.key)).toEqual(['wsl:live4', 'wsl:offline4', 'wsl:open4', 'away:unlisted4']), { timeout: 3000 });
    expect(stored()).toEqual(['wsl:live4', 'wsl:offline4', 'wsl:open4', 'away:unlisted4']);
    // Only the tabs missing from a list are asked about; a device with no list is left alone.
    expect(reads.filter(url => url.startsWith('relay/devices/')).sort()).toEqual([
      'relay/devices/wsl/api/threads/gone4?view=summary&limit=1&compact=1',
      'relay/devices/wsl/api/threads/offline4?view=summary&limit=1&compact=1',
    ]);
    unmount();
  });

  it('drops local recents and tabs of threads deleted elsewhere, asking only about the ones the list leaves out', async () => {
    vi.mocked(relayModeActive).mockReturnValue(false);
    const reference = (threadId: string) => ({ deviceId: null, threadId, title: threadId, workspaceLabel: 'Research', favorite: false, visitedAt: '2026-11-19T00:00:00Z' });
    localStorage.setItem('remote-codex.local-workbench.v1', JSON.stringify({ threads: [reference('live5'), reference('gone5')], notifications: [] }));
    localStorage.setItem(OPEN_TABS, JSON.stringify({ items: [tab('local', 'live5'), tab('local', 'gone5')] }));
    const reads: string[] = [];
    vi.mocked(request).mockImplementation(async url => {
      if (url === 'api/account/notifications/events') return [];
      reads.push(String(url));
      if (String(url).startsWith('api/threads/gone5?')) throw new ApiError(404, { code: 'not_found', message: 'thread not found' });
      throw new Error(`Unexpected URL: ${url}`);
    });
    const { result, unmount } = renderHook(() => useWorkbenchNavigation(null, [thread('live5')], null, undefined, { sharesDeviceThreads: true }));
    await waitFor(() => expect(result.current.threads.map(entry => entry.key)).toEqual(['local:live5']));
    expect(JSON.parse(localStorage.getItem('remote-codex.local-workbench.v1')!).threads.map((r: { threadId: string }) => r.threadId)).toEqual(['live5']);
    await waitFor(() => expect(result.current.openTabs.map(entry => entry.key)).toEqual(['local:live5']), { timeout: 3000 });
    expect(reads.every(url => url.startsWith('api/threads/gone5?'))).toBe(true);
    unmount();
    vi.mocked(relayModeActive).mockReturnValue(true);
  });

  it('keeps stored open-tab agent keys while workbench references load ahead of device thread lists, then updates them', async () => {
    localStorage.setItem(OPEN_TABS, JSON.stringify({ items: [{ ...tab('wsl', 'ag1'), agent: 'antigravity' }] }));
    vi.mocked(request).mockImplementation(async url => {
      if (url === 'relay/account/workbench') {
        return { threads: [{ deviceId: 'wsl', threadId: 'ag1', title: 'ag1', workspaceLabel: 'Research', favorite: false }], notifications: [] };
      }
      return { thread: thread('ag1') };
    });
    const { result, rerender, unmount } = renderHook(({ list }) =>
      useWorkbenchNavigation(null, list, 'wsl', 'ag1', { sharesDeviceThreads: true }),
    { initialProps: { list: [] as ThreadDto[] } });
    await waitFor(() => expect(result.current.navigationReady).toBe(true));
    expect(result.current.openTabs.find(entry => entry.key === 'wsl:ag1')?.agent).toBe('antigravity');
    expect((JSON.parse(localStorage.getItem(OPEN_TABS)!).items as { key: string; agent?: string }[])[0]?.agent).toBe('antigravity');
    rerender({ list: [thread('ag1', { provider: 'acp', agentId: 'qwen' })] });
    await waitFor(() => expect(result.current.openTabs.find(entry => entry.key === 'wsl:ag1')?.agent).toBe('qwen'));
    expect((JSON.parse(localStorage.getItem(OPEN_TABS)!).items as { key: string; agent?: string }[])[0]?.agent).toBe('qwen');
    unmount();
  });
});

describe('the sidebar\'s own workspace list', () => {
  const row = (id: string, rest: Partial<ThreadDto> = {}) => ({ id, title: id, workspaceId: 'side', status: 'idle', createdAt: `2026-12-${id}`, ...rest }) as ThreadDto;
  const state = { phase: 'ready', known: true, whole: true, error: null, access: 'owner', retry: () => {} } as const;
  const mount = (threads: ThreadDto[], threadList: NonNullable<NonNullable<Parameters<typeof useWorkbenchNavigation>[4]>['threadList']>, route = 'root', device: string | null = 'side-device') =>
    renderHook(props => useWorkbenchNavigation(null, props.threads, props.device, props.route, { sharesDeviceThreads: true, threadList: props.threadList }), { initialProps: { threads, threadList, route, device } });
  beforeEach(() => { vi.mocked(request).mockResolvedValue({ threads: [], notifications: [] }); });

  const list = [
    row('root'), row('agent', { parentThreadId: 'root', rootThreadId: 'root', closedAt: '2026-12-02' }),
    row('orphan', { parentThreadId: 'gone', rootThreadId: 'gone' }), row('closed-root', { closedAt: '2026-12-02' }),
    row('its-agent', { parentThreadId: 'closed-root', rootThreadId: 'closed-root' }),
    row('detached', { createdByThreadId: 'root' } as Partial<ThreadDto>),
  ];
  const leftovers = (view: ReturnType<typeof mount>) => view.result.current.workspaceThreads.filter(thread => thread.leftover).map(thread => thread.key.split(':')[1]).sort();

  it('sets apart threads whose conversation is gone, and only with an owner\'s whole list', () => {
    const view = mount(list, state);
    expect(leftovers(view)).toEqual(['closed-root', 'its-agent', 'orphan']);
    expect(view.result.current.workspaceThreadsStatus).toEqual({ state: 'ready', known: true });
    view.rerender({ threads: list, route: 'root', device: 'side-device', threadList: { ...state, access: 'shared' } });
    expect(leftovers(view)).toEqual([]);
    view.rerender({ threads: list, route: 'root', device: 'side-device', threadList: { ...state, whole: false } });
    expect(leftovers(view)).toEqual([]);
    view.unmount();
  });

  it('says loading until the list and the access are known, then how it ended', () => {
    const view = mount([row('orphan', { parentThreadId: 'gone', rootThreadId: 'gone' })], { ...state, phase: 'loading', known: false, whole: false }, 'orphan');
    expect(view.result.current.workspaceThreadsStatus).toEqual({ state: 'loading', known: false });
    expect(leftovers(view)).toEqual([]);
    view.rerender({ threads: list, route: 'root', device: 'side-device', threadList: { ...state, access: 'pending' } });
    expect(view.result.current.workspaceThreadsStatus).toEqual({ state: 'loading', known: false });
    view.rerender({ threads: list, route: 'root', device: 'side-device', threadList: { ...state, phase: 'failed', error: new Error('No answer') } });
    expect(view.result.current.workspaceThreadsStatus).toMatchObject({ state: 'failed', known: true, message: 'No answer' });
    view.unmount();
  });

  it('never lists the last workspace under the next thread', () => {
    const view = mount(list, state);
    expect(view.result.current.workspaceThreads).toHaveLength(6);
    view.rerender({ threads: [], route: 'elsewhere', device: 'other-side-device', threadList: { ...state, phase: 'loading', known: false, whole: false } });
    expect(view.result.current.workspaceThreads).toEqual([]);
    expect(view.result.current.workspaceThreadsStatus).toEqual({ state: 'loading', known: false });
    view.unmount();
  });
});
