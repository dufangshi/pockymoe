import { translate } from '@pockymoe/thread-ui/i18n';
import { ApiError, request } from './api';
import { deviceApiRoot, fetchSupervisorManagement } from './deviceSettingsPrefetch';
import { clearTransportKeyCache } from './relayTransportCrypto';
import { readDeviceResourceCache, setDeviceResourceCache } from './useDeviceResource';

export interface SupervisorManagementJob {
  state?: string;
  phase?: string;
  action?: string;
  component?: string;
  targetVersion?: string;
  runningVersion?: string;
  error?: string;
  rollingBack?: boolean;
  jobId?: string;
  updatedAt?: number;
  logPath?: string;
  restartStrategy?: string;
}

export interface SupervisorManagementStatus {
  runningVersion?: string;
  installedVersion?: string;
  latestVersion?: string;
  canUpdate: boolean;
  canRestart?: boolean;
  /** Running from the retired npm package; Update moves it to the native runtime. */
  nativeMigration?: boolean;
  manager?: string;
  startedAt?: string;
  uptimeSeconds?: number;
  processId?: number;
  observedAt?: number;
  reason?: string;
  job?: SupervisorManagementJob | undefined;
  releaseUrl?: string;
}

export const ACTIVE_SUPERVISOR_JOB_PHASES = [
  'running',
  'scheduled',
  'preparing',
  'installing',
  'restarting',
  'verifying',
] as const;

export const FAILED_SUPERVISOR_JOB_PHASES = [
  'failed',
  'rolled-back',
  'rollback-failed',
] as const;

export function isSupervisorJobActive(job?: SupervisorManagementJob | null): boolean {
  const value = job?.state ?? job?.phase ?? '';
  return (ACTIVE_SUPERVISOR_JOB_PHASES as readonly string[]).includes(value);
}

export function isSupervisorJobFailed(job?: SupervisorManagementJob | null): boolean {
  const value = job?.phase ?? job?.state ?? '';
  return (FAILED_SUPERVISOR_JOB_PHASES as readonly string[]).includes(value);
}

export function normalizeStableVersion(value: string | undefined): string | undefined {
  if (!value) return undefined;
  const trimmed = value.trim().replace(/^v/i, '');
  return trimmed || undefined;
}

function parseStableVersion(value: string | undefined): [number, number, number] | null {
  const normalized = normalizeStableVersion(value);
  const match = normalized?.match(/^(\d+)\.(\d+)\.(\d+)$/);
  if (!match) return null;
  return [Number(match[1]), Number(match[2]), Number(match[3])];
}

export function isNewerVersion(
  current: string | undefined,
  latest: string | undefined,
): boolean {
  const a = parseStableVersion(current);
  const b = parseStableVersion(latest);
  if (!a || !b) return false;
  for (let i = 0; i < 3; i++) {
    if (a[i] !== b[i]) return b[i]! > a[i]!;
  }
  return false;
}

/**
 * Mirrors `crates/supervisor/src/management.rs` update eligibility: the device
 * must allow updates, and either needs a native migration, has a newer release
 * than its running/installed version, or has a newer version staged on disk.
 */
export function supervisorUpdateAvailable(
  status: Pick<
    SupervisorManagementStatus,
    'runningVersion' | 'installedVersion' | 'latestVersion' | 'canUpdate' | 'nativeMigration'
  >,
): boolean {
  if (!status.canUpdate) return false;
  if (status.nativeMigration) return true;
  if (isNewerVersion(status.runningVersion, status.latestVersion)) return true;
  if (isNewerVersion(status.runningVersion, status.installedVersion)) return true;
  const running = normalizeStableVersion(status.runningVersion);
  const installed = normalizeStableVersion(status.installedVersion);
  const latest = normalizeStableVersion(status.latestVersion);
  if (latest && installed && running && latest === running && installed !== latest) {
    return true;
  }
  return false;
}

/**
 * Target version expected after an update completes.
 */
export function supervisorTargetVersion(
  status: Pick<
    SupervisorManagementStatus,
    'runningVersion' | 'installedVersion' | 'latestVersion' | 'job'
  >,
): string | undefined {
  // A finished job's target is the version it already installed (often the one
  // running now): only an update in progress names the version to expect.
  const jobTarget = isSupervisorJobActive(status.job) ? status.job?.targetVersion : undefined;
  return (
    normalizeStableVersion(jobTarget) ??
    normalizeStableVersion(status.latestVersion) ??
    (isNewerVersion(status.runningVersion, status.installedVersion)
      ? normalizeStableVersion(status.installedVersion)
      : undefined) ??
    normalizeStableVersion(status.runningVersion)
  );
}

/**
 * Strict completion check: the update job must no longer be active or failed,
 * and the Supervisor must report the new running version (not merely that the
 * job was accepted or completed while still running the old binary).
 */
export function supervisorReachedTarget(
  status: SupervisorManagementStatus,
  targetVersion: string | undefined,
  initialRunningVersion: string | undefined,
  wasNativeMigration = false,
): boolean {
  if (isSupervisorJobActive(status.job) || isSupervisorJobFailed(status.job)) {
    return false;
  }
  const running = normalizeStableVersion(status.runningVersion);
  const target = normalizeStableVersion(targetVersion);
  const initial = normalizeStableVersion(initialRunningVersion);

  if (wasNativeMigration && status.nativeMigration) {
    return false;
  }
  if (target) {
    if (!running) return false;
    if (running === target) return true;
    // Accept if the device moved to an even newer stable version than target.
    return isNewerVersion(target, running);
  }
  if (wasNativeMigration) {
    return status.job?.phase === 'completed' && !status.nativeMigration;
  }
  return Boolean(running && initial && isNewerVersion(initial, running));
}

export function supervisorJobText(job: SupervisorManagementJob): string {
  const operation =
    job.action === 'restart' ? translate('devices.restart_b134bd') : translate('devices.update');
  const lower = operation.toLowerCase();
  const reason = job.error ?? translate('devices.checkTheDeviceLogs');
  if (job.rollingBack && isSupervisorJobActive(job)) {
    return translate('devices.failedRestoringThePreviousService', { value1: operation });
  }
  switch (job.phase) {
    case 'scheduled':
      return translate('devices.jobRequested', { value1: operation });
    case 'preparing':
      return translate('devices.jobPreparing', { value1: lower });
    case 'installing':
      return translate('devices.installingSupervisorUpdate');
    case 'restarting':
      return translate('devices.restartingSupervisor');
    case 'verifying':
      return translate('devices.supervisorStartedVerifyingItsConnection');
    case 'completed':
      return translate('devices.jobCompleted', { value1: operation });
    case 'recovered':
      return translate('devices.supervisorRecovered');
    case 'failed':
      return translate('devices.jobFailed', { value1: lower, value2: reason });
    case 'rolled-back':
      return translate('devices.jobRolledBack', { value1: lower, value2: job.error ?? '' });
    case 'rollback-failed':
      return translate('devices.jobRollbackFailed', { value1: lower, value2: reason });
    default:
      return job.error ?? job.phase ?? '';
  }
}

export function supervisorErrorCode(error: unknown): string | undefined {
  return (
    (error as { code?: string; payload?: { code?: string } } | null)?.code ??
    (error as { payload?: { code?: string } } | null)?.payload?.code
  );
}

export function supervisorErrorStatus(error: unknown): number | undefined {
  const value =
    (error as { statusCode?: number; status?: number } | null)?.statusCode ??
    (error as { status?: number } | null)?.status;
  return typeof value === 'number' ? value : undefined;
}

/**
 * Matches the reconnect/offline classification in `remoteDeviceProtection.ts`:
 * restarts drop relay tunnels briefly with network errors, 5xx, or device-offline codes.
 */
export function isTransientSupervisorError(error: unknown): boolean {
  if (error instanceof TypeError) return true;
  const code = supervisorErrorCode(error) ?? '';
  if (
    [
      'device_offline',
      'device_unresponsive',
      'browser_registration_required',
      'bad_gateway',
      'gateway_timeout',
      'service_unavailable',
    ].includes(code)
  ) {
    return true;
  }
  const status = supervisorErrorStatus(error);
  if (status !== undefined && (status >= 500 || status === 408 || status === 0)) {
    return true;
  }
  return false;
}

export function isMissingManagementRoute(error: unknown): boolean {
  return (
    error instanceof SyntaxError ||
    (error instanceof ApiError && (error.statusCode === 404 || error.statusCode === 405))
  );
}

function isSupervisorPayload(value: unknown): value is SupervisorManagementStatus {
  if (!value || typeof value !== 'object') return false;
  return 'runningVersion' in value || 'latestVersion' in value || 'canUpdate' in value;
}

function normalizeDeviceScope(deviceId: string | null | undefined): string | null {
  return !deviceId || deviceId === 'local' ? null : deviceId;
}

export function supervisorManagementApiPath(
  deviceId: string | null | undefined,
  action?: 'check' | 'update' | 'restart',
): string {
  const scope = normalizeDeviceScope(deviceId);
  const root = `${deviceApiRoot(scope)}/management/supervisor`;
  return action ? `${root}/${action}` : root;
}

/**
 * Reads `GET .../management/supervisor` via the shared `fetchSupervisorManagement`
 * client (preserving the `/version` fallback for pre-0.12.17 devices).
 */
export async function readSupervisorStatus(
  deviceId: string | null | undefined,
): Promise<SupervisorManagementStatus> {
  const scope = normalizeDeviceScope(deviceId);
  const status = await fetchSupervisorManagement<SupervisorManagementStatus>(scope);
  setDeviceResourceCache(scope, 'management/supervisor', status);
  return status;
}

/**
 * Runs `POST .../management/supervisor/check` to query the latest release from
 * the device, updating the shared `management/supervisor` cache. Falls back to
 * `GET .../management/supervisor` (and `/version`) for older devices or fixtures
 * that only answer status reads.
 */
export async function checkSupervisorUpdate(
  deviceId: string | null | undefined,
): Promise<SupervisorManagementStatus> {
  const scope = normalizeDeviceScope(deviceId);
  const cached = readDeviceResourceCache<SupervisorManagementStatus>(
    scope,
    'management/supervisor',
  );
  try {
    const response = await request<SupervisorManagementStatus>(
      supervisorManagementApiPath(scope, 'check'),
      { method: 'POST', body: '{}' },
    );
    if (isSupervisorPayload(response)) {
      const merged: SupervisorManagementStatus = {
        ...cached,
        ...response,
        canUpdate: Boolean(response.canUpdate),
        observedAt: performance.now(),
      };
      setDeviceResourceCache(scope, 'management/supervisor', merged);
      return merged;
    }
  } catch (caught) {
    if (!isMissingManagementRoute(caught)) {
      throw caught;
    }
  }
  return readSupervisorStatus(scope);
}

/**
 * Starts a Supervisor self-update via `POST .../management/supervisor/update`
 * and clears cached transport keys so the restarted process renegotiates cleanly.
 */
export async function startSupervisorUpdate(
  deviceId: string | null | undefined,
): Promise<SupervisorManagementStatus> {
  const scope = normalizeDeviceScope(deviceId);
  const response = await request<SupervisorManagementStatus>(
    supervisorManagementApiPath(scope, 'update'),
    { method: 'POST', body: '{}' },
  );
  if (scope) {
    clearTransportKeyCache(scope);
  }
  const merged: SupervisorManagementStatus = {
    ...response,
    canUpdate: Boolean(response.canUpdate),
    observedAt: performance.now(),
  };
  setDeviceResourceCache(scope, 'management/supervisor', merged);
  return merged;
}

export function clearDeviceTransportKeyOnReconnect(deviceId: string | null | undefined): void {
  const scope = normalizeDeviceScope(deviceId);
  if (scope) {
    clearTransportKeyCache(scope);
  }
}
