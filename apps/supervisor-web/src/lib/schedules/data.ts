/**
 * Where the Schedules view reads and writes. Every call goes to the device that
 * holds the automation through its own REST API (through the relay in relay
 * mode, `deviceRequest`); the relay stores nothing about automations. Pins
 * follow the account (`/relay/account/preferences`), or this browser in local
 * mode.
 */
import { useCallback, useEffect, useRef, useState } from 'react';
import type {
  AutomationBatchItemResultDto,
  AutomationBatchResultDto,
  AutomationDefinition,
  AutomationDto,
  AutomationPreviewDto,
  AutomationRunDto,
  AutomationRunNowDto,
  DeviceAutomationListDto,
  ThreadDto,
  WorkspaceDto,
} from '@pockymoe/shared';
import { translate } from '@pockymoe/thread-ui/i18n';
import { ApiError, deviceRequest, fetchRelayPortal, relayModeActive, request } from '../api';
import { cacheable, schedulesAttentionStatus, type CachedDevice, type DeviceLoad, type PinnedSchedule, type ScheduleDevice } from './model';

const LOCAL_PINS = 'pockymoe.schedules.pins';
const LAST_SEEN = 'pockymoe.schedules.lastSeen.v1';
/** A device that does not answer within this long counts as failed for now. */
const DEVICE_TIMEOUT_MS = 12_000;
const REFRESH_MS = 30_000;

export const automationPath = (threadId: string, automationId?: string, tail?: string) =>
  `api/threads/${encodeURIComponent(threadId)}/automations${automationId ? `/${encodeURIComponent(automationId)}` : ''}${tail ? `/${tail}` : ''}`;

export function errorText(caught: unknown) {
  return caught instanceof ApiError ? caught.payload.message : caught instanceof Error ? caught.message : translate('schedules.actionFailed');
}

export const BATCH_CONTROL_LIMIT = 200;

export function isBatchUnsupportedError(caught: unknown): boolean {
  return caught instanceof ApiError && caught.statusCode === 404;
}

export function controlAutomation(device: ScheduleDevice, threadId: string, automationId: string, op: 'pause' | 'resume' | 'cancel') {
  return deviceRequest<AutomationDto>(device.id, automationPath(threadId, automationId, op), { method: 'POST' });
}
/** Device-wide owner batch control (`POST /api/automations/{cancel,pause,resume}`), chunked to 200 IDs. */
export async function batchControlAutomations(
  device: ScheduleDevice,
  op: 'pause' | 'resume' | 'cancel',
  ids: string[],
): Promise<AutomationBatchResultDto> {
  if (!ids.length) return { results: [] };
  const merged: AutomationBatchItemResultDto[] = [];
  for (let offset = 0; offset < ids.length; offset += BATCH_CONTROL_LIMIT) {
    const chunk = ids.slice(offset, offset + BATCH_CONTROL_LIMIT);
    const response = await deviceRequest<AutomationBatchResultDto>(
      device.id,
      `api/automations/${op}`,
      { method: 'POST', body: JSON.stringify({ ids: chunk }) },
    );
    merged.push(...(response.results ?? []));
  }
  return { results: merged };
}
export function runAutomationNow(device: ScheduleDevice, threadId: string, automationId: string, clientRequestId: string) {
  return deviceRequest<AutomationRunNowDto>(device.id, automationPath(threadId, automationId, 'run'), { method: 'POST', body: JSON.stringify({ clientRequestId }) });
}
export function automationRuns(device: ScheduleDevice, threadId: string, automationId: string, limit = 5, signal?: AbortSignal) {
  return deviceRequest<{ runs: AutomationRunDto[] }>(
    device.id,
    `${automationPath(threadId, automationId, 'runs')}?limit=${limit}`,
    { cache: 'no-store', ...(signal ? { signal } : {}) },
  );
}
export function previewAutomation(device: ScheduleDevice, threadId: string, definition: AutomationDefinition, signal?: AbortSignal) {
  return deviceRequest<AutomationPreviewDto>(device.id, automationPath(threadId, undefined, 'preview'), { method: 'POST', body: JSON.stringify(definition), ...(signal ? { signal } : {}) });
}
export function createAutomation(device: ScheduleDevice, threadId: string, definition: AutomationDefinition, clientRequestId: string) {
  return deviceRequest<AutomationDto>(device.id, automationPath(threadId), { method: 'POST', body: JSON.stringify({ definition, clientRequestId }) });
}

export interface OpenScheduleThread {
  thread: ThreadDto;
  workspaceLabel: string | null;
}

function threadActivityAt(thread: ThreadDto): string {
  return thread.lastTurnCompletedAt ?? thread.lastTurnStartedAt ?? thread.updatedAt ?? thread.createdAt ?? '';
}

/** Open threads a new schedule can belong to, most recently active first, with workspace labels. */
export async function openThreads(device: ScheduleDevice): Promise<OpenScheduleThread[]> {
  const [threads, workspaces] = await Promise.all([
    deviceRequest<ThreadDto[]>(device.id, 'api/threads'),
    deviceRequest<WorkspaceDto[]>(device.id, 'api/workspaces').catch(() => [] as WorkspaceDto[]),
  ]);
  const labels = new Map(
    (Array.isArray(workspaces) ? workspaces : []).map(ws => [ws.id, ws.label?.trim() || null]),
  );
  return threads
    .filter(thread => !thread.closedAt)
    .sort((a, b) => threadActivityAt(b).localeCompare(threadActivityAt(a)))
    .map(thread => ({ thread, workspaceLabel: labels.get(thread.workspaceId) ?? null }));
}

function readJson<T>(key: string): T | null {
  try { const raw = localStorage.getItem(key); return raw ? JSON.parse(raw) as T : null; } catch { return null; }
}
function writeJson(key: string, value: unknown) {
  try { localStorage.setItem(key, JSON.stringify(value)); } catch { /* storage full or denied: the view still works */ }
}

/** The last answer of each device, per account, without prompt or script text. */
export function readLastSeen(scope: string): Record<string, CachedDevice> {
  return readJson<Record<string, Record<string, CachedDevice>>>(LAST_SEEN)?.[scope] ?? {};
}
function saveLastSeen(scope: string, deviceKey: string, cached: CachedDevice) {
  const all = readJson<Record<string, Record<string, CachedDevice>>>(LAST_SEEN) ?? {};
  all[scope] = { ...(all[scope] ?? {}), [deviceKey]: { at: cached.at, automations: cached.automations.map(cacheable) } };
  writeJson(LAST_SEEN, all);
}

async function loadDevice(device: ScheduleDevice, cached: CachedDevice | null): Promise<DeviceLoad> {
  if (!device.online) return { status: 'offline', device, cached };
  try {
    const list = await deviceRequest<DeviceAutomationListDto>(device.id, 'api/automations', { cache: 'no-store', signal: AbortSignal.timeout(DEVICE_TIMEOUT_MS) });
    return { status: 'ok', device, automations: list.automations };
  } catch (caught) {
    // An older Supervisor has no device-wide list.
    if (caught instanceof ApiError && caught.statusCode === 404) return { status: 'unsupported', device, cached };
    return { status: 'failed', device, cached, error: errorText(caught) };
  }
}

async function listDevices(): Promise<{ scope: string; devices: ScheduleDevice[] }> {
  if (!relayModeActive()) return { scope: 'local', devices: [{ id: null, key: 'local', name: translate('schedules.thisDevice'), online: true }] };
  const portal = await fetchRelayPortal();
  // The account's own devices: a shared device's schedules belong to its owner.
  const devices = portal.devices
    .filter(device => device.ownerUserId === portal.user.id)
    .map(device => ({ id: device.id, key: device.id, name: device.name, online: device.connected }));
  return { scope: portal.user.id, devices };
}

/**
 * Every device's schedules. A device that is offline, too old or failing keeps a
 * row of its own, with its last answer if this browser saw one. A background
 * refresh that fails keeps the previous answer (ui-principles §11).
 */
export function useScheduleLoads() {
  const [loads, setLoads] = useState<DeviceLoad[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [scope, setScope] = useState<string | null>(null);
  const [refreshTick, setRefreshTick] = useState(0);
  const current = useRef<DeviceLoad[] | null>(null);
  const generation = useRef(0);
  const apply = useCallback((next: DeviceLoad[]) => { current.current = next; setLoads(next); }, []);

  const refresh = useCallback(async (background = false) => {
    const run = ++generation.current;
    let listed: Awaited<ReturnType<typeof listDevices>>;
    try {
      listed = await listDevices();
    } catch (caught) {
      if (run === generation.current && !(background && current.current)) setError(errorText(caught));
      return;
    }
    if (run !== generation.current) return;
    setError(null);
    setScope(listed.scope);
    const seen = readLastSeen(listed.scope);
    const previous = new Map((current.current ?? []).map(load => [load.device.key, load]));
    if (!background || !current.current) apply(listed.devices.map(device => ({ status: 'loading', device, cached: seen[device.key] ?? null })));
    const answers = await Promise.all(listed.devices.map(async device => {
      const load = await loadDevice(device, seen[device.key] ?? null);
      if (load.status === 'ok') saveLastSeen(listed.scope, device.key, { at: new Date().toISOString(), automations: load.automations });
      const before = previous.get(device.key);
      if (background && load.status === 'failed' && before?.status === 'ok') return { ...before, device };
      return load;
    }));
    if (run === generation.current) {
      apply(answers);
      setRefreshTick(tick => tick + 1);
    }
  }, [apply]);

  /** Read one device again after acting on it. */
  const refreshDevice = useCallback(async (key: string) => {
    const before = current.current?.find(load => load.device.key === key);
    if (!before || !scope) return;
    const load = await loadDevice(before.device, readLastSeen(scope)[key] ?? null);
    if (load.status === 'ok') saveLastSeen(scope, key, { at: new Date().toISOString(), automations: load.automations });
    if (load.status !== 'ok' && before.status === 'ok') return;
    apply((current.current ?? []).map(item => item.device.key === key ? load : item));
  }, [apply, scope]);

  useEffect(() => {
    void refresh();
    const again = () => { if (document.visibilityState === 'visible') void refresh(true); };
    const timer = window.setInterval(again, REFRESH_MS);
    window.addEventListener('focus', again);
    document.addEventListener('visibilitychange', again);
    return () => { window.clearInterval(timer); window.removeEventListener('focus', again); document.removeEventListener('visibilitychange', again); };
  }, [refresh]);

  return { loads, error, refresh, refreshDevice, refreshTick };
}

interface AccountPreferences { pinnedSchedules?: PinnedSchedule[] }

/**
 * Pins in pin order. Relay mode keeps them in the account's preferences, read
 * again when the page regains focus; a relay too old to store them, and local
 * mode, keep them in this browser.
 */
export function useSchedulePins() {
  const account = relayModeActive();
  const [pins, setPins] = useState<PinnedSchedule[]>(() => account ? [] : readJson<PinnedSchedule[]>(LOCAL_PINS) ?? []);
  const [scope, setScope] = useState<'account' | 'browser'>(account ? 'account' : 'browser');
  const [error, setError] = useState<string | null>(null);
  const latest = useRef(pins);
  latest.current = pins;
  const saving = useRef(0);

  useEffect(() => {
    if (!account) return;
    let active = true;
    const load = () => {
      if (saving.current) return;
      void request<AccountPreferences>('relay/account/preferences', { cache: 'no-store' }).then(preferences => {
        if (!active || saving.current) return;
        if (Array.isArray(preferences.pinnedSchedules)) { setScope('account'); setPins(preferences.pinnedSchedules); }
        else { setScope('browser'); setPins(readJson<PinnedSchedule[]>(LOCAL_PINS) ?? []); }
      }, () => undefined);
    };
    load();
    const visible = () => { if (document.visibilityState === 'visible') load(); };
    window.addEventListener('focus', load);
    document.addEventListener('visibilitychange', visible);
    return () => { active = false; window.removeEventListener('focus', load); document.removeEventListener('visibilitychange', visible); };
  }, [account]);

  const save = useCallback(async (next: PinnedSchedule[]) => {
    const before = latest.current;
    setPins(next); latest.current = next; setError(null);
    if (scope === 'browser') { writeJson(LOCAL_PINS, next); return true; }
    saving.current += 1;
    try {
      const saved = await request<AccountPreferences>('relay/account/preferences', { method: 'PATCH', body: JSON.stringify({ pinnedSchedules: next }) });
      if (Array.isArray(saved.pinnedSchedules) && latest.current === next) { setPins(saved.pinnedSchedules); latest.current = saved.pinnedSchedules; }
      return true;
    } catch (caught) {
      if (latest.current === next) { setPins(before); latest.current = before; }
      setError(errorText(caught) || translate('schedules.pinFailed'));
      return false;
    } finally {
      saving.current -= 1;
    }
  }, [scope]);

  const same = (a: PinnedSchedule, b: PinnedSchedule) => a.deviceId === b.deviceId && a.automationId === b.automationId;
  const toggle = useCallback((pin: PinnedSchedule) => {
    const now = latest.current;
    return save(now.some(p => same(p, pin)) ? now.filter(p => !same(p, pin)) : [...now, pin]);
  }, [save]);
  const add = useCallback((pin: PinnedSchedule) => latest.current.some(p => same(p, pin)) ? Promise.resolve(true) : save([...latest.current, pin]), [save]);
  const remove = useCallback((gone: PinnedSchedule[]) => {
    const next = latest.current.filter(p => !gone.some(g => same(g, p)));
    return next.length === latest.current.length ? Promise.resolve(true) : save(next);
  }, [save]);

  return { pins, scope, error, toggle, add, remove };
}

export const SCHEDULES_CHANGED_EVENT = 'pockymoe:schedules-changed';

export function notifySchedulesChanged(deviceId?: string | null) {
  window.dispatchEvent(new CustomEvent(SCHEDULES_CHANGED_EVENT, { detail: { deviceId: deviceId ?? null } }));
}

export interface SchedulesAttention {
  status: 'failed' | 'waiting';
  label: string;
}

/**
 * One lightweight read when the thread or device changes or after a schedule
 * mutation; no polling while the dock is closed. Older Supervisors (404) and
 * non-owners fall back silently to no attention mark.
 */
export function useSchedulesAttention(
  threadId: string | undefined,
  deviceId: string | null | undefined,
  enabled: boolean,
  open: boolean,
): SchedulesAttention | undefined {
  const [status, setStatus] = useState<'failed' | 'waiting' | undefined>();
  const [revision, setRevision] = useState(0);

  useEffect(() => {
    const changed = () => setRevision(value => value + 1);
    window.addEventListener(SCHEDULES_CHANGED_EVENT, changed);
    return () => window.removeEventListener(SCHEDULES_CHANGED_EVENT, changed);
  }, []);

  useEffect(() => {
    if (!enabled || !threadId) {
      setStatus(undefined);
      return;
    }
    const controller = new AbortController();
    void deviceRequest<DeviceAutomationListDto>(deviceId ?? null, 'api/automations', {
      cache: 'no-store',
      signal: controller.signal,
    }).then(data => {
      if (!controller.signal.aborted) {
        setStatus(schedulesAttentionStatus(data?.automations ?? []));
      }
    }).catch(() => {
      /* Older Supervisors or unreachable devices keep the plain dock entry. */
    });
    return () => controller.abort();
  }, [threadId, deviceId, enabled, open, revision]);

  if (!status) return undefined;
  return {
    status,
    label: translate(status === 'failed' ? 'schedules.menuFailed' : 'schedules.menuAttention'),
  };
}
