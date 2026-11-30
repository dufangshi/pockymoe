import { useState } from 'react';
import { Link } from 'react-router-dom';
import { ChevronDown, ChevronRight } from 'lucide-react';
import { useI18n } from '@pockymoe/thread-ui/i18n';
import { deviceSettingsHref } from '../../lib/devicesRoute';
import type { StatsRange, StatsWindowSpec } from './model';
import { rangeDisplayLabel } from './windowing';

export interface StaleDeviceEntry {
  deviceId: string;
  name: string;
  missingBreakdown: boolean;
  fallbackFrom?: StatsRange;
  fallbackTo?: StatsRange;
}

export function StaleDevicesBanner({
  entries,
  updatedCount,
  activeSpec,
}: {
  entries: readonly StaleDeviceEntry[];
  updatedCount: number;
  activeSpec: StatsWindowSpec;
}) {
  const { t } = useI18n();
  const [open, setOpen] = useState(false);

  if (!entries.length) return null;

  const listId = 'pd-stale-devices-list';
  const requestedLabel = rangeDisplayLabel(activeSpec, t, true);

  return (
    <div className="pd-fleet-notice" role="status" data-testid="fleet-old-devices-notice">
      <div className="pd-fleet-notice-bar">
        <span className="pd-fleet-notice-summary">
          {t('desktopDevices.staleDevicesSummary', { count: entries.length })}
          {updatedCount > 0 ? (
            <span className="pd-fleet-notice-merged">
              {' · '}
              {t('desktopDevices.staleDevicesMerged', { count: updatedCount })}
            </span>
          ) : null}
        </span>
        <button
          type="button"
          className="pd-fleet-disclosure"
          aria-expanded={open}
          aria-controls={listId}
          onClick={() => setOpen(v => !v)}
        >
          {open ? <ChevronDown size={12} aria-hidden="true" /> : <ChevronRight size={12} aria-hidden="true" />}
          <span>{open ? t('desktopDevices.hideDevices') : t('desktopDevices.showDevices')}</span>
        </button>
      </div>
      {open ? (
        <ul id={listId} className="pd-fleet-device-list" data-testid="fleet-stale-devices-list">
          {entries.map(entry => {
            const reasons: string[] = [];
            if (entry.missingBreakdown) {
              reasons.push(t('desktopDevices.staleReasonMissingBreakdown'));
            }
            if (entry.fallbackFrom && entry.fallbackTo && entry.fallbackFrom !== entry.fallbackTo) {
              reasons.push(
                t('desktopDevices.staleReasonFallback', {
                  requested: requestedLabel,
                  fallback: rangeDisplayLabel(entry.fallbackTo, t, true),
                }),
              );
            }
            return (
              <li key={entry.deviceId} className="pd-fleet-device-row">
                <span className="pd-fleet-device-name" title={entry.name}>{entry.name}</span>
                {reasons.length > 0 ? (
                  <span className="pd-fleet-device-reason">{reasons.join(' · ')}</span>
                ) : null}
                <Link
                  className="pd-fleet-update-link"
                  to={deviceSettingsHref(entry.deviceId, 'device')}
                >
                  {t('desktopDevices.updateDeviceLink')} →
                </Link>
              </li>
            );
          })}
        </ul>
      ) : null}
    </div>
  );
}
