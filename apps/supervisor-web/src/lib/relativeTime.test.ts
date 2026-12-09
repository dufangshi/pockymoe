import { describe, expect, it } from 'vitest';
import { setLocale } from '@pockymoe/thread-ui/i18n';
import { exactTime, relativeTime } from './relativeTime';

const NOW = Date.parse('2026-12-08T12:00:00Z');
const before = (ms: number) => new Date(NOW - ms).toISOString();
const MINUTE = 60_000, HOUR = 60 * MINUTE, DAY = 24 * HOUR;

describe('relative times', () => {
  it('picks the unit a reader expects', () => {
    setLocale('en', false);
    expect(relativeTime(before(20_000), NOW)).toBe('just now');
    expect(relativeTime(before(5 * MINUTE), NOW)).toBe('5 minutes ago');
    expect(relativeTime(before(2 * HOUR), NOW)).toBe('2 hours ago');
    expect(relativeTime(before(DAY), NOW)).toBe('yesterday');
    expect(relativeTime(before(14 * DAY), NOW)).toBe('2 weeks ago');
    expect(relativeTime(before(90 * DAY), NOW)).toBe('3 months ago');
    expect(relativeTime(before(800 * DAY), NOW)).toBe('2 years ago');
    expect(relativeTime(null, NOW)).toBeNull();
    expect(relativeTime('not a time', NOW)).toBeNull();
  });

  it('follows the language', () => {
    setLocale('zh-CN', false);
    expect(relativeTime(before(90 * DAY), NOW)).toBe('3个月前');
    expect(relativeTime(before(10_000), NOW)).toBe('刚刚');
    expect(exactTime('2026-12-08T12:00:00Z')).toBe(new Date('2026-12-08T12:00:00Z').toLocaleString('zh-CN'));
    setLocale('en', false);
  });
});
