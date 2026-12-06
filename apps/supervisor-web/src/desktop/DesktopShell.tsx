import { useThreadReadState } from './useThreadReadState';
import { translate, useI18n } from '@pockymoe/thread-ui/i18n';
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type CSSProperties, type ReactNode } from 'react';
import { ShellRail } from './ShellRail';
import { useLocation, useNavigate } from 'react-router-dom';
import { AppShellNavContext, useAppShellNav } from '../components/AppShellNavContext';
import { appPathname, appUrl } from '../lib/webBase';
import { relayDeviceIdFromPath, threadHref, threadIdFromPath } from '../lib/relayRoutes';
import { beginOpeningThread, isOpeningThread } from '../lib/openingThread';
import { hasPreparedThread } from '../pages/threadCaches';
import { useDesktopSelector, useDesktopStore, useRouteDevice } from './data';
import { ActivitySection } from './ActivitySection';
import { ClientUpdateButton } from './ClientUpdateButton';
import { chromeInsets, insetStyle, useChromeInsets } from './windowControls';
import { DesktopSurfaceContext, hasWorkspaceContext, type NavigationActions } from './context';
import { DesktopMapPage } from './MapPage';
import { focusedKeyFromPath, handleHostCommand, syncActivity } from './integration';
import type { DesktopCapabilities } from './host';
import { matchesModKey } from '@pockymoe/thread-ui';
import { useCreateWindows } from '../components/create/CreateWindows';
import './desktop.css';

export function DesktopShell({ children, capabilities }: { children: ReactNode; capabilities: DesktopCapabilities }) {
  const { locale } = useI18n();
  const index = useDesktopSelector(index => index); const store = useDesktopStore();
  const location = useLocation(); const navigate = useNavigate(); const shell = useAppShellNav();
  const host = window.pockymoeHost!;
  const [paintedPath, setPaintedPath] = useState(location.pathname);
  const mapVisible = paintedPath === '/';
  const devicesPage = paintedPath === '/desktop/devices' || paintedPath.startsWith('/desktop/devices/');
  const readyRoutePath = useRef<string | null>(null);
  const routeReady = useCallback((path: string) => { if (route.current === path) { readyRoutePath.current = path; setPaintedPath(path); } }, []);
  useLayoutEffect(() => {
    // Returning to the route already mounted underneath the overlay needs no
    // asynchronous preparation: reveal it before this frame is painted.
    if (location.pathname === '/' || location.pathname.startsWith('/desktop/devices') || readyRoutePath.current === location.pathname) setPaintedPath(location.pathname);
  }, [location.pathname]);
  const [revealKey, setRevealKey] = useState<string | null>(null);
  const route = useRef(location.pathname); route.current = location.pathname;
  const openMap = useCallback(() => navigate('/'), [navigate]);
  const revealInMap = useCallback((key: string) => { setRevealKey(null); navigate('/'); requestAnimationFrame(() => setRevealKey(key)); }, [navigate]);
  const open = useCallback((target: string, newWindow = false) => {
    const thread = store.getSnapshot().threads.find(thread => thread.key === target);
    const path = thread ? threadHref(thread.id, thread.deviceId) : appPathname(target);
    if (newWindow && capabilities.features.multiWindow && typeof host.window?.openThread === 'function') {
      host.window.openThread(appUrl(path), { newWindow: true });
      return;
    }
    if (isOpeningThread(target) || isOpeningThread(path)) return;
    const threadId = threadIdFromPath(path);
    const deviceId = relayDeviceIdFromPath(path);
    if (
      threadId &&
      !['new', 'import'].includes(threadId) &&
      readyRoutePath.current !== path &&
      !hasPreparedThread(threadId, deviceId)
    ) {
      beginOpeningThread(path);
    }
    navigate(path);
  }, [capabilities.features.multiWindow, host, navigate, store]);
  const { openNewThread } = useCreateWindows();
  // On the page's device; elsewhere (the map, devices) the window picks the first online one.
  const newThread = useCallback(() => {
    const currentDevice = route.current.match(/^\/devices\/([^/]+)/)?.[1];
    openNewThread({ deviceId: currentDevice ? decodeURIComponent(currentDevice) : null });
  }, [openNewThread]);
  useEffect(() => { store.setMapVisible(mapVisible); return () => store.setMapVisible(false); }, [mapVisible, store]);
  useEffect(() => {
    window.dispatchEvent(new Event('pockymoe-desktop-route'));
    const key = focusedKeyFromPath(location.pathname);
    const thread = store.getSnapshot().threads.find(thread => thread.key === key);
    host.window?.setTitle(thread?.title ?? (mapVisible ? translate('desktopShell.mapWindowTitle') : 'Pockymoe'));
  }, [host, location.pathname, mapVisible, store, locale]);
  useThreadReadState(store, location.pathname);
  useRouteDevice(store, location.pathname);
  useEffect(() => syncActivity(store, host, () => focusedKeyFromPath(route.current), capabilities.features.badge), [capabilities.features.badge, host, store]);
  useEffect(() => {
    if (typeof host.onCommand !== 'function') return;
    return host.onCommand(command => { void handleHostCommand(command, { store, navigate, openMap, revealInMap, newThread, openUpstreams: () => shell?.openSettingsSection?.('upstreams') }).then(result => host.commandResult(command.id, result)); });
  }, [host, navigate, newThread, openMap, revealInMap, shell, store]);
  useEffect(() => {
    const key = (event: KeyboardEvent) => {
      // Mod is ⌘ on a Mac, where Ctrl+K kills to the end of the line, and Ctrl elsewhere (§19).
      // AltGr reports Ctrl+Alt on Windows and is not Mod.
      if (!matchesModKey(event) || event.altKey) return;
      if (event.key === '0') { event.preventDefault(); openMap(); }
      else if (event.key.toLowerCase() === 'k') {
        // A terminal or code editor keeps Mod+K (kill line, the editor's chords) and its focus.
        const target = event.target instanceof Element ? event.target : null;
        if (target?.closest('.xterm, .monaco-editor')) return;
        event.preventDefault();
        const input = Array.from(document.querySelectorAll<HTMLInputElement>('.workbench-search.is-open input')).find(field => field.getClientRects().length);
        if (input) input.focus();
        else Array.from(document.querySelectorAll<HTMLButtonElement>('.matter-search-trigger')).find(button => button.getClientRects().length)?.click();
      }
    };
    window.addEventListener('keydown', key); return () => window.removeEventListener('keydown', key);
  }, [openMap]);
  const railLeading = useMemo(() => <ShellRail openMap={openMap} mapVisible={mapVisible} mapShortcut={capabilities.platform === 'darwin' ? '⌘0' : 'Ctrl+0'} />, [openMap, mapVisible, capabilities.platform]);
  const railBottomLeading = useMemo(() => <ClientUpdateButton host={host} enabled={capabilities.features.updates === true} />, [host, capabilities.features.updates]);

  const workspaceControlsEnabled = hasWorkspaceContext(location.pathname, location.search);
  const surface = useMemo(() => ({ routeReady, workspaceControlsEnabled, multiWindow: capabilities.features.multiWindow, openMap, revealInMap, railLeading, railBottomLeading, renderActivity: (navigation: NavigationActions) => <ActivitySection navigation={navigation} onOpen={open} /> }), [routeReady, capabilities.features.multiWindow, openMap, revealInMap, railLeading, railBottomLeading, open, workspaceControlsEnabled]);
  const chrome = capabilities.windowChrome;
  const insets = useChromeInsets(chrome) ?? chromeInsets(chrome);
  const style = insetStyle(insets) as CSSProperties;
  const shellValue = useMemo(() => shell ? { ...shell, openThreadMap: openMap } : shell, [shell, openMap]);
  return <DesktopSurfaceContext.Provider value={surface}><AppShellNavContext.Provider value={shellValue}><div className="desktop-surface" data-desktop-surface style={style}>
    <DesktopMapPage visible={mapVisible || devicesPage} mapVisible={mapVisible} revealKey={revealKey} onOpen={open} />
    <div className="desktop-route" hidden={mapVisible || devicesPage} inert={mapVisible || devicesPage}>{children}</div>
  </div></AppShellNavContext.Provider></DesktopSurfaceContext.Provider>;
}
