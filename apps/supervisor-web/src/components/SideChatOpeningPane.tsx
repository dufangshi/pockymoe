import { Loader2 } from 'lucide-react';
import { ErrorMark } from '@pockymoe/thread-ui';
import { translate as t, useI18n } from '@pockymoe/thread-ui/i18n';

/** The split while a side chat is being forked: one quiet line, or why it failed with Retry. */
export function SideChatOpeningPane({ error, onRetry }: { error: string | null; onRetry: () => void }) {
  useI18n();
  return (
    <div className="side-chat-opening" role="status" data-testid="side-chat-opening">
      {error ? (
        <>
          {t('workbench.sideChatUnavailable')}
          <ErrorMark message={error} onRetry={onRetry} retryLabel={t('workbench.splitRetry')} />
        </>
      ) : (
        <>
          <Loader2 size={15} className="request-spin" aria-hidden="true" />
          {t('workbench.sideChatForking')}
        </>
      )}
    </div>
  );
}
