import { useCallback, useEffect, useRef, useState } from 'react';
import type { QuickExchange, ThreadDetailDto } from '@pockymoe/shared';
import { closeSecondaries, composeQuotedPrompt, type PromptQuote, type SideChatQuote } from '@pockymoe/thread-ui';
import { quickAsk } from '../lib/api';
import { toPromptQuote } from './useSideChat';

/** Earlier exchanges replayed with a follow-up, as the Supervisor keeps them (`quick_ask::MAX_HISTORY`). */
export const QUICK_ASK_HISTORY = 20;

export interface QuickAskEntry {
  id: string;
  /** The passage asked about, shown above the question. */
  quote: PromptQuote | null;
  /** What the person typed. */
  text: string;
  /** The question as sent: the quote and the typed text. */
  question: string;
  answer: string | null;
  error: string | null;
  pending: boolean;
  /** The model reached for a tool, which an aside has none of. */
  refusedTools: number;
}

/**
 * Quick asks (docs/quick-ask.md): side questions answered once from the open
 * thread's context, never added to it. The exchanges live in this page for
 * the thread they were asked about and are replayed with each follow-up, so
 * the harness sees the aside as one short conversation after the thread.
 */
export function useQuickAsk({ threadId, detail, deviceId, enabled }: {
  threadId: string | undefined;
  detail: ThreadDetailDto | null;
  /** The page's device; null on this device. */
  deviceId: string | null;
  /** The thread's harness offers it (`controls.quickAsk`) and the reader owns the device. */
  enabled: boolean;
}) {
  const key = `${deviceId ?? 'local'}:${threadId ?? ''}`;
  const [open, setOpen] = useState(false);
  const [entries, setEntries] = useState<QuickAskEntry[]>([]);
  const [quote, setQuote] = useState<PromptQuote | null>(null);
  const entriesRef = useRef(entries);
  entriesRef.current = entries;
  const generation = useRef(0);
  const detailRef = useRef(detail);
  detailRef.current = detail;

  // Another thread's aside is not this one's: leaving closes and forgets it.
  useEffect(() => {
    generation.current += 1;
    setOpen(false);
    setEntries([]);
    setQuote(null);
  }, [key]);
  useEffect(() => { if (!enabled) setOpen(false); }, [enabled]);

  const begin = useCallback((selected?: SideChatQuote) => {
    const current = detailRef.current;
    if (!enabled || !threadId || !current || current.thread.id !== threadId) return;
    // The panel opens over the page: a menu or phone sheet that led here steps aside.
    closeSecondaries();
    setQuote(selected ? toPromptQuote(selected, current) : null);
    setOpen(true);
  }, [enabled, threadId]);

  const run = useCallback((entry: QuickAskEntry, before: QuickAskEntry[]) => {
    if (!threadId) return;
    const token = generation.current;
    const history: QuickExchange[] = before
      .filter(earlier => earlier.answer)
      .slice(-QUICK_ASK_HISTORY)
      .map(earlier => ({ question: earlier.question, answer: earlier.answer! }));
    quickAsk(threadId, { question: entry.question, history }, deviceId)
      .then(result => {
        if (token !== generation.current) return;
        setEntries(list => list.map(item => item.id === entry.id
          ? { ...item, pending: false, answer: result.answer.trim() || null, error: null, refusedTools: result.refusedTools }
          : item));
      })
      .catch(caught => {
        if (token !== generation.current) return;
        setEntries(list => list.map(item => item.id === entry.id
          ? { ...item, pending: false, error: caught instanceof Error ? caught.message : String(caught) }
          : item));
      });
  }, [threadId, deviceId]);

  const ask = useCallback((typed: string) => {
    const text = typed.trim();
    if (!text || !threadId) return;
    const question = quote
      ? composeQuotedPrompt(`[QUOTE 1]\n\n${text}`, new Map([['[QUOTE 1]', quote]]))
      : text;
    const entry: QuickAskEntry = {
      id: `${Date.now()}-${Math.random().toString(36).slice(2, 8)}`,
      quote, text, question, answer: null, error: null, pending: true, refusedTools: 0,
    };
    const before = entriesRef.current;
    setEntries([...before, entry]);
    setQuote(null);
    run(entry, before);
  }, [quote, threadId, run]);

  const retry = useCallback((id: string) => {
    const list = entriesRef.current;
    const index = list.findIndex(item => item.id === id);
    if (index < 0 || list[index]!.pending) return;
    const entry = { ...list[index]!, pending: true, error: null, answer: null, refusedTools: 0 };
    setEntries(list.map(item => (item.id === id ? entry : item)));
    run(entry, list.slice(0, index));
  }, [run]);

  /** The answered exchanges, oldest first, for a side chat that continues them. */
  const exchanges = useCallback((): QuickExchange[] => entriesRef.current
    .filter(entry => entry.answer)
    .map(entry => ({ question: entry.question, answer: entry.answer! })), []);

  /** Turned into a side chat: the aside goes on there. */
  const handOff = useCallback(() => {
    generation.current += 1;
    setOpen(false);
    setEntries([]);
    setQuote(null);
  }, []);

  return {
    open: open && enabled,
    entries,
    quote,
    begin,
    ask,
    retry,
    exchanges,
    handOff,
    removeQuote: () => setQuote(null),
    close: () => setOpen(false),
  };
}
