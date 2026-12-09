import { getLocale, translate } from '@pockymoe/thread-ui/i18n';

const MINUTE = 60_000, HOUR = 60 * MINUTE, DAY = 24 * HOUR;

/** Each unit is used below the next limit. */
const UNITS: Array<[Intl.RelativeTimeFormatUnit, number, number]> = [
  ['minute', MINUTE, HOUR],
  ['hour', HOUR, DAY],
  ['day', DAY, 7 * DAY],
  ['week', 7 * DAY, 30 * DAY],
  ['month', 30 * DAY, 365 * DAY],
  ['year', 365 * DAY, Infinity],
];

/** "2 hours ago", "3 months ago", in the reader's language; null for a missing time. */
export function relativeTime(value: string | null | undefined, now = Date.now()): string | null {
  const time = value ? Date.parse(value) : NaN;
  if (!Number.isFinite(time)) return null;
  const elapsed = time - now;
  if (Math.abs(elapsed) < MINUTE) return translate('files.justNow');
  const [unit, size] = UNITS.find(([, , below]) => Math.abs(elapsed) < below)!;
  return new Intl.RelativeTimeFormat(getLocale(), { numeric: 'auto' }).format(Math.round(elapsed / size), unit);
}

/** The full date and time, for a hover or a tap on a relative time. */
export function exactTime(value: string | null | undefined): string | null {
  const time = value ? Date.parse(value) : NaN;
  return Number.isFinite(time) ? new Date(time).toLocaleString(getLocale()) : null;
}
