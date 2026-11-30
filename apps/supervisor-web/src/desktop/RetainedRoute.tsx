import { useContext, useLayoutEffect, useRef, useState } from 'react';
import { UNSAFE_LocationContext, useLocation, useOutlet } from 'react-router-dom';
import type { ReactNode } from 'react';
import { HostCapabilitiesProvider } from '../lib/hostCapabilities';
import { HostScopeRouteGate } from '../components/HostScopeRouteGate';
import { AppShellSettingsDialog } from '../components/AppShellSettingsDialog';
import { DeviceSettingsDialog } from '../components/DeviceSettingsDialog';
import { hasPreparedThread, prepareDesktopThread } from '../pages/ThreadDetailPage';
import { relayDeviceIdFromPath, threadIdFromPath } from '../lib/relayRoutes';
import {
  beginOpeningThread,
  finishOpeningThread,
  markOpeningThreadCommitted,
  THREAD_OPEN_COMMIT_BOUND_MS,
} from '../lib/openingThread';
import { RetainedRouteActiveContext, useDesktopSurface } from './context';

type LocationContextValue = React.ContextType<typeof UNSAFE_LocationContext>;

interface RouteSnapshot {
  outlet: ReactNode;
  locationContext: LocationContextValue;
  path: string;
  search: string;
  scope: string;
}

/**
 * Freeze the currently painted outlet and its Router location across thread
 * transitions. Fast loads (< 200ms) and cached threads commit directly into the
 * real conversation with no skeleton flash; slow loads commit at the 200ms
 * bound into the thread page's loading skeleton so the route never appears
 * stuck on the previous view. A newer click supersedes any in-flight open.
 */
export function useBoundedThreadRoute({ retainOverlay }: { retainOverlay: boolean }) {
  const location = useLocation();
  const locationContext = useContext(UNSAFE_LocationContext);
  const outlet = useOutlet();
  const overlay =
    retainOverlay &&
    (location.pathname === '/' || location.pathname.startsWith('/desktop/devices'));
  const scope = relayDeviceIdFromPath(location.pathname) ?? 'local';
  const snapshot: RouteSnapshot = {
    outlet,
    locationContext,
    path: location.pathname,
    search: location.search,
    scope,
  };
  const [shown, setShown] = useState<RouteSnapshot | null>(() => (overlay ? null : snapshot));
  const current = useRef(snapshot);
  current.current = snapshot;
  const shownRef = useRef(shown);
  shownRef.current = shown;
  const pendingTargetRef = useRef<{ key: string; startedAt: number } | null>(null);

  useLayoutEffect(() => {
    if (overlay) {
      pendingTargetRef.current = null;
      finishOpeningThread();
      return;
    }
    const next = current.current;
    const thread = threadIdFromPath(next.path);
    const isThread = Boolean(thread && !['new', 'import'].includes(thread));
    if (!isThread) {
      pendingTargetRef.current = null;
      finishOpeningThread();
      setShown(next);
      return;
    }
    const deviceId = next.scope === 'local' ? null : next.scope;
    const key = `${next.scope}:${thread!}`;
    // Returning to the already-mounted thread or opening a cached thread needs
    // no wait or skeleton: commit on this frame.
    if (shownRef.current?.path === next.path || hasPreparedThread(thread!, deviceId)) {
      pendingTargetRef.current = null;
      finishOpeningThread(key);
      setShown(next);
      return;
    }

    let active = true;
    let committed = false;
    let timer: ReturnType<typeof setTimeout> | null = null;
    const now = Date.now();
    if (pendingTargetRef.current?.key !== key) {
      pendingTargetRef.current = { key, startedAt: now };
    }
    const remainingMs = Math.max(
      0,
      THREAD_OPEN_COMMIT_BOUND_MS - (now - pendingTargetRef.current.startedAt),
    );
    beginOpeningThread(next.path);

    const commit = (fromPrepare: boolean) => {
      if (!active || committed) return;
      committed = true;
      if (timer !== null) {
        clearTimeout(timer);
        timer = null;
      }
      if (pendingTargetRef.current?.key === key) {
        pendingTargetRef.current = null;
      }
      if (fromPrepare) {
        finishOpeningThread(key);
      } else {
        markOpeningThreadCommitted(key);
      }
      setShown(next);
    };

    timer = setTimeout(() => commit(false), remainingMs);
    // Keep the previous page briefly while fast summaries load; at the bound
    // (or immediately on fast resolve/failure) commit into the thread page.
    void prepareDesktopThread(thread!, deviceId).then(
      () => commit(true),
      () => commit(true),
    );
    return () => {
      active = false;
      if (timer !== null) clearTimeout(timer);
    };
  }, [location.key, location.pathname, location.search, overlay]);

  return { shown, overlay, location };
}

/** Desktop retained route: Devices and Map are overlays that never unmount the
 * underlying thread, its scroll DOM, or its decryption state. */
export function RetainedDesktopRoute() {
  const { shown, overlay, location } = useBoundedThreadRoute({ retainOverlay: true });
  return (
    <>
      {shown ? (
        <RetainedRouteActiveContext.Provider
          value={!overlay && location.pathname === shown.path}
        >
          <UNSAFE_LocationContext.Provider value={shown.locationContext}>
            <HostCapabilitiesProvider scope={shown.scope}>
              <RoutePaintReady path={shown.path} visit={shown}>
                <HostScopeRouteGate>{shown.outlet}</HostScopeRouteGate>
              </RoutePaintReady>
            </HostCapabilitiesProvider>
          </UNSAFE_LocationContext.Provider>
        </RetainedRouteActiveContext.Provider>
      ) : null}
      <AppShellSettingsDialog />
      <DeviceSettingsDialog />
    </>
  );
}

/**
 * Non-desktop bounded thread outlet for browser and phone layouts. Shares the
 * exact 200ms bounded commit and immediate opening feedback without mounting
 * desktop surface chrome or `.desktop-route`.
 */
export function BoundedThreadOutlet({ bare = false }: { bare?: boolean }) {
  const { shown } = useBoundedThreadRoute({ retainOverlay: false });
  if (!shown) return null;
  if (bare) {
    return (
      <UNSAFE_LocationContext.Provider value={shown.locationContext}>
        {shown.outlet}
      </UNSAFE_LocationContext.Provider>
    );
  }
  return (
    <UNSAFE_LocationContext.Provider value={shown.locationContext}>
      <HostCapabilitiesProvider scope={shown.scope}>
        <HostScopeRouteGate>{shown.outlet}</HostScopeRouteGate>
      </HostCapabilitiesProvider>
    </UNSAFE_LocationContext.Provider>
  );
}

/** Scope discovery is part of readiness too. Keep the previous page until this
 * child can mount, rather than hiding it while HostCapabilitiesProvider is null. */
function RoutePaintReady({ path, visit, children }: { path: string; visit: object; children: ReactNode }) {
  const ready = useDesktopSurface()?.routeReady;
  useLayoutEffect(() => { ready?.(path); }, [path, visit, ready]);
  return children;
}
