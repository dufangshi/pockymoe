import { translate } from '@pockymoe/thread-ui/i18n';
import { ErrorMark } from '@pockymoe/thread-ui';
import { useEffect, useState, type ReactNode } from 'react';
import {
  connectionErrorMessage,
  errorCode,
  refusedPlan,
  type RemovalDependency,
  type RemovalPlan,
} from '../lib/connections';
import type { ConnectionCatalogStore } from '../lib/useConnectionCatalog';
import { useModelText } from '../lib/upstreamI18n';
import { harnessLabels } from './ConnectionModels';
import { FormDialog } from './FormDialog';
import { SettingsSkeleton } from './SettingsSkeleton';

const NAMED_THREADS = 5;

function Section({ title, children }: { title: string; children: ReactNode }) {
  return (
    <section className="mt-3">
      <h3 className="text-xs font-semibold text-[var(--theme-fg-muted)]">
        {title}
      </h3>
      <ul className="mt-1.5 divide-y divide-[var(--theme-border)] rounded-xl border border-[var(--theme-border)] px-3">
        {children}
      </ul>
    </section>
  );
}

/** What is affected, then what happens to it; the two wrap apart on a phone. */
function Row({ name, effect, warn }: { name: string; effect?: string; warn?: boolean }) {
  return (
    <li className="flex flex-wrap items-baseline justify-between gap-x-3 gap-y-0.5 py-2 text-xs leading-5">
      <span className="min-w-0 break-words font-medium">{name}</span>
      {effect && (
        <span
          className={
            warn
              ? 'text-[var(--status-warning-fg,var(--theme-fg))]'
              : 'text-[var(--theme-fg-muted)]'
          }
        >
          {effect}
        </span>
      )}
    </li>
  );
}

/**
 * Removing a connection shows what uses it first. The button then carries out
 * exactly the plan on screen: the device refuses when something changed since.
 */
export function ConnectionRemoveDialog({
  api,
  id,
  name,
  harnessNames,
  onClose,
  onRemoved,
}: {
  api: ConnectionCatalogStore['api'];
  id: string;
  name: string;
  harnessNames: Record<string, string>;
  onClose: () => void;
  onRemoved: (notice: string) => void;
}) {
  const text = useModelText();
  // undefined: still reading. null: a Supervisor that cannot say (it refuses by itself).
  const [plan, setPlan] = useState<RemovalPlan | null>();
  const [loadError, setLoadError] = useState('');
  const [attempt, setAttempt] = useState(0);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  useEffect(() => {
    let current = true;
    setLoadError('');
    api.removal(id).then(
      (value) => current && setPlan(value),
      (e: unknown) =>
        current &&
        setLoadError(connectionErrorMessage(e, text('removeCheckFailed'))),
    );
    return () => {
      current = false;
    };
    // `text` changes with every render; only the connection and a retry reload.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [api, id, attempt]);

  const label = (harness?: string | null) =>
    harness ? (harnessNames[harness] ?? harnessLabels[harness] ?? harness) : '';
  const effect = (d: RemovalDependency) => {
    switch (d.kind) {
      case 'default':
        return text(d.signInRequired ? 'removeSignIn' : 'removeDefault');
      case 'group':
        return text(d.signInRequired ? 'removeGroupSignIn' : 'removeGroup');
      case 'threadSource':
        return text('removeThreadSource');
      case 'setting':
        return text('removeChooseAgain');
      default:
        return text('removeRoute');
    }
  };
  const blocked = plan?.plugins.length
    ? text('removePlugins', { names: plan.plugins.join(', ') })
    : '';
  const threads = plan?.threads ?? [];
  const hidden =
    Math.max(0, threads.length - NAMED_THREADS) + (plan?.moreThreads ?? 0);
  const templates = plan?.templates ?? [];

  async function remove() {
    setBusy(true);
    setError('');
    try {
      await api.remove(id, plan ?? null);
      const signIn = (plan?.dependencies ?? [])
        .filter((d) => d.signInRequired)
        .map((d) => label(d.harness));
      onRemoved(
        signIn.length
          ? text('removedSignIn', { name, names: signIn.join(', ') })
          : plan?.inUse
            ? text('removedReset', { name })
            : translate('settings.connRemoved', { name }),
      );
    } catch (e) {
      const latest = refusedPlan(e);
      if (latest) setPlan(latest);
      const code = errorCode(e);
      setError(
        latest && (code === 'impact_changed' || code === 'connection_in_use')
          ? text('removeChanged')
          : latest && code === 'harness_busy'
            ? text('removeBusy')
            : connectionErrorMessage(e, translate('settings.connRemoveFailed')),
      );
      setBusy(false);
    }
  }

  return (
    <FormDialog
      secondary
      focusCancel
      title={translate('settings.connRemoveTitle')}
      busy={busy}
      onClose={onClose}
    >
      <p className="break-words text-sm font-medium leading-6">{name}</p>
      {plan === undefined ? (
        loadError ? (
          // Nothing could be read, so nothing can be agreed to: an obvious Retry.
          <div className="my-3 flex items-center gap-1">
            <button
              type="button"
              className="host-secondary-button min-h-10 rounded-lg border px-3 text-xs sm:min-h-9"
              onClick={() => setAttempt((value) => value + 1)}
            >
              {translate('settings.connRetry')}
            </button>
            <ErrorMark message={loadError} />
          </div>
        ) : (
          <SettingsSkeleton rows={2} label={text('removeChecking')} className="mt-3" />
        )
      ) : (
        <>
          <p className="mt-1 text-sm leading-6 text-[var(--theme-fg-muted)]">
            {plan === null
              ? translate('settings.connRemoveHint')
              : // The reason it cannot go on is the one thing to read here.
                blocked ||
                text(
                  plan.inUse || plan.dependencies.length
                    ? 'removeInUse'
                    : 'removeUnused',
                )}
          </p>
          {plan && plan.dependencies.length > 0 && (
            <Section title={text('removeChanges')}>
              {plan.dependencies.map((d) => (
                <Row
                  key={`${d.kind}:${d.harness ?? d.setting}`}
                  name={
                    d.kind === 'setting'
                      ? text('removeTextGeneration')
                      : label(d.harness)
                  }
                  effect={effect(d)}
                  warn={!!d.signInRequired || d.kind === 'setting'}
                />
              ))}
            </Section>
          )}
          {threads.length + hidden > 0 && (
            <Section
              title={text('removeThreads', {
                count: threads.length + (plan?.moreThreads ?? 0),
              })}
            >
              {threads.slice(0, NAMED_THREADS).map((thread) => (
                <Row
                  key={thread.threadId}
                  name={thread.title}
                  effect={text(
                    thread.pinned ? 'removeThreadPinned' : 'removeThreadDefault',
                  )}
                  warn={!!thread.pinned}
                />
              ))}
              {hidden > 0 && (
                <Row name={text('removeMoreThreads', { count: hidden })} />
              )}
            </Section>
          )}
          {templates.length > 0 && (
            <p className="mt-3 break-words text-xs leading-5 text-[var(--theme-fg-muted)]">
              {text('removeTemplates', { names: templates.join(', ') })}
            </p>
          )}
        </>
      )}
      <div className="form-dialog-actions">
        <button
          type="button"
          data-dialog-cancel
          className="host-secondary-button min-h-10 rounded-lg border px-3 text-[13px] sm:min-h-9"
          disabled={busy}
          onClick={onClose}
        >
          {translate('settings.connCancel')}
        </button>
        <button
          type="button"
          className="min-h-10 rounded-lg border border-[var(--status-danger-border,var(--status-danger-fg))] bg-[var(--status-danger-bg,transparent)] px-3 text-[13px] font-semibold text-[var(--status-danger-fg)] disabled:opacity-40 sm:min-h-9"
          disabled={busy || plan === undefined || !!blocked}
          onClick={() => void remove()}
        >
          {busy
            ? translate('settings.connRemoving')
            : plan?.inUse
              ? text('removeForce')
              : translate('settings.connRemoveHere')}
        </button>
        {error && !busy && <ErrorMark message={error} />}
      </div>
    </FormDialog>
  );
}
