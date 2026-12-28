import type { ReactNode } from 'react';
import { Link } from 'react-router-dom';
import { useI18n } from '@pockymoe/thread-ui/i18n';
import { deviceSettingsHref } from '../../lib/devicesRoute';
import type { StatsRange, TurnOrigin } from './model';

/** Where model prices are kept with a relay: the account page, unfolded. */
export const MODEL_PRICING_HREF = '/relay-account#model-pricing';

/** In place of an empty chart or a row of zeros: why there is nothing, and what to do (UI §13, §18). */
export function UsageEmptyNote({ children, action }: { children: ReactNode; action?: ReactNode }) {
  return <div className="pd-usage-empty" data-testid="usage-empty"><p>{children}</p>{action ? <div className="pd-usage-empty-actions">{action}</div> : null}</div>;
}

/** The device statistics when no device has a turn to count, or none can be read. */
export function UsageEmpty({ unread, devices, range, origin, onShowAll, onAllOrigins, onNewThread, onOpenUpdateAll }: {
  /** No device's statistics could be read, so an empty range is not known to be empty. */
  unread: boolean;
  devices: readonly { deviceId: string; connected?: boolean | undefined }[];
  range: StatsRange;
  origin: TurnOrigin | '';
  onShowAll?: (() => void) | undefined;
  onAllOrigins?: (() => void) | undefined;
  onNewThread?: (() => void) | undefined;
  onOpenUpdateAll?: (() => void) | undefined;
}) {
  const { t } = useI18n();
  const button = (label: string, onClick: (() => void) | undefined) => onClick ? <button type="button" className="relay-button-secondary" onClick={onClick}>{label}</button> : null;
  const showAll = range === 'all' ? null : button(t('desktopDevices.usageShowAll'), onShowAll);
  if (origin) {
    return <UsageEmptyNote action={button(t('desktopDevices.allOrigins'), onAllOrigins)}>
      {unread ? t('desktopDevices.originUnavailable') : t('desktopDevices.usageEmptyOrigin', { origin: t(`desktopDevices.${origin}Origin`) })}
    </UsageEmptyNote>;
  }
  if (unread) {
    if (devices.every(device => device.connected === false)) return <UsageEmptyNote action={showAll}>{t('desktopDevices.usageOffline', { count: devices.length })}</UsageEmptyNote>;
    const update = devices.length === 1
      ? <Link className="relay-button-secondary" to={deviceSettingsHref(devices[0]!.deviceId, 'device')}>{t('desktopDevices.updateDeviceLink')}</Link>
      : button(t('desktopDevices.updateAll'), onOpenUpdateAll);
    return <UsageEmptyNote action={update || showAll ? <>{update}{showAll}</> : null}>{t('desktopDevices.usageNeedsUpdate')}</UsageEmptyNote>;
  }
  if (range !== 'all') return <UsageEmptyNote action={showAll}>{t('desktopDevices.usageEmptyRange')}</UsageEmptyNote>;
  return <UsageEmptyNote action={button(t('files.newThread'), onNewThread)}>{t('desktopDevices.usageEmptyEver')}</UsageEmptyNote>;
}
