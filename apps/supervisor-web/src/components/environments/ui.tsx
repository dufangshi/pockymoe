import { useEffect, useState, type ReactNode } from 'react';
import { Check } from 'lucide-react';
import { formatNumber, getLocale } from '@pockymoe/thread-ui/i18n';
import type { ThreadDto } from '../../../../../packages/shared/src/index';
import { deviceRequest } from '../../lib/api';
import type { EnvironmentLimits, EnvironmentRequestDto, EnvironmentState } from '../../lib/environmentApi';
import { environmentText as t, type EnvironmentMessage } from '../../lib/environmentI18n';
import { environmentRequestText as rt } from '../../lib/environmentRequestI18n';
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

/** Thread titles on a device, so rows name a thread instead of showing a bare ID. */
export function useThreadTitles(deviceId: string | null | undefined, enabled = true) {
  const [titles, setTitles] = useState<Record<string, string>>({});
  useEffect(() => {
    if (!enabled) return;
    const controller = new AbortController();
    deviceRequest<ThreadDto[]>(deviceId, 'api/threads?includeAgentThreads=true', { cache: 'no-store', signal: controller.signal })
      .then((threads) => setTitles(Object.fromEntries(threads.filter((thread) => thread.title).map((thread) => [thread.id, thread.title as string]))))
      .catch(() => undefined);
    return () => controller.abort();
  }, [deviceId, enabled]);
  return titles;
}

/** A thread named by its title, or by a labelled short ID while titles load. */
export function ThreadRef({ threadId, title }: { threadId: string; title?: string | undefined }) {
  return title
    ? <span className="env-thread-ref" title={title}>{title}</span>
    : <span className="env-thread-ref" title={threadId}>{t('threadLabel', { id: threadId.slice(0, 8) })}</span>;
}

/** Environment lifecycle mark (docs/ui-principles.md §6, «隔离环境状态»): its own
    shapes, never a thread status, always followed by the state's name. */
export function EnvironmentStateMark({ state, label }: { state: EnvironmentState | string; /** Another lifecycle's word for this shape (a sandbox's). */ label?: string }) {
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

/** Request states use the thread marks: waiting for you, working, failed. */
export function requestMark(state: EnvironmentRequestDto['state']) {
  return state === 'pending' ? 'waiting' : state === 'failed' ? 'failed' : state === 'waitingIdle' || state === 'provisioning' ? 'running' : 'idle';
}
export const requestActive = (state: EnvironmentRequestDto['state']) => ['pending', 'waitingIdle', 'provisioning', 'failed'].includes(state);

const STEPS = ['stepApprove', 'stepIdle', 'stepMigrate', 'stepReady'] as const;
/** Approve → wait for idle → migrate → isolated. Rejected or cancelled requests have no progress. */
export function MigrationSteps({ state }: { state: EnvironmentRequestDto['state'] }) {
  const current = { pending: 0, waitingIdle: 1, provisioning: 2, failed: 2, ready: 4 }[state as string];
  if (current === undefined) return null;
  return <ol className="env-steps" aria-label={rt('progress')}>
    {STEPS.map((step, index) => {
      const status = index < current ? 'done' : index === current ? (state === 'failed' ? 'failed' : 'current') : 'next';
      return <li key={step} data-step={status} aria-current={status === 'current' || status === 'failed' ? 'step' : undefined}>
        <span className="env-step-dot" aria-hidden="true">{status === 'done' && <Check />}</span>
        <span>{rt(step)}</span>
        {status !== 'next' && <span className="sr-only">{rt(status === 'done' ? 'stepDone' : status === 'failed' ? 'stepFailed' : 'stepCurrent')}</span>}
      </li>;
    })}
  </ol>;
}
