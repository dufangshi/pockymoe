import { useThreadReadState } from './useThreadReadState';
import { SessionReconnect } from '../components/auth/SessionReconnect';
import { ThreadMapProvider } from '../components/ThreadMapHost';
import { useCallback, useEffect, useMemo, useState, type ReactNode } from 'react';
import { Navigate, useLocation, useNavigate } from 'react-router-dom';
import { PersistentWorkbenchNavigation } from '@pockymoe/thread-ui';
import { fetchRelaySession } from '../lib/api';
import { relayDeviceIdFromPath, threadHref, threadIdFromPath } from '../lib/relayRoutes';
import { beginOpeningThread, isOpeningThread } from '../lib/openingThread';
import { hasPreparedThread } from '../pages/threadCaches';
import { appPathname } from '../lib/webBase';
import { useAppShellNav } from '../components/AppShellNavContext';
import { DesktopIndexStore, DesktopStoreContext, useRouteDevice } from './data';
import { DesktopSurfaceContext, hasWorkspaceContext } from './context';
import { ActivitySection } from './ActivitySection';
import { ShellRail } from './ShellRail';
import './desktop.css';
import './web-shell.css';

/** The account owns the index for the lifetime of this navigation shell. A
 * Devices route consumes it; leaving Devices must never stop sidebar updates. */
export default function WebEntry({ children }: { children: ReactNode }) {
  const [store, setStore] = useState<DesktopIndexStore | null>(null);
  const [signedOut, setSignedOut] = useState(false);
  const [failure, setFailure] = useState<string | null>(null);
  const [attempt, setAttempt] = useState(0);
  const location = useLocation();
  useEffect(() => {
    let cancelled = false, created: DesktopIndexStore | undefined;
    void (async () => {
      const session = await fetchRelaySession();
      if (cancelled) return;
      if (!session.authenticated || !session.user || session.user.role === 'admin') { setSignedOut(true); return; }
      // A browser keeps live sockets only for the devices its page shows.
      created = new DesktopIndexStore(session.user.id, undefined, { liveDevices: 'focused' }); await created.hydrate();
      if (cancelled) return;
      setStore(created); created.start();
    })().catch(error => { if (!cancelled) setFailure(String(error)); });
    return () => { cancelled = true; created?.stop(); };
  }, [attempt]);
  if (failure && !store) return <SessionReconnect error={failure} retry={() => { setFailure(null); setAttempt(value => value + 1); }} />;
  if (signedOut) return <Navigate to={'/relay-portal?returnTo=' + encodeURIComponent(location.pathname + location.search)} replace />;
  if (!store) return null;
  return <DesktopStoreContext.Provider value={store}><ThreadMapProvider><WebNavigation store={store}>{children}</WebNavigation></ThreadMapProvider></DesktopStoreContext.Provider>;
}
function WebNavigation({ children, store }: { children: ReactNode; store: DesktopIndexStore }) {
  const location = useLocation(), navigate = useNavigate(), shell = useAppShellNav();
  const open = useCallback((target: string) => {
    const thread = store.getSnapshot().threads.find(thread => thread.key === target);
    const path = thread ? threadHref(thread.id, thread.deviceId) : appPathname(target);
    if (isOpeningThread(target) || isOpeningThread(path)) return;
    const threadId = threadIdFromPath(path);
    const deviceId = relayDeviceIdFromPath(path);
    if (threadId && !['new', 'import'].includes(threadId) && !hasPreparedThread(threadId, deviceId)) {
      beginOpeningThread(path);
    }
    navigate(path);
  }, [navigate, store]);
  const openMap = useCallback(() => shell?.openThreadMap?.(), [shell?.openThreadMap]);
  const workspaceControlsEnabled = hasWorkspaceContext(location.pathname, location.search);
  const surface = useMemo(() => ({ multiWindow: false, routeReady() {}, workspaceControlsEnabled, openMap,
    revealInMap: openMap, railLeading: <ShellRail openMap={openMap} />,
    renderActivity: (navigation: import('./context').NavigationActions) => <ActivitySection navigation={navigation} onOpen={open} />,
  }), [openMap, open, workspaceControlsEnabled]);
  useThreadReadState(store, location.pathname);
  useRouteDevice(store, location.pathname);
  return <DesktopSurfaceContext.Provider value={surface}>
    <div className="web-navigation-shell thread-ui-shell thread-ui-viewport-constrained" data-navigation-shell data-theme-effective={shell?.effectiveTheme} data-theme-mode={shell?.themeMode}>
      <PersistentWorkbenchNavigation><div className="web-navigation-route">{children}</div></PersistentWorkbenchNavigation>
    </div>
  </DesktopSurfaceContext.Provider>;
}
