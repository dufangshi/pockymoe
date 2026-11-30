import { useEffect, useId, useState, type ReactNode } from 'react';
import { AlertCircle, AlertTriangle, ChevronDown, ChevronRight, Info, X } from 'lucide-react';
import { CopyButton } from '@pockymoe/thread-ui';
import { useI18n } from '@pockymoe/thread-ui/i18n';
import { gitText as gt } from '../../lib/gitI18n';

export type GitNoticeTone = 'info' | 'warning' | 'danger';

export interface GitNoticeAction {
  id?: string | undefined;
  label: string;
  onClick: () => void;
  tone?: 'primary' | 'danger' | 'default' | undefined;
  disabled?: boolean | undefined;
  title?: string | undefined;
}

export interface GitNoticeProps {
  tone: GitNoticeTone;
  title: string;
  body?: string | undefined;
  details?: string | undefined;
  actions?: readonly GitNoticeAction[] | undefined;
  onDismiss?: (() => void) | undefined;
  extra?: ReactNode | undefined;
  testId?: string | undefined;
  compact?: boolean | undefined;
  /** Collapse the explanatory body text behind the Details toggle so header
      banners stay a single compact line + actions. */
  collapseBody?: boolean | undefined;
  defaultDetailsOpen?: boolean | undefined;
  className?: string | undefined;
}

function NoticeIcon({ tone }: { tone: GitNoticeTone }) {
  if (tone === 'danger') return <AlertCircle size={15} className="git-notice-icon" aria-hidden="true" />;
  if (tone === 'warning') return <AlertTriangle size={15} className="git-notice-icon" aria-hidden="true" />;
  return <Info size={15} className="git-notice-icon" aria-hidden="true" />;
}

/**
 * Unified inline notice banner for the Git panel (one prioritized slot under
 * the header, or inline inside the commit box for commit/generation errors).
 * Unmounts cleanly when healthy so it occupies 0 px.
 *
 * UI-principles exception (docs/ui-principles.md): unlike normal form/button
 * errors that stay in an ErrorMark popover, blocking Git repository states
 * (device offline, missing directory, merge/rebase/cherry-pick conflicts,
 * detached HEAD) and failed Git mutations need immediate plain-language context
 * plus direct recovery buttons (retry, abort, resolve, pull, settings), with
 * raw stderr collapsed behind Details.
 */
export function GitNotice({
  tone,
  title,
  body,
  details,
  actions,
  onDismiss,
  extra,
  testId,
  compact = false,
  collapseBody = false,
  defaultDetailsOpen = false,
  className,
}: GitNoticeProps) {
  useI18n();
  const [detailsOpen, setDetailsOpen] = useState(defaultDetailsOpen);
  const detailsId = useId();
  const trimmedBody = body?.trim() ?? '';
  const trimmedDetails = details?.trim() ?? '';
  useEffect(() => {
    setDetailsOpen(defaultDetailsOpen);
  }, [defaultDetailsOpen, title, trimmedDetails]);
  const hasCollapsibleContent = Boolean(trimmedDetails || (collapseBody && trimmedBody));
  const hasActions = Boolean((actions && actions.length > 0) || hasCollapsibleContent);

  return (
    <div
      className={className ? `git-notice ${className}` : 'git-notice'}
      data-tone={tone}
      data-compact={compact || undefined}
      data-collapsed-body={collapseBody || undefined}
      data-testid={testId ?? 'git-notice'}
      role={tone === 'info' ? 'status' : 'alert'}
    >
      <div className="git-notice-main">
        <div className="git-notice-head">
          <NoticeIcon tone={tone} />
          <div className="git-notice-copy">
            <strong className="git-notice-title">{title}</strong>
            {!collapseBody && trimmedBody ? <p className="git-notice-body">{trimmedBody}</p> : null}
            {extra ? <div className="git-notice-extra">{extra}</div> : null}
          </div>
          {!collapseBody && onDismiss ? (
            <button
              type="button"
              className="thread-git-icon git-notice-dismiss"
              aria-label={gt('noticeDismiss')}
              title={gt('noticeDismiss')}
              onClick={onDismiss}
            >
              <X size={14} aria-hidden="true" />
            </button>
          ) : null}
        </div>

        {hasActions || (collapseBody && onDismiss) ? (
          <div className="git-notice-actions">
            {actions?.map((action, index) => (
              <button
                key={action.id ?? `${action.label}-${index}`}
                type="button"
                className="git-notice-btn"
                data-action-tone={action.tone ?? 'default'}
                disabled={action.disabled}
                title={action.title}
                onClick={action.onClick}
              >
                {action.label}
              </button>
            ))}
            {hasCollapsibleContent ? (
              <button
                type="button"
                className="git-notice-details-toggle"
                aria-expanded={detailsOpen}
                aria-controls={detailsId}
                onClick={() => setDetailsOpen(value => !value)}
              >
                {detailsOpen
                  ? <ChevronDown size={13} aria-hidden="true" />
                  : <ChevronRight size={13} aria-hidden="true" />}
                <span>{detailsOpen ? gt('noticeHideDetails') : gt('noticeDetails')}</span>
              </button>
            ) : null}
            {trimmedDetails && detailsOpen ? (
              <CopyButton
                value={trimmedDetails}
                label={gt('noticeCopyDetails')}
                className="git-notice-copy-details"
              />
            ) : null}
            {collapseBody && onDismiss ? (
              <button
                type="button"
                className="thread-git-icon git-notice-dismiss"
                aria-label={gt('noticeDismiss')}
                title={gt('noticeDismiss')}
                onClick={onDismiss}
              >
                <X size={14} aria-hidden="true" />
              </button>
            ) : null}
          </div>
        ) : null}
      </div>

      {hasCollapsibleContent && detailsOpen ? (
        <div id={detailsId} className="git-notice-details">
          {collapseBody && trimmedBody ? (
            <p className="git-notice-details-body">{trimmedBody}</p>
          ) : null}
          {trimmedDetails ? (
            <pre className="git-notice-details-pre"><code>{trimmedDetails}</code></pre>
          ) : null}
        </div>
      ) : null}
    </div>
  );
}
