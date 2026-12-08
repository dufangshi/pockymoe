import { RelayUserMenu } from '../components/RelayUserMenu';
import { SiteInboxTrigger } from '../components/inbox/SiteInboxTrigger';
import { relayModeActive } from '../lib/api';
import { formatNumber, translate, useI18n } from '@pockymoe/thread-ui/i18n';
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import { Plus, Settings } from 'lucide-react';
import { ErrorMark, MatterWorkbench, ThreadMap, type MapDeviceExtras, type MapScope, type ThreadMapDevice } from '@pockymoe/thread-ui';
import { useLocation, useNavigate } from 'react-router-dom';
import { IndexedDeviceSwitcher } from '../components/DeviceSwitcher';
import { devicePageHref, devicesHref } from '../lib/devicesRoute';
import { useAppShellNav } from '../components/AppShellNavContext';
import { ConversationSearch } from '../components/ConversationSearch';
import { mapDevice } from '../components/ThreadMapHost';
import { RecentThreadMenu } from '../components/RecentThreadMenu';
import { useWorkbenchNavigation } from '../pages/useWorkbenchNavigation';
import { workbenchUrls } from '../lib/workbenchUrls';
import { appPathname, appUrl } from '../lib/webBase';
import { relayFetchInit, relayUrl } from '../lib/relayOrigin';
import { relayDeviceIdFromPath, threadHref, threadIdFromPath } from '../lib/relayRoutes';
import { beginOpeningThread, isOpeningThread, threadKeyFromHref } from '../lib/openingThread';
import { hasPreparedThread } from '../pages/threadCaches';
import { useDesktopSelector, useDesktopStore, failed, unread } from './data';
import { useDesktopSurface, useDesktopWorkbench } from './context';
import { QuickLook } from './QuickLook';
import { deviceActions } from '../components/managed/deviceActions';
import { useCreateWindows } from '../components/create/CreateWindows';
import { useDeviceActionHost } from '../components/managed/useDeviceActionHost';
import DevicesPage from './devices';
import { deviceCounts } from './devices/model';

export function DesktopMapPage({ visible, mapVisible, revealKey, onOpen }: { visible: boolean; mapVisible: boolean; revealKey: string | null; onOpen(key: string, newWindow?: boolean): void }) {
  const { locale } = useI18n();
  const index = useDesktopSelector(index => index); const store = useDesktopStore();
  const shell = useAppShellNav(); const navigate = useNavigate(); const location = useLocation();
  const { openNewThread } = useCreateWindows();
  // The Devices route's sidebar starts with the device switcher, like a workspace's and a thread's (issue #115).
  const pageDevice = /^\/desktop\/devices\/([^/]+)/.exec(location.pathname)?.[1];
  const devicesHeader = visible && !mapVisible ? { sidebarHeader: <div className="desktop-workspace-device"><IndexedDeviceSwitcher currentId={pageDevice ? decodeURIComponent(pageDevice) : null} hrefFor={id => devicePageHref(id)} /></div> } : {};
  const [scope, setScope] = useState<MapScope>('all'); const [filter, setFilter] = useState('');
  const [quickLook, setQuickLook] = useState<string | null>(null);
  const [renameSupported, setRenameSupported] = useState<ReadonlySet<string>>(new Set());
  const [searchOpen, setSearchOpen] = useState(false);
  const first = index.devices.find(device => device.connected) ?? index.devices[0];
  const firstThreads = useMemo(() => index.threads.filter(thread => thread.deviceId === first?.id), [first?.id, index.threads]);
  const navigation = useWorkbenchNavigation(null, firstThreads, first?.id ?? null, undefined, { sharesDeviceThreads: true, enabled: visible });
  const desktopWorkbench = useDesktopWorkbench(navigation);
  const surface = useDesktopSurface();
  const revealDevice = useCallback((id: string) => { setScope('all'); setFilter(''); surface?.revealInMap(`device:${id}`); }, [surface?.revealInMap]);
  // A device's menu on the map opens the same windows as its card, over the map (issue #114).
  const management = useDeviceActionHost({ onRemoved: id => store.forgetDevice(id), onClosed: () => { void store.refresh(); } });
  const { manage, renameSupported: relayRenames, addToProject } = management;
  const previous = useRef(new Map<string, ThreadMapDevice>());
  const devices = useMemo(() => index.devices.map(device => {
    const workspaces = index.workspaces.filter(workspace => workspace.deviceId === device.id), threads = index.threads.filter(thread => thread.deviceId === device.id);
    const activity = index.activity[device.id] ?? null;
    const cached = previous.current.get(device.id);
    const candidate = mapDevice(device.id, device.name, workspaces, threads, activity);
    const decorate = (tile: typeof candidate.workspaces[number]['threads'][number]) => {
      const source = index.threads.find(thread => thread.key === tile.key);
      if (source) {
        tile.unread = !failed(source) && source.status !== 'interrupted' && unread(source);
        if (source.requests[0]) tile.needsInput = { kind: source.requests[0].kind, summary: source.requests[0].summary, requestId: source.requests[0].id };
      }
      tile.children?.forEach(decorate);
    };
    candidate.workspaces.forEach(workspace => workspace.threads.forEach(decorate));
    candidate.state = device.connected ? device.cachedAt ? 'ready' : 'loading' : 'offline';
    if (device.cachedAt) candidate.cachedAt = device.cachedAt;
    // The shared map owns tile layout; unchanged device subtrees retain identity.
    if (cached && JSON.stringify(cached) === JSON.stringify(candidate)) return cached;
    previous.current.set(device.id, candidate); return candidate;
  // translate in mapDevice reads the shared locale store.
  // eslint-disable-next-line react-hooks/exhaustive-deps
  }), [index.activity, index.devices, index.threads, index.workspaces, locale]);
  const deviceIds = index.devices.map(device => device.id).sort().join(',');
  useEffect(() => {
    if (!visible) { setSearchOpen(false); setQuickLook(null); return; }
    let active = true;
    for (const id of deviceIds.split(',').filter(Boolean)) void fetch(relayUrl(`relay/devices/${encodeURIComponent(id)}`), relayFetchInit(`relay/devices/${encodeURIComponent(id)}`, { method: 'OPTIONS', credentials: 'include' })).then(response => {
      if (active && /\bPATCH\b/i.test(response.headers.get('allow') ?? '')) setRenameSupported(previous => new Set([...previous, id]));
    }).catch(() => undefined);
    return () => { active = false; };
  }, [visible, deviceIds]);
  useLayoutEffect(() => {
    if (mapVisible && devices.some(device => device.workspaces.length) && !performance.getEntriesByName('pockymoe-desktop-map-paint').length) performance.measure('pockymoe-desktop-map-paint', 'pockymoe-desktop-shell-mount');
  }, [devices, mapVisible]);
  const extras = useMemo(() => Object.fromEntries(index.devices.map(device => {
    const { metrics, ...extra } = index.extras[device.id] ?? {}; const counts = deviceCounts(index, device.id);
    const compactMetrics = metrics ? [`CPU ${metrics.cpu.usagePercent?.toFixed(0) ?? '—'}%`, `${translate('desktopShell.memory')} ${metrics.memory.usagePercent?.toFixed(0) ?? '—'}%`, ...(metrics.gpus.length ? [`GPU ${metrics.gpus[0]?.usagePercent?.toFixed(0) ?? '—'}%`] : [])].join(' · ') : undefined;
    const value: MapDeviceExtras = { ...extra, ...(compactMetrics ? { metrics: compactMetrics } : {}), runningCount: counts.running, waitingCount: counts.attention,
      menuItems: deviceActions(device, { navigate, newThread: () => openNewThread({ deviceId: device.id }), manage: action => manage(device, action), renameSupported: relayRenames && renameSupported.has(device.id), reveal: () => revealDevice(device.id), addToProject: addToProject && (() => addToProject(device)) }),
    };
    return [device.id, value];
  // translate reads the shared locale store; menu labels must refresh with it.
  // eslint-disable-next-line react-hooks/exhaustive-deps
  })), [index, navigate, manage, relayRenames, renameSupported, revealDevice, locale, addToProject]);
  const navigateThread = useCallback((href: string) => {
    const path = appPathname(href);
    const targetKey = threadKeyFromHref(path);
    if (targetKey && isOpeningThread(targetKey)) return;
    if (targetKey) {
      const threadId = threadIdFromPath(path);
      const deviceId = relayDeviceIdFromPath(path);
      if (threadId && !hasPreparedThread(threadId, deviceId)) beginOpeningThread(path);
    }
    navigate(path);
  }, [navigate]);
  return <div className="desktop-map-scene thread-ui-shell thread-ui-viewport-constrained" hidden={!visible} inert={!visible} data-theme-effective={shell?.effectiveTheme} data-theme-mode={shell?.themeMode}>
    <MatterWorkbench title={translate('desktopShell.map')} homeHref={appUrl(relayModeActive() ? devicesHref() : '/workspaces')} options={workbenchUrls({ ...navigation, ...desktopWorkbench, ...devicesHeader, workspaceControlsEnabled: false, emptyWorkspace: !visible, activeView: 'chat', terminalEnabled: false, onViewChange: () => {}, onNavigate: navigateThread, onSearch: () => setSearchOpen(true), searchOpen,
      ...(relayModeActive() ? { inboxSlot: <SiteInboxTrigger mode="dynamic" /> } : {}),
      search: <ConversationSearch threadId={firstThreads[0]?.id ?? ''} workspaceId={firstThreads[0]?.workspaceId ?? ''} deviceLabel={first?.name ?? translate('desktopShell.devices')} deviceId={first?.id} initialScope="device" allowGlobal turns={[]} open={searchOpen} onOpen={() => setSearchOpen(true)} onClose={() => setSearchOpen(false)} onSelect={(_turns, turnId, itemId, query) => { if (firstThreads[0]) { setSearchOpen(false); navigateThread(`${threadHref(firstThreads[0].id, first?.id)}?${new URLSearchParams({ turnId, itemId, query })}`); } }} onNavigate={(match, query) => { setSearchOpen(false); navigateThread(`${threadHref(match.threadId, first?.id)}?${new URLSearchParams({ query, ...(match.turnId ? { turnId: match.turnId } : {}), ...(match.itemId ? { itemId: match.itemId } : {}) })}`); }} />,
      renderThreadMenu: (thread, context, row) => <RecentThreadMenu thread={thread} context={context} row={row} currentKey={navigation.currentKey} onFavorite={navigation.onToggleThreadFavorite} onRenamed={navigation.onThreadRenamed} onRemoved={navigation.onThreadRemoved} hrefAfterRemoving={navigation.hrefAfterRemoving} onNavigate={navigateThread} />,
    })} settings={relayModeActive() ? <RelayUserMenu rail /> : <button aria-label={translate('desktopShell.settings')} onClick={shell?.openSettings}><Settings data-icon="settings" /></button>} newThread={<button aria-label={translate('workbench.newThread')} onClick={() => openNewThread({ deviceId: first?.connected ? first.id : null })}><Plus data-icon="new-thread" /></button>} actions={null} threadMenu={null} connection={<span className="desktop-online-count">{translate('desktopShell.onlineCount', { count: formatNumber(index.devices.filter(device => device.connected).length) })}</span>} explorer={null} revealExplorer={0}>
      <div className="desktop-map-persistent" hidden={!mapVisible} inert={!mapVisible}><ThreadMap devices={devices} presentation="page" stableLayout openingKey={navigation.openingKey} scope={scope} onScopeChange={setScope} filterText={filter} onFilterChange={setFilter} deviceExtras={extras} revealKey={revealKey} pulseKeys={index.pulseKeys} onQuickLook={setQuickLook} onOpen={thread => onOpen(thread.key)} onNavigate={href => navigateThread(appPathname(href))} onRetry={id => { void store.probeDevice(id).then(online => { if (online) void store.refreshDevice(id); }); }} actions={index.error ? <ErrorMark message={index.error} onRetry={() => { void store.refresh(); }} /> : undefined} /></div>
      {visible && !mapVisible ? <div className="desktop-map-route"><DevicesPage onRevealDevice={revealDevice} /></div> : null}
      {mapVisible ? management.windows : null}
      {quickLook && mapVisible ? <QuickLook threadKey={quickLook} onClose={() => setQuickLook(null)} onOpen={(key, newWindow) => { setQuickLook(null); onOpen(key, newWindow); }} /> : null}
    </MatterWorkbench>
  </div>;
}
