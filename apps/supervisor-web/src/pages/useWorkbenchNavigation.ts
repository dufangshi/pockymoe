import { getThreadDraftPreview } from './useThreadDrafts';
import { DesktopStoreContext } from '../desktop/data/context';
import { useFocusedDevices } from '../desktop/data/focus';
import { NOTIFICATION_CHANGE } from '../lib/notificationSettings';
import { useBrowserStateKey } from '../lib/browserStateScope';
import { narrationQuery } from '../lib/transcriptPreferences';
import { useHostScope } from '../lib/hostCapabilities';
import { getLocale, translate, useI18n } from '@pockymoe/thread-ui/i18n';
import { useCallback, useContext, useEffect, useMemo, useRef, useState } from 'react';
import type { ThreadActionRequestDto, ThreadDetailDto, ThreadDto, ThreadPendingRequestDto, WorkspaceDto } from '@pockymoe/shared';
import type {
  WorkbenchNotification,
  WorkbenchThread,
  WorkbenchListStatus,
  WorkbenchFileTab,
  WorkbenchTabFolders,
} from '@pockymoe/thread-ui';
import { ApiError, isInvisibleThreadError, relayModeActive, request, respondToThreadRequest } from '../lib/api';
import { threadHref, threadsHref } from '../lib/relayRoutes';
import { devicePageHref } from '../lib/devicesRoute';
import { addTab, allTabs, FOLDER_KEY_PREFIX, isFolder, itemKey, newFolderId, OPEN_TABS_KEY, type OpenFileTab, type OpenTab } from '../lib/openTabs';
import { isNewVisit, useWorkbenchTabs } from '../lib/tabSync';
import { isOwnDevice, isThreadGone, noteOwnDevices } from '../lib/tabAccess';
import { useMySandboxes } from '../lib/sandboxSetup';
import { currentSessionActor } from '../lib/sessionActor';
import { indexListedDevices, type DeviceThreadListState } from './useDeviceThreadList';
import { useOpeningThread } from '../lib/openingThread';
import { isTourDevice, tourStateKey } from '../lib/tourSandbox/tourDevice';
import { displayThreadTitle, pendingRequestOf, tabAfterClosing, threadThemeAgentKey } from '@pockymoe/thread-ui';

/** The avatar key a theme shows for a thread's harness. */
function threadAgentField(thread: { provider?: string | null; agentId?: string | null }): { agent?: string } {
  const agent = threadThemeAgentKey(thread);
  return agent ? { agent } : {};
}

interface ThreadReference {
  deviceId: string | null;
  threadId: string;
  title: string;
  workspaceLabel: string;
  workspaceId?: string;
  deviceName?: string;
  favorite: boolean;
  /** The account's own shortcut order; absent until shortcuts are reordered. */
  favoriteOrder?: number | null;
  visitedAt: string;
  readCompletedAt?: string | null;
}
type ThreadActivity = { closedAt?: string | null; status: string; lastTurnCompletedAt?: string | null; parentThreadId?: string | null; rootThreadId?: string | null;
  /** From a thread list. */ pendingRequest?: ThreadPendingRequestDto | null;
  /** From the shell's live index. */ requests?: readonly unknown[] };
/** The open thread's activity: its page knows the requests themselves. */
export const detailActivity = (detail: Pick<ThreadDetailDto, 'thread' | 'pendingRequests'>) => ({ ...detail.thread, requests: detail.pendingRequests });
/**
 * `readCompletedAt` is the last turn the reader saw in a thread they opened
 * (null: opened, nothing read yet). For a thread never opened in this browser,
 * pass `undefined` and the turn it had finished when this browser first listed
 * it (`''`: none): only turns finished after that are unread, as on the map.
 */
export function workbenchThreadStatus(activity: ThreadActivity | undefined, readCompletedAt?: string | null, firstSeenCompletedAt?: string) {
  if (!activity) return 'unknown';
  // `recovering`: the device lost the turn and is still finding out how it ended.
  if (['running', 'inProgress', 'recovering'].includes(activity.status)) return activity.pendingRequest?.count || activity.requests?.length ? 'waiting' : activity.status === 'recovering' ? 'unknown' : 'running';
  if (['failed', 'error', 'system_error'].includes(activity.status)) return 'failed';
  if (['unknown', 'not_loaded'].includes(activity.status)) return 'unknown';
  if (activity.status === 'interrupted') return 'interrupted';
  const seen = readCompletedAt !== undefined ? readCompletedAt : firstSeenCompletedAt;
  if (activity.lastTurnCompletedAt && (!seen || Date.parse(activity.lastTurnCompletedAt) > Date.parse(seen))) return 'unread';
  return 'idle';
}
/** What a waiting thread waits for: from a list, the open page, or the shell's index. */
function waitingFor(activity: ThreadActivity | undefined): ThreadPendingRequestDto | null {
  if (activity?.pendingRequest?.count) return activity.pendingRequest;
  const first = activity?.requests?.[0];
  if (!first || typeof first !== 'object') return null;
  if ('questions' in first) return pendingRequestOf(activity!.requests as ThreadActionRequestDto[]);
  const { kind, summary, createdAt } = first as { kind?: string; summary?: string; createdAt?: string };
  return { count: activity!.requests!.length, kind: kind === 'input' ? 'requestUserInput' : 'permissionRequest', createdAt: createdAt ?? '', subject: summary ?? null, truncated: true };
}
/** Requests answered from the bell, until every list has been read again. */
const answeredHere = new Set<string>();
/** A row's status, with what it waits for. */
function rowActivity(...of: Parameters<typeof workbenchThreadStatus>): Pick<WorkbenchThread, 'status' | 'waitingFor'> {
  const status = workbenchThreadStatus(...of);
  const pending = status === 'waiting' ? waitingFor(of[0]) : null;
  return pending?.id && pending.count === 1 && answeredHere.has(pending.id) ? { status: 'running', waitingFor: null } : { status, waitingFor: pending };
}
interface NavigationSnapshot {
  threads: ThreadReference[];
  notifications: WorkbenchNotification[];
}
const LOCAL_KEY = 'remote-codex.local-workbench.v1';
const WORKSPACE_ORDER_KEY = 'pockymoe.workspace-order.v1';
/** A file's tab is its conversation's page with the file named: a reload, Back and a bookmark all find it. */
export function fileTabHref(file: OpenFileTab) {
  return `${file.thread}?${new URLSearchParams({ file: file.path })}`;
}
const folderId = (key: string) => key.slice(FOLDER_KEY_PREFIX.length);
/** Threads deleted in this page: their tabs never come back, even while a stale list still names them. */
const removedThreadKeys = new Set<string>();
/** A definitive answer from the thread's device that it no longer exists (or, scoped, is out of reach). */
function threadGone(error: unknown, hostScope: boolean) {
  if (hostScope) return isInvisibleThreadError(error);
  return isThreadGone(error);
}
/** A tab whose thread is missing from its device's live list is checked again at most this often. */
const OPEN_TAB_CHECK_MS = 5 * 60_000;
const OPEN_TAB_CHECK_DELAY_MS = 1000;
function loadWorkspaceOrders(key: string): Record<string, string[]> {
  try {
    const value: unknown = JSON.parse(localStorage.getItem(key) ?? '{}');
    if (!value || typeof value !== 'object') return {};
    return Object.fromEntries(Object.entries(value).filter((entry): entry is [string, string[]] => Array.isArray(entry[1]) && entry[1].every(item => typeof item === 'string')));
  } catch { return {}; }
}
const FIRST_SEEN_KEY = 'pockymoe.thread-first-seen.v1';
const FIRST_SEEN_LIMIT = 2000;
/** Threads never opened here: `device:thread` -> its last finished turn when first listed. */
function loadFirstSeen(key: string): Record<string, string> {
  try {
    const value: unknown = JSON.parse(localStorage.getItem(key) ?? '{}');
    if (!value || typeof value !== 'object') return {};
    return Object.fromEntries(Object.entries(value).filter((entry): entry is [string, string] => typeof entry[1] === 'string'));
  } catch { return {}; }
}
const referenceKey = (r: { deviceId: string | null; threadId: string }) =>
  `${r.deviceId ?? 'local'}:${r.threadId}`;
function loadLocal(storageKey: string): NavigationSnapshot {
  try {
    const value = JSON.parse(
      localStorage.getItem(storageKey) ?? '{}',
    ) as NavigationSnapshot;
    return {
      threads: Array.isArray(value.threads) ? value.threads : [],
      notifications: Array.isArray(value.notifications)
        ? value.notifications
        : [],
    };
  } catch {
    return { threads: [], notifications: [] };
  }
}

/** Navigation state per browser scope, kept across thread switches (page remounts). */
const lastNavigation = new Map<string, { snapshot: NavigationSnapshot; statuses: Record<string, ThreadActivity>; families: Record<string, ThreadDto[]> }>();

/** Relay navigation re-reads other devices this often while visible. */
export const RELAY_NAVIGATION_REFRESH_MS = 30_000;

/**
 * Devices the account-wide poll could not reach (offline, refusing this browser, timing
 * out) are left alone for a while instead of every 30 seconds; their last known
 * statuses stay. The wait grows from 30 seconds to 10 minutes.
 */
type Unreachable = Map<string, { until: number; count: number }>;
function reachable(unreachable: Unreachable, deviceId: string) { return (unreachable.get(deviceId)?.until ?? 0) <= Date.now(); }
function noteReach(unreachable: Unreachable, deviceId: string, error?: unknown) {
  if (error === undefined) { unreachable.delete(deviceId); return; }
  // A refusal for this thread only (403/404) says the device answered.
  if (error instanceof ApiError && ![502, 503, 504].includes(error.statusCode)) return;
  if (error instanceof DOMException && error.name === 'AbortError') return;
  const count = (unreachable.get(deviceId)?.count ?? 0) + 1;
  unreachable.set(deviceId, { count, until: Date.now() + Math.min(10 * 60_000, 30_000 * 2 ** (count - 1)) });
}

export function useWorkbenchNavigation(
  detail: ThreadDetailDto | null,
  threads: ThreadDto[],
  deviceId: string | null,
  routeThreadId?: string,
  options: {
    /**
     * `threads` is the caller's live list of every thread on `deviceId`
     * (including agent threads), so navigation does not fetch it again.
     */
    sharesDeviceThreads?: boolean;
    /** A kept-mounted surface may suspend its reads while another page is shown. */
    enabled?: boolean;
    /** A workspace shell with no selected thread, including while it loads. */
    workspace?: WorkspaceDto | null;
    /** That shell's workspace by id, known before its record. */
    workspaceId?: string | null;
    /** How far reading `threads` has come and whose device it is: the sidebar
     *  says so, and only an owner's whole list tells which conversations are gone. */
    threadList?: DeviceThreadListState & { access: 'owner' | 'shared' | 'pending'; retry: () => void };
  } = {},
) {
  const hostScope = useHostScope();
  const sharedIndex = useContext(DesktopStoreContext);
  const enabled = options.enabled !== false;
  // The tour's sample device keeps its recents and tabs apart, in this browser only.
  const tour = isTourDevice(deviceId);
  const scopedKey = (key: string) => tour ? tourStateKey(key) : key;
  const storageKey = scopedKey(useBrowserStateKey(LOCAL_KEY));
  // The order the reader dragged each workspace's conversations into, kept in
  // this browser: `device:workspace` -> root thread keys, first to last.
  const orderKey = scopedKey(useBrowserStateKey(WORKSPACE_ORDER_KEY));
  const relay = !hostScope && !tour && relayModeActive();
  // The account's with a relay, the same in all its browsers; else this browser's.
  const tabs = useWorkbenchTabs(relay, scopedKey(useBrowserStateKey(OPEN_TABS_KEY)));
  const tabItems = tabs.shown;
  const tabsRef = useRef(tabs);
  tabsRef.current = tabs;
  const openTabs = useMemo(() => allTabs(tabItems), [tabItems]);
  useEffect(() => { if (enabled) tabsRef.current.reload(); }, [tabs.scope, enabled]);
  // The account index keeps live sockets for the devices of open tabs, whose
  // states the tabs show; other devices follow its slower list refresh.
  useFocusedDevices(sharedIndex, enabled && !tour ? openTabs.map(tab => tab.key.slice(0, tab.key.indexOf(':'))) : []);
  const firstSeenKey = scopedKey(useBrowserStateKey(FIRST_SEEN_KEY));
  const [firstSeen, setFirstSeen] = useState<Record<string, string>>(() => loadFirstSeen(firstSeenKey));
  useEffect(() => { setFirstSeen(loadFirstSeen(firstSeenKey)); }, [firstSeenKey]);
  // Filled while rendering, saved after: a thread first listed now counts as read.
  const unseen = useRef<Record<string, string>>({});
  const firstSeenOf = (key: string, activity: ThreadActivity | undefined) => {
    const known = firstSeen[key];
    if (known !== undefined) return known;
    const at = activity?.lastTurnCompletedAt ?? '';
    unseen.current[key] = at;
    return at;
  };
  useEffect(() => {
    const fresh = unseen.current;
    unseen.current = {};
    if (!Object.keys(fresh).length) return;
    const next = { ...loadFirstSeen(firstSeenKey), ...fresh };
    const entries = Object.entries(next);
    const kept = entries.length > FIRST_SEEN_LIMIT ? Object.fromEntries(entries.slice(-FIRST_SEEN_LIMIT)) : next;
    try { localStorage.setItem(firstSeenKey, JSON.stringify(kept)); } catch { /* Keep the in-page baseline. */ }
    setFirstSeen(kept);
  });
  const [workspaceOrders, setWorkspaceOrders] = useState<Record<string, string[]>>(() => loadWorkspaceOrders(orderKey));
  useEffect(() => { setWorkspaceOrders(loadWorkspaceOrders(orderKey)); }, [orderKey]);
  const sharesDeviceThreads = options.sharesDeviceThreads === true;
  const threadsRef = useRef(threads);
  // Per page: devices the poll could not reach and when to try them again.
  const unreachableRef = useRef<Unreachable>(new Map());
  // Local recents missing from this device's list: when each was last asked about.
  const referenceChecks = useRef(new Map<string, number>());
  threadsRef.current = threads;
  useI18n();
  const mySandboxes = useMySandboxes(relay && enabled);
  // Thread switches remount the page: start from the last navigation state seen
  // in this browser scope (favorites, read marks, statuses) until it refreshes.
  const [openedAs] = useState(currentSessionActor);
  const cacheKey = `${relay ? `relay:${openedAs ?? ''}` : 'local'}:${storageKey}`;
  const cached = lastNavigation.get(cacheKey);
  const initialShared = sharedIndex?.getSnapshot() ?? null;
  const [snapshot, setSnapshot] = useState<NavigationSnapshot>(() => cached?.snapshot ?? {
    threads: [],
    notifications: [],
  });
  const [statuses, setStatuses] = useState<Record<string, ThreadActivity>>(() => ({
    ...(cached?.statuses ?? {}),
    ...(initialShared ? Object.fromEntries(initialShared.threads.map(thread => [thread.key, thread])) : {}),
  }));
  const [families, setFamilies] = useState<Record<string, ThreadDto[]>>(() => {
    const base = { ...(cached?.families ?? {}) };
    if (initialShared) {
      const groups: Record<string, ThreadDto[]> = {};
      for (const thread of initialShared.threads) (groups[`${thread.deviceId}:${thread.rootThreadId ?? thread.id}`] ??= []).push(thread);
      Object.assign(base, groups);
    }
    return base;
  });
  useEffect(() => { lastNavigation.set(cacheKey, { snapshot, statuses, families }); }, [cacheKey, snapshot, statuses, families]);
  // Every thread listed by the devices navigation read, for the running sheet:
  // running threads count wherever they are, opened before or not.
  const [deviceLists, setDeviceLists] = useState<Record<string, ThreadDto[]>>(() => {
    if (!initialShared) return {};
    return Object.fromEntries(initialShared.devices.map(device => [device.id, initialShared.threads.filter(thread => thread.deviceId === device.id)]));
  });
  // Owned devices come from the shell's single live index. Shared grants keep
  // their scoped fallback reads; they are deliberately absent from that index.
  useEffect(() => {
    if (!sharedIndex) return;
    let lastThreads: unknown, lastDevices: unknown;
    let owned = new Set<string>();
    const actor = currentSessionActor();
    const sync = () => {
      const index = sharedIndex.getSnapshot();
      if (lastThreads === index.threads && lastDevices === index.devices) return;
      lastThreads = index.threads; lastDevices = index.devices;
      const replaced = new Set([...owned, ...index.devices.map(device => device.id)]);
      owned = new Set(index.devices.map(device => device.id));
      noteOwnDevices([...owned], actor);
      const keepShared = <T,>(previous: Record<string, T>) => Object.fromEntries(Object.entries(previous).filter(([key]) => !replaced.has(key.split(':')[0]!)));
      const lists = Object.fromEntries(index.devices.map(device => [device.id, index.threads.filter(thread => thread.deviceId === device.id)]));
      setDeviceLists(previous => ({ ...keepShared(previous), ...lists }));
      setStatuses(previous => ({ ...keepShared(previous), ...Object.fromEntries(index.threads.map(thread => [thread.key, thread])) }));
      const groups: Record<string, ThreadDto[]> = {};
      for (const thread of index.threads) (groups[`${thread.deviceId}:${thread.rootThreadId ?? thread.id}`] ??= []).push(thread);
      setFamilies(previous => ({ ...keepShared(previous), ...groups }));
    };
    sync(); return sharedIndex.subscribe(sync);
  }, [sharedIndex]);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [navigationReady, setNavigationReady] = useState(false);
  const [readAt, setReadAt] = useState(Date.now());
  const [notificationDetails, setNotificationDetails] = useState<Record<string, { title: string; summary: string; status: 'waiting' | 'unread' | 'failed' | 'interrupted' }>>({});
  const [notificationsOpened, setNotificationsOpened] = useState(0);
  const [, setAnswers] = useState(0);
  // Renames and deletions made from the sidebar, shown before the device's
  // thread list catches up: a rename holds while the list keeps the old title.
  const [localEdits, setLocalEdits] = useState<{ renamed: Record<string, { from: string; to: string }>; removed: string[] }>({ renamed: {}, removed: [] });
  // Workspace labels read from the device, once per workspace the tabs need and
  // nothing else names (a conversation here working in another workspace).
  const [readLabels, setReadLabels] = useState<{ device: string; labels: Record<string, string>; tried: string[] }>({ device: '', labels: {}, tried: [] });
  const mounted = useRef(true);
  useEffect(() => { mounted.current = true; return () => { mounted.current = false; }; }, []);
  const revision = useRef(0);
  const currentKey = `${deviceId ?? 'local'}:${routeThreadId ?? detail?.thread.id ?? ''}`;
  const current = useRef({ detail, deviceId });
  current.current = { detail, deviceId };
  const navigationContext = useRef({ detail, threads, deviceId });
  if (detail) navigationContext.current = { detail, threads, deviceId };
  // A caller that says how its list stands never shows the last thread's workspace under the new one.
  const { threadList } = options;
  const tabContext = detail || options.workspace !== undefined || threadList ? { detail, threads, deviceId } : navigationContext.current;
  const threadId = detail?.thread.id;

  useEffect(() => {
    if (!enabled) return;
    let alive = true;
    let inFlight = false;
    const controller = new AbortController();
    const unreachable = unreachableRef.current;
    async function refresh() {
      if (inFlight || document.visibilityState === 'hidden') return;
      inFlight = true;
      const startedAtRevision = revision.current;
      try {
        const next = relay
          ? await request<NavigationSnapshot>('relay/account/workbench', {
              signal: controller.signal,
            })
          : loadLocal(storageKey);
        if (!relay && !hostScope) {
          try {
            const events = await request<WorkbenchNotification[]>('api/account/notifications/events', { signal: controller.signal, cache: 'no-store' });
            next.notifications = Array.isArray(events) ? events : [];
          } catch { next.notifications = []; }
        }
        if (!relay && hostScope) {
          const missing = new Set<string>();
          await Promise.all(next.threads.map(async r => {
            if (r.deviceId !== null) { missing.add(referenceKey(r)); return; }
            if (threadsRef.current.some(t => t.id === r.threadId)) return;
            try { await request(`api/threads/${encodeURIComponent(r.threadId)}?view=summary&limit=1&compact=1${narrationQuery()}`, { signal: controller.signal }); }
            catch (error) { if (isInvisibleThreadError(error)) missing.add(referenceKey(r)); }
          }));
          if (alive && startedAtRevision === revision.current && missing.size) {
            next.threads = next.threads.filter(r => !missing.has(referenceKey(r)));
            localStorage.setItem(storageKey, JSON.stringify(next));
          }
        }
        // Local recents of threads deleted elsewhere (the CLI, an agent, another
        // browser): once this device's list leaves one out, it is asked about at
        // most every few minutes, and a definitive "not found" drops it.
        if (!relay && !hostScope && sharesDeviceThreads && threadsRef.current.length) {
          const missing = new Set<string>();
          const checks = referenceChecks.current;
          const unlisted = next.threads.filter(r => r.deviceId === null && !threadsRef.current.some(t => t.id === r.threadId)
            && Date.now() - (checks.get(r.threadId) ?? -Infinity) >= OPEN_TAB_CHECK_MS);
          for (const r of unlisted.slice(0, 6)) {
            checks.set(r.threadId, Date.now());
            try { await request(`api/threads/${encodeURIComponent(r.threadId)}?view=summary&limit=1&compact=1`, { signal: AbortSignal.any([controller.signal, AbortSignal.timeout(5000)]), cache: 'no-store' }); }
            catch (error) { if (threadGone(error, false)) missing.add(referenceKey(r)); }
          }
          if (alive && startedAtRevision === revision.current && missing.size) {
            next.threads = next.threads.filter(r => !missing.has(referenceKey(r)));
            try { localStorage.setItem(storageKey, JSON.stringify(next)); } catch { /* The list still holds for this visit. */ }
          }
        }
        // Another window may have signed in as somebody else: their threads are not this page's.
        if (!alive || (relay && currentSessionActor() !== openedAs)) return;
        if (startedAtRevision === revision.current) { setSnapshot(next); setNavigationReady(true); }
        setError(null);
        if (relay) {
          // Explicit device + thread paths: never switch the browser's selected device to poll.
          const deviceSnapshots = new Map<string, ThreadDto[]>();
          // The page keeps the current device's list current from its events.
          const sharedDevice = sharesDeviceThreads ? deviceId : null;
          if (sharedDevice && threadsRef.current.length) deviceSnapshots.set(sharedDevice, threadsRef.current);
          const index = sharedIndex?.getSnapshot();
          const indexedDevices = new Set(index?.devices.map(device => device.id));
          for (const id of indexListedDevices(index)) deviceSnapshots.set(id, index!.threads.filter(thread => thread.deviceId === id));
          const pendingDevices = [...new Set(next.threads.map(r => r.deviceId).filter((id): id is string => !!id && id !== sharedDevice && !indexedDevices.has(id) && reachable(unreachable, id)))];
          await Promise.all(Array.from({ length: Math.min(6, pendingDevices.length) }, async () => {
            while (alive && pendingDevices.length) {
              const id = pendingDevices.shift()!;
              try {
                const list = await request<ThreadDto[]>(
                  `relay/devices/${encodeURIComponent(id)}/api/threads?includeAgentThreads=true`,
                  { signal: AbortSignal.any([controller.signal, AbortSignal.timeout(5000)]), cache: 'no-store' },
                );
                if (Array.isArray(list)) deviceSnapshots.set(id, list);
                noteReach(unreachable, id);
              } catch (error) {
                // Thread-scoped access falls back to summary/group endpoints below.
                noteReach(unreachable, id, error);
              }
            }
          }));
          // Until the shared list has loaded, its threads wait for the next pass
          // instead of one summary request each.
          const waiting = next.threads.filter(r => (!sharedDevice || r.deviceId !== sharedDevice || deviceSnapshots.has(sharedDevice)) && (!indexedDevices.has(r.deviceId!) || deviceSnapshots.has(r.deviceId!)));
          const pending = waiting.filter(r => r.deviceId === sharedDevice || reachable(unreachable, r.deviceId!));
          const missing: ThreadReference[] = [];
          const updates: Record<string, ThreadActivity> = {};
          // Skipped while their device is unreachable: shown as unknown, not as stale.
          for (const r of waiting) if (!pending.includes(r)) updates[referenceKey(r)] = { status: 'unknown' };
          const groups = new Map<string, ThreadReference>();
          await Promise.all(
            Array.from({ length: Math.min(6, pending.length) }, async () => {
              while (alive && pending.length) {
                const r = pending.shift()!;
                try {
                  const listed = deviceSnapshots.get(r.deviceId!)?.find(thread => thread.id === r.threadId);
                  const value = listed ? { thread: listed } : await request<ThreadDetailDto>(
                    `relay/devices/${encodeURIComponent(r.deviceId!)}/api/threads/${encodeURIComponent(r.threadId)}?view=summary&limit=1&compact=1${narrationQuery()}`,
                    {
                      signal: AbortSignal.any([
                        controller.signal,
                        AbortSignal.timeout(5000),
                      ]),
                    },
                  );
                  updates[referenceKey(r)] = value.thread;
                  const root = { ...r, threadId: value.thread.rootThreadId ?? r.threadId };
                  groups.set(referenceKey(root), root);
                } catch (error) {
                  if (isThreadGone(error)) missing.push(r);
                  else if (r.deviceId !== sharedDevice) noteReach(unreachable, r.deviceId!, error);
                  updates[referenceKey(r)] = { status: 'unknown' };
                }
              }
            }),
          );
          // Visits are shortcuts, not complete thread groups. Query each visible
          // family once, including on devices/workspaces that are not selected.
          // The group endpoint also respects thread-scoped sharing permissions.
          const familyUpdates: Record<string, ThreadDto[]> = {};
          const pendingGroups = [...groups.values()].filter(root => reachable(unreachable, root.deviceId!)).filter(root => {
            const list = deviceSnapshots.get(root.deviceId!);
            // Right after a reload the page's own list may hold only the opened
            // agent thread: without its root it cannot stand for the family.
            if (!list || (root.deviceId === sharedDevice && !list.some(thread => thread.id === root.threadId))) return true;
            familyUpdates[referenceKey(root)] = list.filter(thread => thread.id === root.threadId || thread.rootThreadId === root.threadId);
            return false;
          });
          await Promise.all(Array.from({ length: Math.min(6, pendingGroups.length) }, async () => {
            while (alive && pendingGroups.length) {
              const root = pendingGroups.shift()!;
              try {
                const family = await request<ThreadDto[]>(
                  `relay/devices/${encodeURIComponent(root.deviceId!)}/api/threads/${encodeURIComponent(root.threadId)}/group`,
                  { signal: AbortSignal.any([controller.signal, AbortSignal.timeout(5000)]), cache: 'no-store' },
                );
                if (Array.isArray(family)) familyUpdates[referenceKey(root)] = family;
              } catch { /* Preserve the last family while its device is unavailable. */ }
            }
          }));
          if (alive) {
            setStatuses(previous => Object.fromEntries(Object.entries(updates).map(([key, activity]) => [key,
              activity.status === 'unknown' ? { ...previous[key], ...activity } : activity,
            ])));
            setFamilies(previous => ({ ...previous, ...familyUpdates }));
            setDeviceLists(previous => ({ ...previous, ...Object.fromEntries(deviceSnapshots) }));
            // Only a definitive response from the addressed device can remove
            // stale navigation. Offline, timeouts and access errors preserve it.
            // Its tab goes for good too, in every browser of the account.
            if (missing.length) tabsRef.current.change({ type: 'delete', keys: missing.map(referenceKey) });
            for (const r of missing) {
              if (!alive) break;
              await request('relay/account/workbench', { method: 'DELETE', body: JSON.stringify({ deviceId: r.deviceId, threadId: r.threadId }), signal: controller.signal });
              if (alive) {
                ++revision.current;
                setSnapshot(previous => ({ ...previous, threads: previous.threads.filter(t => referenceKey(t) !== referenceKey(r)) }));
              }
            }
          }
        }
      } catch (e) {
        if (alive)
          setError(
            e instanceof Error ? e.message : translate("workbench.navigationCouldNotRefresh"),
          );
      } finally {
        inFlight = false;
      }
    }
    void refresh();
    // Local shortcuts stay in this browser; notifications belong to the owner.
    const interval = window.setInterval(() => void refresh(), relay ? RELAY_NAVIGATION_REFRESH_MS : 5000);
    const onVisible = () => {
      if (document.visibilityState === 'visible') void refresh();
    };
    document.addEventListener('visibilitychange', onVisible);
    window.addEventListener('storage', onVisible);
    window.addEventListener(NOTIFICATION_CHANGE, onVisible);
    return () => {
      alive = false;
      controller.abort();
      clearInterval(interval);
      document.removeEventListener('visibilitychange', onVisible);
      window.removeEventListener('storage', onVisible);
      window.removeEventListener(NOTIFICATION_CHANGE, onVisible);
    };
  }, [relay, deviceId, sharesDeviceThreads, storageKey, hostScope, enabled, sharedIndex]);

  const save = useCallback(
    async (favorite?: boolean, markRead = false, target?: ThreadReference) => {
      const value = current.current.deviceId === deviceId ? current.current.detail : null;
      if (!value && !target) return;
      const writeRevision = ++revision.current;
      const reference = {
        deviceId: target ? target.deviceId : deviceId,
        threadId: target?.threadId ?? value!.thread.id,
        title: target?.title ?? value!.thread.title,
        ...((target ? target.workspaceId : value?.thread.workspaceId) ? { workspaceId: (target ? target.workspaceId : value?.thread.workspaceId)! } : {}),
        workspaceLabel: target?.workspaceLabel ?? value!.workspace.label,
        ...(favorite !== undefined ? { favorite } : {}),
        ...(markRead && value?.thread.lastTurnCompletedAt ? { readCompletedAt: value.thread.lastTurnCompletedAt } : {}),
      };
      if (relay) {
        const next = await request<NavigationSnapshot>(
          'relay/account/workbench',
          { method: 'POST', body: JSON.stringify(reference) },
        );
        if (writeRevision === revision.current) { setSnapshot(next); setNavigationReady(true); }
      } else {
        const next = loadLocal(storageKey);
        const previous = next.threads.find(
          (t) => referenceKey(t) === referenceKey(reference),
        );
        const starred = favorite ?? previous?.favorite ?? false;
        // As on the relay: a new shortcut goes after the ordered ones.
        const orders = next.threads.filter(t => t.favorite && typeof t.favoriteOrder === 'number').map(t => t.favoriteOrder!);
        const favoriteOrder = !starred ? null
          : previous?.favorite ? previous.favoriteOrder ?? null
          : orders.length ? Math.max(...orders) + 1 : null;
        const record: ThreadReference = {
          ...reference,
          favorite: starred,
          favoriteOrder,
          visitedAt: new Date().toISOString(),
          readCompletedAt: reference.readCompletedAt ?? previous?.readCompletedAt ?? null,
        };
        next.threads = [
          record,
          ...next.threads.filter(
            (t) => referenceKey(t) !== referenceKey(record),
          ),
        ].slice(0, 100);
        localStorage.setItem(storageKey, JSON.stringify(next));
        setSnapshot(next);
        setNavigationReady(true);
      }
    },
    [deviceId, relay, storageKey],
  );
  useEffect(() => {
    if (!threadId || (routeThreadId && routeThreadId !== threadId)) return;
    const visit = () => {
      if (document.visibilityState === 'hidden' || !document.hasFocus()) return;
      void save(undefined, true).catch((e) =>
      setError(
        e instanceof ApiError ? e.message : translate("workbench.couldNotSaveRecentThread"),
      ),
    );
    };
    visit();
    window.addEventListener('focus', visit);
    document.addEventListener('visibilitychange', visit);
    return () => {
      window.removeEventListener('focus', visit);
      document.removeEventListener('visibilitychange', visit);
    };
  }, [threadId, routeThreadId, detail?.thread.title, detail?.thread.lastTurnCompletedAt, save]);

  const favorite =
    snapshot.threads.find((t) => referenceKey(t) === currentKey)?.favorite ??
    false;
  const toggleFavorite = async (key = currentKey) => {
    if (busy) return;
    setBusy(true);
    setError(null);
    try {
      const target = snapshot.threads.find(t => referenceKey(t) === key);
      await save(!(target?.favorite ?? favorite), false, target);
    } catch (e) {
      setError(e instanceof Error ? e.message : translate("workbench.couldNotSaveShortcut"));
    } finally {
      setBusy(false);
    }
  };
  /** Shortcuts in a new order (thread keys, first to last), for this account. */
  const reorderShortcuts = async (keys: string[]) => {
    setError(null);
    const position = new Map(keys.map((key, index) => [key, index]));
    const reorder = (value: NavigationSnapshot): NavigationSnapshot => ({
      ...value,
      threads: value.threads.map(t => position.has(referenceKey(t)) && t.favorite ? { ...t, favoriteOrder: position.get(referenceKey(t))! } : t),
    });
    const previous = snapshot;
    setSnapshot(reorder(snapshot));
    try {
      if (relay) {
        const order = keys.flatMap(key => {
          const reference = snapshot.threads.find(t => referenceKey(t) === key);
          return reference?.deviceId ? [{ deviceId: reference.deviceId, threadId: reference.threadId }] : [];
        });
        const next = await request<NavigationSnapshot>('relay/account/workbench/shortcuts', { method: 'PUT', body: JSON.stringify({ order }) });
        setSnapshot(next);
      } else {
        const next = reorder(loadLocal(storageKey));
        localStorage.setItem(storageKey, JSON.stringify(next));
        setSnapshot(next);
      }
    } catch (e) {
      setSnapshot(previous);
      setError(e instanceof Error ? e.message : translate("workbench.couldNotSaveShortcut"));
    }
  };
  const refs = hostScope ? snapshot.threads.filter(r => r.deviceId === null &&
    (r.threadId === detail?.thread.id || threads.some(thread => thread.id === r.threadId))) : [...snapshot.threads];
  if (detail && !refs.some((r) => referenceKey(r) === currentKey))
    refs.unshift({
      deviceId,
      threadId: detail.thread.id,
      title: displayThreadTitle(detail.thread.title),
      workspaceLabel: detail.workspace.label,
      favorite: false,
      visitedAt: new Date().toISOString(),
    });
  const items: WorkbenchThread[] = refs.map((r) => {
    const local =
      r.deviceId === deviceId
        ? (r.threadId === detail?.thread.id ? detailActivity(detail) : threads.find((t) => t.id === r.threadId))
        : undefined;
    const activity = local ?? statuses[referenceKey(r)];
    return {
      key: referenceKey(r),
      title: displayThreadTitle(local?.title ?? r.title),
      subtitle: [r.deviceName, r.workspaceLabel].filter(Boolean).join(' · '),
      href: threadHref(r.threadId, r.deviceId),
      favorite: r.favorite,
      ...(r.favorite && typeof r.favoriteOrder === 'number' ? { shortcutOrder: r.favoriteOrder } : {}),
      ...(activity?.parentThreadId ? {parentKey: `${r.deviceId ?? 'local'}:${activity.parentThreadId}`} : {}),
      ...(activity?.rootThreadId ? {rootKey: `${r.deviceId ?? 'local'}:${activity.rootThreadId}`} : {}),
      closedAt: activity?.closedAt ?? null,
      ...rowActivity(activity, r.readCompletedAt ?? null),
      ...(local ? threadAgentField(local) : {}),
    };
  });
  const localNotifications: WorkbenchNotification[] = relay
    ? []
    : !hostScope ? snapshot.notifications : threads
        .filter((t) => t.lastTurnCompletedAt)
        .map((t) => ({
          id: `${t.id}:${t.lastTurnCompletedAt}`,
          title: `${t.title} ${t.status === 'failed' ? 'failed' : 'completed'}`,
          href: threadHref(t.id),
          occurredAt: t.lastTurnCompletedAt!,
        }))
        .sort((a, b) => b.occurredAt.localeCompare(a.occurredAt));
  // An org sandbox waiting for me to finish its setup is in the bell too (design §4.3).
  const sandboxNotices: WorkbenchNotification[] = relay ? mySandboxes.sandboxes.filter((s) => s.setup).map((s) => ({
    id: `sandbox-setup:${s.view.id}`, kind: 'sandboxSetup' as const, href: devicePageHref(s.view.deviceId, 'sandbox'), occurredAt: s.view.createdAt,
    title: translate('sandboxes.setupBanner', { org: s.orgName, name: s.view.name }),
  })) : [];
  const rawNotifications = [...(relay ? snapshot.notifications : localNotifications), ...sandboxNotices]
    .sort((a, b) => Date.parse(b.occurredAt) - Date.parse(a.occurredAt))
    .slice(0, 10);
  const notificationKey = JSON.stringify(rawNotifications.map(n => [n.id, n.href, n.occurredAt]));
  useEffect(() => {
    if (!notificationsOpened) return;
    let alive = true;
    const controller = new AbortController();
    const pending = rawNotifications.filter(n => !notificationDetails[n.id]);
    void Promise.all(Array.from({ length: Math.min(3, pending.length) }, async () => {
      while (alive && pending.length) {
        const notification = pending.shift()!;
        // Fetch private previews through the viewer's authenticated device transport.
        const match = notification.href.match(/^\/devices\/([^/]+)\/threads\/([^/?#]+)$/);
        const local = notification.href.match(/^\/threads\/([^/?#]+)$/);
        const base = match ? `relay/devices/${match[1]}/api/threads/${match[2]}` : local && !relay ? `api/threads/${local[1]}` : null;
        if (!base) continue;
        try {
          const value = await request<ThreadDetailDto>(`${base}?view=summary&limit=10&compact=1${narrationQuery()}`, { signal: AbortSignal.any([controller.signal, AbortSignal.timeout(5000)]) });
          const eventTime = Date.parse(notification.occurredAt);
          const turn = value.turns.filter(t => t.completedAt && Math.abs(Date.parse(t.completedAt) - eventTime) < 60_000)
            .sort((a, b) => Math.abs(Date.parse(a.completedAt!) - eventTime) - Math.abs(Date.parse(b.completedAt!) - eventTime))[0];
          // No turn ended then and something is still asked: it is that notice.
          const asks = turn ? undefined : value.pendingRequests?.[0];
          const text = [...(turn?.items ?? [])].reverse().find(item => item.kind === 'agentMessage' && item.text.trim())?.text.trim().replace(/\s+/g, ' ') ?? '';
          const summary = asks ? asks.title : text ? Array.from(text).slice(0, 180).join('') + (Array.from(text).length > 180 ? '…' : '') : translate("workbench.openTheThreadToViewItsResponse");
          // The mark says how the turn ended, as in the sidebar.
          const status = asks ? 'waiting' as const : turn?.status === 'failed' ? 'failed' as const : turn?.status === 'interrupted' ? 'interrupted' as const : 'unread' as const;
          if (alive) setNotificationDetails(previous => ({ ...previous, [notification.id]: { title: `${value.thread.title} · ${status === 'waiting' ? translate("workbench.waitingForYou") : status === 'failed' ? translate("workbench.failed") : status === 'interrupted' ? translate("workbench.interrupted") : translate("workbench.completed")}`, summary, status } }));
        } catch { /* Leave metadata visible; retry unavailable previews when the bell opens again. */ }
      }
    }));
    return () => { alive = false; controller.abort(); };
  }, [notificationKey, notificationsOpened, relay]);
  // A notification from an agent thread is shown inside its conversation.
  const notifications = rawNotifications.map(n => {
    // Someone joined a project a device is attached to: worded here, in the reader's language.
    if (n.kind === 'sandboxSetup') return n;
    if ((n as { kind?: string }).kind === 'projectMember') return { ...n, kind: 'projectMember' as const, title: projectMemberTitle(n as ProjectMemberNotification) };
    const match = n.href.match(/^\/devices\/([^/]+)\/threads\/([^/?#]+)$/) ?? n.href.match(/^\/threads\/([^/?#]+)$/);
    const [device, id] = match?.length === 3 ? [match[1]!, match[2]!] : [deviceId ?? 'local', match?.[1]];
    const pool = device === (deviceId ?? 'local') ? threads : deviceLists[device] ?? families[`${device}:${id}`] ?? [];
    const thread = pool.find(item => item.id === id) ?? Object.values(families).flat().find(item => item.id === id);
    const root = thread?.rootThreadId ? (pool.find(item => item.id === thread.rootThreadId) ?? Object.values(families).flat().find(item => item.id === thread.rootThreadId)) : undefined;
    return {
      ...n, ...notificationDetails[n.id],
      ...(thread ? { threadKey: `${device}:${thread.id}` } : {}),
      ...(root ? { rootKey: `${device}:${root.id}`, rootTitle: root.title, rootHref: threadHref(root.id, device === 'local' ? null : device) } : {}),
    };
  });
  // A conversation belongs in each workspace where one of its threads
  // works. Keep its visible family together, including closed delegates.
  // The open tab strip below is separate and still keyed by conversation.
  const indexedDevice = Boolean(deviceId && sharedIndex?.getSnapshot().devices.some(device => device.id === deviceId));
  const open = tabContext.detail?.thread
    ?? (routeThreadId ? threads.find(thread => thread.id === routeThreadId) : undefined);
  const tabDevice = tabContext.deviceId ?? 'local';
  const references = new Map(snapshot.threads.map(reference => [referenceKey(reference), reference]));
  // Before the thread or its list arrives, a saved visit already names its workspace.
  const workspaceId = open?.workspaceId ?? (routeThreadId && threadList ? references.get(`${tabDevice}:${routeThreadId}`)?.workspaceId : undefined)
    ?? options.workspace?.id ?? options.workspaceId ?? undefined;
  // Each listed thread says where it works: a label from the visits saved on this
  // device, then from the device itself, then the open thread's own.
  const workspaceLabels = new Map<string, string>();
  for (const r of snapshot.threads) {
    if ((r.deviceId ?? 'local') === tabDevice && r.workspaceId && r.workspaceLabel) workspaceLabels.set(r.workspaceId, r.workspaceLabel);
  }
  if (readLabels.device === tabDevice) for (const [id, label] of Object.entries(readLabels.labels)) workspaceLabels.set(id, label);
  if (tabContext.detail && workspaceId) workspaceLabels.set(workspaceId, tabContext.detail.workspace.label);
  if (options.workspace) workspaceLabels.set(options.workspace.id, options.workspace.label);
  const familyId = (thread: ThreadDto) => thread.rootThreadId ?? thread.id;
  const workspaceRoots = new Set(tabContext.threads
    .filter(thread => thread.workspaceId === workspaceId)
    .map(familyId));
  // Detail may arrive before an updated list, especially on a direct link.
  if (open) workspaceRoots.add(familyId(open));
  const tabListed = tabContext.threads.filter(thread => workspaceRoots.has(familyId(thread)));
  // Agent threads left without their conversation (it is not on the device any
  // more), and closed threads that stand alone since theirs went, are no
  // conversations of this workspace: the sidebar lists them apart. Only the
  // device's whole list, read by its owner, can tell; a thread's creator never does.
  const ownList = Boolean(threadList?.whole && !hostScope && (threadList.access === 'owner' || indexedDevice));
  const listedById = new Map(ownList ? tabContext.threads.map(thread => [thread.id, thread] as const) : []);
  // While last visit's list stands in, the open thread may be newer than it.
  const openIsNew = Boolean(open && threadList?.phase !== 'ready' && !deviceLists[tabDevice]?.some(thread => thread.id === open.id));
  const isLeftover = (thread: ThreadDto) => {
    if (!ownList || (openIsNew && thread.id === open!.id)) return false;
    const rootId = thread.rootThreadId ?? thread.parentThreadId ?? thread.id;
    const root = listedById.get(rootId);
    return !root || (!root.parentThreadId && !!root.closedAt);
  };
  const openParent = open?.parentThreadId ? tabContext.threads.find(thread => thread.id === open.parentThreadId) : undefined;
  const unlabelled = [...new Set([...tabListed, ...(openParent ? [openParent] : [])].map(thread => thread.workspaceId))]
    .filter(id => id && !workspaceLabels.has(id) && !(readLabels.device === tabDevice && readLabels.tried.includes(id)))
    .sort().join(',');
  useEffect(() => {
    if (!enabled || !unlabelled) return;
    const device = tabDevice;
    setReadLabels(previous => previous.device === device
      ? { ...previous, tried: [...previous.tried, ...unlabelled.split(',')] }
      : { device, labels: {}, tried: unlabelled.split(',') });
    // Shared and scoped readers may not list workspaces; their tabs keep blank places.
    void request<WorkspaceDto[]>(device === 'local' ? 'api/workspaces' : `relay/devices/${encodeURIComponent(device)}/api/workspaces`, { cache: 'no-store' })
      .then(list => {
        if (!mounted.current || !Array.isArray(list)) return;
        setReadLabels(previous => previous.device !== device ? previous
          : { ...previous, labels: { ...previous.labels, ...Object.fromEntries(list.map(workspace => [workspace.id, workspace.label])) } });
      })
      .catch(() => undefined);
  }, [unlabelled, tabDevice, enabled]);
  const orderScope = workspaceId ? `${tabDevice}:${workspaceId}` : '';
  const rank = new Map((workspaceOrders[orderScope] ?? []).map((key, index) => [key, index]));
  // Dragged conversations first in their order, the rest after them by age; an
  // agent thread goes with its root.
  const rankOf = (thread: ThreadDto) => rank.get(`${tabDevice}:${thread.rootThreadId ?? thread.id}`) ?? Number.MAX_SAFE_INTEGER;
  const workspaceThreads = tabListed
      .filter(thread => !localEdits.removed.includes(`${tabContext.deviceId ?? 'local'}:${thread.id}`))
      .slice()
      .sort((a, b) => rankOf(a) - rankOf(b) || (a.createdAt ?? '').localeCompare(b.createdAt ?? '') || a.id.localeCompare(b.id))
      .map(thread => {
        const key = `${tabContext.deviceId ?? 'local'}:${thread.id}`;
        const reference = references.get(key);
        const renamed = localEdits.renamed[key];
        return {
          key, title: displayThreadTitle(renamed?.from === thread.title ? renamed.to : thread.title), subtitle: workspaceLabels.get(thread.workspaceId) ?? '',
          href: threadHref(thread.id, tabContext.deviceId), favorite: reference?.favorite ?? false,
          ...(thread.parentThreadId ? {parentKey: `${tabContext.deviceId ?? 'local'}:${thread.parentThreadId}`} : {}),
          ...(thread.rootThreadId ? {rootKey: `${tabContext.deviceId ?? 'local'}:${thread.rootThreadId}`} : {}),
          ...(reference
            ? rowActivity(thread.id === tabContext.detail?.thread.id ? detailActivity(tabContext.detail) : thread, reference.readCompletedAt ?? null)
            : rowActivity(thread, undefined, firstSeenOf(key, thread))),
          closedAt: thread.closedAt ?? null,
          ...threadAgentField(thread),
          ...(isLeftover(thread) ? { leftover: true } : {}),
        };
      });
  const listPending = threadList && (threadList.phase === 'loading' || (threadList.access === 'pending' && !indexedDevice));
  const listOffline = Boolean(deviceId && sharedIndex?.getSnapshot().devices.some(device => device.id === deviceId && !device.connected));
  // No workspace to list (an unknown thread whose page says why): no section either.
  const workspaceThreadsStatus: WorkbenchListStatus | undefined = !threadList || (!workspaceId && !listPending) ? undefined
    : listPending ? { state: 'loading', known: threadList.known && threadList.phase === 'loading' }
      : threadList.phase === 'failed' ? { state: 'failed', known: threadList.known, onRetry: threadList.retry,
        message: listOffline ? translate('workbench.threadListOffline') : threadList.error instanceof Error && threadList.error.message ? threadList.error.message : translate('workbench.threadListUnreadable') }
        : { state: 'ready', known: true };
  // Sidebar families are independent of the selected workspace. Current-device
  // list snapshots supply live updates; other devices use their scoped groups.
  const familyThreads = Object.entries(families).flatMap(([rootKey, family]) => {
    const familyDevice = rootKey.slice(0, rootKey.indexOf(':'));
    return family.map(thread => ({ deviceId: familyDevice, thread }));
  });
  familyThreads.push(...threads.map(thread => ({ deviceId: deviceId ?? 'local', thread })));
  const familyByKey = new Map(familyThreads.map(({ deviceId: familyDevice, thread }) => {
    const key = `${familyDevice}:${thread.id}`;
    const reference = references.get(key);
    const activity = familyDevice === (deviceId ?? 'local') && thread.id === detail?.thread.id ? detailActivity(detail) : thread;
    // Its own workspace, also for an agent thread working away from its root.
    const rootReference = snapshot.threads.find(r => r.deviceId === familyDevice && r.threadId === (thread.rootThreadId ?? thread.id));
    const place = reference?.workspaceLabel
      ?? (familyDevice === tabDevice ? workspaceLabels.get(thread.workspaceId) : undefined)
      ?? snapshot.threads.find(r => (r.deviceId ?? 'local') === familyDevice && r.workspaceId === thread.workspaceId)?.workspaceLabel
      ?? (rootReference && (!rootReference.workspaceId || rootReference.workspaceId === thread.workspaceId) ? rootReference.workspaceLabel : undefined);
    return [key, {
      key, title: displayThreadTitle(activity.title),
      subtitle: [reference?.deviceName, place].filter(Boolean).join(' · '),
      href: threadHref(thread.id, familyDevice === 'local' ? null : familyDevice),
      favorite: reference?.favorite ?? false,
      ...(thread.parentThreadId ? { parentKey: `${familyDevice}:${thread.parentThreadId}` } : {}),
      ...(thread.rootThreadId ? { rootKey: `${familyDevice}:${thread.rootThreadId}` } : {}),
      ...rowActivity(statuses[key]?.status === 'unknown' && familyDevice !== (deviceId ?? 'local')
        ? { ...activity, status: 'unknown' } : activity,
        reference ? reference.readCompletedAt ?? null : undefined, reference ? undefined : firstSeenOf(key, activity)),
      closedAt: thread.closedAt ?? null,
      ...threadAgentField(thread),
    } satisfies WorkbenchThread] as const;
  }));
  // Running threads across the devices read above and this device's own list,
  // including ones never opened (automations, threads other agents started).
  const ownDevice = deviceId ?? 'local';
  const referenceOn = (device: string) => snapshot.threads.filter(r => (r.deviceId ?? 'local') === device);
  // Where a listed thread lives: its device's name and its workspace's label.
  const placeOf = (device: string, thread: ThreadDto) => {
    const references = referenceOn(device);
    const workspaceLabel = references.find(r => r.threadId === thread.id)?.workspaceLabel
      ?? references.find(r => r.workspaceId === thread.workspaceId)?.workspaceLabel
      ?? (device === tabDevice ? workspaceLabels.get(thread.workspaceId) : undefined);
    return [references.find(r => r.deviceName)?.deviceName, workspaceLabel];
  };
  const activeThreads: WorkbenchThread[] = [
    [ownDevice, threads] as const,
    ...Object.entries(deviceLists).filter(([device]) => device !== ownDevice),
  ].flatMap(([device, list]) => list.flatMap(thread => {
    const activity = device === ownDevice && thread.id === detail?.thread.id ? detailActivity(detail) : thread;
    const status = workbenchThreadStatus(activity);
    if (status !== 'running' && status !== 'waiting') return [];
    const key = `${device}:${thread.id}`;
    const reference = referenceOn(device).find(r => r.threadId === thread.id);
    // How long its turn has run says the most about a running thread.
    const startedAt = Date.parse(activity.lastTurnStartedAt ?? '');
    const minutes = Number.isFinite(startedAt) ? Math.max(0, Math.round((Date.now() - startedAt) / 60_000)) : null;
    const runningFor = minutes === null ? null : minutes < 1 ? translate('workbench.runningJustNow')
      : minutes < 60 ? translate('workbench.runningForMinutes', { count: minutes })
        : translate('workbench.runningForHours', { hours: Math.floor(minutes / 60), minutes: minutes % 60 });
    return [{
      key, title: displayThreadTitle(activity.title),
      subtitle: [...placeOf(device, thread), runningFor].filter(Boolean).join(' · '),
      href: threadHref(thread.id, device === 'local' ? null : device),
      favorite: reference?.favorite ?? false,
      ...(thread.parentThreadId ? { parentKey: `${device}:${thread.parentThreadId}` } : {}),
      ...(thread.rootThreadId ? { rootKey: `${device}:${thread.rootThreadId}` } : {}),
      ...rowActivity(activity),
      closedAt: thread.closedAt ?? null,
      ...threadAgentField(thread),
    } satisfies WorkbenchThread];
  }));
  // Finished threads the reader opened before and has not read since; threads
  // never opened are not "unread", or every old workspace thread would be.
  activeThreads.push(...items
    .map(thread => ({ ...thread, ...familyByKey.get(thread.key) }))
    .filter(thread => thread.status === 'unread' && thread.key !== currentKey));
  // An agent thread is only shown inside its conversation, so its root comes along.
  const listedThreads = new Map<string, { device: string; thread: ThreadDto }>([[ownDevice, threads] as const, ...Object.entries(deviceLists)]
    .flatMap(([device, list]) => list.map(thread => [`${device}:${thread.id}`, { device, thread }] as const)));
  for (const thread of [...activeThreads]) {
    if (!thread.rootKey || activeThreads.some(active => active.key === thread.rootKey)) continue;
    const listed = listedThreads.get(thread.rootKey);
    const root = familyByKey.get(thread.rootKey) ?? (listed && {
      key: thread.rootKey, title: displayThreadTitle(listed.thread.title),
      subtitle: placeOf(listed.device, listed.thread).filter(Boolean).join(' · '),
      href: threadHref(listed.thread.id, listed.device === 'local' ? null : listed.device),
      favorite: false,
      ...rowActivity(listed.thread),
      ...threadAgentField(listed.thread),
    } satisfies WorkbenchThread);
    if (root) activeThreads.push(root);
  }
  const roots = new Set(items.map(thread => thread.rootKey ?? thread.key));
  const sidebarThreads = items.map(thread => ({...thread, ...familyByKey.get(thread.key)}));
  const seen = new Set(sidebarThreads.map(thread => thread.key));
  for (const thread of familyByKey.values()) {
    if (!seen.has(thread.key) && roots.has(thread.rootKey ?? thread.key)) {
      sidebarThreads.push(thread); seen.add(thread.key);
    }
  }
  // Desktop tabs are the conversations the reader opened, like an editor's: the
  // open one joins after the tab that was active, and stays until closed.
  const known = new Map<string, WorkbenchThread>();
  for (const thread of [...activeThreads, ...familyByKey.values(), ...sidebarThreads, ...workspaceThreads]) known.set(thread.key, thread);
  const openThread = known.get(currentKey);
  const currentRootKey = openThread?.rootKey && openThread.rootKey !== currentKey ? openThread.rootKey : currentKey;
  const currentRoot = known.get(currentRootKey) ?? (currentRootKey === currentKey ? openThread : undefined);
  const lastActiveTab = useRef<string | null>(null);
  // Closed here and on its way out: it leaves the strip at once instead of
  // standing at its end until the next conversation opens.
  const [closing, setClosing] = useState<string | null>(null);
  useEffect(() => { setClosing(null); }, [currentRootKey]);
  const currentTab: OpenTab | null = currentRoot && routeThreadId && !removedThreadKeys.has(currentRoot.key) && !tabs.isDeleted(currentRoot.key) && closing !== currentRoot.key
    ? { key: currentRoot.key, title: currentRoot.title, subtitle: currentRoot.subtitle, href: currentRoot.href, ...(currentRoot.agent ? { agent: currentRoot.agent } : {}) }
    : null;
  // Tabs this browser kept before they belonged to an account: the list names
  // nobody, so only ones this account is known to reach join it by themselves.
  const mine = (key: string) => isOwnDevice(key.slice(0, key.indexOf(':'))) || known.has(key) || snapshot.threads.some(r => referenceKey(r) === key);
  const ownLegacyTabs = enabled ? allTabs(tabs.legacy()).map(tab => tab.key).filter(mine).join('\n') : '';
  useEffect(() => { if (ownLegacyTabs) tabsRef.current.takeLegacy(mine); }, [ownLegacyTabs, tabs.scope]);
  useEffect(() => {
    if (!currentTab) return;
    // Going there opens it. Another browser closing it while it is read here
    // stands: a reload or a new title is not a visit.
    if (isNewVisit(tabs.scope, currentTab.key)) tabsRef.current.change({ type: 'open', tab: currentTab, after: lastActiveTab.current });
    lastActiveTab.current = currentTab.key;
  }, [currentTab?.key, routeThreadId, tabs.scope]);
  useEffect(() => {
    if (currentTab) tabsRef.current.change({ type: 'refresh', tab: currentTab });
  }, [currentTab?.key, currentTab?.title, currentTab?.subtitle, currentTab?.agent, routeThreadId, tabs.scope]);
  /** Changes a conversation's own file tabs: the open one's, unless named. They stay in this browser. */
  const updateOpenFiles = (update: (files: OpenFileTab[]) => OpenFileTab[], key = currentRootKey) => tabs.setFiles(key, update);
  // Include a newly opened thread's tab on its very first render (before the
  // persistence effect runs) so an early-committed loading thread page never
  // jumps its tab strip when detail arrives.
  const currentFiles = currentTab ? tabs.filesOf(currentTab.key) : [];
  const shownItems = currentTab ? addTab(tabItems, { ...currentTab, ...(currentFiles.length ? { files: currentFiles } : {}) }, lastActiveTab.current) : tabItems;
  // Each tab shows the conversation as known now, with its agent threads.
  const openTabThreads: WorkbenchThread[] = allTabs(shownItems).flatMap(tab => {
    const live = known.get(tab.key);
    const { files, ...stored } = tab;
    const root: WorkbenchThread = {
      ...(live
        ? (live.agent || !tab.agent ? live : { ...live, agent: tab.agent })
        : { ...stored, favorite: false, status: 'idle' }),
      ...(files?.length ? { files: files.map(file => {
        const href = fileTabHref(file);
        return { key: href, href, path: file.path, name: file.path.split(/[\\/]/).filter(Boolean).at(-1) ?? file.path };
      }) } : {}),
    };
    return [root, ...[...known.values()].filter(thread => thread.rootKey === tab.key && thread.key !== tab.key && !removedThreadKeys.has(thread.key))];
  });
  // A conversation deleted elsewhere (another browser, the CLI, an agent) leaves the
  // tabs once its device says so. Only tabs missing from their device's live list
  // are asked about, each at most every few minutes; an offline device, a timeout
  // or a refusal keeps the tab, and so does the open conversation's own tab.
  const liveLists: [string, readonly ThreadDto[]][] = [
    ...Object.entries(deviceLists).filter(([device]) => device !== ownDevice),
    ...(threads.length ? [[ownDevice, threads] as [string, ThreadDto[]]] : []),
  ];
  const liveKeys = new Set(liveLists.flatMap(([device, list]) => list.map(thread => `${device}:${thread.id}`)));
  const listedDevices = new Set(liveLists.map(([device]) => device));
  const tabChecks = useRef(new Map<string, number>());
  const currentTabRef = useRef(currentRootKey);
  currentTabRef.current = currentRootKey;
  const unlistedTabs = tour || !enabled ? '' : openTabs
    .filter(tab => tab.key !== currentRootKey && !liveKeys.has(tab.key) && listedDevices.has(tab.key.slice(0, tab.key.indexOf(':'))))
    .map(tab => tab.key).join('\n');
  useEffect(() => {
    if (!unlistedTabs) return;
    const now = Date.now();
    const pending = unlistedTabs.split('\n').filter(key => now - (tabChecks.current.get(key) ?? -Infinity) >= OPEN_TAB_CHECK_MS
      && (key.startsWith('local:') || reachable(unreachableRef.current, key.slice(0, key.indexOf(':')))));
    if (!pending.length || document.visibilityState === 'hidden') return;
    const controller = new AbortController();
    const gone: string[] = [];
    // Once the page settles: a list that is still loading or a switch in progress
    // replaces this pass before it asks anything.
    const timer = window.setTimeout(() => {
      for (const key of pending) tabChecks.current.set(key, now);
      void Promise.all(Array.from({ length: Math.min(3, pending.length) }, async () => {
        while (!controller.signal.aborted && pending.length) {
          const key = pending.shift()!;
          const at = key.indexOf(':');
          const device = key.slice(0, at), id = key.slice(at + 1);
          const base = device === 'local' ? 'api' : `relay/devices/${encodeURIComponent(device)}/api`;
          try {
            await request(`${base}/threads/${encodeURIComponent(id)}?view=summary&limit=1&compact=1`, { signal: AbortSignal.any([controller.signal, AbortSignal.timeout(5000)]), cache: 'no-store' });
          } catch (error) {
            // Left for the next pass when this one was replaced.
            if (controller.signal.aborted) tabChecks.current.delete(key);
            else if (threadGone(error, !!hostScope)) gone.push(key);
          }
        }
      })).then(() => {
        for (const key of pending) tabChecks.current.delete(key);
        if (!gone.length) return;
        // The tab may have become the open one while its device answered.
        const keep = currentTabRef.current;
        tabsRef.current.change({ type: 'delete', keys: gone.filter(key => key !== keep) });
      });
    }, OPEN_TAB_CHECK_DELAY_MS);
    return () => { window.clearTimeout(timer); controller.abort(); };
  }, [unlistedTabs, tabs.scope, hostScope]);
  /**
   * Where to go when deleting `key` takes away what is open, as closing its tab
   * does: its neighbour there (`tabAfterClosing`), else the workspace's list. An
   * agent thread deleted from inside its conversation goes back to that
   * conversation. Null when the open page stays.
   */
  const hrefAfterRemoving = (key: string): string | null => {
    if (!routeThreadId && !detail) return null;
    if (key === currentKey && currentRootKey !== currentKey && !removedThreadKeys.has(currentRootKey)) {
      return known.get(currentRootKey)?.href ?? null;
    }
    if (key !== currentKey && key !== currentRootKey) return null;
    const items = tabs.items();
    const next = tabAfterClosing(items.map(item => isFolder(item) ? item.tabs.map(tab => tab.key) : item.key), currentRootKey);
    return allTabs(items).find(tab => tab.key === next)?.href ?? threadsHref(workspaceId, tabContext.deviceId);
  };

  // A prompt written in a thread and not sent shows on its tab and row.
  const withDraft = (list: WorkbenchThread[]) => list.map(thread => {
    const draft = getThreadDraftPreview(thread.key);
    return draft ? { ...thread, draft } : thread;
  });

  const opening = useOpeningThread();

  return {
    navigationReady,
    openingKey: opening?.key ?? null,
    openingActive: Boolean(opening),
    /** The label of a workspace on the open thread's device, when known. */
    workspaceLabel: (id: string) => workspaceLabels.get(id),
    threads: withDraft(sidebarThreads),
    activeThreads,
    workspacePath: tabContext.detail?.workspace.absPath ?? '',
    workspaceThreads: withDraft(workspaceThreads),
    ...(workspaceThreadsStatus ? { workspaceThreadsStatus } : {}),
    openTabs: withDraft(openTabThreads),
    onCloseTab: (key: string) => {
      if (key === currentRootKey) setClosing(key);
      tabs.change({ type: 'close', keys: [key] });
    },
    /** The strip's folders and order, and what the tab menus do with them. */
    tabFolders: {
      order: shownItems.map(itemKey),
      list: shownItems.filter(isFolder).map(folder => ({ key: itemKey(folder), name: folder.name, tabs: folder.tabs.map(tab => tab.key) })),
      onCreate: (name: string, rootKey?: string, withKey?: string) => { tabs.change({ type: 'createFolder', folder: newFolderId(), name, tabs: [rootKey, withKey].filter(key => key !== undefined) }); },
      onMove: (rootKey: string, folderKey: string | null) => tabs.change({ type: 'move', key: rootKey, folder: folderKey && folderId(folderKey) }),
      onRename: (folderKey: string, name: string) => tabs.change({ type: 'rename', folder: folderId(folderKey), name }),
      onDissolve: (folderKey: string) => tabs.change({ type: 'dissolve', folder: folderId(folderKey) }),
    } satisfies WorkbenchTabFolders,
    updateOpenFiles,
    /** Closes a file's tab from a page that shows none of them; the thread page asks about edits first. */
    onCloseFile: (file: WorkbenchFileTab) => {
      const owner = allTabs(shownItems).find(tab => tab.files?.some(entry => fileTabHref(entry) === file.key));
      if (owner) updateOpenFiles(files => files.filter(entry => fileTabHref(entry) !== file.key), owner.key);
    },
    onReorderOpenTabs: (keys: string[]) => tabs.change({ type: 'reorder', keys }),
    currentKey,
    favorite,
    favoriteBusy: busy,
    error,
    onToggleFavorite: () => void toggleFavorite(),
    onReorderShortcuts: (keys: string[]) => void reorderShortcuts(keys),
    onReorderWorkspaceThreads: orderScope ? (keys: string[]) => {
      setWorkspaceOrders(orders => {
        const next = { ...orders, [orderScope]: keys };
        try { localStorage.setItem(orderKey, JSON.stringify(next)); } catch { /* The order still holds for this visit. */ }
        return next;
      });
    } : undefined,
    onToggleThreadFavorite: (key: string) => toggleFavorite(key),
    onThreadRenamed: async (key: string, title: string) => {
      const listed = tabContext.threads.find(thread => `${tabContext.deviceId ?? 'local'}:${thread.id}` === key);
      if (listed) setLocalEdits(edits => ({ ...edits, renamed: { ...edits.renamed, [key]: { from: listed.title, to: title } } }));
      const target = snapshot.threads.find(t => referenceKey(t) === key);
      if (target) await save(undefined, false, { ...target, title });
    },
    hrefAfterRemoving,
    onThreadRemoved: async (key: string) => {
      removedThreadKeys.add(key);
      setLocalEdits(edits => ({ ...edits, removed: [...edits.removed, key] }));
      // Deleted, not closed: no browser of the account brings its tab back.
      tabs.change({ type: 'delete', keys: [key] });
      const target = snapshot.threads.find(t => referenceKey(t) === key);
      if (relay && !target) return;
      ++revision.current;
      if (relay && target) {
        setSnapshot(await request<NavigationSnapshot>('relay/account/workbench', { method: 'DELETE', body: JSON.stringify({ deviceId: target.deviceId, threadId: target.threadId }) }));
      } else {
        const next = loadLocal(storageKey);
        next.threads = next.threads.filter(t => referenceKey(t) !== key);
        localStorage.setItem(storageKey, JSON.stringify(next));
        setSnapshot(next);
      }
    },
    notifications,
    unreadCount: notifications.filter((n) => Date.parse(n.occurredAt) > readAt)
      .length,
    onAnswerRequest: async (key: string, requestId: string, allow: boolean) => {
      const at = key.indexOf(':');
      const device = key.slice(0, at);
      try {
        await respondToThreadRequest(key.slice(at + 1), requestId, { allow }, device === 'local' ? null : device);
      } catch (error) {
        // Answered elsewhere, or its turn has ended: nothing waits here either way.
        if (!(error instanceof ApiError && error.statusCode === 409)) throw error;
      }
      answeredHere.add(requestId);
      setAnswers(count => count + 1);
    },
    onReadNotifications: () => { setReadAt(Date.now()); setNotificationsOpened(value => value + 1); },
  };
}

/** The relay's project-member entry: its parts, when the relay sends them, and its English sentence. */
interface ProjectMemberNotification extends WorkbenchNotification {
  projectName?: string; actorUsername?: string; memberUsername?: string; role?: string; approvalRequired?: boolean; deviceNames?: string[];
}
export function projectMemberTitle(n: ProjectMemberNotification) {
  if (!n.projectName || !n.actorUsername || !n.memberUsername || !Array.isArray(n.deviceNames)) return n.title;
  const role = translate(n.role === 'contributor' ? 'orgs.contributor' : 'orgs.viewer');
  const devices = new Intl.ListFormat(getLocale(), { style: 'long', type: 'conjunction' }).format(n.deviceNames);
  const who = n.actorUsername === n.memberUsername
    ? translate('projects.notifySelf', { actor: n.actorUsername, project: n.projectName, role, devices })
    : translate('projects.notifyAdded', { actor: n.actorUsername, member: n.memberUsername, project: n.projectName, role, devices });
  return n.approvalRequired ? `${who} ${translate('projects.notifyApproval')}` : who;
}
