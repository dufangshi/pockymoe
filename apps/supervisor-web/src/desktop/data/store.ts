import type { DeviceMetricsDto, RelayPortalSummaryDto, ThreadActivityResponseDto, ThreadDetailDto, ThreadDto, ThreadEventEnvelope, WorkspaceDto } from '@pockymoe/shared';
import { connectSupervisorEvents, deviceRequest, fetchRelayPortal } from '../../lib/api';
import { fetchDevicePresence } from '../../lib/devicePresence';
import { SupervisorHeartbeat } from '../../lib/supervisorHeartbeat';
import { clearIndex, readIndex, writeIndex } from './cache';
import { mergeRows } from './merge';
import { entityKey, failed, plainSummary, readFailure, waitForNames, summarizeRequest, summarizeThread, type DesktopDevice, type DesktopExtra, type DesktopIndex, type DesktopThread, type DeviceListRead, type SharedDesktopDevice, recentFailure, running, unread } from './types';

const accepted = new Set(['thread.updated', 'thread.turn.started', 'thread.turn.completed', 'thread.turn.failed', 'thread.request.created', 'thread.request.resolved']);
export const isIndexEvent = (type: string) => accepted.has(type);
// The desktop client keeps a window closed to the tray "visible" to the page
// (it turns background throttling off) and marks it paused instead.
const visible = () => document.visibilityState !== 'hidden' && document.documentElement.dataset.pockymoeRendering !== 'paused';
export interface DesktopDataAdapter {
  portal(): Promise<RelayPortalSummaryDto>;
  get<T>(deviceId: string, path: string, init?: RequestInit): Promise<T>;
  /** One real check of a device the reader went to (the relay shares and rate-limits it). */
  probe(deviceId: string, signal: AbortSignal): Promise<{ connected: boolean }>;
  socket(deviceId: string, receive: (event: ThreadEventEnvelope) => void): WebSocket;
}
const adapter: DesktopDataAdapter = {
  portal: fetchRelayPortal, get: deviceRequest,
  probe: (id, signal) => fetchDevicePresence(id, { probe: true, signal }),
  socket: (deviceId, receive) => connectSupervisorEvents(receive, { deviceId, threadId: null }),
};
/** Socket pings of the account index; the thread page's own socket keeps its 2 s. */
export const INDEX_PING_MS = 15_000;
/** Three unanswered pings before a socket is replaced. */
const INDEX_HEARTBEAT_TIMEOUT_MS = 3 * INDEX_PING_MS;
/** A socket no page needs any more stays this long, so going back and forth does not reconnect. */
const SOCKET_LINGER_MS = 30_000;
/** The first release whose thread list is enough to know what waits for a person:
 * it names the pending request of every running thread, and its statuses agree
 * with the turns. Older devices, and those that do not say, are asked per thread. */
const LIST_NAMES_REQUESTS = [0, 14, 55] as const;
/** How long a device may take to say its version before it is read like an old one. */
const VERSION_TIMEOUT_MS = 3_000;
/** On a device whose list does not name requests, a thread that can wait is read again after this. */
const REQUEST_RECHECK_MS = 50_000;
/** Device metrics and versions on the thread map. */
const EXTRAS_MS = 60_000;
/** Back on the page, a list older than this (two missed refreshes) counts as cached until it is read again. */
const LIST_FRESH_MS = 120_000;
/**
 * Which devices keep a live event socket. `account`: every online device (the
 * desktop and mobile hosts, whose badge and activity follow the whole account).
 * `focused`: the devices a page declared with `focusDevices` (the routed device,
 * devices with open tabs, a device's own page), and all of them while the map is
 * shown; the others follow the 60 s list refresh and the portal's presence.
 */
export type LiveDevices = 'account' | 'focused';

/** What others shared with this account, one row per device: a device, workspace or
 * thread share. Listed for choosing (the device switcher); the store does not index
 * them, since a share may reach only part of the device. */
export function sharedDevices(portal: RelayPortalSummaryDto, accountId: string, owned: ReadonlySet<string>): SharedDesktopDevice[] {
  const rows = new Map<string, SharedDesktopDevice>();
  const add = (id: string, name: string | null | undefined, connected: boolean | undefined, ownerName: string | null | undefined) => {
    if (owned.has(id) || rows.has(id)) return;
    rows.set(id, { id, name: name || id.slice(0, 8), connected: connected === true, ownerName: ownerName ?? '' });
  };
  for (const device of portal.devices) if (device.ownerUserId !== accountId) add(device.id, device.name, device.connected, '');
  for (const grant of [...(portal.sharedDevicesWithMe ?? []), ...(portal.sharedThreadsWithMe ?? [])]) if (!grant.revokedAt) add(grant.deviceId, grant.deviceName, grant.deviceConnected, grant.ownerUsername);
  for (const share of portal.sharedWithMe ?? []) if (!share.revokedAt) add(share.deviceId, share.deviceName, share.deviceConnected, share.ownerUsername);
  return [...rows.values()].sort((a, b) => Number(b.connected) - Number(a.connected) || a.name.localeCompare(b.name));
}

/** Undefined when the device did not say which version it runs. */
function namesRequests(version: unknown): boolean | undefined {
  const parts = typeof version === 'string' ? /^v?(\d+)\.(\d+)\.(\d+)/.exec(version) : null;
  if (!parts) return undefined;
  const differs = LIST_NAMES_REQUESTS.findIndex((wanted, i) => Number(parts[i + 1]) !== wanted);
  return differs < 0 || Number(parts[differs + 1]) > LIST_NAMES_REQUESTS[differs]!;
}
/** Whether activity shows how this thread's last turn ended, and so needs that turn's id. */
function showsEndedTurn(thread: DesktopThread, now = Date.now()) {
  if (running(thread) || thread.status === 'recovering') return false;
  if (thread.status === 'interrupted') return unread(thread) && now - Date.parse(thread.lastTurnCompletedAt ?? thread.updatedAt) < 86_400_000;
  return failed(thread) ? recentFailure(thread, now) : unread(thread);
}
/** Why a listed row's summary is read, by what its device's list says. */
interface SummaryNeed {
  revision: string;
  /** Whatever the device: a request the row lacks, a lost backend, an ended turn's id. */
  always: boolean;
  /** The list names requests and no longer names this row's. */
  named: boolean;
  /** The list does not name requests: only the summary tells. */
  unnamed: boolean;
}
const added = (ids: readonly string[] | undefined, id: string): readonly string[] => ids?.includes(id) ? ids : [...(ids ?? []), id].sort();

/** Account-wide summaries, not another thread-page polling loop. Budgets follow
 * docs/web-live-updates.md: lists 60s, event reads >=2s apart; activity is map-only.
 * Presence is the portal's (the relay's cached view); a device is checked for real
 * only when the reader goes to it (`probeDevice`). */
export class DesktopIndexStore {
  private state: DesktopIndex;
  private listeners = new Set<() => void>();
  private sockets = new Map<string, { socket: WebSocket; heartbeat: SupervisorHeartbeat }>();
  private retries = new Map<string, ReturnType<typeof setTimeout>>();
  private pendingLists = new Map<string, ReturnType<typeof setTimeout>>();
  private detailTimers = new Map<string, ReturnType<typeof setTimeout>>();
  private dirtyDetails = new Set<string>();
  private activityTimers = new Map<string, ReturnType<typeof setTimeout>>();
  private unavailableTimers = new Map<string, ReturnType<typeof setTimeout>>();
  private requests = new Map<string, Promise<void>>();
  private lastList = new Map<string, number>();
  private lastActivity = new Map<string, number>();
  private lastRuntime = new Map<string, number>();
  private lastExtra = new Map<string, number>();
  /** The revision each thread's summary was last read at, and when. */
  private detailAt = new Map<string, { revision: string; at: number }>();
  /** Rows of a device's last lists whose summary may be needed, and the version read that decides it. */
  private hydration = new Map<string, { rows: Map<string, SummaryNeed>; version: Promise<void> }>();
  /** Whether a device's list names pending requests; absent while unknown. */
  private listNames = new Map<string, boolean>();
  private dirtyActivity = new Set<string>();
  private details = new Map<string, { detail: ThreadDetailDto; at: number }>();
  private detailRequests = new Map<string, Promise<ThreadDetailDto>>();
  private controllers = new Set<AbortController>();
  private timers: ReturnType<typeof setInterval>[] = [];
  private persistence = Promise.resolve();
  private persistTimer?: ReturnType<typeof setTimeout>;
  private pulseTimer?: ReturnType<typeof setTimeout>;
  private generation = 0;
  /** When each row last changed by an event or an action, counted in `changes`.
   * A read answers with the device's state unless the row changed after the read
   * began. Comparing `updatedAt` instead kept a wrong row for good: an event can
   * be later than the stored row it belongs to, and a device's clock can go back. */
  private changed = new Map<string, number>();
  private changes = 0;
  private stopped = false;
  private mapVisible = false;
  private focused = new Map<symbol, ReadonlySet<string>>();
  private lingers = new Map<string, ReturnType<typeof setTimeout>>();
  private syncTimer: ReturnType<typeof setTimeout> | undefined;
  private readonly liveDevices: LiveDevices;
  constructor(readonly accountId: string, private io: DesktopDataAdapter = adapter, options: { liveDevices?: LiveDevices } = {}) {
    this.liveDevices = options.liveDevices ?? 'account';
    this.state = { accountId, devices: [], workspaces: [], threads: [], activity: {}, extras: {}, hydrated: false, refreshing: false, error: null, pulseKeys: [], syncedDeviceIds: [], listedDeviceIds: [], listReads: {}, recentThreadKeys: [] };
  }
  getSnapshot = () => this.state;
  subscribe = (listener: () => void) => { this.listeners.add(listener); return () => { this.listeners.delete(listener); }; };
  private publish(patch: Partial<DesktopIndex>) {
    if (this.stopped || Object.entries(patch).every(([key, value]) => this.state[key as keyof DesktopIndex] === value)) return;
    this.state = { ...this.state, ...patch }; this.listeners.forEach(listener => listener());
    clearTimeout(this.persistTimer);
    this.persistTimer = setTimeout(() => { const snapshot = this.state; this.persistence = this.persistence.then(() => writeIndex(snapshot)); }, 150);
  }
  private online(id: string) { return this.state.devices.some(device => device.id === id && device.connected); }
  /** Whether a page needs this device's events now (see `LiveDevices`). */
  private live(id: string) { return this.liveDevices === 'account' || this.mapVisible || [...this.focused.values()].some(ids => ids.has(id)); }
  /** Declares devices a page shows live; returns its release. Sockets open for them
   *  at once; a socket no page needs closes after a short linger. */
  focusDevices = (ids: Iterable<string>): (() => void) => {
    const key = Symbol('focus'); this.focused.set(key, new Set(ids)); this.scheduleSync();
    return () => { if (this.focused.delete(key)) this.scheduleSync(); };
  };
  /** Batches the focus changes of one render (a release and the next declaration). */
  private scheduleSync() { if (!this.stopped) this.syncTimer ??= setTimeout(() => { this.syncTimer = undefined; this.syncSockets(); }, 0); }
  private syncSockets() {
    if (this.stopped) return;
    for (const id of this.sockets.keys()) {
      if (this.live(id)) { clearTimeout(this.lingers.get(id)); this.lingers.delete(id); continue; }
      if (!this.lingers.has(id)) this.lingers.set(id, setTimeout(() => {
        this.lingers.delete(id);
        if (this.live(id)) return;
        const entry = this.sockets.get(id); this.sockets.delete(id); entry?.socket.close();
      }, SOCKET_LINGER_MS));
    }
    for (const device of this.state.devices) if (device.connected && this.live(device.id)) this.connect(device.id);
  }
  /** `listReads` with these devices awaiting their list, failed, or (null) settled. */
  private listReads(ids: Iterable<string>, read: DeviceListRead | null): Readonly<Record<string, DeviceListRead>> {
    const previous = this.state.listReads ?? {}, next = { ...previous };
    let changed = false;
    for (const id of ids) {
      const old = previous[id];
      if (read ? old?.state === read.state && (old as { error?: string | null }).error === (read as { error?: string | null }).error : !old) continue;
      changed = true;
      if (read) next[id] = read; else delete next[id];
    }
    return changed ? next : previous;
  }
  /** The reader asks for a device whose list failed, or that is offline: it shows as
   * loading at once. An online device is read without waiting for the presence check. */
  retryDevice = async (deviceId: string): Promise<void> => {
    if (this.stopped || !this.state.devices.some(row => row.id === deviceId)) return;
    if (this.online(deviceId)) { this.publish({ listReads: this.listReads([deviceId], { state: 'loading' }) }); void this.refreshDevice(deviceId); }
    // Coming back online starts the read itself.
    await this.probeDevice(deviceId);
  };
  /**
   * One real check of a device the reader went to (selected, opened, refreshed);
   * everything else reads the relay's cached presence from the portal. The relay
   * runs at most one check per device every 10 s and answers others from its cache.
   */
  probeDevice = (deviceId: string): Promise<boolean> => {
    const device = this.state.devices.find(row => row.id === deviceId);
    if (this.stopped || !device || device.missingFromPortal) return Promise.resolve(Boolean(device?.connected));
    const generation = this.generation;
    return this.withSignal(signal => this.io.probe(deviceId, signal)).then(result => {
      if (this.stopped || generation !== this.generation) return result.connected;
      const wasOnline = this.online(deviceId);
      this.publish({ devices: mergeRows(this.state.devices, this.state.devices.map(row => row.id === deviceId ? { ...row, connected: result.connected } : row), row => row.id),
        ...(result.connected && !wasOnline ? { listReads: this.listReads([deviceId], { state: 'loading' }) } : {}) });
      if (result.connected && !wasOnline) { this.connect(deviceId); void this.refreshDevice(deviceId); }
      if (!result.connected) { this.markUnavailable(deviceId); const entry = this.sockets.get(deviceId); this.sockets.delete(deviceId); entry?.socket.close(); }
      return result.connected;
    }, () => this.online(deviceId));
  };
  async hydrate() {
    const cached = await readIndex(this.accountId);
    if (this.stopped) return;
    if (cached?.accountId === this.accountId) this.state = { ...this.state, ...cached, refreshing: false, error: null, pulseKeys: [], hydrated: true, syncedDeviceIds: [], listedDeviceIds: [], listReads: {},
      recentThreadKeys: cached.recentThreadKeys ?? [...cached.threads].filter(thread => thread.lastViewedAt).sort((a, b) => b.lastViewedAt!.localeCompare(a.lastViewedAt!)).slice(0, 10).map(thread => thread.key) };
    else this.state = { ...this.state, hydrated: true };
  }
  start() {
    this.stopped = false; void this.refresh(false);
    this.timers.push(setInterval(() => { if (visible()) void this.refreshPortal().catch(() => undefined); }, 30_000));
    this.timers.push(setInterval(() => {
      if (!visible()) return;
      this.state.devices.filter(device => device.connected).forEach(device => { void this.refreshDevice(device.id); });
    }, 60_000));
    this.timers.push(setInterval(() => {
      if (!visible() || !this.mapVisible) return;
      for (const device of this.state.devices.filter(device => device.connected)) {
        if (Date.now() - (this.lastActivity.get(device.id) ?? 0) >= 60_000) void this.refreshActivity(device.id);
        if (Date.now() - (this.lastExtra.get(device.id) ?? 0) >= EXTRAS_MS) void this.refreshExtras(device.id);
      }
    }, 5000));
    // Each ping costs the device a few database reads; a socket's events, not
    // its pings, carry the updates, so a slow keepalive is enough.
    this.timers.push(setInterval(() => {
      if (!visible()) return;
      for (const { socket, heartbeat } of this.sockets.values()) if (socket.readyState === WebSocket.OPEN) {
        if (heartbeat.timedOut(Date.now())) socket.close();
        else { try { socket.send(JSON.stringify({ type: 'supervisor.ping', nonce: String(Date.now()) })); } catch { socket.close(); } }
      }
    }, INDEX_PING_MS));
    document.addEventListener('visibilitychange', this.visibilityChanged);
    window.addEventListener('pockymoe-rendering-change', this.visibilityChanged);
    window.addEventListener('pockymoe-account-logout', this.logout);
  }
  stop() {
    this.stopped = true; this.generation++;
    this.timers.forEach(clearInterval); this.timers = [];
    this.retries.forEach(clearTimeout); this.retries.clear();
    this.pendingLists.forEach(clearTimeout); this.pendingLists.clear();
    this.activityTimers.forEach(clearTimeout); this.activityTimers.clear();
    this.unavailableTimers.forEach(clearTimeout); this.unavailableTimers.clear();
    this.detailTimers.forEach(clearTimeout); this.detailTimers.clear();
    this.lingers.forEach(clearTimeout); this.lingers.clear();
    this.hydration.clear(); this.listNames.clear();
    clearTimeout(this.persistTimer); clearTimeout(this.pulseTimer); clearTimeout(this.syncTimer); this.syncTimer = undefined;
    this.sockets.forEach(({ socket }) => socket.close()); this.sockets.clear();
    this.controllers.forEach(controller => controller.abort()); this.controllers.clear();
    document.removeEventListener('visibilitychange', this.visibilityChanged);
    window.removeEventListener('pockymoe-rendering-change', this.visibilityChanged);
    window.removeEventListener('pockymoe-account-logout', this.logout);
  }
  logout = () => {
    this.publish({ devices: [], sharedDevices: [], projectDevices: [], orgDevices: [], workspaces: [], threads: [], activity: {}, extras: {}, pulseKeys: [], syncedDeviceIds: [], listedDeviceIds: [], listReads: {}, recentThreadKeys: [] });
    this.stop(); this.details.clear(); this.detailRequests.clear();
    void this.persistence.then(() => clearIndex(this.accountId));
  };
  private visibilityChanged = () => {
    if (!visible()) return;
    this.sockets.forEach(({ heartbeat }) => heartbeat.probe(Date.now()));
    const old = this.state.devices.filter(device => device.connected && device.cachedAt && Date.now() - Date.parse(device.cachedAt) > LIST_FRESH_MS && this.state.listReads?.[device.id]?.state !== 'error');
    if (old.length) this.publish({ listReads: this.listReads(old.map(device => device.id), { state: 'loading' }) });
    void this.refresh(false);
    if (this.mapVisible) this.refreshVisibleActivity();
    for (const key of this.dirtyDetails) { const row = this.state.threads.find(thread => thread.key === key); if (row) this.scheduleDetail(row.deviceId, row.id); }
  };
  setMapVisible = (value: boolean) => {
    if (this.mapVisible === value) return;
    this.mapVisible = value; this.scheduleSync();
    if (value && visible()) this.refreshVisibleActivity();
    if (!value) { this.publish({ pulseKeys: [] }); this.activityTimers.forEach(clearTimeout); this.activityTimers.clear(); }
  };
  private refreshVisibleActivity() {
    for (const device of this.state.devices.filter(device => device.connected)) {
      if (this.dirtyActivity.has(device.id) || Date.now() - (this.lastActivity.get(device.id) ?? 0) >= 60_000) void this.refreshActivity(device.id);
      if (Date.now() - (this.lastExtra.get(device.id) ?? 0) >= EXTRAS_MS) void this.refreshExtras(device.id);
    }
  }
  async refresh(interactive = true) {
    this.publish({ refreshing: true });
    try {
      await this.refreshPortal();
      await Promise.allSettled(this.state.devices.filter(device => device.connected).map(device => this.refreshDevice(device.id)));
      if (interactive) this.publish({ error: null });
    } catch (error) { if (interactive || !this.state.devices.length) this.publish({ error: error instanceof Error ? error.message : String(error) }); }
    finally { this.publish({ refreshing: false }); }
  }
  private async refreshPortal() {
    if (this.stopped || !visible()) return;
    const generation = this.generation;
    const portal = await this.io.portal();
    if (this.stopped || generation !== this.generation) return;
    const old = new Map(this.state.devices.map(device => [device.id, device]));
    const devices = portal.devices.filter(device => device.ownerUserId === this.accountId).map(({ id, name, connected, lastSeenAt, sandbox }): DesktopDevice => ({ ...old.get(id), id, name, connected, lastSeenAt, sandbox: sandbox ?? null, missingFromPortal: false }));
    const present = new Set(devices.map(device => device.id));
    // The account no longer lists a device: it was removed, here or in another
    // browser. One poll may still be a list read during a reconnect, so the
    // device stays (offline) until the next poll confirms it; then it goes with
    // its workspaces and threads, however long it had been offline.
    for (const device of old.values()) if (!present.has(device.id) && !device.missingFromPortal) devices.push({ ...device, connected: false, missingFromPortal: true });
    const ids = new Set(devices.map(device => device.id));
    const gone = new Set([...old.keys()].filter(id => !ids.has(id)));
    gone.forEach(id => this.releaseDevice(id));
    // A device that came back shows its cached rows as such until its list is read.
    const back = devices.filter(device => device.connected && old.has(device.id) && !old.get(device.id)!.connected).map(device => device.id);
    if (back.length) this.publish({ listReads: this.listReads(back, { state: 'loading' }) });
    this.publish({ error: null, ...(gone.size ? this.without(gone) : {}), devices: mergeRows(this.state.devices, devices, row => row.id), sharedDevices: mergeRows(this.state.sharedDevices ?? [], sharedDevices(portal, this.accountId, ids), row => row.id),
      projectDevices: mergeRows(this.state.projectDevices ?? [], portal.projectDevices ?? [], row => row.attachmentId),
      orgDevices: mergeRows(this.state.orgDevices ?? [], portal.orgDevices ?? [], row => row.orgDeviceId) });
    // `connected` is the relay's cached presence (a connected tunnel that sent a
    // frame within 15 s): no device is asked here. Offline entries keep their
    // cached summaries.
    for (const [id, { socket }] of this.sockets) if (!this.online(id)) { this.sockets.delete(id); socket.close(); }
    for (const device of devices) {
      if (!device.connected) this.markUnavailable(device.id);
      if (device.connected) {
        this.connect(device.id);
        if (!old.has(device.id) || !old.get(device.id)?.connected) void this.refreshDevice(device.id);
      }
    }
    if (this.mapVisible) this.refreshVisibleActivity();
  }
  /** Stops what the store keeps running for a device that left the account. */
  private releaseDevice(deviceId: string) {
    clearTimeout(this.unavailableTimers.get(deviceId)); this.unavailableTimers.delete(deviceId);
    clearTimeout(this.lingers.get(deviceId)); this.lingers.delete(deviceId);
    clearTimeout(this.pendingLists.get(deviceId)); this.pendingLists.delete(deviceId);
    clearTimeout(this.activityTimers.get(deviceId)); this.activityTimers.delete(deviceId);
    clearTimeout(this.retries.get(deviceId)); this.retries.delete(deviceId);
    for (const times of [this.lastList, this.lastActivity, this.lastRuntime, this.lastExtra]) times.delete(deviceId);
    this.dirtyActivity.delete(deviceId); this.listNames.delete(deviceId); this.hydration.delete(deviceId);
    this.forgetThreads(deviceId, new Set());
    const entry = this.sockets.get(deviceId); this.sockets.delete(deviceId); entry?.socket.close();
  }
  /** Drops what the store remembers about a device's threads it no longer lists. */
  private forgetThreads(deviceId: string, listed: ReadonlySet<string>) {
    const prefix = entityKey(deviceId, '');
    for (const keys of [this.changed, this.detailAt, this.dirtyDetails, this.details]) for (const key of keys.keys()) if (key.startsWith(prefix) && !listed.has(key)) keys.delete(key);
    for (const [key, timer] of this.detailTimers) if (key.startsWith(prefix) && !listed.has(key)) { clearTimeout(timer); this.detailTimers.delete(key); }
  }
  /** The index without these devices and everything read from them. */
  private without(gone: ReadonlySet<string>): Partial<DesktopIndex> {
    const keep = <T>(rows: Readonly<Record<string, T>>) => Object.fromEntries(Object.entries(rows).filter(([id]) => !gone.has(id)));
    return { devices: this.state.devices.filter(row => !gone.has(row.id)), threads: this.state.threads.filter(row => !gone.has(row.deviceId)),
      workspaces: this.state.workspaces.filter(row => !gone.has(row.deviceId)), activity: keep(this.state.activity), extras: keep(this.state.extras), listReads: keep(this.state.listReads ?? {}),
      syncedDeviceIds: (this.state.syncedDeviceIds ?? []).filter(id => !gone.has(id)), listedDeviceIds: (this.state.listedDeviceIds ?? []).filter(id => !gone.has(id)) };
  }
  /** The reader removed this device from the account: it leaves every list now,
      not at the next poll. */
  forgetDevice = (deviceId: string) => {
    if (!this.state.devices.some(row => row.id === deviceId)) return;
    this.releaseDevice(deviceId);
    this.publish(this.without(new Set([deviceId])));
  };
  private withSignal<T>(read: (signal: AbortSignal) => Promise<T>, limitMs = 15_000): Promise<T> {
    const controller = new AbortController(); this.controllers.add(controller);
    const timeout = setTimeout(() => controller.abort(), limitMs);
    return read(controller.signal).finally(() => { clearTimeout(timeout); this.controllers.delete(controller); });
  }
  private markUnavailable(deviceId: string) {
    const device = this.state.devices.find(row => row.id === deviceId);
    if (!device || this.stopped) return;
    this.listNames.delete(deviceId);
    if (!device.connected) this.publish({ listReads: this.listReads([deviceId], null) });
    const unavailableSince = device.unavailableSince ?? new Date().toISOString();
    if (!device.unavailableSince) this.publish({ devices: mergeRows(this.state.devices, this.state.devices.map(row => row.id === deviceId ? { ...row, unavailableSince } : row), row => row.id) });
    if (this.unavailableTimers.has(deviceId) || device.activityStale) return;
    const delay = Math.max(0, 60_001 - (Date.now() - Date.parse(unavailableSince)));
    this.unavailableTimers.set(deviceId, setTimeout(() => {
      this.unavailableTimers.delete(deviceId);
      const current = this.state.devices.find(row => row.id === deviceId);
      if (this.stopped || !current?.unavailableSince) return;
      if (current.missingFromPortal) { this.releaseDevice(deviceId); this.publish(this.without(new Set([deviceId]))); }
      else this.publish({ devices: mergeRows(this.state.devices, this.state.devices.map(row => row.id === deviceId ? { ...row, activityStale: true } : row), row => row.id) });
    }, delay));
  }
  /** Reads a device's lists, then the summaries those rows still need. Only the
   * lists hold up the next list read, so a thread that appears meanwhile is listed. */
  refreshDevice = async (deviceId: string): Promise<void> => {
    const generation = this.generation;
    await this.single(`list:${deviceId}`, () => this.readLists(deviceId));
    while (!this.stopped && generation === this.generation && visible() && this.hydration.has(deviceId)) await this.single(`summaries:${deviceId}`, () => this.readSummaries(deviceId));
    await this.requests.get(`workspaces:${deviceId}`);
  };
  private async readLists(deviceId: string) {
    if (this.stopped || !visible() || !this.online(deviceId)) return;
    const generation = this.generation, since = this.changes; this.lastList.set(deviceId, Date.now());
    const version = this.readVersion(deviceId);
    const workspaces = this.readWorkspaces(deviceId);
    const [threadResult] = await this.withSignal(signal => Promise.allSettled([
      this.io.get<ThreadDto[]>(deviceId, 'api/threads?includeAgentThreads=true', { signal, cache: 'no-store' }).catch(error => {
        const status = (error as { statusCode?: number } | null)?.statusCode;
        if (status !== 400 && status !== 404) throw error;
        return this.io.get<ThreadDto[]>(deviceId, 'api/threads', { signal, cache: 'no-store' });
      }),
    ]));
    // Threads do not wait for a slow workspace list while their workspaces have names, old
    // ones included; a device read for the first time gives the names a moment.
    if (threadResult.status === 'fulfilled' && Array.isArray(threadResult.value)) {
      const named = new Set(this.state.workspaces.filter(row => row.deviceId === deviceId).map(row => row.id));
      if (threadResult.value.some(row => !named.has(row.workspaceId))) await waitForNames(workspaces);
    }
    if (this.stopped || generation !== this.generation || !this.state.devices.some(row => row.id === deviceId)) return;
    if (threadResult.status !== 'fulfilled' || !Array.isArray(threadResult.value)) {
      this.markUnavailable(deviceId);
      if (this.online(deviceId)) this.publish({ listReads: this.listReads([deviceId], { state: 'error', error: threadResult.status === 'rejected' ? readFailure(threadResult.reason) : null }) });
      return;
    }
    const threads = threadResult.value;
    const previous = new Map(this.state.threads.map(row => [row.key, row]));
    const next = threads.map(row => {
      const old = previous.get(entityKey(deviceId, row.id));
      return old && this.changedSince(old.key, since) ? old : summarizeThread(deviceId, row, old);
    });
    this.publish({
      threads: mergeRows(this.state.threads, [...this.state.threads.filter(row => row.deviceId !== deviceId), ...next], row => row.key),
      devices: mergeRows(this.state.devices, this.state.devices.map(row => {
        if (row.id !== deviceId) return row;
        const available = { ...row }; delete available.unavailableSince; delete available.activityStale;
        return { ...available, cachedAt: new Date().toISOString() };
      }), row => row.id),
      listedDeviceIds: added(this.state.listedDeviceIds, deviceId),
      listReads: this.listReads([deviceId], null),
    });
    clearTimeout(this.unavailableTimers.get(deviceId)); this.unavailableTimers.delete(deviceId);
    this.forgetThreads(deviceId, new Set(next.map(row => row.key)));
    if (threads.some(row => row.pendingRequest)) this.listNames.set(deviceId, true);
    const rows = this.hydration.get(deviceId)?.rows ?? new Map<string, SummaryNeed>();
    const needs = next.flatMap((row, i) => {
      const need = row.closedAt ? null : this.summaryNeed(row, threads[i]!, previous.get(row.key));
      return need ? [{ row, need }] : [];
    });
    // Threads that can wait for a person come first.
    const waits = (row: DesktopThread) => Number(running(row) || row.requests.length > 0 || Boolean(row.pendingRequest));
    for (const { row, need } of needs.sort((a, b) => waits(b.row) - waits(a.row))) {
      const queued = rows.get(row.id);
      rows.set(row.id, queued ? { revision: need.revision, always: need.always || queued.always, named: need.named, unnamed: need.unnamed || queued.unnamed } : need);
    }
    this.hydration.set(deviceId, { rows, version });
  }
  /** Names the device's workspaces. A failed read keeps the names there are. */
  private readWorkspaces(deviceId: string): Promise<void> {
    const key = `workspaces:${deviceId}`;
    const read = () => this.single(key, async () => {
      if (this.stopped || !this.online(deviceId)) return;
      const generation = this.generation;
      const rows = await this.withSignal(signal => this.io.get<WorkspaceDto[]>(deviceId, 'api/workspaces', { signal, cache: 'no-store' }));
      if (this.stopped || generation !== this.generation || !Array.isArray(rows) || !this.state.devices.some(row => row.id === deviceId)) return;
      this.publish({ workspaces: mergeRows(this.state.workspaces, [...this.state.workspaces.filter(row => row.deviceId !== deviceId), ...rows.map(row => ({ ...row, key: entityKey(deviceId, row.id), deviceId }))], row => row.key),
        devices: mergeRows(this.state.devices, this.state.devices.map(row => row.id === deviceId ? { ...row, workspacesListed: true } : row), row => row.id) });
    });
    // A slow read of an earlier list may miss a workspace this list has threads in: read once more after it.
    const pending = this.requests.get(key);
    return pending ? pending.then(read) : read();
  }
  /** What the list leaves open about a row; null when nothing. */
  private summaryNeed(row: DesktopThread, listed: ThreadDto, old: DesktopThread | undefined): SummaryNeed | null {
    const read = this.detailAt.get(row.key), asks = listed.pendingRequest;
    // An event newer than this list kept the row as it was; the next list tells its revision.
    const fresh = read !== undefined && (row === old || read.revision === listed.updatedAt);
    const unknownRequest = Boolean(asks && (asks.count !== row.requests.length || (asks.id && !row.requests.some(request => request.id === asks.id))));
    const unknownTurn = !fresh && showsEndedTurn(row) && (!row.lastTurnId || old?.lastTurnCompletedAt !== row.lastTurnCompletedAt);
    const need = { revision: listed.updatedAt, always: unknownRequest || unknownTurn || (!fresh && row.status === 'recovering'),
      named: !asks && row.requests.length > 0,
      unnamed: !fresh || ((running(row) || row.requests.length > 0) && Date.now() - read.at >= REQUEST_RECHECK_MS) };
    return need.always || need.named || need.unnamed ? need : null;
  }
  /** Learns once per connection whether the device's list names pending requests. */
  private readVersion(deviceId: string): Promise<void> {
    if (this.listNames.has(deviceId)) return Promise.resolve();
    return this.single(`version:${deviceId}`, async () => {
      const generation = this.generation;
      const health = await this.withSignal(signal => this.io.get<{ runningVersion?: string }>(deviceId, 'healthz', { signal, cache: 'no-store' }), VERSION_TIMEOUT_MS);
      const names = namesRequests(health?.runningVersion);
      if (names !== undefined && !this.stopped && generation === this.generation && this.online(deviceId)) this.listNames.set(deviceId, names);
    });
  }
  /** Reads the summaries the last lists left open, at most six at a time. An
   * unknown or older device is asked about every open thread whose revision is
   * new; the device counts as synced once all were asked. */
  private async readSummaries(deviceId: string) {
    const generation = this.generation;
    const active = () => !this.stopped && generation === this.generation && visible();
    const queue = this.hydration.get(deviceId)!;
    await queue.version;
    const next = () => {
      for (const [id, need] of queue.rows) {
        queue.rows.delete(id);
        // Read since it was queued, by a summary already under way.
        const read = this.detailAt.get(entityKey(deviceId, id)), done = read?.revision === need.revision && Date.now() - read.at < REQUEST_RECHECK_MS;
        if (need.always || (this.listNames.get(deviceId) ? need.named : need.unnamed && !done)) return { id, revision: need.revision };
      }
      return null;
    };
    await Promise.all(Array.from({ length: 6 }, async () => {
      for (let row = active() ? next() : null; row; row = active() ? next() : null) {
        try { await this.loadDetail(deviceId, row.id, true, row.revision); } catch { /* Keeps the cached request; the next list asks again. */ }
      }
    }));
    // Hidden meanwhile: the rest waits for the return to the page. Listed again meanwhile: the caller goes on.
    if (!active() || queue.rows.size || this.hydration.get(deviceId)?.rows !== queue.rows) return;
    this.hydration.delete(deviceId);
    this.publish({ syncedDeviceIds: added(this.state.syncedDeviceIds, deviceId) });
  }
  refreshActivity = (deviceId: string, allowOffMap = false): Promise<void> => this.single(`activity:${deviceId}`, async () => {
    if ((!this.mapVisible && !allowOffMap) || !visible() || !this.online(deviceId) || this.stopped) return;
    const generation = this.generation; this.lastActivity.set(deviceId, Date.now()); this.dirtyActivity.delete(deviceId);
    this.extra(deviceId, { syncing: true });
    try {
      const activity = await this.withSignal(signal => this.io.get<ThreadActivityResponseDto>(deviceId, 'api/thread-activity?hours=24', { signal, cache: 'no-store' }));
      if (this.stopped || generation !== this.generation || !Array.isArray(activity.threads)) return;
      const previous = this.state.activity[deviceId];
      const [stable] = mergeRows(previous ? [previous] : [], [activity], () => deviceId);
      if (stable !== previous) this.publish({ activity: { ...this.state.activity, [deviceId]: stable! } });
      if (this.mapVisible) void this.withSignal(signal => this.io.get<{ totals?: { costUsd?: number | null } }>(deviceId, `api/stats/summary?range=today&tz=${encodeURIComponent(Intl.DateTimeFormat().resolvedOptions().timeZone)}`, { signal, cache: 'no-store' })).then(summary => {
        if (generation === this.generation && !this.stopped && typeof summary.totals?.costUsd === 'number') this.extra(deviceId, { todayCostUsd: summary.totals.costUsd });
      }).catch(() => undefined);
    } catch { /* Older Supervisors may not support activity; cached values remain. */ }
    finally { if (generation === this.generation) this.extra(deviceId, { syncing: false }); }
  });
  refreshExtras = (deviceId: string): Promise<void> => this.single(`extras:${deviceId}`, async () => {
    if (!this.mapVisible || !visible() || !this.online(deviceId) || this.stopped) return;
    const generation = this.generation; const started = performance.now(); this.lastExtra.set(deviceId, Date.now());
    await Promise.allSettled([
      this.withSignal(signal => this.io.get<DeviceMetricsDto>(deviceId, 'api/device/metrics', { signal, cache: 'no-store' })).then(metrics => { if (generation === this.generation && !this.stopped) this.extra(deviceId, { metrics, latencyMs: Math.round(performance.now() - started) }); }),
      ...(Date.now() - (this.lastRuntime.get(deviceId) ?? 0) < 60_000 ? [] : [this.withSignal(signal => this.io.get<{ runningVersion?: string; latestVersion?: string }>(deviceId, 'api/management/supervisor', { signal, cache: 'no-store' }), 60_000).then(runtime => {
        if (generation !== this.generation || this.stopped) return;
        this.lastRuntime.set(deviceId, Date.now());
        this.extra(deviceId, { ...(runtime.runningVersion ? { runtimeVersion: runtime.runningVersion } : {}), ...(runtime.latestVersion ? { latestVersion: runtime.latestVersion, updateAvailable: runtime.latestVersion !== runtime.runningVersion } : {}) });
      })]),
    ]);
  });
  private extra(deviceId: string, patch: Partial<DesktopExtra>) {
    const next = { ...this.state.extras[deviceId], ...patch };
    const [stable] = mergeRows(this.state.extras[deviceId] ? [this.state.extras[deviceId]!] : [], [next], () => deviceId);
    if (stable !== this.state.extras[deviceId]) this.publish({ extras: { ...this.state.extras, [deviceId]: stable! } });
  }
  private single(key: string, task: () => Promise<void>): Promise<void> {
    const pending = this.requests.get(key); if (pending) return pending;
    const promise = task().catch(() => undefined).finally(() => { this.requests.delete(key); });
    this.requests.set(key, promise); return promise;
  }
  private changedSince(key: string, since: number) { return (this.changed.get(key) ?? 0) > since; }
  private updateThread(key: string, update: (thread: DesktopThread) => DesktopThread) {
    this.publish({ threads: mergeRows(this.state.threads, this.state.threads.map(row => row.key === key ? update(row) : row), row => row.key) });
  }
  rememberThread = (key: string) => {
    const keys = [key, ...(this.state.recentThreadKeys ?? []).filter(value => value !== key)].slice(0, 10);
    const previous = this.state.recentThreadKeys ?? [];
    if (keys.length !== previous.length || keys.some((value, i) => value !== previous[i])) this.publish({ recentThreadKeys: keys });
  };
  markRead = (key: string) => { this.rememberThread(key); this.updateThread(key, row => ({ ...row, lastViewedAt: new Date().toISOString() })); };
  patchThread = (deviceId: string, thread: ThreadDto) => { const key = entityKey(deviceId, thread.id); this.changed.set(key, ++this.changes); this.updateThread(key, row => summarizeThread(deviceId, thread, row)); };
  /** `since`: `changes` when this detail was asked for. */
  acceptDetail(deviceId: string, detail: ThreadDetailDto, requestsAtStart?: DesktopThread['requests'], since?: number) {
    const key = entityKey(deviceId, detail.thread.id);
    const fresh = since !== undefined && !this.changedSince(key, since);
    this.updateThread(key, row => ({ ...(fresh || detail.thread.updatedAt >= row.updatedAt ? summarizeThread(deviceId, detail.thread, row) : row),
      lastTurnId: detail.turns.at(-1)?.id ?? row.lastTurnId,
      requests: requestsAtStart === undefined || row.requests === requestsAtStart ? detail.pendingRequests.map(summarizeRequest) : row.requests,
    }));
  }
  async loadDetail(deviceId: string, threadId: string, force = false, revision?: string): Promise<ThreadDetailDto> {
    const key = entityKey(deviceId, threadId), pending = this.detailRequests.get(key); if (pending) return pending;
    const cached = this.details.get(key); if (!force && cached && Date.now() - cached.at < 15_000) return cached.detail;
    const generation = this.generation, since = this.changes, requestState = this.state.threads.find(row => row.key === key)?.requests;
    const task = this.withSignal(signal => this.io.get<ThreadDetailDto>(deviceId, `api/threads/${encodeURIComponent(threadId)}?view=summary&limit=1&compact=1`, { signal, cache: 'no-store' })).then(detail => {
      if (generation !== this.generation || this.stopped) return detail;
      this.details.delete(key); this.details.set(key, { detail, at: Date.now() });
      while (this.details.size > 8) this.details.delete(this.details.keys().next().value!);
      const row = this.state.threads.find(thread => thread.key === key);
      // A request event during this read wins over it, but may leave other
      // requests of the answer out: read once more.
      if (row && requestState !== undefined && row.requests !== requestState) { this.detailAt.delete(key); this.scheduleDetail(deviceId, threadId); }
      else if (row) this.detailAt.set(key, { revision: revision ?? detail.thread.updatedAt, at: Date.now() });
      this.acceptDetail(deviceId, detail, requestState, since); return detail;
    }).finally(() => this.detailRequests.delete(key));
    this.detailRequests.set(key, task); return task;
  }
  /** Decisions bypass the index's compact/in-flight summary cache so the action
   * is validated against this device's current, complete request definition. */
  async loadRequestDetail(deviceId: string, threadId: string): Promise<ThreadDetailDto> {
    const generation = this.generation;
    const detail = await this.withSignal(signal => this.io.get<ThreadDetailDto>(deviceId, `api/threads/${encodeURIComponent(threadId)}?view=full&limit=1`, { signal, cache: 'no-store' }));
    if (generation === this.generation && !this.stopped) this.acceptDetail(deviceId, detail);
    return detail;
  }
  private scheduleList(deviceId: string) {
    if (this.pendingLists.has(deviceId)) return;
    const delay = Math.max(0, 2000 - (Date.now() - (this.lastList.get(deviceId) ?? 0)));
    this.pendingLists.set(deviceId, setTimeout(() => {
      this.pendingLists.delete(deviceId);
      // A read already under way may have missed what asked for this one.
      void (this.requests.get(`list:${deviceId}`) ?? Promise.resolve()).then(() => this.refreshDevice(deviceId));
    }, delay));
  }
  private scheduleDetail(deviceId: string, threadId: string) {
    const key = entityKey(deviceId, threadId); this.dirtyDetails.add(key);
    clearTimeout(this.detailTimers.get(key));
    if (!visible()) return;
    this.detailTimers.set(key, setTimeout(() => {
      this.detailTimers.delete(key); if (!visible() || this.stopped) return;
      this.dirtyDetails.delete(key); void this.loadDetail(deviceId, threadId, true).catch(() => undefined);
    }, 2000));
  }
  applyEvent(deviceId: string, event: ThreadEventEnvelope) {
    if (!isIndexEvent(event.type) || this.stopped) return;
    const key = entityKey(deviceId, event.threadId);
    if (!this.state.threads.some(row => row.key === key)) { this.scheduleList(deviceId); return; }
    // Older than the row: a late event, or a device whose clock went back. Reading
    // the list tells which.
    if (this.state.threads.find(row => row.key === key)!.updatedAt > event.timestamp) { this.scheduleList(deviceId); return; }
    this.changed.set(key, ++this.changes);
    this.updateThread(key, row => {
      switch (event.type) {
        case 'thread.updated': {
          const status = event.payload.status;
          const allowed = ['running', 'recovering', 'idle', 'interrupted', 'failed', 'not_loaded', 'system_error'];
          const nextStatus = status && allowed.includes(status) ? status as DesktopThread['status'] : row.status;
          const terminal = nextStatus === 'idle' || nextStatus === 'interrupted' || nextStatus === 'failed' || nextStatus === 'system_error';
          return { ...row, title: event.payload.title ?? row.title, status: nextStatus,
            ...(terminal ? { activeTurnId: null, lastTurnCompletedAt: event.timestamp } : {}),
            ...(typeof event.payload.turnId === 'string' ? { lastTurnId: event.payload.turnId } : {}),
            closedAt: event.payload.reason === 'closed' ? event.timestamp : row.closedAt ?? null,
            updatedAt: event.payload.reason ? row.updatedAt : event.timestamp };
        }
        case 'thread.turn.started': return { ...row, resultSummary: null, status: 'running', activeTurnId: event.payload.turnId, lastTurnId: event.payload.turnId, lastTurnStartedAt: event.timestamp, closedAt: null, updatedAt: event.timestamp };
        case 'thread.turn.completed': {
          const status = event.payload.status;
          return { ...row, status: status === 'recovering' || status === 'failed' || status === 'interrupted' ? status : 'idle',
            activeTurnId: null, lastTurnId: event.payload.turnId, updatedAt: event.timestamp,
            lastTurnCompletedAt: status === 'recovering' ? row.lastTurnCompletedAt : event.timestamp };
        }
        case 'thread.turn.failed': return { ...row, status: event.payload.willRetry ? 'running' : 'failed', activeTurnId: event.payload.willRetry ? row.activeTurnId : null, lastTurnId: event.payload.turnId, lastTurnCompletedAt: event.payload.willRetry ? row.lastTurnCompletedAt : event.timestamp, resultSummary: plainSummary(event.payload.error), updatedAt: event.timestamp };
        case 'thread.request.created': return { ...row, requests: [...row.requests.filter(request => request.id !== event.payload.request.id), summarizeRequest(event.payload.request)] };
        case 'thread.request.resolved': return { ...row, pendingRequest: null,
          requests: row.requests.some(request => request.id === event.payload.requestId) ? row.requests.filter(request => request.id !== event.payload.requestId) : row.requests };
        default: return row;
      }
    });
    if (event.type === 'thread.updated' && event.payload.reason) this.scheduleList(deviceId);
    if (event.type === 'thread.turn.completed' || event.type === 'thread.turn.failed') {
      this.dirtyActivity.add(deviceId);
      this.scheduleDetail(deviceId, event.threadId);
      clearTimeout(this.activityTimers.get(deviceId));
      if (this.mapVisible && visible()) this.activityTimers.set(deviceId, setTimeout(() => { this.activityTimers.delete(deviceId); void this.refreshActivity(deviceId); }, 2000));
    }
    if (this.mapVisible && visible() && ['thread.request.created', 'thread.turn.completed', 'thread.turn.failed'].includes(event.type)) {
      if (this.state.pulseKeys.includes(key)) {
        this.publish({ pulseKeys: this.state.pulseKeys.filter(value => value !== key) });
        requestAnimationFrame(() => { if (!this.stopped && this.mapVisible && visible()) this.publish({ pulseKeys: [...new Set([...this.state.pulseKeys, key])] }); });
      } else this.publish({ pulseKeys: [...this.state.pulseKeys, key] });
      clearTimeout(this.pulseTimer); this.pulseTimer = setTimeout(() => this.publish({ pulseKeys: [] }), 1000);
    }
  }
  private connect(deviceId: string, attempt = 0) {
    if (this.stopped || this.sockets.has(deviceId) || !this.online(deviceId) || !this.live(deviceId)) return;
    const socket = this.io.socket(deviceId, event => { if (isIndexEvent(event.type)) this.applyEvent(deviceId, event); });
    const heartbeat = new SupervisorHeartbeat(INDEX_HEARTBEAT_TIMEOUT_MS); heartbeat.probe(Date.now()); this.sockets.set(deviceId, { socket, heartbeat });
    socket.addEventListener('message', () => heartbeat.receive(Date.now()));
    socket.addEventListener('open', () => { attempt = 0; heartbeat.probe(Date.now()); this.scheduleList(deviceId); });
    socket.addEventListener('close', () => {
      if (this.sockets.get(deviceId)?.socket !== socket) return;
      // It may come back as another version.
      this.sockets.delete(deviceId); this.listNames.delete(deviceId); if (this.stopped || !this.online(deviceId) || !this.live(deviceId)) return;
      const delay = [1000, 2000, 5000, 15000][Math.min(attempt, 3)]!;
      this.retries.set(deviceId, setTimeout(() => { this.retries.delete(deviceId); this.connect(deviceId, attempt + 1); }, delay));
    });
  }
}
