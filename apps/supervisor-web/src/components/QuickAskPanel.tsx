import { useEffect, useId, useLayoutEffect, useRef, useState, type FormEvent, type KeyboardEvent, type ReactNode } from 'react';
import { createPortal } from 'react-dom';
import { Eraser, MessageCircleQuestion, MessagesSquare, Pencil, Plus, Send, Square, X } from 'lucide-react';
import type { ReasoningEffortDto } from '@pockymoe/shared';
import {
  CopyButton,
  ErrorMark,
  StatusMark,
  agentDisplayName,
  confirmAsync,
  formatReasoningEffortLabel,
  matchesSendModKey,
  shortModelName,
  useLongPress,
  useModalFocus,
  useSheetViewport,
  type PromptQuote,
} from '@pockymoe/thread-ui';
import { translate as t, useI18n } from '@pockymoe/thread-ui/i18n';
import { Body as Markdown } from './git/pr/review/parts';
import { ManagedObjectMenu, type ManagedAction, type ManagedObjectMenuHandle } from './managed/ManagedObjectMenu';
import { QUICK_ASK_DRAFT, type QuickAskConversation, type QuickAskExchange } from '../pages/useQuickAsk';
import { useMediaQuery } from '../lib/useMediaQuery';
import './quick-ask.css';

/** What the panel shows and does; `useQuickAsk` provides it. */
export interface QuickAskPanelState {
  conversations: QuickAskConversation[];
  activeId: string;
  quote: PromptQuote | null;
  /** A question is on its way to the device. */
  sending: boolean;
  loadError: string | null;
  actionError: string | null;
  unread(conversation: QuickAskConversation): boolean;
  ask(text: string): void;
  retry(conversationId: string, exchangeId: string): void;
  stop(conversationId: string, exchangeId: string): void;
  rename(conversationId: string, title: string | null): Promise<void>;
  remove(conversationId: string): Promise<void>;
  clear(): Promise<void>;
  refresh(): void;
  select(conversationId: string): void;
  newConversation(): void;
  removeQuote(): void;
  close(): void;
}

/** The conversation's name: its own, else its place among the thread's asides. */
export function quickAskTitle(conversations: QuickAskConversation[], conversation: QuickAskConversation) {
  return conversation.title?.trim() || t('workbench.quickAskUntitled', { count: conversations.indexOf(conversation) + 1 });
}

function errorTitle(errorClass: string | undefined) {
  switch (errorClass) {
    case 'model': return t('workbench.quickAskErrorModel');
    case 'timeout': return t('workbench.quickAskErrorTimeout');
    case 'interrupted': return t('workbench.quickAskErrorInterrupted');
    case 'unsupported': return t('workbench.quickAskErrorUnsupported');
    case 'start': case 'harness_unavailable': return t('workbench.quickAskErrorStart');
    case 'harness_exited': return t('workbench.quickAskErrorExited');
    default: return t('workbench.quickAskErrorOther');
  }
}

/** Who answered, compactly, like a turn's footer: harness · model · effort · via upstream · time. */
function AnswerFooter({ exchange }: { exchange: QuickAskExchange }) {
  const { meta } = exchange;
  const parts = [
    meta.harness ? agentDisplayName(meta.harness) : null,
    meta.model ? shortModelName(meta.model) : null,
    meta.effort ? formatReasoningEffortLabel(meta.effort as ReasoningEffortDto) : null,
    meta.upstream ? t('workbench.quickAskVia', { upstream: meta.upstream }) : null,
    meta.seconds != null ? t('workbench.quickAskSeconds', { seconds: meta.seconds < 10 ? meta.seconds.toFixed(1) : Math.round(meta.seconds) }) : null,
  ].filter(Boolean);
  if (!parts.length) return null;
  const usage = meta.usage;
  const cached = usage && usage.inputTokens > 0 ? Math.round((usage.cachedInputTokens / usage.inputTokens) * 100) : null;
  const detail = [
    meta.model,
    usage ? t('workbench.quickAskUsage', { input: usage.inputTokens.toLocaleString(), cached: usage.cachedInputTokens.toLocaleString(), output: usage.outputTokens.toLocaleString() }) : null,
  ].filter(Boolean).join('\n');
  return (
    <p className="quick-ask-footer" title={detail || undefined} data-testid="quick-ask-footer">
      <span>{parts.join(' · ')}</span>
      {cached != null && cached > 0 ? <span className="quick-ask-footer-cache">{t('workbench.quickAskCached', { percent: cached })}</span> : null}
    </p>
  );
}

function ExchangeView({ exchange, onRetry, onStop }: { exchange: QuickAskExchange; onRetry: () => void; onStop: () => void }) {
  const quote = exchange.quote as PromptQuote | undefined;
  const answering = exchange.status === 'answering';
  const answer = exchange.answer.trim();
  return (
    <div className="quick-ask-exchange" data-testid="quick-ask-exchange" data-status={exchange.status}>
      <div className="quick-ask-question">
        {quote?.text ? <blockquote className="quick-ask-quoted" aria-label={t('workbench.quickAskQuoted')}>{quote.text}</blockquote> : null}
        <p>{exchange.text}</p>
      </div>
      <div className="quick-ask-answer" aria-busy={answering || undefined}>
        {answer ? <Markdown text={exchange.answer} /> : null}
        {answering ? (
          // A wait of unknown length: a still mark and what it is doing (ui-principles §6), with Stop.
          <p className="quick-ask-status" role="status">
            <StatusMark status="running" label={t('workbench.quickAskAnswering')} />
            {exchange.phase === 'writing' ? t('workbench.quickAskAnswering')
              : exchange.phase === 'thinking' ? t('workbench.quickAskThinking')
              : t('workbench.quickAskStarting')}
            <button type="button" className="quick-ask-stop" onClick={onStop}>
              <Square size={11} aria-hidden="true" />{t('workbench.quickAskStop')}
            </button>
          </p>
        ) : exchange.status === 'failed' ? (
          <p className="quick-ask-status">
            {answer ? t('workbench.quickAskUnfinished') : errorTitle(exchange.errorClass)}
            <ErrorMark message={answer ? errorTitle(exchange.errorClass) : (exchange.error ?? errorTitle(exchange.errorClass))}
              {...(answer && exchange.error ? { detail: exchange.error } : {})}
              announce={false} onRetry={onRetry} retryLabel={t('workbench.quickAskRetry')} />
          </p>
        ) : exchange.status === 'stopped' ? (
          <p className="quick-ask-status">
            {t('workbench.quickAskStopped')}
            <button type="button" className="quick-ask-stop" onClick={onRetry}>{t('workbench.quickAskRetry')}</button>
          </p>
        ) : !answer ? (
          <p className="quick-ask-status">{exchange.meta.refusedTools ? t('workbench.quickAskNoTools') : t('workbench.quickAskFailed')}</p>
        ) : null}
        {!answering && answer && exchange.status === 'answered' ? <CopyButton value={answer} label={t('workbench.quickAskCopy')} className="quick-ask-copy" /> : null}
        {!answering ? <AnswerFooter exchange={exchange} /> : null}
      </div>
    </div>
  );
}

/** One conversation's tab: select, close, and its menu on a right click or a long press. */
function QuickAskTab({ id, label, selected, status, renaming, onSelect, onClose, onMenu, onRename, onRenameEnd }: {
  id: string;
  label: string;
  selected: boolean;
  status: string | null;
  renaming: boolean;
  onSelect: () => void;
  onClose: () => void;
  onMenu: (x: number, y: number) => void;
  onRename: (title: string) => void;
  onRenameEnd: () => void;
}) {
  const longPress = useLongPress(point => onMenu(point.x, point.y));
  const [draft, setDraft] = useState(label);
  useEffect(() => { if (renaming) setDraft(label); }, [renaming, label]);
  return (
    <div className="quick-ask-tab" data-selected={selected || undefined} data-conversation={id}
      onContextMenu={event => { if (renaming) return; event.preventDefault(); onMenu(event.clientX, event.clientY); }} {...longPress}>
      {renaming ? (
        <input
          className="quick-ask-tab-input"
          aria-label={t('workbench.quickAskRenameLabel')}
          value={draft}
          autoFocus
          maxLength={80}
          onChange={event => setDraft(event.target.value)}
          onKeyDown={event => {
            if (event.key === 'Enter' && !event.nativeEvent.isComposing) { event.preventDefault(); onRename(draft); }
            if (event.key === 'Escape') { event.preventDefault(); event.stopPropagation(); onRenameEnd(); }
          }}
          onBlur={() => onRename(draft)}
        />
      ) : (
        <button type="button" role="tab" aria-selected={selected} className="quick-ask-tab-select" onClick={onSelect}>
          {status ? <StatusMark status={status} /> : null}
          <span className="quick-ask-tab-label">{label}</span>
        </button>
      )}
      <button type="button" className="quick-ask-tab-close" aria-label={`${t('workbench.quickAskCloseConversation')}: ${label}`} title={t('workbench.quickAskCloseConversation')} onClick={onClose}>
        <X size={12} aria-hidden="true" />
      </button>
    </div>
  );
}

/**
 * Quick asks (docs/quick-ask.md): side conversations about the open thread,
 * answered from its context and never added to it. Several conversations sit
 * in tabs like terminals; answers stream in, with Stop, and each says what
 * answered it. On a desktop it is a compact panel beside the conversation, at
 * the right of its column above the composer; on a phone a bottom sheet
 * (ui-principles §4). Focus goes in and comes back on close; Esc closes.
 */
export function QuickAskPanel({ state, conversation, sendShortcut, onToSideChat }: {
  state: QuickAskPanelState;
  /** The conversation column the desktop panel sits in. */
  conversation: () => HTMLElement | null;
  sendShortcut: 'enter' | 'ctrlEnter';
  /** Continue a conversation in a side chat; absent when side chats are not offered. */
  onToSideChat?: ((conversationId: string) => void) | undefined;
}) {
  useI18n();
  const phone = useMediaQuery('(max-width: 639px)');
  const panel = useRef<HTMLDivElement>(null);
  const log = useRef<HTMLDivElement>(null);
  const menu = useRef<ManagedObjectMenuHandle>(null);
  const titleId = useId();
  const [text, setText] = useState('');
  const [renaming, setRenaming] = useState<string | null>(null);
  const [place, setPlace] = useState<{ right: number; bottom: number; width: number; maxHeight: number } | null>(null);
  const sheet = useSheetViewport(phone);
  useModalFocus(panel, true, state.close, 'textarea');

  // Beside the conversation: its right edge, just above the composer.
  useLayoutEffect(() => {
    if (phone) return;
    // The column's own composer: the panel stands just above it.
    const composerOf = (column: HTMLElement | null) => column?.closest('[data-testid="primary-pane"], .thread-graph-chat-panel, main')
      ?.querySelector<HTMLElement>('[data-testid="chat-composer"]') ?? null;
    const update = () => {
      const node = conversation();
      const column = node?.getBoundingClientRect();
      const view = { width: window.innerWidth, height: window.innerHeight };
      if (!column || column.width === 0) {
        setPlace({ right: 16, bottom: 96, width: Math.min(420, view.width - 32), maxHeight: Math.min(600, view.height - 120) });
        return;
      }
      const composer = composerOf(node ?? null)?.getBoundingClientRect();
      const floor = composer && composer.height > 0 ? composer.top : column.bottom;
      const width = Math.max(300, Math.min(420, column.width - 32));
      setPlace({
        right: Math.max(8, view.width - column.right + 16),
        bottom: Math.max(8, view.height - floor + 10),
        width,
        maxHeight: Math.max(260, Math.min(600, floor - column.top - 20)),
      });
    };
    update();
    const column = conversation();
    const composer = composerOf(column);
    const observer = typeof ResizeObserver === 'function' ? new ResizeObserver(update) : null;
    if (column) observer?.observe(column);
    if (composer) observer?.observe(composer);
    window.addEventListener('resize', update);
    return () => { observer?.disconnect(); window.removeEventListener('resize', update); };
  }, [phone, conversation]);

  const { conversations, activeId } = state;
  const active = conversations.find(item => item.id === activeId) ?? null;
  const exchanges = active?.exchanges ?? [];
  const running = exchanges.find(exchange => exchange.status === 'answering') ?? null;

  // A new question, a streamed piece or a switch shows the bottom of the log.
  const last = exchanges[exchanges.length - 1];
  useEffect(() => {
    const node = log.current;
    if (node) node.scrollTop = node.scrollHeight;
  }, [activeId, exchanges.length, last?.status, last?.answer.length]);

  const answered = exchanges.some(exchange => exchange.status === 'answered' && exchange.answer.trim());
  const busy = state.sending || Boolean(running);
  const submit = (event?: FormEvent) => {
    event?.preventDefault();
    if (!text.trim() || busy) return;
    state.ask(text);
    setText('');
  };
  const keys = (event: KeyboardEvent<HTMLTextAreaElement>) => {
    if (event.key !== 'Enter' || event.nativeEvent.isComposing) return;
    const send = sendShortcut === 'enter' ? !event.shiftKey && !matchesSendModKey(event) : matchesSendModKey(event);
    if (send) { event.preventDefault(); submit(); }
  };
  const focusInput = () => requestAnimationFrame(() => panel.current?.querySelector<HTMLTextAreaElement>('textarea')?.focus());

  const closeConversation = async (item: QuickAskConversation | null) => {
    if (!item) { state.remove(QUICK_ASK_DRAFT); focusInput(); return; }
    if (item.exchanges.length && !await confirmAsync({
      title: t('workbench.quickAskCloseTitle'),
      description: t('workbench.quickAskCloseBody', { count: item.exchanges.length, title: quickAskTitle(conversations, item) }),
      confirmLabel: t('workbench.quickAskCloseConfirm'),
      tone: 'danger',
    })) return;
    await state.remove(item.id).catch(() => state.refresh());
    focusInput();
  };
  const clearAll = async () => {
    if (!await confirmAsync({
      title: t('workbench.quickAskClearTitle'),
      description: t('workbench.quickAskClearBody', { count: conversations.length }),
      confirmLabel: t('workbench.quickAskClear'),
      tone: 'danger',
    })) return;
    await state.clear().catch(() => state.refresh());
    focusInput();
  };
  const rename = (id: string, title: string) => {
    setRenaming(null);
    const item = conversations.find(entry => entry.id === id);
    if (!item || title.trim() === quickAskTitle(conversations, item)) return;
    state.rename(id, title).catch(() => state.refresh());
  };

  const items: ManagedAction[] = active ? [
    { id: 'rename', label: t('workbench.quickAskRename'), icon: <Pencil size={15} />, onSelect: () => setRenaming(active.id) },
    ...(onToSideChat ? [{
      id: 'side-chat', label: t('workbench.quickAskToSideChat'), icon: <MessagesSquare size={15} />, onSelect: () => onToSideChat(active.id),
      disabled: !answered || busy, ...(!answered || busy ? { disabledReason: busy ? t('workbench.quickAskWait') : t('workbench.quickAskToSideChatHint') } : {}),
    }] : []),
    { id: 'close', label: t('workbench.quickAskCloseConversation'), icon: <X size={15} />, onSelect: () => { void closeConversation(active); }, tone: 'danger' as const, separator: true },
    { id: 'clear', label: t('workbench.quickAskClearAll'), icon: <Eraser size={15} />, onSelect: () => { void clearAll(); }, tone: 'danger' as const },
  ] : [
    { id: 'clear', label: t('workbench.quickAskClearAll'), icon: <Eraser size={15} />, onSelect: () => { void clearAll(); }, tone: 'danger' as const },
  ];

  const tabStatus = (item: QuickAskConversation) => {
    const latest = item.exchanges[item.exchanges.length - 1];
    if (latest?.status === 'answering') return 'running';
    if (state.unread(item)) return latest?.status === 'failed' ? 'failed' : 'unread';
    return null;
  };
  const showTabs = conversations.length > 0;
  let tabs: ReactNode = null;
  if (showTabs) {
    tabs = (
      <div className="quick-ask-tabs">
        <div className="quick-ask-tab-list" role="tablist" aria-label={t('workbench.quickAskConversations')}>
          {conversations.map(item => (
            <QuickAskTab
              key={item.id}
              id={item.id}
              label={quickAskTitle(conversations, item)}
              selected={item.id === activeId}
              status={tabStatus(item)}
              renaming={renaming === item.id}
              onSelect={() => { state.select(item.id); focusInput(); }}
              onClose={() => { void closeConversation(item); }}
              onMenu={(x, y) => { state.select(item.id); menu.current?.openAt(x, y); }}
              onRename={title => rename(item.id, title)}
              onRenameEnd={() => setRenaming(null)}
            />
          ))}
          {activeId === QUICK_ASK_DRAFT ? (
            <div className="quick-ask-tab" data-selected="true" data-conversation={QUICK_ASK_DRAFT}>
              <button type="button" role="tab" aria-selected="true" className="quick-ask-tab-select">
                <span className="quick-ask-tab-label">{t('workbench.quickAskNew')}</span>
              </button>
              <button type="button" className="quick-ask-tab-close" aria-label={`${t('workbench.quickAskCloseConversation')}: ${t('workbench.quickAskNew')}`} title={t('workbench.quickAskCloseConversation')} onClick={() => { void closeConversation(null); }}>
                <X size={12} aria-hidden="true" />
              </button>
            </div>
          ) : null}
        </div>
        <button type="button" className="quick-ask-icon-btn is-small" aria-label={t('workbench.quickAskNew')} title={t('workbench.quickAskNew')}
          disabled={activeId === QUICK_ASK_DRAFT} onClick={() => { state.newConversation(); focusInput(); }}>
          <Plus size={15} aria-hidden="true" />
        </button>
      </div>
    );
  }

  return createPortal(
    <>
      {phone ? <div className="quick-ask-scrim" aria-hidden="true" onClick={state.close} /> : null}
      <div
        ref={panel}
        role="dialog"
        aria-modal={phone ? 'true' : undefined}
        aria-labelledby={titleId}
        className={`quick-ask-panel ${phone ? 'is-sheet' : ''}`.trim()}
        style={phone ? sheet : place ? { right: place.right, bottom: place.bottom, width: place.width, maxHeight: place.maxHeight } : { visibility: 'hidden' }}
        data-testid="quick-ask-panel"
      >
        {phone ? <div className="quick-ask-grabber" aria-hidden="true" /> : null}
        <header className="quick-ask-header">
          <MessageCircleQuestion size={16} aria-hidden="true" />
          <div className="quick-ask-heading">
            <h2 id={titleId} className="quick-ask-title">{t('workbench.quickAsk')}</h2>
            <p className="quick-ask-note">{t('workbench.quickAskNote')}</p>
          </div>
          {conversations.length ? <ManagedObjectMenu ref={menu} name={active ? quickAskTitle(conversations, active) : t('workbench.quickAskConversations')} items={items} className="quick-ask-icon-btn" menuClassName="quick-ask-menu" /> : null}
          <button type="button" className="quick-ask-icon-btn" aria-label={t('workbench.quickAskClose')} title={t('workbench.quickAskClose')} onClick={state.close}>
            <X size={16} aria-hidden="true" />
          </button>
        </header>
        {tabs}
        {state.loadError && !conversations.length ? (
          <p className="quick-ask-status quick-ask-load-error">
            {t('workbench.quickAskLoadFailed')}
            <ErrorMark message={state.loadError} onRetry={state.refresh} retryLabel={t('workbench.quickAskRetry')} />
          </p>
        ) : null}
        {exchanges.length > 0 ? (
          <div ref={log} className="quick-ask-log" role="log" aria-label={t('workbench.quickAskConversation')}>
            {exchanges.map(exchange => (
              <ExchangeView key={exchange.id} exchange={exchange}
                onRetry={() => state.retry(exchange.conversationId, exchange.id)}
                onStop={() => state.stop(exchange.conversationId, exchange.id)} />
            ))}
          </div>
        ) : null}
        <form className="quick-ask-form" onSubmit={submit}>
          {state.quote ? (
            <div className="quick-ask-quote-chip">
              <blockquote aria-label={t('workbench.quickAskQuoted')}>{state.quote.text}</blockquote>
              <button type="button" className="quick-ask-icon-btn is-small" aria-label={t('chat.quoteRemove')} title={t('chat.quoteRemove')} onClick={state.removeQuote}>
                <X size={14} aria-hidden="true" />
              </button>
            </div>
          ) : null}
          <textarea
            className="quick-ask-input"
            rows={2}
            value={text}
            placeholder={exchanges.length ? t('workbench.quickAskFollowUp') : t('workbench.quickAskPlaceholder')}
            aria-label={t('workbench.quickAsk')}
            onChange={event => setText(event.target.value)}
            onKeyDown={keys}
          />
          <div className="quick-ask-actions">
            {onToSideChat && active ? (
              <button type="button" className="quick-ask-secondary" disabled={!answered || busy} title={t('workbench.quickAskToSideChatHint')} onClick={() => onToSideChat(active.id)}>
                <MessagesSquare size={15} aria-hidden="true" />{t('workbench.quickAskToSideChat')}
              </button>
            ) : null}
            {state.actionError ? <ErrorMark message={state.actionError} /> : null}
            {running ? (
              <button type="button" className="quick-ask-send is-stop" onClick={() => state.stop(running.conversationId, running.id)}>
                <Square size={13} aria-hidden="true" />{t('workbench.quickAskStop')}
              </button>
            ) : (
              <button type="submit" className="quick-ask-send" disabled={!text.trim() || busy}>
                <Send size={15} aria-hidden="true" />{t('workbench.quickAskSend')}
              </button>
            )}
          </div>
        </form>
      </div>
    </>,
    document.body,
  );
}
