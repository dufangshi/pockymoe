import { translate, type useI18n } from '@pockymoe/thread-ui/i18n';
import {
  dateKey,
  type CustomUnit,
  type CustomWindow,
  type PresetStatsRange,
  type SeriesGranularity,
  type StatsRange,
  type StatsWindowSpec,
  type TurnOrigin,
} from './model';

export const DEFAULT_STATS_RANGE: PresetStatsRange = '24h';
export const PRESET_RANGES: readonly PresetStatsRange[] = ['1h', '24h', '7d', '30d', 'all'];
export const CUSTOM_MIN_MS = 5 * 60_000;
export const CUSTOM_MAX_MS = 365 * 86_400_000;
export const STATS_WINDOW_STORAGE_KEY = 'pockymoe.statsWindow.v1';

const UNIT_MS: Record<CustomUnit, number> = {
  m: 60_000,
  h: 3_600_000,
  d: 86_400_000,
};

export function customDurationMs(custom: CustomWindow): number {
  return custom.value * UNIT_MS[custom.unit];
}

export function isValidCustomWindow(custom: CustomWindow | null | undefined): custom is CustomWindow {
  if (!custom) return false;
  if (!Number.isInteger(custom.value) || custom.value <= 0) return false;
  if (custom.unit !== 'm' && custom.unit !== 'h' && custom.unit !== 'd') return false;
  const ms = customDurationMs(custom);
  return ms >= CUSTOM_MIN_MS && ms <= CUSTOM_MAX_MS;
}

export function parseCustomParam(raw: string | null | undefined): CustomWindow | null {
  if (!raw) return null;
  const match = /^(\d+)([mhd])$/.exec(raw.trim());
  if (!match) return null;
  const parsed: CustomWindow = { value: Number(match[1]), unit: match[2] as CustomUnit };
  return isValidCustomWindow(parsed) ? parsed : null;
}

export function formatCustomParam(custom: CustomWindow): string {
  return `${custom.value}${custom.unit}`;
}

export function normalizeWindowSpec(spec: StatsRange | StatsWindowSpec): StatsWindowSpec {
  if (typeof spec === 'string') return { range: spec };
  if (spec.range === 'custom' && !isValidCustomWindow(spec.custom)) {
    return { range: DEFAULT_STATS_RANGE };
  }
  return spec;
}

export function windowStorageKey(spec: StatsRange | StatsWindowSpec): string {
  const normalized = normalizeWindowSpec(spec);
  if (normalized.range === 'custom' && normalized.custom) {
    return `custom:${formatCustomParam(normalized.custom)}`;
  }
  return normalized.range;
}

export function windowDurationMs(spec: StatsRange | StatsWindowSpec): number | null {
  const normalized = normalizeWindowSpec(spec);
  if (normalized.range === '1h') return 3_600_000;
  if (normalized.range === '24h' || normalized.range === 'today') return 86_400_000;
  if (normalized.range === '7d') return 7 * 86_400_000;
  if (normalized.range === '30d') return 30 * 86_400_000;
  if (normalized.range === 'custom' && normalized.custom) return customDurationMs(normalized.custom);
  return null;
}

export function shouldUseWeekdayHeatmap(spec: StatsRange | StatsWindowSpec): boolean {
  const normalized = normalizeWindowSpec(spec);
  if (normalized.range === 'all' || normalized.range === '7d' || normalized.range === '30d') return true;
  if (normalized.range === 'custom' && normalized.custom) {
    return customDurationMs(normalized.custom) >= 7 * 86_400_000;
  }
  return false;
}

export function nearestCalendarRange(spec: StatsRange | StatsWindowSpec): 'today' | '7d' | '30d' | 'all' {
  const normalized = normalizeWindowSpec(spec);
  if (normalized.range === 'today' || normalized.range === '1h' || normalized.range === '24h') return 'today';
  if (normalized.range === '7d') return '7d';
  if (normalized.range === '30d') return '30d';
  if (normalized.range === 'all') return 'all';
  const ms = normalized.custom ? customDurationMs(normalized.custom) : 86_400_000;
  if (ms <= 36 * 3_600_000) return 'today';
  if (ms <= 14 * 86_400_000) return '7d';
  if (ms <= 60 * 86_400_000) return '30d';
  return 'all';
}

export function readSavedWindow(): StatsWindowSpec | null {
  try {
    const raw = localStorage.getItem(STATS_WINDOW_STORAGE_KEY);
    if (!raw) return null;
    const parsed = JSON.parse(raw) as unknown;
    if (typeof parsed === 'string') {
      if ((PRESET_RANGES as readonly string[]).includes(parsed)) return { range: parsed as PresetStatsRange };
      return null;
    }
    if (parsed && typeof parsed === 'object' && 'range' in parsed) {
      const obj = parsed as { range?: unknown; custom?: unknown };
      if (typeof obj.range === 'string' && (PRESET_RANGES as readonly string[]).includes(obj.range)) {
        return { range: obj.range as PresetStatsRange };
      }
      if (obj.range === 'custom' && isValidCustomWindow(obj.custom as CustomWindow)) {
        return { range: 'custom', custom: obj.custom as CustomWindow };
      }
    }
    return null;
  } catch {
    return null;
  }
}

export function writeSavedWindow(spec: StatsWindowSpec): void {
  try {
    if (spec.range === 'today') return; // Keep legacy URL-only calendar view out of saved rolling preference.
    localStorage.setItem(STATS_WINDOW_STORAGE_KEY, JSON.stringify(spec));
  } catch {
    /* Storage unavailable (private browsing / quota). */
  }
}

export function resolveStatsWindow(params: URLSearchParams): StatsWindowSpec {
  const rawRange = params.get('range');
  if (rawRange === 'custom') {
    const custom = parseCustomParam(params.get('window'));
    if (custom) return { range: 'custom', custom };
  }
  if (rawRange && (['1h', '24h', '7d', '30d', 'all', 'today'] as readonly string[]).includes(rawRange)) {
    return { range: rawRange as StatsRange };
  }
  return readSavedWindow() ?? { range: DEFAULT_STATS_RANGE };
}

export function windowQueryParams(spec: StatsWindowSpec, origin: TurnOrigin | ''): string {
  const parts = [`range=${encodeURIComponent(spec.range)}`];
  if (spec.range === 'custom' && spec.custom) {
    parts.push(`window=${encodeURIComponent(formatCustomParam(spec.custom))}`);
  }
  if (origin) parts.push(`origin=${encodeURIComponent(origin)}`);
  return `?${parts.join('&')}`;
}

/**
 * Compute RFC 3339 UTC `[start, end]` bounds for a rolling custom window ending at `now`.
 * When the duration is a clean multiple of the window's bucket step (5m or 1h), aligns `start`
 * to the round bucket boundary so only the last bucket is partial (matching 1h/24h presets).
 */
export function computeCustomBounds(custom: CustomWindow, now = new Date()): { start: string; end: string } {
  const ms = customDurationMs(custom);
  const endMs = Math.floor(+now / 1000) * 1000;
  let startMs = endMs - ms;
  if (ms <= 2 * 3_600_000 && ms % (5 * 60_000) === 0) {
    const step = 5 * 60_000;
    const floored = Math.floor(endMs / step) * step;
    const count = Math.round(ms / step);
    startMs = floored === endMs ? endMs - ms : floored - (count - 1) * step;
  } else if (ms > 2 * 3_600_000 && ms <= 48 * 3_600_000 && ms % 3_600_000 === 0) {
    const step = 3_600_000;
    const floored = Math.floor(endMs / step) * step;
    const count = Math.round(ms / step);
    startMs = floored === endMs ? endMs - ms : floored - (count - 1) * step;
  }
  if (endMs - startMs < CUSTOM_MIN_MS) startMs = endMs - CUSTOM_MIN_MS;
  if (endMs - startMs > CUSTOM_MAX_MS) startMs = endMs - CUSTOM_MAX_MS;
  return {
    start: new Date(startMs).toISOString().replace(/\.\d{3}Z$/, 'Z'),
    end: new Date(endMs).toISOString().replace(/\.\d{3}Z$/, 'Z'),
  };
}

export function buildStatsSummaryQuery(spec: StatsRange | StatsWindowSpec, timeZone: string, origin: TurnOrigin | '' = '', now = new Date()): string {
  const normalized = normalizeWindowSpec(spec);
  const query = new URLSearchParams();
  query.set('range', normalized.range);
  query.set('tz', timeZone);
  if (normalized.range === 'custom' && normalized.custom) {
    const { start, end } = computeCustomBounds(normalized.custom, now);
    query.set('start', start);
    query.set('end', end);
  }
  if (origin) query.set('origin', origin);
  return `api/stats/summary?${query.toString()}`;
}

export function customWindowLabel(custom: CustomWindow, t: ReturnType<typeof useI18n>['t'] = translate): string {
  if (custom.unit === 'm') return t('desktopDevices.customLabelMinutes', { count: custom.value });
  if (custom.unit === 'h') return t('desktopDevices.customLabelHours', { count: custom.value });
  return t('desktopDevices.customLabelDays', { count: custom.value });
}

export function rangeDisplayLabel(spec: StatsRange | StatsWindowSpec, t: ReturnType<typeof useI18n>['t'] = translate, full = false): string {
  const normalized = normalizeWindowSpec(spec);
  if (normalized.range === '1h') return t(full ? 'desktopDevices.last1hFull' : 'desktopDevices.range1h');
  if (normalized.range === '24h') return t(full ? 'desktopDevices.last24hFull' : 'desktopDevices.range24h');
  if (normalized.range === '7d') return t(full ? 'desktopDevices.last7dFull' : 'desktopDevices.range7d');
  if (normalized.range === '30d') return t(full ? 'desktopDevices.last30dFull' : 'desktopDevices.range30d');
  if (normalized.range === 'all') return t('desktopDevices.allTime');
  if (normalized.range === 'today') return t('desktopDevices.today');
  return normalized.custom ? customWindowLabel(normalized.custom, t) : t('desktopDevices.customRange');
}

/* ---------- Time-bucket axis & tooltip formatting ---------- */

export interface BucketMeta {
  key: string;
  start?: string;
  end?: string;
  partial?: boolean;
}

const localPartsFormatters = new Map<string, Intl.DateTimeFormat>();
function localParts(iso: string, timeZone: string) {
  let fmt = localPartsFormatters.get(timeZone);
  if (!fmt) {
    fmt = new Intl.DateTimeFormat('en-GB', {
      timeZone,
      year: 'numeric',
      month: '2-digit',
      day: '2-digit',
      hour: '2-digit',
      minute: '2-digit',
      hourCycle: 'h23',
      timeZoneName: 'short',
    });
    localPartsFormatters.set(timeZone, fmt);
  }
  const parts = fmt.formatToParts(new Date(iso));
  const get = (type: string) => parts.find(p => p.type === type)?.value ?? '';
  const year = get('year');
  const month = get('month');
  const day = get('day');
  const hour = get('hour') === '24' ? '00' : get('hour');
  const minute = get('minute');
  const tzName = get('timeZoneName');
  return {
    dateIso: `${year}-${month}-${day}`,
    md: `${month}/${day}`,
    hm: `${hour}:${minute}`,
    hour,
    minute,
    tzName,
  };
}

function bucketStartIso(bucket: BucketMeta): string | null {
  if (bucket.start && Number.isFinite(Date.parse(bucket.start))) return bucket.start;
  if (bucket.key.includes('T') && Number.isFinite(Date.parse(bucket.key))) return bucket.key;
  return null;
}

export function isIsoBucketSeries(buckets: readonly BucketMeta[]): boolean {
  return buckets.some(b => bucketStartIso(b) != null);
}

/** Detect local date+hour collisions (DST fall-back) so tooltips can show EDT/EST. */
export function duplicateLocalBucketKeys(buckets: readonly BucketMeta[], timeZone: string): Set<string> {
  const counts = new Map<string, number>();
  for (const b of buckets) {
    const iso = bucketStartIso(b);
    if (!iso) continue;
    const p = localParts(iso, timeZone);
    const stamp = `${p.dateIso} ${p.hm}`;
    counts.set(stamp, (counts.get(stamp) ?? 0) + 1);
  }
  const dupes = new Set<string>();
  for (const [k, c] of counts) if (c > 1) dupes.add(k);
  return dupes;
}

export function spansMultipleLocalDates(buckets: readonly BucketMeta[], timeZone: string): boolean {
  let first: string | null = null;
  for (const b of buckets) {
    const iso = bucketStartIso(b);
    const d = iso ? localParts(iso, timeZone).dateIso : /^\d{4}-\d{2}-\d{2}$/.test(b.key) ? b.key : null;
    if (!d) continue;
    if (first == null) first = d;
    else if (d !== first) return true;
  }
  return false;
}

export function isMidnightBoundary(buckets: readonly BucketMeta[], index: number, timeZone: string): boolean {
  if (index <= 0 || index >= buckets.length) return false;
  const curIso = bucketStartIso(buckets[index]!);
  const prevIso = bucketStartIso(buckets[index - 1]!);
  if (!curIso || !prevIso) return false;
  return localParts(curIso, timeZone).dateIso !== localParts(prevIso, timeZone).dateIso;
}

export function formatBucketTick(
  bucket: BucketMeta,
  index: number,
  buckets: readonly BucketMeta[],
  granularity: SeriesGranularity,
  timeZone: string,
  t: ReturnType<typeof useI18n>['t'] = translate,
): string {
  const isLast = index === buckets.length - 1;
  const iso = bucketStartIso(bucket);
  const midnight = isMidnightBoundary(buckets, index, timeZone);
  const prevWasMidnight = index > 1 && isMidnightBoundary(buckets, index - 1, timeZone);
  if (isLast && bucket.partial) {
    if ((midnight || prevWasMidnight) && iso && (granularity === 'hour' || granularity === '5m')) {
      return `${localParts(iso, timeZone).md} ${t('desktopDevices.nowLabel')}`;
    }
    return t('desktopDevices.nowLabel');
  }
  if (iso && (granularity === '5m' || granularity === 'hour' || granularity === '6h')) {
    const p = localParts(iso, timeZone);
    if (granularity === '6h') {
      return p.hour === '00' || midnight || buckets.length > 16 ? p.md : `${p.md} ${p.hour}:00`;
    }
    if (midnight) return `${p.md} ${p.hm}`;
    return p.hm;
  }
  if (granularity === 'hour') return `${bucket.key}:00`;
  if (granularity === 'month') return bucket.key;
  return bucket.key.slice(5).replace('-', '/');
}

/**
 * Pick non-overlapping x-axis tick indices.
 * Always keeps the rightmost bucket ("Now"), prioritizes midnight date crossings on
 * sub-day charts, and keeps ticks spaced cleanly for the available SVG plot width.
 */
export function selectVisibleTicks(
  buckets: readonly BucketMeta[],
  granularity: SeriesGranularity,
  timeZone: string,
  plotWidth = 560,
): Set<number> {
  const total = buckets.length;
  const chosen = new Set<number>();
  if (total === 0) return chosen;
  if (total === 1) { chosen.add(0); return chosen; }

  const minGapPx = granularity === 'hour' || granularity === '5m' ? 62 : granularity === '6h' ? 54 : 50;
  const lastBucket = buckets[total - 1]!;
  const lastHasDatePrefix =
    Boolean(lastBucket.partial) &&
    (granularity === 'hour' || granularity === '5m') &&
    (isMidnightBoundary(buckets, total - 1, timeZone) || (total > 2 && isMidnightBoundary(buckets, total - 2, timeZone)));
  const lastGapPx = lastHasDatePrefix ? Math.max(minGapPx, 86) : minGapPx;
  const xAt = (idx: number) => ((idx + 0.5) / total) * plotWidth;
  const fits = (idx: number, gap = minGapPx, customLastGap = lastGapPx) => {
    const x = xAt(idx);
    for (const existing of chosen) {
      const req = existing === total - 1 ? customLastGap : gap;
      if (Math.abs(xAt(existing) - x) < req) return false;
    }
    return true;
  };

  // 1. Always show the right edge ("Now" or end bucket).
  chosen.add(total - 1);

  // 2. Prioritize midnight crossings on sub-day granularities (24h date boundary, 7d daily boundaries).
  // Allow a slightly tighter 44px clearance against the right-anchored "Now" label so 00:00 at 02:xx still shows.
  if (granularity === '6h') {
    for (let i = 0; i < total - 1; i++) {
      const iso = bucketStartIso(buckets[i]!);
      if (iso && (localParts(iso, timeZone).hour === '00' || isMidnightBoundary(buckets, i, timeZone))) {
        if (fits(i, 44, 44)) chosen.add(i);
      }
    }
  } else if (granularity === 'hour' || granularity === '5m') {
    for (let i = 1; i < total - 1; i++) {
      if (isMidnightBoundary(buckets, i, timeZone) && fits(i, 44, lastHasDatePrefix ? lastGapPx : 44)) chosen.add(i);
    }
  }

  // 3. Add the left edge if it doesn't crowd a midnight tick.
  if (fits(0)) chosen.add(0);

  // 4. Fill intermediate evenly spaced ticks.
  const targetCount = Math.max(3, Math.min(7, Math.floor(plotWidth / minGapPx)));
  const stride = Math.max(1, Math.round((total - 1) / (targetCount - 1)));
  for (let i = stride; i < total - 1; i += stride) {
    if (fits(i)) chosen.add(i);
  }
  return chosen;
}

export function formatBucketFullLabel(
  bucket: BucketMeta,
  granularity: SeriesGranularity,
  timeZone: string,
  t: ReturnType<typeof useI18n>['t'] = translate,
  options?: { multiDay?: boolean; duplicates?: ReadonlySet<string> },
): string {
  const iso = bucketStartIso(bucket);
  const partialTag = bucket.partial ? ` (${t('desktopDevices.partialBucketTag')})` : '';
  if (iso && (granularity === '5m' || granularity === 'hour' || granularity === '6h')) {
    const startP = localParts(iso, timeZone);
    const endText = bucket.partial
      ? t('desktopDevices.nowLabel')
      : bucket.end && Number.isFinite(Date.parse(bucket.end))
        ? localParts(bucket.end, timeZone).hm
        : '';
    const prefix = options?.multiDay || granularity === '6h' ? `${startP.md} ` : '';
    const stamp = `${startP.dateIso} ${startP.hm}`;
    const tzSuffix = options?.duplicates?.has(stamp) && startP.tzName ? ` ${startP.tzName}` : '';
    const span = endText ? `${startP.hm}–${endText}` : startP.hm;
    return `${prefix}${span}${tzSuffix}${partialTag}`;
  }
  if (granularity === 'hour') {
    const h = Number(bucket.key);
    if (Number.isFinite(h)) {
      return `${String(h).padStart(2, '0')}:00–${String(h + 1).padStart(2, '0')}:00${partialTag}`;
    }
    return `${bucket.key}:00${partialTag}`;
  }
  return `${bucket.key}${partialTag}`;
}

/** Local date string (YYYY-MM-DD) for a bucket key, supporting both ISO UTC keys and YYYY-MM-DD keys. */
export function bucketLocalDate(key: string, timeZone: string): string {
  if (key.includes('T') && Number.isFinite(Date.parse(key))) {
    return dateKey(new Date(key), timeZone);
  }
  return key.slice(0, 10);
}
