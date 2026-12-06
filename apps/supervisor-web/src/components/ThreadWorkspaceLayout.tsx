import { RelayUserMenu } from './RelayUserMenu';
import { SiteInboxTrigger } from './inbox/SiteInboxTrigger';
import { relayModeActive } from '../lib/api';
import { devicesHref } from '../lib/devicesRoute';
import { useHostScope } from '../lib/hostCapabilities';
import {
  ThreadCards,
  ThreadWorkspaceLayout as SharedThreadWorkspaceLayout,
} from '@pockymoe/thread-ui';
import type { ComponentProps } from 'react';
import { Link, useNavigate, useLocation } from 'react-router-dom';
import { DeviceMonitor } from './DeviceMonitor';
import { TourLauncherButton } from './onboarding/TourProvider';
import { relayDeviceIdFromPath } from '../lib/relayRoutes';

import { useAppShellNav } from './AppShellNavContext';
import { appSettingsSections, useAppSettingsChrome } from './AppShellSettingsDialog';
import { currentThreadHref } from '../lib/relayRoutes';
import { useCreateWindows } from './create/CreateWindows';
import { appUrl } from '../lib/webBase';
import { workbenchUrls } from '../lib/workbenchUrls';

type ThreadWorkspaceLayoutProps = ComponentProps<
  typeof SharedThreadWorkspaceLayout
>;

export { ThreadCards };

export function ThreadWorkspaceLayout({
  getThreadHref,
  onOpenThread,
  renderThreadLink,
  onCloseAppNavigation,
  ...props
}: ThreadWorkspaceLayoutProps) {
  const navigate = useNavigate();
  const hostScope = useHostScope();
  const location = useLocation();
  const deviceId = relayDeviceIdFromPath(location.pathname) ?? 'local';
  const shellNav = useAppShellNav();
  const closeAppNavigation = onCloseAppNavigation ?? shellNav?.closeNav;
  const effectiveTheme = props.effectiveTheme ?? shellNav?.effectiveTheme;
  const themeMode = props.themeMode ?? shellNav?.themeMode;
  const onThemeModeChange = props.onThemeModeChange ?? shellNav?.setThemeMode;
  const settingsChrome = useAppSettingsChrome();
  const { openNewThread } = useCreateWindows();

  return (
    <SharedThreadWorkspaceLayout
      {...props}
      {...(props.workbench ? {
        workbench: workbenchUrls({
          ...props.workbench,
          ...(props.workbench.inboxSlot !== undefined
            ? { inboxSlot: props.workbench.inboxSlot }
            : relayModeActive() && !hostScope
              ? { inboxSlot: <SiteInboxTrigger mode="dynamic" /> }
              : {}),
        }),
      } : {})}
      {...(relayModeActive() && !hostScope ? { renderRailSettings: (open: () => void) => <RelayUserMenu rail onSettings={open} /> } : {})}
      restrictedNavigation={Boolean(hostScope)}
      deviceMonitor={hostScope ? null : <><DeviceMonitor key={deviceId} deviceId={deviceId === 'local' ? undefined : deviceId} /><TourLauncherButton /></>}
      workspaceReturnHref={appUrl(props.workspaceReturnHref ?? (relayModeActive() ? devicesHref() : '/workspaces'))}
      settingsSections={props.settingsSections ?? appSettingsSections()}
      settingsTitle={props.settingsTitle ?? settingsChrome.title}
      settingsDescription={props.settingsDescription ?? settingsChrome.description}
      settingsExtraContent={props.settingsExtraContent ?? settingsChrome.extraContent}
      {...(effectiveTheme ? { effectiveTheme } : {})}
      {...(themeMode ? { themeMode } : {})}
      {...(onThemeModeChange ? { onThemeModeChange } : {})}
      getThreadHref={(threadId) => appUrl(getThreadHref ? getThreadHref(threadId) : currentThreadHref(threadId))}
      onOpenThread={
        onOpenThread ?? ((threadId) => navigate(currentThreadHref(threadId)))
      }
      // The app's one new-thread window, on this page's device (docs/ui-principles.md §1).
      onOpenNewThread={props.onOpenNewThread ?? (({ workspaceId }) => openNewThread({ workspaceId: workspaceId ?? null }))}
      renderThreadLink={
        renderThreadLink ??
        (({ thread, children, className, onClick }) => (
          <Link
            to={currentThreadHref(thread.id)}
            className={className}
            onClick={onClick}
          >
            {children}
          </Link>
        ))
      }
      {...(closeAppNavigation
        ? { onCloseAppNavigation: closeAppNavigation }
        : {})}
    />
  );
}
