import { useCallback, useEffect, useRef, useState } from 'react';
import type { QuickExchange, ThreadDetailDto, ThreadDto } from '@pockymoe/shared';
import { clipQuote, closeSecondaries, type PromptQuote, type QuoteScope, type SideChatQuote } from '@pockymoe/thread-ui';
import { createSideChat, deviceRequest, fetchSideChats } from '../lib/api';

/**
 * Side chats (docs/side-chats.md): a fork of the open thread that opens in the
 * split beside it. The side chat is created when it is asked for, so the
 * harness forks while the person types; its first prompt waits in the
 * composer with the selected passage quoted.
 *
 * Which thread each side chat belongs to, by `device:sideId`: a side chat is
 * shown only beside its own thread, so moving to another thread of the same
 * workspace hides the split instead of showing a stranger's aside.
 */
const sideParents = new Map<string, string>();

export function sideChatParent(device: string, threadId: string | null) {
  return threadId ? sideParents.get(`${device}:${threadId}`) ?? null : null;
}

export interface SideChatOpening {
  /** The thread it is being forked from, as `device:id`. */
  key: string;
  error: string | null;
}

export function useSideChat({
  threadId,
  detail,
  deviceId,
  enabled,
  referenceId,
  referenceThread,
  showReference,
  hideReference,
  focusReference,
  onCreated,
}: {
  threadId: string | undefined;
  detail: ThreadDetailDto | null;
  /** The page's device; null on this device. */
  deviceId: string | null;
  /** Only the device's owner opens side chats (`grants::owner_only`). */
  enabled: boolean;
  referenceId: string | null;
  referenceThread: ThreadDto | null;
  showReference: (threadId: string) => void;
  hideReference: () => void;
  /** Tools (files, terminal) follow the side chat once it shows. */
  focusReference: () => void;
  onCreated?: (thread: ThreadDto) => void;
}) {
  const device = deviceId ?? 'local';
  const key = `${device}:${threadId ?? ''}`;
  const [opening, setOpening] = useState<SideChatOpening | null>(null);
  // Each ask brings the split forward on a phone, where one pane shows at a time.
  const [reveal, setReveal] = useState(0);
  const [, learned] = useState(0);
  // Created this visit by the harness's handoff, for the quiet line in the pane.
  const [handoffs, setHandoffs] = useState<ReadonlySet<string>>(new Set());
  const pendingQuote = useRef<{ threadId: string; quote: PromptQuote | null } | null>(null);
  const attempt = useRef(0);
  const lastAsk = useRef<{ selected: SideChatQuote | undefined; quickAsks: QuickExchange[] | undefined; created: (() => void) | undefined }>({ selected: undefined, quickAsks: undefined, created: undefined });
  const detailRef = useRef(detail);
  detailRef.current = detail;
  const latest = useRef({ showReference, hideReference, focusReference, onCreated });
  latest.current = { showReference, hideReference, focusReference, onCreated };

  // A side chat loaded in the split names its thread; one of another thread closes.
  const referenceParent = referenceThread?.sideOfThreadId ?? null;
  useEffect(() => {
    if (!referenceThread || !referenceParent) return;
    const sideKey = `${device}:${referenceThread.id}`;
    if (sideParents.get(sideKey) !== referenceParent) {
      sideParents.set(sideKey, referenceParent);
      learned(value => value + 1);
    }
  }, [device, referenceThread, referenceParent]);

  // Leaving the thread drops an unfinished opening; its result is discarded.
  useEffect(() => {
    attempt.current += 1;
    setOpening(null);
  }, [key]);

  /** A new side chat; `quickAsks` are a quick ask it continues (docs/quick-ask.md), and `created` runs once it exists. */
  const ask = useCallback((selected?: SideChatQuote, quickAsks?: QuickExchange[], onMade?: () => void) => {
    const current = detailRef.current;
    if (!enabled || !threadId || !current || current.thread.id !== threadId) return;
    lastAsk.current = { selected, quickAsks, created: onMade };
    const quote = selected ? toPromptQuote(selected, current) : null;
    const token = ++attempt.current;
    // The split opens in the page: a menu or phone sheet that led here steps aside.
    closeSecondaries();
    setOpening({ key, error: null });
    setReveal(value => value + 1);
    createSideChat(threadId, quickAsks?.length ? { quickAsks } : {}, deviceId)
      .then(created => {
        const side = created.thread;
        sideParents.set(`${device}:${side.id}`, threadId);
        if (token !== attempt.current) {
          // Closed or left while it was forking: nothing was asked, so it goes.
          void deviceRequest(deviceId, `api/threads/${side.id}`, { method: 'DELETE' }).catch(() => {});
          return;
        }
        pendingQuote.current = { threadId: side.id, quote };
        if (created.context === 'handoff' && created.turns > 0) setHandoffs(previous => new Set(previous).add(side.id));
        setOpening(null);
        onMade?.();
        latest.current.onCreated?.(side);
        latest.current.showReference(side.id);
      })
      .catch(caught => {
        if (token !== attempt.current) return;
        setOpening({ key, error: caught instanceof Error ? caught.message : String(caught) });
      });
  }, [enabled, threadId, key, device, deviceId]);

  const retry = useCallback(() => ask(lastAsk.current.selected, lastAsk.current.quickAsks, lastAsk.current.created), [ask]);
  const cancel = useCallback(() => {
    attempt.current += 1;
    setOpening(null);
  }, []);

  /** The split's composer is ready: the quote goes in, the cursor after it. */
  const onReferenceQuoteScope = useCallback((scope: QuoteScope | null) => {
    const pending = pendingQuote.current;
    if (!scope || !pending || pending.threadId !== referenceId) return;
    pendingQuote.current = null;
    latest.current.focusReference();
    if (pending.quote && scope.insert(pending.quote)) return;
    requestAnimationFrame(() => {
      document.querySelector<HTMLElement>('[data-testid="reference-pane"] [role="textbox"]:is(textarea, [contenteditable])')?.focus({ preventScroll: true });
    });
  }, [referenceId]);

  const load = useCallback(() => {
    if (!threadId) return Promise.resolve([]);
    return fetchSideChats(threadId, deviceId).then(list => {
      for (const side of list) sideParents.set(`${device}:${side.id}`, threadId);
      return list;
    });
  }, [threadId, deviceId, device]);

  const remove = useCallback(async (side: ThreadDto) => {
    await deviceRequest(deviceId, `api/threads/${side.id}`, { method: 'DELETE' });
    sideParents.delete(`${device}:${side.id}`);
    if (side.id === referenceId) latest.current.hideReference();
  }, [deviceId, device, referenceId]);

  return {
    opening: opening?.key === key ? opening : null,
    ask,
    retry,
    cancel,
    load,
    remove,
    onReferenceQuoteScope,
    handoff: referenceId ? handoffs.has(referenceId) : false,
    reveal,
    /** An existing side chat opened from the menu comes forward too. */
    bringForward: () => setReveal(value => value + 1),
  };
}

/** The selection as a prompt quote: who said it and which turn, from the thread shown. */
export function toPromptQuote(selected: SideChatQuote, detail: ThreadDetailDto): PromptQuote {
  const index = detail.turns.findIndex(turn => turn.id === selected.turnId);
  const turn = index < 0 ? null : (detail.totalTurnCount ?? detail.turns.length) - detail.turns.length + index + 1;
  const item = index < 0 ? undefined : detail.turns[index]!.items.find(entry => entry.id === selected.itemId);
  return {
    text: clipQuote(selected.text),
    from: item?.kind === 'userMessage' ? 'user' : 'assistant',
    turn,
    turnId: selected.turnId,
    itemId: selected.itemId,
  };
}
