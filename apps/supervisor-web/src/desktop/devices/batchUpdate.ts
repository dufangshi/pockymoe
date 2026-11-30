import { translate } from '@pockymoe/thread-ui/i18n';
import {
  clearDeviceTransportKeyOnReconnect,
  isMissingManagementRoute,
  isSupervisorJobActive,
  isSupervisorJobFailed,
  isTransientSupervisorError,
  normalizeStableVersion,
  readSupervisorStatus,
  startSupervisorUpdate,
  supervisorErrorStatus,
  supervisorJobText,
  supervisorReachedTarget,
  supervisorTargetVersion,
  supervisorUpdateAvailable,
  type SupervisorManagementStatus,
} from '../../lib/supervisorManagement';

export interface BatchDeviceInput {
  id: string;
  name: string;
  connected: boolean;
  ownership: 'owner' | 'shared' | 'project';
  ownerName?: string | undefined;
  contextLabel?: string | undefined;
  runningTurns: number;
  /** True when this device is the local Supervisor directly serving local mode. */
  isLocal?: boolean | undefined;
}

export interface DeviceCheckResult {
  status?: SupervisorManagementStatus | undefined;
  error?: string | undefined;
  checkedAt: number;
}

export interface BatchUpdatableCandidate {
  deviceId: string;
  name: string;
  runningVersion: string;
  targetVersion: string;
  nativeMigration: boolean;
  runningTurns: number;
  /** True when this is the browser's current/local connection and runs last. */
  runsLast: boolean;
  status: SupervisorManagementStatus;
}

export type NonUpdatableReasonKind =
  | 'offline'
  | 'shared'
  | 'project'
  | 'up-to-date'
  | 'already-updating'
  | 'unsupported'
  | 'unmanaged'
  | 'check-failed';

export interface BatchSkippedDevice {
  key: string;
  deviceId: string;
  name: string;
  runningVersion?: string | undefined;
  latestVersion?: string | undefined;
  reasonKind: NonUpdatableReasonKind;
  reason: string;
}

export interface BatchClassification {
  updatable: BatchUpdatableCandidate[];
  skipped: BatchSkippedDevice[];
}

export type BatchDevicePhase =
  | 'checking'
  | 'queued'
  | 'downloading'
  | 'restarting'
  | 'verifying'
  | 'done'
  | 'failed';

export interface BatchDeviceProgress {
  deviceId: string;
  name: string;
  phase: BatchDevicePhase;
  fromVersion: string;
  targetVersion: string;
  runningVersion?: string | undefined;
  detail?: string | undefined;
  error?: string | undefined;
  startedAt?: number | undefined;
  finishedAt?: number | undefined;
  runsLast?: boolean | undefined;
}

export interface BatchUpdateClient {
  startUpdate(deviceId: string): Promise<SupervisorManagementStatus>;
  readStatus(deviceId: string): Promise<SupervisorManagementStatus>;
  onReconnectRetry?(deviceId: string): void;
  onStatusObserved?(deviceId: string, status: SupervisorManagementStatus): void;
}

export interface BatchUpdateOptions {
  /** Maximum concurrent non-tail device updates. Defaults to 2. */
  concurrency?: number;
  /** Delay between status polls in milliseconds. Defaults to 2000. */
  pollIntervalMs?: number;
  /** Overall per-device verification timeout in milliseconds. Defaults to 5 minutes. */
  timeoutMs?: number;
  /**
   * Number of consecutive non-active polls with the old running version tolerated
   * immediately after launch (handles the brief handoff before the worker writes
   * its status file). Defaults to 3.
   */
  launchGracePolls?: number;
  signal?: AbortSignal;
  sleep?: (ms: number, signal?: AbortSignal) => Promise<void>;
  now?: () => number;
  onProgress?: (progress: BatchDeviceProgress) => void;
  onDeviceDone?: (deviceId: string, status: SupervisorManagementStatus) => void;
}

export const DEFAULT_BATCH_CONCURRENCY = 2;
export const DEFAULT_BATCH_POLL_MS = 2000;
export const DEFAULT_BATCH_TIMEOUT_MS = 5 * 60_000;
export const DEFAULT_LAUNCH_GRACE_POLLS = 3;

export function isSelfConnectionDevice(
  device: Pick<BatchDeviceInput, 'id' | 'isLocal'>,
  selfDeviceId?: string | null,
): boolean {
  if (device.isLocal || device.id === 'local') return true;
  if (selfDeviceId && device.id === selfDeviceId) return true;
  return false;
}

/**
 * Orders updatable candidates so the device this browser talks through (or the
 * local device in local mode) is always last, preserving relative order among
 * all other devices.
 */
export function orderBatchCandidates(
  candidates: readonly BatchUpdatableCandidate[],
  selfDeviceId?: string | null,
): BatchUpdatableCandidate[] {
  const regular: BatchUpdatableCandidate[] = [];
  const tail: BatchUpdatableCandidate[] = [];
  for (const candidate of candidates) {
    const last =
      candidate.runsLast ||
      candidate.deviceId === 'local' ||
      Boolean(selfDeviceId && candidate.deviceId === selfDeviceId);
    const normalized: BatchUpdatableCandidate = { ...candidate, runsLast: last };
    if (last) tail.push(normalized);
    else regular.push(normalized);
  }
  return [...regular, ...tail];
}

function errorMessage(error: unknown): string {
  if (error instanceof Error && error.message.trim()) return error.message.trim();
  return String(error || translate('devices.unableToUpdateSupervisor'));
}

/**
 * Splits every known device (owned, shared, project) into updatable candidates
 * and non-updatable entries with explicit user-facing reasons.
 */
export function classifyBatchDevices(
  devices: readonly BatchDeviceInput[],
  checks: Readonly<Record<string, DeviceCheckResult | undefined>>,
  selfDeviceId?: string | null,
): BatchClassification {
  const updatable: BatchUpdatableCandidate[] = [];
  const skipped: BatchSkippedDevice[] = [];
  const seenIds = new Set<string>();

  // Owned devices first so a project attachment of one's own device is never
  // misclassified as non-owned.
  const orderedInputs = [...devices].sort((a, b) => {
    const rank = (kind: BatchDeviceInput['ownership']) =>
      kind === 'owner' ? 0 : kind === 'shared' ? 1 : 2;
    return rank(a.ownership) - rank(b.ownership);
  });

  for (const device of orderedInputs) {
    if (seenIds.has(device.id)) continue;
    seenIds.add(device.id);

    if (device.ownership === 'shared') {
      skipped.push({
        key: `shared:${device.id}`,
        deviceId: device.id,
        name: device.name,
        reasonKind: 'shared',
        reason: translate('desktopDevices.updateAllReasonShared', {
          owner: device.ownerName || translate('desktopDevices.unknownOrigin'),
        }),
      });
      continue;
    }

    if (device.ownership === 'project') {
      skipped.push({
        key: `project:${device.id}`,
        deviceId: device.id,
        name: device.name,
        reasonKind: 'project',
        reason: device.contextLabel
          ? translate('desktopDevices.updateAllReasonProject', { project: device.contextLabel })
          : translate('desktopDevices.updateAllReasonProjectPlain'),
      });
      continue;
    }

    if (!device.connected) {
      skipped.push({
        key: `owned:${device.id}`,
        deviceId: device.id,
        name: device.name,
        reasonKind: 'offline',
        reason: translate('desktopDevices.updateAllReasonOffline'),
      });
      continue;
    }

    const check = checks[device.id];
    if (!check) {
      continue;
    }

    if (check.error && !check.status) {
      skipped.push({
        key: `owned:${device.id}`,
        deviceId: device.id,
        name: device.name,
        reasonKind: 'check-failed',
        reason: translate('desktopDevices.updateAllReasonCheckFailed', { error: check.error }),
      });
      continue;
    }

    const status = check.status;
    if (!status) continue;

    const running = normalizeStableVersion(status.runningVersion);
    const latest = normalizeStableVersion(status.latestVersion);

    if (isSupervisorJobActive(status.job)) {
      skipped.push({
        key: `owned:${device.id}`,
        deviceId: device.id,
        name: device.name,
        runningVersion: running,
        latestVersion: latest,
        reasonKind: 'already-updating',
        reason: translate('desktopDevices.updateAllReasonAlreadyUpdating'),
      });
      continue;
    }

    if (!status.canUpdate) {
      const legacyHint = translate('devices.upgradeThisDeviceTo01217');
      const isLegacy = status.reason === legacyHint;
      skipped.push({
        key: `owned:${device.id}`,
        deviceId: device.id,
        name: device.name,
        runningVersion: running,
        latestVersion: latest,
        reasonKind: isLegacy ? 'unsupported' : 'unmanaged',
        reason: status.reason || translate('desktopDevices.updateAllReasonUnmanaged'),
      });
      continue;
    }

    if (!supervisorUpdateAvailable(status)) {
      skipped.push({
        key: `owned:${device.id}`,
        deviceId: device.id,
        name: device.name,
        runningVersion: running,
        latestVersion: latest,
        reasonKind: 'up-to-date',
        reason: translate('desktopDevices.updateAllReasonUpToDate', {
          version: running ?? latest ?? '—',
        }),
      });
      continue;
    }

    const targetVersion = supervisorTargetVersion(status) ?? latest ?? running ?? '';
    updatable.push({
      deviceId: device.id,
      name: device.name,
      runningVersion: running ?? '—',
      targetVersion,
      nativeMigration: Boolean(status.nativeMigration),
      runningTurns: Math.max(0, device.runningTurns),
      runsLast: isSelfConnectionDevice(device, selfDeviceId),
      status,
    });
  }

  return {
    updatable: orderBatchCandidates(updatable, selfDeviceId),
    skipped,
  };
}

export function defaultSleep(ms: number, signal?: AbortSignal): Promise<void> {
  return new Promise((resolve, reject) => {
    if (signal?.aborted) {
      reject(new DOMException('Aborted', 'AbortError'));
      return;
    }
    const timer = globalThis.setTimeout(() => {
      signal?.removeEventListener('abort', onAbort);
      resolve();
    }, ms);
    const onAbort = () => {
      globalThis.clearTimeout(timer);
      reject(new DOMException('Aborted', 'AbortError'));
    };
    signal?.addEventListener('abort', onAbort, { once: true });
  });
}

export const defaultBatchUpdateClient: BatchUpdateClient = {
  startUpdate: (deviceId) => startSupervisorUpdate(deviceId),
  readStatus: (deviceId) => readSupervisorStatus(deviceId),
  onReconnectRetry: (deviceId) => clearDeviceTransportKeyOnReconnect(deviceId),
};

function mapActivePhase(jobPhase: string | undefined): BatchDevicePhase {
  switch (jobPhase) {
    case 'restarting':
      return 'restarting';
    case 'verifying':
      return 'verifying';
    default:
      return 'downloading';
  }
}

async function updateOneDevice(
  candidate: BatchUpdatableCandidate,
  client: BatchUpdateClient,
  options: Required<Pick<BatchUpdateOptions, 'pollIntervalMs' | 'timeoutMs' | 'launchGracePolls' | 'sleep' | 'now'>> &
    Pick<BatchUpdateOptions, 'signal' | 'onProgress' | 'onDeviceDone'>,
): Promise<BatchDeviceProgress> {
  const { pollIntervalMs, timeoutMs, launchGracePolls, sleep, now, signal, onProgress, onDeviceDone } =
    options;
  const startedAt = now();
  const initialRunning = normalizeStableVersion(candidate.status.runningVersion ?? candidate.runningVersion);
  const previousJobId = candidate.status.job?.jobId;
  let targetVersion = normalizeStableVersion(candidate.targetVersion) ?? candidate.targetVersion;
  let current: BatchDeviceProgress = {
    deviceId: candidate.deviceId,
    name: candidate.name,
    phase: 'downloading',
    fromVersion: candidate.runningVersion,
    targetVersion,
    runningVersion: initialRunning,
    startedAt,
    runsLast: candidate.runsLast,
  };
  const emit = (patch: Partial<BatchDeviceProgress>) => {
    current = { ...current, ...patch };
    onProgress?.(current);
  };
  emit({ phase: 'downloading' });

  let acceptedJobId: string | undefined;
  try {
    const launched = await client.startUpdate(candidate.deviceId);
    client.onStatusObserved?.(candidate.deviceId, launched);
    if (launched.job?.targetVersion) {
      targetVersion = normalizeStableVersion(launched.job.targetVersion) ?? targetVersion;
    } else if (launched.latestVersion) {
      targetVersion = normalizeStableVersion(launched.latestVersion) ?? targetVersion;
    }
    acceptedJobId = launched.job?.jobId;

    // Only mark done immediately if the device ALREADY reports the target version
    // with no active/failed job (e.g., already switched before our request landed).
    if (
      supervisorReachedTarget(
        launched,
        targetVersion,
        initialRunning,
        candidate.nativeMigration,
      )
    ) {
      emit({
        phase: 'done',
        targetVersion,
        runningVersion: normalizeStableVersion(launched.runningVersion) ?? targetVersion,
        finishedAt: now(),
      });
      onDeviceDone?.(candidate.deviceId, launched);
      return current;
    }

    if (isSupervisorJobFailed(launched.job)) {
      emit({
        phase: 'failed',
        targetVersion,
        error: launched.job?.error || supervisorJobText(launched.job!),
        finishedAt: now(),
      });
      return current;
    }

    if (launched.canUpdate === false && !isSupervisorJobActive(launched.job)) {
      emit({
        phase: 'failed',
        targetVersion,
        error: launched.reason || translate('devices.unableToUpdateSupervisor'),
        finishedAt: now(),
      });
      return current;
    }

    emit({
      phase: mapActivePhase(launched.job?.phase),
      targetVersion,
      detail: launched.job?.phase ? supervisorJobText(launched.job) : undefined,
    });
  } catch (caught) {
    if (signal?.aborted) throw caught;
    const status = supervisorErrorStatus(caught);
    // 409 conflict means an update is already running on this device; keep polling it.
    if (status === 409) {
      emit({ phase: 'downloading' });
    } else if (isTransientSupervisorError(caught)) {
      // Request may have triggered restart before response flushed; poll until verified.
      client.onReconnectRetry?.(candidate.deviceId);
      emit({ phase: 'restarting' });
    } else {
      emit({
        phase: 'failed',
        error: isMissingManagementRoute(caught)
          ? translate('devices.upgradeThisDeviceTo01217')
          : errorMessage(caught),
        finishedAt: now(),
      });
      return current;
    }
  }

  let staleNonActivePolls = 0;

  while (true) {
    if (signal?.aborted) {
      throw new DOMException('Aborted', 'AbortError');
    }
    if (now() - startedAt > timeoutMs) {
      emit({
        phase: 'failed',
        error: translate('desktopDevices.updateAllTimeout', { target: targetVersion || '—' }),
        finishedAt: now(),
      });
      return current;
    }

    await sleep(pollIntervalMs, signal);

    if (signal?.aborted) {
      throw new DOMException('Aborted', 'AbortError');
    }

    let status: SupervisorManagementStatus;
    try {
      status = await client.readStatus(candidate.deviceId);
      client.onStatusObserved?.(candidate.deviceId, status);
    } catch (caught) {
      if (signal?.aborted) throw caught;
      if (isTransientSupervisorError(caught)) {
        client.onReconnectRetry?.(candidate.deviceId);
        emit({ phase: 'restarting' });
        continue;
      }
      emit({
        phase: 'failed',
        error: errorMessage(caught),
        finishedAt: now(),
      });
      return current;
    }

    const reportedRunning = normalizeStableVersion(status.runningVersion);

    if (isSupervisorJobFailed(status.job)) {
      emit({
        phase: 'failed',
        runningVersion: reportedRunning,
        error: status.job?.error || supervisorJobText(status.job!),
        finishedAt: now(),
      });
      return current;
    }

    if (isSupervisorJobActive(status.job)) {
      staleNonActivePolls = 0;
      emit({
        phase: mapActivePhase(status.job?.phase),
        runningVersion: reportedRunning,
        detail: supervisorJobText(status.job!),
      });
      continue;
    }

    // Job is no longer active and not failed: verify the strict done condition
    // (the Supervisor MUST report the new running version).
    if (
      supervisorReachedTarget(
        status,
        targetVersion,
        initialRunning,
        candidate.nativeMigration,
      )
    ) {
      emit({
        phase: 'done',
        runningVersion: reportedRunning ?? targetVersion,
        detail: undefined,
        error: undefined,
        finishedAt: now(),
      });
      onDeviceDone?.(candidate.deviceId, status);
      return current;
    }

    // Distinguish a stale pre-update job record during launch handoff from a
    // genuinely completed/vanished job that stayed on the old version.
    const sameOldJob =
      Boolean(previousJobId && status.job?.jobId && status.job.jobId === previousJobId) &&
      (!acceptedJobId || acceptedJobId !== previousJobId);
    const completedForThisTarget =
      !sameOldJob &&
      (status.job?.phase === 'completed' || status.job?.phase === 'recovered') &&
      (!status.job.targetVersion ||
        normalizeStableVersion(status.job.targetVersion) === targetVersion);

    staleNonActivePolls += 1;
    if (completedForThisTarget || staleNonActivePolls > launchGracePolls) {
      emit({
        phase: 'failed',
        runningVersion: reportedRunning,
        error: translate('desktopDevices.updateAllWrongVersion', {
          running: reportedRunning ?? initialRunning ?? '—',
          target: targetVersion || '—',
        }),
        finishedAt: now(),
      });
      return current;
    }
  }
}

/**
 * Executes a batch of Supervisor updates with bounded concurrency (default 2),
 * failure isolation, reconnect-tolerant polling, and strict last-device ordering
 * for the browser's current/local connection.
 */
export async function runBatchSupervisorUpdate(
  candidates: readonly BatchUpdatableCandidate[],
  client: BatchUpdateClient = defaultBatchUpdateClient,
  options: BatchUpdateOptions = {},
): Promise<Record<string, BatchDeviceProgress>> {
  const concurrency = Math.max(1, Math.floor(options.concurrency ?? DEFAULT_BATCH_CONCURRENCY));
  const pollIntervalMs = options.pollIntervalMs ?? DEFAULT_BATCH_POLL_MS;
  const timeoutMs = options.timeoutMs ?? DEFAULT_BATCH_TIMEOUT_MS;
  const launchGracePolls = options.launchGracePolls ?? DEFAULT_LAUNCH_GRACE_POLLS;
  const sleep = options.sleep ?? defaultSleep;
  const now = options.now ?? (() => Date.now());

  const results: Record<string, BatchDeviceProgress> = {};
  const emit = (progress: BatchDeviceProgress) => {
    results[progress.deviceId] = progress;
    options.onProgress?.(progress);
  };

  const ordered = orderBatchCandidates(candidates);
  const regular = ordered.filter((item) => !item.runsLast);
  const tail = ordered.filter((item) => item.runsLast);

  for (const item of ordered) {
    emit({
      deviceId: item.deviceId,
      name: item.name,
      phase: 'queued',
      fromVersion: item.runningVersion,
      targetVersion: item.targetVersion,
      runningVersion: normalizeStableVersion(item.status.runningVersion ?? item.runningVersion),
      runsLast: item.runsLast,
    });
  }

  const runItem = async (item: BatchUpdatableCandidate) => {
    try {
      const outcome = await updateOneDevice(item, client, {
        pollIntervalMs,
        timeoutMs,
        launchGracePolls,
        sleep,
        now,
        ...(options.signal ? { signal: options.signal } : {}),
        onProgress: emit,
        ...(options.onDeviceDone ? { onDeviceDone: options.onDeviceDone } : {}),
      });
      results[item.deviceId] = outcome;
    } catch (caught) {
      if (options.signal?.aborted) return;
      emit({
        deviceId: item.deviceId,
        name: item.name,
        phase: 'failed',
        fromVersion: item.runningVersion,
        targetVersion: item.targetVersion,
        error: errorMessage(caught),
        finishedAt: now(),
        runsLast: item.runsLast,
      });
    }
  };

  let cursor = 0;
  const workerCount = Math.min(concurrency, regular.length);
  await Promise.all(
    Array.from({ length: workerCount }, async () => {
      while (cursor < regular.length && !options.signal?.aborted) {
        const next = regular[cursor++]!;
        await runItem(next);
      }
    }),
  );

  // Tail device(s) — e.g. the local Supervisor or current connection — run strictly
  // after all other devices have settled so restarting them never interrupts siblings.
  for (const item of tail) {
    if (options.signal?.aborted) break;
    await runItem(item);
  }

  return results;
}
