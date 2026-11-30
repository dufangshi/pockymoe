import { describe, expect, it } from 'vitest';
import { setLocale } from '@pockymoe/thread-ui/i18n';
import type { GitStatus } from '../../lib/gitApi';
import type { PatchFile } from './patch';
import {
  buildDiscardConfirmation,
  buildRemoteSyncMenuItems,
  filterSelectableBranches,
  formatGitActionError,
  parseHunkSummary,
  resolveCommitBoxState,
  resolveRemoteSyncAction,
} from './gitActionsModel';

function makeStatus(overrides: Partial<GitStatus> = {}): GitStatus {
  return {
    workingCopyId: 'wc-1',
    branch: 'feat/demo',
    head: 'abc123456789',
    headSubject: 'Add widget',
    headMessage: 'Add widget\n\nMore details',
    upstream: 'origin/feat/demo',
    ahead: 0,
    behind: 0,
    stashCount: 0,
    files: [],
    truncated: false,
    ...overrides,
  };
}

describe('resolveRemoteSyncAction (G1-10, G1-12)', () => {
  it('keeps remote ahead/behind visible even when the working tree is dirty and never returns commit', () => {
    setLocale('en');
    const dirtyDiverged = makeStatus({
      ahead: 2,
      behind: 3,
      files: [{ path: 'src/a.ts', indexStatus: ' ', worktreeStatus: 'M' }],
    });
    const diverged = resolveRemoteSyncAction({ hasRepository: true, status: dirtyDiverged });
    expect(diverged.kind).toBe('sync');
    expect(diverged.label).toBe('Sync ↓3 ↑2');
    expect(diverged.disabled).toBe(false);

    const dirtyBehind = makeStatus({
      ahead: 0,
      behind: 2,
      files: [{ path: 'src/a.ts', indexStatus: ' ', worktreeStatus: 'M' }],
    });
    expect(resolveRemoteSyncAction({ hasRepository: true, status: dirtyBehind })).toMatchObject({
      kind: 'pull',
      label: 'Pull ↓2',
      disabled: false,
    });

    const dirtyNoUpstream = makeStatus({
      upstream: null,
      files: [{ path: 'src/a.ts', indexStatus: ' ', worktreeStatus: 'M' }],
    });
    expect(resolveRemoteSyncAction({ hasRepository: true, status: dirtyNoUpstream })).toMatchObject({
      kind: 'publish',
      label: 'Publish branch',
      disabled: false,
    });
  });

  it('never displays "Up to date" when unresolved conflicts or offline state exist', () => {
    setLocale('en');
    const conflicted = makeStatus({
      operation: 'merge',
      conflicted: ['src/conflict.ts'],
      files: [{ path: 'src/conflict.ts', indexStatus: 'U', worktreeStatus: 'U' }],
    });
    expect(resolveRemoteSyncAction({ hasRepository: true, status: conflicted })).toMatchObject({
      kind: 'conflicts',
      label: 'Conflicts',
      disabled: true,
    });
    expect(resolveRemoteSyncAction({ hasRepository: true, status: makeStatus(), offline: true })).toMatchObject({
      kind: 'offline',
      label: 'Offline',
      disabled: true,
    });
  });

  it('reports detached HEAD as disabled with a reason', () => {
    setLocale('zh-CN');
    const result = resolveRemoteSyncAction({ hasRepository: true, status: makeStatus({ branch: null }) });
    expect(result.kind).toBe('detached');
    expect(result.disabled).toBe(true);
    expect(result.reason).toBeTruthy();
  });
});

describe('buildRemoteSyncMenuItems (G1-02, G1-14, G1-27)', () => {
  it('offers fast-forward, merge, and rebase pull options, stash count list, and new branch', () => {
    setLocale('en');
    const items = buildRemoteSyncMenuItems({
      hasRepository: true,
      status: makeStatus({
        behind: 2,
        ahead: 1,
        stashCount: 3,
        files: [{ path: 'a.ts', indexStatus: ' ', worktreeStatus: 'M' }],
      }),
      forcePushSuggested: true,
    });
    const ids = items.map(i => i.id);
    expect(ids).toEqual([
      'fetch',
      'pullFf',
      'pullMerge',
      'pullRebase',
      'push',
      'forcePushLease',
      'stashPush',
      'stashList',
      'newBranch',
    ]);
    const byId = Object.fromEntries(items.map(i => [i.id, i]));
    expect(byId.pullFf!.label).toBe('Pull (fast-forward)');
    expect(byId.pullMerge!.label).toBe('Pull (merge)');
    expect(byId.pullRebase!.label).toBe('Pull (rebase)');
    expect(byId.pullMerge!.detail).toBe('↓2');
    expect(byId.forcePushLease!.tone).toBe('danger');
    expect(byId.stashList!.label).toBe('Stashes (3)…');
    expect(byId.stashList!.disabled).toBe(false);
  });
});

describe('resolveCommitBoxState (G1-10, G1-11, G1-14)', () => {
  it('collapses when clean unless amending, warns on detached HEAD, and detects already-pushed amend', () => {
    setLocale('en');
    const clean = resolveCommitBoxState({ stagedCount: 0, unstagedCount: 0, message: '', mode: 'commit' });
    expect(clean.collapsed).toBe(true);

    const amendPushed = resolveCommitBoxState({
      stagedCount: 0,
      unstagedCount: 0,
      message: 'Edit subject',
      mode: 'amend',
      hasUpstream: true,
      ahead: 0,
    });
    expect(amendPushed.collapsed).toBe(false);
    expect(amendPushed.amendAlreadyPushed).toBe(true);
    expect(amendPushed.immediatePushNeedsForceLease).toBe(true);

    const detached = resolveCommitBoxState({
      stagedCount: 0,
      unstagedCount: 1,
      message: 'Detached edit',
      mode: 'commit',
      detached: true,
    });
    expect(detached.isDetachedWarning).toBe(true);
    expect(detached.label).toBe('Commit on detached HEAD');
    expect(detached.canImmediatePush).toBe(false);
  });
});

describe('buildDiscardConfirmation & parseHunkSummary (G1-06)', () => {
  it('names file, line range, and changed line count for a hunk', () => {
    setLocale('en');
    const patch = [
      'diff --git a/crates/core/src/lib.rs b/crates/core/src/lib.rs',
      '--- a/crates/core/src/lib.rs',
      '+++ b/crates/core/src/lib.rs',
      '@@ -10,4 +10,5 @@',
      ' fn run() {',
      '-  old();',
      '+  new_a();',
      '+  new_b();',
      ' }',
    ].join('\n');
    expect(parseHunkSummary(patch)).toEqual({
      path: 'crates/core/src/lib.rs',
      startLine: 10,
      endLine: 14,
      additions: 2,
      deletions: 1,
      totalLines: 3,
    });
    const conf = buildDiscardConfirmation({ patch });
    expect(conf.title).toBe('Discard hunk');
    expect(conf.description).toContain('crates/core/src/lib.rs');
    expect(conf.description).toContain('10–14');
    expect(conf.description).toContain('3 changed lines');
    expect(conf.tone).toBe('danger');
  });

  it('uses permanent-delete wording for untracked files and revert wording for tracked files', () => {
    setLocale('en');
    const status = makeStatus({
      files: [
        { path: 'notes/scratch.txt', indexStatus: '?', worktreeStatus: '?' },
        { path: 'src/app.ts', indexStatus: ' ', worktreeStatus: 'M' },
      ],
    });
    const stats = new Map<string, PatchFile>([
      ['notes/scratch.txt', { path: 'notes/scratch.txt', binary: false, created: true, removed: false, additions: 12, deletions: 0, lines: [] }],
      ['src/app.ts', { path: 'src/app.ts', binary: false, created: false, removed: false, additions: 4, deletions: 3, lines: [] }],
    ]);

    const untracked = buildDiscardConfirmation({ paths: ['notes/scratch.txt'], status, unstagedStats: stats });
    expect(untracked.title).toBe('Permanently delete untracked file');
    expect(untracked.confirmLabel).toBe('Delete permanently');
    expect(untracked.description).toContain('notes/scratch.txt');
    expect(untracked.description).toContain('12 lines');
    expect(untracked.description).toMatch(/permanently deletes/i);

    const tracked = buildDiscardConfirmation({ paths: ['src/app.ts'], status, unstagedStats: stats });
    expect(tracked.title).toBe('Discard file changes');
    expect(tracked.confirmLabel).toBe('Discard changes');
    expect(tracked.description).toContain('src/app.ts');
    expect(tracked.description).toContain('7 changed lines');

    const mixed = buildDiscardConfirmation({ paths: ['src/app.ts', 'notes/scratch.txt'], status, unstagedStats: stats });
    expect(mixed.description).toContain('1 modified');
    expect(mixed.description).toContain('1 untracked');
  });
});

describe('formatGitActionError & filterSelectableBranches (G1-02, G1-05, G1-16)', () => {
  it('classifies hook output, dirty pull, diverged ff-only, and push rejection cleanly', () => {
    setLocale('en');
    const hookErr = formatGitActionError(
      new Error('Git operation failed: pre-commit: console.log found in src/a.ts'),
      { action: 'git/commit' },
    );
    expect(hookErr.kind).toBe('hook');
    expect(hookErr.hookOutput).toContain('console.log found in src/a.ts');

    const dirtyErr = formatGitActionError(
      new Error('Git operation failed: error: Your local changes to the following files would be overwritten by merge:\n\tsrc/a.ts\nPlease commit your changes or stash them before you merge.'),
      { action: 'git/pull' },
    );
    expect(dirtyErr.kind).toBe('dirtyPull');
    expect(dirtyErr.recovery).toBe('stashPullRestore');

    const divergedErr = formatGitActionError(
      new Error("Git operation failed: fatal: Not possible to fast-forward, aborting."),
      { action: 'git/pull' },
    );
    expect(divergedErr.kind).toBe('diverged');
    expect(divergedErr.recovery).toBe('chooseStrategy');

    const pushRej = formatGitActionError(
      new Error('Git operation failed: ! [rejected] feat/a -> feat/a (non-fast-forward)'),
      { action: 'git/push', justAmended: true },
    );
    expect(pushRej.kind).toBe('pushRejected');
    expect(pushRej.recovery).toBe('forcePushLease');
  });

  it('drops bare origin and remote HEAD symbolic refs from branch lists', () => {
    const filtered = filterSelectableBranches([
      { name: 'main', remote: false, ahead: 0, behind: 0 },
      { name: 'origin', remote: true, ahead: 0, behind: 0 },
      { name: 'origin/HEAD', remote: true, ahead: 0, behind: 0 },
      { name: 'origin/main', remote: true, ahead: 0, behind: 0 },
    ]);
    expect(filtered.map(b => b.name)).toEqual(['main', 'origin/main']);
  });
});
