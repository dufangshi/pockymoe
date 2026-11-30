import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import { setLocale } from '@pockymoe/thread-ui/i18n';
import {
  automationErrorMessage,
  batchItemFailureReason,
  buildScheduleView,
  cacheable,
  canCancelRow,
  canDuplicateAutomation,
  canToggleRow,
  deletedThreadRows,
  describeCron,
  describeCronParts,
  describeScheduleSummary,
  describeTrigger,
  emptyScheduleForm,
  filterScheduleView,
  formatBulkCancelDescription,
  formatInZone,
  formatNextRunRelative,
  formatPastRelative,
  formatShortInZone,
  formTriggerFromAutomation,
  isMissingPin,
  isRowSelectable,
  needsAttention,
  pauseReason,
  rangeSelectKeys,
  scheduleCounts,
  scheduleDefinition,
  scheduleFormFromAutomation,
  toggleWeekday,
  triggerFromForm,
  type DeviceLoad,
  type ScheduleDevice,
} from './model';
import { automation } from './fixtures';

const mac: ScheduleDevice = { id: 'mac', key: 'mac', name: 'Mac', online: true };
const pc: ScheduleDevice = { id: 'pc', key: 'pc', name: 'PC', online: false };
const nas: ScheduleDevice = { id: 'nas', key: 'nas', name: 'NAS', online: false };

beforeEach(() => setLocale('en', false));
afterEach(() => setLocale('en', false));

describe('buildScheduleView', () => {
  it('groups by device, sorts enabled by next run, then paused, then unavailable, and keeps offline devices', () => {
    const loads: DeviceLoad[] = [
      {
        status: 'ok',
        device: mac,
        automations: [
          automation('late', { nextRunAt: '2030-01-02T00:00:00.000Z' }),
          automation('gone', { state: 'enabled', thread: null, nextRunAt: '2029-12-31T00:00:00.000Z' }),
          automation('paused', { state: 'paused', nextRunAt: null }),
          automation('soon', { nextRunAt: '2030-01-01T00:00:00.000Z' }),
        ],
      },
      { status: 'offline', device: pc, cached: { at: '2029-12-31T00:00:00.000Z', automations: [automation('cached')] } },
      { status: 'offline', device: nas, cached: null },
    ];
    const view = buildScheduleView(loads, []);
    expect(view.groups.map(g => g.device.key)).toEqual(['mac', 'pc', 'nas']);
    expect(view.groups[0]!.rows.map(r => r.automation.id)).toEqual(['soon', 'late', 'paused', 'gone']);
    expect(view.groups[1]!.rows.map(r => [r.automation.id, r.stale])).toEqual([['cached', true]]);
    expect(view.groups[1]!.cachedAt).toBe('2029-12-31T00:00:00.000Z');
    expect(view.groups[2]!.rows).toEqual([]);
    expect(view.groups[2]!.load.status).toBe('offline');
    expect(view.total).toBe(5);
  });

  it('shows pinned rows first in pin order and drops pins a device no longer lists', () => {
    const loads: DeviceLoad[] = [
      { status: 'ok', device: mac, automations: [automation('a'), automation('b')] },
      { status: 'offline', device: pc, cached: { at: '2029-12-31T00:00:00.000Z', automations: [automation('c')] } },
      { status: 'offline', device: nas, cached: null },
    ];
    const view = buildScheduleView(loads, [
      { deviceId: 'pc', automationId: 'c' },
      { deviceId: 'mac', automationId: 'b' },
      { deviceId: 'mac', automationId: 'cancelled-elsewhere' },
      { deviceId: 'nas', automationId: 'unknown-now' },
    ]);
    expect(view.pinned.map(row => isMissingPin(row) ? `missing:${row.pin.automationId}` : `${row.device.key}:${row.automation.id}`))
      .toEqual(['pc:c', 'mac:b', 'missing:unknown-now']);
    expect(view.groups[0]!.rows.map(r => r.automation.id)).toEqual(['a']);
    expect(view.groups[0]!.pinnedCount).toBe(1);
    expect(view.stalePins).toEqual([{ deviceId: 'mac', automationId: 'cancelled-elsewhere' }]);
  });

  it('keeps pins of devices still loading, and drops pins of devices that left the account', () => {
    const loading = buildScheduleView([{ status: 'loading', device: mac, cached: null }], [{ deviceId: 'gone', automationId: 'x' }, { deviceId: 'mac', automationId: 'y' }]);
    expect(loading.stalePins).toEqual([]);
    const settled = buildScheduleView([{ status: 'ok', device: mac, automations: [] }], [{ deviceId: 'gone', automationId: 'x' }]);
    expect(settled.stalePins).toEqual([{ deviceId: 'gone', automationId: 'x' }]);
  });
});

describe('filtering, counts and search', () => {
  it('computes state counts and flags needs-attention schedules accurately', () => {
    const ok = automation('ok');
    const ownerPaused = automation('owner-paused', { state: 'paused', nextRunAt: null, error: null });
    const reasonPaused = automation('reason-paused', { state: 'paused', nextRunAt: null, error: 'userStop' });
    const failed = automation('failed', {
      lastRun: {
        id: 'r1', automationId: 'failed', occurrenceKey: 'k', state: 'failed',
        scheduledAt: '2026-11-29T10:00:00Z', observedAt: '2026-11-29T10:00:00Z',
        missedCount: 0, pendingSteerId: null, turnId: null, commandId: null,
        startedAt: '2026-11-29T10:00:00Z', completedAt: '2026-11-29T10:01:00Z',
        deliveryReceipt: null, error: 'turn crashed', attemptCount: 1,
      },
    });
    const deletedThread = automation('deleted', { state: 'paused', thread: null, nextRunAt: null, error: 'targetUnavailable' });
    const view = buildScheduleView([{ status: 'ok', device: mac, automations: [ok, ownerPaused, reasonPaused, failed, deletedThread] }], []);

    expect(scheduleCounts(view)).toEqual({ all: 5, enabled: 2, paused: 3, attention: 3 });
    const byId = new Map(view.groups[0]!.rows.map(row => [row.automation.id, row]));
    expect(needsAttention(byId.get('ok')!)).toBe(false);
    expect(needsAttention(byId.get('owner-paused')!)).toBe(false);
    expect(needsAttention(byId.get('reason-paused')!)).toBe(true);
    expect(needsAttention(byId.get('failed')!)).toBe(true);
    expect(needsAttention(byId.get('deleted')!)).toBe(true);

    const onlyAttention = filterScheduleView(view, 'attention', '');
    expect(onlyAttention.groups[0]!.rows.map(r => r.automation.id)).toEqual(['failed', 'reason-paused', 'deleted']);
    expect(onlyAttention.matchedCount).toBe(3);

    const byName = filterScheduleView(view, 'all', 'owner-paused');
    expect(byName.groups[0]!.rows.map(r => r.automation.id)).toEqual(['owner-paused']);
    const byTrigger = filterScheduleView(view, 'all', 'europe/berlin');
    expect(byTrigger.matchedCount).toBe(5);
    const noMatch = filterScheduleView(view, 'enabled', 'does-not-exist');
    expect(noMatch.matchedCount).toBe(0);
    expect(noMatch.groups).toEqual([]);
  });
});

describe('trigger wording and relative times', () => {
  it('describes common cron shapes in both languages and flags raw fallback expressions', () => {
    expect(describeCron('*/15 * * * *')).toBe('Every 15 minutes');
    expect(describeCron('5 * * * *')).toBe('Every hour at :05');
    expect(describeCron('0 */2 * * *')).toBe('Every 2 hours at :00');
    expect(describeCron('30 9 * * *')).toBe('Every day at 09:30');
    expect(describeCron('30 9 * * MON-FRI')).toBe('Weekdays at 09:30');
    expect(describeCron('0 18 * * 1,3')).toBe('Every Mon, Wed at 18:00');
    expect(describeCron('0 0 1 * *')).toBe('Monthly on day 1 at 00:00');
    expect(describeCron('@daily')).toBe('Every day at 00:00');
    expect(describeCron('0 9 1 1 *')).toBe('Cron 0 9 1 1 *');
    expect(describeCronParts('0 9 1 1 *')).toEqual({ text: '0 9 1 1 *', isRawExpression: true });
    expect(describeCronParts('30 9 * * *')).toEqual({ text: 'Every day at 09:30', isRawExpression: false });
    expect(describeCron('0 9-17 * * *')).toBe('Cron 0 9-17 * * *');
    setLocale('zh-CN', false);
    expect(describeCron('30 9 * * MON-FRI')).toBe('工作日 09:30');
    expect(describeCron('0 18 * * 1,3')).toBe('每周一、周三 18:00');
    expect(describeTrigger({ kind: 'cron', expression: '*/15 * * * *', timeZone: 'Asia/Shanghai' })).toBe('每 15 分钟（Asia/Shanghai）');
  });

  it('describes cron macros and daily midnight rules with explicit time in both locales', () => {
    expect(describeCron('0 0 * * *')).toBe('Every day at 00:00');
    expect(describeCron('@daily')).toBe('Every day at 00:00');
    expect(describeCron('@hourly')).toBe('Every hour at :00');
    expect(describeCron('@weekly')).toBe('Every Sun at 00:00');
    expect(describeCron('@monthly')).toBe('Monthly on day 1 at 00:00');
    expect(describeCron('@yearly')).toBe('Yearly on Jan 1 at 00:00');
    expect(describeCron('@annually')).toBe('Yearly on Jan 1 at 00:00');
    for (const macro of ['@hourly', '@daily', '@weekly', '@monthly', '@yearly', '@annually']) {
      expect(describeCronParts(macro).isRawExpression).toBe(false);
    }

    setLocale('zh-CN', false);
    expect(describeCron('0 0 * * *')).toBe('每天 00:00');
    expect(describeCron('@daily')).toBe('每天 00:00');
    expect(describeCron('@hourly')).toBe('每小时的第 00 分');
    expect(describeCron('@weekly')).toBe('每周日 00:00');
    expect(describeCron('@monthly')).toBe('每月 1 日 00:00');
    expect(describeCron('@yearly')).toBe('每年 1 月 1 日 00:00');
    expect(describeCron('@annually')).toBe('每年 1 月 1 日 00:00');
  });

  it('describes interval, at and event triggers', () => {
    expect(describeTrigger({ kind: 'interval', everySeconds: 1800 })).toBe('Every 30 minutes');
    expect(describeTrigger({ kind: 'interval', everySeconds: 3600 })).toBe('Every hour');
    expect(describeTrigger({ kind: 'interval', everySeconds: 86400 })).toBe('Every 24 hours');
    expect(describeTrigger({ kind: 'interval', everySeconds: 172800 })).toBe('Every 2 days');
    expect(describeTrigger({ kind: 'at', at: '2030-01-01T09:00:00Z' }, () => 'Jan 1')).toBe('Once at Jan 1');
    expect(describeTrigger({ kind: 'cron', expression: '0 9 * * *', timeZone: 'Europe/Berlin' })).toBe('Every day at 09:00 (Europe/Berlin)');
    expect(describeTrigger({ kind: 'threadEnded', sourceThreadId: 's' })).toBe('Other thread ended');

    setLocale('zh-CN', false);
    expect(describeTrigger({ kind: 'interval', everySeconds: 86400 })).toBe('每 24 小时');
    expect(describeTrigger({ kind: 'interval', everySeconds: 172800 })).toBe('每 2 天');
  });

  it('pins 24-hour times across row triggers, formatted times, and summary sentences in both locales', () => {
    const meridiem = /\b(AM|PM)\b|上午|下午|凌晨|晚上/i;
    const nowMs = Date.parse('2026-11-29T04:00:00.000Z');
    const samples = [
      { iso: '2026-11-29T16:05:00.000Z', expectedHHMM: '00:05' },
      { iso: '2026-11-30T01:00:00.000Z', expectedHHMM: '09:00' },
      { iso: '2026-11-30T06:30:00.000Z', expectedHHMM: '14:30' },
      { iso: '2026-12-01T15:59:00.000Z', expectedHHMM: '23:59' },
    ];

    for (const locale of ['en', 'zh-CN'] as const) {
      setLocale(locale, false);
      for (const sample of samples) {
        const full = formatInZone(sample.iso, 'Asia/Shanghai');
        const short = formatShortInZone(sample.iso, 'Asia/Shanghai', nowMs);
        const rel = formatNextRunRelative(sample.iso, nowMs, 'Asia/Shanghai');
        for (const text of [full, short, rel]) {
          expect(text).toContain(sample.expectedHHMM);
          expect(text).not.toMatch(meridiem);
        }
      }

      const morning = { ...emptyScheduleForm('Asia/Shanghai'), trigger: 'daily' as const, time: '09:00', text: 'Check' };
      const evening = { ...emptyScheduleForm('Asia/Shanghai'), trigger: 'daily' as const, time: '21:15', weekdaysOnly: true, text: 'Check' };
      const weekly = { ...emptyScheduleForm('Asia/Shanghai'), trigger: 'weekly' as const, time: '00:30', weekdays: [1, 5], text: 'Check' };
      const onceTrigger = { kind: 'at' as const, at: '2026-11-30T06:30:00.000Z' };

      const morningSummary = describeScheduleSummary(morning, triggerFromForm(morning), 'Ops')!;
      const eveningSummary = describeScheduleSummary(evening, triggerFromForm(evening), 'Ops')!;
      const weeklySummary = describeScheduleSummary(weekly, triggerFromForm(weekly), 'Ops')!;
      const onceText = describeTrigger(onceTrigger, iso => formatInZone(iso, 'Asia/Shanghai'));

      expect(morningSummary).toContain('09:00');
      expect(eveningSummary).toContain('21:15');
      expect(weeklySummary).toContain('00:30');
      expect(onceText).toContain('14:30');
      for (const text of [morningSummary, eveningSummary, weeklySummary, onceText]) {
        expect(text).not.toMatch(meridiem);
      }
    }
  });

  it('formats next-run and past-run relative labels in both locales', () => {
    // 2026-11-29 12:00:00 Asia/Shanghai (Sunday) = 2026-11-29T04:00:00Z
    const nowMs = Date.parse('2026-11-29T04:00:00.000Z');
    setLocale('zh-CN', false);
    expect(formatNextRunRelative('2026-11-29T04:23:00.000Z', nowMs, 'Asia/Shanghai')).toBe('23 分钟后');
    expect(formatNextRunRelative('2026-11-29T05:30:00.000Z', nowMs, 'Asia/Shanghai')).toBe('1 小时 30 分后');
    expect(formatNextRunRelative('2026-11-29T06:00:00.000Z', nowMs, 'Asia/Shanghai')).toBe('2 小时后');
    expect(formatNextRunRelative('2026-11-30T01:00:00.000Z', nowMs, 'Asia/Shanghai')).toBe('明天 09:00');
    expect(formatNextRunRelative('2026-12-01T02:00:00.000Z', nowMs, 'Asia/Shanghai')).toBe('周二 10:00');
    expect(formatNextRunRelative('2026-12-24T09:00:00.000Z', nowMs, 'Asia/Shanghai')).toContain('12月24日');
    expect(formatPastRelative('2026-11-29T03:59:30.000Z', nowMs, 'Asia/Shanghai')).toBe('刚刚');
    expect(formatPastRelative('2026-11-29T02:00:00.000Z', nowMs, 'Asia/Shanghai')).toBe('2 小时前');
    expect(formatPastRelative('2026-11-26T04:00:00.000Z', nowMs, 'Asia/Shanghai')).toBe('3 天前');

    setLocale('en', false);
    expect(formatNextRunRelative('2026-11-29T04:23:00.000Z', nowMs, 'Asia/Shanghai')).toBe('in 23 min');
    expect(formatNextRunRelative('2026-11-30T01:00:00.000Z', nowMs, 'Asia/Shanghai')).toBe('Tomorrow 09:00');
    expect(formatNextRunRelative('2026-12-01T02:00:00.000Z', nowMs, 'Asia/Shanghai')).toBe('Tue 10:00');
    expect(formatPastRelative('2026-11-29T02:00:00.000Z', nowMs, 'Asia/Shanghai')).toBe('2 hr ago');
  });

  it('names every device automation error code in both languages without leaking raw codes', () => {
    expect(pauseReason(null)).toBeNull();
    const codes = [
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
    ];
    for (const locale of ['en', 'zh-CN'] as const) {
      setLocale(locale, false);
      for (const code of codes) {
        const text = automationErrorMessage(code);
        expect(text, `${locale}:${code}`).toBeTruthy();
        expect(text, `${locale}:${code} leaked raw code`).not.toBe(code);
      }
      expect(automationErrorMessage('targetUnavailable: thread is closed')).toBe(
        automationErrorMessage('targetUnavailable'),
      );
    }
    setLocale('en', false);
    expect(pauseReason('pluginSettingsDisabled')).toBe('plugin setting disabled');
    expect(pauseReason('command exited with code 2')).toBe('command exited with code 2');
    setLocale('zh-CN', false);
    expect(pauseReason('pluginSettingsDisabled')).toBe('插件设置已关闭');
  });

  it('computes row capabilities, deleted-thread lists, range selection, bulk confirm copy, and batch results', () => {
    const linux: ScheduleDevice = { id: 'linux', key: 'linux', name: 'Ubuntu', online: true };
    const view = buildScheduleView([
      {
        status: 'ok',
        device: mac,
        automations: [
          automation('live', { state: 'enabled' }),
          automation('closed-paused', {
            state: 'paused',
            nextRunAt: null,
            thread: { id: 't-c', title: 'Done', workspaceId: 'w', workspaceLabel: 'repo', closed: true },
          }),
          automation('deleted', { state: 'paused', nextRunAt: null, thread: null }),
        ],
      },
      {
        status: 'ok',
        device: linux,
        automations: [automation('linux-deleted', { state: 'paused', nextRunAt: null, thread: null })],
      },
      {
        status: 'offline',
        device: pc,
        cached: { at: '2029-12-31T00:00:00.000Z', automations: [automation('offline-row', { thread: null })] },
      },
    ], []);

    const macRows = new Map(view.groups[0]!.rows.map(r => [r.automation.id, r]));
    const offlineRow = view.groups[2]!.rows[0]!;
    expect(canToggleRow(macRows.get('live')!)).toBe(true);
    expect(canToggleRow(macRows.get('closed-paused')!)).toBe(false);
    expect(canToggleRow(macRows.get('deleted')!)).toBe(false);
    expect(canCancelRow(macRows.get('deleted')!)).toBe(true);
    expect(canCancelRow(offlineRow)).toBe(false);
    expect(isRowSelectable(macRows.get('deleted')!)).toBe(true);
    expect(isRowSelectable(offlineRow)).toBe(false);

    const orphans = deletedThreadRows(view);
    expect(orphans.map(r => r.automation.id)).toEqual(['deleted', 'linux-deleted']);
    expect(rangeSelectKeys(['a', 'b', 'c', 'd'], 'b', 'd')).toEqual(['b', 'c', 'd']);
    expect(rangeSelectKeys(['a', 'b', 'c', 'd'], 'd', 'b')).toEqual(['b', 'c', 'd']);
    expect(rangeSelectKeys(['a', 'b', 'c'], null, 'b')).toEqual(['b']);

    setLocale('en', false);
    expect(formatBulkCancelDescription(orphans)).toContain('2 schedules across 2 devices (Mac: 1, Ubuntu: 1)');
    setLocale('zh-CN', false);
    expect(formatBulkCancelDescription(orphans)).toContain('2 台设备上的 2 个定时任务（Mac：1 个、Ubuntu：1 个）');

    setLocale('en', false);
    expect(batchItemFailureReason('cancel', { id: '1', status: 'cancelled' })).toBeNull();
    expect(batchItemFailureReason('cancel', { id: '1', status: 'alreadyCancelled' })).toBeNull();
    expect(batchItemFailureReason('pause', { id: '1', status: 'alreadyPaused' })).toBeNull();
    expect(batchItemFailureReason('resume', { id: '1', status: 'alreadyEnabled' })).toBeNull();
    expect(batchItemFailureReason('resume', { id: '1', status: 'refused', errorCode: 'threadDeleted', error: 'thread not found' }))
      .toBe('thread was deleted');
  });
});

describe('friendly rule mapping, duplicate and cache', () => {
  it('keeps no prompt text in the browser cache', () => {
    expect(JSON.stringify(cacheable(automation('a')))).not.toContain('secret prompt');
  });

  it('defaults to Daily 09:00 and maps friendly kinds to AutomationTrigger', () => {
    const base = emptyScheduleForm('Asia/Shanghai');
    expect(base.trigger).toBe('daily');
    expect(base.time).toBe('09:00');
    expect(triggerFromForm(base)).toEqual({ kind: 'cron', expression: '0 9 * * *', timeZone: 'Asia/Shanghai' });
    expect(triggerFromForm({ ...base, time: '09:30', weekdaysOnly: true }))
      .toEqual({ kind: 'cron', expression: '30 9 * * 1-5', timeZone: 'Asia/Shanghai' });
    expect(triggerFromForm({ ...base, trigger: 'weekly', time: '18:05', weekdays: [5, 1, 3] }))
      .toEqual({ kind: 'cron', expression: '5 18 * * 1,3,5', timeZone: 'Asia/Shanghai' });
    expect(triggerFromForm({ ...base, trigger: 'weekly', weekdays: [] })).toBeNull();
    expect(triggerFromForm({ ...base, trigger: 'interval', every: '2', unit: 'hours' }))
      .toEqual({ kind: 'interval', everySeconds: 7200 });
    expect(triggerFromForm({ ...base, trigger: 'cron', expression: '*/30 * * * *', timeZone: 'America/New_York' }))
      .toEqual({ kind: 'cron', expression: '*/30 * * * *', timeZone: 'America/New_York' });
  });

  it('reverses saved triggers back into daily, weekly, interval, at, or cron', () => {
    expect(formTriggerFromAutomation({ kind: 'cron', expression: '0 9 * * *', timeZone: 'Asia/Shanghai' }))
      .toMatchObject({ trigger: 'daily', time: '09:00', weekdaysOnly: false, timeZone: 'Asia/Shanghai' });
    expect(formTriggerFromAutomation({ kind: 'cron', expression: '30 9 * * 1-5', timeZone: 'Asia/Shanghai' }))
      .toMatchObject({ trigger: 'daily', time: '09:30', weekdaysOnly: true, timeZone: 'Asia/Shanghai' });
    expect(formTriggerFromAutomation({ kind: 'cron', expression: '30 9 * * MON-FRI', timeZone: 'Europe/Berlin' }))
      .toMatchObject({ trigger: 'daily', time: '09:30', weekdaysOnly: true, timeZone: 'Europe/Berlin' });
    expect(formTriggerFromAutomation({ kind: 'cron', expression: '0 10 * * 1,3,5', timeZone: 'America/New_York' }))
      .toMatchObject({ trigger: 'weekly', time: '10:00', weekdays: [1, 3, 5], timeZone: 'America/New_York' });
    expect(formTriggerFromAutomation({ kind: 'cron', expression: '@daily', timeZone: 'UTC' }))
      .toMatchObject({ trigger: 'daily', time: '00:00', weekdaysOnly: false, timeZone: 'UTC' });
    expect(formTriggerFromAutomation({ kind: 'cron', expression: '*/30 * * * *', timeZone: 'UTC' }))
      .toMatchObject({ trigger: 'cron', expression: '*/30 * * * *', timeZone: 'UTC' });
    expect(formTriggerFromAutomation({ kind: 'cron', expression: '0 9 1 * *', timeZone: 'UTC' }))
      .toMatchObject({ trigger: 'cron', expression: '0 9 1 * *', timeZone: 'UTC' });
    expect(formTriggerFromAutomation({ kind: 'interval', everySeconds: 7200 }))
      .toMatchObject({ trigger: 'interval', every: '2', unit: 'hours' });
    expect(formTriggerFromAutomation({ kind: 'interval', everySeconds: 172800 }))
      .toMatchObject({ trigger: 'interval', every: '2', unit: 'days' });
    expect(formTriggerFromAutomation({ kind: 'at', at: '2030-06-15T12:30:00.000Z' }).trigger).toBe('at');
  });

  it('keeps at least one weekday selected when toggling weekday chips', () => {
    expect(toggleWeekday([1], 1)).toEqual([1]);
    expect(toggleWeekday([1], 3)).toEqual([1, 3]);
    expect(toggleWeekday([1, 3], 1)).toEqual([3]);
  });

  it('builds definitions, duplicate forms, and live summary sentences', () => {
    const form = { ...emptyScheduleForm('America/New_York'), trigger: 'cron' as const, text: 'Check issues', expression: '*/30 * * * *' };
    expect(scheduleDefinition(form)).toEqual({
      name: 'Every 30 minutes (America/New_York)',
      trigger: { kind: 'cron', expression: '*/30 * * * *', timeZone: 'America/New_York' },
      action: { kind: 'prompt', text: 'Check issues' },
    });
    expect(scheduleDefinition({ ...form, action: 'notifyInbox', subject: 'Heads up', text: '' })?.action)
      .toEqual({ kind: 'notifyInbox', subject: 'Heads up', text: '', messageKind: 'status' });
    expect(scheduleDefinition({ ...form, text: ' ' })).toBeNull();
    expect(scheduleDefinition({ ...form, trigger: 'interval', every: '0' })).toBeNull();
    expect(scheduleDefinition({ ...form, trigger: 'at', at: '' })).toBeNull();

    const source = automation('dup', {
      definition: {
        name: 'Release check',
        trigger: { kind: 'cron', expression: '0 9 * * MON-FRI', timeZone: 'Asia/Shanghai' },
        action: { kind: 'prompt', text: 'Inspect release status' },
      },
    });
    expect(canDuplicateAutomation(source)).toBe(true);
    expect(canDuplicateAutomation(automation('script', {
      definition: { name: 's', trigger: { kind: 'interval', everySeconds: 60 }, action: { kind: 'runScript', shell: 'echo 1', cwd: '.' } },
    }))).toBe(false);

    const duplicated = scheduleFormFromAutomation(source);
    expect(duplicated).toMatchObject({
      name: 'Release check copy',
      trigger: 'daily',
      time: '09:00',
      weekdaysOnly: true,
      timeZone: 'Asia/Shanghai',
      action: 'prompt',
      text: 'Inspect release status',
    });

    setLocale('zh-CN', false);
    const zhSummary = describeScheduleSummary(duplicated, triggerFromForm(duplicated), '发布检查');
    expect(zhSummary).toBe('每个工作日 09:00（Asia/Shanghai）唤醒「发布检查」');
  });
});
