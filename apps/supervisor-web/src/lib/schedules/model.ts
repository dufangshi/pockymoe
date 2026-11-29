/**
 * The account Schedules view's model (issue #192): which devices answered,
 * what each holds, pinned rows first, and every trigger in words. Pure, so the
 * page and its tests share it.
 */
import type {
  AutomationRunDto,
  AutomationTrigger,
  DeviceAutomationDto,
} from '@pockymoe/shared';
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

export const pinKey = (deviceKey: string, automationId: string) => `${deviceKey}\u0000${automationId}`;
export const isMissingPin = (row: ScheduleRow | MissingPin): row is MissingPin => !('automation' in row);

function automationsOf(load: DeviceLoad): { automations: DeviceAutomationDto[]; stale: boolean; cachedAt: string | null } {
  if (load.status === 'ok') return { automations: load.automations, stale: false, cachedAt: null };
  return load.cached ? { automations: load.cached.automations, stale: true, cachedAt: load.cached.at } : { automations: [], stale: true, cachedAt: null };
}

/** Enabled first, then by next run; rules without one keep their newest-first order. */
function byNextRun(a: ScheduleRow, b: ScheduleRow) {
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

/** A paused rule's reason in words; null when the owner paused it. */
export function pauseReason(error: string | null): string | null {
  if (!error) return null;
  const known = ['targetUnavailable', 'sourceUnavailable', 'userStop', 'invalidTrigger'];
  return known.includes(error) ? translate(`schedules.reason.${error}` as TranslationKey) : error;
}

const pad = (n: number) => String(n).padStart(2, '0');
const DAY_NAMES = ['SUN', 'MON', 'TUE', 'WED', 'THU', 'FRI', 'SAT'];

function weekdayName(day: number) {
  // 2023-01-01 was a Sunday.
  return new Intl.DateTimeFormat(getLocale(), { weekday: 'short', timeZone: 'UTC' }).format(new Date(Date.UTC(2023, 0, 1 + (day % 7))));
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

/** Common cron shapes in words; anything else is shown as the expression itself. */
export function describeCron(expression: string): string {
  const alias: Record<string, string> = { '@hourly': '0 * * * *', '@daily': '0 0 * * *', '@weekly': '0 0 * * 0', '@monthly': '0 0 1 * *' };
  const source = expression.trim();
  const fields = (alias[source.toLowerCase()] ?? source).split(/\s+/);
  const custom = translate('schedules.cronCustom', { value1: source });
  if (fields.length !== 5) return custom;
  const [minute, hour, dom, month, dow] = fields as [string, string, string, string, string];
  if (month !== '*') return custom;
  if (dom === '*' && dow === '*') {
    if (minute === '*' && hour === '*') return translate('schedules.cronEveryMinute');
    const step = /^\*\/(\d{1,2})$/.exec(minute);
    if (step && hour === '*') return translate('schedules.cronEveryNMinutes', { value1: Number(step[1]) });
    const m = number(minute, 59);
    if (m === null) return custom;
    if (hour === '*') return translate('schedules.cronHourlyAt', { value1: pad(m) });
    const hourStep = /^\*\/(\d{1,2})$/.exec(hour);
    if (hourStep) return translate('schedules.cronEveryNHoursAt', { value1: Number(hourStep[1]), value2: pad(m) });
  }
  const m = number(minute, 59), h = number(hour, 23);
  if (m === null || h === null) return custom;
  const time = `${pad(h)}:${pad(m)}`;
  if (dom === '*' && dow === '*') return translate('schedules.cronDailyAt', { value1: time });
  if (dom === '*') {
    const days = weekdays(dow);
    if (!days) return custom;
    if (days.join() === '1,2,3,4,5') return translate('schedules.cronWeekdaysAt', { value1: time });
    if (days.length === 7) return translate('schedules.cronDailyAt', { value1: time });
    const separator = getLocale() === 'zh-CN' ? '、' : ', ';
    return translate('schedules.cronWeeklyAt', { value1: days.map(weekdayName).join(separator), value2: time });
  }
  const d = number(dom, 31);
  if (dow === '*' && d !== null && d >= 1) return translate('schedules.cronMonthlyAt', { value1: d, value2: time });
  return custom;
}

/** Time trigger in words, with its zone for cron; event triggers by their kind. */
export function describeTrigger(trigger: AutomationTrigger, formatAt: (iso: string) => string = iso => formatInZone(iso)): string {
  switch (trigger.kind) {
    case 'interval': {
      const s = trigger.everySeconds;
      if (s === 60) return translate('automation.everyMinute');
      if (s === 3600) return translate('automation.everyHour');
      if (s === 86400) return translate('schedules.everyDay');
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

export function formatInZone(iso: string, timeZone?: string): string {
  const date = new Date(iso);
  if (Number.isNaN(date.valueOf())) return iso;
  const options: Intl.DateTimeFormatOptions = { weekday: 'short', month: 'short', day: 'numeric', hour: '2-digit', minute: '2-digit', hourCycle: 'h23' };
  try {
    return new Intl.DateTimeFormat(getLocale(), timeZone ? { ...options, timeZone } : options).format(date);
  } catch {
    return new Intl.DateTimeFormat(getLocale(), options).format(date);
  }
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

export function lastRunWords(run: AutomationRunDto | null, formatAt: (iso: string) => string): string {
  if (!run) return translate('schedules.neverRun');
  const known = ['due', 'queued', 'running', 'completed', 'failed', 'interrupted', 'timedOut', 'uncertain', 'conditionSkipped', 'loopSkipped', 'skipped', 'cancelled'];
  const state = known.includes(run.state) ? translate(`automation.${run.state}` as TranslationKey) : run.state;
  return translate('schedules.lastRun', { value1: state, value2: formatAt(run.completedAt ?? run.startedAt ?? run.scheduledAt) });
}

/** Run outcomes that read as a failure on the row. */
export const failedRun = (run: AutomationRunDto | null) => Boolean(run && ['failed', 'timedOut', 'uncertain', 'interrupted'].includes(run.state));

export const timeTrigger = (trigger: AutomationTrigger) => trigger.kind === 'interval' || trigger.kind === 'at' || trigger.kind === 'cron';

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
