import { useEffect } from 'react';
import { Link } from 'react-router-dom';
import { ArrowRight } from 'lucide-react';
import { ErrorMark, Select } from '@pockymoe/thread-ui';
import { translate, useI18n } from '@pockymoe/thread-ui/i18n';
import type { RelayPortalSummaryDto } from '@pockymoe/shared';
import { fetchRelayPortal, relayModeActive } from '../lib/api';
import { devicesHref } from '../lib/devicesRoute';
import { chooseSettingsDevice, useSettingsDevice } from '../lib/settingsDevice';
import { preferencesText } from '../lib/preferencesI18n';
import { useDeviceResource } from '../lib/useDeviceResource';
import { useAppShellNav } from './AppShellNavContext';
import { DeviceStateMark } from './DeviceStateMark';

export interface NamedDevice {
  id: string;
  name: string;
  connected: boolean;
  owned: boolean;
}

function namedDevices(portal: RelayPortalSummaryDto): NamedDevice[] {
  const devices = new Map<string, NamedDevice>();
  for (const device of portal.devices) {
    devices.set(device.id, { id: device.id, name: device.name, connected: device.connected, owned: true });
  }
  for (const grant of [...(portal.sharedDevicesWithMe ?? []), ...(portal.sharedThreadsWithMe ?? [])]) {
    if (!devices.has(grant.deviceId)) {
      devices.set(grant.deviceId, { id: grant.deviceId, name: grant.deviceName, connected: grant.deviceConnected === true, owned: false });
    }
  }
  return [...devices.values()];
}

export function sortOwnedDevices(devices: NamedDevice[]): NamedDevice[] {
  return devices
    .filter(device => device.owned)
    .sort((a, b) => Number(b.connected) - Number(a.connected) || a.name.localeCompare(b.name));
}

/** Shared account device list for settings controls; cached per session and dropped on sign-out. */
export function usePortalDevices(enabled: boolean) {
  return useDeviceResource<NamedDevice[]>(
    'account',
    'relay-portal-devices',
    async () => namedDevices(await fetchRelayPortal()),
    { enabled },
  );
}

/** Shared device picker reused by SettingsDeviceBar and the device settings window. */
export function SettingsDeviceSelect({
  labelledBy,
  devices,
  value,
  onChange,
}: {
  labelledBy: string;
  devices: NamedDevice[];
  value: string;
  onChange: (deviceId: string) => void;
}) {
  useI18n();
  return (
    <Select
      aria-labelledby={labelledBy}
      className="settings-device-bar-select"
      value={value}
      placeholder={translate('settings.notificationsChooseDevice')}
      options={devices.map(device => ({ value: device.id, label: device.name }))}
      onValueChange={onChange}
    />
  );
}

/**
 * Which device the device-level settings below act on (issue #112). On a device's
 * page it names that device and its connection state; on a page without one it is
 * the choice of a device, in place of a hint with nowhere to go. Local mode has a
 * single Supervisor and shows nothing.
 */
export function SettingsDeviceBar() {
  useI18n();
  const relay = relayModeActive();
  const target = useSettingsDevice();
  const { data: devices, error: loadError, reload } = usePortalDevices(relay);
  const error = loadError
    ? (loadError instanceof Error ? loadError.message : translate('devices.unableToLoadDevices'))
    : null;
  const owned = devices ? sortOwnedDevices(devices) : [];
  const onlyDevice = owned.length === 1 ? owned[0]!.id : null;
  useEffect(() => {
    if (!relay || target.fromPage || !devices) return;
    // One device leaves nothing to choose; a chosen device that left the account is no choice.
    if (!target.deviceId && onlyDevice) chooseSettingsDevice(onlyDevice);
    else if (target.deviceId && !devices.some(device => device.owned && device.id === target.deviceId)) chooseSettingsDevice(null);
  }, [relay, target.fromPage, target.deviceId, devices, onlyDevice]);
  if (!relay) return null;
  const current = devices?.find(device => device.id === target.deviceId);
  const state = current ? <DeviceStateMark state={current.connected ? 'online' : 'offline'} /> : null;
  const retry = error ? <ErrorMark message={error} onRetry={() => void reload()} /> : null;
  const label = translate('settings.deviceScope');
  if (target.fromPage) {
    return (
      <div className="settings-device-bar" role="group" aria-label={label} data-testid="settings-device">
        <span className="settings-device-bar-label">{translate('devices.device')}</span>
        {/* The id stands in only until the name is read, or when it cannot be. */}
        <strong className="settings-device-bar-name" title={current?.name ?? target.deviceId ?? undefined}>{current?.name ?? target.deviceId}</strong>
        {state}
        {retry}
      </div>
    );
  }
  return (
    <>
      <div className="settings-device-bar" role="group" aria-label={label} data-testid="settings-device">
        <span className="settings-device-bar-label" id="settings-device-bar-label">{translate('devices.device')}</span>
        {owned.length ? (
          <SettingsDeviceSelect
            labelledBy="settings-device-bar-label"
            devices={owned}
            value={target.deviceId ?? ''}
            onChange={id => chooseSettingsDevice(id || null)}
          />
        ) : devices ? (
          <span className="min-w-0 text-[var(--theme-fg-muted)]">{translate('settings.deviceScopeNone')} <Link className="underline" to={devicesHref()}>{translate('devices.addDevice')}</Link></span>
        ) : !error ? (
          <span className="text-[var(--theme-fg-muted)]" role="status">{translate('files.loading')}</span>
        ) : <span className="text-[var(--theme-fg-muted)]">{translate('devices.unavailable')}</span>}
        {state}
        {retry}
      </div>
      {target.missing && owned.length > 1 ? <p className="settings-note py-4 text-sm text-[var(--theme-fg-muted)]">{translate('settings.deviceScopeChoose')}</p> : null}
    </>
  );
}

/**
 * In Relay mode the settings window opens one device's own settings in a
 * second-level floating window above the current page rather than navigating
 * away. The row names the page's device (or the only owned one), else all
 * devices so the reader can pick inside the window.
 */
export function DeviceSettingsLink({ onCloseSettings }: { onCloseSettings: () => void }) {
  useI18n();
  const shellNav = useAppShellNav();
  const target = useSettingsDevice();
  const { data: devices, error } = usePortalDevices(true);
  const owned = devices?.filter(device => device.owned) ?? [];
  // A page of someone else's device has no settings of yours: the line lists yours.
  const device = owned.find(entry => entry.id === target.deviceId) ?? (owned.length === 1 ? owned[0] : undefined);
  // The scope says only what is known: still reading, not readable, none of your own
  // (devices shared with you are set by their owners), or the device(s) the window opens on.
  // "All devices" before the list arrives, or with none, would promise a list the window lacks.
  const scope = device?.name
    ?? (!devices
      ? translate(error ? 'devices.unavailable' : 'files.loading')
      : !owned.length ? preferencesText('noDevicesYet') : translate('desktopDevices.allDevices'));
  return (
    <button
      type="button"
      className="settings-device-link"
      onClick={(event) => {
        // Ensure focus rests on this button before the modal mounts so Esc returns to it on WebKit too.
        event.currentTarget.focus();
        shellNav?.openDeviceSettings?.(device?.id ?? null, undefined, { closeParent: onCloseSettings });
      }}
      data-testid="settings-device-link"
    >
      {device ? <DeviceStateMark showLabel={false} state={device.connected ? 'online' : 'offline'} /> : null}
      <span className="settings-device-link-text">{translate('settings.deviceSettingsLink', { device: scope })}</span>
      <ArrowRight aria-hidden="true" />
    </button>
  );
}
