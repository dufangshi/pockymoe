import { useEffect, useRef, useState } from 'react';
import { confirmAsync, ErrorMark } from '@pockymoe/thread-ui';
import { translate, useI18n } from '@pockymoe/thread-ui/i18n';
import { relayModeActive } from '../lib/api';
import { preferencesText, type PreferencesMessage } from '../lib/preferencesI18n';
import { exactTime, relativeTime } from '../lib/relativeTime';
import { useTabSyncSettings } from '../lib/tabSync';
import { onTourRoute } from '../lib/tourSandbox/tourDevice';

type Sync = ReturnType<typeof useTabSyncSettings>;
type Layout = Awaited<ReturnType<Sync['history']>>[number];
type Backup = Awaited<ReturnType<Sync['otherBackups']>>[number];

const PAGE = 8;
const STATUS: Record<Sync['status'], PreferencesMessage> = {
  loading: 'tabSyncLoading', synced: 'tabSyncSynced', pending: 'tabSyncPending', offline: 'tabSyncOffline', unavailable: 'tabSyncUnavailable',
};
const MODES = [['shared', 'tabSyncShared'], ['independent', 'tabSyncIndependent']] as const;

const tabCount = (count: number) => count === 1 ? preferencesText('tabHistoryOne') : preferencesText('tabHistoryCount').replace('{count}', String(count));
const detailOf = (cause: unknown) => cause instanceof Error && cause.message ? cause.message : undefined;

/** Tabs are kept in the account only with a relay, and never for the tour's sample device. */
export function TabSyncSettings() {
  return relayModeActive() && !onTourRoute() ? <AccountTabSync /> : null;
}

function AccountTabSync() {
  useI18n();
  const sync = useTabSyncSettings();
  const unavailable = sync.status === 'unavailable';
  // The relay keeps what was saved and refuses more: waiting alone will not help.
  const full = sync.full && sync.status === 'pending';
  return (
    <section className="settings-section" aria-labelledby="tab-sync-title">
      <div className="settings-row">
        <div className="settings-row-copy">
          <h3 className="settings-section-title" id="tab-sync-title">{preferencesText('tabSync')}</h3>
          <p className="settings-hint settings-row-desc">{preferencesText(sync.mode === 'shared' ? 'tabSyncSharedHint' : 'tabSyncIndependentHint')}</p>
          {/* What leaves this browser and what stays (§15): a note, never hidden by a pack. */}
          <p className="settings-note settings-row-desc">{preferencesText('tabSyncScope')}</p>
        </div>
        <div className="settings-row-control">
          <div className="product-segmented grid w-full grid-cols-2 sm:w-auto" role="radiogroup" aria-label={preferencesText('tabSyncMode')}>
            {MODES.map(([mode, label]) => (
              <label className="product-segment min-h-10 cursor-pointer" key={mode}>
                <input className="sr-only" type="radio" name="settings-tab-sync" value={mode} checked={sync.mode === mode}
                  disabled={unavailable || sync.status === 'loading'} onChange={() => sync.setMode(mode)} />
                <span>{preferencesText(label)}</span>
              </label>
            ))}
          </div>
        </div>
      </div>
      <div className="flex items-center gap-1">
        <p role="status" className="text-xs text-[var(--theme-fg-muted)]">{preferencesText(full ? 'tabSyncFull' : STATUS[sync.status])}</p>
        {unavailable ? <ErrorMark kind="unavailable" message={preferencesText('tabSyncUnavailableReason')} /> : null}
        {full ? <ErrorMark message={preferencesText('tabSyncFullReason')} /> : null}
      </div>
      {unavailable ? null : <LegacyTabs sync={sync} />}
      {unavailable || sync.mode !== 'independent' ? null : <OtherBackups sync={sync} />}
      {/* What a layout holds depends on the mode, so each mode reads and asks for itself. */}
      {unavailable ? null : <LayoutHistory key={sync.mode} sync={sync} />}
    </section>
  );
}

/** Tabs from before sync that may belong to another account: the reader asks for them, and their devices confirm access. */
function LegacyTabs({ sync }: { sync: Sync }) {
  const [busy, setBusy] = useState(false);
  const [result, setResult] = useState<{ imported: number; left: number } | null>(null);
  const [error, setError] = useState<{ detail: string | undefined } | null>(null);

  async function importTabs() {
    setBusy(true); setResult(null); setError(null);
    try { setResult(await sync.importLegacy()); }
    catch (cause) { setError({ detail: detailOf(cause) }); }
    finally { setBusy(false); }
  }

  const done = result ? [
    preferencesText('tabLegacyDone').replace('{imported}', String(result.imported)),
    result.left ? preferencesText('tabLegacyLeft').replace('{left}', String(result.left)) : '',
  ].filter(Boolean).join(' ') : '';
  // The outcome stays after the last one is imported and the row has nothing left to offer.
  if (!sync.legacyCount && !done) return null;
  return (
    <div className="grid gap-1">
      {sync.legacyCount ? (
        <div className="settings-row">
          <div className="settings-row-copy">
            <span className="settings-row-label">{preferencesText('tabLegacy').replace('{count}', String(sync.legacyCount))}</span>
            <p className="settings-note settings-row-desc">{preferencesText('tabLegacyHint')}</p>
          </div>
          <div className="settings-row-control">
            <button type="button" className="relay-button-secondary min-h-10" disabled={busy || sync.status === 'offline' || sync.status === 'loading'} aria-busy={busy || undefined} onClick={() => void importTabs()}>
              {preferencesText(busy ? 'tabLegacyImporting' : 'tabLegacyImport')}
            </button>
            {error ? <ErrorMark message={preferencesText('tabLegacyFailed')} detail={error.detail} /> : null}
          </div>
        </div>
      ) : null}
      <p role="status" className="text-xs text-[var(--theme-fg-muted)]">{done}</p>
    </div>
  );
}

function LayoutHistory({ sync }: { sync: Sync }) {
  return (
    <AccountCopies<Layout>
      title={preferencesText('tabHistory')} hint={preferencesText('tabHistoryHint')}
      empty={preferencesText('tabHistoryEmpty')} unread={preferencesText('tabHistoryFailed')}
      ready={sync.status === 'synced'}
      read={async () => [...await sync.history()].sort((a, b) => b.revision - a.revision)}
      describe={layout => ({
        id: String(layout.revision), name: exactTime(layout.savedAt) ?? '', dateTime: layout.savedAt,
        detail: [relativeTime(layout.savedAt), tabCount(layout.count)].filter(Boolean).join(' · '),
      })}
      action={preferencesText('tabRestore')} acting={preferencesText('tabRestoring')} failed={preferencesText('tabRestoreFailed')}
      question={layout => ({
        title: preferencesText('tabRestoreTitle'),
        description: `${preferencesText(sync.mode === 'shared' ? 'tabRestoreShared' : 'tabRestoreIndependent')
          .replace('{time}', () => exactTime(layout.savedAt) ?? '').replace('{count}', tabCount(layout.count))} ${preferencesText('tabRestoreKeeps')}`,
      })}
      act={async layout => { await sync.restore(layout.revision); return preferencesText('tabRestored'); }}
    />
  );
}

/** A browser whose data was cleared, or a replaced one, comes back with a new ID: its own tabs are found here. */
function OtherBackups({ sync }: { sync: Sync }) {
  return (
    <AccountCopies<Backup>
      title={preferencesText('tabBackups')} hint={preferencesText('tabBackupsHint')}
      empty={preferencesText('tabBackupsEmpty')} unread={preferencesText('tabBackupsFailed')}
      ready={sync.status === 'synced'}
      read={() => sync.otherBackups()}
      describe={backup => ({ id: backup.id, name: backup.preview, detail: tabCount(backup.count) })}
      action={preferencesText('tabBackupAdd')} acting={preferencesText('tabBackupAdding')} failed={preferencesText('tabBackupAddFailed')}
      question={backup => ({
        title: preferencesText('tabBackupTitle'),
        description: preferencesText('tabBackupDescription').replace('{count}', tabCount(backup.count)).replace('{preview}', () => backup.preview),
      })}
      act={async backup => {
        const added = await sync.importBackup(backup.id);
        return added ? preferencesText('tabBackupAdded').replace('{count}', String(added)) : preferencesText('tabBackupNone');
      }}
    />
  );
}

/** Copies kept in the account, read when opened. Using one asks first, and the question goes when its list does. */
function AccountCopies<T>({ title, hint, empty, unread, ready, read, describe, action, acting, failed, question, act }: {
  title: string;
  hint: string;
  empty: string;
  /** The list could not be read. */
  unread: string;
  /** Tabs are synced: a copy is never applied over changes still on their way. */
  ready: boolean;
  read: () => Promise<T[]>;
  describe: (copy: T) => { id: string; name: string; detail: string; dateTime?: string };
  action: string;
  acting: string;
  failed: string;
  question: (copy: T) => { title: string; description: string };
  /** Answers what was done. */
  act: (copy: T) => Promise<string>;
}) {
  const [copies, setCopies] = useState<T[] | null>(null);
  const [shown, setShown] = useState(PAGE);
  const [readError, setReadError] = useState<{ detail: string | undefined } | null>(null);
  const [active, setActive] = useState<string | null>(null);
  const [done, setDone] = useState('');
  const [actError, setActError] = useState<{ detail: string | undefined } | null>(null);
  const summary = useRef<HTMLElement>(null);
  const reading = useRef(0);
  const asking = useRef<AbortController | null>(null);
  useEffect(() => () => { reading.current += 1; asking.current?.abort(); }, []);

  async function load() {
    const current = ++reading.current;
    setReadError(null);
    try {
      const next = await read();
      if (current === reading.current) setCopies(next);
    } catch (cause) {
      if (current === reading.current) setReadError({ detail: detailOf(cause) });
    }
  }

  async function use(copy: T) {
    if (asking.current) return;
    const asked = new AbortController();
    asking.current = asked;
    setDone(''); setActError(null);
    try {
      const confirmed = await confirmAsync({ ...question(copy), confirmLabel: action, tone: 'primary', signal: asked.signal });
      if (!confirmed || asked.signal.aborted) return;
      setActive(describe(copy).id);
      setDone(await act(copy));
      summary.current?.focus();
      void load();
    } catch (cause) {
      setActError({ detail: detailOf(cause) });
      // Refused because tabs changed meanwhile: another try is made from the list as it is now.
      void load();
    } finally {
      asking.current = null;
      setActive(null);
    }
  }

  return (
    <details className="settings-detail" onToggle={event => {
      if (!event.currentTarget.open) return;
      setShown(PAGE); setDone(''); setActError(null);
      void load();
    }}>
      <summary ref={summary}>{title}</summary>
      <div className="grid gap-2">
        <div className="flex min-h-6 flex-wrap items-center gap-1 text-xs text-[var(--theme-fg-muted)]">
          <p className="settings-note">{hint}</p>
          {!ready && active === null && copies?.length ? <ErrorMark kind="unavailable" message={preferencesText('tabCopiesWait')} /> : null}
          {readError ? <ErrorMark message={unread} detail={readError.detail} onRetry={() => void load()} retryLabel={translate('files.retry')} /> : null}
          {actError ? <ErrorMark message={failed} detail={actError.detail} /> : null}
          <span role="status">{done || (copies === null && !readError ? preferencesText('tabCopiesLoading') : '')}</span>
        </div>
        {copies?.length === 0 ? <p className="text-xs text-[var(--theme-fg-muted)]">{empty}</p> : null}
        {copies?.length ? (
          <ul className="grid divide-y divide-[var(--theme-border)]">
            {copies.slice(0, shown).map(copy => {
              const { id, name, detail, dateTime } = describe(copy);
              return (
                <li className="flex items-center justify-between gap-3 py-2" key={id}>
                  <span className="min-w-0 text-[13px]">
                    {dateTime ? <time className="block" dateTime={dateTime}>{name}</time> : <span className="line-clamp-2 break-words">{name}</span>}
                    <span className="block text-xs text-[var(--theme-fg-muted)]">{detail}</span>
                  </span>
                  <button type="button" className="relay-button-secondary min-h-10 shrink-0" disabled={!ready || active !== null}
                    aria-label={`${action} · ${name}`} aria-busy={active === id || undefined} onClick={() => void use(copy)}>
                    {active === id ? acting : action}
                  </button>
                </li>
              );
            })}
          </ul>
        ) : null}
        {copies && copies.length > shown ? (
          <button type="button" className="relay-button-secondary min-h-10 justify-self-start" onClick={() => setShown(count => count + PAGE)}>{preferencesText('tabCopiesMore')}</button>
        ) : null}
      </div>
    </details>
  );
}
