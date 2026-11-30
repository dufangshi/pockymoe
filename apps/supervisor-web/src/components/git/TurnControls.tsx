import { useEffect, useState } from 'react';
import { RotateCcw, Undo2 } from 'lucide-react';
import { ErrorMark, PathChip } from '@pockymoe/thread-ui';
import { formatNumber, useI18n } from '@pockymoe/thread-ui/i18n';
import { gitWrite, type TurnCheckpoint } from '../../lib/gitApi';
import { gitText as gt } from '../../lib/gitI18n';
import { FormDialog } from '../FormDialog';
import { formatCheckpointUnavailableReason } from './gitModel';
import { parsePatch } from './patch';
import type { Write } from './GitActions';

export interface TurnControlsProps {
  turns: TurnCheckpoint[];
  turnId: string;
  workingCopyId: string;
  threadId: string;
  deviceId?: string | null | undefined;
  write: Write;
  canWrite: boolean;
  busy: boolean;
}

/**
 * Controls shown in Turn scope: a single "Restore…" button opening a modal
 * dialog that explains both restore points ("before this turn" / "after this
 * turn") with a live file preview, plus translated messaging when no snapshot
 * exists for the turn.
 */
export function TurnControls({
  turns,
  turnId,
  workingCopyId,
  threadId,
  deviceId,
  write,
  canWrite,
  busy,
}: TurnControlsProps) {
  useI18n();
  const [dialogOpen, setDialogOpen] = useState(false);
  const [phase, setPhase] = useState<'start' | 'end'>('start');
  const [previewState, setPreviewState] = useState<{ phase: 'start' | 'end'; files?: string[]; error?: string } | null>(null);
  const [restoring, setRestoring] = useState(false);
  const [restoreError, setRestoreError] = useState<string | null>(null);
  const [undoId, setUndoId] = useState('');

  const turn = turns.find(item => item.turnId === turnId);
  const selected = turn?.workingCopies.find(copy => copy.workingCopyId === workingCopyId);

  useEffect(() => {
    setDialogOpen(false);
    setPreviewState(null);
    setRestoreError(null);
  }, [turnId, workingCopyId]);

  useEffect(() => {
    if (!dialogOpen || !turnId) return;
    let active = true;
    setPreviewState(null);
    setRestoreError(null);
    void gitWrite<{ files?: (string | { path: string })[]; patch?: string }>(
      threadId,
      'checkpoints/preview',
      { turnId, phase, workingCopyId },
      deviceId,
    ).then(
      value => {
        if (!active) return;
        const files = (value.files ?? parsePatch(value.patch ?? '').files).map(file => typeof file === 'string' ? file : file.path);
        setPreviewState({ phase, files });
      },
      caught => {
        if (!active) return;
        setPreviewState({ phase, error: caught instanceof Error ? caught.message : String(caught) });
      },
    );
    return () => { active = false; };
  }, [dialogOpen, phase, threadId, turnId, workingCopyId, deviceId]);

  const confirmRestore = async () => {
    setRestoring(true);
    setRestoreError(null);
    try {
      const result = await write('checkpoints/restore', { turnId, phase }, { silent: true }) as { undoId?: string } | undefined;
      if (result) {
        if (result.undoId) setUndoId(result.undoId);
        setDialogOpen(false);
      }
    } catch (caught) {
      setRestoreError(caught instanceof Error ? caught.message : String(caught));
    } finally {
      setRestoring(false);
    }
  };

  if (!turns.length) {
    return <p className="thread-git-turn-note" role="status">{gt('noCheckpoints')}</p>;
  }

  return (
    <div className="thread-git-turn-controls">
      {selected && !selected.available ? (
        <p className="thread-git-turn-note" role="status">{formatCheckpointUnavailableReason(selected.reason)}</p>
      ) : (
        <div className="thread-git-turn-bar">
          {selected ? (
            <span className="thread-git-turn-totals">
              {gt(selected.files === 1 ? 'oneFile' : 'files', { n: formatNumber(selected.files) })}
              {selected.additions > 0 || selected.deletions > 0 ? (
                <span className="thread-git-stat">
                  {selected.additions > 0 ? <ins>+{formatNumber(selected.additions)}</ins> : null}
                  {selected.deletions > 0 ? <del>−{formatNumber(selected.deletions)}</del> : null}
                </span>
              ) : null}
            </span>
          ) : null}
          {canWrite && selected?.available ? (
            <button
              type="button"
              className="thread-git-button thread-git-restore-trigger"
              disabled={busy}
              onClick={() => { setPhase('start'); setDialogOpen(true); }}
            >
              <RotateCcw size={13} aria-hidden="true" />
              <span>{gt('restoreEllipsis')}</span>
            </button>
          ) : null}
        </div>
      )}

      {undoId ? (
        <div className="thread-git-undo-bar" role="status">
          <span>{gt('restored')}</span>
          <button
            type="button"
            className="thread-git-link"
            disabled={busy}
            onClick={() => {
              void write('checkpoints/undo', { undoId }).then(result => { if (result) setUndoId(''); }).catch(() => {});
            }}
          >
            <Undo2 size={13} aria-hidden="true" />
            <span>{gt('undo')}</span>
          </button>
        </div>
      ) : null}

      {dialogOpen ? (
        <FormDialog
          secondary
          className="thread-git-restore-dialog"
          title={gt('restoreTitle')}
          busy={restoring}
          onClose={() => setDialogOpen(false)}
        >
          <fieldset className="thread-git-restore-choices">
            <legend className="sr-only">{gt('restoreTitle')}</legend>
            <label className="thread-git-restore-option" data-checked={phase === 'start' || undefined}>
              <input type="radio" name="restore-phase" checked={phase === 'start'} onChange={() => setPhase('start')} />
              <span>
                <strong>{gt('restoreBefore')}</strong>
                <small>{gt('restoreBeforeHint')}</small>
              </span>
            </label>
            <label className="thread-git-restore-option" data-checked={phase === 'end' || undefined}>
              <input type="radio" name="restore-phase" checked={phase === 'end'} onChange={() => setPhase('end')} />
              <span>
                <strong>{gt('restoreAfter')}</strong>
                <small>{gt('restoreAfterHint')}</small>
              </span>
            </label>
          </fieldset>

          <div className="thread-git-restore-preview">
            {previewState?.phase !== phase ? (
              <p className="thread-git-dim" role="status">{gt('restorePreviewLoading')}</p>
            ) : previewState.error ? (
              <div className="thread-git-popover-error">
                <span>{previewState.error}</span>
                <ErrorMark message={previewState.error} />
              </div>
            ) : previewState.files && previewState.files.length > 0 ? (
              <>
                <p className="thread-git-restore-preview-head">{gt('restoreAffectedFiles', { n: formatNumber(previewState.files.length) })}</p>
                <div className="thread-git-restore-files">
                  {previewState.files.map(path => <PathChip key={path} path={path} />)}
                </div>
              </>
            ) : (
              <p className="thread-git-dim">{gt('restoreNoChanges')}</p>
            )}
          </div>

          {restoreError ? <ErrorMark message={restoreError} /> : null}

          <div className="form-dialog-actions">
            <button type="button" className="relay-button-secondary min-h-10 px-4 text-sm" data-dialog-cancel disabled={restoring} onClick={() => setDialogOpen(false)}>
              {gt('cancel')}
            </button>
            <button
              type="button"
              className="relay-button-primary min-h-10 px-4 text-sm"
              disabled={restoring || previewState?.phase !== phase || Boolean(previewState.error)}
              onClick={() => void confirmRestore()}
            >
              {gt('restoreConfirmAction')}
            </button>
          </div>
        </FormDialog>
      ) : null}
    </div>
  );
}
