/**
 * The account Schedules view's model (issue #192): which devices answered,
 * what each holds, pinned rows first, filtering/search, relative times, and
 * friendly rule <-> trigger conversion. Pure, so the page and its tests share it.
 */
import type {
  AutomationBatchItemResultDto,
  AutomationDefinition,
  AutomationRunDto,
  AutomationTrigger,
  DeviceAutomationDto,
} from '@pockymoe/shared';
import { displayThreadTitle } from '@pockymoe/thread-ui';
import { translate, getLocale, type TranslationKey } from '@pockymoe/thread-ui/i18n';

/** A device the view reads. `id` null is this Supervisor (local mode). */
export interface ScheduleDevice {
  id: string | null;
  /** Pin and cache key: the relay device id, or `local`. */
  key: string;
  name: string;
  online: boolean;
}

/** What one device answered. */
export type DeviceLoad =
  | { status: 'loading'; device: ScheduleDevice; cached: CachedDevice | null }
  | { status: 'ok'; device: ScheduleDevice; automations: DeviceAutomationDto[] }
  | { status: 'offline' | 'failed' | 'unsupported'; device: ScheduleDevice; cached: CachedDevice | null; error?: string };

/** The last list a device answered, kept for when it is offline. */
export interface CachedDevice {
  at: string;
  automations: DeviceAutomationDto[];
}

export interface PinnedSchedule {
  deviceId: string;
  automationId: string;
}

export interface ScheduleRow {
  key: string;
  device: ScheduleDevice;
  automation: DeviceAutomationDto;
  pinned: boolean;
  /** From the cache of a device that cannot be reached: shown, not actionable. */
  stale: boolean;
}

/** A pin whose device cannot say what it is now. */
export interface MissingPin {
  key: string;
  device: ScheduleDevice | null;
  pin: PinnedSchedule;
}

export interface DeviceGroup {
  device: ScheduleDevice;
  load: DeviceLoad;
  rows: ScheduleRow[];
  /** Rows of this device that are in the pinned section instead. */
  pinnedCount: number;
  cachedAt: string | null;
}

export interface ScheduleView {
  pinned: (ScheduleRow | MissingPin)[];
  groups: DeviceGroup[];
  /** Pins of automations an answering device no longer lists (cancelled elsewhere). */
  stalePins: PinnedSchedule[];
  total: number;
}

export type ScheduleFilter = 'all' | 'enabled' | 'paused' | 'attention';

export interface ScheduleCounts {
  all: number;
  enabled: number;
  paused: number;
  attention: number;
}

export interface FilteredScheduleView {
  pinned: (ScheduleRow | MissingPin)[];
  groups: DeviceGroup[];
  matchedCount: number;
  filtering: boolean;
}

export type ScheduleRuleKind = 'daily' | 'weekly' | 'interval' | 'at' | 'cron';

export interface ScheduleForm {
  name: string;
  action: 'prompt' | 'notifyInbox';
  text: string;
  subject: string;
  trigger: ScheduleRuleKind;
  /** `HH:MM` 24-hour time for `daily` and `weekly`. */
  time: string;
  /** Mon–Fri only when `trigger === 'daily'`. */
  weekdaysOnly: boolean;
  /** Selected weekdays (0=Sun..6=Sat) when `trigger === 'weekly'`. */
  weekdays: number[];
  every: string;
  unit: 'minutes' | 'hours' | 'days';
  /** `datetime-local` value, read in the browser's zone. */
  at: string;
  expression: string;
  timeZone: string;
}

export const pinKey = (deviceKey: string, automationId: string) => `${deviceKey}\u0000${automationId}`;
export const isMissingPin = (row: ScheduleRow | MissingPin): row is MissingPin => !('automation' in row);

function automationsOf(load: DeviceLoad): { automations: DeviceAutomationDto[]; stale: boolean; cachedAt: string | null } {
  if (load.status === 'ok') return { automations: load.automations, stale: false, cachedAt: null };
  return load.cached ? { automations: load.cached.automations, stale: true, cachedAt: load.cached.at } : { automations: [], stale: true, cachedAt: null };
}

function rowRank(row: ScheduleRow): number {
  if (row.stale || !row.automation.thread) return 2;
  return row.automation.state === 'enabled' ? 0 : 1;
}

/** Within a device: enabled by next run ascending, then paused, then unavailable. */
function byNextRun(a: ScheduleRow, b: ScheduleRow) {
  const rankDiff = rowRank(a) - rowRank(b);
  if (rankDiff) return rankDiff;
  const enabled = Number(b.automation.state === 'enabled') - Number(a.automation.state === 'enabled');
  if (enabled) return enabled;
  const an = a.automation.nextRunAt, bn = b.automation.nextRunAt;
  if (an && bn) return an < bn ? -1 : an > bn ? 1 : 0;
  return Number(Boolean(bn)) - Number(Boolean(an));
}

/**
 * Pinned rows first in pin order (from any device, also unreachable ones), then
 * every device in its own group, never dropping an offline device.
 */
export function buildScheduleView(loads: DeviceLoad[], pins: PinnedSchedule[]): ScheduleView {
  const pinned = new Map(pins.map((pin, index) => [pinKey(pin.deviceId, pin.automationId), index]));
  const found = new Map<string, ScheduleRow>();
  const answered = new Set<string>();
  const groups: DeviceGroup[] = loads.map(load => {
    const { automations, stale, cachedAt } = automationsOf(load);
    if (load.status === 'ok') answered.add(load.device.key);
    const rows: ScheduleRow[] = [];
    let pinnedCount = 0;
    for (const automation of automations) {
      const key = pinKey(load.device.key, automation.id);
      const row: ScheduleRow = { key, device: load.device, automation, pinned: pinned.has(key), stale };
      if (row.pinned) { found.set(key, row); pinnedCount += 1; } else rows.push(row);
    }
    rows.sort(byNextRun);
    return { device: load.device, load, rows, pinnedCount, cachedAt };
  });
  const devices = new Map(loads.map(load => [load.device.key, load.device]));
  const stalePins: PinnedSchedule[] = [];
  const pinnedRows: (ScheduleRow | MissingPin)[] = [];
  for (const pin of pins) {
    const key = pinKey(pin.deviceId, pin.automationId);
    const row = found.get(key);
    if (row) { pinnedRows.push(row); continue; }
    // The device answered without it: cancelled or removed elsewhere.
    if (answered.has(pin.deviceId)) { stalePins.push(pin); continue; }
    // A device that is no longer on the account keeps no pin either.
    const device = devices.get(pin.deviceId);
    if (!device) { if (loads.length && loads.every(load => load.status !== 'loading')) stalePins.push(pin); continue; }
    pinnedRows.push({ key, device, pin });
  }
  const total = groups.reduce((sum, group) => sum + group.rows.length + group.pinnedCount, 0);
  return { pinned: pinnedRows, groups, stalePins, total };
}

/** Paused with a reason, last run failed, or its thread is gone. */
export function needsAttention(row: ScheduleRow): boolean {
  const a = row.automation;
  if (!a.thread) return true;
  if (a.state === 'paused' && Boolean(pauseReason(a.error))) return true;
  return failedRun(a.lastRun);
}

/** Scope device loads down to one thread (for the thread dock's "This thread" view). */
export function scopeLoadsToThread(loads: DeviceLoad[], deviceKey: string, threadId: string): DeviceLoad[] {
  const matches = (a: DeviceAutomationDto) => a.threadId === threadId || a.thread?.id === threadId;
  return loads
    .filter(load => load.device.key === deviceKey)
    .map(load => {
      if (load.status === 'ok') return { ...load, automations: load.automations.filter(matches) };
      if (load.cached) return { ...load, cached: { ...load.cached, automations: load.cached.automations.filter(matches) } };
      return load;
    });
}

/** Attention mark for a device's schedules: failed run ('failed') beats paused-with-reason / orphan ('waiting'). */
export function schedulesAttentionStatus(automations: DeviceAutomationDto[]): 'failed' | 'waiting' | undefined {
  let waiting = false;
  for (const a of automations) {
    if (a.state === 'cancelled') continue;
    if (failedRun(a.lastRun)) return 'failed';
    if (!a.thread || (a.state === 'paused' && Boolean(pauseReason(a.error)))) waiting = true;
  }
  return waiting ? 'waiting' : undefined;
}

export function matchesScheduleFilter(row: ScheduleRow, filter: ScheduleFilter): boolean {
  switch (filter) {
    case 'all': return true;
    case 'enabled': return !row.stale && Boolean(row.automation.thread) && row.automation.state === 'enabled';
    case 'paused': return !row.stale && row.automation.state === 'paused';
    case 'attention': return needsAttention(row);
  }
}

export function matchesScheduleSearch(row: ScheduleRow, query: string): boolean {
  const needle = query.trim().toLocaleLowerCase();
  if (!needle) return true;
  const a = row.automation;
  const trigger = a.definition.trigger;
  const haystack = [
    a.definition.name,
    a.thread?.title ?? '',
    displayThreadTitle(a.thread?.title) ?? '',
    a.thread?.workspaceLabel ?? '',
    describeTrigger(trigger),
    trigger.kind === 'cron' ? `${trigger.expression} ${trigger.timeZone}` : '',
  ].join('\n').toLocaleLowerCase();
  return haystack.includes(needle);
}

export function scheduleCounts(view: ScheduleView): ScheduleCounts {
  const rows: ScheduleRow[] = [
    ...view.pinned.filter((row): row is ScheduleRow => !isMissingPin(row)),
    ...view.groups.flatMap(group => group.rows),
  ];
  let enabled = 0, paused = 0, attention = 0;
  for (const row of rows) {
    if (matchesScheduleFilter(row, 'enabled')) enabled += 1;
    if (matchesScheduleFilter(row, 'paused')) paused += 1;
    if (needsAttention(row)) attention += 1;
  }
  return { all: rows.length, enabled, paused, attention };
}

export function filterScheduleView(view: ScheduleView, filter: ScheduleFilter, query: string): FilteredScheduleView {
  const trimmed = query.trim();
  const filtering = filter !== 'all' || trimmed.length > 0;
  if (!filtering) {
    return { pinned: view.pinned, groups: view.groups, matchedCount: view.total, filtering: false };
  }
  const pinned = view.pinned.filter(item => !isMissingPin(item) && matchesScheduleFilter(item, filter) && matchesScheduleSearch(item, trimmed));
  const groups: DeviceGroup[] = [];
  let matchedCount = pinned.length;
  for (const group of view.groups) {
    const rows = group.rows.filter(row => matchesScheduleFilter(row, filter) && matchesScheduleSearch(row, trimmed));
    matchedCount += rows.length;
    if (rows.length > 0) groups.push({ ...group, rows });
  }
  return { pinned, groups, matchedCount, filtering: true };
}

const KNOWN_AUTOMATION_ERROR_CODES = new Set([
  'targetUnavailable',
  'sourceUnavailable',
  'userStop',
  'invalidTrigger',
  'pluginSettingsDisabled',
  'pluginDisabled',
  'pluginDisabledOrUnavailable',
  'maxLateness',
  'maxLatenessOrMissedRun',
  'automationPaused',
  'queueRemoved',
  'threadDeleted',
  'threadClosed',
  'nativeConflict',
  'alreadyCancelled',
  'notFound',
  'resumeRefused',
]);

/** Translate any known device automation or run error code; pass human sentences through. */
export function automationErrorMessage(
  error: string | null | undefined,
  errorCode?: string | null,
): string | null {
  if (errorCode && KNOWN_AUTOMATION_ERROR_CODES.has(errorCode)) {
    return translate(`schedules.reason.${errorCode}` as TranslationKey);
  }
  if (!error) return null;
  const trimmed = error.trim();
  if (!trimmed) return null;
  if (KNOWN_AUTOMATION_ERROR_CODES.has(trimmed)) {
    return translate(`schedules.reason.${trimmed}` as TranslationKey);
  }
  const colon = trimmed.indexOf(':');
  if (colon > 0) {
    const prefix = trimmed.slice(0, colon).trim();
    if (KNOWN_AUTOMATION_ERROR_CODES.has(prefix)) {
      return translate(`schedules.reason.${prefix}` as TranslationKey);
    }
  }
  return trimmed;
}

/** A paused rule's reason in words; null when the owner paused it. */
export function pauseReason(error: string | null): string | null {
  return automationErrorMessage(error);
}

/** Whether a row belongs to an online, live-loaded device and can enter bulk selection. */
export function isRowSelectable(row: ScheduleRow): boolean {
  return !row.stale && row.device.online;
}

/** Whether a row's enable switch can pause or resume it. */
export function canToggleRow(row: ScheduleRow): boolean {
  if (row.stale || !row.device.online) return false;
  if (!row.automation.thread) return false;
  if (row.automation.thread.closed && row.automation.state !== 'enabled') return false;
  return true;
}

/** Whether a row can be cancelled (includes closed and deleted-thread rows on online devices). */
export function canCancelRow(row: ScheduleRow): boolean {
  return !row.stale && row.device.online;
}

/** Every live, selectable row across the view whose target thread no longer exists. */
export function deletedThreadRows(view: ScheduleView): ScheduleRow[] {
  const rows: ScheduleRow[] = [];
  for (const item of view.pinned) {
    if (!isMissingPin(item) && isRowSelectable(item) && !item.automation.thread) rows.push(item);
  }
  for (const group of view.groups) {
    for (const row of group.rows) {
      if (isRowSelectable(row) && !row.automation.thread) rows.push(row);
    }
  }
  return rows;
}

/** Visible selectable rows in visual order (pinned first, then each device section). */
export function visibleSelectableRows(filtered: FilteredScheduleView): ScheduleRow[] {
  const rows: ScheduleRow[] = [];
  for (const item of filtered.pinned) {
    if (!isMissingPin(item) && isRowSelectable(item)) rows.push(item);
  }
  for (const group of filtered.groups) {
    for (const row of group.rows) {
      if (isRowSelectable(row)) rows.push(row);
    }
  }
  return rows;
}

/** Inclusive range of row keys between `anchorKey` and `targetKey` in visual order. */
export function rangeSelectKeys(orderedKeys: string[], anchorKey: string | null, targetKey: string): string[] {
  const end = orderedKeys.indexOf(targetKey);
  if (end < 0) return [];
  if (!anchorKey) return [targetKey];
  const start = orderedKeys.indexOf(anchorKey);
  if (start < 0) return [targetKey];
  const lo = Math.min(start, end);
  const hi = Math.max(start, end);
  return orderedKeys.slice(lo, hi + 1);
}

/** Confirmation body describing how many schedules will be cancelled and on which devices. */
export function formatBulkCancelDescription(rows: ScheduleRow[]): string {
  const byDevice = new Map<string, { name: string; count: number }>();
  for (const row of rows) {
    const existing = byDevice.get(row.device.key);
    if (existing) existing.count += 1;
    else byDevice.set(row.device.key, { name: row.device.name, count: 1 });
  }
  const entries = [...byDevice.values()];
  if (entries.length <= 1) {
    const deviceName = entries[0]?.name ?? translate('schedules.thisDevice');
    return translate('schedules.bulkCancelBodyOneDevice', { count: rows.length, value1: deviceName });
  }
  const sep = getLocale() === 'zh-CN' ? '、' : ', ';
  const summary = entries
    .map(entry => translate('schedules.bulkDeviceCount', { value1: entry.name, count: entry.count }))
    .join(sep);
  return translate('schedules.bulkCancelBodyManyDevices', {
    value1: rows.length,
    value2: entries.length,
    value3: summary,
  });
}

/** Null when a batch item succeeded; otherwise the translated failure reason for its ErrorMark. */
export function batchItemFailureReason(
  op: 'cancel' | 'pause' | 'resume',
  item: AutomationBatchItemResultDto,
): string | null {
  if (op === 'cancel' && (item.status === 'cancelled' || item.status === 'alreadyCancelled' || item.status === 'notFound')) {
    return null;
  }
  if (op === 'pause' && (item.status === 'paused' || item.status === 'alreadyPaused')) {
    return null;
  }
  if (op === 'resume' && (item.status === 'resumed' || item.status === 'alreadyEnabled')) {
    return null;
  }
  const fallbackCode = item.errorCode ?? (KNOWN_AUTOMATION_ERROR_CODES.has(item.status) ? item.status : null);
  return automationErrorMessage(item.error, fallbackCode) ?? translate('schedules.actionFailed');
}

const pad = (n: number) => String(n).padStart(2, '0');
const DAY_NAMES = ['SUN', 'MON', 'TUE', 'WED', 'THU', 'FRI', 'SAT'];
const MON_FIRST_DAYS = [1, 2, 3, 4, 5, 6, 0] as const;

export function weekdayName(day: number, width: 'short' | 'long' | 'narrow' = 'short') {
  // 2023-01-01 was a Sunday.
  return new Intl.DateTimeFormat(getLocale(), { weekday: width, timeZone: 'UTC' }).format(new Date(Date.UTC(2023, 0, 1 + (day % 7))));
}

/** The seven weekday toggle chips, Monday through Sunday. */
export function weekdayChips(): Array<{ day: number; shortLabel: string; longLabel: string }> {
  const zh = getLocale() === 'zh-CN';
  return MON_FIRST_DAYS.map(day => ({
    day,
    shortLabel: zh ? weekdayName(day, 'narrow') : weekdayName(day, 'short'),
    longLabel: weekdayName(day, 'long'),
  }));
}

/** Toggle a day in a weekly selection, keeping at least one day chosen. */
export function toggleWeekday(days: number[], day: number): number[] {
  const set = new Set(days);
  if (set.has(day)) {
    if (set.size <= 1) return [...set].sort((a, b) => a - b);
    set.delete(day);
  } else {
    set.add(day);
  }
  return [...set].sort((a, b) => a - b);
}

function dayNumber(token: string): number | null {
  const upper = token.toUpperCase();
  const named = DAY_NAMES.indexOf(upper);
  if (named >= 0) return named;
  return /^[0-7]$/.test(token) ? Number(token) % 7 : null;
}
/** `1-5`, `MON,WED,FRI`, `SAT-SUN` → sorted weekday numbers, or null. */
function weekdays(field: string): number[] | null {
  const days = new Set<number>();
  for (const part of field.split(',')) {
    const [from, to, ...rest] = part.split('-');
    if (rest.length || from === undefined) return null;
    const a = dayNumber(from);
    const b = to === undefined ? a : dayNumber(to);
    if (a === null || b === null) return null;
    // SAT-SUN (6-0) wraps.
    for (let d = a; ; d = (d + 1) % 7) { days.add(d); if (d === b) break; }
  }
  return [...days].sort((x, y) => x - y);
}
const number = (field: string, max: number) => /^\d{1,2}$/.test(field) && Number(field) <= max ? Number(field) : null;

export interface CronDescription {
  text: string;
  /** True when the expression could not be turned into words and should be rendered in monospace. */
  isRawExpression: boolean;
}

/** Common cron shapes in words, flagging unparsed expressions so the UI can show them in monospace. */
export function describeCronParts(expression: string): CronDescription {
  const source = expression.trim();
  const lowered = source.toLowerCase();
  if (lowered === '@yearly' || lowered === '@annually') {
    return { text: translate('schedules.cronYearlyAt', { value1: '00:00' }), isRawExpression: false };
  }
  const alias: Record<string, string> = { '@hourly': '0 * * * *', '@daily': '0 0 * * *', '@weekly': '0 0 * * 0', '@monthly': '0 0 1 * *' };
  const fields = (alias[lowered] ?? source).split(/\s+/);
  const raw: CronDescription = { text: source, isRawExpression: true };
  if (fields.length !== 5) return raw;
  const [minute, hour, dom, month, dow] = fields as [string, string, string, string, string];
  if (month !== '*') return raw;
  if (dom === '*' && dow === '*') {
    if (minute === '*' && hour === '*') return { text: translate('schedules.cronEveryMinute'), isRawExpression: false };
    const step = /^\*\/(\d{1,2})$/.exec(minute);
    if (step && hour === '*') return { text: translate('schedules.cronEveryNMinutes', { value1: Number(step[1]) }), isRawExpression: false };
    const m = number(minute, 59);
    if (m === null) return raw;
    if (hour === '*') return { text: translate('schedules.cronHourlyAt', { value1: pad(m) }), isRawExpression: false };
    const hourStep = /^\*\/(\d{1,2})$/.exec(hour);
    if (hourStep) return { text: translate('schedules.cronEveryNHoursAt', { value1: Number(hourStep[1]), value2: pad(m) }), isRawExpression: false };
  }
  const m = number(minute, 59), h = number(hour, 23);
  if (m === null || h === null) return raw;
  const time = `${pad(h)}:${pad(m)}`;
  if (dom === '*' && dow === '*') return { text: translate('schedules.cronDailyAt', { value1: time }), isRawExpression: false };
  if (dom === '*') {
    const days = weekdays(dow);
    if (!days) return raw;
    if (days.join() === '1,2,3,4,5') return { text: translate('schedules.cronWeekdaysAt', { value1: time }), isRawExpression: false };
    if (days.length === 7) return { text: translate('schedules.cronDailyAt', { value1: time }), isRawExpression: false };
    const separator = getLocale() === 'zh-CN' ? '、' : ', ';
    return { text: translate('schedules.cronWeeklyAt', { value1: days.map(d => weekdayName(d)).join(separator), value2: time }), isRawExpression: false };
  }
  const d = number(dom, 31);
  if (dow === '*' && d !== null && d >= 1) return { text: translate('schedules.cronMonthlyAt', { value1: d, value2: time }), isRawExpression: false };
  return raw;
}

/** Common cron shapes in words; anything else is shown as the expression itself. */
export function describeCron(expression: string): string {
  const parts = describeCronParts(expression);
  return parts.isRawExpression ? translate('schedules.cronCustom', { value1: parts.text }) : parts.text;
}

/** Time trigger in words, with its zone for cron; event triggers by their kind. */
export function describeTrigger(trigger: AutomationTrigger, formatAt: (iso: string) => string = iso => formatInZone(iso)): string {
  switch (trigger.kind) {
    case 'interval': {
      const s = trigger.everySeconds;
      if (s === 60) return translate('automation.everyMinute');
      if (s === 3600) return translate('automation.everyHour');
      // Use "Every 24 hours" rather than "Every day" so an interval never reads like a daily cron missing its clock time.
      if (s === 86400) return translate('automation.hourly', { value1: 24 });
      if (s % 86400 === 0) return translate('schedules.everyNDays', { value1: s / 86400 });
      if (s % 3600 === 0) return translate('automation.hourly', { value1: s / 3600 });
      if (s % 60 === 0) return translate('automation.minutely', { value1: s / 60 });
      return translate('automation.intervalSummary', { value1: s });
    }
    case 'at':
      return translate('schedules.onceAt', { value1: formatAt(trigger.at) });
    case 'cron':
      return translate('schedules.inZone', { value1: describeCron(trigger.expression), value2: trigger.timeZone });
    case 'threadEnded':
      return translate('automation.threadEnded');
    default:
      return translate(`automation.${trigger.kind}` as TranslationKey);
  }
}

/** The zone a rule's times are read in: a cron rule's own, otherwise the browser's. */
export function triggerZone(trigger: AutomationTrigger): string | undefined {
  return trigger.kind === 'cron' ? trigger.timeZone : undefined;
}

function formatWithZone(date: Date, options: Intl.DateTimeFormatOptions, timeZone?: string): string {
  try {
    return new Intl.DateTimeFormat(getLocale(), timeZone ? { ...options, timeZone } : options).format(date);
  } catch {
    return new Intl.DateTimeFormat(getLocale(), options).format(date);
  }
}

export function formatInZone(iso: string, timeZone?: string): string {
  const date = new Date(iso);
  if (Number.isNaN(date.valueOf())) return iso;
  return formatWithZone(date, { weekday: 'short', month: 'short', day: 'numeric', hour: '2-digit', minute: '2-digit', hourCycle: 'h23' }, timeZone);
}

/** Short absolute date and time without weekday, adding year when different from `nowMs`. */
export function formatShortInZone(iso: string, timeZone?: string, nowMs = Date.now()): string {
  const date = new Date(iso);
  if (Number.isNaN(date.valueOf())) return iso;
  const sameYear = calendarParts(date, timeZone).year === calendarParts(new Date(nowMs), timeZone).year;
  return formatWithZone(
    date,
    { ...(sameYear ? {} : { year: 'numeric' }), month: 'short', day: 'numeric', hour: '2-digit', minute: '2-digit', hourCycle: 'h23' },
    timeZone,
  );
}

/** Date only, adding year when different from `nowMs`. */
export function formatDateInZone(iso: string, timeZone?: string, nowMs = Date.now()): string {
  const date = new Date(iso);
  if (Number.isNaN(date.valueOf())) return iso;
  const sameYear = calendarParts(date, timeZone).year === calendarParts(new Date(nowMs), timeZone).year;
  return formatWithZone(date, { ...(sameYear ? {} : { year: 'numeric' }), month: 'short', day: 'numeric' }, timeZone);
}

function calendarParts(date: Date, timeZone?: string): { year: number; month: number; day: number } {
  let parts: Intl.DateTimeFormatPart[];
  try {
    parts = new Intl.DateTimeFormat('en-CA', { year: 'numeric', month: '2-digit', day: '2-digit', ...(timeZone ? { timeZone } : {}) }).formatToParts(date);
  } catch {
    parts = new Intl.DateTimeFormat('en-CA', { year: 'numeric', month: '2-digit', day: '2-digit' }).formatToParts(date);
  }
  const get = (type: string) => Number(parts.find(part => part.type === type)?.value ?? 0);
  return { year: get('year'), month: get('month'), day: get('day') };
}

function calendarDayDiff(target: Date, now: Date, timeZone?: string): number {
  const a = calendarParts(target, timeZone);
  const b = calendarParts(now, timeZone);
  return Math.round((Date.UTC(a.year, a.month - 1, a.day) - Date.UTC(b.year, b.month - 1, b.day)) / 86_400_000);
}

/**
 * Relative next-run label: "23 分钟后", "明天 09:00", "周一 10:00", and beyond a
 * week the date in the rule's zone.
 */
export function formatNextRunRelative(iso: string, nowMs: number, timeZone?: string): string {
  const target = new Date(iso);
  if (Number.isNaN(target.valueOf())) return iso;
  const diffMs = target.getTime() - nowMs;
  if (diffMs <= 0) return translate('schedules.dueNow');
  if (diffMs < 60 * 60_000) {
    const mins = Math.max(1, Math.round(diffMs / 60_000));
    if (mins < 60) return translate('schedules.inMinutes', { count: mins });
  }
  if (diffMs < 6 * 60 * 60_000) {
    const totalMins = Math.round(diffMs / 60_000);
    const hours = Math.floor(totalMins / 60);
    const mins = totalMins % 60;
    if (mins === 0) return translate('schedules.inHours', { count: hours });
    return translate('schedules.inHoursMinutes', { value1: hours, value2: mins });
  }
  const dayDiff = calendarDayDiff(target, new Date(nowMs), timeZone);
  const time = formatWithZone(target, { hour: '2-digit', minute: '2-digit', hourCycle: 'h23' }, timeZone);
  if (dayDiff === 0) return translate('schedules.todayAt', { value1: time });
  if (dayDiff === 1) return translate('schedules.tomorrowAt', { value1: time });
  if (dayDiff >= 2 && dayDiff <= 6) {
    const weekday = formatWithZone(target, { weekday: 'short' }, timeZone);
    return `${weekday} ${time}`;
  }
  return formatShortInZone(iso, timeZone, nowMs);
}

/** Relative past-run label: "刚刚", "2 小时前", "3 天前", or the date beyond a week. */
export function formatPastRelative(iso: string, nowMs: number, timeZone?: string): string {
  const target = new Date(iso);
  if (Number.isNaN(target.valueOf())) return iso;
  const diffMs = nowMs - target.getTime();
  if (diffMs < 60_000) return translate('schedules.justNow');
  if (diffMs < 60 * 60_000) return translate('schedules.minutesAgo', { count: Math.max(1, Math.floor(diffMs / 60_000)) });
  if (diffMs < 24 * 60 * 60_000) return translate('schedules.hoursAgo', { count: Math.max(1, Math.floor(diffMs / 3_600_000)) });
  if (diffMs < 7 * 24 * 60 * 60_000) return translate('schedules.daysAgo', { count: Math.max(1, Math.floor(diffMs / 86_400_000)) });
  return formatDateInZone(iso, timeZone, nowMs);
}

/** The browser's IANA zone, the default of a new cron rule. */
export function browserTimeZone(): string {
  try { return Intl.DateTimeFormat().resolvedOptions().timeZone || 'UTC'; } catch { return 'UTC'; }
}

/** Every IANA zone the browser knows, with the default first when missing. */
export function timeZones(preferred: string): string[] {
  const supported = (Intl as unknown as { supportedValuesOf?: (key: string) => string[] }).supportedValuesOf;
  const zones = supported ? supported('timeZone') : [];
  const all = zones.includes('UTC') ? zones : [...zones, 'UTC'];
  return all.includes(preferred) ? all : [preferred, ...all];
}

export function runStateLabel(state: string): string {
  const known = ['due', 'queued', 'running', 'completed', 'failed', 'interrupted', 'timedOut', 'uncertain', 'conditionSkipped', 'loopSkipped', 'skipped', 'cancelled'];
  return known.includes(state) ? translate(`automation.${state}` as TranslationKey) : state;
}

export function lastRunWords(run: AutomationRunDto | null, formatAt: (iso: string) => string): string {
  if (!run) return translate('schedules.neverRun');
  return translate('schedules.lastRun', { value1: runStateLabel(run.state), value2: formatAt(run.completedAt ?? run.startedAt ?? run.scheduledAt) });
}

/** Run outcomes that read as a failure on the row. */
export const failedRun = (run: AutomationRunDto | null) => Boolean(run && ['failed', 'timedOut', 'uncertain', 'interrupted'].includes(run.state));

export const timeTrigger = (trigger: AutomationTrigger) => trigger.kind === 'interval' || trigger.kind === 'at' || trigger.kind === 'cron';

/** Only time schedules with prompt or inbox actions can be recreated in the New-schedule window. */
export function canDuplicateAutomation(automation: DeviceAutomationDto): boolean {
  const action = automation.definition.action.kind;
  return timeTrigger(automation.definition.trigger) && (action === 'prompt' || action === 'notifyInbox');
}

const UNIT_SECONDS = { minutes: 60, hours: 3600, days: 86400 } as const;

export const emptyScheduleForm = (zone = browserTimeZone()): ScheduleForm => ({
  name: '',
  action: 'prompt',
  text: '',
  subject: '',
  trigger: 'daily',
  time: '09:00',
  weekdaysOnly: false,
  weekdays: [1],
  every: '30',
  unit: 'minutes',
  at: '',
  expression: '0 9 * * *',
  timeZone: zone,
});

function parseTime(value: string): { hour: number; minute: number } | null {
  const match = /^(\d{1,2}):(\d{2})$/.exec(value.trim());
  if (!match) return null;
  const hour = Number(match[1]), minute = Number(match[2]);
  if (hour < 0 || hour > 23 || minute < 0 || minute > 59) return null;
  return { hour, minute };
}

/** Map the friendly form fields to the device's typed `AutomationTrigger`, or null while incomplete. */
export function triggerFromForm(form: ScheduleForm): AutomationTrigger | null {
  const zone = form.timeZone.trim();
  if (form.trigger === 'daily') {
    const parsed = parseTime(form.time);
    if (!parsed || !zone) return null;
    const expression = form.weekdaysOnly
      ? `${parsed.minute} ${parsed.hour} * * 1-5`
      : `${parsed.minute} ${parsed.hour} * * *`;
    return { kind: 'cron', expression, timeZone: zone };
  }
  if (form.trigger === 'weekly') {
    const parsed = parseTime(form.time);
    const days = [...new Set(form.weekdays.filter(d => Number.isInteger(d) && d >= 0 && d <= 6))].sort((a, b) => a - b);
    if (!parsed || !days.length || !zone) return null;
    return { kind: 'cron', expression: `${parsed.minute} ${parsed.hour} * * ${days.join(',')}`, timeZone: zone };
  }
  if (form.trigger === 'interval') {
    const every = Number(form.every);
    if (!Number.isInteger(every) || every < 1) return null;
    return { kind: 'interval', everySeconds: every * UNIT_SECONDS[form.unit] };
  }
  if (form.trigger === 'at') {
    const at = new Date(form.at);
    if (!form.at || Number.isNaN(at.valueOf())) return null;
    return { kind: 'at', at: at.toISOString() };
  }
  if (!form.expression.trim() || !zone) return null;
  return { kind: 'cron', expression: form.expression.trim(), timeZone: zone };
}

function toLocalDateTimeInput(iso: string): string {
  const d = new Date(iso);
  if (Number.isNaN(d.valueOf())) return '';
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}T${pad(d.getHours())}:${pad(d.getMinutes())}`;
}

/**
 * Reverse mapping: turn a saved `AutomationTrigger` back into friendly form
 * fields (`daily`, `weekly`, `interval`, `at`, or `cron`).
 */
export function formTriggerFromAutomation(trigger: AutomationTrigger): Pick<ScheduleForm, 'trigger' | 'time' | 'weekdaysOnly' | 'weekdays' | 'every' | 'unit' | 'at' | 'expression' | 'timeZone'> {
  const base = emptyScheduleForm();
  if (trigger.kind === 'interval') {
    const s = trigger.everySeconds;
    const [every, unit]: [number, ScheduleForm['unit']] =
      s % 86400 === 0 ? [Math.max(1, s / 86400), 'days']
        : s % 3600 === 0 ? [Math.max(1, s / 3600), 'hours']
          : [Math.max(1, Math.round(s / 60)), 'minutes'];
    return { ...base, trigger: 'interval', every: String(every), unit };
  }
  if (trigger.kind === 'at') {
    return { ...base, trigger: 'at', at: toLocalDateTimeInput(trigger.at) };
  }
  if (trigger.kind === 'cron') {
    const alias: Record<string, string> = { '@daily': '0 0 * * *', '@weekly': '0 0 * * 0' };
    const source = trigger.expression.trim();
    const fields = (alias[source.toLowerCase()] ?? source).split(/\s+/);
    if (fields.length === 5) {
      const [minute, hour, dom, month, dow] = fields as [string, string, string, string, string];
      const m = number(minute, 59), h = number(hour, 23);
      if (dom === '*' && month === '*' && m !== null && h !== null) {
        const time = `${pad(h)}:${pad(m)}`;
        if (dow === '*') {
          return { ...base, trigger: 'daily', time, weekdaysOnly: false, expression: source, timeZone: trigger.timeZone };
        }
        const days = weekdays(dow);
        if (days && days.length > 0) {
          if (days.length === 7) {
            return { ...base, trigger: 'daily', time, weekdaysOnly: false, expression: source, timeZone: trigger.timeZone };
          }
          if (days.join(',') === '1,2,3,4,5') {
            return { ...base, trigger: 'daily', time, weekdaysOnly: true, weekdays: [1, 2, 3, 4, 5], expression: source, timeZone: trigger.timeZone };
          }
          return { ...base, trigger: 'weekly', time, weekdays: days, expression: source, timeZone: trigger.timeZone };
        }
      }
    }
    return { ...base, trigger: 'cron', expression: source, timeZone: trigger.timeZone };
  }
  return base;
}

/** Prefill the new-schedule form when duplicating an existing automation. */
export function scheduleFormFromAutomation(automation: DeviceAutomationDto): ScheduleForm {
  const triggerFields = formTriggerFromAutomation(automation.definition.trigger);
  const action = automation.definition.action;
  const suffix = translate('schedules.copySuffix');
  const rawName = automation.definition.name.trim();
  const name = (rawName ? `${rawName} ${suffix}` : '').slice(0, 120);
  if (action.kind === 'notifyInbox') {
    return { ...triggerFields, name, action: 'notifyInbox', subject: action.subject, text: action.text };
  }
  return { ...triggerFields, name, action: 'prompt', subject: '', text: action.kind === 'prompt' ? action.text : '' };
}

/** Suggested placeholder name derived from the rule (and subject for inbox notices). */
export function suggestedScheduleName(form: ScheduleForm, trigger: AutomationTrigger | null): string {
  if (form.action === 'notifyInbox' && form.subject.trim()) return form.subject.trim().slice(0, 120);
  return trigger ? describeTrigger(trigger).slice(0, 120) : '';
}

/** The typed definition the existing create API validates, or null while incomplete. */
export function scheduleDefinition(form: ScheduleForm): AutomationDefinition | null {
  const trigger = triggerFromForm(form);
  if (!trigger) return null;
  const text = form.text.trim();
  const action: AutomationDefinition['action'] = form.action === 'prompt'
    ? { kind: 'prompt', text }
    : { kind: 'notifyInbox', subject: form.subject.trim(), text, messageKind: 'status' };
  if (form.action === 'prompt' ? !text : !form.subject.trim()) return null;
  const name = (form.name.trim() || describeTrigger(trigger)).slice(0, 120);
  return { name, trigger, action };
}

/** One-sentence live summary shown in the New-schedule window's right panel. */
export function describeScheduleSummary(
  form: ScheduleForm,
  trigger: AutomationTrigger | null,
  threadTitle: string | null,
): string | null {
  if (!trigger) return null;
  let whenText: string;
  if (trigger.kind === 'cron' && form.trigger === 'daily' && form.weekdaysOnly) {
    const parsed = parseTime(form.time);
    const time = parsed ? `${pad(parsed.hour)}:${pad(parsed.minute)}` : form.time;
    whenText = translate('schedules.inZone', {
      value1: translate('schedules.summaryWeekdaysAt', { value1: time }),
      value2: trigger.timeZone,
    });
  } else {
    whenText = describeTrigger(trigger);
  }
  const cleanTitle = threadTitle?.trim() || null;
  if (form.action === 'prompt') {
    return cleanTitle
      ? translate('schedules.summaryPrompt', { value1: whenText, value2: cleanTitle })
      : translate('schedules.summaryPromptNoThread', { value1: whenText });
  }
  return cleanTitle
    ? translate('schedules.summaryInbox', { value1: whenText, value2: cleanTitle })
    : translate('schedules.summaryInboxNoThread', { value1: whenText });
}

/** What a device's last answer keeps in this browser: no prompt or script text. */
export function cacheable(automation: DeviceAutomationDto): DeviceAutomationDto {
  const { action } = automation.definition;
  const slimAction = action.kind === 'prompt' ? { kind: 'prompt' as const, text: '' }
    : action.kind === 'notifyInbox' ? { kind: 'notifyInbox' as const, subject: action.subject, text: '' }
      : action.kind === 'runScript' ? { kind: 'runScript' as const, cwd: '' }
        : { kind: 'pluginAction' as const, pluginId: action.pluginId, action: action.action };
  return {
    ...automation,
    definition: { name: automation.definition.name, trigger: automation.definition.trigger, action: slimAction },
  };
}
