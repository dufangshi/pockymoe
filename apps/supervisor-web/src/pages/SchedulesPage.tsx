import { useCallback, useEffect, useId, useMemo, useRef, useState, type ReactNode } from 'react';
import { Link, useNavigate } from 'react-router-dom';
import {
  AlertTriangle,
  CalendarClock,
  CalendarPlus,
  Check,
  CheckSquare,
  ChevronRight,
  Clock,
  Copy,
  ExternalLink,
  Eye,
  Minus,
  Pause,
  Pin,
  PinOff,
  Play,
  RefreshCw,
  Search,
  Trash2,
  X,
  XCircle,
  Zap,
} from 'lucide-react';
import { ErrorMark, confirmAsync, displayThreadTitle, matchesModKey, useLongPress, useVisibleClock } from '@pockymoe/thread-ui';
import { translate, useI18n } from '@pockymoe/thread-ui/i18n';
import { ProductHeader } from '../components/ProductHeader';
import { DeviceStateMark } from '../components/DeviceStateMark';
import { ManagedObjectMenu, type ManagedAction, type ManagedObjectMenuHandle } from '../components/managed/ManagedObjectMenu';
import { ScheduleStateMark, type ScheduleState } from '../components/schedules/ScheduleStateMark';
import { ScheduleCreateDialog } from '../components/schedules/ScheduleCreateDialog';
import { ScheduleRowDetails } from '../components/schedules/ScheduleRowDetails';
import { ScheduleInfoMark } from '../components/schedules/ScheduleInfoMark';
import { useDesktopWorkspaceLayout, WorkspacesFrame } from '../desktop/WorkspacesFrame';
import { useDesktopSelector } from '../desktop/data';
import { devicesHref } from '../lib/devicesRoute';
import { relayModeActive } from '../lib/api';
import { threadHref } from '../lib/relayRoutes';
import { isOpeningThread, threadKeyFromHref, useOpeningThreadKey } from '../lib/openingThread';
import {
  batchControlAutomations,
  controlAutomation,
  errorText,
  isBatchUnsupportedError,
  notifySchedulesChanged,
  runAutomationNow,
  useScheduleLoads,
  useSchedulePins,
} from '../lib/schedules/data';
import {
  automationErrorMessage,
  batchItemFailureReason,
  buildScheduleView,
  canCancelRow,
  canDuplicateAutomation,
  canToggleRow,
  deletedThreadRows,
  describeCronParts,
  describeTrigger,
  failedRun,
  filterScheduleView,
  formatBulkCancelDescription,
  formatInZone,
  formatNextRunRelative,
  formatPastRelative,
  formatShortInZone,
  isMissingPin,
  isRowSelectable,
  lastRunWords,
  pauseReason,
  rangeSelectKeys,
  runStateLabel,
  scheduleCounts,
  scopeLoadsToThread,
  timeTrigger,
  triggerZone,
  visibleSelectableRows,
  type DeviceGroup,
  type MissingPin,
  type ScheduleDevice,
  type ScheduleFilter,
  type ScheduleRow,
} from '../lib/schedules/model';
import '../components/schedules/schedules.css';

type Pins = ReturnType<typeof useSchedulePins>;

function pausedRowState(row: ScheduleRow): { state: ScheduleState; label: string } {
  const a = row.automation;
  if (row.stale || !a.thread) return { state: 'unavailable', label: translate('schedules.unavailable') };
  const reason = pauseReason(a.error);
  return reason
    ? { state: 'pausedWithReason', label: translate('schedules.pausedBecause', { value1: reason }) }
    : { state: 'paused', label: translate('automation.paused') };
}

function threadLinkLabel(row: ScheduleRow): string {
  const thread = row.automation.thread;
  if (!thread) return translate('schedules.threadDeleted');
  const title = displayThreadTitle(thread.title?.trim()) || translate('schedules.untitledThread');
  const titled = thread.closed ? translate('schedules.threadClosed', { value1: title }) : title;
  const workspace = thread.workspaceLabel?.trim();
  return workspace ? `${workspace} · ${titled}` : titled;
}

function TriggerSummary({ row, nowMs }: { row: ScheduleRow; nowMs: number }) {
  const trigger = row.automation.definition.trigger;
  if (trigger.kind === 'cron') {
    const parts = describeCronParts(trigger.expression);
    const full = `${parts.text} · ${trigger.timeZone}`;
    return (
      <span className="schedule-row-trigger" title={full}>
        {parts.isRawExpression ? <code className="schedule-mono">{parts.text}</code> : parts.text}
        {' · '}
        {trigger.timeZone}
      </span>
    );
  }
  if (trigger.kind === 'at') {
    const text = translate('schedules.onceShort', { value1: formatShortInZone(trigger.at, undefined, nowMs) });
    return <span className="schedule-row-trigger" title={text}>{text}</span>;
  }
  const text = describeTrigger(trigger);
  return <span className="schedule-row-trigger" title={text}>{text}</span>;
}

interface SectionSelectAll {
  checked: boolean;
  indeterminate: boolean;
  disabled: boolean;
  label: string;
  onToggle: () => void;
}

function HeaderSelectCheckbox({ state }: { state: SectionSelectAll }) {
  const ref = useRef<HTMLInputElement>(null);
  useEffect(() => {
    if (ref.current) ref.current.indeterminate = state.indeterminate;
  }, [state.indeterminate]);
  return (
    <label className="schedule-select-label schedule-head-select" title={state.disabled ? translate('schedules.selectUnavailableOffline') : undefined}>
      <input
        ref={ref}
        type="checkbox"
        checked={state.checked}
        disabled={state.disabled}
        aria-label={state.label}
        onChange={state.onToggle}
      />
    </label>
  );
}

function ScheduleListShell({
  children,
  testId,
  selecting = false,
  selectAll,
}: {
  children: ReactNode;
  testId?: string;
  selecting?: boolean;
  selectAll?: SectionSelectAll;
}) {
  return (
    <div className="schedules-list-wrap" data-selecting={selecting || undefined}>
      <div className="schedules-list-head" aria-hidden={selecting ? undefined : true}>
        {selecting ? (
          selectAll ? <HeaderSelectCheckbox state={selectAll} /> : <span aria-hidden="true" />
        ) : null}
        <span aria-hidden="true">{translate('schedules.colName')}</span>
        <span aria-hidden="true">{translate('schedules.colNext')}</span>
        <span aria-hidden="true">{translate('schedules.colLast')}</span>
        <span aria-hidden="true" />
      </div>
      <ul className="schedules-list" data-testid={testId}>{children}</ul>
    </div>
  );
}

function SkeletonRows({ count = 3 }: { count?: number }) {
  return (
    <div className="schedules-list-wrap" role="status" aria-busy="true" data-testid="schedules-skeleton">
      <span className="sr-only">{translate('schedules.deviceLoading')}</span>
      <div className="schedules-list-head" aria-hidden="true">
        <span>{translate('schedules.colName')}</span>
        <span>{translate('schedules.colNext')}</span>
        <span>{translate('schedules.colLast')}</span>
        <span />
      </div>
      <ul className="schedules-list" aria-hidden="true">
        {Array.from({ length: count }, (_, index) => (
          <li key={index} className="schedule-row is-skeleton">
            <div className="schedule-row-bar">
              <div className="schedule-cell-name">
                <span className="product-skeleton block h-4 w-44 max-w-[70%]" />
                <span className="product-skeleton block h-3 w-64 max-w-[90%]" />
              </div>
              <div className="schedule-cells-status">
                <div className="schedule-cell-next">
                  <span className="product-skeleton block h-3.5 w-20" />
                  <span className="product-skeleton schedule-next-abs block h-3 w-28" />
                </div>
                <div className="schedule-cell-last">
                  <span className="product-skeleton block h-3.5 w-16" />
                </div>
              </div>
              <div className="schedule-cell-controls">
                <span className="product-skeleton block h-5 w-9 rounded-full" />
                <span className="product-skeleton block h-7 w-7" />
                <span className="product-skeleton block h-7 w-7" />
              </div>
            </div>
          </li>
        ))}
      </ul>
    </div>
  );
}

function ScheduleRowView({
  row,
  showDevice,
  hideThread = false,
  pins,
  nowMs,
  refreshTick,
  expanded,
  selecting,
  selected,
  bulkError,
  onSelectClick,
  onLongPressSelect,
  onClearBulkError,
  onToggleExpand,
  onDuplicate,
  onChanged,
  registerCheckbox,
}: {
  row: ScheduleRow;
  showDevice: boolean;
  /** Omit the thread link on line 2 when already scoped to this thread in its dock. */
  hideThread?: boolean;
  pins: Pins;
  nowMs: number;
  refreshTick: number;
  expanded: boolean;
  selecting: boolean;
  selected: boolean;
  bulkError: string | null;
  onSelectClick: (key: string, modifiers: { shiftKey: boolean; modKey: boolean }) => void;
  onLongPressSelect: (key: string) => void;
  onClearBulkError: (key: string) => void;
  onToggleExpand: () => void;
  onDuplicate: (row: ScheduleRow) => void;
  onChanged: (deviceKey: string) => Promise<void> | void;
  registerCheckbox: (key: string, el: HTMLInputElement | null) => void;
}) {
  const { locale } = useI18n();
  const a = row.automation;
  const detailsId = useId();
  const menuRef = useRef<ManagedObjectMenuHandle>(null);
  const navigate = useNavigate();
  const [busy, setBusy] = useState(false);
  const [toggling, setToggling] = useState(false);
  const togglingRef = useRef(false);
  const [optimisticEnabled, setOptimisticEnabled] = useState<boolean | null>(null);
  const [error, setError] = useState<{ message: string; retry?: () => void } | null>(null);
  const [runFeedback, setRunFeedback] = useState<{ text: string; tick: number } | null>(null);
  const pointerModifiersRef = useRef<{ shiftKey: boolean; modKey: boolean }>({ shiftKey: false, modKey: false });

  useEffect(() => {
    setOptimisticEnabled(null);
  }, [a.state, a.updatedAt]);

  // Clear inline "Requested…" feedback once the next refresh completes.
  useEffect(() => {
    if (runFeedback && refreshTick > runFeedback.tick) setRunFeedback(null);
  }, [refreshTick, runFeedback]);

  const zone = triggerZone(a.definition.trigger);
  const at = (iso: string) => formatInZone(iso, zone);
  const pin = { deviceId: row.device.key, automationId: a.id };
  const selectable = isRowSelectable(row);
  const canToggle = canToggleRow(row);
  const canCancel = canCancelRow(row);
  const canRun = !row.stale && row.device.online && Boolean(a.thread) && !a.thread?.closed;
  const href = a.thread ? threadHref(a.thread.id, row.device.id) : null;
  const openingKey = useOpeningThreadKey();
  const threadKey = href ? threadKeyFromHref(href) : null;
  const isOpening = Boolean(threadKey && openingKey === threadKey);
  const effectiveEnabled = optimisticEnabled ?? (a.state === 'enabled');
  const upcoming = effectiveEnabled ? a.upcomingRuns : [];
  const offlineReason = row.stale || !row.device.online ? translate('schedules.actionUnavailableOffline') : null;
  const switchUnavailableReason = offlineReason
    ?? (!a.thread
      ? translate('schedules.switchUnavailableThreadDeleted')
      : a.thread.closed && !effectiveEnabled
        ? translate('schedules.switchUnavailableThreadClosed')
        : null);
  const runUnavailableReason = offlineReason
    ?? (!a.thread
      ? translate('schedules.actionUnavailableThreadDeleted')
      : a.thread.closed
        ? translate('schedules.switchUnavailableThreadClosed')
        : !timeTrigger(a.definition.trigger)
          ? translate('schedules.runNowUnsupported')
          : !effectiveEnabled
            ? translate('schedules.runNowPaused')
            : null);

  // Touch long-press on a live row enters selection mode (docs/ui-principles.md §3);
  // ⋯ stays visible on every row and desktop right-click still opens the menu.
  const longPressHandlers = useLongPress(point => {
    if (selectable) {
      if (!selecting) onLongPressSelect(row.key);
    } else if (!selecting) {
      menuRef.current?.openAt(point.x, point.y);
    }
  });
  const rowInteractionProps = {
    ...longPressHandlers,
    onContextMenu(event: React.MouseEvent) {
      if ((event.target as HTMLElement).closest?.('input, textarea, [contenteditable="true"]')) return;
      event.preventDefault();
      menuRef.current?.openAt(event.clientX, event.clientY);
    },
  };

  async function toggleEnabled(targetEnabled: boolean) {
    if (!canToggle || togglingRef.current) return;
    togglingRef.current = true;
    setToggling(true);
    setOptimisticEnabled(targetEnabled);
    setError(null);
    onClearBulkError(row.key);
    try {
      await controlAutomation(row.device, a.threadId, a.id, targetEnabled ? 'resume' : 'pause');
      await onChanged(row.device.key);
      setOptimisticEnabled(null);
    } catch (caught) {
      setOptimisticEnabled(null);
      setError({ message: errorText(caught), retry: () => void toggleEnabled(targetEnabled) });
    } finally {
      togglingRef.current = false;
      setToggling(false);
    }
  }

  async function runNow() {
    if (!canRun || busy) return;
    setBusy(true);
    setError(null);
    onClearBulkError(row.key);
    setRunFeedback({ text: translate('schedules.runRequestedInline'), tick: refreshTick });
    try {
      const result = await runAutomationNow(row.device, a.threadId, a.id, crypto.randomUUID());
      setRunFeedback({
        text: translate(result.alreadyPending ? 'schedules.alreadyPendingInline' : 'schedules.runRequestedInline'),
        tick: refreshTick,
      });
      await onChanged(row.device.key);
    } catch (caught) {
      setRunFeedback(null);
      setError({ message: errorText(caught), retry: () => void runNow() });
    } finally {
      setBusy(false);
    }
  }

  async function cancel() {
    if (!canCancel || busy) return;
    const confirmed = await confirmAsync({
      title: translate('schedules.cancelTitle', { value1: a.definition.name }),
      description: translate('schedules.cancelBody', { value1: row.device.name }),
      confirmLabel: translate('schedules.cancelConfirm'),
      cancelLabel: translate('schedules.keep'),
      tone: 'danger',
    });
    if (!confirmed) return;
    setBusy(true);
    setError(null);
    onClearBulkError(row.key);
    try {
      if (!a.thread) {
        const batch = await batchControlAutomations(row.device, 'cancel', [a.id]);
        const item = batch.results.find(entry => entry.id === a.id);
        const failure = item ? batchItemFailureReason('cancel', item) : null;
        if (failure) {
          setError({ message: failure });
          return;
        }
      } else {
        await controlAutomation(row.device, a.threadId, a.id, 'cancel');
      }
      // A cancelled automation is gone for good: so is its pin.
      await pins.remove([pin]);
      await onChanged(row.device.key);
    } catch (caught) {
      setError({
        message: !a.thread && isBatchUnsupportedError(caught)
          ? translate('schedules.cancelOrphanNeedsUpdate')
          : errorText(caught),
      });
    } finally {
      setBusy(false);
    }
  }

  const duplicable = !row.stale && row.device.online && canDuplicateAutomation(a);
  const duplicateReason = offlineReason
    ?? (!canDuplicateAutomation(a) ? translate('schedules.duplicateUnsupported') : undefined);
  const openUnavailableReason = !a.thread
    ? translate('schedules.actionUnavailableThreadDeleted')
    : row.stale
      ? translate('schedules.actionUnavailableOffline')
      : undefined;

  const items: ManagedAction[] = [
    {
      id: 'run',
      label: translate('schedules.runNow'),
      icon: <Zap size={16} />,
      onSelect: () => void runNow(),
      disabled: !canRun || busy || !timeTrigger(a.definition.trigger) || !effectiveEnabled,
      ...(runUnavailableReason ? { disabledReason: runUnavailableReason } : {}),
    },
    {
      id: 'open',
      label: translate('schedules.openThread'),
      icon: <ExternalLink size={16} />,
      onSelect: () => { if (href && !row.stale) navigate(href); },
      disabled: !href || row.stale,
      ...(openUnavailableReason ? { disabledReason: openUnavailableReason } : {}),
    },
    {
      id: 'details',
      label: translate(expanded ? 'schedules.hideDetails' : 'schedules.viewDetails'),
      icon: <Eye size={16} />,
      onSelect: onToggleExpand,
    },
    {
      id: 'duplicate',
      label: translate('schedules.duplicate'),
      icon: <Copy size={16} />,
      onSelect: () => onDuplicate(row),
      disabled: !duplicable,
      ...(duplicateReason ? { disabledReason: duplicateReason } : {}),
    },
    row.pinned
      ? { id: 'unpin', label: translate('schedules.unpin'), icon: <PinOff size={16} />, onSelect: () => void pins.toggle(pin) }
      : { id: 'pin', label: translate('schedules.pin'), icon: <Pin size={16} />, onSelect: () => void pins.toggle(pin) },
    {
      id: 'cancel',
      label: translate('schedules.cancel'),
      icon: <X size={16} />,
      onSelect: () => void cancel(),
      disabled: !canCancel || busy,
      tone: 'danger',
      separator: true,
      ...(offlineReason ? { disabledReason: offlineReason } : {}),
    },
  ];

  const nextTooltip = a.nextRunAt
    ? upcoming.length > 1
      ? `${translate('schedules.next', { value1: at(a.nextRunAt) })} · ${translate('schedules.then', { value1: upcoming.slice(1, 3).map(at).join(translate('common.listSeparator')) })}`
      : at(a.nextRunAt)
    : undefined;

  const pausedState = !effectiveEnabled || row.stale || !a.thread ? pausedRowState(row) : null;

  const lastRunAt = a.lastRun ? (a.lastRun.completedAt ?? a.lastRun.startedAt ?? a.lastRun.scheduledAt) : null;
  const lastRunFailed = failedRun(a.lastRun);
  const lastRunActive = Boolean(a.lastRun && ['due', 'queued', 'running'].includes(a.lastRun.state));
  const threadLabel = threadLinkLabel(row);
  const activeError = bulkError ? { message: bulkError } : error;

  return (
    <li
      className="schedule-row"
      data-schedule-id={a.id}
      data-stale={row.stale || undefined}
      data-expanded={expanded || undefined}
      data-paused={!effectiveEnabled || undefined}
      data-selected={selected || undefined}
      {...rowInteractionProps}
    >
      <div
        className="schedule-row-bar"
        onMouseDown={event => {
          if (selecting && selectable && event.shiftKey) event.preventDefault();
        }}
        onClick={event => {
          if (!selecting || !selectable) return;
          if ((event.target as HTMLElement).closest('a, button, input, .schedule-select-label')) return;
          onSelectClick(row.key, { shiftKey: event.shiftKey, modKey: matchesModKey(event) });
        }}
      >
        {selecting ? (
          <label
            className="schedule-select-label"
            title={!selectable ? translate('schedules.selectUnavailableOffline') : undefined}
            onMouseDown={event => {
              pointerModifiersRef.current = { shiftKey: event.shiftKey, modKey: matchesModKey(event) };
              if (selectable && event.shiftKey) event.preventDefault();
            }}
            onClick={event => event.stopPropagation()}
          >
            <input
              ref={el => registerCheckbox(row.key, el)}
              type="checkbox"
              checked={selected}
              disabled={!selectable}
              aria-label={translate('schedules.selectRowFor', { value1: a.definition.name })}
              onChange={() => {
                if (!selectable) return;
                const modifiers = pointerModifiersRef.current;
                pointerModifiersRef.current = { shiftKey: false, modKey: false };
                onSelectClick(row.key, modifiers);
              }}
            />
          </label>
        ) : null}

        <div
          className="schedule-cell-name"
          onClick={event => {
            if ((event.target as HTMLElement).closest('a, button, input')) return;
            if (selecting) {
              if (selectable) onSelectClick(row.key, { shiftKey: event.shiftKey, modKey: matchesModKey(event) });
              return;
            }
            onToggleExpand();
          }}
        >
          <button
            type="button"
            className="schedule-row-toggle"
            aria-expanded={selecting ? undefined : expanded}
            aria-controls={selecting ? undefined : detailsId}
            onClick={event => {
              if (selecting) {
                if (selectable) onSelectClick(row.key, { shiftKey: event.shiftKey, modKey: matchesModKey(event) });
                return;
              }
              onToggleExpand();
            }}
          >
            <ChevronRight size={14} className="schedule-row-chevron" aria-hidden="true" />
            <span className="schedule-row-name" title={a.definition.name}>{a.definition.name}</span>
          </button>
          <div className="schedule-row-sub">
            <TriggerSummary row={row} nowMs={nowMs} />
            {(!hideThread || !a.thread) ? (
              <>
                <span className="schedule-sep" aria-hidden="true">·</span>
                {href && !row.stale
                  ? <Link to={href} className="schedule-thread-link inline-flex items-center gap-1" data-opening={isOpening || undefined} aria-busy={isOpening || undefined} onClick={event => { if (href && isOpeningThread(href)) event.preventDefault(); }} title={threadLabel}>{isOpening ? <span className="thread-opening-ring" aria-hidden="true" /> : null}{threadLabel}</Link>
                  : <span className="schedule-thread-muted" title={threadLabel}>{threadLabel}</span>}
              </>
            ) : null}
            {showDevice ? (
              <>
                <span className="schedule-sep" aria-hidden="true">·</span>
                <span className="schedule-device-tag" title={row.device.name}>{row.device.name}</span>
              </>
            ) : null}
          </div>
        </div>

        <div className="schedule-cells-status">
          <div className="schedule-cell-next" data-testid="schedule-next" title={nextTooltip}>
            {pausedState ? (
              <ScheduleStateMark state={pausedState.state} label={pausedState.label} />
            ) : a.nextRunAt ? (
              <>
                <span className="schedule-next-rel">
                  <span className="schedule-phone-prefix" aria-hidden="true">{translate('schedules.phoneNext')}</span>
                  {formatNextRunRelative(a.nextRunAt, nowMs, zone)}
                </span>
                <span className="schedule-next-abs">{at(a.nextRunAt)}</span>
              </>
            ) : (
              <span className="schedule-empty-dash" aria-label={translate('schedules.noNext')} title={translate('schedules.noNext')}>—</span>
            )}
          </div>

          <span className="schedule-phone-dot" aria-hidden="true">·</span>

          <div className="schedule-cell-last" data-testid="schedule-last">
            {runFeedback ? (
              <span className="schedule-lastrun-item is-active" role="status">
                <Clock size={12} aria-hidden="true" />
                <span>{runFeedback.text}</span>
              </span>
            ) : !a.lastRun || !lastRunAt ? (
              <span className="schedule-lastrun-never">{translate('schedules.neverRun')}</span>
            ) : lastRunFailed ? (
              <span className="schedule-lastrun-item is-failed" title={lastRunWords(a.lastRun, at)}>
                <XCircle size={12} className="schedule-lastrun-icon" aria-hidden="true" />
                <span className="schedule-lastrun-text">
                  <span className="schedule-phone-prefix" aria-hidden="true">{translate('schedules.phoneLast')}</span>
                  <time dateTime={lastRunAt}>{formatPastRelative(lastRunAt, nowMs, zone)}</time>
                </span>
                <ErrorMark
                  announce={false}
                  label={translate('schedules.errorFor', { value1: a.definition.name })}
                  message={automationErrorMessage(a.lastRun.error) || runStateLabel(a.lastRun.state)}
                />
              </span>
            ) : a.lastRun.state === 'completed' ? (
              <span className="schedule-lastrun-item is-ok" title={lastRunWords(a.lastRun, at)}>
                <Check size={12} className="schedule-lastrun-icon" aria-hidden="true" />
                <span className="schedule-lastrun-text">
                  <span className="schedule-phone-prefix" aria-hidden="true">{translate('schedules.phoneLast')}</span>
                  <time dateTime={lastRunAt}>{formatPastRelative(lastRunAt, nowMs, zone)}</time>
                </span>
                <span className="sr-only">{runStateLabel(a.lastRun.state)}</span>
              </span>
            ) : lastRunActive ? (
              <span className="schedule-lastrun-item is-active" title={lastRunWords(a.lastRun, at)}>
                <Clock size={12} className="schedule-lastrun-icon" aria-hidden="true" />
                <span>{runStateLabel(a.lastRun.state)}</span>
              </span>
            ) : (
              <span className="schedule-lastrun-item is-muted" title={lastRunWords(a.lastRun, at)}>
                <Minus size={12} className="schedule-lastrun-icon" aria-hidden="true" />
                <span className="schedule-lastrun-text">
                  <span className="schedule-phone-prefix" aria-hidden="true">{translate('schedules.phoneLast')}</span>
                  <time dateTime={lastRunAt}>{formatPastRelative(lastRunAt, nowMs, zone)}</time>
                </span>
                <span className="sr-only">{runStateLabel(a.lastRun.state)}</span>
              </span>
            )}
          </div>
        </div>

        <div className="schedule-cell-controls">
          <span className="schedule-switch-wrap">
            <button
              type="button"
              role="switch"
              className="schedule-switch"
              aria-checked={effectiveEnabled}
              aria-label={translate('schedules.enableFor', { value1: a.definition.name })}
              aria-busy={toggling || undefined}
              disabled={!canToggle}
              onClick={() => void toggleEnabled(!effectiveEnabled)}
            >
              <span aria-hidden="true" />
            </button>
            {activeError ? (
              <ErrorMark
                label={translate('schedules.errorFor', { value1: a.definition.name })}
                message={activeError.message}
                onRetry={activeError.retry}
              />
            ) : switchUnavailableReason ? (
              <ErrorMark
                kind="unavailable"
                announce={false}
                label={translate('schedules.unavailableFor', { value1: a.definition.name })}
                message={switchUnavailableReason}
              />
            ) : null}
          </span>
          <span className="schedule-row-icons">
            <button
              type="button"
              className="schedule-icon-button"
              aria-pressed={row.pinned}
              aria-label={translate(row.pinned ? 'schedules.unpinFor' : 'schedules.pinFor', { value1: a.definition.name })}
              title={translate(row.pinned ? 'schedules.unpin' : 'schedules.pin')}
              onClick={() => void pins.toggle(pin)}
            >
              {row.pinned ? <Pin fill="currentColor" aria-hidden="true" /> : <Pin aria-hidden="true" />}
            </button>
            <ManagedObjectMenu ref={menuRef} name={a.definition.name} items={items} />
          </span>
        </div>
      </div>

      <div id={detailsId} hidden={!expanded}>
        {expanded ? <ScheduleRowDetails row={row} nowMs={nowMs} /> : null}
      </div>
    </li>
  );
}

function MissingPinRow({ row, pins, selecting = false }: { row: MissingPin; pins: Pins; selecting?: boolean }) {
  useI18n();
  const name = row.device?.name ?? row.pin.deviceId;
  return (
    <li className="schedule-row" data-stale>
      <div className="schedule-row-bar">
        {selecting ? (
          <label className="schedule-select-label" title={translate('schedules.selectUnavailableOffline')}>
            <input
              type="checkbox"
              checked={false}
              disabled
              aria-label={translate('schedules.selectRowFor', { value1: name })}
              onChange={() => {}}
            />
          </label>
        ) : null}
        <div className="schedule-cell-name">
          <div className="schedule-row-toggle is-static">
            <span className="schedule-row-name">{translate('schedules.pinnedUnavailable', { value1: name })}</span>
          </div>
          <div className="schedule-row-sub">
            <span>{translate('schedules.deviceOffline')}</span>
          </div>
        </div>
        <div className="schedule-cells-status">
          <div className="schedule-cell-next">
            <ScheduleStateMark state="unavailable" label={translate('schedules.unavailable')} />
          </div>
          <div className="schedule-cell-last">
            <span className="schedule-empty-dash" aria-hidden="true">—</span>
          </div>
        </div>
        <div className="schedule-cell-controls">
          <span className="schedule-row-icons">
            <button
              type="button"
              className="schedule-icon-button"
              aria-pressed
              aria-label={translate('schedules.unpinFor', { value1: name })}
              title={translate('schedules.unpin')}
              onClick={() => void pins.toggle(row.pin)}
            >
              <Pin fill="currentColor" aria-hidden="true" />
            </button>
          </span>
        </div>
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

function hasOpenOverlay() {
  return Array.from(document.querySelectorAll('[role="dialog"], [role="alertdialog"], [role="menu"]')).some(el =>
    !el.hasAttribute('inert')
    && el.getAttribute('aria-hidden') !== 'true'
    && el.getClientRects().length > 0
    && getComputedStyle(el).visibility !== 'hidden',
  );
}

export interface SchedulesContentProps {
  /** Compact dock layout inside a thread's right dock (360–900 px). */
  dock?: boolean;
  /** Device holding the open thread when rendered inside a thread dock. */
  contextDeviceId?: string | null | undefined;
  /** Current thread ID when rendered inside a thread dock; scopes to "This thread" by default. */
  contextThreadId?: string | null | undefined;
  deliveryTarget?: {path:string} | null;
}

export function SchedulesContent({ dock = false, contextDeviceId, contextThreadId, deliveryTarget }: SchedulesContentProps = {}) {
  useI18n();
  const { loads, error, refresh, refreshDevice, refreshTick } = useScheduleLoads();
  const pins = useSchedulePins();
  const nowMs = useVisibleClock(true, 60_000);
  const hasThreadScope = Boolean(dock && contextThreadId);
  const targetDeviceKey = contextDeviceId ?? 'local';
  const [scope, setScope] = useState<'thread' | 'all'>(() => (hasThreadScope ? 'thread' : 'all'));
  useEffect(() => {
    setScope(hasThreadScope ? 'thread' : 'all');
  }, [hasThreadScope, targetDeviceKey, contextThreadId]);

  const [dialog, setDialog] = useState<{ duplicate: ScheduleRow | null } | null>(null);
  const [filter, setFilter] = useState<ScheduleFilter>('all');
  const [search, setSearch] = useState('');
  const [expandedKey, setExpandedKey] = useState<string | null>(null);

  // Bulk selection state (selection mode, anchor for Shift+click range, per-row failure reasons).
  const [selecting, setSelecting] = useState(false);
  const [selectedKeys, setSelectedKeys] = useState<Set<string>>(() => new Set());
  const [bulkErrors, setBulkErrors] = useState<Record<string, string>>({});
  const [bulkBusy, setBulkBusy] = useState(false);
  const [bulkAnnouncement, setBulkAnnouncement] = useState('');
  const anchorKeyRef = useRef<string | null>(null);
  const selectButtonRef = useRef<HTMLButtonElement>(null);
  const newButtonRef = useRef<HTMLButtonElement>(null);
  const checkboxRefs = useRef<Map<string, HTMLInputElement>>(new Map());

  const registerCheckbox = useCallback((key: string, el: HTMLInputElement | null) => {
    if (el) checkboxRefs.current.set(key, el);
    else checkboxRefs.current.delete(key);
  }, []);

  const relay = relayModeActive();
  const fullView = useMemo(() => buildScheduleView(loads ?? [], pins.pins), [loads, pins.pins]);
  const fullCounts = useMemo(() => scheduleCounts(fullView), [fullView]);
  const threadLoads = useMemo(
    () => (hasThreadScope && contextThreadId ? scopeLoadsToThread(loads ?? [], targetDeviceKey, contextThreadId) : []),
    [hasThreadScope, contextThreadId, loads, targetDeviceKey],
  );
  const threadView = useMemo(() => {
    if (!hasThreadScope) return null;
    const raw = buildScheduleView(threadLoads, pins.pins);
    // Missing pins from other devices/threads belong in the full account view, not "This thread".
    return { ...raw, pinned: raw.pinned.filter(item => !isMissingPin(item)) };
  }, [hasThreadScope, threadLoads, pins.pins]);
  const threadCounts = useMemo(() => (threadView ? scheduleCounts(threadView) : null), [threadView]);
  const threadScoped = hasThreadScope && scope === 'thread';
  const view = threadScoped && threadView ? threadView : fullView;
  const counts = useMemo(() => scheduleCounts(view), [view]);
  const otherAttention = Math.max(0, fullCounts.attention - (threadCounts?.attention ?? 0));

  // If the selected filter drops to zero rows (e.g. last paused rule enabled), fall back to All.
  const activeFilter: ScheduleFilter =
    filter !== 'all' && counts[filter] === 0 ? 'all' : filter;
  useEffect(() => {
    if (filter !== activeFilter) setFilter('all');
  }, [filter, activeFilter]);

  const filtered = useMemo(
    () => filterScheduleView(view, activeFilter, search),
    [view, activeFilter, search],
  );

  // Stale-pin cleanup ALWAYS runs against the full account view, never a thread-scoped subset.
  const stale = fullView.stalePins.map(pin => `${pin.deviceId}:${pin.automationId}`).join();
  useEffect(() => { if (fullView.stalePins.length) void pins.remove(fullView.stalePins); }, [stale]); // eslint-disable-line react-hooks/exhaustive-deps

  const refreshDeviceAndNotify = useCallback(async (key: string) => {
    await refreshDevice(key);
    notifySchedulesChanged(key === 'local' ? null : key);
  }, [refreshDevice]);

  const visibleSelectable = useMemo(() => visibleSelectableRows(filtered), [filtered]);
  const visibleSelectableKeys = useMemo(() => visibleSelectable.map(row => row.key), [visibleSelectable]);
  const visibleSelectableSet = useMemo(() => new Set(visibleSelectableKeys), [visibleSelectableKeys]);
  const orphans = useMemo(() => deletedThreadRows(view), [view]);

  // Keep selection bounded to currently visible selectable rows so bulk actions never act on hidden rows.
  useEffect(() => {
    setSelectedKeys(current => {
      if (current.size === 0) return current;
      let changed = false;
      const next = new Set<string>();
      for (const key of current) {
        if (visibleSelectableSet.has(key)) next.add(key);
        else changed = true;
      }
      return changed ? next : current;
    });
    setBulkErrors(current => {
      const keys = Object.keys(current);
      if (!keys.length) return current;
      let changed = false;
      const next: Record<string, string> = {};
      for (const key of keys) {
        if (visibleSelectableSet.has(key)) next[key] = current[key]!;
        else changed = true;
      }
      return changed ? next : current;
    });
  }, [visibleSelectableSet]);

  const exitSelection = useCallback((restoreFocus = false) => {
    setSelecting(false);
    setSelectedKeys(new Set());
    setBulkErrors({});
    anchorKeyRef.current = null;
    if (restoreFocus) {
      queueMicrotask(() => {
        if (selectButtonRef.current && !selectButtonRef.current.disabled) {
          selectButtonRef.current.focus();
        } else {
          newButtonRef.current?.focus();
        }
      });
    }
  }, []);

  // Esc exits selection mode when no modal dialog or menu is open above it.
  useEffect(() => {
    if (!selecting) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== 'Escape' || bulkBusy) return;
      if (hasOpenOverlay()) return;
      if (document.activeElement?.classList.contains('schedules-search-input') && search) return;
      event.preventDefault();
      exitSelection(true);
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [selecting, bulkBusy, search, exitSelection]);

  // Exit selection mode automatically if every selectable schedule disappears.
  const anySelectableInView = useMemo(() => {
    for (const item of view.pinned) {
      if (!isMissingPin(item) && isRowSelectable(item)) return true;
    }
    return view.groups.some(group => group.rows.some(isRowSelectable));
  }, [view]);

  useEffect(() => {
    if (selecting && !bulkBusy && !anySelectableInView) {
      exitSelection(true);
    }
  }, [selecting, bulkBusy, anySelectableInView, exitSelection]);

  const selectedRows = useMemo(
    () => visibleSelectable.filter(row => selectedKeys.has(row.key)),
    [visibleSelectable, selectedKeys],
  );
  const allVisibleSelected = visibleSelectable.length > 0 && selectedRows.length === visibleSelectable.length;
  const canBulkPause = selectedRows.some(row => row.automation.state === 'enabled');
  const canBulkResume = selectedRows.some(
    row => row.automation.state === 'paused' && Boolean(row.automation.thread) && !row.automation.thread?.closed,
  );

  const handleSelectClick = useCallback((key: string, modifiers: { shiftKey: boolean; modKey: boolean }) => {
    if (!visibleSelectableSet.has(key)) return;
    setBulkErrors(current => {
      if (!(key in current)) return current;
      const next = { ...current };
      delete next[key];
      return next;
    });
    if (modifiers.shiftKey && anchorKeyRef.current) {
      const range = rangeSelectKeys(visibleSelectableKeys, anchorKeyRef.current, key);
      setSelectedKeys(current => {
        const next = new Set(current);
        for (const itemKey of range) next.add(itemKey);
        return next;
      });
      return;
    }
    anchorKeyRef.current = key;
    setSelectedKeys(current => {
      const next = new Set(current);
      if (next.has(key)) next.delete(key);
      else next.add(key);
      return next;
    });
  }, [visibleSelectableKeys, visibleSelectableSet]);

  const handleLongPressSelect = useCallback((key: string) => {
    setSelecting(true);
    setExpandedKey(null);
    anchorKeyRef.current = key;
    setSelectedKeys(new Set([key]));
    setBulkErrors({});
  }, []);

  const clearBulkError = useCallback((key: string) => {
    setBulkErrors(current => {
      if (!(key in current)) return current;
      const next = { ...current };
      delete next[key];
      return next;
    });
  }, []);

  const toggleGroupKeys = useCallback((keys: string[]) => {
    if (!keys.length) return;
    setSelectedKeys(current => {
      const allSelected = keys.every(key => current.has(key));
      const next = new Set(current);
      for (const key of keys) {
        if (allSelected) next.delete(key);
        else next.add(key);
      }
      return next;
    });
  }, []);

  const toggleSelectAllVisible = useCallback(() => {
    toggleGroupKeys(visibleSelectableKeys);
  }, [toggleGroupKeys, visibleSelectableKeys]);

  const runBulkOperation = useCallback(async (op: 'cancel' | 'pause' | 'resume', targetRows: ScheduleRow[]) => {
    if (!targetRows.length || bulkBusy) return;
    if (op === 'cancel') {
      const confirmed = await confirmAsync({
        title: translate('schedules.bulkCancelTitle', { count: targetRows.length }),
        description: formatBulkCancelDescription(targetRows),
        confirmLabel: translate('schedules.bulkCancelConfirm', { count: targetRows.length }),
        cancelLabel: translate('schedules.keep'),
        tone: 'danger',
      });
      if (!confirmed) return;
    }

    setBulkBusy(true);
    setBulkAnnouncement('');

    const byDevice = new Map<string, { device: ScheduleDevice; rows: ScheduleRow[] }>();
    for (const row of targetRows) {
      const entry = byDevice.get(row.device.key);
      if (entry) entry.rows.push(row);
      else byDevice.set(row.device.key, { device: row.device, rows: [row] });
    }

    const succeededKeys = new Set<string>();
    const failedByKey: Record<string, string> = {};
    const pinsToRemove: Array<{ deviceId: string; automationId: string }> = [];

    await Promise.all(
      [...byDevice.values()].map(async ({ device, rows }) => {
        try {
          const response = await batchControlAutomations(device, op, rows.map(r => r.automation.id));
          const resultsById = new Map(response.results.map(item => [item.id, item]));
          for (const row of rows) {
            const item = resultsById.get(row.automation.id);
            const reason = item
              ? batchItemFailureReason(op, item)
              : translate('schedules.actionFailed');
            if (reason) {
              failedByKey[row.key] = reason;
            } else {
              succeededKeys.add(row.key);
              if (op === 'cancel' && row.pinned) {
                pinsToRemove.push({ deviceId: row.device.key, automationId: row.automation.id });
              }
            }
          }
        } catch (caught) {
          const message = isBatchUnsupportedError(caught)
            ? translate(
                op === 'cancel' && rows.every(r => !r.automation.thread)
                  ? 'schedules.cancelOrphanNeedsUpdate'
                  : 'schedules.bulkNeedsUpdate',
              )
            : errorText(caught);
          for (const row of rows) {
            failedByKey[row.key] = message;
          }
        }
      }),
    );

    if (pinsToRemove.length) {
      await pins.remove(pinsToRemove);
    }
    if (succeededKeys.size > 0) {
      const devicesToRefresh = [...byDevice.values()]
        .filter(({ rows }) => rows.some(r => succeededKeys.has(r.key)))
        .map(({ device }) => device.key);
      await Promise.all(devicesToRefresh.map(key => refreshDeviceAndNotify(key)));
    }

    const failedKeys = Object.keys(failedByKey);
    if (failedKeys.length > 0) {
      setSelecting(true);
      setSelectedKeys(new Set(failedKeys));
      setBulkErrors(failedByKey);
      setBulkAnnouncement(
        translate('schedules.bulkAnnouncementPartial', {
          value1: succeededKeys.size,
          value2: failedKeys.length,
        }),
      );
      queueMicrotask(() => {
        checkboxRefs.current.get(failedKeys[0]!)?.focus();
      });
    } else {
      setBulkAnnouncement(
        translate('schedules.bulkAnnouncementDone', { count: succeededKeys.size }),
      );
      exitSelection(true);
    }
    setBulkBusy(false);
  }, [bulkBusy, exitSelection, pins, refreshDeviceAndNotify]);

  const devices: ScheduleDevice[] = (loads ?? []).map(load => load.device);
  const manyDevices = devices.length > 1;
  const hasOnlineDevice = devices.some(device => device.online);
  const initialLoading = loads === null && !error;
  const allLoadedEmpty = Boolean(loads && loads.length && fullView.total === 0 && loads.every(load => load.status === 'ok'));
  const threadGroup = threadScoped ? (filtered.groups[0] ?? view.groups[0] ?? null) : null;
  const threadRows = useMemo(
    () => (threadScoped
      ? [
          ...filtered.pinned.filter((row): row is ScheduleRow => !isMissingPin(row)),
          ...filtered.groups.flatMap(group => group.rows),
        ]
      : []),
    [threadScoped, filtered],
  );
  const threadEmptyWithOthers = Boolean(
    threadScoped && !initialLoading && (threadView?.total ?? 0) === 0 && fullView.total > 0 && threadGroup?.load.status === 'ok',
  );
  const pageRef = useRef<HTMLDivElement>(null);
  const revealed = useRef<typeof deliveryTarget>(null);
  useEffect(() => {
    if (!deliveryTarget) return;
    revealed.current = null;
    setScope('thread'); setFilter('all'); setSearch('');
  }, [deliveryTarget]);
  useEffect(() => {
    if (!deliveryTarget || !threadScoped || revealed.current === deliveryTarget) return;
    const row = threadRows.find(entry => entry.automation.id === deliveryTarget.path);
    if (!row) return;
    revealed.current = deliveryTarget;
    setExpandedKey(row.key);
    Array.from(pageRef.current?.querySelectorAll<HTMLElement>('[data-schedule-id]') ?? [])
      .find(entry => entry.dataset.scheduleId === row.automation.id)?.scrollIntoView?.({block:'nearest'});
  }, [threadRows, threadScoped, deliveryTarget]);
  const hideSingleLocalHeading = !relay && devices.length <= 1;

  const segments: Array<{ id: ScheduleFilter; label: string; count: number }> = [
    { id: 'all', label: translate('schedules.filterAll'), count: counts.all },
    ...(counts.enabled > 0 ? [{ id: 'enabled' as const, label: translate('schedules.filterEnabled'), count: counts.enabled }] : []),
    ...(counts.paused > 0 ? [{ id: 'paused' as const, label: translate('schedules.filterPaused'), count: counts.paused }] : []),
    ...(counts.attention > 0 ? [{ id: 'attention' as const, label: translate('schedules.filterAttention'), count: counts.attention }] : []),
  ];

  const pinScopeText = translate(pins.scope === 'account' ? 'schedules.pinScopeAccount' : 'schedules.pinScopeBrowser');
  const toggleRow = (key: string) => setExpandedKey(current => (current === key ? null : key));

  const buildSectionSelectAll = (rows: ScheduleRow[], label: string): SectionSelectAll => {
    const keys = rows.filter(isRowSelectable).map(row => row.key);
    const chosen = keys.filter(key => selectedKeys.has(key)).length;
    return {
      checked: keys.length > 0 && chosen === keys.length,
      indeterminate: chosen > 0 && chosen < keys.length,
      disabled: keys.length === 0 || bulkBusy,
      label,
      onToggle: () => toggleGroupKeys(keys),
    };
  };

  const pinnedRealRows = filtered.pinned.filter((row): row is ScheduleRow => !isMissingPin(row));
  const pinnedSelectAll = buildSectionSelectAll(pinnedRealRows, translate('schedules.selectAllOnDevice', { value1: translate('schedules.pinned') }));
  const threadSelectAll = buildSectionSelectAll(threadRows, translate('schedules.scopeThisThread'));
  const showSuggestionBar = !selecting && (orphans.length > 0 || (activeFilter === 'attention' && visibleSelectable.length > 0));
  // Empty states render their own centered primary New button; keep a single primary CTA on screen (G2-13).
  const emptyCardHasNew = allLoadedEmpty || threadEmptyWithOthers;

  return (
    <div
      ref={pageRef}
      className={dock ? 'schedules-page is-dock' : 'schedules-page'}
      data-testid="schedules-page"
      data-dock={dock || undefined}
      data-scope={hasThreadScope ? scope : undefined}
      data-selecting={selecting || undefined}
      onKeyDown={event => {
        // Inside the thread dock, Escape exits selection mode before closing the dock (UI §4).
        if (event.key !== 'Escape' || !selecting || bulkBusy) return;
        if (hasOpenOverlay()) return;
        if (document.activeElement?.classList.contains('schedules-search-input') && search) return;
        event.preventDefault();
        event.stopPropagation();
        exitSelection(true);
      }}
    >
      <span className="sr-only" role="status" aria-live="polite">{bulkAnnouncement}</span>
      {hasThreadScope ? (
        <div className="schedules-dock-top">
          <div
            className="product-segmented is-compact schedules-scope"
            role="group"
            aria-label={translate('schedules.scopeLabel')}
            data-testid="schedules-scope"
          >
            <button
              type="button"
              className="product-segment"
              aria-pressed={scope === 'thread'}
              data-scope-option="thread"
              onClick={() => setScope('thread')}
            >
              <span>{translate('schedules.scopeThisThread')}</span>
              {loads !== null ? (
                <span className={`schedules-filter-count${(threadCounts?.attention ?? 0) > 0 ? ' is-attention' : ''}`}>
                  {threadView?.total ?? 0}
                </span>
              ) : null}
            </button>
            <button
              type="button"
              className="product-segment"
              aria-pressed={scope === 'all'}
              data-scope-option="all"
              onClick={() => setScope('all')}
            >
              <span>{translate(relay ? 'schedules.scopeAllDevices' : 'schedules.scopeAllLocal')}</span>
              {loads !== null ? (
                <span className={`schedules-filter-count${scope === 'thread' && otherAttention > 0 ? ' is-attention' : ''}`}>
                  {fullView.total}
                </span>
              ) : null}
            </button>
          </div>
          <div className="schedules-toolbar-right">
            {!filtered.pinned.length && pins.error ? <ErrorMark message={pins.error} /> : null}
            {anySelectableInView ? (
              <button
                ref={selectButtonRef}
                type="button"
                className="relay-button-secondary schedules-select-btn"
                aria-pressed={selecting}
                data-testid="schedules-select-toggle"
                disabled={bulkBusy}
                onClick={() => {
                  if (selecting) exitSelection(false);
                  else {
                    setSelecting(true);
                    setExpandedKey(null);
                    setBulkErrors({});
                  }
                }}
              >
                <CheckSquare size={14} aria-hidden="true" />
                <span>{translate(selecting ? 'schedules.exitSelect' : 'schedules.select')}</span>
              </button>
            ) : null}
            <button
              type="button"
              className="schedule-icon-button schedules-refresh-button"
              aria-label={translate('schedules.refresh')}
              title={translate('schedules.refresh')}
              onClick={() => void refresh()}
            >
              <RefreshCw aria-hidden="true" />
            </button>
            {!emptyCardHasNew ? (
              <button
                ref={newButtonRef}
                type="button"
                className="relay-button-primary schedules-new-btn inline-flex items-center gap-1.5 text-sm"
                disabled={!hasOnlineDevice}
                onClick={() => setDialog({ duplicate: null })}
              >
                <CalendarPlus aria-hidden="true" className="h-4 w-4" />
                <span>{translate('schedules.new')}</span>
              </button>
            ) : null}
          </div>
        </div>
      ) : null}

      {(!hasThreadScope || view.total > 0) ? (
        <div className="schedules-toolbar">
          <div className="schedules-toolbar-left">
            {view.total > 0 ? (
              <div className="product-segmented is-compact schedules-filter" role="group" aria-label={translate('schedules.filterLabel')}>
                {segments.map(item => (
                  <button
                    key={item.id}
                    type="button"
                    className="product-segment"
                    aria-pressed={activeFilter === item.id}
                    data-filter={item.id}
                    onClick={() => setFilter(item.id)}
                  >
                    <span>{item.label}</span>
                    <span className={`schedules-filter-count${item.id === 'attention' ? ' is-attention' : ''}`}>{item.count}</span>
                  </button>
                ))}
              </div>
            ) : null}
            {view.total > 5 ? (
              <div className="schedules-search">
                <Search size={14} className="schedules-search-icon" aria-hidden="true" />
                <input
                  type="search"
                  className="relay-input schedules-search-input"
                  value={search}
                  aria-label={translate('schedules.searchLabel')}
                  placeholder={translate('schedules.searchPlaceholder')}
                  onChange={event => setSearch(event.target.value)}
                  onKeyDown={event => {
                    if (event.key === 'Escape' && search) {
                      event.stopPropagation();
                      setSearch('');
                    }
                  }}
                />
                {search ? (
                  <button
                    type="button"
                    className="schedules-search-clear"
                    aria-label={translate('schedules.clearSearch')}
                    title={translate('schedules.clearSearch')}
                    onClick={() => setSearch('')}
                  >
                    <X size={14} aria-hidden="true" />
                  </button>
                ) : null}
              </div>
            ) : null}
          </div>
          {!hasThreadScope ? (
            <div className="schedules-toolbar-right">
              {!filtered.pinned.length && pins.error ? <ErrorMark message={pins.error} /> : null}
              {anySelectableInView ? (
                <button
                  ref={selectButtonRef}
                  type="button"
                  className="relay-button-secondary schedules-select-btn"
                  aria-pressed={selecting}
                  data-testid="schedules-select-toggle"
                  disabled={bulkBusy}
                  onClick={() => {
                    if (selecting) exitSelection(false);
                    else {
                      setSelecting(true);
                      setExpandedKey(null);
                      setBulkErrors({});
                    }
                  }}
                >
                  <CheckSquare size={15} aria-hidden="true" />
                  <span>{translate(selecting ? 'schedules.exitSelect' : 'schedules.select')}</span>
                </button>
              ) : null}
              <button
                type="button"
                className="schedule-icon-button schedules-refresh-button"
                aria-label={translate('schedules.refresh')}
                title={translate('schedules.refresh')}
                onClick={() => void refresh()}
              >
                <RefreshCw aria-hidden="true" />
              </button>
              {!emptyCardHasNew ? (
                <button
                  ref={newButtonRef}
                  type="button"
                  className="relay-button-primary inline-flex min-h-10 items-center gap-2 px-4 text-sm"
                  disabled={!hasOnlineDevice}
                  onClick={() => setDialog({ duplicate: null })}
                >
                  <CalendarPlus aria-hidden="true" className="h-4 w-4" />
                  {translate('schedules.new')}
                </button>
              ) : null}
            </div>
          ) : null}
        </div>
      ) : null}

      {showSuggestionBar ? (
        <div className="schedules-orphan-banner" data-testid="schedules-orphan-banner">
          {orphans.length > 0 ? (
            <div className="schedules-orphan-banner-copy">
              <AlertTriangle size={15} aria-hidden="true" className="schedules-orphan-banner-icon" />
              <span>{translate('schedules.orphanBanner', { count: orphans.length })}</span>
            </div>
          ) : (
            <div className="schedules-orphan-banner-copy">
              <AlertTriangle size={15} aria-hidden="true" className="schedules-orphan-banner-icon" />
              <span>{translate('schedules.filterAttention')} · {visibleSelectable.length}</span>
            </div>
          )}
          <div className="schedules-orphan-banner-actions">
            {activeFilter === 'attention' && visibleSelectable.length > 0 ? (
              <button
                type="button"
                className="relay-button-secondary schedules-banner-btn"
                data-testid="schedules-attention-select-all"
                disabled={bulkBusy}
                onClick={() => {
                  setSelecting(true);
                  setExpandedKey(null);
                  setBulkErrors({});
                  setSelectedKeys(new Set(visibleSelectableKeys));
                }}
              >
                {translate('schedules.selectAll')}
              </button>
            ) : null}
            {orphans.length > 0 ? (
              <button
                type="button"
                className="schedules-bulk-cancel schedules-banner-btn"
                data-testid="schedules-orphan-cancel-all"
                disabled={bulkBusy}
                onClick={() => void runBulkOperation('cancel', orphans)}
              >
                {translate('schedules.orphanCancelAll')}
              </button>
            ) : null}
          </div>
        </div>
      ) : null}

      {!loads && error ? (
        <div className="schedules-section-note">
          {translate('schedules.deviceFailed')}
          <ErrorMark message={error} onRetry={() => void refresh()} />
        </div>
      ) : null}

      {initialLoading ? <SkeletonRows count={3} /> : null}

      {loads && !loads.length ? (
        <div className="schedules-empty">
          <span className="schedules-empty-icon" aria-hidden="true"><CalendarClock size={22} /></span>
          <strong>{translate('schedules.noDevices')}</strong>
        </div>
      ) : null}

      {allLoadedEmpty ? (
        <div className="schedules-empty" data-testid="schedules-empty">
          <span className="schedules-empty-icon" aria-hidden="true"><CalendarClock size={22} /></span>
          <strong>{translate('schedules.empty')}</strong>
          <p>{translate('schedules.emptyHint')}</p>
          <button
            ref={newButtonRef}
            type="button"
            className="relay-button-primary inline-flex min-h-10 items-center gap-2 px-4 text-sm"
            disabled={!hasOnlineDevice}
            onClick={() => setDialog({ duplicate: null })}
          >
            <CalendarPlus aria-hidden="true" className="h-4 w-4" />
            {translate('schedules.new')}
          </button>
        </div>
      ) : null}

      {threadEmptyWithOthers ? (
        <div className="schedules-empty" data-testid="schedules-thread-empty">
          <span className="schedules-empty-icon" aria-hidden="true"><CalendarClock size={22} /></span>
          <strong>{translate('schedules.threadEmpty')}</strong>
          <p>{translate(relay ? 'schedules.threadEmptyHint' : 'schedules.threadEmptyHintLocal', { count: fullView.total })}</p>
          <div className="schedules-empty-actions">
            <button
              ref={newButtonRef}
              type="button"
              className="relay-button-primary schedules-new-btn inline-flex items-center gap-1.5 text-sm"
              disabled={!hasOnlineDevice}
              onClick={() => setDialog({ duplicate: null })}
            >
              <CalendarPlus aria-hidden="true" className="h-4 w-4" />
              <span>{translate('schedules.new')}</span>
            </button>
            <button
              type="button"
              className="relay-button-secondary schedules-empty-secondary"
              data-testid="schedules-view-all"
              onClick={() => setScope('all')}
            >
              {translate(relay ? 'schedules.viewAllDevices' : 'schedules.viewAllLocal', { count: fullView.total })}
            </button>
          </div>
        </div>
      ) : null}

      {filtered.filtering && filtered.matchedCount === 0 ? (
        <div className="schedules-empty" data-testid="schedules-no-match">
          <span className="schedules-empty-icon" aria-hidden="true"><Search size={20} /></span>
          <strong>{translate('schedules.noMatch')}</strong>
          <button
            type="button"
            className="relay-button-secondary min-h-9 px-3.5 text-sm"
            onClick={() => { setFilter('all'); setSearch(''); }}
          >
            {translate('schedules.clearFilter')}
          </button>
        </div>
      ) : null}

      {threadScoped ? (
        threadGroup ? (
          <section className="schedules-section" aria-label={translate('schedules.scopeThisThread')} data-testid="schedules-thread-list">
            {(() => {
              const note = groupNote(threadGroup);
              return note && !(threadGroup.load.status === 'loading' && !threadRows.length) ? (
                <p className="schedules-section-note">
                  {note}
                  {threadGroup.load.status === 'failed' && threadGroup.load.error
                    ? <ErrorMark message={threadGroup.load.error} onRetry={() => void refreshDeviceAndNotify(threadGroup.device.key)} />
                    : null}
                </p>
              ) : null;
            })()}
            {threadGroup.load.status === 'loading' && !threadRows.length ? (
              <SkeletonRows count={3} />
            ) : threadRows.length > 0 ? (
              <ScheduleListShell selecting={selecting} selectAll={threadSelectAll}>
                {threadRows.map(row => (
                  <ScheduleRowView
                    key={row.key}
                    row={row}
                    showDevice={false}
                    hideThread={true}
                    pins={pins}
                    nowMs={nowMs}
                    refreshTick={refreshTick}
                    expanded={expandedKey === row.key}
                    selecting={selecting}
                    selected={selectedKeys.has(row.key)}
                    bulkError={bulkErrors[row.key] ?? null}
                    onSelectClick={handleSelectClick}
                    onLongPressSelect={handleLongPressSelect}
                    onClearBulkError={clearBulkError}
                    onToggleExpand={() => toggleRow(row.key)}
                    onDuplicate={target => setDialog({ duplicate: target })}
                    onChanged={refreshDeviceAndNotify}
                    registerCheckbox={registerCheckbox}
                  />
                ))}
              </ScheduleListShell>
            ) : null}
          </section>
        ) : null
      ) : (
        <>
          {filtered.pinned.length > 0 ? (
            <section className="schedules-section" aria-labelledby="schedules-pinned">
              <h2 id="schedules-pinned" className="schedules-section-head">
                <Pin size={14} aria-hidden="true" />
                <span>{translate('schedules.pinned')}</span>
                <ScheduleInfoMark text={pinScopeText} label={translate('schedules.pinScopeInfo')} />
                {pins.error ? <ErrorMark message={pins.error} /> : null}
                {selecting && !pinnedSelectAll.disabled ? (
                  <button
                    type="button"
                    className="schedules-section-select-btn"
                    onClick={pinnedSelectAll.onToggle}
                  >
                    {translate(pinnedSelectAll.checked ? 'schedules.deselectAll' : 'schedules.selectAll')}
                  </button>
                ) : null}
              </h2>
              <ScheduleListShell testId="schedules-pinned" selecting={selecting} selectAll={pinnedSelectAll}>
                {filtered.pinned.map(row => isMissingPin(row)
                  ? <MissingPinRow key={row.key} row={row} pins={pins} selecting={selecting} />
                  : (
                    <ScheduleRowView
                      key={row.key}
                      row={row}
                      showDevice={manyDevices}
                      pins={pins}
                      nowMs={nowMs}
                      refreshTick={refreshTick}
                      expanded={expandedKey === row.key}
                      selecting={selecting}
                      selected={selectedKeys.has(row.key)}
                      bulkError={bulkErrors[row.key] ?? null}
                      onSelectClick={handleSelectClick}
                      onLongPressSelect={handleLongPressSelect}
                      onClearBulkError={clearBulkError}
                      onToggleExpand={() => toggleRow(row.key)}
                      onDuplicate={target => setDialog({ duplicate: target })}
                      onChanged={refreshDeviceAndNotify}
                      registerCheckbox={registerCheckbox}
                    />
                  ))}
              </ScheduleListShell>
            </section>
          ) : null}

          {filtered.groups.map(group => {
            const note = groupNote(group);
            const count = group.rows.length + group.pinnedCount;
            // Every device keeps its section, even with nothing to list (an offline device never disappears).
            if (view.total === 0 && group.load.status === 'ok' && !note) return null;
            // Local mode has one device: omit the redundant "This device · N schedules" heading.
            const showHeading = !hideSingleLocalHeading;
            const headingId = `schedules-device-${group.device.key}`;
            const groupSelectAll = buildSectionSelectAll(
              group.rows,
              translate('schedules.selectAllOnDevice', { value1: group.device.name }),
            );
            return (
              <section
                key={group.device.key}
                className="schedules-section"
                aria-labelledby={showHeading ? headingId : undefined}
                aria-label={showHeading ? undefined : group.device.name}
                data-device={group.device.key}
              >
                {showHeading ? (
                  <h2 id={headingId} className="schedules-section-head">
                    <span>{group.device.name}</span>
                    {relay ? <DeviceStateMark state={group.device.online ? 'online' : 'offline'} /> : null}
                    {group.load.status === 'ok' || group.cachedAt
                      ? <span className="schedules-count">{translate('schedules.count', { count })}</span>
                      : null}
                    {selecting && group.rows.length > 0 && !groupSelectAll.disabled ? (
                      <button
                        type="button"
                        className="schedules-section-select-btn"
                        onClick={groupSelectAll.onToggle}
                      >
                        {translate(groupSelectAll.checked ? 'schedules.deselectAll' : 'schedules.selectAll')}
                      </button>
                    ) : null}
                  </h2>
                ) : null}
                {note && !(group.load.status === 'loading' && !group.rows.length) ? (
                  <p className="schedules-section-note">
                    {note}
                    {group.load.status === 'failed' && group.load.error
                      ? <ErrorMark message={group.load.error} onRetry={() => void refreshDeviceAndNotify(group.device.key)} />
                      : null}
                  </p>
                ) : null}
                {group.load.status === 'loading' && !group.rows.length ? (
                  <SkeletonRows count={3} />
                ) : group.rows.length > 0 ? (
                  <ScheduleListShell selecting={selecting} selectAll={groupSelectAll}>
                    {group.rows.map(row => (
                      <ScheduleRowView
                        key={row.key}
                        row={row}
                        showDevice={false}
                        pins={pins}
                        nowMs={nowMs}
                        refreshTick={refreshTick}
                        expanded={expandedKey === row.key}
                        selecting={selecting}
                        selected={selectedKeys.has(row.key)}
                        bulkError={bulkErrors[row.key] ?? null}
                        onSelectClick={handleSelectClick}
                        onLongPressSelect={handleLongPressSelect}
                        onClearBulkError={clearBulkError}
                        onToggleExpand={() => toggleRow(row.key)}
                        onDuplicate={target => setDialog({ duplicate: target })}
                        onChanged={refreshDeviceAndNotify}
                        registerCheckbox={registerCheckbox}
                      />
                    ))}
                  </ScheduleListShell>
                ) : group.load.status === 'ok' && !group.pinnedCount && !filtered.filtering ? (
                  <p className="schedules-section-note">{translate('schedules.deviceEmpty')}</p>
                ) : null}
              </section>
            );
          })}
        </>
      )}

      {selecting ? (
        <div
          className="schedules-bulk-bar"
          role="toolbar"
          aria-label={translate('schedules.bulkToolbarLabel')}
          data-testid="schedules-bulk-bar"
        >
          <div className="schedules-bulk-left">
            <span className="schedules-bulk-count" aria-live="polite" data-testid="schedules-selected-count">
              {translate('schedules.selectedCount', { count: selectedRows.length })}
            </span>
            <button
              type="button"
              className="relay-button-secondary schedules-bulk-btn"
              disabled={visibleSelectable.length === 0 || bulkBusy}
              onClick={toggleSelectAllVisible}
            >
              {translate(allVisibleSelected ? 'schedules.deselectAll' : 'schedules.selectAll')}
            </button>
          </div>
          <div className="schedules-bulk-actions">
            <button
              type="button"
              className="relay-button-secondary schedules-bulk-btn"
              disabled={bulkBusy || !canBulkPause}
              title={!canBulkPause && selectedRows.length > 0 ? translate('schedules.bulkNoEnabledToPause') : undefined}
              onClick={() => void runBulkOperation('pause', selectedRows)}
            >
              <Pause size={14} aria-hidden="true" />
              <span>{translate('schedules.bulkPause')}</span>
            </button>
            <button
              type="button"
              className="relay-button-secondary schedules-bulk-btn"
              disabled={bulkBusy || !canBulkResume}
              title={!canBulkResume && selectedRows.length > 0 ? translate('schedules.bulkNoResumable') : undefined}
              onClick={() => void runBulkOperation('resume', selectedRows)}
            >
              <Play size={14} aria-hidden="true" />
              <span>{translate('schedules.bulkResume')}</span>
            </button>
            <button
              type="button"
              className="schedules-bulk-cancel schedules-bulk-btn"
              disabled={bulkBusy || selectedRows.length === 0}
              onClick={() => void runBulkOperation('cancel', selectedRows)}
            >
              <Trash2 size={14} aria-hidden="true" />
              <span>{translate('schedules.bulkCancel')}</span>
            </button>
          </div>
          <button
            type="button"
            className="relay-button-secondary schedules-bulk-btn schedules-bulk-exit"
            disabled={bulkBusy}
            onClick={() => exitSelection(true)}
          >
            <X size={14} aria-hidden="true" />
            <span>{translate('schedules.exitSelect')}</span>
          </button>
        </div>
      ) : null}

      {dialog ? (
        <ScheduleCreateDialog
          devices={devices}
          initialDeviceKey={hasThreadScope ? targetDeviceKey : undefined}
          initialThreadId={hasThreadScope ? contextThreadId : undefined}
          duplicateFrom={dialog.duplicate}
          onClose={() => setDialog(null)}
          onCreated={(device, id, pin) => {
            setDialog(null);
            // Pin once the device lists it: a pin its device does not list is dropped as cancelled.
            void refreshDeviceAndNotify(device.key).then(() => { if (pin) void pins.add({ deviceId: device.key, automationId: id }); });
          }}
        />
      ) : null}
    </div>
  );
}

function DesktopSchedulesPage() {
  const deviceId = useDesktopSelector(index => index.devices.find(device => device.connected)?.id ?? index.devices[0]?.id ?? null);
  return (
    <WorkspacesFrame deviceId={deviceId} sharedOnly={false}>
      <div className="desktop-workspaces-content" data-page="schedules">
        <h1 className="text-xl font-semibold">{translate('schedules.title')}</h1>
        <p className="my-5 text-sm text-[var(--theme-fg-muted)]">{translate('schedules.subtitle')}</p>
        <SchedulesContent />
      </div>
    </WorkspacesFrame>
  );
}

/** Every automation across the account's devices (issue #192, docs/unified-hooks.md "Schedules view"). */
export function SchedulesPage() {
  useI18n();
  const desktop = useDesktopWorkspaceLayout();
  if (desktop) return <DesktopSchedulesPage />;
  const relay = relayModeActive();
  return (
    <div className="product-page !max-w-5xl" data-page="schedules">
      <ProductHeader title={translate('schedules.title')} {...(relay ? { backHref: devicesHref(), backLabel: translate('auth.devices') } : {})} />
      <p className="my-5 text-sm text-[var(--theme-fg-muted)]">{translate(relay ? 'schedules.subtitle' : 'schedules.subtitleLocal')}</p>
      <SchedulesContent />
    </div>
  );
}
