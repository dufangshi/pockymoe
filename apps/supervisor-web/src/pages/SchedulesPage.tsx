import { useEffect, useMemo, useRef, useState } from 'react';
import { Link, useNavigate } from 'react-router-dom';
import { CalendarPlus, ExternalLink, Pause, Pin, PinOff, Play, RefreshCw, X, Zap } from 'lucide-react';
import { ErrorMark, confirmAsync } from '@pockymoe/thread-ui';
import { translate, useI18n } from '@pockymoe/thread-ui/i18n';
import { ProductHeader } from '../components/ProductHeader';
import { DeviceStateMark } from '../components/DeviceStateMark';
import { ManagedObjectMenu, useManagedObjectMenu, type ManagedAction } from '../components/managed/ManagedObjectMenu';
import { ScheduleStateMark, type ScheduleState } from '../components/schedules/ScheduleStateMark';
import { ScheduleCreateDialog } from '../components/schedules/ScheduleCreateDialog';
import { useDesktopWorkspaceLayout, WorkspacesFrame } from '../desktop/WorkspacesFrame';
import { useDesktopSelector } from '../desktop/data';
import { devicesHref } from '../lib/devicesRoute';
import { relayModeActive } from '../lib/api';
import { threadHref } from '../lib/relayRoutes';
import { controlAutomation, errorText, runAutomationNow, useSchedulePins, useScheduleLoads } from '../lib/schedules/data';
import {
  buildScheduleView,
  describeTrigger,
  failedRun,
  formatInZone,
  isMissingPin,
  lastRunWords,
  pauseReason,
  timeTrigger,
  triggerZone,
  type DeviceGroup,
  type MissingPin,
  type ScheduleDevice,
  type ScheduleRow,
} from '../lib/schedules/model';
import '../components/schedules/schedules.css';

type Pins = ReturnType<typeof useSchedulePins>;

function rowState(row: ScheduleRow): { state: ScheduleState; label: string } {
  const a = row.automation;
  if (row.stale || !a.thread) return { state: 'unavailable', label: translate('schedules.unavailable') };
  if (a.state === 'enabled') return { state: 'enabled', label: translate('automation.enabled') };
  const reason = pauseReason(a.error);
  return reason ? { state: 'pausedWithReason', label: translate('schedules.pausedBecause', { value1: reason }) } : { state: 'paused', label: translate('automation.paused') };
}

function threadWords(row: ScheduleRow) {
  const thread = row.automation.thread;
  if (!thread) return translate('schedules.threadDeleted');
  const title = thread.title?.trim() || translate('schedules.untitledThread');
  return thread.closed ? translate('schedules.threadClosed', { value1: title }) : title;
}

function ScheduleRowView({ row, showDevice, pins, onChanged }: { row: ScheduleRow; showDevice: boolean; pins: Pins; onChanged: (deviceKey: string) => void }) {
  const { locale } = useI18n();
  const a = row.automation;
  const { ref, rowProps } = useManagedObjectMenu();
  const navigate = useNavigate();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [note, setNote] = useState<string | null>(null);
  const noteTimer = useRef<number | undefined>(undefined);
  useEffect(() => () => window.clearTimeout(noteTimer.current), []);
  const zone = triggerZone(a.definition.trigger);
  const at = (iso: string) => formatInZone(iso, zone);
  const pin = { deviceId: row.device.key, automationId: a.id };
  const actionable = !row.stale && row.device.online && Boolean(a.thread);
  const href = a.thread ? threadHref(a.thread.id, row.device.id) : null;
  const state = rowState(row);
  const upcoming = a.state === 'enabled' ? a.upcomingRuns : [];
  const offlineReason = actionable ? null : translate('schedules.actionUnavailableOffline');

  async function act(work: () => Promise<string | null>) {
    setBusy(true); setError(null); setNote(null);
    try {
      const message = await work();
      if (message) { setNote(message); window.clearTimeout(noteTimer.current); noteTimer.current = window.setTimeout(() => setNote(null), 3000); }
      onChanged(row.device.key);
    } catch (caught) {
      setError(errorText(caught));
    } finally {
      setBusy(false);
    }
  }
  const runNow = () => act(async () => {
    const result = await runAutomationNow(row.device, a.threadId, a.id, crypto.randomUUID());
    return translate(result.alreadyPending ? 'schedules.alreadyPending' : 'schedules.runRequested');
  });
  const control = (op: 'pause' | 'resume') => act(async () => { await controlAutomation(row.device, a.threadId, a.id, op); return null; });
  const cancel = async () => {
    const confirmed = await confirmAsync({
      title: translate('schedules.cancelTitle', { value1: a.definition.name }),
      description: translate('schedules.cancelBody', { value1: row.device.name }),
      confirmLabel: translate('schedules.cancelConfirm'), cancelLabel: translate('schedules.keep'), tone: 'danger',
    });
    if (!confirmed) return;
    await act(async () => {
      await controlAutomation(row.device, a.threadId, a.id, 'cancel');
      // A cancelled automation is gone for good: so is its pin.
      await pins.remove([pin]);
      return null;
    });
  };
  const disabled = !actionable || busy;
  const items: ManagedAction[] = [
    { id: 'run', label: translate('schedules.runNow'), icon: <Zap size={16} />, onSelect: () => void runNow(), disabled: disabled || !timeTrigger(a.definition.trigger) || a.state !== 'enabled',
      ...(offlineReason ? { disabledReason: offlineReason } : !timeTrigger(a.definition.trigger) ? { disabledReason: translate('schedules.runNowUnsupported') } : a.state !== 'enabled' ? { disabledReason: translate('schedules.runNowPaused') } : {}) },
    a.state === 'enabled'
      ? { id: 'pause', label: translate('automation.pause'), icon: <Pause size={16} />, onSelect: () => void control('pause'), disabled, ...(offlineReason ? { disabledReason: offlineReason } : {}) }
      : { id: 'resume', label: translate('automation.resume'), icon: <Play size={16} />, onSelect: () => void control('resume'), disabled, ...(offlineReason ? { disabledReason: offlineReason } : {}) },
    { id: 'open', label: translate('schedules.openThread'), icon: <ExternalLink size={16} />, onSelect: () => { if (href) navigate(href); }, disabled: !href },
    row.pinned
      ? { id: 'unpin', label: translate('schedules.unpin'), icon: <PinOff size={16} />, onSelect: () => void pins.toggle(pin) }
      : { id: 'pin', label: translate('schedules.pin'), icon: <Pin size={16} />, onSelect: () => void pins.toggle(pin) },
    { id: 'cancel', label: translate('schedules.cancel'), icon: <X size={16} />, onSelect: () => void cancel(), disabled, tone: 'danger', separator: true, ...(offlineReason ? { disabledReason: offlineReason } : {}) },
  ];
  return (
    <li className="schedule-row" data-schedule-id={a.id} data-stale={row.stale || undefined} {...rowProps}>
      <div className="schedule-row-main">
        <div className="schedule-row-title"><span className="schedule-row-name" title={a.definition.name}>{a.definition.name}</span></div>
        <div className="schedule-row-line">
          <ScheduleStateMark state={state.state} label={state.label} />
          <span className="schedule-row-trigger">{describeTrigger(a.definition.trigger, at)}</span>
        </div>
        <div className="schedule-row-line" data-testid="schedule-next">
          {a.state === 'enabled' && a.nextRunAt
            ? <><span>{translate('schedules.next', { value1: at(a.nextRunAt) })}</span>{upcoming.length > 1 ? <span>{translate('schedules.then', { value1: upcoming.slice(1).map(at).join(locale === 'zh-CN' ? '、' : ', ') })}</span> : null}</>
            : <span>{translate('schedules.noNext')}</span>}
        </div>
        <div className="schedule-row-line">
          {showDevice ? <span>{row.device.name}</span> : null}
          {href && !row.stale ? <Link to={href}>{threadWords(row)}</Link> : <span>{threadWords(row)}</span>}
          <span className={failedRun(a.lastRun) ? 'is-failed' : undefined}>{lastRunWords(a.lastRun, at)}</span>
          {note ? <span className="schedule-toast" role="status">{note}</span> : null}
        </div>
      </div>
      <div className="schedule-row-actions">
        <button type="button" className="schedule-icon-button" aria-pressed={row.pinned}
          aria-label={translate(row.pinned ? 'schedules.unpinFor' : 'schedules.pinFor', { value1: a.definition.name })}
          title={translate(row.pinned ? 'schedules.unpin' : 'schedules.pin')} onClick={() => void pins.toggle(pin)}>
          {row.pinned ? <Pin fill="currentColor" aria-hidden /> : <Pin aria-hidden />}
        </button>
        <ManagedObjectMenu ref={ref} name={a.definition.name} items={items} />
        {error ? <ErrorMark message={error} /> : null}
      </div>
    </li>
  );
}

function MissingPinRow({ row, pins }: { row: MissingPin; pins: Pins }) {
  useI18n();
  const name = row.device?.name ?? row.pin.deviceId;
  return (
    <li className="schedule-row" data-stale>
      <div className="schedule-row-main">
        <div className="schedule-row-title"><span className="schedule-row-name">{translate('schedules.pinnedUnavailable', { value1: name })}</span></div>
        <div className="schedule-row-line"><ScheduleStateMark state="unavailable" label={translate('schedules.unavailable')} /><span>{translate('schedules.deviceOffline')}</span></div>
      </div>
      <div className="schedule-row-actions">
        <button type="button" className="schedule-icon-button" aria-pressed aria-label={translate('schedules.unpinFor', { value1: name })} title={translate('schedules.unpin')} onClick={() => void pins.toggle(row.pin)}><Pin fill="currentColor" aria-hidden /></button>
      </div>
    </li>
  );
}

function groupNote(group: DeviceGroup) {
  const at = group.cachedAt ? formatInZone(group.cachedAt) : null;
  switch (group.load.status) {
    case 'loading': return translate('schedules.deviceLoading');
    case 'offline': return at ? translate('schedules.deviceOfflineCached', { value1: at }) : translate('schedules.deviceOffline');
    case 'failed': return at ? translate('schedules.deviceFailedCached', { value1: at }) : translate('schedules.deviceFailed');
    case 'unsupported': return translate('schedules.deviceUnsupported');
    default: return null;
  }
}

export function SchedulesContent() {
  useI18n();
  const { loads, error, refresh, refreshDevice } = useScheduleLoads();
  const pins = useSchedulePins();
  const [creating, setCreating] = useState(false);
  const relay = relayModeActive();
  const view = useMemo(() => buildScheduleView(loads ?? [], pins.pins), [loads, pins.pins]);
  // A pin whose automation its device no longer lists was cancelled elsewhere.
  const stale = view.stalePins.map(pin => `${pin.deviceId}:${pin.automationId}`).join();
  useEffect(() => { if (view.stalePins.length) void pins.remove(view.stalePins); }, [stale]); // eslint-disable-line react-hooks/exhaustive-deps
  const devices: ScheduleDevice[] = (loads ?? []).map(load => load.device);
  const manyDevices = devices.length > 1;
  return (
    <div className="schedules-page" data-testid="schedules-page">
      <div className="schedules-toolbar">
        <span className="schedules-toolbar-note settings-note">{translate(pins.scope === 'account' ? 'schedules.pinScopeAccount' : 'schedules.pinScopeBrowser')}{pins.error ? <ErrorMark message={pins.error} /> : null}</span>
        <button type="button" className="schedule-icon-button border border-[var(--theme-border)]" aria-label={translate('schedules.refresh')} title={translate('schedules.refresh')} onClick={() => void refresh()}><RefreshCw aria-hidden /></button>
        <button type="button" className="relay-button-primary inline-flex min-h-10 items-center gap-2 px-4 text-sm" disabled={!devices.some(device => device.online)} onClick={() => setCreating(true)}>
          <CalendarPlus aria-hidden className="h-4 w-4" />{translate('schedules.new')}
        </button>
      </div>
      {!loads && error ? <div className="schedules-section-note">{translate('schedules.deviceFailed')}<ErrorMark message={error} onRetry={() => void refresh()} /></div> : null}
      {loads && !loads.length ? <div className="schedules-empty"><strong>{translate('schedules.noDevices')}</strong></div> : null}
      {view.pinned.length ? <section className="schedules-section" aria-labelledby="schedules-pinned">
        <h2 id="schedules-pinned" className="schedules-section-head"><Pin size={14} aria-hidden />{translate('schedules.pinned')}</h2>
        <ul className="schedules-list" data-testid="schedules-pinned">{view.pinned.map(row => isMissingPin(row)
          ? <MissingPinRow key={row.key} row={row} pins={pins} />
          : <ScheduleRowView key={row.key} row={row} showDevice={manyDevices} pins={pins} onChanged={key => void refreshDevice(key)} />)}</ul>
      </section> : null}
      {loads && loads.length && view.total === 0 && loads.every(load => load.status === 'ok') ? <div className="schedules-empty"><strong>{translate('schedules.empty')}</strong>{translate('schedules.emptyHint')}</div> : null}
      {view.groups.map(group => {
        const note = groupNote(group);
        const count = group.rows.length + group.pinnedCount;
        // Every device keeps its section, even with nothing to list (an offline device never disappears).
        if (view.total === 0 && group.load.status === 'ok' && !note) return null;
        return <section key={group.device.key} className="schedules-section" aria-labelledby={`schedules-device-${group.device.key}`} data-device={group.device.key}>
          <h2 id={`schedules-device-${group.device.key}`} className="schedules-section-head">
            <span>{group.device.name}</span>
            {relay ? <DeviceStateMark state={group.device.online ? 'online' : 'offline'} /> : null}
            {group.load.status === 'ok' || group.cachedAt ? <span className="schedules-count">{translate('schedules.count', { count })}</span> : null}
          </h2>
          {note ? <p className="schedules-section-note">{note}{group.load.status === 'failed' && group.load.error ? <ErrorMark message={group.load.error} onRetry={() => void refreshDevice(group.device.key)} /> : null}</p> : null}
          {group.rows.length
            ? <ul className="schedules-list">{group.rows.map(row => <ScheduleRowView key={row.key} row={row} showDevice={false} pins={pins} onChanged={key => void refreshDevice(key)} />)}</ul>
            : group.load.status === 'ok' && !group.pinnedCount ? <p className="schedules-section-note">{translate('schedules.deviceEmpty')}</p> : null}
        </section>;
      })}
      {creating && <ScheduleCreateDialog devices={devices} onClose={() => setCreating(false)} onCreated={(device, id, pin) => {
        setCreating(false);
        // Pin once the device lists it: a pin its device does not list is dropped as cancelled.
        void refreshDevice(device.key).then(() => { if (pin) void pins.add({ deviceId: device.key, automationId: id }); });
      }} />}
    </div>
  );
}

function DesktopSchedulesPage() {
  const deviceId = useDesktopSelector(index => index.devices.find(device => device.connected)?.id ?? index.devices[0]?.id ?? null);
  return <WorkspacesFrame deviceId={deviceId} sharedOnly={false}><div className="desktop-workspaces-content" data-page="schedules">
    <h1 className="text-xl font-semibold">{translate('schedules.title')}</h1>
    <p className="my-5 text-sm text-[var(--theme-fg-muted)]">{translate('schedules.subtitle')}</p>
    <SchedulesContent />
  </div></WorkspacesFrame>;
}

/** Every automation across the account's devices (issue #192, docs/unified-hooks.md "Schedules view"). */
export function SchedulesPage() {
  useI18n();
  const desktop = useDesktopWorkspaceLayout();
  if (desktop) return <DesktopSchedulesPage />;
  const relay = relayModeActive();
  return <div className="product-page !max-w-5xl" data-page="schedules">
    <ProductHeader title={translate('schedules.title')} {...(relay ? { backHref: devicesHref(), backLabel: translate('auth.devices') } : {})} />
    <p className="my-5 text-sm text-[var(--theme-fg-muted)]">{translate(relay ? 'schedules.subtitle' : 'schedules.subtitleLocal')}</p>
    <SchedulesContent />
  </div>;
}
