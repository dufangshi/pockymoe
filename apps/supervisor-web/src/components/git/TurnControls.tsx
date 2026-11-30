import { useEffect, useState } from 'react';
import { AlertTriangle, RotateCcw, Undo2 } from 'lucide-react';
import { confirmAsync, ErrorMark, MiddleName } from '@pockymoe/thread-ui';
import { formatNumber, useI18n } from '@pockymoe/thread-ui/i18n';
import { gitWrite, type TurnCheckpoint } from '../../lib/gitApi';
import { gitText as gt } from '../../lib/gitI18n';
import { FormDialog } from '../FormDialog';
import { formatCheckpointUnavailableReason } from './gitModel';
import { parsePatch } from './patch';
import type { Write } from './GitActions';
import './git-actions.css';

interface PreviewFileEntry {
  path: string;
  change?: string | undefined;
}

interface PreviewState {
  phase: 'start' | 'end';
  files?: PreviewFileEntry[] | undefined;
  laterEdits?: PreviewFileEntry[] | undefined;
  error?: string | undefined;
}

export interface TurnControlsProps {
  turns: TurnCheckpoint[];
  turnId: string;
  workingCopyId: string;
  threadId: string;
  deviceId?: string | null | undefined;
  selectedFilePath?: string | null | undefined;
  selectedOriginalPath?: string | null | undefined;
  write: Write;
  canWrite: boolean;
  busy: boolean;
}

const baseName = (path: string) => path.replace(/[\\/]+$/, '').split(/[\\/]/).pop() || path;

/**
 * Controls shown in Turn scope (G1-07):
 * - Single-file restore button when a file is selected (and per-file restore inside the preview list)
 * - Dangerous whole-directory "Restore…" modal listing any later edits after the turn that will be
 *   overwritten, styled with a danger banner & danger confirm button (starting focus on Cancel)
 */
export function TurnControls({
  turns,
  turnId,
  workingCopyId,
  threadId,
  deviceId,
  selectedFilePath,
  selectedOriginalPath,
  write,
  canWrite,
  busy,
}: TurnControlsProps) {
  useI18n();
  const [dialogOpen, setDialogOpen] = useState(false);
  const [phase, setPhase] = useState<'start' | 'end'>('start');
  const [previewState, setPreviewState] = useState<PreviewState | null>(null);
  const [restoring, setRestoring] = useState(false);
  const [restoreError, setRestoreError] = useState<string | null>(null);
  const [undoId, setUndoId] = useState('');
  const [restoredNote, setRestoredNote] = useState<string | null>(null);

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
    void gitWrite<{
      files?: (string | { path: string; change?: string })[];
      laterEdits?: (string | { path: string; change?: string })[];
      patch?: string;
    }>(
      threadId,
      'checkpoints/preview',
      { turnId, phase, workingCopyId },
      deviceId,
    ).then(
      value => {
        if (!active) return;
        const files: PreviewFileEntry[] = (value.files ?? parsePatch(value.patch ?? '').files).map(file => (
          typeof file === 'string'
            ? { path: file }
            : { path: file.path, change: 'change' in file ? file.change : undefined }
        ));
        const laterEdits: PreviewFileEntry[] = (value.laterEdits ?? []).map(file => (
          typeof file === 'string' ? { path: file } : { path: file.path, change: file.change }
        ));
        setPreviewState({ phase, files, laterEdits });
      },
      caught => {
        if (!active) return;
        setPreviewState({ phase, error: caught instanceof Error ? caught.message : String(caught) });
      },
    );
    return () => { active = false; };
  }, [dialogOpen, phase, threadId, turnId, workingCopyId, deviceId]);

  const confirmWholeRestore = async () => {
    setRestoring(true);
    setRestoreError(null);
    try {
      const result = await write('checkpoints/restore', { turnId, phase }, { silent: true }) as { undoId?: string } | undefined;
      if (result) {
        if (result.undoId) setUndoId(result.undoId);
        setRestoredNote(gt('restored'));
        setDialogOpen(false);
      }
    } catch (caught) {
      setRestoreError(caught instanceof Error ? caught.message : String(caught));
    } finally {
      setRestoring(false);
    }
  };

  const restoreSingleFile = async (targetPath: string, originalPath?: string | null, knownLaterEdits?: readonly PreviewFileEntry[]) => {
    const restorePaths = originalPath && originalPath !== targetPath ? [targetPath, originalPath] : [targetPath];
    let hasLaterEdit = Boolean(knownLaterEdits?.some(item => restorePaths.includes(item.path)));
    if (!knownLaterEdits) {
      try {
        const preview = await gitWrite<{ laterEdits?: (string | { path: string })[] }>(
          threadId,
          'checkpoints/preview',
          { turnId, phase: 'start', workingCopyId },
          deviceId,
        );
        hasLaterEdit = Boolean(preview?.laterEdits?.some(item => restorePaths.includes(typeof item === 'string' ? item : item.path)));
      } catch {
        // Proceed with standard single-file confirmation if preview fails.
      }
    }

    const ok = await confirmAsync({
      title: gt('restoreOneFileTitle'),
      description: hasLaterEdit
        ? gt('restoreOneFileConfirmLater', { path: targetPath })
        : gt('restoreOneFileConfirm', { path: targetPath }),
      confirmLabel: gt('restoreOneFile'),
      tone: 'danger',
    });
    if (!ok) return;

    setRestoring(true);
    setRestoreError(null);
    try {
      const result = await write(
        'checkpoints/restore',
        { turnId, phase: dialogOpen ? phase : 'start', paths: restorePaths },
        { silent: true },
      ) as { undoId?: string } | undefined;
      if (result) {
        if (result.undoId) setUndoId(result.undoId);
        setRestoredNote(gt('restoredOneFile', { path: targetPath }));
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

  const affectedCount = previewState?.files?.length ?? 0;
  const laterEdits = previewState?.laterEdits ?? [];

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
            <div className="git-turn-bar-actions">
              {selectedFilePath ? (
                <button
                  type="button"
                  className="thread-git-button"
                  disabled={busy || restoring}
                  onClick={() => { void restoreSingleFile(selectedFilePath, selectedOriginalPath); }}
                >
                  <RotateCcw size={13} aria-hidden="true" />
                  <span>{gt('restoreOneFileNamed', { name: baseName(selectedFilePath) })}</span>
                </button>
              ) : null}
              <button
                type="button"
                className="thread-git-button thread-git-restore-trigger"
                disabled={busy || restoring}
                onClick={() => { setPhase('start'); setDialogOpen(true); }}
              >
                <RotateCcw size={13} aria-hidden="true" />
                <span>{gt('restoreEllipsis')}</span>
              </button>
            </div>
          ) : null}
        </div>
      )}

      {undoId ? (
        <div className="thread-git-undo-bar" role="status">
          <span>{restoredNote ?? gt('restored')}</span>
          <button
            type="button"
            className="thread-git-link"
            disabled={busy}
            onClick={() => {
              void write('checkpoints/undo', { undoId }).then(result => {
                if (result) {
                  setUndoId('');
                  setRestoredNote(null);
                }
              }).catch(() => {});
            }}
          >
            <Undo2 size={13} aria-hidden="true" />
            <span>{gt('undo')}</span>
          </button>
        </div>
      ) : null}

      {restoreError && !dialogOpen ? <ErrorMark message={restoreError} /> : null}

      {dialogOpen ? (
        <FormDialog
          secondary
          focusCancel
          className="thread-git-restore-dialog"
          title={gt('restoreTitle')}
          busy={restoring}
          onClose={() => setDialogOpen(false)}
        >
          {/* Explicit danger warning + list of later edits that will be overwritten (G1-07). */}
          <div className="git-restore-danger-box" role="alert" data-testid="git-restore-danger">
            <span className="git-restore-danger-head">
              <AlertTriangle size={14} aria-hidden="true" />
              <span>{gt('restoreDangerBanner')}</span>
            </span>
            {previewState?.phase === phase && laterEdits.length > 0 ? (
              <>
                <strong>{gt('restoreLaterEditsTitle', { n: formatNumber(laterEdits.length) })}</strong>
                <ul className="git-restore-later-list">
                  {laterEdits.map(item => (
                    <li key={item.path}>{item.path}</li>
                  ))}
                </ul>
              </>
            ) : null}
          </div>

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
                <ul className="git-restore-file-list">
                  {previewState.files.map(file => {
                    const code = (file.change ?? 'M').slice(0, 1).toUpperCase();
                    return (
                      <li key={file.path} className="git-restore-file-row">
                        <span className="git-restore-file-badge" data-change={code} aria-hidden="true">{code}</span>
                        <MiddleName name={file.path} className="git-restore-file-name" />
                        <button
                          type="button"
                          className="git-restore-file-one"
                          disabled={restoring || busy}
                          onClick={() => { void restoreSingleFile(file.path, undefined, laterEdits); }}
                        >
                          {gt('restoreOnlyThisFile')}
                        </button>
                      </li>
                    );
                  })}
                </ul>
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
              className="git-btn-danger"
              disabled={restoring || previewState?.phase !== phase || Boolean(previewState.error) || affectedCount === 0}
              onClick={() => void confirmWholeRestore()}
            >
              {affectedCount > 0
                ? gt('restoreAllConfirmAction', { n: formatNumber(affectedCount) })
                : gt('restoreConfirmAction')}
            </button>
          </div>
        </FormDialog>
      ) : null}
    </div>
  );
}
