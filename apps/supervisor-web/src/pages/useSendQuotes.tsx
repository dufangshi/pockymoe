import { useCallback, useRef, useState, type ReactNode } from 'react';
import { SendHorizontal } from 'lucide-react';
import { type PromptQuote, type QuoteMenu, type QuoteNote, type QuoteScope } from '@pockymoe/thread-ui';
import { translate, useI18n } from '@pockymoe/thread-ui/i18n';
import { ManagedObjectMenu, type ManagedAction } from '../components/managed/ManagedObjectMenu';
import type { SplitThreadSelection } from '../components/WorkbenchThreadPicker';

interface Waiting { key: string; until: number; notes: readonly QuoteNote[]; quotes: PromptQuote[] }

/** A thread that has not opened by now is not where they were meant to go any more. */
const WAIT_MS = 60_000;

const targetKey = (device: string | null, threadId: string) => `${device && device !== 'local' ? device : 'local'}:${threadId}`;

/**
 * Annotations for another thread: the chosen thread opens in the split and they
 * wait in its composer, for the person to read over and send. They leave this
 * composer only once they are there.
 */
export function useSendQuotes({ deviceId, workspace, open }: {
  deviceId: string | null;
  /** The workspace file quotes are relative to. */
  workspace: { id: string; absPath: string } | null | undefined;
  open: (selection: SplitThreadSelection) => void;
}) {
  useI18n();
  const [choosing, setChoosing] = useState<{ notes: readonly QuoteNote[]; anchor: HTMLElement } | null>(null);
  const waiting = useRef<Waiting | null>(null);
  const target = useRef<{ key: string; scope: QuoteScope } | null>(null);
  const release = useRef<(() => void) | null>(null);

  const deliver = useCallback(() => {
    release.current?.();
    release.current = null;
    const pending = waiting.current, there = target.current;
    if (!pending || !there || there.key !== pending.key) return;
    const add = () => {
      if (Date.now() > pending.until) { waiting.current = null; return true; }
      if (!there.scope.notes.get().connected) return false;
      waiting.current = null;
      for (const quote of pending.quotes) there.scope.insert(quote);
      for (const note of pending.notes) note.remove();
      return true;
    };
    // Its composer comes with the loaded thread; until then they stay here.
    if (!add()) {
      const stop = there.scope.notes.subscribe(() => { if (add()) stop(); });
      release.current = stop;
    }
  }, []);

  /** The split's conversation registers here, under the thread it shows. */
  const connect = useCallback((device: string | null, threadId: string | null, scope: QuoteScope | null) => {
    target.current = scope && threadId ? { key: targetKey(device, threadId), scope } : null;
    deliver();
  }, [deliver]);

  const menu = useCallback<QuoteMenu>(({ notes, all, anchor, onAct }): ReactNode => {
    const n = notes[0]?.n ?? '';
    const send = (sent: readonly QuoteNote[]) => { onAct?.(); setChoosing({ notes: sent, anchor }); };
    const items: ManagedAction[] = [
      { id: 'send-to-thread', label: translate('chat.quoteSendToThread'), icon: <SendHorizontal />, onSelect: () => send(notes) },
      ...(all ? [{ id: 'send-all-to-thread', label: translate('chat.quoteSendAllToThread', { count: all.length }), icon: <SendHorizontal />, onSelect: () => send(all) }] : []),
    ];
    return <ManagedObjectMenu name={translate('chat.quoteDetails', { n })} items={items} className="quote-icon-button" menuClassName="quote-note-menu" />;
  }, []);

  const choose = (selection: SplitThreadSelection) => {
    if (!choosing) return;
    const elsewhere = selection.workspaceId !== workspace?.id || targetKey(selection.deviceId, '') !== targetKey(deviceId, '');
    waiting.current = {
      key: targetKey(selection.deviceId, selection.threadId),
      until: Date.now() + WAIT_MS,
      notes: choosing.notes,
      quotes: choosing.notes.map(({ quote }) => ({
        ...quote,
        // Its turns are not that thread's, and a path is relative only in the same workspace.
        turn: null, turnId: null, itemId: null,
        ...(elsewhere && workspace && quote.path && !quote.path.startsWith('/') ? { path: `${workspace.absPath.replace(/\/+$/, '')}/${quote.path}` } : {}),
      })),
    };
    setChoosing(null);
    open(selection);
    deliver();
  };

  return { menu, connect, choosing, choose, dismiss: useCallback(() => setChoosing(null), []) };
}
