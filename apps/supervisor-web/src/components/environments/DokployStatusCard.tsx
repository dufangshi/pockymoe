import { useCallback, useEffect, useRef, useState, type ReactNode } from 'react';
import { ChevronRight, Download, Plug, RefreshCw, Upload } from 'lucide-react';
import { ErrorMark } from '@pockymoe/thread-ui';
import { useI18n } from '@pockymoe/thread-ui/i18n';
import {
  fetchDokployStatus,
  installDokploy,
  updateDokploy,
  type DokployJobDto,
  type DokployStatusDto,
  type DokployStatusState,
} from '../../lib/environmentApi';
import { environmentText as et } from '../../lib/environmentI18n';
import { EnvironmentConfirmation } from './EnvironmentConfirmation';
import { environmentError } from './model';
import { SectionHeading, Tag } from './ui';

export function useDokployStatus(
  deviceId: string | null | undefined,
  onJobSettled?: () => void,
) {
  const [status, setStatus] = useState<DokployStatusDto | null>(null);
  const [loading, setLoading] = useState(true);
  const [refreshing, setRefreshing] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const previousJobState = useRef<DokployJobDto['state'] | null>(null);

  const load = useCallback(
    async (manual = false, signal?: AbortSignal) => {
      if (manual) setRefreshing(true);
      try {
        const next = await fetchDokployStatus(deviceId, signal);
        if (signal?.aborted) return;
        const prev = previousJobState.current;
        previousJobState.current = next.job?.state ?? null;
        setStatus(next);
        setError(null);
        if (prev === 'running' && next.job && next.job.state !== 'running') {
          onJobSettled?.();
        }
      } catch (cause) {
        if (signal?.aborted) return;
        if (manual || !status) {
          setError(environmentError(cause, 'loadFailed'));
        }
      } finally {
        if (!signal?.aborted) {
          setLoading(false);
          setRefreshing(false);
        }
      }
    },
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [deviceId, onJobSettled],
  );

  useEffect(() => {
    const controller = new AbortController();
    setLoading(true);
    void load(false, controller.signal);
    return () => controller.abort();
  }, [load]);

  const jobRunning = status?.job?.state === 'running';
  useEffect(() => {
    if (!jobRunning) return;
    const timer = window.setInterval(() => {
      if (document.visibilityState !== 'hidden') void load(false);
    }, 3000);
    return () => window.clearInterval(timer);
  }, [jobRunning, load]);

  return {
    status,
    setStatus,
    loading,
    refreshing,
    error,
    refresh: () => load(true),
  };
}

function stateLabelKey(state: DokployStatusState) {
  switch (state) {
    case 'running':
      return 'environments.dokploy.stateRunning' as const;
    case 'stopped':
      return 'environments.dokploy.stateStopped' as const;
    case 'unsupportedVersion':
      return 'environments.dokploy.stateUnsupported' as const;
    default:
      return 'environments.dokploy.stateNotInstalled' as const;
  }
}

function jobActionKey(action: DokployJobDto['action']) {
  switch (action) {
    case 'install':
      return 'environments.dokploy.jobActionInstall' as const;
    case 'update':
      return 'environments.dokploy.jobActionUpdate' as const;
    default:
      return 'environments.dokploy.jobActionPullImage' as const;
  }
}

/** Zero-input Dokploy status card: detection, one-step connect, install, update, and job logs. */
export function DokployStatusCard({
  status,
  refreshing,
  error,
  deviceId,
  refreshControl,
  onRefresh,
  onOpenConnect,
  onJobStarted,
}: {
  status: DokployStatusDto | null;
  refreshing: boolean;
  error: string | null;
  deviceId: string | null;
  refreshControl?: ReactNode;
  onRefresh(): void;
  onOpenConnect(): void;
  onJobStarted(job: DokployJobDto): void;
}) {
  const { t } = useI18n();
  const [confirmKind, setConfirmKind] = useState<'install' | 'update' | null>(null);
  const [busy, setBusy] = useState(false);
  const [actionError, setActionError] = useState<string | null>(null);

  const jobRunning = status?.job?.state === 'running';

  const runJob = async (kind: 'install' | 'update') => {
    if (busy || jobRunning) return;
    setBusy(true);
    setActionError(null);
    try {
      const job =
        kind === 'install'
          ? await installDokploy(deviceId)
          : await updateDokploy(status?.recommendedVersion, deviceId);
      onJobStarted(job);
      setConfirmKind(null);
    } catch (cause) {
      setActionError(environmentError(cause, 'operationFailed'));
    } finally {
      setBusy(false);
    }
  };

  if (!status && !error) return null;

  const hint = !status
    ? null
    : status.state === 'notInstalled'
      ? t('environments.dokploy.notInstalledHint')
      : status.state === 'stopped'
        ? t('environments.dokploy.stoppedHint')
        : status.state === 'unsupportedVersion'
          ? t('environments.dokploy.unsupportedHint', {
              value1: status.version ?? '?',
              value2: status.supportedVersionRange,
              value3: status.recommendedVersion,
            })
          : !status.connected
            ? t('environments.dokploy.runningUnconnectedHint')
            : null;

  return (
    <section
      className="env-section"
      aria-label={t('environments.dokploy.heading')}
      data-testid="dokploy-status-card"
    >
      <SectionHeading title={t('environments.dokploy.heading')}>
        {error && <ErrorMark message={error} onRetry={onRefresh} />}
        {refreshControl ?? (
          <button
            type="button"
            className="env-icon-button"
            aria-label={et('refresh')}
            title={et('refresh')}
            disabled={refreshing}
            onClick={onRefresh}
          >
            <RefreshCw aria-hidden="true" />
          </button>
        )}
      </SectionHeading>
      {status && (
        <div className="env-group env-dokploy-card" data-dokploy-state={status.state}>
          <div className="env-dokploy-head">
            <div className="env-dokploy-main">
              <div className="env-dokploy-title-line">
                <span className="env-dokploy-state" data-dokploy-state={status.state}>
                  <span className="env-dokploy-dot" aria-hidden="true" />
                  <span>{t(stateLabelKey(status.state))}</span>
                </span>
                {status.version && (
                  <Tag tone={status.state === 'unsupportedVersion' ? 'warning' : 'neutral'}>
                    {t('environments.dokploy.version', { value1: status.version })}
                  </Tag>
                )}
                <Tag tone={status.connected ? 'success' : 'neutral'}>
                  {t(
                    status.connected
                      ? 'environments.dokploy.connected'
                      : 'environments.dokploy.notConnected',
                  )}
                </Tag>
                {status.updateAvailable && status.state !== 'unsupportedVersion' && (
                  <Tag tone="accent">
                    {t('environments.dokploy.updateAvailable', {
                      value1: status.recommendedVersion,
                    })}
                  </Tag>
                )}
              </div>
              <div className="env-row-meta">
                {status.localUrl && (
                  <span>
                    {t('environments.dokploy.detectedAt', { value1: status.localUrl })}
                  </span>
                )}
                <span>
                  {t(
                    status.dockerAvailable
                      ? 'environments.dokploy.dockerReady'
                      : 'environments.dokploy.dockerUnavailable',
                  )}
                </span>
                <span>
                  {t('environments.dokploy.versionRange', {
                    value1: status.supportedVersionRange,
                  })}
                </span>
              </div>
            </div>
            <div className="env-dokploy-actions">
              {status.state === 'running' && !status.connected && (
                <button
                  type="button"
                  className="env-button is-primary"
                  disabled={busy || jobRunning}
                  onClick={onOpenConnect}
                >
                  <Plug aria-hidden="true" />
                  {t('environments.dokploy.connectAction')}
                </button>
              )}
              {status.canInstall && (
                <button
                  type="button"
                  className="env-button is-primary"
                  disabled={busy || jobRunning}
                  onClick={() => {
                    setActionError(null);
                    setConfirmKind('install');
                  }}
                >
                  <Download aria-hidden="true" />
                  {t('environments.dokploy.installAction')}
                </button>
              )}
              {status.canUpdate &&
                (status.updateAvailable || status.state === 'unsupportedVersion') && (
                  <button
                    type="button"
                    className={`env-button${status.state === 'unsupportedVersion' ? ' is-primary' : ''}`}
                    disabled={busy || jobRunning}
                    onClick={() => {
                      setActionError(null);
                      setConfirmKind('update');
                    }}
                  >
                    <Upload aria-hidden="true" />
                    {t('environments.dokploy.updateAction', {
                      value1: status.recommendedVersion,
                    })}
                  </button>
                )}
              {actionError && !confirmKind && <ErrorMark message={actionError} />}
            </div>
          </div>
          {hint && <p className="env-group-note">{hint}</p>}
          {status.job && <DokployJobPanel job={status.job} />}
        </div>
      )}
      <EnvironmentConfirmation
        open={confirmKind === 'install'}
        title={t('environments.dokploy.installTitle')}
        description={
          status
            ? `${t('environments.dokploy.installBody')}\n${t('environments.dokploy.commandLabel')}: ${status.installCommand}`
            : t('environments.dokploy.installBody')
        }
        confirmLabel={t('environments.dokploy.installConfirm')}
        tone="primary"
        busy={busy}
        busyLabel={et('working')}
        error={actionError}
        onCancel={() => {
          if (!busy) {
            setConfirmKind(null);
            setActionError(null);
          }
        }}
        onConfirm={() => void runJob('install')}
      />
      <EnvironmentConfirmation
        open={confirmKind === 'update'}
        title={t('environments.dokploy.updateTitle', {
          value1: status?.recommendedVersion ?? '',
        })}
        description={
          status?.updateCommand
            ? `${t('environments.dokploy.updateBody')}\n${t('environments.dokploy.commandLabel')}: ${status.updateCommand}`
            : t('environments.dokploy.updateBody')
        }
        confirmLabel={t('environments.dokploy.updateConfirm')}
        busy={busy}
        busyLabel={et('working')}
        error={actionError}
        onCancel={() => {
          if (!busy) {
            setConfirmKind(null);
            setActionError(null);
          }
        }}
        onConfirm={() => void runJob('update')}
      />
    </section>
  );
}

function DokployJobPanel({ job }: { job: DokployJobDto }) {
  const { t } = useI18n();
  const actionLabel = t(jobActionKey(job.action));
  const summary =
    job.state === 'running'
      ? t('environments.dokploy.jobRunning', { value1: actionLabel })
      : job.state === 'succeeded'
        ? t('environments.dokploy.jobSucceeded', { value1: actionLabel })
        : t('environments.dokploy.jobFailed', { value1: actionLabel });
  return (
    <div className="env-dokploy-job" data-job-state={job.state} data-testid="dokploy-job">
      <div className="env-dokploy-job-head">
        <span className={job.state === 'succeeded' ? 'env-ok' : 'env-dokploy-job-label'}>
          {summary}
        </span>
        {job.state === 'failed' && job.error && (
          <ErrorMark message={summary} detail={job.error} announce={false} />
        )}
      </div>
      <code className="env-dokploy-command">{job.command}</code>
      {job.logs && (
        <details className="env-technical" open={job.state === 'failed'}>
          <summary>
            <ChevronRight aria-hidden="true" />
            {t('environments.dokploy.jobLogs')}
          </summary>
          <pre className="env-dokploy-logs">{job.logs}</pre>
        </details>
      )}
    </div>
  );
}
