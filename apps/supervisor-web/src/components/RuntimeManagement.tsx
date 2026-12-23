import { formatNumber, translate, useI18n, type TranslationKey } from '@pockymoe/thread-ui/i18n';
import { useCallback, useEffect, useId, useRef, useState } from 'react';
import { AlertTriangle, AppWindow, Download, LogIn, RefreshCw, RotateCw } from 'lucide-react';
import { ErrorMark, PathChip, useVisibleClock } from '@pockymoe/thread-ui';
import { ApiError, dshConsoleUrl, request } from '../lib/api';
import { fetchHarnessesManagement, fetchSupervisorManagement } from '../lib/deviceSettingsPrefetch';
import {
  FAILED_SUPERVISOR_JOB_PHASES,
  isSupervisorJobActive,
  supervisorJobText,
  type SupervisorManagementJob,
  type SupervisorManagementStatus,
} from '../lib/supervisorManagement';
import { useSettingsDevice } from '../lib/settingsDevice';
import { onDeviceResourceCacheClear, useDeviceResource } from '../lib/useDeviceResource';
import { DshConsoleSheet } from './DshConsoleEmbed';
import type { DshConsoleTarget } from './DshHarnessPanel';
import { FormDialog } from './FormDialog';
import { HarnessSignInDialog } from './HarnessSignInDialog';
import { SettingsSkeleton } from './SettingsSkeleton';
import { UpstreamManagement } from './UpstreamManagement';

type Installation = {
  installed?: boolean;
  legacyInstall?: boolean;
  canInstall?: boolean;
  path: string;
  resolvedPath: string;
  version?: string;
  manager: string;
  canUpdate: boolean;
  updateCommand?: string;
  reason?: string;
};
type Job = {
  state?: string;
  /** A `signIn` job: whether the check after a sign-in found the harness signed in. */
  signedIn?: boolean;
  /** A `signIn` job on Antigravity: `agy` signed in without writing the file while file mode is enabled. */
  fileStorageIgnored?: boolean;
  message?: string;
  phase?: string;
  action?: string;
  component?: string;
  connectionVerified?: boolean;
  rollingBack?: boolean;
  error?: string;
  targetVersion?: string;
};
type AntigravitySignInLocation = 'keyring' | 'file' | 'both' | 'none';
type AntigravityFileTokenStorage = {
  enabled: boolean;
  path: string;
  fileExists: boolean;
  location: AntigravitySignInLocation;
  signInRequiredForFileMode: boolean;
  envVarIgnored: boolean;
};
type Harness = {
  id: string;
  name: string;
  transport?: string;
  /** Command names; absent on devices before 0.12.81. */
  baseCommand?: string;
  adapterCommand?: string | null;
  /** The catalog's sign-in command; absent on older devices and for harnesses without one. */
  signInCommand?: string | null;
  /** "Sign-in required: …" when the harness's last ACP check answered auth_required. */
  signInRequired?: string | null;
  /** Native credential status and the safe account identity, when available. */
  accountStatus?: 'signedIn' | 'notSignedIn' | 'unknown';
  account?: { name?: string; email?: string } | null;
  /** Antigravity-only: file-backed OAuth token storage toggle & probe state. */
  fileTokenStorage?: AntigravityFileTokenStorage;
  base: Installation | null;
  adapter: Installation | null;
  job?: Job;
};
type HarnessStatus = 'ready' | 'adapter' | 'missing';
function harnessStatus(h: Harness): HarnessStatus {
  if (!h.base || h.base.installed === false) return 'missing';
  if (h.transport === 'adapter' && (!h.adapter || h.adapter.installed === false))
    return 'adapter';
  return 'ready';
}
const statusDot: Record<HarnessStatus, string> = {
  ready: 'bg-[var(--status-success-fg)]',
  adapter: 'bg-[var(--status-warning-fg)]',
  missing: 'bg-[var(--theme-fg-muted)] opacity-50',
};
const statusText = (status: HarnessStatus) =>
  status === 'ready'
    ? translate("devices.harnessReady")
    : status === 'adapter'
      ? translate("devices.harnessNeedsAdapter")
      : translate("devices.notInstalled");
function managerLabel(manager?: string) {
  switch (manager) {
    case 'pockymoe':
      return translate("devices.managedByPockymoe");
    case 'npm':
      return translate("devices.npmGlobalPackage");
    case 'homebrew':
      return 'Homebrew';
    case 'native':
      return translate("devices.selfUpdating");
    case 'app':
      return translate("devices.desktopApp");
    case 'manual':
      return translate("devices.installedManually");
    default:
      return manager;
  }
}
type Supervisor = SupervisorManagementStatus & { job?: Job | undefined };
const active = (job?: Job) => isSupervisorJobActive(job as SupervisorManagementJob | undefined);
const button =
  'host-secondary-button inline-flex min-h-9 items-center justify-center gap-1.5 rounded-md border px-2.5 text-xs disabled:opacity-50';
// A Supervisor job that ended without doing its work.
const failedPhases: readonly string[] = FAILED_SUPERVISOR_JOB_PHASES;
// Remembered per device for the session so reopening the tab keeps the same harness.
const selectedHarnessByDevice = new Map<string, string>();
onDeviceResourceCacheClear(() => {
  selectedHarnessByDevice.clear();
});

const isOwnerDenied = (caught: unknown) => caught instanceof ApiError && caught.statusCode === 403;
const errorText = (caught: unknown) => (caught instanceof Error ? caught.message : String(caught));

function displayHomePath(path: string): string | undefined {
  const shortened = path.replace(/^\/(?:home|Users)\/[^/]+\//, '~/');
  return shortened !== path ? shortened : undefined;
}

function antigravityLocationLabel(location: AntigravitySignInLocation): string {
  switch (location) {
    case 'keyring':
      return translate('devices.antigravityLocationKeyring');
    case 'file':
      return translate('devices.antigravityLocationFile');
    case 'both':
      return translate('devices.antigravityLocationBoth');
    case 'none':
      return translate('devices.antigravityLocationNone');
  }
}

function antigravityLocationDot(location: AntigravitySignInLocation, enabled: boolean): string {
  if (location === 'file' || location === 'both') return statusDot.ready;
  if (location === 'keyring') return enabled ? statusDot.adapter : statusDot.ready;
  return statusDot.missing;
}

function AntigravityFileStorageControl({
  apiRoot,
  storage,
  disabled,
  canSignIn,
  onSignIn,
  onUpdated,
}: {
  apiRoot: string;
  storage: AntigravityFileTokenStorage;
  disabled: boolean;
  canSignIn: boolean;
  onSignIn: () => void;
  onUpdated: (next: AntigravityFileTokenStorage) => void;
}) {
  const switchId = useId();
  const [optimistic, setOptimistic] = useState<boolean | null>(null);
  const [saving, setSaving] = useState(false);
  const [saved, setSaved] = useState(false);
  const [saveError, setSaveError] = useState<{ message: string; retry: () => void } | null>(null);
  const inFlight = useRef(false);

  useEffect(() => {
    if (!saved) return;
    const timer = window.setTimeout(() => setSaved(false), 2500);
    return () => window.clearTimeout(timer);
  }, [saved]);

  const enabled = optimistic ?? storage.enabled;

  const toggle = async (next: boolean) => {
    if (inFlight.current) return;
    inFlight.current = true;
    setOptimistic(next);
    setSaving(true);
    setSaved(false);
    setSaveError(null);
    try {
      const updated = await request<AntigravityFileTokenStorage>(
        `${apiRoot}/management/harnesses/antigravity/settings`,
        {
          method: 'PATCH',
          body: JSON.stringify({ fileTokenStorage: next }),
        },
      );
      onUpdated(updated);
      setOptimistic(null);
      setSaved(true);
    } catch (cause) {
      setOptimistic(null);
      setSaveError({
        message: errorText(cause),
        retry: () => void toggle(next),
      });
    } finally {
      inFlight.current = false;
      setSaving(false);
    }
  };

  return (
    <div
      className="settings-card settings-card-rows mt-3"
      data-testid="antigravity-file-signin-card"
    >
      <div
        className="settings-row is-toggle"
        data-testid="antigravity-file-signin-toggle"
        data-off={!enabled || undefined}
      >
        <div className="settings-row-copy">
          <label htmlFor={switchId} className="settings-row-label cursor-pointer">
            {translate('devices.antigravityFileSignInLabel')}
          </label>
          <p id={`${switchId}-hint`} className="settings-note settings-row-desc">
            {translate('devices.antigravityFileSignInTradeoff')}
          </p>
        </div>
        <span className="settings-row-control">
          {saved && !saveError ? (
            <span role="status" className="text-xs font-medium text-[var(--status-success-fg)]">
              {translate('devices.antigravitySaved')}
            </span>
          ) : null}
          {saveError ? <ErrorMark message={saveError.message} onRetry={saveError.retry} /> : null}
          <input
            id={switchId}
            type="checkbox"
            role="switch"
            aria-describedby={`${switchId}-hint`}
            checked={enabled}
            aria-busy={saving || undefined}
            disabled={disabled || saving}
            onChange={(event) => void toggle(event.target.checked)}
          />
        </span>
      </div>

      <div className="settings-row is-top" data-testid="antigravity-file-signin-status">
        <div className="settings-row-copy">
          <span className="settings-row-label">
            {translate('devices.antigravitySignInLocationLabel')}
          </span>
          <p
            className="settings-row-desc flex items-center gap-1.5"
            data-testid="antigravity-signin-location"
          >
            <span
              aria-hidden
              className={`h-2 w-2 shrink-0 rounded-full ${antigravityLocationDot(storage.location, enabled)}`}
            />
            <span>{antigravityLocationLabel(storage.location)}</span>
          </p>
          {storage.path ? (
            <div className="mt-1 min-w-0 max-w-full">
              <PathChip
                path={storage.path}
                display={displayHomePath(storage.path)}
                className="max-w-full"
              />
            </div>
          ) : null}
        </div>
      </div>

      {storage.envVarIgnored ? (
        <div className="settings-row" data-testid="antigravity-env-ignored-warning">
          <div className="settings-row-copy">
            <p
              role="alert"
              className="settings-note m-0 flex items-start gap-2 text-xs leading-5 text-[var(--status-warning-fg)]"
            >
              <AlertTriangle size={14} className="mt-0.5 shrink-0" aria-hidden />
              <span>{translate('devices.antigravityEnvVarIgnored')}</span>
            </p>
          </div>
        </div>
      ) : null}

      {enabled && storage.signInRequiredForFileMode && !storage.envVarIgnored ? (
        <div className="settings-row" data-testid="antigravity-file-signin-required">
          <div className="settings-row-copy">
            <p className="settings-note m-0 text-xs leading-5 text-[var(--theme-fg)]">
              {storage.location === 'keyring'
                ? translate('devices.antigravityKeyringNeedsFileSignIn')
                : translate('devices.antigravityFileModeNeedsSignIn')}
            </p>
          </div>
          {canSignIn ? (
            <div className="settings-row-control">
              <button
                type="button"
                data-testid="antigravity-file-signin-action"
                className={`${button} harness-sign-in-needed !border-[var(--theme-accent-border)] !bg-[var(--theme-accent-soft)] !text-[var(--theme-accent-strong)]`}
                disabled={disabled}
                onClick={onSignIn}
              >
                <LogIn size={13} />
                {translate('devices.signIn')}
              </button>
            </div>
          ) : null}
        </div>
      ) : null}
    </div>
  );
}
/** `supervisor` is the hub maintenance block alone (a Treer Agent UI): status,
 *  Check, Update and Restart, without harnesses, jobs or device templates. */
export function RuntimeManagement({
  view = 'all',
  deviceId: explicitDeviceId,
}: {
  view?: 'all' | 'device' | 'harnesses' | 'supervisor';
  /** Names the device (null: this Supervisor); without it, the page's device or the one chosen in the settings window. */
  deviceId?: string | null;
}) {
  const { locale: i18nLocale } = useI18n();
  const { deviceId, missing } = useSettingsDevice(explicitDeviceId);
  // The settings window asks for the device (SettingsDeviceBar); there is nothing to manage yet.
  if (missing) return null;
  // The device's identity owns both the state and requests. Never fall back to a
  // remembered device, or retain another device's open update confirmation.
  return (
    <DeviceRuntimeManagement
      view={view}
      deviceId={deviceId ?? null}
      key={deviceId ?? 'local'}
      apiRoot={
        deviceId ? `relay/devices/${encodeURIComponent(deviceId)}/api` : 'api'
      }
    />
  );
}

function DeviceRuntimeManagement({
  apiRoot,
  view,
  deviceId,
}: {
  apiRoot: string;
  deviceId: string | null;
  view: 'all' | 'device' | 'harnesses' | 'supervisor';
}) {
  const { locale: i18nLocale } = useI18n();
  const deviceKey = deviceId ?? 'local';
  const showSupervisor = view !== 'harnesses';
  const showHarnesses = view !== 'device' && view !== 'supervisor';
  const [preferredHarness, setPreferredHarness] = useState<string | null>(
    () => selectedHarnessByDevice.get(deviceKey) ?? null,
  );
  const selectHarness = (id: string) => {
    selectedHarnessByDevice.set(deviceKey, id);
    setPreferredHarness(id);
  };
  const api = useCallback(
    <T,>(path: string, action?: unknown) =>
      request<T>(
        `${apiRoot}/management/${path}`,
        action
          ? { method: 'POST', body: JSON.stringify(action) }
          : { cache: 'no-store' },
      ),
    [apiRoot],
  );

  const supervisorRes = useDeviceResource<Supervisor>(
    deviceId,
    'management/supervisor',
    () => fetchSupervisorManagement<Supervisor>(deviceId),
    { enabled: showSupervisor },
  );

  const harnessesRes = useDeviceResource<Harness[]>(
    deviceId,
    'management/harnesses',
    () => fetchHarnessesManagement<Harness>(deviceId),
    { enabled: showHarnesses },
  );

  const supervisor = supervisorRes.data ?? null;
  const harnesses = harnessesRes.data ?? [];
  const [jobs, setJobs] = useState<Record<string, Job>>(() =>
    Object.fromEntries(
      harnesses.filter((row) => row.job).map((row) => [row.id, row.job!]),
    ),
  );
  useEffect(() => {
    if (!harnessesRes.data) return;
    setJobs(
      Object.fromEntries(
        harnessesRes.data.filter((row) => row.job).map((row) => [row.id, row.job!]),
      ),
    );
  }, [harnessesRes.data]);

  // Where a failure shows: by Check updates, by a harness's Restart, or in the open confirmation.
  const [error, setError] = useState<{ at: 'check' | 'dialog' | `restart:${string}`; message: string } | null>(null);
  const [busy, setBusy] = useState(false);
  const [reconnectSince, setReconnectSince] = useState<number | null>(null);
  const [signIn, setSignIn] = useState<{ id: string; name: string } | null>(null);
  const [dshConsoleOpen, setDshConsoleOpen] = useState(false);
  const openSettingsDshConsole = useCallback(async () => {
    const response = await api<{ console?: DshConsoleTarget }>('harnesses/deepseek/console', {});
    if (!response?.console) {
      throw new Error(translate('settings.dshConsoleUnavailable'));
    }
    return response.console;
  }, [api]);
  const resolveSettingsDshConsoleUrl = useCallback(
    (target: DshConsoleTarget) => dshConsoleUrl('settings', target, deviceId),
    [deviceId],
  );
  const [clockElement, setClockElement] = useState<HTMLElement | null>(null);
  const clock = useVisibleClock(showSupervisor || reconnectSince !== null, 1000, clockElement);
  const [confirm, setConfirm] = useState<{
    id?: string;
    action?: 'restart';
    installing?: boolean;
    legacyInstall?: boolean;
    component?: string;
    name: string;
    command?: string | undefined;
  } | null>(null);

  const { reload: reloadSupervisorResource, set: setSupervisorResource } = supervisorRes;
  const { reload: reloadHarnessesResource, set: setHarnessesResource } = harnessesRes;
  const reloadSupervisor = useCallback(() => {
    void reloadSupervisorResource();
  }, [reloadSupervisorResource]);
  const reloadHarnesses = useCallback(() => {
    void reloadHarnessesResource();
  }, [reloadHarnessesResource]);
  const reloadAll = useCallback(async () => {
    await Promise.all([
      showSupervisor ? reloadSupervisorResource() : Promise.resolve(),
      showHarnesses ? reloadHarnessesResource() : Promise.resolve(),
    ]);
  }, [showSupervisor, showHarnesses, reloadSupervisorResource, reloadHarnessesResource]);

  const ownerDenied = isOwnerDenied(supervisorRes.error) || isOwnerDenied(harnessesRes.error);
  const supervisorLoadError =
    showSupervisor && supervisorRes.error && !isOwnerDenied(supervisorRes.error)
      ? errorText(supervisorRes.error)
      : null;
  const harnessesLoadError =
    showHarnesses && harnessesRes.error && !isOwnerDenied(harnessesRes.error)
      ? errorText(harnessesRes.error)
      : null;

  const pending = Object.values(jobs).some(active) || active(supervisor?.job);
  useEffect(() => {
    if (!pending) return;
    let stopped = false;
    let polling = false;
    const timer = window.setInterval(async () => {
      if (polling) return;
      polling = true;
      try {
        const [j, s] = await Promise.all([
          showHarnesses ? api<Record<string, Job>>('jobs') : Promise.resolve<Record<string, Job>>({}),
          showSupervisor ? api<Supervisor>('supervisor') : Promise.resolve<Supervisor | null>(null),
        ]);
        if (stopped) return;
        setReconnectSince(null);
        if (showHarnesses) setJobs(j);
        if (s) {
          setSupervisorResource((previous) => ({
            ...previous,
            ...s,
            job: s.job,
            observedAt: performance.now(),
          }));
        }
        if (!Object.values(j).some(active) && !active(s?.job)) {
          await reloadAll();
        }
      } catch {
        /* Temporary disconnect during supervisor replacement; keep polling. */
        const lostAt = Date.now();
        if (!stopped) setReconnectSince((previous) => previous ?? lostAt);
      } finally {
        polling = false;
      }
    }, 2500);
    return () => {
      stopped = true;
      clearInterval(timer);
    };
  }, [pending, showHarnesses, showSupervisor, api, setSupervisorResource, reloadAll]);
  async function act(id: string, action: string, component = 'base') {
    setBusy(true);
    setError(null);
    try {
      await api(`harnesses/${encodeURIComponent(id)}`, { action, component });
      setJobs((prev) => ({ ...prev, [id]: { state: 'running', action } }));
      setConfirm(null);
    } catch (e) {
      setError({
        at: action === 'restart' ? `restart:${id}` : 'dialog',
        message: e instanceof Error ? e.message : translate("devices.unableToManageHarness"),
      });
    } finally {
      setBusy(false);
    }
  }
  async function supervisorAction(action: 'check' | 'update' | 'restart') {
    setBusy(true);
    setError(null);
    try {
      const next = await api<Supervisor>(`supervisor/${action}`, {});
      supervisorRes.set((previous) => ({
        ...previous,
        ...next,
        observedAt: performance.now(),
      }));
      if (
        (action === 'update' && next.canUpdate) ||
        (action === 'restart' && next.canRestart)
      )
        setConfirm(null);
    } catch (e) {
      setError({
        at: action === 'check' ? 'check' : 'dialog',
        message: e instanceof Error ? e.message : translate("devices.unableToUpdateSupervisor"),
      });
    } finally {
      setBusy(false);
    }
  }
  async function installLegacyAdapter(id: string) {
    setBusy(true);
    setError(null);
    try {
      await request(
        `${apiRoot}/agent-runtimes/acp/install?agentId=${encodeURIComponent(id)}`,
        {
          method: 'POST',
          body: JSON.stringify({}),
        },
      );
      setConfirm(null);
      await reloadAll();
    } catch (error) {
      setError({
        at: 'dialog',
        message: translate("devices.olderSupervisorsInstallThroughTheSystemNpm", { value1: error instanceof Error ? error.message : translate("devices.adapterInstallationFailed") }),
      });
    } finally {
      setBusy(false);
    }
  }
  function installation(row: Harness, data: Installation, component: 'base' | 'adapter') {
    const missing = data.installed === false;
    const blocked = component === 'adapter' && harnessStatus(row) === 'missing';
    const command = component === 'base' ? row.baseCommand : row.adapterCommand;
    const source = managerLabel(data.manager);
    const hint = blocked
      ? translate("devices.installTheCommandLineToolFirst")
      : missing && component === 'base'
        ? [
            translate("devices.commandNotFoundOnPath", { value1: row.baseCommand ?? row.name }),
            data.reason,
          ]
            .filter(Boolean)
            .join(' ')
        : data.legacyInstall
          ? data.reason
          : !missing && !data.canUpdate
            ? data.manager === 'app'
              ? translate("devices.updateTheDesktopApp")
              : data.manager === 'manual'
                ? translate("devices.updateWithItsOwnInstaller")
                : data.reason
            : undefined;
    return (
      <li className="flex min-w-0 flex-wrap items-start justify-between gap-x-3 gap-y-2 py-3">
        <div className="min-w-0 flex-1 text-xs text-[var(--theme-fg-muted)]">
          <p className="font-medium text-[var(--theme-fg)]">
            {component === 'base'
              ? translate("devices.commandLineTool")
              : translate("devices.aCPAdapter_7d3feb")}
            {command && (
              <code className="ml-1.5 font-mono text-[11px] font-normal text-[var(--theme-fg-muted)]">
                {command}
              </code>
            )}
          </p>
          <p className="mt-0.5">
            {missing
              ? translate("devices.notInstalled")
              : [data.version ?? translate("devices.versionUnavailable"), source]
                  .filter(Boolean)
                  .join(' · ')}
          </p>
          {!missing && data.path && (
            <p
              className="mt-0.5 break-all font-mono text-[11px]"
              title={data.resolvedPath}
            >
              {data.path}
            </p>
          )}
          {/* A blocked component's reason sits on the mark after its greyed button. */}
          {hint && !blocked && <p className="mt-1 leading-5">{hint}</p>}
        </div>
        {(data.canUpdate || data.canInstall) && (
          <span className="flex items-center gap-1">
            <button
              className={button}
              disabled={busy || active(jobs[row.id]) || blocked}
              aria-label={`${missing ? translate("devices.install") : translate("devices.update")} ${row.name}${component === 'adapter' ? ' adapter' : ''}`}
              onClick={() =>
                setConfirm({
                  id: row.id,
                  name: row.name,
                  component,
                  installing: missing,
                  legacyInstall: data.legacyInstall ?? false,
                  command: data.updateCommand,
                })
              }
            >
              <Download size={13} />
              {missing ? translate("devices.install") : translate("devices.update")}
            </button>
            {blocked && hint && <ErrorMark kind="unavailable" message={hint} />}
          </span>
        )}
      </li>
    );
  }
  function row(h: Harness) {
    const job = jobs[h.id];
    const status = harnessStatus(h);
    const signInNeeded =
      status !== 'missing' &&
      (Boolean(h.signInRequired) || h.accountStatus === 'notSignedIn' ||
        (job?.action === 'signIn' && job.signedIn === false) ||
        Boolean(h.fileTokenStorage?.enabled && h.fileTokenStorage.signInRequiredForFileMode));
    const accountLabel = h.account?.email || h.account?.name;
    return (
      <div
        key={h.id}
        className="settings-harness-row min-w-0 border-t border-[var(--theme-border)] py-3"
      >
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="min-w-0">
            <div className="flex items-center gap-1">
              <h4 className="text-sm font-medium">{h.name}</h4>
              {/* The last install, update or restart on the device failed. */}
              {job?.error && !active(job) && (
                <ErrorMark message={translate("devices.lastOperationFailed", { value1: job.error })} />
              )}
            </div>
            <p className="mt-0.5 flex items-center gap-1.5 text-xs text-[var(--theme-fg-muted)]" title={h.signInRequired ?? undefined}>
              <span aria-hidden className={`h-2 w-2 shrink-0 rounded-full ${signInNeeded ? statusDot.adapter : statusDot[status]}`} />
              {signInNeeded ? translate('devices.signInNeeded') : statusText(status)}
            </p>
            {status !== 'missing' && h.accountStatus && h.accountStatus !== 'unknown' && (
              <p className="mt-0.5 truncate text-[11px] leading-4 text-[var(--theme-fg-muted)]" data-testid="harness-account-status">
                {h.accountStatus === 'signedIn'
                  ? `${translate('devices.signedIn')}${accountLabel ? ` · ${accountLabel}` : ''}`
                  : translate('devices.notSignedInYet')}
              </p>
            )}
          </div>
          <span className="flex flex-wrap items-center gap-2">
          {/* Only harnesses whose catalog names a checked sign-in command. */}
          {status !== 'missing' && h.signInCommand && (
            <button
              className={`${button} ${signInNeeded ? 'harness-sign-in-needed !border-[var(--theme-accent-border)] !bg-[var(--theme-accent-soft)] !text-[var(--theme-accent-strong)]' : ''}`}
              disabled={busy || active(job)}
              title={h.signInCommand}
              aria-label={translate('devices.signInTo', { value1: h.name })}
              onClick={() => setSignIn({ id: h.id, name: h.name })}
            >
              <LogIn size={13} />
              {translate('devices.signIn')}
            </button>
          )}
          {status !== 'missing' && h.id === 'deepseek' && (
            <button
              type="button"
              className={button}
              disabled={busy || active(job)}
              title={translate('settings.dshConsoleSettingsHint')}
              aria-label={translate('settings.dshOpenConsole')}
              onClick={() => setDshConsoleOpen(true)}
            >
              <AppWindow size={13} />
              {translate('settings.dshOpenConsole')}
            </button>
          )}
          {status !== 'missing' && (
            <button
              className={button}
              disabled={busy || active(job)}
              title={translate("devices.reloadThisHarnessSConfigurationOtherHarnesses")}
              aria-label={translate("devices.restart", { value1: h.name })}
              onClick={() => void act(h.id, 'restart')}
            >
              <RotateCw size={13} />
              {translate("devices.restart_b134bd")}</button>
          )}
          {error?.at === `restart:${h.id}` && <ErrorMark message={error.message} />}
          </span>
        </div>
        <ul
          aria-label={translate("devices.harnessComponents", { value1: h.name })}
          className="mt-3 divide-y divide-[var(--theme-border)] rounded-lg border border-[var(--theme-border)] px-3"
        >
          {installation(
            h,
            h.base ?? {
              installed: false,
              path: '',
              resolvedPath: '',
              manager: '',
              canUpdate: false,
            },
            'base',
          )}
          {(h.adapter || h.transport === 'adapter') &&
            installation(
              h,
              h.adapter ?? {
                installed: false,
                canInstall: true,
                legacyInstall: true,
                path: '',
                resolvedPath: '',
                manager: '',
                canUpdate: false,
                reason:
                  translate("devices.adapterNotDetectedThisOlderSupervisorUses"),
              },
              'adapter',
            )}
        </ul>
        {status !== 'missing' && h.id === 'antigravity' && h.fileTokenStorage ? (
          <AntigravityFileStorageControl
            apiRoot={apiRoot}
            storage={h.fileTokenStorage}
            disabled={busy || active(job)}
            canSignIn={Boolean(h.signInCommand)}
            onSignIn={() => setSignIn({ id: h.id, name: h.name })}
            onUpdated={(updated) => {
              setHarnessesResource((previous) =>
                (previous ?? []).map((entry) =>
                  entry.id === 'antigravity'
                    ? { ...entry, fileTokenStorage: updated }
                    : entry,
                ),
              );
            }}
          />
        ) : null}
        {job && !(job.error && !active(job)) && (
          <p
            role="status"
            className="mt-2 text-xs text-[var(--theme-fg-muted)]"
          >
            {job.action === 'signIn'
              ? active(job)
                ? translate('devices.checkingSignIn')
                : job.signedIn
                  ? job.fileStorageIgnored
                    ? translate('devices.antigravityEnvVarIgnored')
                    : translate('devices.signedIn')
                  : translate('devices.notSignedInYet')
              : job.error
              ? translate("devices.lastOperationFailed", { value1: job.error })
              : (active(job)
                ? `${job.action === 'install' ? translate("devices.installing") : job.action === 'update' ? translate("devices.updating") : translate("devices.restarting")}…`
                : job.connectionVerified
                  ? translate("devices.aCPConnectionVerified")
                  : translate("devices.configurationReloadsOnTheNextTurn", { value1: job.action === 'update' && job.component === 'base' ? translate("devices.baseComponentUpdateCompleted") : translate("devices.completed") }))}
          </p>
        )}
      </div>
    );
  }
  if (ownerDenied)
    return (
      <section className="py-5" aria-label={translate("devices.runtimeManagement")}>
        <h3 className="settings-section-title">Supervisor</h3>
        <p className="mt-2 text-xs text-[var(--theme-fg-muted)]">
          {translate("devices.onlyTheDeviceOwnerCanManageOr")}</p>
      </section>
    );
  const seconds =
    supervisor?.uptimeSeconds !== undefined
      ? supervisor.uptimeSeconds +
        Math.max(
          0,
          Math.floor(
            (performance.now() - (supervisor.observedAt ?? performance.now())) /
              1000,
          ),
        )
      : supervisor?.startedAt
        ? Math.max(
            0,
            Math.floor((clock - Date.parse(supervisor.startedAt)) / 1000),
          )
        : undefined;
  const uptime =
    seconds === undefined
      ? null
      : formatUptime(seconds);
  const selectedHarness =
    (preferredHarness && harnesses.some((h) => h.id === preferredHarness) ? preferredHarness : null) ??
    (harnesses.some((h) => h.id === 'codex') ? 'codex' : null) ??
    harnesses[0]?.id ??
    null;

  return (
    <section ref={setClockElement} className="min-w-0 py-1" aria-label={translate("devices.runtimeManagement")}>
      {showSupervisor && (
        <>
          <div className="flex flex-wrap items-center justify-between gap-3">
            <div>
              <div className="flex items-center gap-1">
                <h3 className="settings-section-title">Supervisor</h3>
                {supervisorLoadError && (
                  <ErrorMark message={supervisorLoadError} onRetry={reloadSupervisor} />
                )}
                {supervisor?.job && failedPhases.includes(supervisor.job.phase ?? '') && !reconnectSince && (
                  <ErrorMark message={supervisorJobText(supervisor.job) ?? ''} />
                )}
              </div>
              <p className="mt-1 text-xs text-[var(--theme-fg-muted)]">
                {supervisor?.runningVersion ? (
                  `${active(supervisor.job) ? translate("devices.version") : translate("devices.running_73989d")} ${supervisor.runningVersion}`
                ) : supervisorRes.loading ? (
                  <>
                    <span className="product-skeleton inline-block h-3.5 w-32 align-middle" aria-hidden="true" />
                    <span className="sr-only">{translate("devices.loadingVersion")}</span>
                  </>
                ) : (
                  translate("devices.unavailable")
                )}
                {supervisor?.latestVersion &&
                  translate("devices.latest", { value1: supervisor.latestVersion })}
              </p>
            </div>
            <div className="flex gap-2">
              {supervisor?.canRestart && (
                <button
                  className={button}
                  disabled={busy || active(supervisor.job)}
                  onClick={() =>
                    setConfirm({ name: 'Supervisor', action: 'restart' })
                  }
                >
                  <RotateCw size={13} /> {translate("devices.restartSupervisor")}</button>
              )}
              <button
                className={button}
                disabled={
                  busy || !supervisor?.canUpdate || active(supervisor?.job)
                }
                onClick={() => void supervisorAction('check')}
              >
                <RefreshCw size={13} />
                {translate("devices.checkUpdates")}</button>
              {error?.at === 'check' && (
                <span className="flex items-center">
                  <ErrorMark message={error.message} onRetry={() => void supervisorAction('check')} />
                </span>
              )}
              {supervisor?.latestVersion &&
                (supervisor.latestVersion !== supervisor.runningVersion ||
                  supervisor.nativeMigration ||
                  (supervisor.installedVersion &&
                    supervisor.latestVersion !==
                      supervisor.installedVersion)) &&
                supervisor.canUpdate && (
                  <button
                    className={button}
                    disabled={busy || active(supervisor.job)}
                    onClick={() => setConfirm({ name: 'Supervisor' })}
                  >
                    <Download size={13} />
                    {translate("devices.update")}</button>
                )}
            </div>
          </div>
          {uptime && (
            <p className="mt-2 text-xs text-[var(--theme-fg-muted)]">
              {translate("devices.uptime")} {uptime}
            </p>
          )}
          {supervisor?.installedVersion &&
            supervisor.installedVersion !== supervisor.runningVersion && (
              <p className="mt-2 text-xs">
                {translate("devices.installed_7bb440")} {supervisor.installedVersion}{translate("devices.running")}{' '}
                {supervisor.runningVersion}{translate("devices.checkUpdatesToBringTheInstallationAnd")}</p>
            )}
          {supervisor?.reason && (
            <p
              role="status"
              className="mt-2 text-xs text-[var(--theme-fg-muted)]"
            >
              {supervisorReasonText(supervisor.reason)}
            </p>
          )}
          {supervisor?.job && (reconnectSince || !failedPhases.includes(supervisor.job.phase ?? '')) && (
            <p role="status" className="mt-2 text-xs">
              {reconnectSince
                ? translate("devices.waitingForTheDeviceToReconnect")
                : supervisorJobText(supervisor.job)}
              {reconnectSince && clock - reconnectSince > 30_000 && (
                <span className="mt-1 block text-[var(--status-warning-fg)]">
                  {translate("devices.theDeviceHasNotReturnedYetInstallation")}</span>
              )}
              {active(supervisor.job) && (
                <span className="mt-1 block text-[var(--theme-fg-muted)]">
                  {translate("devices.controlsAreTemporarilyDisabledUntilThisOperation")}</span>
              )}
            </p>
          )}
        </>
      )}
      {showHarnesses && (
        harnessesRes.loading ? (
          <SettingsSkeleton variant="chips" />
        ) : (
          <>
            <div
              className="settings-harness-picker flex flex-wrap gap-2 pb-4"
              role="group"
              aria-label={translate("devices.chooseHarness")}
            >
              {harnesses.map((h) => {
                const status = harnessStatus(h);
                return (
                  <button
                    key={h.id}
                    type="button"
                    aria-pressed={selectedHarness === h.id}
                    title={statusText(status)}
                    className={`inline-flex min-h-10 items-center gap-1.5 rounded-xl border px-3 text-xs transition ${selectedHarness === h.id ? 'border-[var(--theme-accent-border)] bg-[var(--theme-accent-soft)] text-[var(--theme-accent-strong)]' : 'border-[var(--theme-border)] hover:bg-[var(--theme-hover)]'}`}
                    onClick={() => selectHarness(h.id)}
                  >
                    <span aria-hidden className={`h-1.5 w-1.5 shrink-0 rounded-full ${statusDot[status]}`} />
                    {h.name}
                  </button>
                );
              })}
              {harnessesLoadError && (
                <span className="flex min-h-10 items-center">
                  <ErrorMark message={harnessesLoadError} onRetry={reloadHarnesses} />
                </span>
              )}
            </div>
            {selectedHarness ? harnesses.filter((h) => h.id === selectedHarness).map(row) : null}
          </>
        )
      )}
      {view !== 'harnesses' && view !== 'supervisor' && (
        <UpstreamManagement
          key={apiRoot + 'templates'}
          apiRoot={apiRoot}
          templatesOnly
        />
      )}

      {signIn && (
        <HarnessSignInDialog
          deviceId={deviceId}
          agentId={signIn.id}
          name={signIn.name}
          onClose={() => {
            setSignIn(null);
            reloadHarnesses();
          }}
        />
      )}
      <DshConsoleSheet
        open={dshConsoleOpen}
        onClose={() => setDshConsoleOpen(false)}
        openConsole={openSettingsDshConsole}
        deviceId={deviceId}
        resolveExternalUrl={resolveSettingsDshConsoleUrl}
      />
      {confirm && (
        <FormDialog
          title={`${confirm.action === 'restart' ? translate("devices.restart_b134bd") : confirm.installing ? translate("devices.install") : translate("devices.update")} ${confirm.name}`}
          busy={busy}
          onClose={() => {
            setConfirm(null);
            if (error?.at === 'dialog') setError(null);
          }}
          description={
            confirm.action === 'restart'
              ? translate("devices.theDeviceWillBrieflyDisconnectRunningTasks")
              : confirm.id
                ? confirm.installing
                  ? translate("devices.installThisComponentOnTheSelectedDevice")
                  : translate("devices.updateTheSelectedInstallationThenReloadIts")
                : translate("devices.theSupervisorWillBrieflyDisconnectAnIndependent")
          }
        >
          {confirm.command && (
            <code className="break-all text-xs">{confirm.command}</code>
          )}
          <div className="flex items-center gap-2">
            <button
              className="relay-button-primary min-h-11 flex-1"
              disabled={busy}
              onClick={() =>
                void (confirm.id
                  ? confirm.legacyInstall
                    ? installLegacyAdapter(confirm.id)
                    : act(
                        confirm.id,
                        confirm.installing && confirm.component === 'base'
                          ? 'install'
                          : 'update',
                        confirm.component,
                      )
                  : supervisorAction(confirm.action ?? 'update'))
              }
            >
              {busy
                ? translate("devices.starting")
                : confirm.action === 'restart'
                  ? translate("devices.restart_b134bd")
                  : confirm.installing
                    ? translate("devices.install")
                    : translate("devices.update")}
            </button>
            {error?.at === 'dialog' && !busy && <ErrorMark message={error.message} />}
          </div>
        </FormDialog>
      )}
    </section>
  );
}

// The Supervisor explains why it cannot update itself in English; show the
// reasons it is known to give in the reader's language.
const SUPERVISOR_REASONS: Record<string, TranslationKey> = {
  'This is a source or unmanaged executable. Run the GitHub setup command to install a managed native runtime.': 'devices.reasonUnmanaged',
  'Host-managed updates require a native installation and a stable native launch command. Run the GitHub setup command first.': 'devices.reasonHostManaged',
  'This Windows Device Manager device runs the retired npm package. Run the Windows setup command from the Devices page to move it to the native GitHub runtime.': 'devices.reasonRetiredNpmWindows',
  'This device still runs from the retired npm package. Update installs the native GitHub runtime and moves its service to it.': 'devices.reasonRetiredNpm',
};

function supervisorReasonText(reason: string) {
  const key = SUPERVISOR_REASONS[reason];
  return key ? translate(key) : reason;
}

/** The two largest units, in the reader's language (「3 天 4 小时」, 「25 分钟」). */
function formatUptime(seconds: number) {
  const days = Math.floor(seconds / 86400), hours = Math.floor(seconds / 3600) % 24, minutes = Math.floor(seconds / 60) % 60;
  if (days > 0) return translate('devices.uptimeDaysHours', { days: formatNumber(days), hours: formatNumber(hours) });
  if (hours > 0) return translate('devices.uptimeHoursMinutes', { hours: formatNumber(hours), minutes: formatNumber(minutes) });
  return translate('devices.uptimeMinutes', { minutes: formatNumber(Math.max(minutes, seconds > 0 ? 1 : 0)) });
}
