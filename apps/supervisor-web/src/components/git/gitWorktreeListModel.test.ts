import { describe, expect, it } from 'vitest';
import type { GitGraphRef, GitGraphWorkingCopy } from '../../lib/gitApi';
import {
  buildWorktreeList,
  formatDefaultBranchDistance,
  formatRelativeWorktreePath,
  worktreeDirectoryName,
} from './gitWorktreeListModel';

describe('formatRelativeWorktreePath & worktreeDirectoryName', () => {
  it('derives clean directory names and repo-relative paths', () => {
    expect(worktreeDirectoryName('/home/u/dev/remoteCodex')).toBe('remoteCodex');
    expect(worktreeDirectoryName('/home/u/dev/remoteCodex.worktrees/token-stats/')).toBe('token-stats');
    expect(formatRelativeWorktreePath('/home/u/dev/remoteCodex', '/home/u/dev/remoteCodex')).toBe('.');
    expect(
      formatRelativeWorktreePath('/home/u/dev/remoteCodex.worktrees/token-stats', '/home/u/dev/remoteCodex'),
    ).toBe('../remoteCodex.worktrees/token-stats');
    expect(
      formatRelativeWorktreePath('/home/u/dev/remoteCodex/.scratch/acp-stream', '/home/u/dev/remoteCodex'),
    ).toBe('.scratch/acp-stream');
  });
});

describe('formatDefaultBranchDistance', () => {
  it('formats ahead/behind counts cleanly with real minus signs', () => {
    expect(formatDefaultBranchDistance(null, null)).toBeNull();
    expect(formatDefaultBranchDistance(0, 0)).toBe('0');
    expect(formatDefaultBranchDistance(12, 0)).toBe('+12');
    expect(formatDefaultBranchDistance(0, 3)).toBe('−3');
    expect(formatDefaultBranchDistance(12, 3)).toBe('+12 / −3');
  });
});

describe('buildWorktreeList', () => {
  const refs: GitGraphRef[] = [
    {
      name: 'feat/ui',
      kind: 'local',
      oid: 'oid-ui',
      current: true,
      upstream: 'origin/feat/ui',
      ahead: 2,
      behind: 1,
      aheadOfDefault: 12,
      behindDefault: 3,
      isDefault: false,
      committerDate: '2026-11-30T05:00:00Z',
    },
    {
      name: 'agent/worker',
      kind: 'local',
      oid: 'oid-worker',
      current: false,
      upstream: null,
      ahead: 0,
      behind: 0,
      aheadOfDefault: 4,
      behindDefault: 0,
      isDefault: false,
      committerDate: '2026-11-30T04:00:00Z',
    },
    {
      name: 'main',
      kind: 'local',
      oid: 'oid-main',
      current: false,
      upstream: 'origin/main',
      ahead: 0,
      behind: 2,
      isDefault: true,
      committerDate: '2026-11-29T12:00:00Z',
    },
    {
      name: 'feat/branch-without-worktree',
      kind: 'local',
      oid: 'oid-extra',
      current: false,
      upstream: null,
      ahead: 0,
      behind: 0,
      aheadOfDefault: 7,
      behindDefault: 0,
      isDefault: false,
      committerDate: '2026-11-29T10:00:00Z',
    },
  ];

  const workingCopies: GitGraphWorkingCopy[] = [
    {
      id: 'wc-worker',
      path: '/home/u/dev/remoteCodex.worktrees/token-stats',
      branch: 'agent/worker',
      head: 'oid-worker',
      dirty: null,
      threads: [{ id: 'th-worker', title: 'Worker delegate', agentId: 'antigravity', provider: 'acp', status: 'running' }],
    },
    {
      id: 'wc-root',
      path: '/home/u/dev/remoteCodex',
      branch: 'feat/ui',
      head: 'oid-ui',
      dirty: { files: 7, additions: 120, deletions: 40 },
      threads: [{ id: 'th-viewer', title: 'Viewer thread', agentId: 'claude', provider: 'claude', status: 'idle' }],
    },
    {
      id: 'wc-manual',
      path: '/home/u/dev/remoteCodex.worktrees/manual',
      branch: 'feat/manual',
      head: 'oid-manual',
      dirty: { files: 2, additions: 5, deletions: 1 },
      threads: [],
    },
  ];

  it('lists strictly live worktrees led by directory name, excludes worktree-less branches, and puts default branch in baseBranch', () => {
    const model = buildWorktreeList({
      workingCopyId: 'wc-root',
      repositoryRoot: '/home/u/dev/remoteCodex',
      defaultBranch: 'main',
      refs,
      workingCopies,
      oidToLane: new Map([
        ['oid-ui', { lane: 0, colourIndex: 0 }],
        ['oid-worker', { lane: 1, colourIndex: 1 }],
        ['oid-main', { lane: 2, colourIndex: 2 }],
      ]),
    });

    // Default branch is exposed once as baseBranch (NOT inserted as a peer worktree row).
    expect(model.baseBranch).toMatchObject({
      name: 'main',
      tipOid: 'oid-main',
      upstream: 'origin/main',
      upstreamAhead: 0,
      upstreamBehind: 2,
      hasWorktree: false,
      canCheckoutInViewer: true,
    });

    // Strictly the 3 live worktrees — neither `main` nor `feat/branch-without-worktree` is a row.
    expect(model.items).toHaveLength(3);
    expect(model.items.map(i => i.branch)).toEqual(['feat/ui', 'agent/worker', 'feat/manual']);

    // Viewer's own worktree is placed first, marked isViewingThreadCopy, led by directoryName.
    expect(model.items[0]).toMatchObject({
      workingCopyId: 'wc-root',
      directoryName: 'remoteCodex',
      isMainWorktree: true,
      relativePath: '.',
      branch: 'feat/ui',
      isViewingThreadCopy: true,
      aheadOfDefault: 12,
      behindDefault: 3,
      upstream: 'origin/feat/ui',
      upstreamAhead: 2,
      upstreamBehind: 1,
      dirty: { files: 7, additions: 120, deletions: 40 },
    });

    // Delegate worktree has its own directory name, relative path, real thread, and is NOT viewing copy.
    expect(model.items[1]).toMatchObject({
      workingCopyId: 'wc-worker',
      directoryName: 'token-stats',
      isMainWorktree: false,
      relativePath: '../remoteCodex.worktrees/token-stats',
      branch: 'agent/worker',
      isViewingThreadCopy: false,
      aheadOfDefault: 4,
      behindDefault: 0,
      upstream: null,
      dirty: null,
    });
    expect(model.items[1]!.threads.map(t => t.id)).toEqual(['th-worker']);

    // Orphan worktree keeps empty threads.
    expect(model.items[2]!.directoryName).toBe('manual');
    expect(model.items[2]!.threads).toEqual([]);
    expect(model.items[2]!.isViewingThreadCopy).toBe(false);
  });
});
