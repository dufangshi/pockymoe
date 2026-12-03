import type { ReactNode } from 'react';
import { Check } from 'lucide-react';
import { formatNumber, getLocale } from '@pockymoe/thread-ui/i18n';
import type { EnvironmentLimits } from '../../lib/environmentApi';
import { environmentText as t, type EnvironmentMessage } from '../../lib/environmentI18n';
import { environmentStateKey, gibValue } from './model';

/** A list time: minutes, 24-hour, "today" for today. */
export function listTimeText(value: string) {
  const date = new Date(value);
  if (Number.isNaN(date.getTime())) return value;
  const locale = getLocale();
  const clock = date.toLocaleTimeString(locale, { hour: '2-digit', minute: '2-digit', hour12: false });
  return date.toDateString() === new Date().toDateString()
    ? t('today', { time: clock })
    : `${date.toLocaleDateString(locale, { month: 'short', day: 'numeric' })} ${clock}`;
}

/** {@link listTimeText} in a `<time>`; the full time is its title. */
export function ListTime({ value }: { value: string }) {
  const date = new Date(value);
  return <time dateTime={value} title={Number.isNaN(date.getTime()) ? undefined : date.toLocaleString(getLocale())}>{listTimeText(value)}</time>;
}

/** Sandbox lifecycle mark (docs/ui-principles.md §6): never a thread status, always followed by the state's name. */
export function EnvironmentStateMark({ state, label }: { state: string; label?: string }) {
  const key = environmentStateKey(state);
  return <span className="env-state" data-state={key}><span className="env-state-mark" aria-hidden="true" />{label ?? t(key)}</span>;
}

export function SectionHeading({ id, title, count, children }: { id?: string; title: string; count?: number | undefined; children?: ReactNode }) {
  return <header className="env-heading">
    <h3 id={id}>{title}{count !== undefined && count > 0 && <span className="env-heading-count">{formatNumber(count)}</span>}</h3>
    {children && <div className="env-heading-actions">{children}</div>}
  </header>;
}

/** One label/value line of a fact list; the value column takes the rest. */
export function Fact({ label, children, note }: { label: ReactNode; children: ReactNode; note?: ReactNode }) {
  return <div className="env-fact"><dt>{label}</dt><dd>{children}{note && <small className="env-note">{note}</small>}</dd></div>;
}

export function Tag({ tone = 'neutral', children }: { tone?: 'neutral' | 'warning' | 'success' | 'danger' | 'accent'; children: ReactNode }) {
  return <span className="env-tag" data-tone={tone}>{children}</span>;
}

/** Limits as labelled chips (a number never stands alone, UI §13); "Verified"
    when the running container enforces exactly these values. */
export function LimitChips({ limits, observed }: { limits: EnvironmentLimits; observed?: EnvironmentLimits | null | undefined }) {
  const verified = !!observed && sameLimits(observed, limits);
  const chips: [EnvironmentMessage, string][] = [
    ['chipCpu', formatNumber(limits.cpu)],
    ['chipMemory', t('gibUnit', { n: formatNumber(gibValue(limits.memoryBytes)) })],
    ['chipProcesses', formatNumber(limits.pids)],
    ['chipFiles', formatNumber(limits.nofile)],
  ];
  return <dl className="env-chips" aria-label={t('limitsLabel')}>
    {chips.map(([label, value]) => <div key={label} className="env-chip"><dt>{t(label)}</dt><dd>{value}</dd></div>)}
    {verified && <div className="env-chip is-verified" title={t('observedVerified')}><dt className="sr-only">{t('observedLimits')}</dt><dd><Check aria-hidden="true" />{t('verified')}</dd></div>}
  </dl>;
}

export function limitsText(value: EnvironmentLimits) {
  return t('limitsLine', { cpu: formatNumber(value.cpu), memory: formatNumber(gibValue(value.memoryBytes)), pids: formatNumber(value.pids), nofile: formatNumber(value.nofile) });
}

export const sameLimits = (a: EnvironmentLimits, b: EnvironmentLimits) =>
  a.cpu === b.cpu && a.memoryBytes === b.memoryBytes && a.pids === b.pids && a.nofile === b.nofile;
