import { useEffect, useMemo, useState } from 'react';
import { ArrowUpCircle, CheckCircle2, RefreshCw, X } from 'lucide-react';
import { ErrorMark, StatusMark } from '@pockymoe/thread-ui';
import { useI18n } from '@pockymoe/thread-ui/i18n';
import { FormDialog } from '../../components/FormDialog';
import type {
  BatchClassification,
  BatchDeviceInput,
  BatchDeviceProgress,
} from './batchUpdate';
import type { BatchRunState } from './useBatchSupervisorUpdate';

export function batchPhaseLabel(
  progress: BatchDeviceProgress,
  t: ReturnType<typeof useI18n>['t'],
): string {
  switch (progress.phase) {
    case 'checking':
      return t('desktopDevices.updateAllPhaseChecking');
    case 'queued':
      return progress.runsLast
        ? t('desktopDevices.updateAllPhaseQueuedLast')
        : t('desktopDevices.updateAllPhaseQueued');
    case 'downloading':
      return progress.targetVersion
        ? t('desktopDevices.updateAllPhaseDownloading', { version: progress.targetVersion })
        : t('desktopDevices.updateAllPhaseDownloadingPlain');
    case 'restarting':
      return t('desktopDevices.updateAllPhaseRestarting');
    case 'verifying':
      return t('desktopDevices.updateAllPhaseVerifying', {
        version: progress.targetVersion || progress.runningVersion || '',
      });
    case 'done':
      return t('desktopDevices.updateAllPhaseDone', {
        version: progress.runningVersion || progress.targetVersion || '',
      });
    case 'failed':
      return t('desktopDevices.updateAllPhaseFailed');
  }
}

export function UpdateAllDevicesButton({
  ownedDevices,
  classification,
  checking,
  checkedAt,
  run,
  onOpenDialog,
  onFocusSummary,
  onCheckAgain,
}: {
  ownedDevices: readonly BatchDeviceInput[];
  classification: BatchClassification;
  checking: boolean;
  checkedAt: number | null;
  run: BatchRunState | null;
  onOpenDialog: () => void;
  onFocusSummary: () => void;
  onCheckAgain: () => void;
}) {
  const { t } = useI18n();
  if (ownedDevices.length === 0) return null;

  if (run?.active) {
    const items = run.order.map((id) => run.devices[id]).filter(Boolean) as BatchDeviceProgress[];
    const settled = items.filter((item) => item.phase === 'done' || item.phase === 'failed').length;
    return (
      <button
        type="button"
        className="relay-button-secondary pd-update-all-button is-running"
        onClick={onFocusSummary}
      >
        <ArrowUpCircle size={13} aria-hidden />
        <span>
          {t('desktopDevices.updateAllRunning', {
            done: settled,
            total: items.length,
          })}
        </span>
      </button>
    );
  }

  const updatableCount = classification.updatable.length;
  const onlineOwnedCount = ownedDevices.filter((d) => d.connected).length;

  if (updatableCount > 0) {
    return (
      <button
        type="button"
        className="relay-button-secondary pd-update-all-button is-available"
        onClick={onOpenDialog}
      >
        <ArrowUpCircle size={13} aria-hidden />
        <span>{t('desktopDevices.updateAllCount', { count: updatableCount })}</span>
      </button>
    );
  }

  if (checking && checkedAt === null && onlineOwnedCount > 0) {
    return (
      <button
        type="button"
        className="relay-button-secondary pd-update-all-button"
        disabled
        aria-busy="true"
      >
        <RefreshCw size={13} className="request-spin" aria-hidden />
        <span>{t('desktopDevices.updateAllChecking')}</span>
      </button>
    );
  }

  const ownedSkipped = classification.skipped.filter((row) => row.key.startsWith('owned:'));
  const unavailableReason =
    onlineOwnedCount === 0
      ? t('desktopDevices.updateAllUnavailableNoOnline')
      : ownedSkipped.some((row) => row.reasonKind === 'up-to-date')
        ? t('desktopDevices.updateAllUnavailableUpToDate')
        : ownedSkipped.some((row) => row.reasonKind === 'check-failed')
          ? t('desktopDevices.updateAllUnavailableCheckFailed')
          : t('desktopDevices.updateAllUnavailableNoneEligible');

  return (
    <span className="pd-update-all-unavailable">
      <button
        type="button"
        className="relay-button-secondary pd-update-all-button"
        disabled
        aria-label={t('desktopDevices.updateAll')}
      >
        <ArrowUpCircle size={13} aria-hidden />
        <span>{t('desktopDevices.updateAll')}</span>
      </button>
      <ErrorMark
        kind="unavailable"
        message={unavailableReason}
        onRetry={onlineOwnedCount > 0 ? onCheckAgain : undefined}
        retryLabel={t('desktopDevices.updateAllCheckAgain')}
      />
    </span>
  );
}

export function UpdateAllDevicesDialog({
  open,
  checking,
  classification,
  onRecheck,
  onConfirm,
  onClose,
}: {
  open: boolean;
  checking: boolean;
  classification: BatchClassification;
  onRecheck: () => void;
  onConfirm: (selectedIds: ReadonlySet<string>) => void;
  onClose: () => void;
}) {
  const { t } = useI18n();
  const [unticked, setUnticked] = useState<ReadonlySet<string>>(() => new Set());

  // Reset unticked overrides each time the confirmation dialog opens fresh.
  useEffect(() => {
    if (open) setUnticked(new Set());
  }, [open]);

  const selectedIds = useMemo(() => {
    const next = new Set<string>();
    for (const item of classification.updatable) {
      if (!unticked.has(item.deviceId)) next.add(item.deviceId);
    }
    return next;
  }, [classification.updatable, unticked]);

  if (!open) return null;

  const totalUpdatable = classification.updatable.length;
  const selectedCount = selectedIds.size;
  const allSelected = totalUpdatable > 0 && selectedCount === totalUpdatable;

  const toggleDevice = (deviceId: string) => {
    setUnticked((prev) => {
      const next = new Set(prev);
      if (next.has(deviceId)) next.delete(deviceId);
      else next.add(deviceId);
      return next;
    });
  };

  const toggleAll = () => {
    if (allSelected) {
      setUnticked(new Set(classification.updatable.map((item) => item.deviceId)));
    } else {
      setUnticked(new Set());
    }
  };

  return (
    <FormDialog
      title={t('desktopDevices.updateAllDialogTitle')}
      description={t('desktopDevices.updateAllDialogDescription')}
      className="pd-batch-dialog"
      focusCancel
      onClose={onClose}
    >
      <div className="pd-batch-dialog-body">
        <div className="pd-batch-check-row">
          {checking ? (
            <span className="pd-batch-checking-note" role="status">
              <RefreshCw size={12} className="request-spin" aria-hidden />
              {t('desktopDevices.updateAllCheckingLatest')}
            </span>
          ) : (
            <span className="pd-batch-concurrency-note">
              {t('desktopDevices.updateAllConcurrencyNote')}
            </span>
          )}
          <button
            type="button"
            className="pd-link pd-batch-recheck"
            disabled={checking}
            onClick={onRecheck}
          >
            {t('desktopDevices.updateAllCheckAgain')}
          </button>
        </div>

        <section className="pd-batch-section" aria-label={t('desktopDevices.updateAllReadyHeading', { selected: selectedCount, total: totalUpdatable })}>
          <div className="pd-batch-section-head">
            <h3>
              {t('desktopDevices.updateAllReadyHeading', {
                selected: selectedCount,
                total: totalUpdatable,
              })}
            </h3>
            {totalUpdatable > 1 ? (
              <button type="button" className="pd-link" onClick={toggleAll}>
                {allSelected
                  ? t('desktopDevices.updateAllDeselectAll')
                  : t('desktopDevices.updateAllSelectAll')}
              </button>
            ) : null}
          </div>

          {totalUpdatable > 0 ? (
            <ul className="pd-batch-list">
              {classification.updatable.map((item) => {
                const checked = selectedIds.has(item.deviceId);
                return (
                  <li key={item.deviceId} className="pd-batch-item">
                    <label className="pd-batch-row">
                      <input
                        type="checkbox"
                        checked={checked}
                        onChange={() => toggleDevice(item.deviceId)}
                      />
                      <span className="pd-batch-row-main">
                        <span className="pd-batch-row-top">
                          <strong className="pd-batch-device-name">{item.name}</strong>
                          <span className="pd-batch-version">
                            {item.runningVersion} → {item.targetVersion}
                          </span>
                        </span>
                        {(item.runningTurns > 0 ||
                          item.nativeMigration ||
                          (item.runsLast && selectedCount > 1)) ? (
                          <span className="pd-batch-row-meta">
                            {item.runningTurns > 0 ? (
                              <span className="pd-batch-turns-note">
                                <StatusMark
                                  status="running"
                                  label={t('desktopDevices.running')}
                                />
                                {t('desktopDevices.updateAllRunningTurns', {
                                  count: item.runningTurns,
                                })}
                              </span>
                            ) : null}
                            {item.nativeMigration ? (
                              <span className="pd-batch-meta-tag">
                                {t('desktopDevices.updateAllNativeMigration')}
                              </span>
                            ) : null}
                            {item.runsLast && selectedCount > 1 ? (
                              <span className="pd-batch-meta-tag">
                                {t('desktopDevices.updateAllRunsLast')}
                              </span>
                            ) : null}
                          </span>
                        ) : null}
                      </span>
                    </label>
                  </li>
                );
              })}
            </ul>
          ) : (
            <p className="pd-batch-empty-note">{t('desktopDevices.updateAllNoneReady')}</p>
          )}
        </section>

        {classification.skipped.length > 0 ? (
          <section
            className="pd-batch-section pd-batch-section-skipped"
            aria-label={t('desktopDevices.updateAllCannotUpdateHeading', {
              count: classification.skipped.length,
            })}
          >
            <div className="pd-batch-section-head">
              <h3>
                {t('desktopDevices.updateAllCannotUpdateHeading', {
                  count: classification.skipped.length,
                })}
              </h3>
            </div>
            <ul className="pd-batch-skipped-list">
              {classification.skipped.map((item) => (
                <li key={item.key} className="pd-batch-skipped-row">
                  <span className="pd-batch-skipped-name">
                    <strong>{item.name}</strong>
                    {item.runningVersion ? (
                      <span className="pd-batch-skipped-ver">{item.runningVersion}</span>
                    ) : null}
                  </span>
                  <span className="pd-batch-skipped-reason">{item.reason}</span>
                </li>
              ))}
            </ul>
          </section>
        ) : null}

        <div className="form-dialog-actions">
          <button
            type="button"
            data-dialog-cancel
            className="relay-button-secondary"
            onClick={onClose}
          >
            {t('desktopDevices.cancel')}
          </button>
          <button
            type="button"
            className="relay-button-primary"
            disabled={checking || selectedCount === 0}
            onClick={() => {
              onConfirm(selectedIds);
              onClose();
            }}
          >
            {t('desktopDevices.updateAllConfirm', { count: selectedCount })}
          </button>
        </div>
      </div>
    </FormDialog>
  );
}

export function BatchUpdateSummary({
  run,
  onRetryFailed,
  onDismiss,
}: {
  run: BatchRunState | null;
  onRetryFailed: () => void;
  onDismiss: () => void;
}) {
  const { t } = useI18n();
  if (!run || run.dismissed || run.order.length === 0) return null;

  const items = run.order
    .map((id) => run.devices[id])
    .filter((item): item is BatchDeviceProgress => Boolean(item));
  const total = items.length;
  const doneCount = items.filter((item) => item.phase === 'done').length;
  const failedCount = items.filter((item) => item.phase === 'failed').length;
  const inProgressCount = items.filter(
    (item) =>
      item.phase === 'checking' ||
      item.phase === 'downloading' ||
      item.phase === 'restarting' ||
      item.phase === 'verifying',
  ).length;
  const settled = doneCount + failedCount;
  const pct = total > 0 ? Math.round((settled / total) * 100) : 0;

  const headline = run.active
    ? t('desktopDevices.updateAllSummaryActive', { done: doneCount, total })
    : failedCount === 0
      ? t('desktopDevices.updateAllSummaryComplete', { count: doneCount })
      : t('desktopDevices.updateAllSummaryPartial', {
          done: doneCount,
          total,
          failed: failedCount,
        });

  return (
    <section
      id="pd-batch-update-summary"
      className={`pd-batch-summary ${run.active ? 'is-active' : failedCount > 0 ? 'has-failures' : 'is-complete'}`}
      aria-label={headline}
      aria-live="polite"
    >
      <div className="pd-batch-summary-head">
        <div className="pd-batch-summary-title">
          {!run.active && failedCount === 0 ? (
            <CheckCircle2 size={14} className="pd-batch-icon-done" aria-hidden />
          ) : (
            <ArrowUpCircle size={14} className="pd-batch-icon-accent" aria-hidden />
          )}
          <strong>{headline}</strong>
          {run.active && inProgressCount > 0 ? (
            <span className="pd-batch-summary-pill">
              {t('desktopDevices.updateAllSummaryInProgress', { count: inProgressCount })}
            </span>
          ) : null}
          {run.active && failedCount > 0 ? (
            <span className="pd-batch-summary-pill is-failed">
              {t('desktopDevices.updateAllSummaryFailedCount', { count: failedCount })}
            </span>
          ) : null}
        </div>
        <div className="pd-batch-summary-actions">
          {!run.active && failedCount > 0 ? (
            <button
              type="button"
              className="relay-button-secondary pd-batch-retry-btn"
              onClick={onRetryFailed}
            >
              {t('desktopDevices.updateAllRetryFailed', { count: failedCount })}
            </button>
          ) : null}
          {!run.active ? (
            <button
              type="button"
              className="pd-icon-button"
              aria-label={t('desktopDevices.updateAllDismiss')}
              title={t('desktopDevices.updateAllDismiss')}
              onClick={onDismiss}
            >
              <X size={14} aria-hidden />
            </button>
          ) : null}
        </div>
      </div>

      <div
        className="pd-batch-progress-track"
        role="progressbar"
        aria-valuenow={settled}
        aria-valuemin={0}
        aria-valuemax={total}
      >
        <i
          className={`pd-batch-progress-fill ${!run.active && failedCount === 0 ? 'is-done' : ''}`}
          style={{ width: `${pct}%` }}
        />
      </div>

      <ul className="pd-batch-summary-list">
        {items.map((item) => (
          <li key={item.deviceId} className={`pd-batch-summary-item is-${item.phase}`}>
            <span className="pd-batch-summary-device">{item.name}</span>
            <span className="pd-batch-summary-phase">
              {item.phase === 'done' ? (
                <CheckCircle2 size={12} className="pd-batch-icon-done" aria-hidden />
              ) : null}
              <span className="pd-batch-summary-label">{batchPhaseLabel(item, t)}</span>
              {item.phase === 'failed' && item.error ? (
                <>
                  <span className="pd-batch-summary-error-text" title={item.error}>
                    {item.error}
                  </span>
                  <ErrorMark message={item.error} announce={false} />
                </>
              ) : null}
            </span>
          </li>
        ))}
      </ul>
    </section>
  );
}

export function DeviceCardUpdateStatus({
  progress,
  onRetry,
}: {
  progress: BatchDeviceProgress;
  onRetry?: (() => void) | undefined;
}) {
  const { t } = useI18n();
  const label = batchPhaseLabel(progress, t);
  return (
    <div
      className={`pd-card-update-status is-${progress.phase}`}
      role="status"
      aria-live="polite"
    >
      <span className="pd-card-update-main">
        {progress.phase === 'done' ? (
          <CheckCircle2 size={12} className="pd-batch-icon-done" aria-hidden />
        ) : progress.phase === 'checking' ? (
          <RefreshCw size={11} className="request-spin" aria-hidden />
        ) : null}
        <span className="pd-card-update-label">{label}</span>
        {progress.phase === 'failed' && progress.error ? (
          <span className="pd-card-update-error-snippet" title={progress.error}>
            · {progress.error}
          </span>
        ) : null}
      </span>
      {progress.phase === 'failed' && progress.error ? (
        <ErrorMark message={progress.error} onRetry={onRetry} />
      ) : null}
    </div>
  );
}
