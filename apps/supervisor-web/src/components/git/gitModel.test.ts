import { describe, expect, it } from 'vitest';
import { setLocale } from '@pockymoe/thread-ui/i18n';
import type { GitStatus, ThreadWorkingContext, TurnCheckpoint } from '../../lib/gitApi';
import {
  allContextWorkingCopies,
  branchRowBadge,
  buildGitActionMenuItems,
  buildWorkingCopyGroups,
  conflictedPathsFromStatus,
  detectDefaultBranch,
  formatCheckpointUnavailableReason,
  formatCopyBranchLabel,
  formatGenerationSourceLabel,
  formatGitTime,
  formatTurnScopeLabel,
  groupWorkingTreeFiles,
  isConflictedStatus,
  isWorkspaceGitRepo,
  relativePathToRepoParent,
  resolveCommitButton,
  resolvePrimaryGitAction,
  selectDefaultWorkingCopyId,
} from './gitModel';
import type { PatchFile } from './patch';

function status(overrides: Partial<GitStatus> = {}): GitStatus {
  return {
    workingCopyId: 'wc-1',
    branch: 'feat/demo',
    head: 'abc1234',
    upstream: 'origin/feat/demo',
    ahead: 0,
    behind: 0,
    stashCount: 0,
    files: [],
    truncated: false,
    ...overrides,
  };
}

describe('resolvePrimaryGitAction', () => {
  const cases: {
    name: string;
    locale: 'en' | 'zh-CN';
    hasRepository: boolean;
    status: GitStatus | null;
    commitMessage?: string;
    busy?: boolean;
    expectedKind: string;
    expectedLabel: string;
    expectedDisabled: boolean;
    hasReason?: boolean;
  }[] = [
    {
      name: 'no repository',
      locale: 'en',
      hasRepository: false,
      status: null,
      expectedKind: 'disabled',
      expectedLabel: 'Up to date',
      expectedDisabled: true,
      hasReason: true,
    },
    {
      name: 'detached HEAD',
      locale: 'zh-CN',
      hasRepository: true,
      status: status({ branch: null }),
      expectedKind: 'disabled',
      expectedLabel: '游离 HEAD',
      expectedDisabled: true,
      hasReason: true,
    },
    {
      name: 'dirty working tree without message -> Commit…',
      locale: 'zh-CN',
      hasRepository: true,
      status: status({ files: [{ path: 'a.ts', indexStatus: ' ', worktreeStatus: 'M' }] }),
      commitMessage: '',
      expectedKind: 'commit',
      expectedLabel: '提交…',
      expectedDisabled: false,
    },
    {
      name: 'dirty working tree with message filled -> Commit',
      locale: 'en',
      hasRepository: true,
      status: status({ files: [{ path: 'a.ts', indexStatus: ' ', worktreeStatus: 'M' }] }),
      commitMessage: 'Fix parser',
      expectedKind: 'commit',
      expectedLabel: 'Commit',
      expectedDisabled: false,
    },
    {
      name: 'clean and no upstream -> Publish branch',
      locale: 'zh-CN',
      hasRepository: true,
      status: status({ upstream: null }),
      expectedKind: 'publish',
      expectedLabel: '发布分支',
      expectedDisabled: false,
    },
    {
      name: 'clean and behind -> Pull ↓n',
      locale: 'zh-CN',
      hasRepository: true,
      status: status({ behind: 3, ahead: 0 }),
      expectedKind: 'pull',
      expectedLabel: '拉取 ↓3',
      expectedDisabled: false,
    },
    {
      name: 'clean and ahead -> Push ↑n',
      locale: 'en',
      hasRepository: true,
      status: status({ ahead: 2, behind: 0 }),
      expectedKind: 'push',
      expectedLabel: 'Push ↑2',
      expectedDisabled: false,
    },
    {
      name: 'clean and diverged -> Sync ↓n ↑m',
      locale: 'zh-CN',
      hasRepository: true,
      status: status({ behind: 1, ahead: 2 }),
      expectedKind: 'sync',
      expectedLabel: '同步 ↓1 ↑2',
      expectedDisabled: false,
    },
    {
      name: 'clean and up to date -> Up to date (disabled)',
      locale: 'zh-CN',
      hasRepository: true,
      status: status({ ahead: 0, behind: 0 }),
      expectedKind: 'upToDate',
      expectedLabel: '已是最新',
      expectedDisabled: true,
      hasReason: true,
    },
    {
      name: 'busy disables actionable state',
      locale: 'en',
      hasRepository: true,
      status: status({ ahead: 1 }),
      busy: true,
      expectedKind: 'push',
      expectedLabel: 'Push ↑1',
      expectedDisabled: true,
      hasReason: true,
    },
  ];

  it.each(cases)('$name', testCase => {
    setLocale(testCase.locale);
    const result = resolvePrimaryGitAction({
      hasRepository: testCase.hasRepository,
      status: testCase.status,
      commitMessage: testCase.commitMessage,
      busy: testCase.busy,
    });
    expect(result.kind).toBe(testCase.expectedKind);
    expect(result.label).toBe(testCase.expectedLabel);
    expect(result.disabled).toBe(testCase.expectedDisabled);
    if (testCase.hasReason) expect(result.reason).toBeTruthy();
  });
});

describe('buildGitActionMenuItems', () => {
  it('lists all named actions and attaches explicit disabled reasons', () => {
    setLocale('en');
    const items = buildGitActionMenuItems({
      hasRepository: true,
      status: status({ ahead: 0, behind: 2, stashCount: 0, files: [] }),
    });
    expect(items.map(i => i.id)).toEqual(['fetch', 'pull', 'push', 'stashPush', 'stashPop', 'newBranch']);

    const byId = Object.fromEntries(items.map(i => [i.id, i]));
    expect(byId.fetch!.disabled).toBe(false);
    expect(byId.pull!.disabled).toBe(false);
    expect(byId.pull!.detail).toBe('↓2');
    expect(byId.push!.disabled).toBe(true);
    expect(byId.push!.disabledReason).toContain('Pull first');
    expect(byId.stashPush!.disabled).toBe(true);
    expect(byId.stashPush!.disabledReason).toContain('clean');
    expect(byId.stashPop!.disabled).toBe(true);
    expect(byId.stashPop!.disabledReason).toContain('No stashed');
    expect(byId.newBranch!.disabled).toBe(false);
  });

  it('shows stash count and Publish branch when there is no upstream', () => {
    setLocale('zh-CN');
    const items = buildGitActionMenuItems({
      hasRepository: true,
      status: status({
        upstream: null,
        stashCount: 3,
        files: [{ path: 'a.ts', indexStatus: ' ', worktreeStatus: 'M' }],
      }),
    });
    const byId = Object.fromEntries(items.map(i => [i.id, i]));
    expect(byId.pull!.disabled).toBe(true);
    expect(byId.pull!.disabledReason).toContain('上游');
    expect(byId.push!.label).toBe('发布分支');
    expect(byId.push!.disabled).toBe(false);
    expect(byId.stashPush!.disabled).toBe(false);
    expect(byId.stashPop!.label).toBe('弹出储藏 (3)');
    expect(byId.stashPop!.disabled).toBe(false);
  });
});

describe('resolveCommitButton', () => {
  it('uses staged count when staged files exist, or commits all when nothing is staged', () => {
    setLocale('zh-CN');
    expect(resolveCommitButton({ stagedCount: 2, unstagedCount: 3, message: 'msg', mode: 'commit' }))
      .toEqual({ label: '提交 2 个文件', disabled: false, willStageAll: false });
    expect(resolveCommitButton({ stagedCount: 0, unstagedCount: 4, message: 'msg', mode: 'commit' }))
      .toEqual({ label: '提交全部 4 个文件', disabled: false, willStageAll: true });
    expect(resolveCommitButton({ stagedCount: 0, unstagedCount: 1, message: '', mode: 'commit' }))
      .toMatchObject({ label: '提交全部 1 个文件', disabled: true, willStageAll: true });
    expect(resolveCommitButton({ stagedCount: 0, unstagedCount: 0, message: 'msg', mode: 'commit' }))
      .toMatchObject({ label: '提交', disabled: true, disabledReason: '没有可提交的改动。' });
    expect(resolveCommitButton({ stagedCount: 0, unstagedCount: 0, message: 'edit msg', mode: 'amend' }))
      .toEqual({ label: '修订上次提交', disabled: false, willStageAll: false });
  });
});

describe('groupWorkingTreeFiles', () => {
  it('groups staged, unstaged, dual-modified, and untracked files with matching stats', () => {
    const patchStat = (path: string, additions: number): PatchFile => ({
      path, binary: false, created: false, removed: false, additions, deletions: 0, lines: [],
    });
    const result = groupWorkingTreeFiles(
      status({
        files: [
          { path: 'both.ts', indexStatus: 'M', worktreeStatus: 'M' },
          { path: 'staged.ts', indexStatus: 'A', worktreeStatus: ' ' },
          { path: 'new.ts', indexStatus: '?', worktreeStatus: '?' },
        ],
      }),
      new Map([['both.ts', patchStat('both.ts', 5)], ['staged.ts', patchStat('staged.ts', 12)]]),
      new Map([['both.ts', patchStat('both.ts', 2)], ['new.ts', patchStat('new.ts', 8)]]),
    );
    expect(result.totalUnique).toBe(3);
    expect(result.staged.map(f => [f.key, f.change, f.stat?.additions])).toEqual([
      ['index:both.ts', 'modified', 5],
      ['index:staged.ts', 'added', 12],
    ]);
    expect(result.unstaged.map(f => [f.key, f.change, f.stat?.additions])).toEqual([
      ['worktree:both.ts', 'modified', 2],
      ['worktree:new.ts', 'untracked', 8],
    ]);
  });

  it('disables commit and primary actions when conflicted or offline', () => {
    setLocale('zh-CN');
    expect(isConflictedStatus('U', 'U')).toBe(true);
    expect(isConflictedStatus('A', 'A')).toBe(true);
    expect(isConflictedStatus('D', 'D')).toBe(true);
    expect(isConflictedStatus('M', 'M')).toBe(false);

    const conflictedStatus = status({
      operation: 'merge',
      conflicted: ['conflict.ts'],
      files: [
        { path: 'conflict.ts', indexStatus: 'U', worktreeStatus: 'U' },
        { path: 'other.ts', indexStatus: 'M', worktreeStatus: ' ' },
      ],
    });
    expect(conflictedPathsFromStatus(conflictedStatus)).toEqual(['conflict.ts']);
    const primaryConflicted = resolvePrimaryGitAction({ hasRepository: true, status: conflictedStatus });
    expect(primaryConflicted.disabled).toBe(true);
    expect(primaryConflicted.reason).toContain('冲突');

    const primaryOffline = resolvePrimaryGitAction({
      hasRepository: true,
      status: status({ ahead: 2 }),
      offline: true,
    });
    expect(primaryOffline.disabled).toBe(true);
    expect(primaryOffline.reason).toContain('离线');

    const offlineItems = buildGitActionMenuItems({ hasRepository: true, status: status({ ahead: 2 }), offline: true });
    expect(offlineItems.every(item => item.disabled && item.disabledReason?.includes('离线'))).toBe(true);

    expect(resolveCommitButton({
      stagedCount: 1,
      unstagedCount: 0,
      conflictedCount: 1,
      message: 'merge',
      mode: 'commit',
    })).toMatchObject({ disabled: true, disabledReason: '还有 1 个冲突文件未解决，暂不可提交。' });

    expect(resolveCommitButton({
      stagedCount: 1,
      unstagedCount: 0,
      message: 'fix',
      mode: 'commit',
      offline: true,
    })).toMatchObject({ disabled: true, disabledReason: '设备已离线，暂不可执行此操作。' });
  });

  it('keeps conflicted UU/AA/DD files strictly in conflicted group and out of staged/unstaged', () => {
    const patchStat = (path: string, additions: number): PatchFile => ({
      path, binary: false, created: false, removed: false, additions, deletions: 0, lines: [],
    });
    const result = groupWorkingTreeFiles(
      status({
        operation: 'merge',
        conflicted: ['a.ts', 'b.ts'],
        files: [
          { path: 'a.ts', indexStatus: 'U', worktreeStatus: 'U' },
          { path: 'b.ts', indexStatus: 'A', worktreeStatus: 'A' },
          { path: 'c.ts', indexStatus: 'D', worktreeStatus: 'D' },
          { path: 'staged.ts', indexStatus: 'M', worktreeStatus: ' ' },
          { path: 'unstaged.ts', indexStatus: ' ', worktreeStatus: 'M' },
        ],
      }),
      new Map([['staged.ts', patchStat('staged.ts', 3)]]),
      new Map([['unstaged.ts', patchStat('unstaged.ts', 4)]]),
    );
    expect(result.conflicted.map(f => f.path)).toEqual(['a.ts', 'b.ts', 'c.ts']);
    expect(result.staged.map(f => f.path)).toEqual(['staged.ts']);
    expect(result.unstaged.map(f => f.path)).toEqual(['unstaged.ts']);
    expect(result.totalUnique).toBe(5);
  });
});

describe('branch badges, checkpoint reasons, and scope formatting', () => {
  it('picks at most one badge per branch row with current > remote > default priority', () => {
    const branches = [
      { name: 'main', remote: false, ahead: 0, behind: 0 },
      { name: 'master', remote: false, ahead: 0, behind: 0 },
      { name: 'origin/main', remote: true, ahead: 0, behind: 0 },
      { name: 'feat/ui', remote: false, ahead: 1, behind: 0 },
    ];
    const def = detectDefaultBranch(branches);
    expect(def).toBe('main');
    expect(branchRowBadge(branches[0]!, 'main', def)).toBe('current');
    expect(branchRowBadge(branches[0]!, 'feat/ui', def)).toBe('default');
    expect(branchRowBadge(branches[2]!, 'feat/ui', def)).toBe('remote');
    expect(branchRowBadge(branches[3]!, 'main', def)).toBeNull();
  });

  it('translates runtime English checkpoint-unavailable reasons', () => {
    setLocale('zh-CN');
    expect(formatCheckpointUnavailableReason('Turn statistics unavailable')).toBe('这一轮没有记录工作目录快照。');
    expect(formatCheckpointUnavailableReason('Working copy first observed after the turn started')).toContain('本轮开始后');
    setLocale('en');
    expect(formatCheckpointUnavailableReason('Turn statistics unavailable')).toContain('No working-directory snapshot');
  });

  it('formats turn scope labels with 24-hour time and stats', () => {
    setLocale('zh-CN');
    const now = Date.parse('2026-11-29T18:00:00');
    const turn: TurnCheckpoint = {
      turnId: 't-2',
      turnIndex: 2,
      startedAt: '2026-11-29T17:43:00',
      status: 'completed',
      workingCopies: [{ workingCopyId: 'wc-1', available: true, files: 3, additions: 40, deletions: 7 }],
    };
    const formatted = formatTurnScopeLabel(turn, 'wc-1', true, now);
    expect(formatted.primary).toBe('最近一轮');
    expect(formatted.meta).toBe('17:43');
    expect(formatted.meta).not.toMatch(/AM|PM/i);
    expect(formatted.additions).toBe(40);
    expect(formatted.deletions).toBe(7);

    const older = formatTurnScopeLabel(turn, 'wc-1', false, now);
    expect(older.primary).toBe('第 2 轮');
    expect(formatGitTime('2026-11-29T09:05:00', now)).toBe('09:05');
  });

  it('formats resolved text generation sources for Codex, Claude, upstream connections, and fallback', () => {
    setLocale('zh-CN');
    expect(formatGenerationSourceLabel({ source: 'auto', resolved: { kind: 'codex' } })).toBe('Codex');
    expect(formatGenerationSourceLabel({ source: 'claude', resolved: { kind: 'claude' } })).toBe('Claude');
    expect(formatGenerationSourceLabel({
      source: 'upstream',
      resolved: { kind: 'upstream', connectionName: 'OpenRouter', model: 'gpt-5-mini' },
    })).toBe('OpenRouter (gpt-5-mini)');
    expect(formatGenerationSourceLabel({ source: 'auto' })).toBe('Codex / Claude');
    expect(formatGenerationSourceLabel({ source: 'upstream' })).toBe('已保存的模型连接');
    expect(formatGenerationSourceLabel(undefined)).toBe('');
  });

  it('formats relative paths and detached HEAD labels for working directories', () => {
    setLocale('zh-CN');
    expect(relativePathToRepoParent('/home/ubuntu/dev/remoteCodex', '/home/ubuntu/dev/remoteCodex')).toBe('remoteCodex');
    expect(relativePathToRepoParent('/home/ubuntu/dev/remoteCodex.worktrees/schedules-ui', '/home/ubuntu/dev/remoteCodex')).toBe('remoteCodex.worktrees/schedules-ui');
    expect(relativePathToRepoParent('/tmp/audit-thread-ui', '/home/ubuntu/dev/remoteCodex')).toBe('/tmp/audit-thread-ui');

    expect(formatCopyBranchLabel({ branch: 'main', head: 'abc1234567' })).toEqual({ label: 'main', detached: false });
    expect(formatCopyBranchLabel({ branch: null, head: 'abc1234567' })).toEqual({ label: '游离 HEAD abc1234', detached: true });
    expect(formatCopyBranchLabel({ branch: null, head: null })).toEqual({ label: '游离 HEAD', detached: true });
  });

  it('groups working copies by repository with workspace first, primary first, last-use order, and missing last', () => {
    setLocale('en');
    const groups = buildWorkingCopyGroups(
      {
        configuredCwd: '/home/ubuntu/dev/remoteCodex.worktrees/schedules-ui',
        primaryWorkingCopyId: 'wc-primary',
        workingCopies: [
          {
            id: 'wc-ext',
            repositoryId: 'repo-ext',
            repositoryPath: '/home/ubuntu/dev/remoteCodex/.scratch/t3code',
            repositoryName: 't3code',
            path: '/home/ubuntu/dev/remoteCodex/.scratch/t3code',
            branch: 'main',
            head: '9999999',
            defaultBranch: 'main',
            managed: false,
            source: 'observed',
            lastObservedAt: '2026-11-30T04:00:00Z',
            exists: true,
          },
          {
            id: 'wc-missing',
            repositoryId: 'repo-main',
            repositoryPath: '/home/ubuntu/dev/remoteCodex',
            repositoryName: 'remoteCodex',
            path: '/home/ubuntu/dev/remoteCodex.worktrees/old-deleted',
            branch: null,
            head: null,
            defaultBranch: 'main',
            managed: false,
            source: 'observed',
            lastObservedAt: '2026-11-30T05:00:00Z',
            exists: false,
          },
          {
            id: 'wc-main',
            repositoryId: 'repo-main',
            repositoryPath: '/home/ubuntu/dev/remoteCodex',
            repositoryName: 'remoteCodex',
            path: '/home/ubuntu/dev/remoteCodex',
            branch: 'main',
            head: '1111111',
            defaultBranch: 'main',
            managed: false,
            source: 'observed',
            lastObservedAt: '2026-11-30T01:00:00Z',
            exists: true,
          },
          {
            id: 'wc-recent',
            repositoryId: 'repo-main',
            repositoryPath: '/home/ubuntu/dev/remoteCodex',
            repositoryName: 'remoteCodex',
            path: '/home/ubuntu/dev/remoteCodex.worktrees/settings-polish',
            branch: null,
            head: 'abc1234999',
            defaultBranch: 'main',
            managed: false,
            source: 'observed',
            lastObservedAt: '2026-11-30T03:00:00Z',
            exists: true,
          },
          {
            id: 'wc-primary',
            repositoryId: 'repo-main',
            repositoryPath: '/home/ubuntu/dev/remoteCodex',
            repositoryName: 'remoteCodex',
            path: '/home/ubuntu/dev/remoteCodex.worktrees/schedules-ui',
            branch: 'agent/git-panel3',
            head: '2222222',
            defaultBranch: 'main',
            managed: true,
            source: 'configured',
            lastObservedAt: null,
            exists: true,
          },
        ],
        observations: [],
      },
      {
        dirtyCounts: new Map([['wc-primary', 4]]),
        includeMissing: true,
      },
    );

    expect(groups.map(g => g.name)).toEqual(['remoteCodex', 't3code']);
    expect(groups[0]!.isWorkspace).toBe(true);
    expect(groups[1]!.isWorkspace).toBe(false);
    expect(groups[0]!.copies.map(c => c.copy.id)).toEqual(['wc-primary', 'wc-recent', 'wc-main', 'wc-missing']);
    expect(groups[0]!.copies[0]!.isPrimary).toBe(true);
    expect(groups[0]!.copies[0]!.uncommittedFiles).toBe(4);
    expect(groups[0]!.copies[1]!.branchLabel).toBe('Detached HEAD abc1234');
    expect(groups[0]!.copies[2]!.isDefaultBranch).toBe(true);
    expect(groups[0]!.copies[3]!.exists).toBe(false);

    // When includeMissing is false (read-only / older device without forget), missing entries are hidden.
    const hidden = buildWorkingCopyGroups(
      {
        configuredCwd: '/home/ubuntu/dev/remoteCodex',
        primaryWorkingCopyId: 'wc-main',
        workingCopies: [
          { id: 'wc-main', repositoryId: 'repo-main', path: '/home/ubuntu/dev/remoteCodex', branch: 'main', head: '111', managed: false, source: 'configured', lastObservedAt: null, exists: true },
          { id: 'wc-gone', repositoryId: 'repo-main', path: '/tmp/gone', branch: null, head: null, managed: false, source: 'observed', lastObservedAt: null, exists: false },
        ],
        observations: [],
      },
      { includeMissing: false },
    );
    expect(hidden[0]!.copies.map(c => c.copy.id)).toEqual(['wc-main']);
  });

  it('never marks sub-repositories as Workspace in a non-repo workspace folder and never defaults to a deleted copy', () => {
    setLocale('zh-CN');
    const folderContext: ThreadWorkingContext = {
      configuredCwd: '/home/u/dev/reverse',
      workspacePath: '/home/u/dev/reverse',
      workspaceIsGitRepo: false,
      workspaceRepositoryId: null,
      primaryWorkingCopyId: null,
      workingCopies: [
        {
          id: 'wc-cs2',
          repositoryId: 'repo-cs2',
          repositoryPath: '/home/u/dev/reverse/cs2radar',
          repositoryName: 'cs2radar',
          path: '/home/u/dev/reverse/cs2radar',
          branch: null,
          head: null,
          defaultBranch: 'main',
          managed: false,
          source: 'observed',
          lastObservedAt: '2026-11-30T01:00:00Z',
          exists: false,
        },
        {
          id: 'wc-vp',
          repositoryId: 'repo-vp',
          repositoryPath: '/home/u/dev/reverse/vision-pipeline',
          repositoryName: 'vision-pipeline',
          path: '/home/u/dev/reverse/vision-pipeline',
          branch: 'main',
          head: '2222222',
          defaultBranch: 'main',
          managed: false,
          source: 'observed',
          lastObservedAt: '2026-11-30T03:00:00Z',
          exists: true,
        },
        {
          id: 'wc-ext',
          repositoryId: 'repo-ext',
          repositoryPath: '/home/u/dev/other-project',
          repositoryName: 'other-project',
          path: '/home/u/dev/other-project',
          branch: 'main',
          head: '4444444',
          defaultBranch: 'main',
          managed: false,
          source: 'observed',
          lastObservedAt: '2026-11-30T02:00:00Z',
          exists: true,
        },
      ],
      workspaceRepositories: [
        {
          id: 'wc-tools',
          repositoryId: 'repo-tools',
          repositoryPath: '/home/u/dev/reverse/tools',
          repositoryName: 'tools',
          path: '/home/u/dev/reverse/tools',
          branch: 'main',
          head: '3333333',
          defaultBranch: 'main',
          managed: false,
          source: 'workspace',
          lastObservedAt: null,
          exists: true,
        },
      ],
      observations: [],
    };

    expect(allContextWorkingCopies(folderContext).map(c => c.id)).toEqual(['wc-cs2', 'wc-vp', 'wc-ext', 'wc-tools']);
    const groups = buildWorkingCopyGroups(folderContext, { includeMissing: true });
    expect(isWorkspaceGitRepo(folderContext, groups)).toBe(false);
    expect(groups.every(g => !g.isWorkspace)).toBe(true);
    // In-workspace repos come first (existing recent -> existing untouched -> deleted last), then external touched repos.
    expect(groups.map(g => [g.name, g.inWorkspace, g.hasExisting])).toEqual([
      ['vision-pipeline', true, true],
      ['tools', true, true],
      ['cs2radar', true, false],
      ['other-project', false, true],
    ]);

    // Default selection skips deleted cs2radar even when primaryWorkingCopyId is null or stale.
    expect(selectDefaultWorkingCopyId(folderContext, '')).toBe('wc-vp');
    expect(selectDefaultWorkingCopyId({ ...folderContext, primaryWorkingCopyId: 'wc-cs2' }, '')).toBe('wc-vp');

    // Legacy device payload without workspaceIsGitRepo still refuses to label cs2radar as Workspace.
    const legacyPayload: ThreadWorkingContext = {
      configuredCwd: '/home/u/dev/reverse',
      primaryWorkingCopyId: null,
      workingCopies: folderContext.workingCopies,
      observations: [],
    };
    const legacyGroups = buildWorkingCopyGroups(legacyPayload, { includeMissing: true });
    expect(isWorkspaceGitRepo(legacyPayload, legacyGroups)).toBe(false);
    expect(legacyGroups.every(g => !g.isWorkspace)).toBe(true);
    expect(selectDefaultWorkingCopyId(legacyPayload, '')).toBe('wc-vp');
  });
});
