import { useEffect, useId, useMemo, useRef, useState } from 'react';
import { ChevronDown, ChevronUp, MessageSquare, Search, X } from 'lucide-react';
import {
  ApiError, fetchThreadConversationPage, fetchThreadTurnDetail, searchThreadMessages,
  type ConversationSearchMatch, type GlobalConversationSearchMatch, searchConversations,
} from '../lib/api';
import type { ThreadTurnDto } from '@pockymoe/shared';
import {
  ConversationSearchExcerpt, ConversationSearchScopePicker, ErrorMark, formatShortcut, matchingCommands, matchingThreads, StatusMark,
  useIsPhone, useSheetViewport, useTouchKeyboard, useWorkbenchPalette,
  type ConversationSearchScope, type SearchMode, type WorkbenchCommand, type WorkbenchThread,
} from '@pockymoe/thread-ui';
import { useSearchMessages } from './searchMessages';

type SearchMatch = ConversationSearchMatch | GlobalConversationSearchMatch;
type SearchResult = { matches: SearchMatch[]; hasMore: boolean; nextOffset?: number | null };
/** The most hits one thread search asks for (the API's own limit). */
const THREAD_HITS = 100;
type Row =
  | { kind: 'thread'; key: string; thread: WorkbenchThread }
  | { kind: 'command'; key: string; command: WorkbenchCommand }
  | { kind: 'match'; key: string; match: SearchMatch };
const isGlobal = (match: SearchMatch): match is GlobalConversationSearchMatch => 'threadId' in match;

/** The open thread's hits, newest first: the order they are numbered and stepped in. */
function matchMessages(turns: ThreadTurnDto[], query: string): ConversationSearchMatch[] {
  return [...turns].reverse().flatMap(turn => turn.items
    .filter(item => (item.kind === 'userMessage' || item.kind === 'agentMessage')
      && item.text.toLowerCase().includes(query))
    .map(item => ({ turnId: turn.id, itemId: item.id,
      role: item.kind === 'userMessage' ? 'You' : 'Assistant', text: item.text })));
}
/** The server answers with the newest turn first but each turn's messages as written. */
function newestFirst<T extends { turnId: string | null }>(matches: T[]): T[] {
  const turns = new Map<string | null, T[]>();
  for (const match of matches) turns.set(match.turnId, [match, ...(turns.get(match.turnId) ?? [])]);
  return [...turns.values()].flat();
}
const itemKey = (match: Pick<SearchMatch, 'turnId' | 'itemId'>) => `${match.turnId}:${match.itemId}`;
const deviceArgs = (id: string | null | undefined) => id === undefined ? [] as const : [id] as const;
const matchKey = (match: SearchMatch) => `${isGlobal(match) ? match.threadId : ''}:${match.turnId}:${match.itemId}`;

/**
 * The one search field (docs/ui-principles.md §19, docs/global-search.md).
 * Opened to find (Mod+F) it looks through the open thread and, once a hit is
 * chosen, stays as a bar that steps through the hits. Opened as the palette
 * (Mod+K, the search button) it starts with recent threads and actions, and
 * typing filters both and searches messages below them.
 */
export function ConversationSearch({ threadId, workspaceId, deviceLabel, deviceId, allowGlobal, turns, open, mode = 'palette', onOpen, onClose, onSelect, onNavigate }: {
  /** Empty on a page without an open thread. */
  threadId: string;
  deviceId?: string | null | undefined;
  workspaceId: string;
  deviceLabel: string;
  /** Whether this reader may search beyond the open thread. */
  allowGlobal: boolean;
  onNavigate: (match: GlobalConversationSearchMatch, query: string) => void;
  turns: ThreadTurnDto[];
  open: boolean;
  mode?: SearchMode;
  onOpen: (mode: SearchMode) => void;
  onClose: () => void;
  /** `query` is what was searched, for marking it where the reader lands. */
  onSelect: (turns: ThreadTurnDto[], turnId: string, itemId: string, query: string) => void;
}) {
  const labels = useSearchMessages();
  const palette = useWorkbenchPalette();
  const phone = useIsPhone();
  const touch = useTouchKeyboard();
  const sheet = useSheetViewport(open && phone);
  const root = useRef<HTMLDivElement>(null);
  const input = useRef<HTMLInputElement>(null);
  const trigger = useRef<HTMLButtonElement>(null);
  const restoreFocus = useRef(false);
  // Opened from the keyboard, focus goes back to where it was, caret included.
  const origin = useRef<{ element: HTMLElement; range: Range | null } | null>(null);
  const listId = useId();
  const closeCallback = useRef(onClose);
  closeCallback.current = onClose;
  const [query, setQuery] = useState('');
  const scopes: ConversationSearchScope[] = [...(threadId ? ['thread' as const] : []), ...(allowGlobal ? [...(workspaceId ? ['workspace' as const] : []), 'device' as const] : [])];
  // The palette looks for threads, so it starts from the whole device where the reader may.
  const [chosenScope, setScope] = useState<ConversationSearchScope | null>(null);
  const [offset, setOffset] = useState(0);
  // Fail closed if a live permission refresh removes global access.
  const effectiveScope = chosenScope && scopes.includes(chosenScope) ? chosenScope
    : mode === 'palette' && scopes.includes('device') ? 'device' : scopes[0] ?? null;
  const normalized = query.trim().toLowerCase();
  const searchKey = `${deviceId ?? 'current'}:${effectiveScope}:${offset}:${normalized}`;
  const [remote, setRemote] = useState<{ query: string; result: SearchResult } | null>(null);
  const [loading, setLoading] = useState(false);
  const [selecting, setSelecting] = useState(false);
  // A short neutral line, with the reason (and Retry) on its mark.
  const [error, setError] = useState<{ label: string; message: string; retry: () => void } | null>(null);
  const [attempt, setAttempt] = useState(0);
  const [scopeUnavailable, setScopeUnavailable] = useState(false);
  const [active, setActive] = useState(0);
  // The hit the reader is at; the list then folds away until asked for again.
  const [landed, setLanded] = useState<string | null>(null);
  const [listed, setListed] = useState(true);
  const landedNow = useRef(false);
  landedNow.current = landed !== null;
  const legacy = useRef(false);
  const cache = useRef(new Map<string, { result: SearchResult; at: number }>());
  const selection = useRef<AbortController | null>(null);
  useEffect(() => () => selection.current?.abort(), []);
  useEffect(() => {
    if (!open) {
      selection.current?.abort(); setSelecting(false); setLanded(null); setListed(true); setScope(null);
      if (restoreFocus.current) { trigger.current?.focus(); restoreFocus.current = false; }
      return;
    }
    const focused = document.activeElement;
    if (focused instanceof HTMLElement && focused !== document.body && !root.current?.contains(focused)) {
      const selected = window.getSelection();
      origin.current = { element: focused, range: focused.isContentEditable && selected?.rangeCount ? selected.getRangeAt(0).cloneRange() : null };
    } else if (!root.current?.contains(focused)) origin.current = null;
    const outside = (event: PointerEvent) => {
      // A failure's bubble opens at the page root but belongs to this search.
      if (event.target instanceof Element && event.target.closest('.error-mark-bubble')) return;
      if (!(event.target instanceof Node) || root.current?.contains(event.target)) return;
      // At a hit the reader scrolls and reads around it: the bar stays.
      if (landedNow.current) setListed(false); else closeCallback.current();
    };
    document.addEventListener('pointerdown', outside);
    return () => document.removeEventListener('pointerdown', outside);
  }, [open]);
  useEffect(() => {
    if (!open || landedNow.current) return;
    setScope(null); setOffset(0); setActive(0);
    if (mode === 'palette') setQuery('');
    input.current?.focus(); input.current?.select();
  }, [open, mode]);

  useEffect(() => {
    setActive(0);
    setError(null);
    setScopeUnavailable(false);
    if (!open || !normalized || !effectiveScope) { setLoading(false); return; }
    const cached = cache.current.get(searchKey);
    if (cached && Date.now() - cached.at < 30_000) {
      setRemote({ query: searchKey, result: cached.result });
      setLoading(false);
      return;
    }
    const controller = new AbortController();
    setLoading(true);
    const timer = window.setTimeout(async () => {
      try {
        let result: SearchResult | undefined;
        if (effectiveScope !== 'thread') {
          result = await searchConversations(normalized, effectiveScope === 'workspace' ? workspaceId : undefined, offset, controller.signal, ...deviceArgs(deviceId));
        }
        if (effectiveScope === 'thread' && !legacy.current) {
          try {
            const found = await searchThreadMessages(threadId, normalized, controller.signal, ...deviceArgs(deviceId));
            result = { ...found, matches: newestFirst(found.matches) };
          }
          catch (e) {
            if (controller.signal.aborted) return;
            if (e instanceof ApiError && e.statusCode === 404) legacy.current = true;
            else throw e;
          }
        }
        if (!result) {
          const seen = new Set<string>();
          const matches: ConversationSearchMatch[] = [];
          let before: string | undefined;
          do {
            if (controller.signal.aborted) return;
            const page = await fetchThreadConversationPage(threadId, before, controller.signal, ...deviceArgs(deviceId));
            if (controller.signal.aborted) return;
            const fresh = page.turns.filter(turn => !seen.has(turn.id));
            if (!fresh.length) break;
            fresh.forEach(turn => seen.add(turn.id));
            matches.push(...matchMessages(fresh, normalized));
            setRemote({ query: searchKey, result: { matches: matches.slice(0, THREAD_HITS), hasMore: matches.length > THREAD_HITS } });
            before = fresh[0]?.id;
            if (matches.length > THREAD_HITS || seen.size >= (page.totalTurnCount ?? seen.size)) break;
          } while (before);
          result = { matches: matches.slice(0, THREAD_HITS), hasMore: matches.length > THREAD_HITS };
        }
        if (controller.signal.aborted) return;
        // Bound retained searches; cache is scoped to this mounted thread only.
        if (cache.current.size >= 10) cache.current.delete(cache.current.keys().next().value!);
        cache.current.set(searchKey, { result, at: Date.now() });
        setRemote({ query: searchKey, result });
      } catch (e) {
        if (!controller.signal.aborted) {
          // A 404 can mean an older runtime or a removed workspace. Keep the
          // selected scope and never broaden it or scan histories on its behalf.
          if (effectiveScope !== 'thread' && e instanceof ApiError && e.statusCode === 404) {
            setScopeUnavailable(true);
          } else setError({ label: labels.failed, message: e instanceof Error && e.message ? e.message : labels.failed, retry: () => setAttempt(value => value + 1) });
        }
      } finally { if (!controller.signal.aborted) setLoading(false); }
    }, 250);
    return () => { window.clearTimeout(timer); controller.abort(); };
  }, [open, normalized, threadId, workspaceId, effectiveScope, offset, searchKey, attempt, deviceId]);

  const matches = useMemo(() => {
    if (!normalized) return [];
    const found = remote?.query === searchKey ? remote.result.matches : [];
    if (effectiveScope !== 'thread') return found;
    // The current live conversation is immediately searchable, even offline. Its
    // hits the answer does not have yet go where their turn is.
    const known = new Set(found.map(itemKey));
    const place = new Map(turns.map((turn, index) => [turn.id, index]));
    const merged = [...found];
    for (const match of matchMessages(turns, normalized)) {
      if (known.has(itemKey(match))) continue;
      const at = merged.findIndex(other => (place.get(other.turnId ?? '') ?? -1) < place.get(match.turnId)!);
      merged.splice(at < 0 ? merged.length : at, 0, match);
    }
    return merged.slice(0, THREAD_HITS);
  }, [normalized, remote, turns, searchKey, effectiveScope]);
  const more = remote?.query === searchKey && remote.result.hasMore;

  // One flat list for the arrow keys, drawn in groups.
  const groups = useMemo(() => {
    const asRow = (match: SearchMatch): Row => ({ kind: 'match', key: `match:${matchKey(match)}`, match });
    if (mode !== 'palette' || !palette) return normalized ? [{ id: 'matches', label: null, rows: matches.map(asRow) }] : [];
    const threads = normalized ? matchingThreads(palette.threads, normalized) : palette.recents;
    const shown = new Set(threads.map(thread => thread.key));
    // Threads this page does not list are found by their title on the device.
    const titles = matches.filter(match => isGlobal(match) && !match.turnId && !shown.has(`${deviceId ?? 'local'}:${match.threadId}`));
    return [
      { id: 'threads', label: normalized ? labels.threads : labels.recents, rows: [...threads.map((thread): Row => ({ kind: 'thread', key: `thread:${thread.key}`, thread })), ...titles.map(asRow)] },
      { id: 'actions', label: labels.actions, rows: (normalized ? matchingCommands(palette.commands, normalized) : palette.commands).map((command): Row => ({ kind: 'command', key: `command:${command.id}`, command })) },
      { id: 'matches', label: labels.messages, rows: matches.filter(match => !isGlobal(match) || match.turnId).map(asRow) },
    ].filter(group => group.rows.length);
  // The palette's rows are new on every page render; only an open field has them.
  }, [mode, palette, normalized, matches, deviceId, labels.threads, labels.recents, labels.actions, labels.messages]);
  const rows = groups.flatMap(group => group.rows);
  const current = rows[Math.min(active, rows.length - 1)];
  const position = landed === null ? -1 : matches.findIndex(match => itemKey(match) === landed);
  useEffect(() => {
    if (open && listed && current) document.getElementById(`${listId}-${active}`)?.scrollIntoView?.({ block: 'nearest' });
  }, [open, listed, active, current?.key, listId]);

  const close = (then?: () => void) => {
    const back = origin.current;
    // Now, not after the render: what runs next (a window) remembers this focus as its opener.
    if (back?.element.isConnected) {
      back.element.focus({ preventScroll: true });
      if (back.range?.startContainer.isConnected) { const selected = window.getSelection(); selected?.removeAllRanges(); selected?.addRange(back.range); }
    } else restoreFocus.current = true;
    onClose();
    then?.();
  };
  const select = async (match: SearchMatch) => {
    if (isGlobal(match) && (match.threadId !== threadId || !match.turnId || !match.itemId)) {
      onNavigate(match, query.trim()); close(); return;
    }
    if (!match.turnId || !match.itemId) return;
    if (selecting) return;
    selection.current?.abort();
    const controller = new AbortController();
    selection.current = controller;
    setSelecting(true); setError(null);
    try {
      const loaded = turns.find(turn => turn.id === match.turnId && !turn.hasDeferredItems);
      const turn = loaded ?? await fetchThreadTurnDetail(threadId, match.turnId, ...deviceArgs(deviceId));
      if (controller.signal.aborted) return;
      // The field stays as this thread's find bar, wherever the hit was found from.
      landedNow.current = true;
      setLanded(itemKey(match)); setListed(false); setScope('thread'); setOffset(0);
      if (mode !== 'find') onOpen('find');
      if (touch) input.current?.blur();
      onSelect([turn], match.turnId, match.itemId, query.trim());
    } catch (e) {
      if (!controller.signal.aborted) setError({ label: labels.openFailed, message: e instanceof Error && e.message ? e.message : labels.openFailed, retry: () => void select(match) });
    } finally { if (!controller.signal.aborted) setSelecting(false); }
  };
  const choose = (row: Row) => {
    if (row.kind === 'match') void select(row.match);
    else if (row.kind === 'thread') close(() => palette?.onNavigate(row.thread.href));
    // It only changes what this same field is for.
    else if (row.command.id === 'find-in-thread') row.command.run();
    else close(row.command.run);
  };
  const step = (by: 1 | -1) => {
    if (!matches.length) return;
    const from = position >= 0 ? position : by > 0 ? active - 1 : active;
    void select(matches[(from + by + matches.length) % matches.length]!);
  };
  const type = (value: string) => { setQuery(value); setOffset(0); setActive(0); setLanded(null); setListed(true); };
  const moveIn = (by: 1 | -1) => {
    if (!listed) { setListed(true); setActive(Math.max(0, position)); return; }
    if (rows.length) setActive(index => (Math.min(index, rows.length - 1) + by + rows.length) % rows.length);
  };
  // Typing in the thread: the field says which hit of how many, and steps through them.
  const counting = mode === 'find' && effectiveScope === 'thread' && matches.length > 0;
  const index = (position >= 0 ? position : Math.min(active, matches.length - 1)) + 1;
  const status = selecting ? labels.opening : loading ? labels.searching : labels.count(matches.length, more);
  const searches = Boolean(normalized && effectiveScope);
  const dropdown = (listed && (groups.length > 0 || Boolean(normalized))) || Boolean(error) || scopeUnavailable;

  return <div ref={root} className={`workbench-search ${open ? 'is-open' : ''} ${landed ? 'is-landed' : ''}`} style={sheet}>
    {!open ? <button ref={trigger} className="matter-search-trigger" aria-label={labels.trigger} title={`${labels.trigger} (${formatShortcut('Mod+K')})`} onClick={() => onOpen('palette')}>
      <Search data-icon="search" /><span>{labels.trigger}</span>
    </button> : <>
      <div className="workbench-search-field">
        {effectiveScope && <ConversationSearchScopePicker value={effectiveScope} allowGlobal={allowGlobal} scopes={scopes} labels={labels}
          onChange={value => { selection.current?.abort(); setSelecting(false); setScope(value); setOffset(0); setLanded(null); setListed(true); input.current?.focus(); }} />}
        <Search data-icon="search" size={16} aria-hidden="true" />
        <input ref={input} role="combobox" aria-label={labels.input}
          placeholder={mode === 'palette' ? labels.palettePlaceholder : effectiveScope === 'thread' ? labels.placeholder : labels.globalPlaceholder}
          aria-autocomplete="list" aria-expanded={dropdown} aria-controls={dropdown ? listId : undefined}
          aria-activedescendant={dropdown && listed && current ? `${listId}-${rows.indexOf(current)}` : undefined}
          value={query} maxLength={200} onChange={event => type(event.target.value)}
          onClick={() => { if (landed) moveIn(1); }}
          onKeyDown={event => {
            if (event.key === 'Escape') { event.stopPropagation(); close(); }
            if (event.key === 'ArrowDown' || event.key === 'ArrowUp') { event.preventDefault(); moveIn(event.key === 'ArrowDown' ? 1 : -1); }
            if (event.key === 'Enter' && !event.nativeEvent.isComposing) {
              event.preventDefault();
              if (counting && (event.shiftKey || !listed)) step(event.shiftKey ? -1 : 1);
              else if (current && listed) choose(current);
            }
          }} />
        {counting && <>
          <span className="workbench-search-position" role="status" aria-label={labels.position(index, matches.length, more)}>{index} / {matches.length}{more ? '+' : ''}</span>
          {/* Older is up the page: the arrows point where the page goes. */}
          <button type="button" aria-label={labels.next} title={`${labels.next} (Enter)`} onMouseDown={event => event.preventDefault()} onClick={() => step(1)}><ChevronUp size={16} /></button>
          <button type="button" aria-label={labels.prev} title={`${labels.prev} (${formatShortcut('Shift+Enter')})`} onMouseDown={event => event.preventDefault()} onClick={() => step(-1)}><ChevronDown size={16} /></button>
        </>}
        <button type="button" aria-label={labels.close} onClick={() => close()}><X size={16} /></button>
      </div>
      {dropdown && <div className="workbench-search-dropdown" aria-label={labels.results}>
        {mode !== 'palette' && !counting && <p role="status">{status}</p>}
        {mode !== 'palette' && effectiveScope !== 'thread' && <p>{labels.localScope} · {deviceLabel}</p>}
        {scopeUnavailable && <p className="flex items-center gap-1">{labels.failed}<ErrorMark message={labels.scopeUnavailable} /></p>}
        {error && <p className="flex items-center gap-1">{error.label}<ErrorMark message={error.message} onRetry={error.retry} /></p>}
        {listed && <>
          <div id={listId} className="workbench-search-results" role="listbox" aria-label={labels.matches}>
            {groups.map(group => <div key={group.id} role="group" aria-label={group.label ?? labels.matches}>
              {group.label && <h3 className="workbench-search-heading" aria-hidden="true">{group.label}</h3>}
              {group.rows.map(row => {
                const at = rows.indexOf(row);
                return <button key={row.key} id={`${listId}-${at}`} type="button" role="option" tabIndex={-1}
                  className={row.kind === 'match' && row.match.turnId ? 'workbench-search-match' : 'workbench-search-row'}
                  aria-selected={row === current} disabled={selecting}
                  onMouseMove={() => { if (at !== active) setActive(at); }} onMouseDown={event => event.preventDefault()}
                  onClick={() => choose(row)}>
                  {row.kind === 'thread' ? <>
                    <span className="workbench-search-icon"><StatusMark status={row.thread.status} /></span>
                    <span className="workbench-search-title">{row.thread.title}</span>
                    <small>{row.thread.subtitle}</small>
                  </> : row.kind === 'command' ? <>
                    <span className="workbench-search-icon" aria-hidden="true">{row.command.icon}</span>
                    <span className="workbench-search-title">{row.command.label}</span>
                    {row.command.shortcut && !touch && <kbd>{formatShortcut(row.command.shortcut)}</kbd>}
                  </> : mode === 'palette' && isGlobal(row.match) && !row.match.turnId ? <>
                    <span className="workbench-search-icon" aria-hidden="true"><MessageSquare /></span>
                    <span className="workbench-search-title">{row.match.threadTitle}</span>
                    <small>{row.match.workspaceLabel}</small>
                  </> : <>
                    <strong>{isGlobal(row.match) ? `${row.match.threadTitle} · ${row.match.workspaceLabel} · ` : ''}
                      {row.match.role === 'You' ? labels.you : row.match.role === 'Title' ? labels.title : labels.assistant}</strong>
                    <ConversationSearchExcerpt text={row.match.text} query={normalized} />
                  </>}
                </button>;
              })}
            </div>)}
          </div>
          {mode === 'palette' && normalized && !rows.length && !(searches && loading) && <p>{searches && !scopeUnavailable && !error ? labels.empty : labels.nothing}</p>}
          {mode === 'palette' && searches && loading && <p role="status">{labels.searching}</p>}
          {mode !== 'palette' && !loading && !error && !scopeUnavailable && !matches.length && <p>{labels.empty}</p>}
          {effectiveScope === 'thread' && more && <p>{labels.refine(matches.length)}</p>}
          {effectiveScope !== 'thread' && (offset > 0 || more) && <div className="workbench-search-pagination">
            {offset > 0 && <button type="button" disabled={loading} onClick={() => { setOffset(Math.max(0, offset - 50)); setActive(0); }}>{labels.previous}</button>}
            {more && offset < 10_000 && <button type="button" disabled={loading}
              onClick={() => { setOffset(remote.result.nextOffset ?? offset + 50); setActive(0); }}>{labels.more}</button>}
          </div>}
        </>}
      </div>}
    </>}
  </div>;
}
