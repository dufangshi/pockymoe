import { RelayUserMenu } from '../components/RelayUserMenu';
import { SiteInboxTrigger } from '../components/inbox/SiteInboxTrigger';
import { useDesktopSurface, useDesktopWorkbench } from '../desktop/context';
import { devicesHref } from '../lib/devicesRoute';
import { useHostScope } from '../lib/hostCapabilities';
import { translate, useI18n } from '@pockymoe/thread-ui/i18n';
import { useEffect, useState, useSyncExternalStore } from 'react';
import { Navigate, useNavigate, useSearchParams } from 'react-router-dom';
import { MessageSquarePlus, Plus, Settings } from 'lucide-react';
import { ErrorMark, MatterWorkbench } from '@pockymoe/thread-ui';
import type { RelayEffectiveAccessDto, ThreadDto, WorkspaceDto } from '@pockymoe/shared';
import { fetchRelayAccess, fetchThreads, fetchWorkspace, fetchWorkspaces, fetchWorkspaceThreads, markWorkspaceOpened, relayModeActive } from '../lib/api';
import { newThreadScope, searchesDevice, workspaceShare } from '../lib/shareRules';
import { currentRelayDeviceIdFromPath, currentWorkspacesHref, relayDeviceIdFromPath, threadIdFromPath } from '../lib/relayRoutes';
import { beginOpeningThread, isOpeningThread, threadKeyFromHref } from '../lib/openingThread';
import { hasPreparedThread } from './threadCaches';
import { useAppShellNav } from '../components/AppShellNavContext';
import { useCreateWindows } from '../components/create/CreateWindows';
import { RecentThreadMenu } from '../components/RecentThreadMenu';
import { TourLauncherButton } from '../components/onboarding/TourProvider';
import { useWorkbenchNavigation } from './useWorkbenchNavigation';
import { useThreadListPolling } from './useThreadListPolling';
import { appUrl } from '../lib/webBase';
import { usePageSearch } from '../components/usePageSearch';
import { workbenchUrls } from '../lib/workbenchUrls';

const wideRail = () => window.matchMedia('(min-width: 640px)').matches;
const subscribeRailWidth = (changed: () => void) => { const media = window.matchMedia('(min-width: 640px)'); media.addEventListener('change', changed); return () => media.removeEventListener('change', changed); };

// A workspace opens its shell and thread list without choosing a conversation.
export function ThreadsPage() {
  useI18n();
  const hostScope = useHostScope();
  const showAccountRail = useSyncExternalStore(subscribeRailWidth, wideRail);
  const [params] = useSearchParams();
  const workspaceId = params.get('workspaceId');
  const deviceId = currentRelayDeviceIdFromPath();
  const navigate = useNavigate();
  const shell = useAppShellNav();
  const [threads, setThreads] = useState<ThreadDto[]>([]);
  const [workspace, setWorkspace] = useState<WorkspaceDto | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [retry, setRetry] = useState(0);
  const relayRoute = relayModeActive() && Boolean(deviceId);
  const [access, setAccess] = useState<RelayEffectiveAccessDto | null>(null);
  // A workspace share reads its own workspace's routes; the device's lists are not shared.
  const sharedWorkspaceId = workspaceShare(access) && access.workspaceId === workspaceId ? workspaceId : null;
  const newThreads = hostScope ? { allowed: true, workspaceId: null } : newThreadScope(access, relayRoute);
  const canCreate = newThreads.allowed && (!newThreads.workspaceId || newThreads.workspaceId === workspaceId);
  const navigation = useWorkbenchNavigation(null, threads, deviceId, undefined, { workspace, sharesDeviceThreads: true });
  const desktopWorkbench = useDesktopWorkbench(navigation);
  // Keep the workspace list live without selecting newly created threads.
  useThreadListPolling({ enabled: !loading && !!workspace, setThreads, intervalMs: 30_000, includeAgentThreads: true, sharedWorkspaceId });
  useEffect(() => {
    let active = true;
    setLoading(true); setError(null); setWorkspace(null); setThreads([]); setAccess(null);
    if (!workspaceId && !hostScope) return;
    const accessRequest = relayRoute && deviceId && workspaceId
      ? fetchRelayAccess({ deviceId, workspaceId }).catch(() => null)
      : Promise.resolve(null);
    let readAccess: RelayEffectiveAccessDto | null = null;
    void accessRequest.then(found => {
      readAccess = found;
      if (active) setAccess(found);
      return workspaceShare(found) && found.workspaceId === workspaceId
        ? Promise.all([fetchWorkspaceThreads(workspaceId, true), fetchWorkspace(workspaceId).then(value => [value])])
        : Promise.all([fetchThreads(true), fetchWorkspaces()]);
    }).then(([items, workspaces]) => {
      if (!active) return;
      const found = workspaces.find(value => value.id === workspaceId) ?? (hostScope ? workspaces[0] : undefined);
      if (!found && hostScope) { setThreads(items); return; }
      if (!found) throw new Error(translate("workbench.workspaceNotFound"));
      setWorkspace(found); setThreads(items);
      // The owner opened this workspace (docs/workspaces.md); a share recipient's visit is not recorded.
      if (!hostScope && readAccess?.kind !== 'shared') void markWorkspaceOpened(found.id).catch(() => undefined);
    }).catch(caught => {
      if (active) setError(caught instanceof Error ? caught.message : translate("workbench.unableToOpenWorkspace"));
    }).finally(() => { if (active) setLoading(false); });
    return () => { active = false; };
  }, [workspaceId, deviceId, retry, hostScope, relayRoute]);
  const { openNewThread } = useCreateWindows();
  const createThread = () => openNewThread({ deviceId, workspaceId: workspaceId ?? workspace?.id ?? null });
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
  const search = usePageSearch({ deviceId, deviceLabel: translate('search.localDevice'), workspaceId: workspaceId ?? workspace?.id, onNavigate: navigateThread,
    allowGlobal: !hostScope && !loading && searchesDevice(access, relayRoute) });
  if (!workspaceId && !hostScope) return <Navigate to={currentWorkspacesHref()} replace />;
  return <div className="thread-ui-shell thread-ui-viewport-constrained h-full" data-theme-effective={shell?.effectiveTheme ?? 'light'} data-theme-mode={shell?.themeMode ?? 'system'}>
    <MatterWorkbench
      title={workspace?.label ?? translate("workbench.workspace")} homeHref={hostScope ? undefined : appUrl(relayModeActive() ? devicesHref() : '/workspaces')}
      options={workbenchUrls({ ...navigation, ...desktopWorkbench, emptyWorkspace: true, workspacePath: workspace?.absPath ?? '', activeView: 'chat', terminalEnabled: false, onViewChange: () => {}, ...search, ...(canCreate && workspace ? { onNewThread: createThread } : {}), ...(hostScope ? {} : { onOpenSettings: shell?.openSettings }), onNavigate: navigateThread,
        ...(relayModeActive() && !hostScope ? { inboxSlot: <SiteInboxTrigger mode="dynamic" /> } : {}),
        renderThreadMenu: (thread, context, row) => <RecentThreadMenu thread={thread} context={context} row={row} currentKey={navigation.currentKey} onFavorite={navigation.onToggleThreadFavorite} onRenamed={navigation.onThreadRenamed} onRemoved={navigation.onThreadRemoved} hrefAfterRemoving={navigation.hrefAfterRemoving} onNavigate={navigateThread} /> })}
      deviceMonitor={hostScope ? null : <TourLauncherButton />}
      settings={!hostScope && (relayModeActive() && showAccountRail ? <RelayUserMenu rail /> : <button aria-label={translate("workbench.openSettings")} onClick={shell?.openSettings}><Settings data-icon="settings" /></button>)}
      newThread={!loading && !error && canCreate && (!hostScope || workspace) && <button type="button" aria-haspopup="dialog" onClick={createThread} aria-label={translate("workbench.newThread_02057e")}><Plus data-icon="new-thread" /></button>}
      actions={null} threadMenu={null} connection={null} explorer={null} revealExplorer={0}
    >
      {/* On a phone the workbench lists the workspace's threads under this intro,
          which then shrinks to one row (`.matter-workspace-intro`). */}
      <div className="matter-workspace-intro flex h-full flex-col items-center justify-center gap-4 px-6 text-center">
        {loading ? <p role="status" className="workspace-opening">{translate("workbench.openingWorkspace")}</p> : error ? <><p className="flex items-center gap-1.5">{translate("workbench.unableToOpenWorkspace")}{error !== translate("workbench.unableToOpenWorkspace") && <ErrorMark message={error} />}</p><button className="relay-button-secondary rounded-lg px-4 py-2" onClick={() => setRetry(value => value + 1)}>{translate("workbench.retry")}</button></> : <>
          <MessageSquarePlus size={32} className="text-[var(--theme-fg-muted)]" />
          <h1 className="text-xl font-semibold">{workspace?.label ?? translate("workbench.workspace")}</h1>
          <p className="text-sm text-[var(--theme-fg-muted)]">{translate("workbench.yourConversationsInThisWorkspaceWillAppear")}</p>
          {canCreate && <button type="button" aria-haspopup="dialog" onClick={createThread} className="relay-button-primary inline-flex items-center gap-2 rounded-lg px-5 py-3 text-sm font-semibold"><Plus size={18} aria-hidden="true" />{translate("workbench.createThread")}</button>}
        </>}
      </div>
    </MatterWorkbench>
  </div>;
}
