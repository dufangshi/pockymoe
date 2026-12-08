import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import type { QuickAskConversationDto, QuickAskExchangeDto, QuickExchange, ThreadDetailDto, ThreadEventEnvelope } from '@pockymoe/shared';
import { closeSecondaries, composeQuotedPrompt, type PromptQuote, type SideChatQuote } from '@pockymoe/thread-ui';
import {
  askQuick,
  clearQuickAsks,
  createQuickAskConversation,
  deleteQuickAskConversation,
  fetchQuickAsks,
  renameQuickAskConversation,
  retryQuickAsk,
  stopQuickAsk,
} from '../lib/api';
import { toPromptQuote } from './useSideChat';

/** Earlier exchanges replayed with a follow-up, as the Supervisor keeps them (`quick_ask::MAX_HISTORY`). */
export const QUICK_ASK_HISTORY = 20;

/** The conversation being started: it exists on the device once its first question is sent. */
export const QUICK_ASK_DRAFT = 'draft';

export type QuickAskConversation = QuickAskConversationDto;
export type QuickAskExchange = QuickAskExchangeDto;

/** How the conversations beside a thread stand, for the reopen chip and the phone's tools badge. */
export interface QuickAskSummary {
  count: number;
  answering: boolean;
  /** Something finished in a conversation not read since. */
  unread: boolean;
  /** The unread news is a failure. */
  failed: boolean;
}

type QuickAskEvent = Extract<ThreadEventEnvelope, { type: 'thread.quickAsk.updated' | 'thread.quickAsk.delta' }>;

const seenKey = (key: string) => `pockymoe.quickAsk.seen.${key}`;

function readSeen(key: string): Record<string, number> | null {
  try {
    const raw = window.localStorage.getItem(seenKey(key));
    const value = raw ? JSON.parse(raw) as unknown : null;
    return value && typeof value === 'object' ? value as Record<string, number> : null;
  } catch {
    return null;
  }
}

function writeSeen(key: string, seen: Record<string, number>) {
  try { window.localStorage.setItem(seenKey(key), JSON.stringify(seen)); } catch { /* private mode */ }
}

/** The latest exchange that finished on its own (a stop is the reader's doing). */
function lastNews(conversation: QuickAskConversation): QuickAskExchange | undefined {
  for (let i = conversation.exchanges.length - 1; i >= 0; i -= 1) {
    const exchange = conversation.exchanges[i]!;
    if (exchange.status === 'answered' || exchange.status === 'failed') return exchange;
  }
  return undefined;
}

/** Which of two copies of an exchange is further along: a finished one, else the longer stream. */
function newer(current: QuickAskExchange, incoming: QuickAskExchange): QuickAskExchange {
  if (incoming.status !== 'answering') return incoming;
  if (current.status !== 'answering') return current;
  if ((incoming.streamSeq ?? 0) >= (current.streamSeq ?? 0)) return incoming;
  return incoming.phase ? { ...current, phase: incoming.phase } : current;
}

function upsertExchange(list: QuickAskConversation[], conversationId: string, exchange: QuickAskExchange): QuickAskConversation[] {
  const index = list.findIndex(conversation => conversation.id === conversationId);
  if (index < 0) {
    return [...list, { id: conversationId, title: null, createdAt: exchange.createdAt, updatedAt: exchange.createdAt, exchanges: [exchange] }];
  }
  const conversation = list[index]!;
  const at = conversation.exchanges.findIndex(item => item.id === exchange.id);
  const exchanges = at < 0
    ? [...conversation.exchanges, exchange].sort((a, b) => a.seq - b.seq)
    : conversation.exchanges.map((item, i) => (i === at ? newer(item, exchange) : item));
  const next = [...list];
  next[index] = { ...conversation, exchanges, updatedAt: exchange.finishedAt ?? exchange.createdAt };
  return next;
}

function mergeConversation(list: QuickAskConversation[], incoming: QuickAskConversation): QuickAskConversation[] {
  let next = list.some(conversation => conversation.id === incoming.id)
    ? list.map(conversation => (conversation.id === incoming.id ? { ...conversation, title: incoming.title, updatedAt: incoming.updatedAt } : conversation))
    : [...list, { ...incoming, exchanges: [] }];
  for (const exchange of incoming.exchanges) next = upsertExchange(next, incoming.id, exchange);
  return next;
}

/**
 * Quick asks (docs/quick-ask.md): side conversations beside the open thread,
 * answered from its context and never added to it. The device keeps them per
 * thread for the owner, so they survive switching threads, reloads and other
 * devices; answers stream in as `thread.quickAsk.*` events. Each conversation
 * replays its own earlier exchanges with a follow-up.
 */
export function useQuickAsk({ threadId, detail, deviceId, enabled }: {
  threadId: string | undefined;
  detail: ThreadDetailDto | null;
  /** The page's device; null on this device. */
  deviceId: string | null;
  /** The thread's harness offers it (`controls.quickAsk` and `quickAskConversations`) and the reader owns the device. */
  enabled: boolean;
}) {
  const key = `${deviceId ?? 'local'}:${threadId ?? ''}`;
  const [open, setOpen] = useState(false);
  const [conversations, setConversations] = useState<QuickAskConversation[]>([]);
  const [activeId, setActiveId] = useState<string>(QUICK_ASK_DRAFT);
  const [quote, setQuote] = useState<PromptQuote | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  /** A question being sent: its conversation, until the device has it. */
  const [sending, setSending] = useState<string | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);
  const [seen, setSeen] = useState<Record<string, number> | null>(null);
  const conversationsRef = useRef(conversations);
  conversationsRef.current = conversations;
  const generation = useRef(0);
  const detailRef = useRef(detail);
  detailRef.current = detail;
  const target = useRef({ threadId, deviceId, key, enabled });
  target.current = { threadId, deviceId, key, enabled };
  const refetchTimer = useRef<number | null>(null);

  const refresh = useCallback(() => {
    const { threadId: thread, deviceId: device, enabled: on } = target.current;
    if (!thread || !on) return;
    const token = generation.current;
    fetchQuickAsks(thread, device)
      .then(list => {
        if (token !== generation.current) return;
        setLoadError(null);
        // What was finished before this device first looked is not news.
        setSeen(current => {
          if (current) return current;
          const initial = Object.fromEntries(list.conversations.map(conversation => [conversation.id, lastNews(conversation)?.seq ?? 0]));
          writeSeen(target.current.key, initial);
          return initial;
        });
        setConversations(current => {
          // The device's list is the truth; streaming copies further along are kept.
          let next: QuickAskConversation[] = list.conversations.map(conversation => ({ ...conversation, exchanges: [] }));
          for (const conversation of list.conversations) {
            for (const exchange of conversation.exchanges) {
              const mine = current.find(item => item.id === conversation.id)?.exchanges.find(item => item.id === exchange.id);
              next = upsertExchange(next, conversation.id, mine ? newer(mine, exchange) : exchange);
            }
          }
          return next.map(conversation => ({ ...conversation, updatedAt: list.conversations.find(item => item.id === conversation.id)?.updatedAt ?? conversation.updatedAt }));
        });
        setActiveId(current => (current === QUICK_ASK_DRAFT || list.conversations.some(item => item.id === current) ? current : QUICK_ASK_DRAFT));
      })
      .catch(caught => {
        if (token !== generation.current) return;
        setLoadError(caught instanceof Error ? caught.message : String(caught));
      });
  }, []);

  const refetchSoon = useCallback(() => {
    if (refetchTimer.current !== null) return;
    refetchTimer.current = window.setTimeout(() => {
      refetchTimer.current = null;
      refresh();
    }, 250);
  }, [refresh]);

  // Each thread has its own conversations: switching reads the new thread's.
  useEffect(() => {
    generation.current += 1;
    setOpen(false);
    setConversations([]);
    setActiveId(QUICK_ASK_DRAFT);
    setQuote(null);
    setLoadError(null);
    setActionError(null);
    setSending(null);
    setSeen(readSeen(key));
    if (enabled && threadId) refresh();
    return () => {
      if (refetchTimer.current !== null) window.clearTimeout(refetchTimer.current);
      refetchTimer.current = null;
    };
  }, [key, enabled, threadId, refresh]);
  useEffect(() => { if (!enabled) setOpen(false); }, [enabled]);

  // The conversation on screen is read.
  const active = conversations.find(conversation => conversation.id === activeId) ?? null;
  const activeNews = active ? lastNews(active)?.seq ?? 0 : 0;
  useEffect(() => {
    if (!open || !active || (seen?.[active.id] ?? -1) >= activeNews) return;
    const next = { ...(seen ?? {}), [active.id]: activeNews };
    setSeen(next);
    writeSeen(key, next);
  }, [open, active, activeNews, seen, key]);

  const unread = useCallback((conversation: QuickAskConversation) => {
    if (open && conversation.id === activeId) return false;
    const news = lastNews(conversation);
    return Boolean(news && seen && news.seq > (seen[conversation.id] ?? 0));
  }, [open, activeId, seen]);

  const summary = useMemo<QuickAskSummary>(() => {
    const unreadOnes = conversations.filter(unread);
    return {
      count: conversations.length,
      answering: conversations.some(conversation => conversation.exchanges.some(exchange => exchange.status === 'answering')),
      unread: unreadOnes.length > 0,
      failed: unreadOnes.some(conversation => lastNews(conversation)?.status === 'failed'),
    };
  }, [conversations, unread]);

  /** A `thread.quickAsk.*` event for this thread. */
  const onEvent = useCallback((event: QuickAskEvent) => {
    if (event.type === 'thread.quickAsk.delta') {
      const { conversationId, exchangeId, seq, delta } = event.payload;
      const exchange = conversationsRef.current.find(item => item.id === conversationId)?.exchanges.find(item => item.id === exchangeId);
      if (!exchange) { refetchSoon(); return; }
      if (exchange.status !== 'answering' || seq <= (exchange.streamSeq ?? 0)) return;
      if (seq !== (exchange.streamSeq ?? 0) + 1) { refetchSoon(); return; }
      setConversations(list => list.map(conversation => conversation.id !== conversationId ? conversation : {
        ...conversation,
        exchanges: conversation.exchanges.map(item => item.id !== exchangeId || item.status !== 'answering' || (item.streamSeq ?? 0) + 1 !== seq ? item : {
          ...item, answer: item.answer + delta, streamSeq: seq, phase: 'writing',
        }),
      }));
      return;
    }
    const { reason, conversationId, exchange } = event.payload;
    if (reason === 'exchange' && conversationId && exchange) {
      setConversations(list => upsertExchange(list, conversationId, exchange));
      return;
    }
    if (reason === 'cleared') {
      setConversations([]);
      setActiveId(QUICK_ASK_DRAFT);
      return;
    }
    if (reason === 'removed' && conversationId) {
      setConversations(list => list.filter(conversation => conversation.id !== conversationId));
      setActiveId(current => (current === conversationId ? QUICK_ASK_DRAFT : current));
      return;
    }
    refetchSoon();
  }, [refetchSoon]);

  /**
   * The selection pill or the reopen chip. With the panel open, a passage goes
   * to the conversation on screen; with it closed, a passage starts a new one.
   * Reopening without a passage shows the conversation last on screen.
   */
  const begin = useCallback((selected?: SideChatQuote) => {
    const current = detailRef.current;
    if (!enabled || !threadId || !current || current.thread.id !== threadId) return;
    // The panel opens over the page: a menu or phone sheet that led here steps aside.
    closeSecondaries();
    if (selected) {
      setQuote(toPromptQuote(selected, current));
      if (!open) setActiveId(QUICK_ASK_DRAFT);
    } else if (!open && activeId === QUICK_ASK_DRAFT && conversationsRef.current.length) {
      setActiveId(conversationsRef.current[conversationsRef.current.length - 1]!.id);
    }
    setActionError(null);
    setOpen(true);
  }, [enabled, threadId, open, activeId]);

  const fail = useCallback((token: number) => (caught: unknown) => {
    if (token !== generation.current) return;
    setActionError(caught instanceof Error ? caught.message : String(caught));
  }, []);

  /** Sends a question in the conversation on screen; a new conversation is made by its first question. */
  const ask = useCallback((typed: string) => {
    const text = typed.trim();
    if (!text || !threadId || sending) return;
    const question = quote
      ? composeQuotedPrompt(`[QUOTE 1]\n\n${text}`, new Map([['[QUOTE 1]', quote]]))
      : text;
    const input = { text, question, ...(quote ? { quote } : {}) };
    const token = generation.current;
    const conversationId = activeId;
    setActionError(null);
    setSending(conversationId);
    setQuote(null);
    const sent = conversationId === QUICK_ASK_DRAFT
      ? createQuickAskConversation(threadId, { ask: input }, deviceId).then(conversation => {
        if (token !== generation.current) return;
        setConversations(list => mergeConversation(list, conversation));
        setActiveId(current => (current === QUICK_ASK_DRAFT ? conversation.id : current));
      })
      : askQuick(threadId, conversationId, input, deviceId).then(exchange => {
        if (token !== generation.current) return;
        setConversations(list => upsertExchange(list, conversationId, exchange));
      });
    sent
      .catch(caught => {
        fail(token)(caught);
        if (token === generation.current) setQuote(current => current ?? quote);
      })
      .finally(() => { if (token === generation.current) setSending(null); });
  }, [quote, threadId, deviceId, activeId, sending, fail]);

  const retry = useCallback((conversationId: string, exchangeId: string) => {
    if (!threadId) return;
    const token = generation.current;
    setActionError(null);
    retryQuickAsk(threadId, conversationId, exchangeId, deviceId)
      .then(exchange => { if (token === generation.current) setConversations(list => upsertExchange(list, conversationId, exchange)); })
      .catch(fail(token));
  }, [threadId, deviceId, fail]);

  const stop = useCallback((conversationId: string, exchangeId: string) => {
    if (!threadId) return;
    stopQuickAsk(threadId, conversationId, exchangeId, deviceId).catch(fail(generation.current));
  }, [threadId, deviceId, fail]);

  const rename = useCallback(async (conversationId: string, title: string | null) => {
    if (!threadId) return;
    const conversation = await renameQuickAskConversation(threadId, conversationId, title?.trim() || null, deviceId);
    setConversations(list => list.map(item => (item.id === conversationId ? { ...item, title: conversation.title } : item)));
  }, [threadId, deviceId]);

  const forget = useCallback((conversationId: string) => {
    const list = conversationsRef.current;
    const index = list.findIndex(item => item.id === conversationId);
    const rest = list.filter(item => item.id !== conversationId);
    setActiveId(current => (current !== conversationId ? current : rest[Math.min(index, rest.length - 1)]?.id ?? QUICK_ASK_DRAFT));
    setConversations(current => current.filter(item => item.id !== conversationId));
  }, []);

  /** Closes a conversation for good; its answer, if one is being written, stops. */
  const remove = useCallback(async (conversationId: string) => {
    if (conversationId === QUICK_ASK_DRAFT) {
      setActiveId(conversationsRef.current.at(-1)?.id ?? QUICK_ASK_DRAFT);
      setQuote(null);
      return;
    }
    if (!threadId) return;
    await deleteQuickAskConversation(threadId, conversationId, deviceId);
    forget(conversationId);
  }, [threadId, deviceId, forget]);

  const clear = useCallback(async () => {
    if (!threadId) return;
    await clearQuickAsks(threadId, deviceId);
    setConversations([]);
    setActiveId(QUICK_ASK_DRAFT);
    setQuote(null);
  }, [threadId, deviceId]);

  /** The answered exchanges of a conversation, oldest first, for a side chat that continues it. */
  const exchanges = useCallback((conversationId: string): QuickExchange[] => (conversationsRef.current
    .find(item => item.id === conversationId)?.exchanges ?? [])
    .filter(exchange => exchange.status === 'answered' && exchange.answer.trim())
    .map(exchange => ({ question: exchange.question, answer: exchange.answer })), []);

  /** Turned into a side chat: the panel closes, and once the side chat exists the conversation goes on there. */
  const handOff = useCallback((conversationId: string) => {
    setOpen(false);
    const token = generation.current;
    const { threadId: thread, deviceId: device } = target.current;
    return () => {
      if (token !== generation.current || !thread) return;
      deleteQuickAskConversation(thread, conversationId, device).then(() => forget(conversationId)).catch(() => refetchSoon());
    };
  }, [forget, refetchSoon]);

  return {
    open: open && enabled,
    conversations,
    activeId,
    active,
    quote,
    sending: sending !== null,
    loadError,
    actionError,
    summary,
    unread,
    begin,
    ask,
    retry,
    stop,
    rename,
    remove,
    clear,
    exchanges,
    handOff,
    onEvent,
    refresh,
    select: (conversationId: string) => { setActiveId(conversationId); setActionError(null); },
    newConversation: () => { setActiveId(QUICK_ASK_DRAFT); setActionError(null); },
    removeQuote: () => setQuote(null),
    close: () => setOpen(false),
  };
}
