import { useEffect, useId, useMemo, useRef, useState } from 'react';
import { Link, useLocation } from 'react-router-dom';
import { ArrowUpRight } from 'lucide-react';
import { ErrorMark, SettingsDialog } from '@pockymoe/thread-ui';
import { translate, useI18n } from '@pockymoe/thread-ui/i18n';
import { relayModeActive } from '../lib/api';
import { prefetchDeviceSettings } from '../lib/deviceSettingsPrefetch';
import { devicesHref, deviceSettingsHref } from '../lib/devicesRoute';
import { useHostScope } from '../lib/hostCapabilities';
import { settingsDeviceId } from '../lib/relayRoutes';
import { chooseSettingsDevice, chosenSettingsDevice } from '../lib/settingsDevice';
import { useAppShellNav } from './AppShellNavContext';
import { deviceSettingsSections } from './AppShellSettingsDialog';
import { DeviceManagement } from './DeviceManagement';
import { DeviceStateMark } from './DeviceStateMark';
import { SettingsDeviceSelect, sortOwnedDevices, usePortalDevices } from './SettingsDeviceBar';
import { SettingsSkeleton } from './SettingsSkeleton';

/**
 * Second-level floating window for one device's own settings in Relay mode
 * (docs/ui-principles.md §4, §15). Opens over the current page — or stacked
 * above the account settings window — without leaving the conversation.
 */
export function DeviceSettingsDialog() {
  useI18n();
  const shellNav = useAppShellNav();
  const hostScope = useHostScope();
  const location = useLocation();
  const selectLabelId = useId();
  const open = relayModeActive() && !hostScope && Boolean(shellNav?.deviceSettingsOpen);
  const openToken = shellNav?.deviceSettingsToken ?? 0;
  const requestedDeviceId = shellNav?.deviceSettingsDeviceId ?? null;
  const requestedSection = shellNav?.deviceSettingsSection ?? null;

  // Capture the opener synchronously while transitioning closed -> open, before
  // Radix FocusScope moves focus into the modal; restore it once closed (UI §4).
  const wasOpenRef = useRef(false);
  const returnFocusRef = useRef<HTMLElement | null>(null);
  if (open && !wasOpenRef.current) {
    const active = typeof document !== 'undefined' ? document.activeElement : null;
    returnFocusRef.current = active instanceof HTMLElement && active !== document.body ? active : null;
  }
  useEffect(() => {
    const previouslyOpen = wasOpenRef.current;
    wasOpenRef.current = open;
    if (previouslyOpen && !open) {
      const target = returnFocusRef.current;
      returnFocusRef.current = null;
      if (target?.isConnected) target.focus();
    }
  }, [open]);

  const { data: devices, loading, error: loadError, reload } = usePortalDevices(open);
  const owned = useMemo(() => (devices ? sortOwnedDevices(devices) : []), [devices]);
  // Sync picked device and section synchronously with openToken so reopening at
  // another section never flashes the previous section or focuses tab 0 on frame 1.
  const [sessionState, setSessionState] = useState<{
    token: number;
    pickedDeviceId: string | null;
    section: string;
  }>(() => ({
    token: openToken,
    pickedDeviceId: null,
    section: requestedSection ?? 'general',
  }));
  if (open && sessionState.token !== openToken) {
    setSessionState({
      token: openToken,
      pickedDeviceId: null,
      section: requestedSection ?? 'general',
    });
  }
  const pickedDeviceId = sessionState.token === openToken ? sessionState.pickedDeviceId : null;
  const section = sessionState.token === openToken ? sessionState.section : (requestedSection ?? 'general');
  const setPickedDeviceId = (nextId: string | null) => {
    setSessionState(current => ({ ...current, token: openToken, pickedDeviceId: nextId }));
  };
  const setSection = (nextSection: string) => {
    setSessionState(current => ({ ...current, token: openToken, section: nextSection }));
  };

  const pageDeviceId = settingsDeviceId(location.pathname);
  const chosenId = chosenSettingsDevice();

  // Order: in-window pick -> explicitly requested -> page's device -> remembered choice ->
  // account's only device -> first online owned device (or first owned if all offline).
  // Shared (non-owned) devices are skipped so the window only manages owned devices.
  const activeDevice = useMemo(() => {
    if (!owned.length) return null;
    const ownedById = (id: string | null | undefined) => (id ? owned.find(d => d.id === id) ?? null : null);
    return (
      ownedById(pickedDeviceId) ??
      ownedById(requestedDeviceId) ??
      ownedById(pageDeviceId) ??
      ownedById(chosenId) ??
      (owned.length === 1 ? owned[0]! : owned.find(d => d.connected) ?? owned[0]!)
    );
  }, [owned, pickedDeviceId, requestedDeviceId, pageDeviceId, chosenId]);

  const sections = useMemo(() => {
    if (!activeDevice) return [];
    return deviceSettingsSections(
      activeDevice.id,
      <DeviceManagement
        key={activeDevice.id}
        pane="settings"
        deviceId={activeDevice.id}
        onRenamed={() => void reload()}
      />,
    );
  }, [activeDevice, reload]);

  // Warm cheap, side-effect-free device settings tabs in the background while
  // the window is open on an online device so the first visit to Harness /
  // Supervisor / Workspace / Resources / Source control draws from cache.
  const activeDeviceId = activeDevice?.id ?? null;
  const activeDeviceConnected = Boolean(activeDevice?.connected);
  useEffect(() => {
    if (!open || !activeDeviceId || !activeDeviceConnected) return;
    return prefetchDeviceSettings(activeDeviceId, { online: true });
  }, [open, activeDeviceId, activeDeviceConnected]);

  if (!open) return null;

  const activeSection = sections.some(entry => entry.id === section) ? section : 'general';
  const close = () => shellNav?.closeDeviceSettings?.();
  const closeAll = () => {
    returnFocusRef.current = null;
    if (shellNav?.closeAllSettings) shellNav.closeAllSettings();
    else {
      shellNav?.closeDeviceSettings?.();
      shellNav?.closeSettings?.();
    }
  };

  const title = activeDevice
    ? translate('settings.deviceSettingsLink', { device: activeDevice.name })
    : translate('settings.deviceSettingsTitle');

  const errorMessage = loadError
    ? (loadError instanceof Error ? loadError.message : translate('devices.unableToLoadDevices'))
    : null;

  // No owned device: the header says so once and the body holds only the way to
  // add one (the window's default description would describe other tabs).
  const none = !activeDevice && Boolean(devices);
  const description = activeDevice ? (
    <DeviceStateMark state={activeDevice.connected ? 'online' : 'offline'} />
  ) : none ? (
    translate('settings.deviceScopeNone')
  ) : errorMessage && !loading ? (
    translate('devices.unavailable')
  ) : (
    translate('files.loading')
  );

  const extraContent = activeDevice ? (
    <div className="device-settings-strip" data-testid="device-settings-strip">
      {owned.length > 1 ? (
        <div className="device-settings-strip-picker" role="group" aria-label={translate('settings.deviceScope')}>
          <span className="settings-device-bar-label" id={selectLabelId}>{translate('devices.device')}</span>
          <SettingsDeviceSelect
            labelledBy={selectLabelId}
            devices={owned}
            value={activeDevice.id}
            onChange={(id) => {
              if (!id) return;
              setPickedDeviceId(id);
              chooseSettingsDevice(id);
            }}
          />
        </div>
      ) : null}
      <Link
        className="device-settings-page-link"
        to={deviceSettingsHref(activeDevice.id, activeSection === 'general' ? undefined : activeSection)}
        onClick={closeAll}
        data-testid="device-settings-open-page"
      >
        <span>{translate('settings.openDevicePage')}</span>
        <ArrowUpRight aria-hidden="true" />
      </Link>
    </div>
  ) : null;

  // Only a list that arrived can say "none": before it (including the frame before the
  // read starts) the window shows the skeleton, and a failed read says so with Retry.
  const body = activeDevice
    ? undefined
    : !devices && errorMessage && !loading
      ? (
        <div className="device-settings-empty flex items-center gap-2">
          <span>{translate('devices.unavailable')}</span>
          <ErrorMark message={errorMessage} onRetry={() => void reload()} />
        </div>
      )
      : !none
        ? <div className="device-settings-empty" aria-busy="true"><SettingsSkeleton rows={3} /></div>
        : (
          <div className="device-settings-empty is-none">
            <Link className="relay-button-primary min-h-10" to={devicesHref()} onClick={closeAll}>
              {translate('devices.addDevice')}
            </Link>
          </div>
        );

  return (
    <SettingsDialog
      open
      onOpenChange={(next) => { if (!next) close(); }}
      themeMode={shellNav?.themeMode ?? 'system'}
      effectiveTheme={shellNav?.effectiveTheme ?? 'dark'}
      title={title}
      description={description}
      extraContent={extraContent}
      sections={sections}
      initialId={activeSection}
      section={activeSection}
      onSectionChange={setSection}
      body={body}
      // Nothing to set yet: the window shrinks to its one line and button.
      dialogClassName={none ? 'device-settings-dialog is-empty' : 'device-settings-dialog'}
      overlayClassName="device-settings-overlay"
      contentProps={{
        'data-testid': 'deviceSettingsDialog',
        onCloseAutoFocus: (event) => { event.preventDefault(); },
      }}
    />
  );
}
