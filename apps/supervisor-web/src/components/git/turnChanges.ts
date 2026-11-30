import type { TurnChangedFileEntry, TurnChangesData, TurnFileChangeKind } from '@pockymoe/thread-ui';
import type { TurnCheckpoint } from '../../lib/gitApi';
import { parsePatch, type PatchFile } from './patch';

function fileChangeKind(file: PatchFile): TurnFileChangeKind {
  if (file.created) return 'added';
  if (file.removed) return 'deleted';
  if (file.oldPath) return 'renamed';
  return 'modified';
}

function reconstructFilePatch(file: PatchFile): string {
  const hunks = file.lines.filter(line => line.kind !== 'meta').map(line => line.text);
  if (!hunks.length) return '';
  const from = file.created ? '/dev/null' : `a/${file.oldPath ?? file.path}`;
  const to = file.removed ? '/dev/null' : `b/${file.path}`;
  return `--- ${from}\n+++ ${to}\n${hunks.join('\n')}`;
}

/**
 * Convert a turn checkpoint's unified diff patch into `TurnChangedFileEntry[]`
 * for the timeline's inline changed-files list.
 */
export function parseTurnCheckpointFiles(patch: string): TurnChangedFileEntry[] {
  const parsed = parsePatch(patch);
  return parsed.files.map(file => ({
    path: file.path,
    ...(file.oldPath ? { oldPath: file.oldPath } : {}),
    change: fileChangeKind(file),
    added: file.additions,
    removed: file.deletions,
    binary: file.binary,
    patch: file.binary ? '' : reconstructFilePatch(file),
  }));
}

/**
 * Build a lazy `TurnChangesData` source from a turn's checkpoint summary.
 * Makes zero network requests until the reader unfolds the changed-files list.
 */
export function buildTurnChangesSource(input: {
  checkpoint: TurnCheckpoint | undefined;
  loadCopyPatch: (workingCopyId: string) => Promise<string>;
  openInGit?: (() => void) | undefined;
  cache?: Map<string, Promise<TurnChangedFileEntry[]>> | undefined;
}): TurnChangesData | null {
  const { checkpoint, loadCopyPatch, openInGit, cache } = input;
  if (!checkpoint) return null;
  const available = checkpoint.workingCopies.filter(copy => copy.available);
  const totals = available.reduce(
    (sum, copy) => ({
      files: sum.files + copy.files,
      additions: sum.additions + copy.additions,
      deletions: sum.deletions + copy.deletions,
    }),
    { files: 0, additions: 0, deletions: 0 },
  );
  if (totals.files <= 0) return null;

  const copiesWithFiles = available.filter(copy => copy.files > 0);
  const cacheKey = `${checkpoint.turnId}:${copiesWithFiles.map(c => `${c.workingCopyId}:${c.files}:${c.additions}:${c.deletions}`).join(',')}`;

  const loadFiles = (): Promise<TurnChangedFileEntry[]> => {
    const cached = cache?.get(cacheKey);
    if (cached) return cached;
    const promise = Promise.all(
      copiesWithFiles.map(async copy => parseTurnCheckpointFiles(await loadCopyPatch(copy.workingCopyId))),
    ).then(groups => {
      const seen = new Set<string>();
      const merged: TurnChangedFileEntry[] = [];
      for (const group of groups) {
        for (const entry of group) {
          if (seen.has(entry.path)) continue;
          seen.add(entry.path);
          merged.push(entry);
        }
      }
      return merged;
    }).catch(error => {
      cache?.delete(cacheKey);
      throw error;
    });
    cache?.set(cacheKey, promise);
    return promise;
  };

  return {
    totals,
    loadFiles,
    ...(openInGit ? { openInGit } : {}),
  };
}
