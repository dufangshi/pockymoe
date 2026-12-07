import { useState } from 'react';
import { ConfirmDialog, type PromptAttachmentUpload } from '@pockymoe/thread-ui';
import { translate, useI18n } from '@pockymoe/thread-ui/i18n';
import { rewindPromptDraft, type RewindPrompt } from './rewindPrompt';
import { gitWrite } from '../../lib/gitApi';

/**
 * "Edit from here": rewinds the conversation to before this user turn and puts
 * its prompt back into the composer (docs/git.md, "Edit from here"). Files are
 * not touched. One confirmation (docs/ui-principles.md §11): it removes turns
 * for good, so the action is red and focus starts on Cancel; a draft it
 * replaces and queued prompts it discards are named in the same window.
 */
export function RewindDialog({ threadId, turnId, deviceId, onClose, onRestored, hasDraft, hasQueuedPrompts }: { threadId: string; turnId: string; deviceId?: string | null | undefined; hasDraft?: boolean; hasQueuedPrompts?: boolean; onClose(): void; onRestored(prompt: { text: string; attachments: PromptAttachmentUpload[] }): void }) {
  useI18n();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const rewind = async () => {
    setBusy(true); setError('');
    try {
      const result = await gitWrite<{ prompt: RewindPrompt }>(threadId, 'rewind', { turnId, ...(hasQueuedPrompts ? { dropQueued: true } : {}) }, deviceId);
      // Preserve the durable prompt immediately even if an attachment download fails.
      onRestored({ text: result.prompt.text, attachments: [] });
      if (result.prompt.attachments.length) onRestored(await rewindPromptDraft(threadId, result.prompt, deviceId));
      onClose();
    }
    catch (caught) { setError(caught instanceof Error ? caught.message : String(caught)); } finally { setBusy(false); }
  };
  const description = [
    translate('chat.editFromHereBody'),
    ...(hasDraft ? [translate('chat.editFromHereReplacesDraft')] : []),
    ...(hasQueuedPrompts ? [translate('chat.editFromHereDropsQueued')] : []),
  ].join('\n');
  return <ConfirmDialog open title={translate('chat.editFromHereTitle')} description={description}
    confirmLabel={translate('chat.editFromHere')} busyLabel={translate('chat.editFromHereBusy')}
    busy={busy} error={error || null} onCancel={onClose} onConfirm={rewind} />;
}
