import { describe, expect, it, vi } from 'vitest';
import type { TurnCheckpoint } from '../../lib/gitApi';
import { buildTurnChangesSource, parseTurnCheckpointFiles } from './turnChanges';

describe('parseTurnCheckpointFiles', () => {
  it('extracts added, modified, deleted, renamed and binary entries with per-file patches', () => {
    const patch = [
      'diff --git a/src/new.ts b/src/new.ts',
      'new file mode 100644',
      '--- /dev/null',
      '+++ b/src/new.ts',
      '@@ -0,0 +1,2 @@',
      '+export const x = 1;',
      '+export const y = 2;',
      'diff --git a/src/old.ts b/src/moved.ts',
      'similarity index 100%',
      'rename from src/old.ts',
      'rename to src/moved.ts',
      'diff --git a/notes.txt b/notes.txt',
      'deleted file mode 100644',
      '--- a/notes.txt',
      '+++ /dev/null',
      '@@ -1 +0,0 @@',
      '-bye',
      'diff --git a/logo.png b/logo.png',
      'new file mode 100644',
      'Binary files /dev/null and b/logo.png differ',
    ].join('\n');

    const files = parseTurnCheckpointFiles(patch);
    expect(files).toHaveLength(4);
    expect(files[0]).toMatchObject({ path: 'src/new.ts', change: 'added', added: 2, removed: 0, binary: false });
    expect(files[0]!.patch).toContain('@@ -0,0 +1,2 @@');
    expect(files[0]!.patch).toContain('+export const x = 1;');
    expect(files[1]).toMatchObject({ path: 'src/moved.ts', oldPath: 'src/old.ts', change: 'renamed', added: 0, removed: 0, binary: false });
    expect(files[2]).toMatchObject({ path: 'notes.txt', change: 'deleted', added: 0, removed: 1, binary: false });
    expect(files[3]).toMatchObject({ path: 'logo.png', change: 'added', binary: true, patch: '' });
  });
});

describe('buildTurnChangesSource', () => {
  const checkpoint: TurnCheckpoint = {
    turnId: 'turn-1',
    turnIndex: 1,
    status: 'completed',
    startedAt: '2026-11-29T10:00:00Z',
    workingCopies: [
      { workingCopyId: 'wc-1', available: true, files: 2, additions: 10, deletions: 3 },
      { workingCopyId: 'wc-2', available: false, reason: 'Turn statistics unavailable', files: 0, additions: 0, deletions: 0 },
    ],
  };

  it('returns null when checkpoint is missing, unavailable, or has zero files', () => {
    const loadCopyPatch = vi.fn();
    expect(buildTurnChangesSource({ checkpoint: undefined, loadCopyPatch })).toBeNull();
    expect(buildTurnChangesSource({
      checkpoint: { ...checkpoint, workingCopies: [{ workingCopyId: 'wc-1', available: false, files: 2, additions: 4, deletions: 1 }] },
      loadCopyPatch,
    })).toBeNull();
    expect(buildTurnChangesSource({
      checkpoint: { ...checkpoint, workingCopies: [{ workingCopyId: 'wc-1', available: true, files: 0, additions: 0, deletions: 0 }] },
      loadCopyPatch,
    })).toBeNull();
    expect(loadCopyPatch).not.toHaveBeenCalled();
  });

  it('defers diff loading until loadFiles is called, caches success, and clears cache on failure for retry', async () => {
    const cache = new Map();
    const loadCopyPatch = vi.fn()
      .mockRejectedValueOnce(new Error('network down'))
      .mockResolvedValueOnce('diff --git a/a.ts b/a.ts\n--- a/a.ts\n+++ b/a.ts\n@@ -1 +1 @@\n-old\n+new\n');
    const openInGit = vi.fn();

    const source = buildTurnChangesSource({ checkpoint, loadCopyPatch, openInGit, cache })!;
    expect(source.totals).toEqual({ files: 2, additions: 10, deletions: 3 });
    expect(loadCopyPatch).not.toHaveBeenCalled();

    // First attempt fails and evicts cache so Retry works.
    await expect(source.loadFiles!()).rejects.toThrow('network down');
    const loaded = await source.loadFiles!();
    expect(loaded).toHaveLength(1);
    expect(loaded[0]).toMatchObject({ path: 'a.ts', change: 'modified', added: 1, removed: 1 });
    expect(loadCopyPatch).toHaveBeenCalledTimes(2);

    // Subsequent unfold reuses cache without another request.
    const cached = await source.loadFiles!();
    expect(cached).toBe(loaded);
    expect(loadCopyPatch).toHaveBeenCalledTimes(2);
  });
});
