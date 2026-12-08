import { MessageCircleQuestion } from 'lucide-react';
import { StatusMark } from '@pockymoe/thread-ui';
import { translate as t, useI18n } from '@pockymoe/thread-ui/i18n';
import type { QuickAskSummary } from '../pages/useQuickAsk';

/** The summary's status mark: answering, a failure or an answer not read yet. */
export function quickAskStatus(summary: QuickAskSummary): { status: string; label: string } | null {
  if (summary.answering) return { status: 'running', label: t('workbench.quickAskAnsweringNow') };
  if (summary.failed) return { status: 'failed', label: t('workbench.quickAskFailedNow') };
  if (summary.unread) return { status: 'unread', label: t('workbench.quickAskNewAnswer') };
  return null;
}

/**
 * Reopens the thread's asides (docs/quick-ask.md) from the right edge above
 * the composer, beside the turn navigation, which keeps its own place. It
 * shows only while the panel is closed and there is something to go back to,
 * with how many asides there are and whether one is answering or has news.
 */
export function QuickAskChip({ summary, onOpen }: { summary: QuickAskSummary; onOpen: () => void }) {
  useI18n();
  const mark = quickAskStatus(summary);
  const name = [t('workbench.quickAskOpen'), mark?.label].filter(Boolean).join(' · ');
  return (
    <button type="button" className="quick-ask-chip" data-testid="quick-ask-chip" aria-label={name} title={name} onClick={onOpen}>
      <MessageCircleQuestion size={14} aria-hidden="true" />
      {summary.count > 1 ? <span className="quick-ask-chip-count" aria-hidden="true">{summary.count}</span> : null}
      {mark ? <StatusMark status={mark.status} label={mark.label} /> : null}
    </button>
  );
}
