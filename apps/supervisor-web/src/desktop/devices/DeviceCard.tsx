import { useUsageColors } from './UsageColors';
import { useEffect, useState } from 'react';
import { Link } from 'react-router-dom';
import { ArrowRight, ArrowUpRight, ArrowUpCircle, Folder, List } from 'lucide-react';
import { useI18n } from '@pockymoe/thread-ui/i18n';
import { StatusMark } from '@pockymoe/thread-ui';
import { CARD_POLL_MS, DeviceMonitor } from '../../components/DeviceMonitor';
import { FinishProtectionButton } from '../../components/DeviceSetupProgress';
import { fetchAgentIsolation } from '../../lib/api';
import { DeviceStateMark } from '../../components/DeviceStateMark';
import { IsolationMark } from '../../components/managed/IsolationMark';
import { ManagedObjectMenu, useManagedObjectMenu, type ManagedAction } from '../../components/managed/ManagedObjectMenu';
import type { DesktopDevice } from '../data/types';
import type { SupervisorManagementStatus } from '../../lib/supervisorManagement';
import { SandboxDeviceLabel } from '../../components/sandboxes/SandboxDeviceLabel';
import { Info } from './UsagePanel';
import { Sparkline } from './Charts';
import { DeviceCardUpdateStatus } from './UpdateAllDevices';
import type { BatchDeviceProgress } from './batchUpdate';
import { age, compact, newerVersion, type DeviceMetrics, type StatsSummary } from './model';

export interface DeviceCardProps {
  device: DesktopDevice;
  metric: DeviceMetrics | undefined;
  today: StatsSummary;
  history: StatsSummary['daily'];
  counts: { running: number; attention: number; workspaces: number; threads: number };
  cacheLabel: string;
  partial: boolean;
  loading: boolean;
  skeleton: boolean;
  onUpdate(): void;
  menuItems: ManagedAction[];
  /** Changes when the device's settings may have changed, to read its isolation again. */
  isolationRevision?: number;
  /** This browser started the device's protection and it is not finished: the
      device is online but refuses work until the reader finishes it. */
  protectionPending?: boolean;
  /** On the device's own page: its readings only. The page's header already names
      the device, marks its state and holds its one menu (issue #116). */
  bare?: boolean;
  /** Label describing the active statistics window for the turn count tooltip. */
  rangeLabel?: string;
  /** Latest management check status for this device, keeping card badges aligned with batch updates. */
  checkedStatus?: SupervisorManagementStatus | undefined;
  /** Inline progress when this device is part of an active or recent batch update. */
  batchProgress?: BatchDeviceProgress | undefined;
  /** Retry callback when this device's batch update failed. */
  onRetryBatch?: (() => void) | undefined;
}
export function DeviceCard({ device, metric, today, history, counts, cacheLabel, partial, loading, skeleton, onUpdate, menuItems, isolationRevision = 0, protectionPending = false, bare = false, rangeLabel, checkedStatus, batchProgress, onRetryBatch }: DeviceCardProps) {
  const { t } = useI18n();
  // Isolation is the device's own setting, read from it while it is online; a
  // device shared with you (owner only) or an older one shows no mark.
  const [isolated, setIsolated] = useState(false);
  useEffect(() => {
    if (!device.connected || bare) return;
    let alive = true;
    fetchAgentIsolation(device.id).then(value => { if (alive) setIsolated(Boolean(value.device)); }).catch(() => {});
    return () => { alive = false; };
  }, [device.id, device.connected, isolationRevision, bare]);
  const { deviceColor } = useUsageColors();
  // The same menu from the ⋯ key, a right click and a long press on the card (§3).
  const menu = useManagedObjectMenu();
  const unstable = (device as DesktopDevice & { unstable?: boolean }).unstable;
  const runningVersion = checkedStatus?.runningVersion ?? metric?.version;
  const latestVersion = checkedStatus?.latestVersion ?? metric?.latestVersion;
  const canShowUpdateBadge = checkedStatus ? checkedStatus.canUpdate : true;
  const update = canShowUpdateBadge && newerVersion(runningVersion, latestVersion) && (!batchProgress || batchProgress.phase === 'done');
  const updateBadge = update ? <button className="pd-update-badge" disabled={!device.connected} onClick={onUpdate} aria-label={t('desktopDevices.updateAvailable', { version: latestVersion })} title={t('desktopDevices.updateAvailable', { version: latestVersion })}>{runningVersion}<ArrowUpRight size={10} aria-hidden /></button> : null;
  const showBatchInline = Boolean(!bare && batchProgress);
  // A device this browser never read, offline or still answering, has no counts to
  // show: a 0 would claim it has no threads. Its mark says "unknown" and its figures
  // a dash (§6). Counts of an earlier visit stay while it is read again. The
  // workspaces are a list of their own, which may come later than the threads.
  const countsKnown = Boolean(device.cachedAt) || counts.threads > 0;
  const workspacesKnown = Boolean(device.workspacesListed) || counts.workspaces > 0;
  const figure = (value: number, known = countsKnown) => known ? value : '—';
  // Offline, the place of the latency says since when, in words (not only the hollow mark).
  const lastSeen = device.lastSeenAt && Number.isFinite(Date.parse(device.lastSeenAt)) ? device.lastSeenAt : null;
  return <article className={`pd-device-card ${device.connected ? '' : 'is-offline'} ${bare ? 'is-bare' : ''} ${showBatchInline ? 'has-batch-update' : ''}`} aria-label={device.name} {...(bare ? {} : menu.rowProps)}>
    {bare ? (protectionPending && device.connected) || update ? <header className="pd-card-heading">
      {protectionPending && device.connected ? <FinishProtectionButton compact deviceId={device.id} /> : null}
      {updateBadge}
    </header> : null : <header className="pd-card-heading">
      <DeviceStateMark showLabel={false} state={!device.connected ? 'offline' : unstable ? 'unstable' : 'online'} label={!device.connected ? t('desktopDevices.offline') : unstable ? t('desktopDevices.unstable') : t('desktopDevices.online')} />
      <Link to={`/desktop/devices/${encodeURIComponent(device.id)}`} className="pd-device-title" title={`${device.name} · Pockymoe ${runningVersion ?? '—'}`}><strong>{device.name}</strong></Link>
      {isolated ? <IsolationMark kind="device" /> : null}
      {protectionPending && device.connected ? <FinishProtectionButton compact deviceId={device.id} /> : null}
      <span className="pd-presence">{device.connected ? metric?.latencyMs != null ? <small>{metric.latencyMs}ms</small> : null : <small className="pd-last-seen" title={lastSeen ? new Date(lastSeen).toLocaleString() : undefined}>{lastSeen ? `${t('desktopDevices.offline')} · ${age(lastSeen)}` : t('desktopDevices.offline')}</small>}</span>
      {updateBadge}
      <Link className="pd-icon-button pd-workspaces-arrow" to={`/devices/${encodeURIComponent(device.id)}/workspaces`} aria-label={t('desktopDevices.openDeviceWorkspaces', { device: device.name })} title={t('desktopDevices.openDeviceWorkspaces', { device: device.name })}><ArrowRight size={14} aria-hidden /></Link>
      <ManagedObjectMenu ref={menu.ref} name={device.name} items={menuItems} className="pd-icon-button" />
    </header>}
    {/* An org sandbox: "Sandbox · Acme", and "Finish setup" while it waits for me (design §6). */}
    {!bare && device.sandbox ? <div className="pd-card-sandbox"><SandboxDeviceLabel compact device={device} /></div> : null}
    <div className="pd-card-readings"><div className="pd-counts">
      {/* Every figure says what it counts. A zero here would be one more number to
          read; nothing waiting for the reader shows nothing. */}
      <span><StatusMark status={!countsKnown ? 'unknown' : counts.running ? 'running' : 'idle'} label={!countsKnown ? undefined : counts.running ? t('desktopDevices.running') : t('desktopDevices.noneRunning')} />{t('desktopDevices.running')}<b>{figure(counts.running)}</b></span>
      {countsKnown && counts.attention ? <span><StatusMark status="waiting" label={t('desktopDevices.needsYou')} />{t('desktopDevices.needsYou')}<b>{counts.attention}</b></span> : null}
      <span><Folder size={11} aria-hidden />{t('desktopDevices.workspaces', { count: counts.workspaces })}<b>{figure(counts.workspaces, workspacesKnown)}</b></span>
      <span><List size={11} aria-hidden />{t('desktopDevices.threads', { count: counts.threads })}<b>{figure(counts.threads)}</b></span>
    </div><div className="pd-monitor">{/* The overview's cards read slowly and only while in view; a device's own page reads at the usual cadence. */}{device.connected ? <DeviceMonitor key={device.id} deviceId={device.id} {...(bare ? {} : { idlePollMs: CARD_POLL_MS })} /> : null}</div></div>
    <div className="pd-card-bottom"><span className="pd-sparkline-range">{t('desktopDevices.sparkline14d')}</span><Sparkline days={history} color={deviceColor(device.id)} label={t('desktopDevices.deviceActivity14d', { device: device.name })} />{loading ? <span className={`pd-today ${skeleton ? 'pd-skeleton' : ''}`} aria-label={t('desktopDevices.loadingToday')} /> : <span className="pd-today">{rangeLabel ?? t('desktopDevices.today')}<b>{compact(today.totals.turns)}</b>{t('desktopDevices.turnUnit', { count: today.totals.turns })}</span>}{metric?.partial ? <button className="pd-icon-button pd-update-required" aria-label={t('desktopDevices.updateRequired')} title={t('desktopDevices.updateRequired')} disabled={!device.connected} onClick={onUpdate}><ArrowUpCircle size={13} aria-hidden /></button> : null}{cacheLabel || partial ? <Info label={cacheLabel || t('desktopDevices.partialRecent')} message={cacheLabel || t('desktopDevices.partialNote')} /> : null}</div>
    {showBatchInline && batchProgress ? <DeviceCardUpdateStatus progress={batchProgress} onRetry={onRetryBatch} /> : null}
  </article>;
}
