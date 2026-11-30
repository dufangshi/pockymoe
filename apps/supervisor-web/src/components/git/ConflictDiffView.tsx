import { Check, ExternalLink } from 'lucide-react';
import { PathChip } from '@pockymoe/thread-ui';
import { formatNumber, useI18n } from '@pockymoe/thread-ui/i18n';
import { gitText as gt } from '../../lib/gitI18n';
import type { ConflictBlock, PatchFile } from './patch';

export interface ConflictDiffViewProps {
  files: readonly PatchFile[];
  conflictedPaths?: readonly string[] | undefined;
  single?: boolean | undefined;
  canWrite: boolean;
  busy: boolean;
  offline?: boolean | undefined;
  onSelectFile?: ((path: string) => void) | undefined;
  onMarkResolved?: ((path: string) => void) | undefined;
  onOpenFile?: ((path: string) => void) | undefined;
}

function ConflictBlockCard({ block, total }: { block: ConflictBlock; total: number }) {
  const currentHeading = gt('conflictCurrentSide', { label: block.currentLabel || 'HEAD' });
  const incomingHeading = gt('conflictIncomingSide', { label: block.incomingLabel || 'incoming' });

  return (
    <div className="git-conflict-block" data-testid="git-conflict-block">
      <div className="git-conflict-block-head">
        <span>
          {total === 1
            ? gt('conflictBlocksOne')
            : `#${formatNumber(block.index + 1)} / ${formatNumber(total)}`}
        </span>
      </div>

      {block.contextBefore.length > 0 ? (
        <pre className="git-conflict-context">
          <code>{block.contextBefore.join('\n')}</code>
        </pre>
      ) : null}

      <div className="git-conflict-band is-current" data-conflict-side="current">
        <div className="git-conflict-band-label">{currentHeading}</div>
        <pre className="git-conflict-code">
          <code>{block.currentLines.length ? block.currentLines.join('\n') : ' '}</code>
        </pre>
      </div>

      {block.baseLines && block.baseLines.length > 0 ? (
        <div className="git-conflict-band is-base" data-conflict-side="base">
          <div className="git-conflict-band-label">
            {gt('conflictBaseSide', { label: block.baseLabel || 'base' })}
          </div>
          <pre className="git-conflict-code">
            <code>{block.baseLines.join('\n')}</code>
          </pre>
        </div>
      ) : null}

      <div className="git-conflict-band is-incoming" data-conflict-side="incoming">
        <div className="git-conflict-band-label">{incomingHeading}</div>
        <pre className="git-conflict-code">
          <code>{block.incomingLines.length ? block.incomingLines.join('\n') : ' '}</code>
        </pre>
      </div>

      {block.contextAfter.length > 0 ? (
        <pre className="git-conflict-context">
          <code>{block.contextAfter.join('\n')}</code>
        </pre>
      ) : null}
    </div>
  );
}

/**
 * Renders unmerged / combined-diff (`diff --cc`) conflict files as structured
 * Current (HEAD) vs Incoming bands rather than green additions, with per-file
 * Open and Mark-as-resolved (`git/stage`) controls.
 */
export function ConflictDiffView({
  files,
  conflictedPaths,
  single = false,
  canWrite,
  busy,
  offline = false,
  onSelectFile,
  onMarkResolved,
  onOpenFile,
}: ConflictDiffViewProps) {
  useI18n();
  const byPath = new Map<string, PatchFile>();
  for (const file of files) {
    byPath.set(file.path, file);
  }
  const orderedPaths: string[] = [];
  const seen = new Set<string>();
  for (const path of conflictedPaths ?? []) {
    if (!seen.has(path)) {
      seen.add(path);
      orderedPaths.push(path);
    }
  }
  for (const file of files) {
    if (!seen.has(file.path)) {
      seen.add(file.path);
      orderedPaths.push(file.path);
    }
  }

  return (
    <div className="git-conflict-diff" data-testid="git-conflict-diff">
      {orderedPaths.map(path => {
        const file = byPath.get(path);
        const blocks = file?.conflictBlocks ?? [];
        return (
          <article key={path} className="git-conflict-file" data-path={path}>
            <header className="git-conflict-file-head">
              <div className="git-conflict-file-id">
                <span className="thread-git-letter" data-change="conflicted" aria-hidden="true">!</span>
                {!single && onSelectFile ? (
                  <button
                    type="button"
                    className="git-conflict-file-link"
                    onClick={() => onSelectFile(path)}
                  >
                    {path}
                  </button>
                ) : (
                  <PathChip path={path} />
                )}
              </div>
              <div className="git-conflict-file-actions">
                {onOpenFile ? (
                  <button
                    type="button"
                    className="git-notice-btn"
                    onClick={() => onOpenFile(path)}
                  >
                    <ExternalLink size={12} aria-hidden="true" />
                    <span>{gt('openFile')}</span>
                  </button>
                ) : null}
                {canWrite && onMarkResolved ? (
                  <button
                    type="button"
                    className="git-notice-btn"
                    data-action-tone="primary"
                    disabled={busy || offline}
                    aria-label={gt('markResolvedLabel', { path })}
                    title={offline ? gt('offlineReason') : gt('markResolved')}
                    onClick={() => onMarkResolved(path)}
                  >
                    <Check size={12} aria-hidden="true" />
                    <span>{gt('markResolved')}</span>
                  </button>
                ) : null}
              </div>
            </header>

            <div className="git-conflict-file-body">
              {blocks.length > 0 ? (
                blocks.map(block => <ConflictBlockCard key={block.index} block={block} total={blocks.length} />)
              ) : (
                <p className="git-conflict-empty-note">{gt('conflictNoMarkers')}</p>
              )}
            </div>
          </article>
        );
      })}
    </div>
  );
}
