import { translate } from '@pockymoe/thread-ui';
import { ApiError } from './api';

/** Threads created with automatic approval that turned out to ask first; their
    page says so when it opens. */
const askInstead = new Set<string>();
export const noteAutoApprovalUnavailable = (threadId: string) => { askInstead.add(threadId); };
export const takeAutoApprovalNote = (threadId: string | undefined) => Boolean(threadId && askInstead.delete(threadId));

/** Why a setting was not taken, in the reader's language where we know it. */
export function settingsError(caught: unknown, fallback: string): string {
  if (caught instanceof ApiError && caught.payload.code === 'unsupported_auto_approval') return translate('chat.autoApprovalRefused');
  return caught instanceof Error ? caught.message : fallback;
}
