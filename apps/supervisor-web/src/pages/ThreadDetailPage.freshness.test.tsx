import { act, render, screen, waitFor } from '@testing-library/react';
import { MemoryRouter, Route, Routes, useNavigate } from 'react-router-dom';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { ThreadDetailDto, ThreadDto, ThreadEventEnvelope } from '@pockymoe/shared';
import { setLocale } from '@pockymoe/thread-ui/i18n';
import { getThreadCaches, rememberThreadDetail } from './threadCaches';
import * as api from '../lib/api';

vi.mock('../lib/api', async (original) => {
  const actual = await original<typeof import('../lib/api')>();
  return {
    ...actual,
    relayModeActive: vi.fn(() => false),
    relayModeEnabled: vi.fn(() => false),
    relaySharingActive: vi.fn(() => false),
    fetchThreadDetail: vi.fn(),
    resumeThread: vi.fn(),
    fetchThreads: vi.fn(async () => []),
    fetchThreadGroup: vi.fn(async () => []),
    fetchThreadCapabilitySnapshot: vi.fn(async () => ({
      provider: 'claude',
      agentId: 'claude',
      availability: 'ready',
      negotiated: null,
      effectiveCapabilities: null,
      toolboxItems: [],
    })),
    fetchThreadModels: vi.fn(async () => []),
    fetchThreadAgents: vi.fn(async () => []),
    fetchAgentStatus: vi.fn(async () => null),
    fetchSupervisorHealth: vi.fn(async () => ({ ok: true })),
    fetchThreadTurnDetail: vi.fn(),
    connectSupervisorEvents: vi.fn(),
  };
});

vi.mock('../components/ThreadInspector', () => ({
  useThreadInspector: () => ({
    toolPanels: [],
    panel: null,
    openPanel: vi.fn(),
    closePanel: vi.fn(),
  }),
}));
vi.mock('../components/WorkbenchCollaboration', () => ({ WorkbenchCollaboration: () => null }));
vi.mock('../components/WorkbenchReferencePane', () => ({ WorkbenchReferencePane: () => null }));
vi.mock('../components/DeviceMonitor', () => ({ DeviceMonitor: () => null }));
vi.mock('../components/DeviceEncryptionStatus', () => ({
  DeviceEncryptionStatus: () => null,
  useConnectionDownShown: () => ({ shown: false, offline: false }),
}));
vi.mock('../components/PortMappingsControl', () => ({ PortMappingsControl: () => null }));
vi.mock('../components/onboarding/TourProvider', () => ({ TourLauncherButton: () => null }));
vi.mock('../components/HarnessSettingsModal', () => ({ HarnessSettingsModal: () => null }));
vi.mock('../components/DshConsoleEmbed', () => ({ DshConsoleSheet: () => null }));
vi.mock('../components/WorkspaceDialog', () => ({ WorkspaceDialog: () => null }));
vi.mock('./useThreadAuxiliaryActions', () => ({
  useThreadAuxiliaryActions: () => ({
    exportBusy: false,
    exportDialogOpen: false,
    exportTurnsState: { status: 'idle', data: null, error: null },
    forkTurnOptionsState: { status: 'idle', data: null, error: null },
    goalState: { status: 'idle', data: null, error: null },
    handleCreateHook: vi.fn(),
    handleExportTranscript: vi.fn(),
    handleForkLatest: vi.fn(),
    handleForkTurn: vi.fn(),
    handleOpenForkTurns: vi.fn(),
    handleOpenGoal: vi.fn(),
    handleOpenHooks: vi.fn(),
    handleOpenMcp: vi.fn(),
    handleOpenSkills: vi.fn(),
    handleTrustHook: vi.fn(),
    handleUntrustHook: vi.fn(),
    handleUpdateGoal: vi.fn(),
    handleUpdateHook: vi.fn(),
    hooksState: { status: 'idle', data: null, error: null },
    loadExportTurns: vi.fn(),
    mcpState: { status: 'idle', data: null, error: null },
    setExportDialogOpen: vi.fn(),
    setGoalState: vi.fn(),
    skillsState: { status: 'idle', data: null, error: null },
  }),
}));
vi.mock('./useSubscriptionUsage', () => ({ useSubscriptionUsage: () => null }));
vi.mock('./useThreadWorkspaceAdapter', () => ({ useThreadWorkspaceAdapter: () => null }));
const mockWorkbenchNavigation = {
  openTabs: [],
  workspaceThreads: [],
  threads: [],
  notifications: [],
  activeThreads: [],
  workspaces: [],
  currentKey: '',
  workspacePath: '/tmp/repo',
  workspaceLabel: () => undefined,
  onThreadRemoved: vi.fn(),
};
/** The thread list the page gave its tabs and sidebar last. */
let navigationThreads: ThreadDto[] = [];
const mockWorkbenchReference = {
  detail: null,
  retry: vi.fn(),
  onEvent: vi.fn(),
};
const mockThreadListPolling = { refresh: vi.fn(), markFresh: vi.fn() };
const mockThreadView = { socketOpened: vi.fn() };

vi.mock('./useWorkbenchNavigation', async (original) => ({
  ...(await original<typeof import('./useWorkbenchNavigation')>()),
  useWorkbenchNavigation: (_detail: unknown, threads: ThreadDto[]) => {
    navigationThreads = threads;
    return mockWorkbenchNavigation;
  },
}));
vi.mock('./useWorkbenchReference', () => ({
  useWorkbenchReference: () => mockWorkbenchReference,
}));
vi.mock('./useThreadListPolling', async (original) => ({
  ...(await original<typeof import('./useThreadListPolling')>()),
  useThreadListPolling: () => mockThreadListPolling,
}));
vi.mock('../lib/threadView', () => ({
  useThreadView: () => mockThreadView,
}));

// Keep ThreadDetailSurface lightweight while rendering the REAL ThreadTimeline
// so we verify both ThreadDetailPage's network/state logic and ThreadTimeline's
// refreshing banner + stall-label gating together.
vi.mock('@pockymoe/thread-ui', async (original) => {
  const actual = await original<typeof import('@pockymoe/thread-ui')>();
  return {
    ...actual,
    ThreadDetailSurface: ({
      detail,
      loading,
      timelineProps,
      adapter,
    }: {
      detail: ThreadDetailDto | null;
      loading?: boolean;
      timelineProps?: Record<string, unknown>;
      adapter?: { loadTurnDetail?: (turnId: string, options?: { tail?: number }) => Promise<unknown> };
    }) => (
      <div
        data-testid="surface-probe"
        data-thread-id={detail?.thread.id ?? ''}
        data-is-loaded={String(detail?.thread.isLoaded ?? '')}
        data-loading={String(Boolean(loading))}
        data-refreshing={String(Boolean(timelineProps?.detailRefreshing))}
      >
        {detail ? (
          <actual.ThreadTimeline
            threadId={detail.thread.id}
            turns={detail.turns}
            {...(detail.totalTurnCount !== undefined ? { totalTurnCount: detail.totalTurnCount } : {})}
            activeTurnId={detail.thread.activeTurnId}
            threadRunning={detail.thread.status === 'running'}
            liveOutput=""
            onLoadTurnDetail={adapter?.loadTurnDetail as never}
            {...(timelineProps as Record<string, unknown>)}
          />
        ) : null}
      </div>
    ),
  };
});

import { ThreadDetailPage } from './ThreadDetailPage';

type Deferred<T> = {
  promise: Promise<T>;
  resolve: (value: T) => void;
  reject: (err: unknown) => void;
};

function deferred<T>(): Deferred<T> {
  let resolve!: (value: T) => void;
  let reject!: (err: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

function makeDetail(opts: {
  id: string;
  updatedAt: string;
  isLoaded?: boolean;
  status?: ThreadDetailDto['thread']['status'];
  activeTurnId?: string | null;
  totalTurnCount?: number;
  turnId?: string;
  turnStatus?: ThreadDetailDto['turns'][number]['status'];
  text: string;
  itemCreatedAt?: string;
  deferredItemCount?: number;
}): ThreadDetailDto {
  const itemAt = opts.itemCreatedAt ?? opts.updatedAt;
  const turnId = opts.turnId ?? `${opts.id}-turn-1`;
  return {
    thread: {
      id: opts.id,
      workspaceId: 'ws-1',
      provider: 'claude',
      agentId: 'claude',
      providerSessionId: `sess-${opts.id}`,
      source: 'local_provider_import',
      title: `Thread ${opts.id}`,
      model: 'claude-opus-5-5',
      reasoningEffort: null,
      collaborationMode: 'default',
      approvalMode: 'guarded',
      sandboxMode: null,
      status: opts.status ?? 'idle',
      summaryText: null,
      lastError: null,
      activeTurnId: opts.activeTurnId ?? null,
      isLoaded: opts.isLoaded ?? true,
      isPinned: false,
      createdAt: '2026-11-01T00:00:00.000Z',
      updatedAt: opts.updatedAt,
      lastTurnStartedAt: itemAt,
      lastTurnCompletedAt: opts.turnStatus === 'inProgress' ? null : itemAt,
    },
    workspace: {
      id: 'ws-1',
      hostId: 'host-1',
      label: 'Workspace',
      absPath: '/tmp/repo',
      isFavorite: false,
      createdAt: '2026-11-01T00:00:00.000Z',
      lastOpenedAt: '2026-11-01T00:00:00.000Z',
    },
    workspacePathStatus: 'present',
    turns: [
      {
        id: turnId,
        startedAt: itemAt,
        completedAt: opts.turnStatus === 'inProgress' ? null : itemAt,
        status: opts.turnStatus ?? 'completed',
        error: null,
        hasDeferredItems: Boolean(opts.deferredItemCount),
        deferredItemCount: opts.deferredItemCount ?? 0,
        items: [
          { id: `${turnId}:user`, kind: 'userMessage', text: 'Prompt', createdAt: itemAt },
          { id: `${turnId}:assistant`, kind: 'agentMessage', text: opts.text, createdAt: itemAt },
        ],
      },
    ],
    totalTurnCount: opts.totalTurnCount ?? 1,
    pendingRequests: [],
    pendingSteers: [],
  };
}

let socketOnEvent: ((event: ThreadEventEnvelope) => void) | null = null;
let socketListeners: Record<string, Array<(e?: unknown) => void>> = {};
let mockSocket: {
  readyState: number;
  send: ReturnType<typeof vi.fn>;
  close: ReturnType<typeof vi.fn>;
  addEventListener: ReturnType<typeof vi.fn>;
};

let navRef: ((to: string) => void) | null = null;
function NavBridge() {
  navRef = useNavigate();
  return null;
}

function mountPage(initialPath: string) {
  return render(
    <MemoryRouter initialEntries={[initialPath]}>
      <NavBridge />
      <Routes>
        <Route path="/threads/:id" element={<ThreadDetailPage />} />
      </Routes>
    </MemoryRouter>,
  );
}

beforeEach(() => {
  setLocale('en', false);
  vi.clearAllMocks();
  const caches = getThreadCaches();
  caches.recentThreadDetails.clear();
  caches.pendingThreadDetails.clear();
  caches.navigationPreparedKeys.clear();
  caches.freshlyPreparedKeys.clear();
  caches.recentPrepareErrors.clear();
  socketOnEvent = null;
  socketListeners = {};
  mockSocket = {
    readyState: 0,
    send: vi.fn(),
    close: vi.fn(),
    addEventListener: vi.fn((type: string, cb: (e?: unknown) => void) => {
      (socketListeners[type] ??= []).push(cb);
    }),
  };
  vi.mocked(api.connectSupervisorEvents).mockImplementation((onEvent) => {
    socketOnEvent = onEvent;
    return mockSocket as unknown as WebSocket;
  });
});

afterEach(() => {
  vi.useRealTimers();
});

describe('ThreadDetailPage thread list', () => {
  it('lists the device while the conversation and its models are still read', async () => {
    const at = '2026-12-01T00:10:00.000Z';
    const slow = deferred<ThreadDetailDto>();
    const opened = makeDetail({ id: 'early-a', updatedAt: at, text: 'EARLY' });
    vi.mocked(api.fetchThreadDetail).mockReturnValue(slow.promise);
    vi.mocked(api.fetchThreads).mockClear();
    vi.mocked(api.fetchThreads).mockResolvedValue([opened.thread, { ...opened.thread, id: 'early-b' }]);
    const view = mountPage('/threads/early-a');
    await waitFor(() => expect(navigationThreads.map(thread => thread.id)).toContain('early-b'));
    await act(async () => { slow.resolve(opened); });
    expect(await screen.findByText('EARLY')).toBeTruthy();
    expect(navigationThreads.map(thread => thread.id).sort()).toEqual(['early-a', 'early-b']);
    view.unmount();
    vi.mocked(api.fetchThreads).mockResolvedValue([]);
  });

  it('keeps the whole conversation listed when only the opened closed agent thread can be read', async () => {
    const at = '2026-12-01T00:10:00.000Z';
    const root = makeDetail({ id: 'root', updatedAt: at, text: 'ROOT' });
    const agents = Array.from({ length: 23 }, (_, index) => {
      const agent = makeDetail({ id: `agent-${index}`, updatedAt: at, text: `AGENT-${index}` });
      return { ...agent, thread: { ...agent.thread, parentThreadId: 'root', rootThreadId: 'root', ...(index < 13 ? { closedAt: at } : {}) } };
    });
    const details = new Map([root, ...agents].map(detail => [detail.thread.id, detail]));
    vi.mocked(api.fetchThreadDetail).mockImplementation(async id => details.get(id)!);
    vi.mocked(api.resumeThread).mockImplementation(async id => details.get(id)!);
    vi.mocked(api.fetchThreads).mockResolvedValueOnce([...details.values()].map(detail => detail.thread));
    const family = () => navigationThreads.filter(thread => thread.rootThreadId === 'root');
    const view = mountPage('/threads/root');
    await waitFor(() => expect(family()).toHaveLength(23));

    // The device's list and the conversation's group are lost; the thread's own group answers.
    vi.mocked(api.fetchThreads).mockRejectedValue(new Error('no answer'));
    vi.mocked(api.fetchThreadGroup).mockImplementation(async id => {
      if (id === 'root') throw new Error('no answer');
      return [{ ...details.get(id)!.thread, parentThreadId: null, rootThreadId: null }];
    });
    // Later than the last list may be reused.
    const later = Date.now() + 60_000;
    const clock = vi.spyOn(Date, 'now').mockImplementation(() => later);
    await act(async () => { navRef!('/threads/agent-3'); });
    await waitFor(() => expect(api.fetchThreadGroup).toHaveBeenCalledWith('agent-3'));
    clock.mockRestore();
    await act(async () => { await new Promise(resolve => setTimeout(resolve, 20)); });
    expect(screen.getByText('AGENT-3')).toBeTruthy();
    expect(family()).toHaveLength(23);
    expect(family().filter(thread => thread.closedAt)).toHaveLength(13);
    expect(navigationThreads.some(thread => thread.id === 'root')).toBe(true);
    view.unmount();
    vi.mocked(api.fetchThreads).mockResolvedValue([]);
    vi.mocked(api.fetchThreadGroup).mockResolvedValue([]);
  });
});

describe('ThreadDetailPage freshness and parallel resume', () => {
  it('resume does not block or discard the detail read, and a slower stale resume cannot overwrite newer state', async () => {
    const caches = getThreadCaches();
    const cachedOld = makeDetail({
      id: 'thread-b',
      updatedAt: '2026-11-01T00:10:00.000Z',
      isLoaded: false,
      totalTurnCount: 1,
      text: 'OLD-CACHED-CONTENT',
    });
    rememberThreadDetail(caches, 'local:thread-b', cachedOld);

    const readDef = deferred<ThreadDetailDto>();
    const resumeDef = deferred<ThreadDetailDto>();
    vi.mocked(api.fetchThreadDetail).mockImplementation(() => readDef.promise);
    vi.mocked(api.resumeThread).mockImplementation(() => resumeDef.promise);

    mountPage('/threads/thread-b');

    // Cached content appears immediately, visibly marked as refreshing.
    expect(screen.getByText('OLD-CACHED-CONTENT')).toBeTruthy();
    expect(screen.getByTestId('thread-refreshing-indicator')).toBeTruthy();

    // Both detail read and harness resume start in parallel.
    await waitFor(() => {
      expect(api.fetchThreadDetail).toHaveBeenCalledTimes(1);
      expect(api.resumeThread).toHaveBeenCalledTimes(1);
    });

    // Detail read returns quickly while resume is STILL pending!
    const freshRead = makeDetail({
      id: 'thread-b',
      updatedAt: '2026-11-01T00:30:00.000Z',
      isLoaded: false,
      totalTurnCount: 3,
      turnId: 'thread-b-turn-3',
      text: 'FRESH-CONTENT-WHILE-RESUMING',
    });
    await act(async () => {
      readDef.resolve(freshRead);
      await readDef.promise;
    });

    // Newest content must be on screen immediately without waiting for resume!
    await waitFor(() => {
      expect(screen.getByText('FRESH-CONTENT-WHILE-RESUMING')).toBeTruthy();
    });
    expect(screen.queryByTestId('thread-refreshing-indicator')).toBeNull();

    // Later, the slow resume resolves with an OLDER snapshot (updatedAt T1 < T2) and isLoaded: true.
    const slowerStaleResume = makeDetail({
      id: 'thread-b',
      updatedAt: '2026-11-01T00:15:00.000Z',
      isLoaded: true,
      totalTurnCount: 2,
      turnId: 'thread-b-turn-2',
      text: 'STALE-RESUME-SNAPSHOT',
    });
    await act(async () => {
      resumeDef.resolve(slowerStaleResume);
      await resumeDef.promise;
    });

    // Newer content stays intact and isLoaded promotes to true.
    expect(screen.getByText('FRESH-CONTENT-WHILE-RESUMING')).toBeTruthy();
    expect(screen.queryByText('STALE-RESUME-SNAPSHOT')).toBeNull();
    expect(screen.getByTestId('surface-probe').getAttribute('data-is-loaded')).toBe('true');
  });

  it('a slow resume on another thread never blocks detail reads after switching routes', async () => {
    const caches = getThreadCaches();
    rememberThreadDetail(
      caches,
      'local:thread-b',
      makeDetail({
        id: 'thread-b',
        updatedAt: '2026-11-01T00:10:00.000Z',
        isLoaded: false,
        text: 'B-CACHED',
      }),
    );
    rememberThreadDetail(
      caches,
      'local:thread-a',
      makeDetail({
        id: 'thread-a',
        updatedAt: '2026-11-01T00:10:00.000Z',
        isLoaded: true,
        text: 'A-CACHED',
      }),
    );

    const resumeBDef = deferred<ThreadDetailDto>();
    const readADef = deferred<ThreadDetailDto>();
    vi.mocked(api.resumeThread).mockImplementation(() => resumeBDef.promise);
    vi.mocked(api.fetchThreadDetail).mockImplementation((id) => {
      if (id === 'thread-a') return readADef.promise;
      return Promise.resolve(
        makeDetail({
          id: 'thread-b',
          updatedAt: '2026-11-01T00:10:00.000Z',
          isLoaded: false,
          text: 'B-CACHED',
        }),
      );
    });

    mountPage('/threads/thread-b');
    await waitFor(() => expect(api.resumeThread).toHaveBeenCalledWith('thread-b', expect.anything(), null));

    // Switch to Thread A while Thread B's resume is still hanging.
    act(() => {
      navRef?.('/threads/thread-a');
    });

    await waitFor(() => {
      expect(api.fetchThreadDetail).toHaveBeenCalledWith('thread-a', { limit: 3 }, null);
    });

    await act(async () => {
      readADef.resolve(
        makeDetail({
          id: 'thread-a',
          updatedAt: '2026-11-01T00:40:00.000Z',
          isLoaded: true,
          totalTurnCount: 2,
          turnId: 'thread-a-turn-2',
          text: 'A-FRESH-WHILE-B-RESUMES',
        }),
      );
      await readADef.promise;
    });

    await waitFor(() => {
      expect(screen.getByText('A-FRESH-WHILE-B-RESUMES')).toBeTruthy();
    });

    // Cleanly settle B's pending resume afterwards and ensure A stays untouched.
    await act(async () => {
      resumeBDef.resolve(
        makeDetail({
          id: 'thread-b',
          updatedAt: '2026-11-01T00:11:00.000Z',
          isLoaded: true,
          text: 'B-RESUMED',
        }),
      );
      await resumeBDef.promise;
    });
    expect(screen.getByText('A-FRESH-WHILE-B-RESUMES')).toBeTruthy();
  });

  it('marks stale cached running turns as refreshing and suppresses the stall label until fresh data or live events arrive', async () => {
    const caches = getThreadCaches();
    const thirtyTwoMinAgo = new Date(Date.now() - 32 * 60_000).toISOString();
    rememberThreadDetail(
      caches,
      'local:thread-run',
      makeDetail({
        id: 'thread-run',
        updatedAt: thirtyTwoMinAgo,
        isLoaded: true,
        status: 'running',
        activeTurnId: 'run-turn-1',
        turnId: 'run-turn-1',
        turnStatus: 'inProgress',
        itemCreatedAt: thirtyTwoMinAgo,
        text: 'OLD-RUNNING-OUTPUT-32M-AGO',
      }),
    );

    const readDef = deferred<ThreadDetailDto>();
    vi.mocked(api.fetchThreadDetail).mockImplementation(() => readDef.promise);

    const { container } = mountPage('/threads/thread-run');

    // Cached running content renders with visible refreshing indicator and NO false "32 min without new output".
    expect(screen.getByText('OLD-RUNNING-OUTPUT-32M-AGO')).toBeTruthy();
    expect(screen.getByTestId('thread-refreshing-indicator').textContent).toContain('Refreshing');
    expect(container.querySelector('.thread-progress-quiet')).toBeNull();
    expect(
      container.querySelector('.thread-progress-indicator')?.getAttribute('data-progress-freshness'),
    ).toBe('unknown');

    // Fresh detail arrives with output from right now: refreshing clears and no stall label appears.
    const nowIso = new Date().toISOString();
    await act(async () => {
      readDef.resolve(
        makeDetail({
          id: 'thread-run',
          updatedAt: nowIso,
          isLoaded: true,
          status: 'running',
          activeTurnId: 'run-turn-1',
          turnId: 'run-turn-1',
          turnStatus: 'inProgress',
          itemCreatedAt: nowIso,
          text: 'FRESH-RUNNING-OUTPUT-NOW',
        }),
      );
      await readDef.promise;
    });

    await waitFor(() => {
      expect(screen.getByText('FRESH-RUNNING-OUTPUT-NOW')).toBeTruthy();
    });
    expect(screen.queryByTestId('thread-refreshing-indicator')).toBeNull();
    expect(container.querySelector('.thread-progress-quiet')).toBeNull();
    expect(
      container.querySelector('.thread-progress-indicator')?.getAttribute('data-progress-freshness'),
    ).toBe('recent');
  });

  it('does not discard an in-flight detail read when socket open and thread.updated bursts arrive', async () => {
    const caches = getThreadCaches();
    rememberThreadDetail(
      caches,
      'local:thread-burst',
      makeDetail({
        id: 'thread-burst',
        updatedAt: '2026-11-01T00:00:00.000Z',
        isLoaded: true,
        status: 'running',
        activeTurnId: 'burst-turn-1',
        turnId: 'burst-turn-1',
        turnStatus: 'inProgress',
        text: 'BURST-OLD-CACHED',
      }),
    );

    const firstRead = deferred<ThreadDetailDto>();
    const secondRead = deferred<ThreadDetailDto>();
    let calls = 0;
    vi.mocked(api.fetchThreadDetail).mockImplementation(() => {
      calls += 1;
      return calls === 1 ? firstRead.promise : secondRead.promise;
    });

    mountPage('/threads/thread-burst');
    await waitFor(() => expect(api.fetchThreadDetail).toHaveBeenCalledTimes(1));

    // Socket opens and multiple thread.updated events arrive while firstRead is STILL in flight!
    act(() => {
      mockSocket.readyState = 1;
      for (const cb of socketListeners.open ?? []) cb();
      socketOnEvent?.({
        type: 'thread.updated',
        threadId: 'thread-burst',
        timestamp: new Date().toISOString(),
        payload: {},
      });
    });
    // Wait past DETAIL_REFRESH_COALESCE_MS (150ms).
    await new Promise((r) => setTimeout(r, 220));
    act(() => {
      socketOnEvent?.({
        type: 'thread.updated',
        threadId: 'thread-burst',
        timestamp: new Date().toISOString(),
        payload: {},
      });
    });
    await new Promise((r) => setTimeout(r, 220));

    // Single-flight keeps firstRead alive instead of spawning and discarding overlapping GETs.
    expect(api.fetchThreadDetail).toHaveBeenCalledTimes(1);

    // Resolving firstRead immediately updates the screen, then schedules ONE trailing refresh.
    await act(async () => {
      firstRead.resolve(
        makeDetail({
          id: 'thread-burst',
          updatedAt: '2026-11-01T00:10:00.000Z',
          isLoaded: true,
          status: 'running',
          activeTurnId: 'burst-turn-1',
          turnId: 'burst-turn-1',
          turnStatus: 'inProgress',
          text: 'BURST-FIRST-READ-APPLIED',
        }),
      );
      await firstRead.promise;
    });

    await waitFor(() => {
      expect(screen.getByText('BURST-FIRST-READ-APPLIED')).toBeTruthy();
    });
    await waitFor(() => {
      expect(api.fetchThreadDetail).toHaveBeenCalledTimes(2);
    });
  });

  it('allows live events on a cached running turn to report recent progress without showing a stale stall label', async () => {
    const caches = getThreadCaches();
    const thirtyTwoMinAgo = new Date(Date.now() - 32 * 60_000).toISOString();
    rememberThreadDetail(
      caches,
      'local:thread-live',
      makeDetail({
        id: 'thread-live',
        updatedAt: thirtyTwoMinAgo,
        isLoaded: true,
        status: 'running',
        activeTurnId: 'live-turn-1',
        turnId: 'live-turn-1',
        turnStatus: 'inProgress',
        itemCreatedAt: thirtyTwoMinAgo,
        text: 'OLD-CACHED-LIVE-TURN',
      }),
    );

    const readDef = deferred<ThreadDetailDto>();
    vi.mocked(api.fetchThreadDetail).mockImplementation(() => readDef.promise);

    const { container } = mountPage('/threads/thread-live');

    expect(screen.getByTestId('thread-refreshing-indicator')).toBeTruthy();
    expect(container.querySelector('.thread-progress-quiet')).toBeNull();
    expect(
      container.querySelector('.thread-progress-indicator')?.getAttribute('data-progress-freshness'),
    ).toBe('unknown');

    // A live output event arrives before the HTTP detail refresh finishes.
    act(() => {
      socketOnEvent?.({
        type: 'thread.output.delta',
        threadId: 'thread-live',
        timestamp: new Date().toISOString(),
        payload: {
          turnId: 'live-turn-1',
          itemId: 'live-item-1',
          sequence: 1,
          delta: 'Live token arrived',
        },
      });
    });

    await waitFor(() => {
      expect(
        container.querySelector('.thread-progress-indicator')?.getAttribute('data-progress-freshness'),
      ).toBe('recent');
    });
    expect(container.querySelector('.thread-progress-quiet')).toBeNull();
    // Refreshing banner stays up until the authoritative detail read finishes.
    expect(screen.getByTestId('thread-refreshing-indicator')).toBeTruthy();
  });
});
