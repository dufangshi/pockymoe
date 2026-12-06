import { useEffect, useId, useLayoutEffect, useRef, useState, type FormEvent, type KeyboardEvent } from 'react';
import { createPortal } from 'react-dom';
import { Loader2, MessageCircleQuestion, MessagesSquare, Send, X } from 'lucide-react';
import { CopyButton, ErrorMark, matchesSendModKey, useModalFocus, useSheetViewport, type PromptQuote } from '@pockymoe/thread-ui';
import { translate as t, useI18n } from '@pockymoe/thread-ui/i18n';
import { Body as Markdown } from './git/pr/review/parts';
import type { QuickAskEntry } from '../pages/useQuickAsk';
import { useMediaQuery } from '../lib/useMediaQuery';
import './quick-ask.css';

/**
 * A quick ask (docs/quick-ask.md): side questions about the open thread,
 * answered once from its context and never added to it. On a desktop it is a
 * compact panel beside the conversation, at the right of its column above the
 * composer, so the thread stays readable while it is open; it does not follow
 * a message, so nothing anchors it to content that scrolls away. On a phone it
 * is a bottom sheet (ui-principles §4). Focus goes in and comes back on close;
 * Esc closes. "Continue in side chat" carries the exchanges into a side chat.
 */
export function QuickAskPanel({
  entries,
  quote,
  conversation,
  sendShortcut,
  onAsk,
  onRetry,
  onRemoveQuote,
  onClose,
  onToSideChat,
}: {
  entries: QuickAskEntry[];
  /** The passage the next question is about. */
  quote: PromptQuote | null;
  /** The conversation column the desktop panel sits in. */
  conversation: () => HTMLElement | null;
  sendShortcut: 'enter' | 'ctrlEnter';
  onAsk: (text: string) => void;
  onRetry: (id: string) => void;
  onRemoveQuote: () => void;
  onClose: () => void;
  /** Absent when side chats are not offered. */
  onToSideChat?: (() => void) | undefined;
}) {
  useI18n();
  const phone = useMediaQuery('(max-width: 639px)');
  const panel = useRef<HTMLDivElement>(null);
  const log = useRef<HTMLDivElement>(null);
  const titleId = useId();
  const [text, setText] = useState('');
  const [place, setPlace] = useState<{ right: number; bottom: number; width: number; maxHeight: number } | null>(null);
  const sheet = useSheetViewport(phone);
  useModalFocus(panel, true, onClose, 'textarea');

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
        setPlace({ right: 16, bottom: 96, width: Math.min(400, view.width - 32), maxHeight: Math.min(560, view.height - 120) });
        return;
      }
      const composer = composerOf(node ?? null)?.getBoundingClientRect();
      const floor = composer && composer.height > 0 ? composer.top : column.bottom;
      const width = Math.max(280, Math.min(400, column.width - 32));
      setPlace({
        right: Math.max(8, view.width - column.right + 16),
        bottom: Math.max(8, view.height - floor + 10),
        width,
        maxHeight: Math.max(240, Math.min(560, floor - column.top - 20)),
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

  // A new question or answer shows at the bottom of the log.
  const last = entries[entries.length - 1];
  useEffect(() => {
    const node = log.current;
    if (node) node.scrollTop = node.scrollHeight;
  }, [entries.length, last?.pending, last?.answer]);

  const answered = entries.some(entry => entry.answer);
  const asking = entries.some(entry => entry.pending);
  const submit = (event?: FormEvent) => {
    event?.preventDefault();
    if (!text.trim() || asking) return;
    onAsk(text);
    setText('');
  };
  const keys = (event: KeyboardEvent<HTMLTextAreaElement>) => {
    if (event.key !== 'Enter' || event.nativeEvent.isComposing) return;
    const send = sendShortcut === 'enter' ? !event.shiftKey && !matchesSendModKey(event) : matchesSendModKey(event);
    if (send) { event.preventDefault(); submit(); }
  };

  return createPortal(
    <>
      {phone ? <div className="quick-ask-scrim" aria-hidden="true" onClick={onClose} /> : null}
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
          <button type="button" className="quick-ask-icon-btn" aria-label={t('workbench.quickAskClose')} title={t('workbench.quickAskClose')} onClick={onClose}>
            <X size={16} aria-hidden="true" />
          </button>
        </header>
        {entries.length > 0 ? (
          <div ref={log} className="quick-ask-log" role="log" aria-label={t('workbench.quickAskConversation')}>
            {entries.map(entry => (
              <div key={entry.id} className="quick-ask-exchange" data-testid="quick-ask-exchange">
                <div className="quick-ask-question">
                  {entry.quote ? <blockquote className="quick-ask-quoted" aria-label={t('workbench.quickAskQuoted')}>{entry.quote.text}</blockquote> : null}
                  <p>{entry.text}</p>
                </div>
                <div className="quick-ask-answer" aria-busy={entry.pending || undefined}>
                  {entry.pending ? (
                    <p className="quick-ask-status" role="status"><Loader2 size={14} className="request-spin" aria-hidden="true" />{t('workbench.quickAskAnswering')}</p>
                  ) : entry.error ? (
                    <p className="quick-ask-status">{t('workbench.quickAskFailed')}<ErrorMark message={entry.error} onRetry={() => onRetry(entry.id)} retryLabel={t('workbench.quickAskRetry')} /></p>
                  ) : entry.answer ? (
                    <>
                      <Markdown text={entry.answer} />
                      <CopyButton value={entry.answer} label={t('workbench.quickAskCopy')} className="quick-ask-copy" />
                    </>
                  ) : (
                    <p className="quick-ask-status">{entry.refusedTools ? t('workbench.quickAskNoTools') : t('workbench.quickAskFailed')}</p>
                  )}
                </div>
              </div>
            ))}
          </div>
        ) : null}
        <form className="quick-ask-form" onSubmit={submit}>
          {quote ? (
            <div className="quick-ask-quote-chip">
              <blockquote aria-label={t('workbench.quickAskQuoted')}>{quote.text}</blockquote>
              <button type="button" className="quick-ask-icon-btn is-small" aria-label={t('chat.quoteRemove')} title={t('chat.quoteRemove')} onClick={onRemoveQuote}>
                <X size={14} aria-hidden="true" />
              </button>
            </div>
          ) : null}
          <textarea
            className="quick-ask-input"
            rows={2}
            value={text}
            placeholder={entries.length ? t('workbench.quickAskFollowUp') : t('workbench.quickAskPlaceholder')}
            aria-label={t('workbench.quickAsk')}
            onChange={event => setText(event.target.value)}
            onKeyDown={keys}
          />
          <div className="quick-ask-actions">
            {onToSideChat ? (
              <button type="button" className="quick-ask-secondary" disabled={!answered || asking} title={t('workbench.quickAskToSideChatHint')} onClick={onToSideChat}>
                <MessagesSquare size={15} aria-hidden="true" />{t('workbench.quickAskToSideChat')}
              </button>
            ) : null}
            <button type="submit" className="quick-ask-send" disabled={!text.trim() || asking}>
              <Send size={15} aria-hidden="true" />{t('workbench.quickAskSend')}
            </button>
          </div>
        </form>
      </div>
    </>,
    document.body,
  );
}
