import type { DeviceMetricsDto, RelayOrgDeviceDto, RelayProjectDeviceDto, ThreadActionRequestDto, ThreadActivityResponseDto, ThreadDto, WorkspaceDto } from '@pockymoe/shared';
export interface DesktopDevice {
  id: string; name: string; connected: boolean; lastSeenAt: string | null;
  /** When its thread list was last read, here or on an earlier visit; absent when it never was. */
  cachedAt?: string;
  /** Its workspace list was read, which the threads do not wait for: none listed means none. */
  workspacesListed?: boolean;
  unavailableSince?: string; activityStale?: boolean; missingFromPortal?: boolean;
  /** An org sandbox assigned to me: labelled "Sandbox · Acme" (docs/ui-principles.md §15). */
  sandbox?: { sandboxId: string; orgId: string; orgName: string } | null;
}
/** A device someone else shared with this account: listed (the device switcher),
 * never indexed. Its owner decides what it reaches (docs/ui-principles.md §3). */
export interface SharedDesktopDevice { id: string; name: string; connected: boolean; ownerName: string }
export interface DesktopWorkspace extends WorkspaceDto { key: string; deviceId: string }
export interface DesktopRequest { id: string; kind: 'approval' | 'input'; summary: string; createdAt: string }
export interface DesktopThread extends ThreadDto {
  key: string; deviceId: string; lastViewedAt: string | null; lastTurnId: string | null;
  requests: DesktopRequest[]; resultSummary: string | null;
  /** Existing history is not a new inbox: only completions observed after indexing are unread until viewed. */
  firstIndexedCompletedAt?: string | null;
}
export interface DesktopExtra {
  latencyMs?: number; runtimeVersion?: string; latestVersion?: string; updateAvailable?: boolean;
  metrics?: DeviceMetricsDto; todayCostUsd?: number; syncing?: boolean;
}
export interface DesktopIndex {
  accountId: string;
  devices: readonly DesktopDevice[];
  /** Devices shared with this account; their threads are not part of the index. */
  sharedDevices?: readonly SharedDesktopDevice[];
  /** Devices reached through projects (`projectDevices`), listed under their project; not indexed either. */
  projectDevices?: readonly RelayProjectDeviceDto[];
  /** Regular devices reached directly through organizations (`orgDevices`); not indexed either. */
  orgDevices?: readonly RelayOrgDeviceDto[];
  workspaces: readonly DesktopWorkspace[]; threads: readonly DesktopThread[];
  activity: Readonly<Record<string, ThreadActivityResponseDto>>;
  extras: Readonly<Record<string, DesktopExtra>>;
  hydrated: boolean; refreshing: boolean; error: string | null;
  pulseKeys: readonly string[];
  /** Session-only: cached data is not proof that this connection read a device. */
  syncedDeviceIds?: readonly string[];
  /** Session-only: this connection has read the device's thread list. Its rows can be
   * shown and counted; `syncedDeviceIds` follows once their summaries are read too. */
  listedDeviceIds?: readonly string[];
  /** Session-only: devices whose thread list is awaited again (a retry, a reconnect, a
   * long pause) or could not be read. Their cached rows stay. */
  listReads?: Readonly<Record<string, DeviceListRead>>;
  recentThreadKeys?: readonly string[];
}
export type DeviceListRead = { state: 'loading' } | { state: 'error'; error: string | null };
/** Threads in a workspace without a known name wait this long for the workspace list; then they show without it. */
const NAMES_WAIT_MS = 1_000;
export async function waitForNames(read: Promise<unknown>) {
  let timer: ReturnType<typeof setTimeout> | undefined;
  await Promise.race([read, new Promise<void>(resolve => { timer = setTimeout(resolve, NAMES_WAIT_MS); })]);
  clearTimeout(timer);
}
/** What a failed read says to a person; null for a timeout, whose browser text says nothing. */
export const readFailure = (error: unknown): string | null =>
  ['AbortError', 'TimeoutError'].includes((error as { name?: string } | null)?.name ?? '') ? null : (error instanceof Error ? error.message : error ? String(error) : '') || null;
export const entityKey = (deviceId: string, id: string) => `${deviceId}:${id}`;
export const unread = (thread: DesktopThread) => Boolean(thread.lastTurnCompletedAt && thread.lastTurnCompletedAt > (thread.lastViewedAt ?? thread.firstIndexedCompletedAt ?? ''));
export const running = (thread: DesktopThread) => thread.status === 'running';
export const failed = (thread: Pick<ThreadDto, 'status'>) => thread.status === 'failed' || thread.status === 'system_error';
export const recentFailure = (thread: DesktopThread, now = Date.now()) => failed(thread) && (thread.lastTurnCompletedAt ?? thread.updatedAt) > (thread.lastViewedAt ?? '') && now - Date.parse(thread.lastTurnCompletedAt ?? thread.updatedAt) < 86_400_000;
export const needsAttention = (thread: DesktopThread, now = Date.now()) => thread.requests.length > 0 || recentFailure(thread, now);
export function plainSummary(value: string | null | undefined, limit = 140) {
  return (value ?? '').split('\n')[0]!.replace(/<[^>]*>/g, '').replace(/[`*#]/g, '').replace(/\bBearer\s+[A-Za-z0-9._~+/=-]+/gi, 'Bearer [redacted]')
    .replace(/\b(?:sk-[A-Za-z0-9_-]{16,}|gh[pousr]_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]+)/g, '[redacted]')
    .replace(/(\b(?:api[_-]?key|access[_-]?token|password|secret)\b\s*[:=]\s*)(?:"[^"]*"|'[^']*'|[^\s,;]+)/gi, '$1[redacted]')
    .replace(/\s+/g, ' ').trim().slice(0, limit);
}
export const summarizeRequest = (value: ThreadActionRequestDto): DesktopRequest => ({ id: value.id, kind: value.kind === 'requestUserInput' ? 'input' : 'approval', createdAt: value.createdAt, summary: plainSummary(value.description || value.title) });
export function summarizeThread(deviceId: string, thread: ThreadDto, previous?: DesktopThread): DesktopThread {
  return { ...thread, key: entityKey(deviceId, thread.id), deviceId,
    lastViewedAt: previous?.lastViewedAt ?? null, lastTurnId: thread.activeTurnId ?? previous?.lastTurnId ?? null,
    ...(!previous ? { firstIndexedCompletedAt: failed(thread) || thread.status === 'interrupted' ? null : thread.lastTurnCompletedAt } : previous.firstIndexedCompletedAt !== undefined ? { firstIndexedCompletedAt: previous.firstIndexedCompletedAt } : {}),
    requests: previous?.requests ?? [], resultSummary: plainSummary(thread.lastError || thread.summaryText) || null };
}
