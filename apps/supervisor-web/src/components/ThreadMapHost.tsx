import { DesktopStoreContext } from '../desktop/data/context';
import { useHostSurface } from '../desktop/surface';
import { failed, readFailure, unread, waitForNames, type DesktopDevice, type DesktopIndex, type DesktopThread, type DesktopWorkspace } from '../desktop/data/types';
import { mergeRows } from '../desktop/data/merge';
import { useContext, useCallback, useEffect, useMemo, useRef, useState, useSyncExternalStore, type ReactNode } from 'react';
import { useLocation, useNavigate } from 'react-router-dom';
import type {
  RelayPortalSummaryDto,
  ThreadActivityDto,
  ThreadActivityResponseDto,
  ThreadDto,
  ThreadTurnTokenBreakdownDto,
  WorkspaceDto,
} from '@pockymoe/shared';
import {
  AppShellNavContext,
  ThreadMapDialog,
  themeAgentName,
  threadAgentKey,
  threadThemeAgentKey,
  useAppShellNav,
  type ThreadMapDevice,
  type ThreadMapPrice,
  type ThreadMapThread,
} from '@pockymoe/thread-ui';
import { translate, useI18n } from '@pockymoe/thread-ui/i18n';
import { relayModeActive, request } from '../lib/api';
import { sessionRevision, subscribeSessionActor } from '../lib/sessionActor';
import { relayDeviceIdFromPath, threadHref, threadIdFromPath, threadsHref, workspacesHref } from '../lib/relayRoutes';
import { beginOpeningThread, isOpeningThread, useOpeningThread } from '../lib/openingThread';
import { hasPreparedThread } from '../pages/threadCaches';
import { appPathname, appUrl } from '../lib/webBase';
import { workbenchThreadStatus } from '../pages/useWorkbenchNavigation';

/** The map colors threads by the time they ran in this many hours. */
export const THREAD_MAP_HOURS = 24;
/** While the map is open its devices are read again this often. */
const REFRESH_MS = 30_000;
const LOCAL = 'local';
/** A device list that could not be read is read again this soon while nothing is on the map. */
const LIST_RETRY_MS = 5_000;
const READ_TIMEOUT_MS = 15_000;
/** Answers this close together land in one layout; no device waits for a slower one. */
const BATCH_MS = 50;
/** Threads read longer ago than this show as cached until the device answers. */
const FRESH_MS = 2 * REFRESH_MS;

function push<T>(groups: Map<string, T[]>, key: string, row: T) {
  const group = groups.get(key);
  if (group) group.push(row); else groups.set(key, [row]);
}

/**
 * One device on the map: its workspaces and the conversations started in each,
 * the same set the sidebar's "This workspace" lists. A conversation is a root
 * thread (no `rootThreadId`) with every agent thread of its lineage folded in,
 * closed ones and ones working in another workspace included; their time and
 * tokens count on the conversation's tile. An agent thread whose conversation is
 * no longer listed has no tile. Its transcript remains in Other agent threads.
 * Without activity (an older Supervisor) turns, run time and the latest prompt
 * are unknown rather than zero.
 */
export function mapDevice(
  deviceId: string | null,
  name: string,
  workspaces: readonly WorkspaceDto[],
  threads: readonly ThreadDto[],
  activity: ThreadActivityResponseDto | null,
): ThreadMapDevice {
  const key = deviceId ?? LOCAL;
  const stats = new Map(activity?.threads.map(entry => [entry.threadId, entry]));
  const family = new Map<string, ThreadDto[]>();
  for (const thread of threads) {
    if (thread.rootThreadId) push(family, thread.rootThreadId, thread);
  }
  const TOKENS = ['totalTokens', 'inputTokens', 'cachedInputTokens', 'cacheWriteInputTokens', 'outputTokens', 'reasoningOutputTokens'] as const;
  const USD = ['totalUsd', 'inputUsd', 'cachedInputUsd', 'cacheWriteInputUsd', 'outputUsd'] as const;
  // One tile: a thread with the given members (itself and, for a root, its agent threads) summed.
  const entry = (thread: ThreadDto, members: ThreadDto[]): ThreadMapThread => {
    const agent = threadThemeAgentKey(thread);
    const own = stats.get(thread.id);
    const memberStats = members.map(member => stats.get(member.id)).filter((item): item is ThreadActivityDto => Boolean(item));
    const sum = (field: 'turns' | 'activeMs' | 'totalMs') => memberStats.reduce((total, item) => total + (item[field] ?? 0), 0);
    const hourly = memberStats.map(item => item.hourlyMs).filter((list): list is number[] => Array.isArray(list));
    const usages = memberStats.map(item => item.tokenUsage).filter((usage): usage is ThreadTurnTokenBreakdownDto => Boolean(usage));
    const prices = memberStats.map(item => item.priceEstimate).filter((price): price is NonNullable<ThreadActivityDto['priceEstimate']> => Boolean(price));
    const lastActive = members.flatMap(member => [member.lastTurnStartedAt, member.lastTurnCompletedAt])
      .filter((at): at is string => Boolean(at)).sort().at(-1);
    const asks = members.find(member => member.pendingRequest?.count)?.pendingRequest;
    return {
      key: `${key}:${thread.id}`,
      title: thread.title.trim() || translate('workbench.splitUntitled'),
      href: appUrl(threadHref(thread.id, deviceId)),
      agent,
      agentName: agent ? themeAgentName(threadAgentKey(thread) || thread.provider, agent) : undefined,
      running: members.some(member => ['running', 'waiting'].includes(workbenchThreadStatus(member))),
      ...(asks ? { needsInput: { kind: asks.kind === 'requestUserInput' ? 'input' as const : 'approval' as const } } : {}),
      turns: activity ? sum('turns') : null,
      activeMs: activity ? sum('activeMs') : null,
      totalMs: activity ? sum('totalMs') : null,
      hourlyMs: hourly.length ? hourly[0]!.map((_, hour) => hourly.reduce((total, list) => total + (list[hour] ?? 0), 0)) : undefined,
      createdAt: thread.createdAt,
      lastActiveAt: lastActive,
      model: thread.model ?? undefined,
      lastPrompt: own?.lastPrompt,
      failed: workbenchThreadStatus(thread) === 'failed' || undefined,
      interrupted: workbenchThreadStatus(thread) === 'interrupted' || undefined,
      tokenUsage: usages.length ? Object.fromEntries(TOKENS.map(field => [field, usages.reduce((total, usage) => total + (usage[field] ?? 0), 0)])) as unknown as ThreadTurnTokenBreakdownDto : undefined,
      priceEstimate: prices.length ? Object.fromEntries(USD.map(field => [field, prices.reduce((total, price) => total + (price[field] ?? 0), 0)])) as unknown as ThreadMapPrice : undefined,
      pricePartial: memberStats.some(item => item.pricePartial) || undefined,
      agentThreads: members.length - 1 || undefined,
    };
  };
  const byWorkspace = new Map<string, ThreadMapThread[]>();
  for (const thread of threads) {
    if (thread.rootThreadId) continue;
    const children = family.get(thread.id) ?? [];
    const tile = entry(thread, [thread, ...children]);
    // Each agent thread on its own, for opening the root's tile up into them.
    if (children.length) tile.children = children.map(child => entry(child, [child]));
    push(byWorkspace, thread.workspaceId, tile);
  }
  const labels = new Map(workspaces.map(workspace => [workspace.id, workspace]));
  return {
    id: key,
    name,
    href: appUrl(workspacesHref(deviceId)),
    state: 'ready',
    workspaces: [...byWorkspace].map(([id, list]) => ({
      id,
      label: labels.get(id)?.label ?? id.slice(0, 8),
      href: appUrl(threadsHref(id, deviceId)),
      path: labels.get(id)?.absPath,
      threads: list,
    })),
  };
}

export type ThreadMapListState = 'loading' | 'ready' | 'error';
const NO_ROWS: readonly never[] = [];

/** How the account index's device list itself stands: with a device to show, it is there. */
export const indexListState = (index: DesktopIndex): ThreadMapListState =>
  index.devices.length ? 'ready' : index.refreshing || !index.hydrated ? 'loading' : index.error ? 'error' : 'ready';

/** `ready` once this connection has read the device's list; activity may still be out. */
function indexDeviceState(index: DesktopIndex, device: DesktopDevice): ThreadMapDevice['state'] {
  if (!device.connected) return 'offline';
  const read = index.listReads?.[device.id];
  if (read) return read.state;
  return (index.listedDeviceIds ? index.listedDeviceIds.includes(device.id) : device.cachedAt) ? 'ready' : 'loading';
}

/** The index's rows by device, grouped once per list. */
export function rowsByDevice<T extends { deviceId: string }>(rows: readonly T[]): ReadonlyMap<string, readonly T[]> {
  const groups = new Map<string, T[]>();
  for (const row of rows) push(groups, row.deviceId, row);
  return groups;
}
const sameRows = (a: readonly unknown[], b: readonly unknown[]) => a.length === b.length && a.every((row, index) => row === b[index]);

/**
 * Maps the account index to devices. The index keeps the identity of unchanged
 * rows, so a device is mapped again only when one of its own rows changed, and an
 * unchanged device (or list) is the same object as before. A device not read on
 * this connection keeps its cached threads, with `cachedAt`; a ready one has none,
 * so a refresh that changes nothing changes nothing here either.
 * `marks` adds the index's unread dots and request summaries (the page map).
 */
export function createIndexMapper(marks = false) {
  type Mapped = { workspaces: readonly DesktopWorkspace[]; threads: readonly DesktopThread[]; activity: ThreadActivityResponseDto | null; locale: string; content: ThreadMapDevice; device: ThreadMapDevice };
  let known = new Map<string, Mapped>();
  let last: { index: DesktopIndex; locale: string } | null = null;
  let devices: ThreadMapDevice[] = [];
  return (index: DesktopIndex, locale: string): ThreadMapDevice[] => {
    const before = last;
    last = { index, locale };
    if (before?.locale === locale && (before.index === index || (['devices', 'workspaces', 'threads', 'activity', 'listedDeviceIds', 'listReads'] as const).every(field => before.index[field] === index[field]))) return devices;
    const workspaces = rowsByDevice(index.workspaces), threads = rowsByDevice(index.threads);
    const mapped = new Map<string, Mapped>();
    const next = index.devices.map(device => {
      const old = known.get(device.id);
      const rows = { workspaces: workspaces.get(device.id) ?? NO_ROWS, threads: threads.get(device.id) ?? NO_ROWS, activity: index.activity[device.id] ?? null, locale };
      const kept = old && old.locale === locale && old.activity === rows.activity && sameRows(old.workspaces, rows.workspaces) && sameRows(old.threads, rows.threads);
      const content = kept ? old.content : mapDevice(device.id, device.name, rows.workspaces, rows.threads, rows.activity);
      if (!kept && marks) markTiles(content, rows.threads);
      const state = indexDeviceState(index, device), read = index.listReads?.[device.id];
      const value: ThreadMapDevice = { ...content, name: device.name, state,
        ...(state !== 'ready' && device.cachedAt ? { cachedAt: device.cachedAt } : {}), ...(state === 'error' && read?.state === 'error' ? { error: read.error } : {}) };
      const same = kept && old.device.name === value.name && old.device.state === state && old.device.cachedAt === value.cachedAt && old.device.error === value.error;
      mapped.set(device.id, { ...rows, content, device: same ? old.device : value });
      return same ? old.device : value;
    });
    known = mapped;
    return sameRows(devices, next) ? devices : (devices = next);
  };
}
function markTiles(device: ThreadMapDevice, threads: readonly DesktopThread[]) {
  const sources = new Map(threads.map(thread => [thread.key, thread]));
  const mark = (tile: ThreadMapThread) => {
    const source = sources.get(tile.key), request = source?.requests[0];
    if (source) tile.unread = !failed(source) && source.status !== 'interrupted' && unread(source);
    if (request) tile.needsInput = { kind: request.kind, summary: request.summary, requestId: request.id };
    tile.children?.forEach(mark);
  };
  for (const workspace of device.workspaces) workspace.threads.forEach(mark);
}

type DeviceEntry = { id: string | null; name: string; connected: boolean; missing?: boolean };
type MapList = { devices: ThreadMapDevice[]; listState: ThreadMapListState };

/**
 * Reads the account's own devices (or this one, locally) while the map is open, for
 * a host without an account index. The devices show as soon as their list is there;
 * then each fills in when it answers: its threads first, its activity after.
 */
class ThreadMapReader {
  private state: MapList = { devices: [], listState: 'loading' };
  private listeners = new Set<() => void>();
  private entries: DeviceEntry[] = [];
  /** When each device's threads were last read, and its last activity and workspaces, which a refresh shows until the new ones are there. */
  private readAt = new Map<string, string>();
  private activity = new Map<string, ThreadActivityResponseDto>();
  private workspaces = new Map<string, readonly WorkspaceDto[]>();
  private reads = new Map<string, AbortController>();
  private answers = new Map<string, (known: ThreadMapDevice) => ThreadMapDevice>();
  private batch: ReturnType<typeof setTimeout> | undefined;
  private listRetry: ReturnType<typeof setTimeout> | undefined;
  private listRead: AbortController | undefined;
  private account = sessionRevision();
  private open = false;
  getSnapshot = () => this.state;
  subscribe = (listener: () => void) => { this.listeners.add(listener); return () => { this.listeners.delete(listener); }; };
  private publish(devices: readonly ThreadMapDevice[], listState = this.state.listState) {
    const next = mergeRows(this.state.devices, devices, device => device.id) as ThreadMapDevice[];
    if (next === this.state.devices && listState === this.state.listState) return;
    this.state = { devices: next, listState };
    this.listeners.forEach(listener => listener());
  }
  start = () => {
    this.open = true;
    const visible = () => { if (document.visibilityState === 'visible') this.refresh(); };
    const timer = window.setInterval(visible, REFRESH_MS);
    document.addEventListener('visibilitychange', visible);
    const unsubscribe = subscribeSessionActor(() => { this.stopReads(); this.refresh(); });
    this.refresh();
    return () => {
      this.open = false;
      window.clearInterval(timer);
      document.removeEventListener('visibilitychange', visible);
      unsubscribe();
      this.stopReads();
    };
  };
  private stopReads() {
    this.listRead?.abort(); this.listRead = undefined;
    for (const read of this.reads.values()) read.abort();
    this.reads.clear(); this.answers.clear();
    clearTimeout(this.batch); this.batch = undefined;
    clearTimeout(this.listRetry);
  }
  /** What was on the map before: another account's devices go, old threads count as cached. */
  private settleKnown() {
    if (this.account !== sessionRevision()) {
      this.account = sessionRevision();
      this.entries = []; this.readAt.clear(); this.activity.clear(); this.workspaces.clear();
      this.publish([], 'loading');
    }
    this.publish(this.state.devices.map(device => device.state === 'ready' && Date.now() - Date.parse(this.readAt.get(device.id) ?? '') > FRESH_MS ? this.cached(device, 'loading') : device));
  }
  private cached(device: ThreadMapDevice, state: 'loading' | 'error' | 'offline', error?: string | null): ThreadMapDevice {
    const readAt = this.readAt.get(device.id), kept = { ...device };
    delete kept.cachedAt; delete kept.error;
    return { ...kept, state, ...(readAt ? { cachedAt: readAt } : {}), ...(state === 'error' ? { error: error ?? null } : {}) };
  }
  refresh = () => {
    if (!this.open) return;
    this.settleKnown();
    // Known devices do not wait for the list to be read again.
    const asked = new Set<string>();
    const ask = () => { for (const entry of this.entries) if (entry.connected && !asked.has(entry.id ?? LOCAL)) { asked.add(entry.id ?? LOCAL); void this.read(entry); } };
    ask();
    if (!relayModeActive()) { this.list([{ id: null, name: translate('workbench.threadMapThisDevice'), connected: true }]); ask(); return; }
    if (this.listRead) return;
    clearTimeout(this.listRetry);
    const { controller, done } = limited();
    this.listRead = controller;
    void request<RelayPortalSummaryDto>('relay/portal', { signal: controller.signal, cache: 'no-store' }).then(portal => {
      if (this.listRead !== controller) return;
      // The account's own devices only: a share or a project may reach just part of one.
      this.list(portal.devices.filter(device => device.ownerUserId === portal.user.id).map(({ id, name, connected }) => ({ id, name, connected })));
      ask();
    }).catch(() => {
      if (this.listRead !== controller || this.entries.length) return;
      this.publish(this.state.devices, 'error');
      this.listRetry = setTimeout(() => { if (document.visibilityState === 'visible') this.refresh(); }, LIST_RETRY_MS);
    }).finally(() => { done(); if (this.listRead === controller) this.listRead = undefined; });
  };
  private list(listed: DeviceEntry[]) {
    const ids = new Set(listed.map(entry => entry.id));
    // One list may be read during a reconnect: a device it leaves out is offline until the next one confirms it.
    const entries = [...listed, ...this.entries.filter(entry => !ids.has(entry.id) && !entry.missing).map(entry => ({ ...entry, connected: false, missing: true }))];
    this.entries = entries;
    const known = new Map(this.state.devices.map(device => [device.id, device]));
    this.publish(entries.map(entry => {
      const id = entry.id ?? LOCAL;
      const device = { ...(known.get(id) ?? { id, state: 'loading' as const, href: appUrl(workspacesHref(entry.id)), workspaces: [] }), name: entry.name };
      if (!entry.connected) { this.reads.get(id)?.abort(); this.reads.delete(id); this.answers.delete(id); return this.cached(device, 'offline'); }
      return device.state === 'offline' ? this.cached(device, 'loading') : device;
    }), 'ready');
    const kept = new Set(entries.map(entry => entry.id ?? LOCAL));
    for (const map of [this.readAt, this.activity, this.workspaces]) for (const id of map.keys()) if (!kept.has(id)) map.delete(id);
  }
  /** One device's threads, then its activity. A device still answering is not asked again. */
  private async read(entry: DeviceEntry) {
    const id = entry.id ?? LOCAL;
    if (this.reads.has(id)) return;
    const { controller, done } = limited();
    this.reads.set(id, controller);
    const active = () => this.reads.get(id) === controller;
    const base = entry.id ? `relay/devices/${encodeURIComponent(entry.id)}/` : '';
    const get = <T,>(path: string) => request<T>(`${base}${path}`, { signal: controller.signal, cache: 'no-store' });
    let threads: ThreadDto[] | undefined;
    const show = () => {
      if (!threads || !active()) return;
      const device = mapDevice(entry.id, entry.name, this.workspaces.get(id) ?? [], threads, this.activity.get(id) ?? null);
      this.answer(id, known => ({ ...device, name: known.name }));
    };
    // Only the threads decide whether the device could be read. Names and activity are filled
    // in when they come; without them, the map keeps the last ones. Older Supervisors have no
    // activity; the map then sizes threads alike.
    const names = get<WorkspaceDto[]>('api/workspaces').then(rows => { if (active() && Array.isArray(rows)) { this.workspaces.set(id, rows); show(); } }).catch(() => undefined);
    const activity = get<ThreadActivityResponseDto>(`api/thread-activity?hours=${THREAD_MAP_HOURS}`)
      .then(value => { if (active() && Array.isArray(value?.threads)) { this.activity.set(id, value); show(); } }).catch(() => undefined);
    try {
      const rows = await get<ThreadDto[]>('api/threads?includeAgentThreads=true');
      if (!Array.isArray(rows)) throw new Error('Invalid thread list');
      const named = new Set(this.workspaces.get(id)?.map(workspace => workspace.id));
      if (rows.some(row => !named.has(row.workspaceId))) await waitForNames(names);
      if (!active()) return;
      this.readAt.set(id, new Date().toISOString());
      threads = rows; show();
      await Promise.all([names, activity]);
    } catch (error) {
      if (active()) this.answer(id, known => this.cached(known, 'error', readFailure(error)));
    } finally {
      done();
      controller.abort();
      if (active()) this.reads.delete(id);
    }
  }
  private answer(id: string, update: (known: ThreadMapDevice) => ThreadMapDevice) {
    this.answers.set(id, update);
    this.batch ??= setTimeout(() => {
      this.batch = undefined;
      const answers = new Map(this.answers); this.answers.clear();
      this.publish(this.state.devices.map(device => answers.get(device.id)?.(device) ?? device));
    }, BATCH_MS);
  }
  retry = (id: string) => {
    const entry = this.entries.find(item => (item.id ?? LOCAL) === id);
    if (!entry || !this.open) return;
    if (!entry.connected) { this.refresh(); return; }
    this.answers.delete(id);
    this.publish(this.state.devices.map(device => device.id === id ? this.cached(device, 'loading') : device));
    void this.read(entry);
  };
  retryList = () => {
    if (!this.entries.length) this.publish(this.state.devices, 'loading');
    this.refresh();
  };
}
/** A request's signal that gives up after the read limit. */
function limited() {
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(new DOMException('The read took too long.', 'TimeoutError')), READ_TIMEOUT_MS);
  return { controller, done: () => clearTimeout(timer) };
}

const noSubscription = () => () => {};

/** The map's devices: from the account index where the host keeps one, else read while the map is open. */
export function useThreadMapDevices(open: boolean) {
  const sharedIndex = useContext(DesktopStoreContext);
  const { locale } = useI18n();
  const [reader] = useState(() => new ThreadMapReader());
  const [mapIndex] = useState(() => createIndexMapper());
  const shown = useRef<MapList>({ devices: [], listState: 'loading' });
  // Closed, the map keeps what it last showed and follows nothing.
  const indexed = () => {
    if (!sharedIndex || !open) return shown.current;
    const index = sharedIndex.getSnapshot(), devices = mapIndex(index, locale), listState = indexListState(index);
    if (devices !== shown.current.devices || listState !== shown.current.listState) shown.current = { devices, listState };
    return shown.current;
  };
  const fromIndex = useSyncExternalStore(sharedIndex && open ? sharedIndex.subscribe : noSubscription, indexed);
  const fromReads = useSyncExternalStore(reader.subscribe, reader.getSnapshot);
  useEffect(() => {
    if (!open) return;
    if (!sharedIndex) return reader.start();
    sharedIndex.setMapVisible(true);
    return () => sharedIndex.setMapVisible(false);
  }, [open, reader, sharedIndex]);
  const retry = useCallback((id: string) => { if (sharedIndex) void sharedIndex.retryDevice(id); else reader.retry(id); }, [reader, sharedIndex]);
  const retryList = useCallback(() => { if (sharedIndex) void sharedIndex.refresh(); else reader.retryList(); }, [reader, sharedIndex]);
  return { ...(sharedIndex ? fromIndex : fromReads), retry, retryList };
}

function ThreadMapLayer({ open, onOpenChange }: { open: boolean; onOpenChange: (open: boolean) => void }) {
  const shell = useAppShellNav();
  const surface = useHostSurface();
  const navigate = useNavigate();
  const location = useLocation();
  const opening = useOpeningThread();
  const waitingForOpenRef = useRef<string | null>(null);
  const { devices, listState, retry, retryList } = useThreadMapDevices(open);
  const threadId = threadIdFromPath(location.pathname);
  const currentKey = threadId ? `${relayDeviceIdFromPath(location.pathname) ?? LOCAL}:${threadId}` : undefined;
  useEffect(() => {
    if (!open) { waitingForOpenRef.current = null; return; }
    if (!waitingForOpenRef.current) return;
    if (!opening || opening.committed) {
      waitingForOpenRef.current = null;
      onOpenChange(false);
    }
  }, [open, opening, onOpenChange]);
  return (
    <ThreadMapDialog hostSurface={surface === 'pending' ? 'browser' : surface} open={open} onOpenChange={onOpenChange} devices={devices} currentKey={currentKey}
      openingKey={opening?.key ?? null}
      hours={THREAD_MAP_HOURS} themeMode={shell?.themeMode} effectiveTheme={shell?.effectiveTheme}
      onRetry={retry} listState={listState} onRetryList={retryList}
      onNavigate={href => {
        waitingForOpenRef.current = null;
        onOpenChange(false);
        navigate(appPathname(href));
      }}
      onOpen={thread => {
        const path = appPathname(thread.href);
        if (thread.key === currentKey) {
          waitingForOpenRef.current = null;
          onOpenChange(false);
          return;
        }
        if (isOpeningThread(thread.key)) return;
        const nextId = threadIdFromPath(path);
        const nextDevice = relayDeviceIdFromPath(path);
        if (nextId && !hasPreparedThread(nextId, nextDevice)) {
          waitingForOpenRef.current = thread.key;
          beginOpeningThread(path);
          navigate(path);
          return;
        }
        waitingForOpenRef.current = null;
        onOpenChange(false);
        navigate(path);
      }} />
  );
}

/**
 * Offers the thread map to the app (`openThreadMap` on the shell context) and
 * renders it. In a Treer Agent UI its one root is this hub: the hub answers the
 * workspace, thread and activity reads with the threads that tunnel may open.
 */
export function ThreadMapProvider({ children }: { children: ReactNode }) {
  const shell = useAppShellNav();
  const [open, setOpen] = useState(false);
  const value = useMemo(() => (shell ? { ...shell, openThreadMap: () => setOpen(true) } : shell), [shell]);
  return (
    <AppShellNavContext.Provider value={value}>
      {children}
      <ThreadMapLayer open={open} onOpenChange={setOpen} />
    </AppShellNavContext.Provider>
  );
}
