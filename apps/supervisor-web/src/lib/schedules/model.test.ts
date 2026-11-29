import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import { setLocale } from '@pockymoe/thread-ui/i18n';
import {
  buildScheduleView,
  cacheable,
  describeCron,
  describeTrigger,
  isMissingPin,
  pauseReason,
  type DeviceLoad,
  type ScheduleDevice,
} from './model';
import { automation } from './fixtures';
import { scheduleDefinition, emptyScheduleForm } from '../../components/schedules/ScheduleCreateDialog';

const mac: ScheduleDevice = { id: 'mac', key: 'mac', name: 'Mac', online: true };
const pc: ScheduleDevice = { id: 'pc', key: 'pc', name: 'PC', online: false };
const nas: ScheduleDevice = { id: 'nas', key: 'nas', name: 'NAS', online: false };


beforeEach(() => setLocale('en', false));
afterEach(() => setLocale('en', false));

describe('buildScheduleView', () => {
  it('groups by device, sorts enabled rules by next run and keeps offline devices', () => {
    const loads: DeviceLoad[] = [
      { status: 'ok', device: mac, automations: [
        automation('late', { nextRunAt: '2030-01-02T00:00:00.000Z' }),
        automation('paused', { state: 'paused', nextRunAt: null }),
        automation('soon', { nextRunAt: '2030-01-01T00:00:00.000Z' }),
      ] },
      { status: 'offline', device: pc, cached: { at: '2029-12-31T00:00:00.000Z', automations: [automation('cached')] } },
      { status: 'offline', device: nas, cached: null },
    ];
    const view = buildScheduleView(loads, []);
    expect(view.groups.map(g => g.device.key)).toEqual(['mac', 'pc', 'nas']);
    expect(view.groups[0]!.rows.map(r => r.automation.id)).toEqual(['soon', 'late', 'paused']);
    // The offline device with a cache lists it as stale; the one without still has its group.
    expect(view.groups[1]!.rows.map(r => [r.automation.id, r.stale])).toEqual([['cached', true]]);
    expect(view.groups[1]!.cachedAt).toBe('2029-12-31T00:00:00.000Z');
    expect(view.groups[2]!.rows).toEqual([]);
    expect(view.groups[2]!.load.status).toBe('offline');
    expect(view.total).toBe(4);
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
    // Pinned rows leave their device group, which still counts them.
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

describe('trigger wording', () => {
  it('describes common cron shapes in both languages and falls back to the expression', () => {
    expect(describeCron('*/15 * * * *')).toBe('Every 15 minutes');
    expect(describeCron('5 * * * *')).toBe('Every hour at :05');
    expect(describeCron('0 */2 * * *')).toBe('Every 2 hours at :00');
    expect(describeCron('30 9 * * *')).toBe('Every day at 09:30');
    expect(describeCron('30 9 * * MON-FRI')).toBe('Weekdays at 09:30');
    expect(describeCron('0 18 * * 1,3')).toBe('Every Mon, Wed at 18:00');
    expect(describeCron('0 0 1 * *')).toBe('Monthly on day 1 at 00:00');
    expect(describeCron('@daily')).toBe('Every day at 00:00');
    expect(describeCron('0 9 1 1 *')).toBe('Cron 0 9 1 1 *');
    expect(describeCron('0 9-17 * * *')).toBe('Cron 0 9-17 * * *');
    setLocale('zh-CN', false);
    expect(describeCron('30 9 * * MON-FRI')).toBe('工作日 09:30');
    expect(describeCron('0 18 * * 1,3')).toBe('每周一、周三 18:00');
    expect(describeTrigger({ kind: 'cron', expression: '*/15 * * * *', timeZone: 'Asia/Shanghai' })).toBe('每 15 分钟（Asia/Shanghai）');
  });

  it('describes interval, at and event triggers', () => {
    expect(describeTrigger({ kind: 'interval', everySeconds: 1800 })).toBe('Every 30 minutes');
    expect(describeTrigger({ kind: 'interval', everySeconds: 3600 })).toBe('Every hour');
    expect(describeTrigger({ kind: 'interval', everySeconds: 86400 })).toBe('Every day');
    expect(describeTrigger({ kind: 'interval', everySeconds: 172800 })).toBe('Every 2 days');
    expect(describeTrigger({ kind: 'at', at: '2030-01-01T09:00:00Z' }, () => 'Jan 1')).toBe('Once at Jan 1');
    expect(describeTrigger({ kind: 'cron', expression: '0 9 * * *', timeZone: 'Europe/Berlin' })).toBe('Every day at 09:00 (Europe/Berlin)');
    expect(describeTrigger({ kind: 'threadEnded', sourceThreadId: 's' })).toBe('Other thread ended');
  });

  it('names pause reasons', () => {
    expect(pauseReason(null)).toBeNull();
    expect(pauseReason('targetUnavailable')).toBe('thread closed or deleted');
    expect(pauseReason('somethingNew')).toBe('somethingNew');
  });
});

describe('cache and form', () => {
  it('keeps no prompt text in the browser cache', () => {
    expect(JSON.stringify(cacheable(automation('a')))).not.toContain('secret prompt');
  });

  it('builds the typed definition the create API validates', () => {
    const form = { ...emptyScheduleForm(), text: 'Check issues', expression: '*/30 * * * *', timeZone: 'America/New_York' };
    expect(scheduleDefinition(form)).toEqual({
      name: 'Every 30 minutes (America/New_York)',
      trigger: { kind: 'cron', expression: '*/30 * * * *', timeZone: 'America/New_York' },
      action: { kind: 'prompt', text: 'Check issues' },
    });
    expect(scheduleDefinition({ ...form, trigger: 'interval', every: '2', unit: 'hours', name: 'Two hours' })?.trigger).toEqual({ kind: 'interval', everySeconds: 7200 });
    expect(scheduleDefinition({ ...form, action: 'notifyInbox', subject: 'Heads up', text: '' })?.action).toEqual({ kind: 'notifyInbox', subject: 'Heads up', text: '', messageKind: 'status' });
    expect(scheduleDefinition({ ...form, text: ' ' })).toBeNull();
    expect(scheduleDefinition({ ...form, trigger: 'interval', every: '0' })).toBeNull();
    expect(scheduleDefinition({ ...form, trigger: 'at', at: '' })).toBeNull();
  });
});
