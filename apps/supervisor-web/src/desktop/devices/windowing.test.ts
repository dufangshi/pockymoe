import { beforeEach, describe, expect, it } from 'vitest';
import { setLocale } from '@pockymoe/thread-ui/i18n';
import {
  buildStatsSummaryQuery,
  computeCustomBounds,
  duplicateLocalBucketKeys,
  formatBucketFullLabel,
  formatBucketTick,
  isValidCustomWindow,
  nearestCalendarRange,
  parseCustomParam,
  readSavedWindow,
  resolveStatsWindow,
  selectVisibleTicks,
  shouldUseWeekdayHeatmap,
  STATS_WINDOW_STORAGE_KEY,
  writeSavedWindow,
  type BucketMeta,
} from './windowing';

beforeEach(() => {
  localStorage.clear();
  setLocale('zh-CN');
});

describe('rolling window resolution, persistence and fallback mapping', () => {
  it('defaults to 24h, remembers choice per browser, and honors explicit URL params', () => {
    expect(resolveStatsWindow(new URLSearchParams())).toEqual({ range: '24h' });
    writeSavedWindow({ range: '1h' });
    expect(readSavedWindow()).toEqual({ range: '1h' });
    expect(resolveStatsWindow(new URLSearchParams())).toEqual({ range: '1h' });
    expect(resolveStatsWindow(new URLSearchParams('range=7d'))).toEqual({ range: '7d' });
    expect(resolveStatsWindow(new URLSearchParams('range=today'))).toEqual({ range: 'today' });

    // Custom window persists and restores cleanly.
    writeSavedWindow({ range: 'custom', custom: { value: 6, unit: 'h' } });
    expect(resolveStatsWindow(new URLSearchParams())).toEqual({ range: 'custom', custom: { value: 6, unit: 'h' } });
    expect(resolveStatsWindow(new URLSearchParams('range=custom&window=45m'))).toEqual({ range: 'custom', custom: { value: 45, unit: 'm' } });

    // Invalid storage or invalid custom window falls back cleanly.
    localStorage.setItem(STATS_WINDOW_STORAGE_KEY, JSON.stringify({ range: 'custom', custom: { value: 2, unit: 'm' } }));
    expect(readSavedWindow()).toBeNull();
    expect(resolveStatsWindow(new URLSearchParams('range=custom&window=4m'))).toEqual({ range: '24h' });
  });

  it('validates custom durations (5 minutes to 365 days) and computes RFC 3339 bounds', () => {
    expect(isValidCustomWindow({ value: 4, unit: 'm' })).toBe(false);
    expect(isValidCustomWindow({ value: 5, unit: 'm' })).toBe(true);
    expect(isValidCustomWindow({ value: 365, unit: 'd' })).toBe(true);
    expect(isValidCustomWindow({ value: 366, unit: 'd' })).toBe(false);
    expect(parseCustomParam('14d')).toEqual({ value: 14, unit: 'd' });
    expect(parseCustomParam('0h')).toBeNull();

    const now = new Date('2026-11-30T05:07:23Z');
    const bounds = computeCustomBounds({ value: 6, unit: 'h' }, now);
    expect(bounds.end).toBe('2026-11-30T05:07:23Z');
    expect(bounds.start).toBe('2026-11-30T00:00:00Z'); // 6 hourly buckets ending with partial 05:00Z
    const query = buildStatsSummaryQuery({ range: 'custom', custom: { value: 6, unit: 'h' } }, 'America/Toronto', 'owner', now);
    expect(query).toContain('range=custom');
    expect(query).toContain('start=2026-11-30T00%3A00%3A00Z');
    expect(query).toContain('end=2026-11-30T05%3A07%3A23Z');
    expect(query).toContain('origin=owner');
  });

  it('maps rolling/custom windows to nearest calendar range and weekday heatmap eligibility', () => {
    expect(nearestCalendarRange('1h')).toBe('today');
    expect(nearestCalendarRange('24h')).toBe('today');
    expect(nearestCalendarRange('7d')).toBe('7d');
    expect(nearestCalendarRange('30d')).toBe('30d');
    expect(nearestCalendarRange('all')).toBe('all');
    expect(nearestCalendarRange({ range: 'custom', custom: { value: 12, unit: 'h' } })).toBe('today');
    expect(nearestCalendarRange({ range: 'custom', custom: { value: 5, unit: 'd' } })).toBe('7d');
    expect(nearestCalendarRange({ range: 'custom', custom: { value: 45, unit: 'd' } })).toBe('30d');
    expect(nearestCalendarRange({ range: 'custom', custom: { value: 120, unit: 'd' } })).toBe('all');

    expect(shouldUseWeekdayHeatmap('1h')).toBe(false);
    expect(shouldUseWeekdayHeatmap('24h')).toBe(false);
    expect(shouldUseWeekdayHeatmap('today')).toBe(false);
    expect(shouldUseWeekdayHeatmap({ range: 'custom', custom: { value: 3, unit: 'd' } })).toBe(false);
    expect(shouldUseWeekdayHeatmap('7d')).toBe(true);
    expect(shouldUseWeekdayHeatmap('30d')).toBe(true);
    expect(shouldUseWeekdayHeatmap('all')).toBe(true);
    expect(shouldUseWeekdayHeatmap({ range: 'custom', custom: { value: 7, unit: 'd' } })).toBe(true);
  });
});

describe('bucket axis and tooltip formatting across midnight and DST', () => {
  it('labels midnight boundary with date and rightmost partial bucket with Now in 24h', () => {
    // 2026-11-30 02:10 EST (07:10Z) in America/Toronto: 24 hourly buckets from Nov 29 03:00 EST to Nov 30 02:00 EST (partial).
    const buckets: BucketMeta[] = Array.from({ length: 24 }, (_, i) => {
      const startMs = Date.parse('2026-11-29T08:00:00Z') + i * 3_600_000;
      const endMs = i === 23 ? Date.parse('2026-11-30T07:10:00Z') : startMs + 3_600_000;
      const start = new Date(startMs).toISOString().replace(/\.\d{3}Z$/, 'Z');
      const end = new Date(endMs).toISOString().replace(/\.\d{3}Z$/, 'Z');
      return { key: start, start, end, ...(i === 23 ? { partial: true } : {}) };
    });

    // Bucket 21 is 2026-11-30 00:00 EST (05:00Z) — the midnight boundary!
    expect(formatBucketTick(buckets[21]!, 21, buckets, 'hour', 'America/Toronto')).toBe('11/30 00:00');
    expect(formatBucketTick(buckets[23]!, 23, buckets, 'hour', 'America/Toronto')).toBe('现在');
    expect(formatBucketFullLabel(buckets[23]!, 'hour', 'America/Toronto', undefined, { multiDay: true })).toContain('进行中');

    const ticks = selectVisibleTicks(buckets, 'hour', 'America/Toronto', 560);
    expect(ticks.has(23)).toBe(true);
    expect(ticks.has(21)).toBe(true);

    // Just after midnight (00:07 EST): date folds into "11/30 现在" and keeps clearance from neighboring ticks.
    const postMidnight: BucketMeta[] = Array.from({ length: 24 }, (_, i) => {
      const startMs = Date.parse('2026-11-29T06:00:00Z') + i * 3_600_000;
      const endMs = i === 23 ? Date.parse('2026-11-30T05:07:23Z') : startMs + 3_600_000;
      const start = new Date(startMs).toISOString().replace(/\.\d{3}Z$/, 'Z');
      const end = new Date(endMs).toISOString().replace(/\.\d{3}Z$/, 'Z');
      return { key: start, start, end, ...(i === 23 ? { partial: true } : {}) };
    });
    expect(formatBucketTick(postMidnight[23]!, 23, postMidnight, 'hour', 'America/Toronto')).toBe('11/30 现在');
    const pmTicks = selectVisibleTicks(postMidnight, 'hour', 'America/Toronto', 560);
    expect(pmTicks.has(23)).toBe(true);
    expect(pmTicks.has(20)).toBe(false);

    // 7d (28 x 6h) keeps concise MM/DD axis ticks so the first tick never collides with the first midnight tick.
    const sixHourBuckets: BucketMeta[] = Array.from({ length: 28 }, (_, i) => {
      const startMs = Date.parse('2026-11-23T11:00:00Z') + i * 6 * 3_600_000;
      const endMs = i === 27 ? Date.parse('2026-11-30T05:07:23Z') : startMs + 6 * 3_600_000;
      const start = new Date(startMs).toISOString().replace(/\.\d{3}Z$/, 'Z');
      const end = new Date(endMs).toISOString().replace(/\.\d{3}Z$/, 'Z');
      return { key: start, start, end, ...(i === 27 ? { partial: true } : {}) };
    });
    expect(formatBucketTick(sixHourBuckets[0]!, 0, sixHourBuckets, '6h', 'America/Toronto')).toBe('11/23');
    expect(formatBucketTick(sixHourBuckets[3]!, 3, sixHourBuckets, '6h', 'America/Toronto')).toBe('11/24');
    expect(formatBucketTick(sixHourBuckets[27]!, 27, sixHourBuckets, '6h', 'America/Toronto')).toBe('现在');
  });

  it('disambiguates repeated DST fall-back hours in America/Toronto tooltips', () => {
    const buckets: BucketMeta[] = [
      { key: '2026-11-01T04:00:00Z', start: '2026-11-01T04:00:00Z', end: '2026-11-01T05:00:00Z' },
      { key: '2026-11-01T05:00:00Z', start: '2026-11-01T05:00:00Z', end: '2026-11-01T06:00:00Z' },
      { key: '2026-11-01T06:00:00Z', start: '2026-11-01T06:00:00Z', end: '2026-11-01T07:00:00Z' },
    ];
    const dupes = duplicateLocalBucketKeys(buckets, 'America/Toronto');
    expect(dupes.has('2026-11-01 01:00')).toBe(true);
    const first = formatBucketFullLabel(buckets[1]!, 'hour', 'America/Toronto', undefined, { duplicates: dupes });
    const second = formatBucketFullLabel(buckets[2]!, 'hour', 'America/Toronto', undefined, { duplicates: dupes });
    expect(first).not.toBe(second);
  });
});
