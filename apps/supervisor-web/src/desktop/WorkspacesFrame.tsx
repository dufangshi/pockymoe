import { RelayUserMenu } from '../components/RelayUserMenu';
import { SiteInboxTrigger } from '../components/inbox/SiteInboxTrigger';
import { relayModeActive } from '../lib/api';
import { useSyncExternalStore, useMemo, type ReactNode } from 'react';
import { Link, useLocation, useNavigate } from 'react-router-dom';
import { FileInput, LayoutDashboard, Plus, Settings } from 'lucide-react';
import { MatterWorkbench, Select } from '@pockymoe/thread-ui';
import { translate, useI18n } from '@pockymoe/thread-ui/i18n';
import { useDesktopSurface, useDesktopWorkbench } from './context';
import { useDesktopSelector } from './data';
import { useWorkbenchNavigation } from '../pages/useWorkbenchNavigation';
import { appUrl } from '../lib/webBase';
import { devicesHref } from '../lib/devicesRoute';
import { AccountHubTabs } from './devices/DevicesNavigation';
import { usePageSearch } from '../components/usePageSearch';
import { workbenchUrls } from '../lib/workbenchUrls';
import { currentRelayScopedPath, relayDeviceIdFromPath, threadIdFromPath, workspacesHref } from '../lib/relayRoutes';
import { beginOpeningThread, isOpeningThread, threadKeyFromHref } from '../lib/openingThread';
import { hasPreparedThread } from '../pages/threadCaches';
import { useAppShellNav } from '../components/AppShellNavContext';
import { RecentThreadMenu } from '../components/RecentThreadMenu';
import { IndexedDeviceSwitcher } from '../components/DeviceSwitcher';
import { useCreateWindows } from '../components/create/CreateWindows';

const desktopWidth = () => window.matchMedia('(min-width: 640px)').matches;
const subscribeWidth = (changed: () => void) => { const media = window.matchMedia('(min-width: 640px)'); media.addEventListener('change', changed); return () => media.removeEventListener('change', changed); };
export function useDesktopWorkspaceLayout() {
  const surface = useDesktopSurface();
  const wide = useSyncExternalStore(subscribeWidth, desktopWidth);
  return Boolean(surface) && wide;
}

/** Desktop navigation lives in the sidebar. Phones and local browsers retain
 * ProductHeader (§9 exception in docs/ui-principles.md). */
export function WorkspacesFrame({ deviceId, children, sharedOnly }: { deviceId: string | null; children: ReactNode; sharedOnly: boolean }) {
  useI18n();
  const index = useDesktopSelector(index => index);
  const threads = useMemo(() => index.threads.filter(thread => thread.deviceId === deviceId), [deviceId, index.threads]);
  const navigation = useWorkbenchNavigation(null, threads, deviceId, undefined, { sharesDeviceThreads: true });
  const desktop = useDesktopWorkbench(navigation);
  const surface = useDesktopSurface();
  const shell = useAppShellNav(); const navigate = useNavigate(); const location = useLocation();
  const { openNewThread, openNewWorkspace } = useCreateWindows();
  const showAccountHub = relayModeActive() && location.pathname.replace(/\/+$/, '') === '/desktop/orgs';
  const navigateThread = (href: string) => {
    const targetKey = threadKeyFromHref(href);
    if (targetKey && isOpeningThread(targetKey)) return;
    if (targetKey) {
      const nextId = threadIdFromPath(href);
      const nextDevice = relayDeviceIdFromPath(href);
      if (nextId && !hasPreparedThread(nextId, nextDevice)) beginOpeningThread(href);
    }
    navigate(href);
  };
  const search = usePageSearch({ deviceId, deviceLabel: index.devices.find(device => device.id === deviceId)?.name ?? '', allowGlobal: Boolean(deviceId) && !sharedOnly, onNavigate: navigateThread });
  const actions = <div className="desktop-workspace-actions">
    {!sharedOnly && <button type="button" aria-haspopup="dialog" onClick={() => openNewWorkspace({ deviceId })}><Plus size={16} aria-hidden />{translate('files.addWorkspace')}</button>}
    {!sharedOnly && <Link to={currentRelayScopedPath('/threads/import')}><FileInput size={16} aria-hidden />{translate('files.importSession')}</Link>}
    <button onClick={surface?.openMap}><LayoutDashboard size={16} aria-hidden />{translate('workbench.threadMap')}</button>
  </div>;
  return <div className="thread-ui-shell thread-ui-viewport-constrained desktop-workspaces-shell" data-theme-effective={shell?.effectiveTheme} data-theme-mode={shell?.themeMode}>
    <MatterWorkbench homeHref={appUrl(relayModeActive() ? devicesHref() : '/workspaces')} title={translate('files.workspaces')} options={workbenchUrls({ ...navigation, ...desktop, workspaceControlsEnabled: false, emptyWorkspace: true, activeView: 'chat', terminalEnabled: false, onViewChange: () => {}, ...search, onOpenSettings: shell?.openSettings, ...(deviceId && !sharedOnly ? { onNewThread: () => openNewThread({ deviceId }) } : {}), onNavigate: navigateThread,
      ...(relayModeActive() ? { inboxSlot: <SiteInboxTrigger mode="dynamic" /> } : {}),
      // The one device switcher (issue #115): the account's devices and those shared with it.
      sidebarHeader: <div className="desktop-workspace-device"><IndexedDeviceSwitcher currentId={deviceId} hrefFor={workspacesHref} /></div>,
      sidebarLeading: <>{actions}{desktop.sidebarLeading}</>,
      renderThreadMenu: (thread, context, row) => <RecentThreadMenu thread={thread} context={context} row={row} currentKey={navigation.currentKey} onFavorite={navigation.onToggleThreadFavorite} onRenamed={navigation.onThreadRenamed} onRemoved={navigation.onThreadRemoved} hrefAfterRemoving={navigation.hrefAfterRemoving} onNavigate={navigateThread} />,
    })} settings={relayModeActive() ? <RelayUserMenu rail /> : <button aria-label={translate('desktopShell.settings')} onClick={shell?.openSettings}><Settings data-icon="settings" /></button>} newThread={null} actions={null} threadMenu={null} connection={null} explorer={null} revealExplorer={0}>
      <div className="desktop-workspaces-scroll">
        {showAccountHub ? <div className="account-hub-bar desktop-account-hub-bar"><AccountHubTabs /></div> : null}
        {children}
      </div>
    </MatterWorkbench>
  </div>;
}
