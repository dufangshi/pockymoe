import { describe, expect, it } from 'vitest';
import { setLocale } from '@pockymoe/thread-ui/i18n';
import type { GitStatus, TurnCheckpoint } from '../../lib/gitApi';
import {
  branchRowBadge,
  buildGitActionMenuItems,
  detectDefaultBranch,
  formatCheckpointUnavailableReason,
  formatGitTime,
  formatTurnScopeLabel,
  groupWorkingTreeFiles,
  resolveCommitButton,
  resolvePrimaryGitAction,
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
      expectedLabel: '分离头指针',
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
    expect(byId.stashPop!.label).toBe('恢复储藏 (3)');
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
      .toMatchObject({ label: '提交', disabled: true, disabledReason: '没有可提交的更改。' });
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
    expect(formatCheckpointUnavailableReason('Turn statistics unavailable')).toBe('这一轮没有记录工作副本快照。');
    expect(formatCheckpointUnavailableReason('Working copy first observed after the turn started')).toContain('本轮开始后');
    setLocale('en');
    expect(formatCheckpointUnavailableReason('Turn statistics unavailable')).toContain('No working-copy snapshot');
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
});
