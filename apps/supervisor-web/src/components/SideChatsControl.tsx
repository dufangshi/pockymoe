import { useEffect, useId, useLayoutEffect, useRef, useState, type CSSProperties } from 'react';
import { createPortal } from 'react-dom';
import { Loader2, MessageSquare, MessagesSquare, Plus, Trash2, X } from 'lucide-react';
import type { ThreadDto } from '@pockymoe/shared';
import { ErrorMark, StatusMark, closeSecondaries, confirmAsync, navigationStatusLabel } from '@pockymoe/thread-ui';
import { getLocale, translate as t, useI18n } from '@pockymoe/thread-ui/i18n';

/**
 * The thread's side chats (docs/side-chats.md): ask a new one, reopen or delete
 * one. It hangs under its button like the split picker and is a bottom sheet
 * on a phone; the side chat itself opens in the split beside the conversation.
 */
export function SideChatsControl({
  count,
  activeId,
  load,
  onAsk,
  onOpen,
  onDelete,
}: {
  /** The thread's `sideChatCount`, shown on the button. */
  count: number;
  /** The side chat open in the split, marked in the list. */
  activeId: string | null;
  load: () => Promise<ThreadDto[]>;
  onAsk: () => void;
  onOpen: (thread: ThreadDto) => void;
  onDelete: (thread: ThreadDto) => Promise<void>;
}) {
  useI18n();
  const [open, setOpen] = useState(false);
  const [rows, setRows] = useState<ThreadDto[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);
  const [deleting, setDeleting] = useState<string | null>(null);
  const [deleteError, setDeleteError] = useState<{ id: string; message: string } | null>(null);
  const [sheet, setSheet] = useState(false);
  const [position, setPosition] = useState<CSSProperties>({ top: 60, left: 12, maxHeight: 480 });
  const trigger = useRef<HTMLButtonElement>(null);
  const panel = useRef<HTMLDivElement>(null);
  const titleId = useId();
  const loadRef = useRef(load);
  loadRef.current = load;

  const close = (restore = true) => {
    setOpen(false);
    if (restore) trigger.current?.focus();
  };
  const refresh = () => {
    setLoading(true);
    setError(null);
    loadRef.current()
      .then(list => setRows(list))
      .catch(caught => setError(caught instanceof Error ? caught.message : String(caught)))
      .finally(() => setLoading(false));
  };
  useEffect(() => { if (open) refresh(); }, [open]);
  useLayoutEffect(() => {
    if (!open) return;
    const place = () => {
      const rect = trigger.current?.getBoundingClientRect();
      if (!rect) return;
      if (window.innerWidth < 640) {
        setSheet(true);
        setPosition({ left: 0, right: 0, bottom: 0, width: '100%', maxHeight: 'min(80dvh, 640px)' });
        return;
      }
      setSheet(false);
      const width = Math.min(340, window.innerWidth - 24);
      const top = Math.min(rect.bottom + 8, Math.max(12, window.innerHeight - 180));
      setPosition({
        top,
        left: Math.max(12, Math.min(rect.right - width, window.innerWidth - width - 12)),
        width,
        maxHeight: window.innerHeight - top - 12,
      });
    };
    place();
    window.addEventListener('resize', place);
    window.addEventListener('scroll', place, true);
    return () => {
      window.removeEventListener('resize', place);
      window.removeEventListener('scroll', place, true);
    };
  }, [open]);
  useEffect(() => {
    if (!open) return;
    const outside = (event: PointerEvent) => {
      const target = event.target as Node;
      if (panel.current?.contains(target) || trigger.current?.contains(target)) return;
      // The confirmation window and a failure's bubble belong to this menu.
      if (target instanceof Element && target.closest('.error-mark-bubble, [role="alertdialog"], [role="dialog"]')) return;
      setOpen(false);
    };
    const back = () => setOpen(false);
    document.addEventListener('pointerdown', outside);
    window.addEventListener('popstate', back);
    return () => {
      document.removeEventListener('pointerdown', outside);
      window.removeEventListener('popstate', back);
    };
  }, [open]);
  useEffect(() => {
    if (open) panel.current?.querySelector<HTMLButtonElement>('button[data-side-chat-ask]')?.focus();
  }, [open]);

  const remove = async (thread: ThreadDto) => {
    const title = thread.title;
    if (!await confirmAsync({
      title: t('workbench.sideChatDeleteTitle'),
      description: t('workbench.sideChatDeleteBody', { title }),
      confirmLabel: t('workbench.sideChatDelete'),
      tone: 'danger',
    })) {
      panel.current?.querySelector<HTMLButtonElement>(`button[data-side-chat-delete="${thread.id}"]`)?.focus();
      return;
    }
    setDeleting(thread.id);
    setDeleteError(null);
    try {
      await onDelete(thread);
      setRows(current => current?.filter(row => row.id !== thread.id) ?? current);
    } catch (caught) {
      setDeleteError({ id: thread.id, message: caught instanceof Error ? caught.message : String(caught) });
    } finally {
      setDeleting(null);
    }
  };

  const label = count > 0 ? t('workbench.sideChatsCount', { count }) : t('workbench.sideChats');
  const popup = open ? (
    <>
      {sheet && <div className="workbench-thread-picker-scrim" aria-hidden="true" />}
      <div
        ref={panel}
        id={`${titleId}-panel`}
        role="dialog"
        aria-labelledby={titleId}
        data-testid="side-chats-menu"
        className={`workbench-thread-picker-popover side-chats-menu${sheet ? ' is-sheet' : ''}`}
        style={position}
        onKeyDown={(event) => {
          if (event.key === 'Escape') {
            event.preventDefault();
            event.stopPropagation();
            close();
          } else if (['ArrowDown', 'ArrowUp', 'Home', 'End'].includes(event.key)) {
            const buttons = Array.from(panel.current?.querySelectorAll<HTMLButtonElement>('button:not(:disabled)') ?? []);
            const index = buttons.indexOf(document.activeElement as HTMLButtonElement);
            if (!buttons.length) return;
            event.preventDefault();
            const next = event.key === 'Home' ? 0 : event.key === 'End' ? buttons.length - 1
              : (index + (event.key === 'ArrowUp' ? -1 : 1) + buttons.length) % buttons.length;
            buttons[next]?.focus();
          }
        }}
      >
        <header className="workbench-thread-picker-heading">
          <MessagesSquare size={18} />
          <div>
            <strong id={titleId}>{t('workbench.sideChats')}</strong>
          </div>
          <button type="button" aria-label={t('workbench.splitClosePicker')} onClick={() => close()}>
            <X size={16} />
          </button>
        </header>
        <button
          type="button"
          data-side-chat-ask=""
          className="workbench-thread-picker-row"
          onClick={() => { close(false); closeSecondaries(); onAsk(); }}
        >
          <span className="workbench-thread-picker-row-icon"><Plus size={17} /></span>
          <span className="workbench-thread-picker-row-label"><strong>{t('workbench.askInSideChat')}</strong></span>
        </button>
        <div className="workbench-thread-picker-scroll">
          {loading && !rows && (
            <div className="workbench-thread-picker-state" role="status">
              <Loader2 size={15} className="request-spin" />
              {t('workbench.splitLoading')}
            </div>
          )}
          {error && !rows && (
            <div className="workbench-thread-picker-state">
              {t('workbench.unavailable')}
              <ErrorMark message={error} onRetry={refresh} retryLabel={t('workbench.splitRetry')} />
            </div>
          )}
          {rows?.map(thread => {
            const status = sideChatStatus(thread);
            return (
              <div key={thread.id} className="side-chats-row" data-side-chat-id={thread.id}>
                <button
                  type="button"
                  className="workbench-thread-picker-row"
                  aria-current={thread.id === activeId ? 'true' : undefined}
                  onClick={() => { close(false); closeSecondaries(); onOpen(thread); }}
                >
                  <span className="workbench-thread-picker-row-icon"><MessageSquare size={16} /></span>
                  <span className="workbench-thread-picker-row-label">
                    <strong>{thread.title}</strong>
                    <small>
                      <StatusMark status={status} />
                      {status === 'idle' ? relativeTime(thread.updatedAt) : navigationStatusLabel(status)}
                    </small>
                  </span>
                </button>
                {deleteError?.id === thread.id && <ErrorMark message={deleteError.message} />}
                <button
                  type="button"
                  className="side-chats-delete"
                  data-side-chat-delete={thread.id}
                  aria-label={`${t('workbench.sideChatDelete')}: ${thread.title}`}
                  title={t('workbench.sideChatDelete')}
                  disabled={deleting === thread.id || thread.status === 'running' || thread.status === 'recovering'}
                  onClick={() => void remove(thread)}
                >
                  {deleting === thread.id ? <Loader2 size={15} className="request-spin" /> : <Trash2 size={15} />}
                </button>
              </div>
            );
          })}
        </div>
      </div>
    </>
  ) : null;

  return (
    <span className="workbench-thread-picker-actions">
      <button
        type="button"
        ref={trigger}
        className={`workbench-thread-picker-trigger side-chats-trigger${activeId ? ' is-active' : ''}`}
        title={label}
        aria-label={label}
        aria-haspopup="dialog"
        aria-expanded={open}
        aria-controls={open ? `${titleId}-panel` : undefined}
        data-testid="side-chats-trigger"
        onClick={() => setOpen(value => !value)}
      >
        <MessagesSquare data-icon="side-chats" size={16} />
        {count > 0 && <span className="side-chats-count">{count}</span>}
      </button>
      {open && createPortal(popup, document.body)}
    </span>
  );
}

function sideChatStatus(thread: ThreadDto) {
  if (thread.status === 'running' || thread.status === 'recovering') return thread.pendingRequest?.count ? 'waiting' : thread.status === 'recovering' ? 'unknown' : 'running';
  if (thread.status === 'failed' || thread.status === 'interrupted') return thread.status;
  return 'idle';
}

function relativeTime(at: string) {
  const time = Date.parse(at);
  if (!Number.isFinite(time)) return '';
  const seconds = Math.round((time - Date.now()) / 1000);
  const format = new Intl.RelativeTimeFormat(getLocale(), { numeric: 'auto' });
  const steps: [Intl.RelativeTimeFormatUnit, number][] = [['second', 60], ['minute', 60], ['hour', 24], ['day', 7], ['week', 5], ['month', 12]];
  let value = seconds;
  for (const [unit, size] of steps) {
    if (Math.abs(value) < size) return format.format(value, unit);
    value = Math.round(value / size);
  }
  return format.format(value, 'year');
}
