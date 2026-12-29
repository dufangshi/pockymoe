import { DevicesPageTabs, UnprotectedDevicesButton } from './DevicesNavigation';
import { useAccountShareAttention } from '../../components/sharedAccess/useAccountShareAttention';
import { sharedItems } from '../../components/sharedAccess/model';
import { orgAttention, useOrgList } from '../../pages/orgs/useOrgs';
import { useEffect, useMemo, useState, type ReactNode } from 'react';
import { Link, useLocation, useNavigate, useParams, useSearchParams } from 'react-router-dom';
import { ArrowLeft, ArrowRight, CheckCircle2, Monitor, RefreshCw, Timer } from 'lucide-react';
import { translate, useI18n } from '@pockymoe/thread-ui/i18n';
import { Select, SettingsPanels, useVisibleClock } from '@pockymoe/thread-ui';
import { useDesktopSelector, useDesktopStore, useFocusedDevices, useVisitedDevice, type DesktopDevice } from '../data';
import { DeviceManagement, DeviceStatusLine } from '../../components/DeviceManagement';
import { DeviceStateMark } from '../../components/DeviceStateMark';
import { deviceSettingsSections } from '../../components/AppShellSettingsDialog';
import { usePendingProtection } from '../../components/DeviceSetupProgress';
import { deviceActions, type DeviceManageAction } from '../../components/managed/deviceActions';
import { ManagedObjectMenu } from '../../components/managed/ManagedObjectMenu';
import { DeviceProjectsPanel } from '../../components/projects/DeviceProjectsPanel';
import { OrgDevicesList, ProjectDevicesList } from '../../components/projects/ProjectDevicesList';
import { SiteInboxTrigger } from '../../components/inbox/SiteInboxTrigger';
import { useDeviceActionHost } from '../../components/managed/useDeviceActionHost';
import { fetchAgentIsolation } from '../../lib/api';
import { prefetchDeviceSettings } from '../../lib/deviceSettingsPrefetch';
import { deviceSetupText } from '../../lib/deviceSetupI18n';
import { devicePageHref, deviceSettingsHref, type DevicePageTab } from '../../lib/devicesRoute';
import { workspacesHref } from '../../lib/relayRoutes';
import { useMediaQuery } from '../../lib/useMediaQuery';
import { DeviceCard } from './DeviceCard';
import {
  BatchUpdateSummary,
  UpdateAllDevicesButton,
  UpdateAllDevicesDialog,
} from './UpdateAllDevices';
import type { BatchDeviceInput } from './batchUpdate';
import { useBatchSupervisorUpdate } from './useBatchSupervisorUpdate';
import { SandboxPanel } from '../../components/sandboxes/SandboxPanel';
import { MySetupPage } from '../../components/deviceSetup/MySetupPage';
import { PersonalSetupsPanel } from '../../components/deviceSetup/PersonalSetupsPanel';
import { SandboxDeviceLabel } from '../../components/sandboxes/SandboxDeviceLabel';
import { HourlyActivityChart, TurnsChart, UsageChart, type ChartSource } from './Charts';
import { Info, UsagePanel } from './UsagePanel';
import { UsageChartsSkeleton, type UsageLoadingInfo } from './UsageSkeleton';
import { UsageTrends } from './UsageTrends';
import { WindowRangeControl } from './WindowRangeControl';
import { age, aggregate, aggregateHourly, calendarDays, dateKey, deviceCounts, duration, partialSummary, runtimeHours, supportsHourly, type TurnOrigin, type StatsSummary, type StatsWindowSpec } from './model';
import { formatCustomParam, nearestCalendarRange, rangeDisplayLabel, resolveStatsWindow, windowDurationMs, windowQueryParams, windowStorageKey, writeSavedWindow } from './windowing';
import { useDeviceStats } from './useDeviceStats';
import './devices.css';
import { useCreateWindows } from '../../components/create/CreateWindows';
import { UsageColors } from './UsageColors';

const DEVICE_TABS: readonly DevicePageTab[] = ['overview', 'settings', 'access'];
/** An org sandbox assigned to me also has its Sandbox tab, after Overview (design §6, ui-principles §15). */
const SANDBOX_TABS: readonly DevicePageTab[] = ['overview', 'sandbox', 'settings', 'access'];

export interface DevicesPageProps { onRevealDevice?(deviceId: string): void }
/**
 * The device center (issue #115). `/desktop/devices` lists the account's devices
 * with their statistics; `/desktop/devices/:id` is the one home of a device, with
 * the tabs Overview (its statistics), Settings (everything about the device) and
 * Access (who it is shared with). Computers, phones and the native hosts share it.
 */
export default function DevicesPage({ onRevealDevice }: DevicesPageProps) {
  const { t } = useI18n();
  const { portal, attention } = useAccountShareAttention();
  const { data: orgList } = useOrgList();
  const index = useDesktopSelector(index => index);
  const store = useDesktopStore();
  const navigate = useNavigate();
  const { openNewThread } = useCreateWindows();
  const route = useParams<{ id: string; deviceId: string }>();
  const [params, setParams] = useSearchParams();
  const location = useLocation();
  const narrow = useMediaQuery('(max-width: 639px)');
  const selected = route.id ?? route.deviceId ?? location.pathname.match(/^\/desktop\/devices\/([^/]+)/)?.[1] ?? params.get('device') ?? '';
  // A device's own page is a visit: its presence is checked for real once, and it stays live.
  useVisitedDevice(store, selected);
  const windowSpec = useMemo(() => resolveStatsWindow(params), [params]);
  const range = windowSpec.range;
  const rangeKey = windowStorageKey(windowSpec);
  const customMs = windowDurationMs(windowSpec) ?? undefined;
  const origin = (['owner', 'guest', 'agent', 'automation', 'unknown'].includes(params.get('origin') ?? '') ? params.get('origin') : '') as TurnOrigin | '';
  const targets = index.devices; // Colour inventory spans the full account, including a filtered-out device.
  const completion = index.threads.filter(thread => !selected || thread.deviceId === selected).map(t => t.lastTurnCompletedAt ?? '').sort().at(-1) ?? '';
  // A device's own page refreshes only that device's statistics after the first read.
  const stats = useDeviceStats(index.accountId, targets, windowSpec, completion, id => store.refreshActivity(id, true), origin, selected || undefined);
  const { metrics, timeZone } = stats;
  const nowMs = useVisibleClock(true, 60_000);
  const now = useMemo(() => new Date(nowMs), [nowMs]);
  const [mode, setMode] = useState<'tokens' | 'cost'>('tokens');
  const pendingProtection = usePendingProtection();
  // A removed device leaves the cards at once, and its own page with it.
  const removed = (id: string) => { store.forgetDevice(id); if (selected === id) navigate('/desktop/devices', { replace: true }); };
  // Closing a device's window reads the cards' isolation again.
  const [isolationRevision, setIsolationRevision] = useState(0);
  const [nameSaved, setNameSaved] = useState(false);
  const [updateAllOpen, setUpdateAllOpen] = useState(false);
  // Rename, share, isolation and removal open here, over this page (issue #114).
  const management = useDeviceActionHost({ onRemoved: removed, onRenamed: () => setNameSaved(true), onClosed: () => { setIsolationRevision(value => value + 1); void store.refresh(); } });
  // Every card says what runs on its device now: the page stays live like the map.
  useFocusedDevices(store, selected ? [] : index.devices.filter(device => device.connected).map(device => device.id));
  const devices = useMemo(() => [...index.devices].sort((a, b) => Number(b.connected) - Number(a.connected) || a.name.localeCompare(b.name)), [index.devices]);
  const batchDevices = useMemo<BatchDeviceInput[]>(() => {
    const owned: BatchDeviceInput[] = devices.map(device => ({
      id: device.id,
      name: device.name,
      connected: device.connected,
      ownership: 'owner',
      runningTurns: deviceCounts(index, device.id).running,
    }));
    const sharedById = new Map<string, BatchDeviceInput>();
    for (const entry of index.sharedDevices ?? []) {
      sharedById.set(entry.id, {
        id: entry.id,
        name: entry.name,
        connected: entry.connected,
        ownership: 'shared',
        ownerName: entry.ownerName,
        runningTurns: 0,
      });
    }
    for (const grant of [...(portal?.sharedDevicesWithMe ?? []), ...(portal?.sharedWithMe ?? [])]) {
      if (grant.revokedAt || sharedById.has(grant.deviceId)) continue;
      sharedById.set(grant.deviceId, {
        id: grant.deviceId,
        name: grant.deviceName || grant.deviceId,
        connected: Boolean(grant.deviceConnected),
        ownership: 'shared',
        ownerName: grant.ownerUsername,
        runningTurns: 0,
      });
    }
    const project: BatchDeviceInput[] = (index.projectDevices ?? [])
      .filter((entry): entry is typeof entry & { deviceId: string } => Boolean(entry.deviceId && !entry.approvalPending))
      .map(entry => ({
        id: entry.deviceId,
        name: entry.deviceName || entry.deviceId,
        connected: Boolean(entry.deviceConnected),
        ownership: 'project',
        ownerName: entry.ownerUsername,
        contextLabel: entry.via.projectName ? (entry.via.orgName ? `${entry.via.projectName} · ${entry.via.orgName}` : entry.via.projectName) : undefined,
        runningTurns: 0,
      }));
    return [...owned, ...sharedById.values(), ...project];
  }, [devices, index, portal?.sharedDevicesWithMe, portal?.sharedWithMe]);
  const ownedBatchDevices = useMemo(() => batchDevices.filter(d => d.ownership === 'owner'), [batchDevices]);
  const batch = useBatchSupervisorUpdate({
    accountId: index.accountId,
    devices: batchDevices,
    enabled: !selected,
    onDeviceDone: () => {
      void store.refresh(false);
      stats.refresh();
    },
  });
  const scoped = useMemo(() => devices.filter(d => !selected || d.id === selected), [devices, selected]);
  const current = devices.find(d => d.id === selected);
  const isolated = useIsolated(current, isolationRevision);
  const requestedTab = params.get('tab');
  const tab: DevicePageTab = requestedTab === 'settings' ? 'settings' : requestedTab === 'access' || requestedTab === 'shared' ? 'access'
    : requestedTab === 'sandbox' && current?.sandbox ? 'sandbox' : 'overview';
  const pageTabs = current?.sandbox ? SANDBOX_TABS : DEVICE_TABS;
  const todayStr = dateKey(now, timeZone);
  const saved = (id: string, key: string, specForKey: StatsWindowSpec = windowSpec): StatsSummary | undefined => {
    const direct = metrics[id]?.summaries[key];
    if (direct) {
      if ((specForKey.range === 'today' || direct.range === 'today') && direct.daily[0]?.date !== todayStr) return undefined;
      return direct;
    }
    const dev = devices.find(d => d.id === id);
    if ((!dev?.connected || metrics[id]?.unavailable) && (specForKey.range === '1h' || specForKey.range === '24h' || specForKey.range === 'custom')) {
      const fbRange = nearestCalendarRange(specForKey);
      const fb = metrics[id]?.summaries[fbRange];
      if (fb && (fbRange !== 'today' || fb.daily[0]?.date === todayStr)) {
        return { ...fb, fallbackFromRange: specForKey.range };
      }
    }
    return undefined;
  };
  const summary = (id: string, key: string, specForKey: StatsWindowSpec = windowSpec) => saved(id, key, specForKey) ?? partialSummary(index, id, specForKey.range, timeZone, now, windowDurationMs(specForKey) ?? undefined);
  const usageSources = scoped.map(device => ({
    deviceId: device.id,
    name: device.name,
    summary: origin
      ? (() => {
          const value = metrics[device.id]?.originSummaries?.[origin]?.[rangeKey];
          if (!value) return undefined;
          return (range === 'today' || value.range === 'today') && value.daily[0]?.date !== todayStr ? undefined : value;
        })()
      : saved(device.id, rangeKey),
    activity: index.activity[device.id],
    version: batch.checks[device.id]?.status?.runningVersion ?? metrics[device.id]?.version,
    latestVersion: batch.checks[device.id]?.status?.latestVersion ?? metrics[device.id]?.latestVersion,
    connected: device.connected,
  }));
  const connectedScoped = scoped.filter(d => d.connected);
  const pendingScoped = connectedScoped.filter(d => stats.pendingIds.has(d.id));
  const refreshingIds = new Set(usageSources.filter(s => stats.pendingIds.has(s.deviceId) && Boolean(s.summary)).map(s => s.deviceId));
  const usageLoading: UsageLoadingInfo = {
    total: connectedScoped.length,
    done: connectedScoped.length - pendingScoped.length,
    pendingIds: stats.pendingIds,
    pendingNames: pendingScoped.map(d => d.name),
    refreshingIds,
  };
  const anyUsableStats = usageSources.some(s => Boolean(s.summary) || Boolean(!s.summary && s.activity && range === 'all' && !origin));
  const isReadingStats = usageLoading.total > 0 && usageLoading.done < usageLoading.total;
  const showChartsSkeleton = isReadingStats && !anyUsableStats;
  const activeTrendSources = isReadingStats
    ? usageSources.filter(s => Boolean(s.summary) || !stats.pendingIds.has(s.deviceId))
    : usageSources;
  const hasNewTrends = activeTrendSources.some(s => Boolean(s.summary && (!origin || s.summary.origin === origin) && Array.isArray(s.summary.series)));
  const trendCached = activeTrendSources.filter(s => Boolean(s.summary));
  const allTrendRefreshing = isReadingStats && trendCached.length > 0 && trendCached.every(s => refreshingIds.has(s.deviceId));
  const chartScoped = isReadingStats ? scoped.filter(d => !stats.pendingIds.has(d.id) || Boolean(saved(d.id, rangeKey))) : scoped;
  const sources: ChartSource[] = chartScoped.map(d => ({ deviceId: d.id, name: d.name, summary: summary(d.id, rangeKey) }));
  const total = aggregate(sources);
  const hourly = range === 'today' || ((range === '24h' || range === '1h') && sources.some(s => s.summary.range === 'today'));
  const hasHourly = sources.some(source => supportsHourly(source.summary));
  const hourlyExcluded = chartScoped.filter(device => {
    const value = saved(device.id, rangeKey);
    // A known empty range is not excluded. Missing/offline data is not evidence
    // of an old runtime; only a successful legacy response or capability probe is.
    return !supportsHourly(value) && (value ? value.totals.turns > 0 : Boolean(metrics[device.id]?.partial && (summary(device.id, rangeKey).totals.turns > 0 || runtimeHours(index.activity[device.id], timeZone, now).some(value => (value ?? 0) > 0))));
  }).map(device => device.name);
  const hourlySources = sources.flatMap(source => hasHourly
    ? supportsHourly(source.summary) ? [{ deviceId: source.deviceId, name: source.name, values: Array.from({ length: 24 }, (_, hour) => source.summary.hourly!.find(row => row.hour === hour)!.turns) }] : []
    : [{ deviceId: source.deviceId, name: source.name, values: runtimeHours(index.activity[source.deviceId], timeZone, now) }]);
  const usage = hourly ? aggregateHourly(sources).map(row => ({ ...row, date: `${String(row.hour).padStart(2, '0')}:00–${String(row.hour + 1).padStart(2, '0')}:00`, tokens: row.tokens, costUsd: row.costUsd })) : total.daily;
  const partial = scoped.some(d => metrics[d.id]?.partial || (!stats.pendingIds.has(d.id) && !saved(d.id, rangeKey)));
  const cached = scoped.filter(d => !d.connected || metrics[d.id]?.unavailable || (metrics[d.id]?.partial && saved(d.id, rangeKey)));
  const tokenUnknown = chartScoped.some(d => !saved(d.id, rangeKey));
  // An older link may still name a window with ?action=; it opens here, over the
  // device page, and the parameter goes. Settings (and "update") are a tab now.
  const linkedAction = params.get('action');
  const { manage } = management;
  useEffect(() => {
    if (!current || !linkedAction) return;
    if (linkedAction === 'settings' || linkedAction === 'update') {
      setParams(value => { const next = new URLSearchParams(value); next.delete('action'); next.set('tab', 'settings'); if (linkedAction === 'update') next.set('section', 'device'); return next; }, { replace: true });
      return;
    }
    if (!['rename', 'share', 'isolate', 'remove'].includes(linkedAction)) return;
    manage(current, linkedAction as DeviceManageAction);
    setParams(value => { const next = new URLSearchParams(value); next.delete('action'); return next; }, { replace: true });
  }, [current, linkedAction, manage, setParams]);
  // An explicit refresh also checks the shown devices for real (the relay limits it to one check per device every 10 s).
  const refresh = () => { (selected ? scoped : devices).forEach(device => { void store.probeDevice(device.id); }); void store.refresh(); stats.refresh(); if (!selected) void batch.recheckAll(); };
  const reveal = (id: string) => onRevealDevice ? onRevealDevice(id) : navigate(`/?revealDevice=${encodeURIComponent(id)}`);
  const chooseWindow = (nextSpec: StatsWindowSpec, replace = false) => {
    writeSavedWindow(nextSpec);
    setParams(value => {
      const next = new URLSearchParams(value);
      next.set('range', nextSpec.range);
      if (nextSpec.range === 'custom' && nextSpec.custom) next.set('window', formatCustomParam(nextSpec.custom));
      else next.delete('window');
      return next;
    }, replace ? { replace: true } : undefined);
  };
  const chooseOrigin = (value: string) => setParams(previous => { const next = new URLSearchParams(previous); if (value) next.set('origin', value); else next.delete('origin'); return next; });
  const statsQuery = windowQueryParams(windowSpec, origin);
  const rangeControls = <WindowRangeControl value={windowSpec} onChange={nextSpec => chooseWindow(nextSpec)} />;
  // Which devices the statistics count: every device, or one (its own page's Overview).
  const scopeControl = <Select className="pd-select" aria-label={t('desktopDevices.statsScope')} value={selected} options={[{ value: '', label: t('desktopDevices.allDevices') }, ...devices.map(device => ({ value: device.id, label: device.name }))]} onValueChange={value => navigate(value ? `/desktop/devices/${encodeURIComponent(value)}${statsQuery}` : `/desktop/devices${statsQuery}`)} />;
  const statusInfo = partial || cached.length ? <Info label={t('desktopDevices.partialRecent')} message={`${partial ? t('desktopDevices.partialNote') : ''} ${cached.map(d => t('desktopDevices.deviceCachedAge', { device: d.name, age: age(saved(d.id, rangeKey)?.generatedAt ?? d.lastSeenAt, +now) })).join(t('desktopDevices.listSeparator'))}`} /> : null;
  const refreshButton = <button className="pd-icon-button" disabled={index.refreshing} onClick={refresh} aria-label={t('desktopDevices.refresh')} title={t('desktopDevices.refresh')}><RefreshCw size={14} data-icon="refresh" className={index.refreshing ? 'pd-spin' : ''} /></button>;
  const windowLabelFull = rangeDisplayLabel(windowSpec, t, true);
  const card = (d: DesktopDevice, bare = false) => {
    const metric = metrics[d.id];
    const activeCardSummary = saved(d.id, rangeKey);
    const cacheLabel = !d.connected || metric?.unavailable || (metric?.partial && activeCardSummary) ? t('desktopDevices.cachedAge', { age: age(activeCardSummary?.generatedAt ?? metric?.checkedAt ?? d.lastSeenAt, +now) }) : '';
    const deviceBatchProgress = bare ? undefined : batch.progressByDevice[d.id];
    return <DeviceCard key={d.id} bare={bare} device={d} metric={metric} today={summary(d.id, rangeKey)} rangeLabel={windowLabelFull} history={(metric?.summaries['30d'] ?? partialSummary(index, d.id, '30d', timeZone, now)).daily.slice(-14)} counts={deviceCounts(index, d.id)} cacheLabel={cacheLabel} partial={!activeCardSummary} loading={Boolean(d.connected && !activeCardSummary && !metric?.partial && !metric?.unavailable)} skeleton={stats.skeleton} onUpdate={() => navigate(deviceSettingsHref(d.id, 'device'))} menuItems={deviceActions(d, { navigate, newThread: () => openNewThread({ deviceId: d.id }), manage: action => management.manage(d, action), renameSupported: management.renameSupported, reveal: () => reveal(d.id), addToProject: management.addToProject && (() => management.addToProject!(d)) })} isolationRevision={isolationRevision} protectionPending={pendingProtection.has(d.id)} checkedStatus={batch.checks[d.id]?.status} batchProgress={deviceBatchProgress} onRetryBatch={deviceBatchProgress?.phase === 'failed' && !batch.run?.active ? () => batch.retryDevices([d.id]) : undefined} />;
  };
  // The statistics' own controls: in their own row, except on a computer's overview,
  // where they sit in the page header as before (no row pushes the statistics down).
  const statsControlsInHeader = !selected && !narrow;
  const statistics = scoped.length > 0 ? <>
    {statsControlsInHeader ? null : <div className="pd-stats-toolbar">{scopeControl}{rangeControls}</div>}
    <UsagePanel sources={usageSources} index={index} range={range} windowSpec={windowSpec} timeZone={timeZone} metric={mode} onMetric={setMode} origin={origin} loading={usageLoading} onShowAll={() => chooseWindow({ range: 'all' }, true)} onAllOrigins={() => chooseOrigin('')} onNewThread={connectedScoped.length ? () => openNewThread(selected ? { deviceId: selected } : {}) : undefined} onOpenUpdateAll={!selected ? () => { setUpdateAllOpen(true); void batch.recheckAll(); } : undefined} filters={<div className="pd-origin-filter"><Select className="pd-select" aria-label={t('desktopDevices.origin')} value={origin} options={[{ value: '', label: t('desktopDevices.allOrigins') }, ...(['owner', 'guest', 'agent', 'automation', 'unknown'] as const).map(value => ({ value, label: t(`desktopDevices.${value}Origin`) }))]} onValueChange={chooseOrigin} />{!usageSources.every(source => source.summary?.byOrigin) && !isReadingStats ? <Info message={t('desktopDevices.originUnavailable')} /> : null}</div>}>
    <section className="pd-statistics" aria-label={t('desktopDevices.statistics')}><header className="pd-usage-header"><h2>{hasNewTrends ? t('desktopDevices.usageTrends') : t('desktopDevices.statistics')}</h2><Info message={`${t('desktopDevices.dateBasis', { timeZone })} ${t('desktopDevices.footnote')}`} /><div className="pd-stat-summary"><span title={t('desktopDevices.successDefinition')} aria-label={t('desktopDevices.successRate')}><CheckCircle2 size={12} aria-hidden />{total.successRate == null ? '—' : `${(total.successRate * 100).toFixed(1)}%`}</span><span title={t('desktopDevices.durationDefinition')} aria-label={t('desktopDevices.averageDuration')}><Timer size={12} aria-hidden />{duration(total.avgDurationMs)}</span></div></header>
    {showChartsSkeleton ? <UsageChartsSkeleton /> : hasNewTrends ? <UsageTrends sources={activeTrendSources} index={index} range={range} windowSpec={windowSpec} metric={mode} origin={origin} timeZone={timeZone} refreshing={allTrendRefreshing} /> : <div className="pd-charts-grid"><section className="pd-chart-panel"><header><h3>{hourly ? hasHourly ? t('desktopDevices.hourlyTurns') : t('desktopDevices.hourlyRuntime') : t('desktopDevices.dailyTurns')}</h3></header>{hourly ? <HourlyActivityChart excluded={hasHourly ? hourlyExcluded : []} sources={hourlySources} runtime={!hasHourly} /> : <TurnsChart sources={sources} dates={range === 'all' ? total.daily.map(day => day.date) : calendarDays(range, timeZone, now, customMs)} />}</section><section className="pd-chart-panel"><header><h3>{t(hourly ? mode === 'tokens' ? 'desktopDevices.hourlyTokens' : 'desktopDevices.hourlyCost' : mode === 'tokens' ? 'desktopDevices.dailyTokens' : 'desktopDevices.dailyCost')}</h3></header>{!hourly && tokenUnknown && !total.tokens ? <div className="pd-chart-empty">{t('desktopDevices.usageNoTokens')}</div> : <UsageChart excluded={hourly ? hourlyExcluded : []} daily={usage} mode={mode} hourly={hourly} />}</section></div>}
    </section>
    </UsagePanel>
  </> : null;
  const colours = (children: ReactNode) => <UsageColors deviceIds={index.devices.map(device => device.id)} metrics={metrics}>{children}</UsageColors>;

  // A device shared with me that gives me my own sign-ins: my setup there.
  if (selected && /^\/desktop\/devices\/[^/]+\/setup\/?$/.test(location.pathname)) {
    const shared = [...(portal?.sharedDevicesWithMe ?? []), ...(portal?.sharedThreadsWithMe ?? [])].find(row => row.deviceId === selected && !row.revokedAt);
    const known = index.sharedDevices?.find(entry => entry.id === selected);
    return <MySetupPage key={selected} deviceId={selected} deviceName={shared?.deviceName || known?.name || selected.slice(0, 8)}
      connected={shared?.deviceConnected ?? known?.connected} />;
  }
  if (selected) {
    if (!current) return <div className="pd-page" data-page="device" data-testid="desktop-devices">
      <nav className="pd-breadcrumb"><Link to="/desktop/devices"><ArrowLeft size={14} aria-hidden />{t('desktopDevices.allDevices')}</Link></nav>
      {index.hydrated && !index.refreshing ? <div className="pd-empty">{/* The breadcrumb above is the way back; a second link to the same list said it twice. */}<Monitor size={28} aria-hidden /><h2>{t('desktopDevices.deviceMissing')}</h2><p>{deviceSetupText('missingHint')}</p></div> : <div className="product-skeleton h-24 w-full" role="status" aria-busy="true" />}
    </div>;
    const portalDevice = portal?.devices.find(device => device.id === current.id);
    const chooseTab = (next: DevicePageTab) => navigate(next === 'overview' && params.get('range') ? devicePageHref(current.id) + statsQuery : devicePageHref(current.id, next));
    return colours(<div className="pd-page pd-device-page" data-page="device" data-testid="desktop-devices">
      <nav className="pd-breadcrumb"><Link to="/desktop/devices"><ArrowLeft size={14} aria-hidden />{t('desktopDevices.allDevices')}</Link></nav>
      <header className="pd-device-page-header">
        <h1 title={current.name}>{current.name}</h1>
        {nameSaved ? <span className="pd-saved" role="status">{t('desktopDevices.nameSaved')}</span> : null}
        <div className="pd-header-actions">
          {/* Opening is never refused: an offline device shows its workspaces page, which says it is offline. */}
          {tab === 'overview' ? <>{statusInfo}{refreshButton}</> : null}
          <Link className="relay-button-primary pd-open-device" to={workspacesHref(current.id)}><ArrowRight size={14} aria-hidden />{t('devices.manageOpen')}</Link>
          {/* The device's one menu on its own page (§3); its page is "Device details" already. */}
          <ManagedObjectMenu name={current.name} items={deviceActions(current, { navigate, newThread: () => openNewThread({ deviceId: current.id }), manage: action => management.manage(current, action), renameSupported: management.renameSupported, reveal: () => reveal(current.id), details: false, addToProject: management.addToProject && (() => management.addToProject!(current)) })} className="pd-icon-button pd-device-menu" />
        </div>
      </header>
      {portalDevice ? <DeviceStatusLine device={portalDevice} portal={portal} isolated={isolated} /> : <div className="device-status-line"><DeviceStateMark state={current.connected ? 'online' : 'offline'} /></div>}
      {current.sandbox ? <SandboxDeviceLabel device={current} onSandboxTab={tab === 'sandbox'} /> : null}
      <div className="devices-page-tabs pd-device-tabs" role="tablist" aria-label={t('desktopDevices.devicePage')}>{pageTabs.map(id => <button key={id} type="button" role="tab" id={`device-page-tab-${id}`} aria-selected={tab === id} aria-controls="device-page-panel" tabIndex={tab === id ? 0 : -1} onClick={() => chooseTab(id)} onKeyDown={event => {
        if (!['ArrowLeft', 'ArrowRight', 'Home', 'End'].includes(event.key)) return;
        event.preventDefault();
        const at = pageTabs.indexOf(tab);
        const next = event.key === 'Home' ? pageTabs[0]! : event.key === 'End' ? pageTabs.at(-1)! : pageTabs[(at + (event.key === 'ArrowRight' ? 1 : pageTabs.length - 1)) % pageTabs.length]!;
        chooseTab(next); document.getElementById(`device-page-tab-${next}`)?.focus();
      }}>{t(id === 'overview' ? 'desktopDevices.tabOverview' : id === 'sandbox' ? 'sandboxes.deviceTab' : id === 'settings' ? 'desktopDevices.tabSettings' : 'desktopDevices.access')}</button>)}</div>
      <div role="tabpanel" id="device-page-panel" aria-labelledby={`device-page-tab-${tab}`} className="pd-device-panel">
        {tab === 'overview' ? <>
          <section className="pd-device-grid is-detail" aria-label={t('desktopDevices.overview')}>{card(current, true)}</section>
          {statistics}
        </> : tab === 'sandbox' && current.sandbox ? <SandboxPanel key={current.sandbox.sandboxId} sandboxId={current.sandbox.sandboxId} context="device" />
        : tab === 'settings' ? <DeviceSettingsTab deviceId={current.id} online={current.connected} onRenamed={() => { setNameSaved(true); void store.refresh(); }} />
        : <>
          {/* Projects the device is attached to come first, then its shares (issue #193). */}
          <DeviceProjectsPanel key={`projects:${current.id}`} device={current} sandbox={!!current.sandbox} />
          {/* The relay refuses shares and grants of an org sandbox (`409 sandbox_device`): projects are how others reach it. */}
          {current.sandbox ? <p className="settings-note" data-testid="sandbox-no-shares">{translate('sandboxes.noShares')}</p>
            : <>
              <DeviceManagement key={current.id} pane="access" deviceId={current.id} />
              {/* People who sign in with their own accounts here (docs/device-profiles.md). */}
              <PersonalSetupsPanel key={`profiles:${current.id}`} deviceId={current.id} connected={current.connected} />
            </>}
        </>}
      </div>
      {management.windows}
    </div>);
  }

  const emptyList = !devices.length && index.hydrated && !index.refreshing;
  const tabs = <DevicesPageTabs devices={devices.length} shared={sharedItems(portal, 'in').length + sharedItems(portal, 'out').length} pending={attention.size} orgs={orgList?.orgs.length} orgsWaiting={orgAttention(orgList)} />;
  if (params.get('tab') === 'shared') return <div className="pd-page" data-testid="desktop-devices">{tabs}<DeviceManagement sharingOnly /></div>;
  return colours(<div className="pd-page" data-page="devices" data-testid="desktop-devices">
    {tabs}
    <div role="tabpanel" id="devices-page-panel-devices" aria-labelledby="devices-page-tab-devices">
    <header className="pd-page-header"><h1>{t('desktopDevices.devices')}</h1><span className="pd-device-count" title={t('desktopDevices.deviceCount', { online: devices.filter(d => d.connected).length, total: devices.length })}>{devices.filter(d => d.connected).length}/{devices.length}</span>{statsControlsInHeader && scoped.length ? <>{scopeControl}{rangeControls}</> : null}<div className="pd-header-actions"><SiteInboxTrigger mode="permanent" /><UnprotectedDevicesButton devices={portal?.devices ?? []} /><UpdateAllDevicesButton ownedDevices={ownedBatchDevices} classification={batch.classification} checking={batch.checking} checkedAt={batch.checkedAt} run={batch.run} onOpenDialog={() => { setUpdateAllOpen(true); void batch.recheckAll(); }} onFocusSummary={() => { document.getElementById('pd-batch-update-summary')?.scrollIntoView({ behavior: 'smooth', block: 'nearest' }); }} onCheckAgain={() => { void batch.recheckAll(); }} />{emptyList ? null : <button aria-controls="add-device-form" className="relay-button-primary pd-add-device" onClick={management.add}>{t('devices.addDevice')}</button>}{nameSaved ? <span role="status">{t('desktopDevices.nameSaved')}</span> : null}{statusInfo}{refreshButton}</div></header>
    <BatchUpdateSummary run={batch.run} onRetryFailed={() => batch.retryDevices()} onDismiss={batch.dismissSummary} />
    <section className="pd-device-grid" aria-label={t('desktopDevices.overview')}>{devices.map(d => card(d))}{emptyList ? <div className="pd-empty"><Monitor size={28} aria-hidden /><h2>{t('desktopDevices.noDevices')}</h2><p>{t('desktopDevices.noDevicesHint')}</p>{/* An empty list offers its first step, as the workspace list does; it is then the page's only "Add device" (the header drops its copy), and the tour points at it. */}<button aria-controls="add-device-form" className="relay-button-primary pd-add-device" onClick={management.add}>{t('devices.addDevice')}</button></div> : null}</section>
    {/* Regular devices reached directly through organizations. */}
    <OrgDevicesList entries={index.orgDevices} />
    {/* Devices of others the account reaches through projects, each via its project (issue #193). */}
    <ProjectDevicesList entries={index.projectDevices} />
    {/* A phone shows its devices first; the account's statistics fold away below them (issue #115). */}
    {statistics ? narrow ? <details className="pd-stats-fold"><summary className="settings-summary">{t('desktopDevices.statistics')}</summary>{statistics}</details> : statistics : null}
    </div>
    <UpdateAllDevicesDialog open={updateAllOpen} checking={batch.checking} classification={batch.classification} onRecheck={() => { void batch.recheckAll(); }} onConfirm={selectedIds => batch.startBatch(selectedIds)} onClose={() => setUpdateAllOpen(false)} />
    <DeviceManagement sharingOnly dialogsOnly />
    {management.windows}
  </div>);
}

/** Whether the device isolates itself, read from it while it is online. */
function useIsolated(device: DesktopDevice | undefined, revision: number) {
  const [isolated, setIsolated] = useState<{ id: string; value: boolean } | null>(null);
  const id = device?.id, connected = device?.connected;
  useEffect(() => {
    if (!id || !connected) return;
    let alive = true;
    fetchAgentIsolation(id).then(value => { if (alive) setIsolated({ id, value: Boolean(value.device) }); }).catch(() => {});
    return () => { alive = false; };
  }, [id, connected, revision]);
  return Boolean(id && isolated?.id === id && isolated.value);
}

/**
 * Everything about one device, in the settings window's own layout: its name,
 * connection and isolation, then its Supervisor, Harnesses, upstreams, resources,
 * persistent sandboxes and workspace defaults, all acting on this device. The
 * section is in the address (`?section=`), so a link opens it.
 */
function DeviceSettingsTab({ deviceId, online, onRenamed }: { deviceId: string; online: boolean; onRenamed: () => void }) {
  useI18n();
  const [params, setParams] = useSearchParams();
  useEffect(() => {
    if (!online) return;
    return prefetchDeviceSettings(deviceId, { online: true });
  }, [deviceId, online]);
  const sections = deviceSettingsSections(deviceId, <DeviceManagement key={deviceId} pane="settings" deviceId={deviceId} onRenamed={onRenamed} />);
  const requested = params.get('section');
  const section = sections.some(entry => entry.id === requested) ? requested! : 'general';
  return <div className="pd-device-settings">
    <SettingsPanels sections={sections} selected={section} onSelect={id => setParams(value => { const next = new URLSearchParams(value); next.set('tab', 'settings'); if (id === 'general') next.delete('section'); else next.set('section', id); return next; }, { replace: true })} />
  </div>;
}
