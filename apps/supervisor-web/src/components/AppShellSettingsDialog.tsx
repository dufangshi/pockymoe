import { OutsideAgentsSettings } from './OutsideAgents';
import { SourceControlSettings } from './git/pr/SourceControlSettings';
import { prText } from './git/pr/text';
import { NotificationSettings } from './NotificationSettings';
import { translate, useI18n } from '@pockymoe/thread-ui/i18n';
import { LanguageSwitcher } from '@pockymoe/thread-ui/i18n';
import { DEFAULT_FONT_SIZE, useFontSize } from '../lib/fontSize';
import { preferencesText } from '../lib/preferencesI18n';
import { RuntimeManagement } from './RuntimeManagement';
import { LocalPasscodeSettings } from './LocalPasscodeSettings';
import { UpstreamsSettings } from './UpstreamsSettings';
import { ThreadTemplatesSettings } from './ThreadTemplatesSettings';
import { PortMappingsControl } from './PortMappingsControl';
import { HarnessResourceSettings } from './HarnessResourceSettings';
import { DokploySettings } from './DokploySettings';
import { environmentText } from '../lib/environmentI18n';
import { ModelPricingSettings } from './ModelPricingSettings';
import { ComposerShortcutSettings } from './ComposerShortcutSettings';
import { TabSyncSettings } from './TabSyncSettings';
import { TourSettingsEntry } from './onboarding/TourProvider';
import { ThemePresetSettings } from './ThemePresetSettings';
import { useThemeRegistry } from '../lib/themePacks';
import { useCallback, useEffect, useRef, useState, type ReactNode } from 'react';
import { HostFeatureGate, useHostScope } from '../lib/hostCapabilities';
import { fetchStorageOverview, relayModeActive } from '../lib/api';
import { useSettingsDevice } from '../lib/settingsDevice';
import {
  PhoneHandChoice,
  SettingsPanels,
  SettingsDialog,
  type SettingsGroup,
  type SettingsSection,
} from '@pockymoe/thread-ui';
import { useAppShellNav } from './AppShellNavContext';
import { themeOptions } from './appShellNavigationModel';
import { PluginsSettings } from './PluginsSettings';
import { DeviceSettingsLink, SettingsDeviceBar, usePortalDevices } from './SettingsDeviceBar';
import { WorkspaceDefaultsSettings } from './WorkspaceDefaultsSettings';
import { VsCodeTunnelSettings } from './VsCodeTunnelSettings';

/** The tabs that administer one device; the others belong to this browser or the account. */
const DEVICE_SECTIONS = new Set(['harnesses', 'sourceControl', 'upstreams', 'templates', 'resources', 'environments', 'device', 'workspace', 'outside-agents', 'plugins', 'vscode']);

export function AppShellSettingsDialog({
  embedded = false,
  section,
  deviceId,
}: {
  embedded?: boolean;
  section?: string;
  /**
   * The device the device-level sections act on, named by an owner that shows
   * the device itself (a device's own page); null is this Supervisor. Without
   * it the sections follow the page, or the device chosen in the bar they show.
   */
  deviceId?: string | null;
} = {}) {
  useI18n();
  const shellNav = useAppShellNav();
  // One device for every device-level section: read, shown and saved alike.
  const target = useSettingsDevice(deviceId);
  const deviceSection = Boolean(section && DEVICE_SECTIONS.has(section));
  // A host scope (Treer Agent UI) keeps only this browser's own preferences.
  const hostScope = useHostScope();
  const selectedThemeMode = shellNav?.themeMode ?? 'system';
  // The applied pack may support one color mode only; the stored choice stays.
  const fixedThemeMode = useThemeRegistry().fixedMode;
  const settingsVisible = embedded || Boolean(shellNav?.settingsOpen);
  const shellNavRef = useRef(shellNav);
  shellNavRef.current = shellNav;

  const closeSettings = useCallback(() => {
    shellNavRef.current?.closeSettings();
    window.requestAnimationFrame(() => {
      document
        .querySelector<HTMLElement>(
          '[aria-controls="app-shell-navigation-menu"], [aria-haspopup="menu"]',
        )
        ?.focus();
    });
  }, []);
  const effectiveTheme = shellNav?.effectiveTheme ?? 'dark';
  const { title: settingsTitle, description: settingsDescription, extraContent: settingsExtra } = useAppSettingsChrome();
  const [fontSize, setFontSize] = useFontSize();
  const autoCollapseCompletedTurns =
    shellNav?.autoCollapseCompletedTurns ?? true;
  if (!settingsVisible) {
    return null;
  }

  const settingsContentNode = (
    <>
      <div
        className={`min-h-0 flex-1 overflow-y-auto ${embedded ? '!overflow-visible !flex-none p-0' : 'px-4 pb-[max(1.5rem,env(safe-area-inset-bottom))] sm:px-5'}`}
      >
        {/* An owner that names the device already shows it; otherwise say which device this is. */}
        {deviceSection && deviceId === undefined ? <SettingsDeviceBar /> : null}
        <div className="settings-sections">
          {section === 'notifications' && !hostScope && <NotificationSettings />}
          {section === 'preferences' && (
            <section className="settings-section">
              <div className="settings-row">
                <div className="settings-row-copy">
                  <span className="settings-section-title">{translate("common.language")}</span>
                  <p className="settings-hint settings-row-desc">{translate("files.chooseTheInterfaceLanguageForThisBrowser")}</p>
                </div>
                <div className="settings-row-control">
                  <LanguageSwitcher hideLabel />
                </div>
              </div>
            </section>
          )}
          {section === 'preferences' && !hostScope && <ComposerShortcutSettings />}
          {section === 'preferences' && !hostScope && <TabSyncSettings />}
          {section === 'preferences' && !hostScope && <TourSettingsEntry />}
          {section === 'preferences' ? (
            <fieldset className="settings-section">
              <legend className="settings-section-title">
                {translate("files.appearance")}</legend>
              <ThemePresetSettings />
              <div className="settings-row mt-2">
                <div className="settings-row-copy">
                  <span className="settings-row-label">
                    {translate("files.colorMode")}
                    {fixedThemeMode ? (
                      <span className="theme-mode-fixed" data-testid="theme-mode-fixed">
                        {translate(fixedThemeMode === 'light' ? "files.themeLightOnly" : "files.themeDarkOnly")}
                      </span>
                    ) : null}
                  </span>
                  <p className="settings-hint settings-row-desc">
                    {translate("files.colorModeShowing", { value1: translate(effectiveTheme === 'light' ? 'files.light' : 'files.dark') })}
                  </p>
                </div>
                <div className="settings-row-control">
                  <div className="product-segmented grid w-full grid-cols-3 sm:w-auto">
                    {themeOptions.map((option) => {
                      return (
                        <label
                          className="product-segment min-h-10 flex-1 cursor-pointer"
                          key={option.value}
                        >
                          <input
                            checked={(fixedThemeMode ?? selectedThemeMode) === option.value}
                            className="sr-only"
                            disabled={Boolean(fixedThemeMode)}
                            name="settings-theme"
                            onChange={() => shellNav?.setThemeMode(option.value)}
                            type="radio"
                            value={option.value}
                          />
                          <span>{option.label}</span>
                        </label>
                      );
                    })}
                  </div>
                </div>
              </div>
              {fixedThemeMode ? null : <p className="settings-hint settings-section-desc">
                {
                  themeOptions.find(
                    (option) => option.value === selectedThemeMode,
                  )?.description
                }
              </p>}
            </fieldset>
          ) : null}

          {section === 'preferences' && (
            <section className="settings-section">
              <div className="settings-row">
                <div className="settings-row-copy">
                  <label htmlFor="settings-font-size" className="settings-section-title">{translate("files.textSize")}</label>
                  <p className="settings-hint settings-row-desc">{preferencesText('textSizeHint')}</p>
                  {/* Where it is saved (§15): a note, which a theme pack may restyle but never hide. */}
                  <p className="settings-note settings-row-desc">{preferencesText('textSizeScope')}</p>
                </div>
                <div className="settings-row-control flex-wrap">
                  <input id="settings-font-size" aria-label={translate("files.textSize")} type="range" min="12" max="22" step="1" value={fontSize} onChange={(event) => setFontSize(Number(event.currentTarget.value))} className="w-40 accent-[var(--theme-accent-solid)] sm:w-44" />
                  <output htmlFor="settings-font-size" className="min-w-[2.5rem] text-right text-sm tabular-nums">{fontSize}px</output>
                  <button type="button" onClick={() => setFontSize(DEFAULT_FONT_SIZE)} disabled={fontSize === DEFAULT_FONT_SIZE} className="relay-button-secondary">{translate("files.reset")}</button>
                </div>
              </div>
            </section>
          )}
          {section === 'preferences' && shellNav?.setPhoneDock && (
            <section className="settings-section">
              <label className="settings-row is-toggle">
                <span className="settings-row-copy">
                  <span className="settings-section-title">{translate("workbench.phoneDockSetting")}</span>
                  <span className="settings-hint settings-row-desc">{translate("workbench.phoneDockSettingHint")}</span>
                </span>
                <input
                  type="checkbox"
                  data-switch=""
                  aria-label={translate("workbench.phoneDockSettingToggle")}
                  checked={shellNav.phoneDock ?? true}
                  onChange={(e) => shellNav.setPhoneDock?.(e.currentTarget.checked)}
                />
              </label>
              {shellNav.setPhoneHand && (shellNav.phoneDock ?? true) && (
                <PhoneHandChoice hand={shellNav.phoneHand ?? 'right'} onChange={shellNav.setPhoneHand} />
              )}
            </section>
          )}
          {section === 'preferences' && (
            <section className="settings-section">
              <div className="settings-rows">
                {shellNav?.setAutoCollapseCompletedTurns && (
                  <label className="settings-row is-toggle">
                    <span className="settings-row-copy">
                      <span className="settings-section-title">
                        {translate("files.threadTimeline")}</span>
                      <span className="settings-hint settings-row-desc">
                        {preferencesText('timelineHint')}</span>
                    </span>
                    <input
                      type="checkbox"
                      data-switch=""
                      aria-label={translate("files.autoCollapse")}
                      checked={autoCollapseCompletedTurns}
                      onChange={(e) =>
                        shellNav.setAutoCollapseCompletedTurns?.(
                          e.currentTarget.checked,
                        )
                      }
                    />
                  </label>
                )}
                <label className="settings-row is-toggle">
                  <span className="settings-row-copy">
                    <span className="settings-section-title">
                      {translate("files.showAgentStatusSummaries")}</span>
                    <span className="settings-hint settings-row-desc">
                      {translate("files.showIntermediateThinkingSummariesWithTheirOwn")}
                      {relayModeActive() ? ` ${translate("settings.savedToAccount")}` : null}</span>
                  </span>
                  <input
                    type="checkbox"
                    data-switch=""
                    checked={shellNav?.showReasoningSummaries ?? false}
                    onChange={(event) =>
                      shellNav?.setShowReasoningSummaries?.(
                        event.currentTarget.checked,
                      )
                    }
                  />
                </label>
              </div>
            </section>
          )}
          {section === 'plugins' && !target.missing && <PluginsSettings deviceId={target.deviceId} />}
          {section === 'workspace' && !target.missing && <WorkspaceDefaultsSettings key={target.deviceId ?? 'local'} deviceId={target.deviceId} />}
          {section === 'upstreams' && !target.missing && <UpstreamsSettings deviceId={target.deviceId} />}
          {/* Kept on this Supervisor, so it stands with the device's tabs; with a relay, prices are the account's (Account page). */}
          {section === 'upstreams' && !hostScope && !relayModeActive() && (
            <details className="settings-detail">
              <summary>{translate("files.modelPricing")}</summary>
              <div>
                <ModelPricingSettings embedded />
              </div>
            </details>
          )}
          {section === 'templates' && !target.missing && <ThreadTemplatesSettings key={target.deviceId ?? 'local'} deviceId={target.deviceId ?? null} />}
          {section === 'sourceControl' && !target.missing && <SourceControlSettings {...(target.deviceId !== undefined ? { deviceId: target.deviceId } : {})} />}
          {section === 'resources' && !target.missing && <HarnessResourceSettings deviceId={target.deviceId} />}
          {section === 'environments' && !target.missing && <DokploySettings deviceId={target.deviceId} />}
          {section === 'device' && !hostScope && <LocalPasscodeSettings />}
          {section === 'outside-agents' && !hostScope && !target.missing && <OutsideAgentsSettings key={target.deviceId ?? 'local'} deviceId={target.deviceId ?? null} />}
          {section === 'vscode' && !hostScope && !target.missing && <VsCodeTunnelSettings deviceId={target.deviceId ?? null} />}
          {(section === 'device' || section === 'harnesses') && !target.missing && (
            <RuntimeManagement deviceId={target.deviceId} view={section === 'device' && hostScope ? 'supervisor' : section} />
          )}
        </div>
      </div>
    </>
  );

  if (embedded) {
    return (
      <div className="min-w-0">
        {section ? (
          settingsContentNode
        ) : (
          <SettingsPanels sections={appSettingsSections()} />
        )}
      </div>
    );
  }

  return <SettingsDialog open
    onOpenChange={(open) => { if (!open) closeSettings(); }}
    themeMode={selectedThemeMode} effectiveTheme={effectiveTheme}
    title={settingsTitle}
    description={settingsDescription}
    extraContent={settingsExtra(closeSettings)}
    sections={appSettingsSections()}
    {...(shellNav?.settingsSection ? { initialId: shellNav.settingsSection } : {})}
    contentProps={{ 'data-testid': 'settingsDialog', onCloseAutoFocus: (event) => event.preventDefault() }}
  />;

}

/** The tabs that administer one device and, in Relay mode, live in the device
 * settings window and on that device's own page (issue #115), not in the account
 * settings window. */
const DEVICE_PAGE_SECTIONS = ['device', 'harnesses', 'sourceControl', 'upstreams', 'templates', 'resources', 'environments', 'workspace', 'outside-agents', 'vscode'];

/** Every section that belongs to the device settings window in Relay mode. */
export const DEVICE_SETTINGS_SECTIONS = new Set(['general', 'ports', ...DEVICE_PAGE_SECTIONS]);

/** Plugin settings open from the gear on their row in Plugins, not as top-level tabs.
 * A host scope (Treer Agent UI) gets Preferences and Device, which there holds only
 * hub maintenance (Check/Update/Restart); the other tabs administer the device.
 * In Relay mode the window keeps this browser's and the account's tabs (and the
 * plugins of a chosen device); a device's own settings open in the device settings window. */
export function appSettingsSections({ scoped = false }: { scoped?: boolean } = {}): SettingsSection[] {
  const relay = relayModeActive();
  return settingsSectionList({ scoped }).filter(section => scoped || !relay || !DEVICE_PAGE_SECTIONS.includes(section.id)).map((section) => ({
    ...section,
    // Two tabs of a hub need no headings.
    ...(scoped ? {} : { group: settingsGroup(section.id, relay) }),
    content: <AppShellSettingsDialog embedded section={section.id} />,
  }));
}

/**
 * Where a tab's settings are kept (§15). Notifications belong to the account; without
 * a relay the account is this Supervisor's own, so they are the device's like the rest.
 */
function settingsGroup(id: string, relay: boolean): SettingsGroup {
  if (id === 'preferences') return { id: 'browser', label: translate('settings.groupBrowser') };
  if (id === 'notifications' && relay) return { id: 'account', label: translate('settings.groupAccount'), title: translate('settings.accountScope') };
  return { id: 'device', label: <DeviceGroupLabel /> };
}

/** "Device: mac": this machine, or the device chosen for Plugins in Relay mode. */
function DeviceGroupLabel() {
  useI18n();
  const relay = relayModeActive();
  const target = useSettingsDevice();
  const { data: devices } = usePortalDevices(relay);
  const local = useLocalDeviceName(!relay);
  const name = relay ? devices?.find(device => device.id === target.deviceId)?.name : local;
  return <>
    <span>{translate('settings.groupDevice')}</span>
    {name ? <span className="settings-group-name" title={name}>{translate('settings.groupDeviceName', { device: name })}</span> : null}
  </>;
}

/** The Settings tab of a device's page and the device settings window: the device's
 * own settings, then the device-level tabs, all keyed and scoped to `deviceId`. */
export function deviceSettingsSections(deviceId: string, general: ReactNode): SettingsSection[] {
  const sections = settingsSectionList({ scoped: false });
  const byId = (id: string) => sections.find(section => section.id === id)!;
  return [
    { id: 'general', label: translate('devices.settingsGeneral'), description: translate('devices.settingsGeneralDescription'), content: general },
    { ...byId('device'), content: <AppShellSettingsDialog key={deviceId} embedded section="device" deviceId={deviceId} /> },
    { id: 'ports', label: translate('devices.portMappings'), description: preferencesText('portsHint'), content: <HostFeatureGate feature="previews"><PortMappingsControl key={deviceId} deviceId={deviceId} embedded /></HostFeatureGate> },
    ...DEVICE_PAGE_SECTIONS.filter(id => id !== 'device').map(id => ({
      ...byId(id),
      content: <AppShellSettingsDialog key={deviceId} embedded section={id} deviceId={deviceId} />,
    })),
  ];
}

function settingsSectionList({ scoped }: { scoped: boolean }): Omit<SettingsSection, 'content'>[] {
  const sections = [
    {
      id: 'preferences',
      label: translate("files.preferences"),
      description: translate("files.appearanceAndConversationDisplayTailoredToYou"),
    },
    {
      id: 'notifications',
      label: translate('settings.notificationsTab'),
      description: translate('settings.notificationsDescription'),
    },
    {
      id: 'harnesses',
      label: translate("files.harnesses"),
      description:
        translate('settings.harnessMaintenanceDescription'),
    },
    {
      id: 'sourceControl',
      label: prText('sourceControl'),
      description: prText('description'),
    },
    {
      id: 'upstreams',
      label: translate('settings.upstreamsTab'),
      description: translate('settings.upstreamsDescription'),
    },
    {
      id: 'templates',
      label: preferencesText('templates'),
      description: preferencesText('templatesHint'),
    },
    {
      id: 'resources',
      label: translate('settings.resourcesTab'),
      description: translate('settings.resourcesDescription'),
    },
    {
      id: 'environments',
      label: environmentText('title'),
      description: environmentText('description'),
    },
    {
      id: 'device',
      // "Device" already heads the group, names the window or names the page.
      label: scoped ? translate("files.device") : 'Supervisor',
      description: translate("files.supervisorMaintenanceAndReusableDeviceTemplates"),
    },
    {
      id: 'workspace',
      label: translate("files.workspace"),
      description: translate("files.defaultLocationsForProjectsOnThisDevice"),
    },
    {
      id: 'outside-agents',
      label: environmentText('outsideAgents'),
      description: environmentText('outsideAgentsDescription'),
    },
    {
      id: 'vscode',
      label: translate('vscode.tab'),
      description: translate('vscode.tabDescription'),
    },
    {
      id: 'plugins',
      label: translate("files.plugins"),
      description: translate("files.renderersAndExtensionsForYourWorkspace"),
    },
  ];
  return sections.filter((section) => !scoped || section.id === 'preferences' || section.id === 'device').map((section) => ({
    ...section,
    ...(scoped && section.id === 'device' ? { description: translate('settings.treerDeviceDescription') } : {}),
  }));
}

// This Supervisor's name in local mode, read once for the window's title.
let localName: string | null = null;
let localNameRequest: Promise<string | null> | null = null;

function useLocalDeviceName(enabled: boolean) {
  const [name, setName] = useState(localName);
  useEffect(() => {
    if (!enabled || localName) return;
    let alive = true;
    localNameRequest ??= fetchStorageOverview().then(overview => overview.deviceName || null).catch(() => { localNameRequest = null; return null; });
    void localNameRequest.then(value => { localName = value; if (alive) setName(value); });
    return () => { alive = false; };
  }, [enabled]);
  return name;
}

/**
 * What the settings window shows around its tabs, for the app shell's window and
 * the thread page's: in Relay mode one line to the device's own settings page;
 * in local mode the title names this machine (issue #115).
 */
export function useAppSettingsChrome(): { title: string | undefined; description: string | undefined; extraContent: (close: () => void) => ReactNode } {
  useI18n();
  const relay = relayModeActive();
  const hostScope = useHostScope();
  const name = useLocalDeviceName(!relay && !hostScope);
  return {
    title: !relay && !hostScope && name ? `${translate('files.settings')} · ${name}` : undefined,
    // In Relay mode the window holds this browser's and the account's settings only.
    description: relay && !hostScope ? translate('settings.windowDescriptionRelay') : undefined,
    extraContent: close => relay && !hostScope ? <DeviceSettingsLink onCloseSettings={close} /> : null,
  };
}
