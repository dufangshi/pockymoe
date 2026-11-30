import { formatNumber, getLocale } from '@pockymoe/thread-ui/i18n';
import type { GitBranches, GitStatus, TurnCheckpoint } from '../../lib/gitApi';
import { gitText as gt } from '../../lib/gitI18n';
import { fileChange, type FileChange, type PatchFile } from './patch';

export type GitTopView = 'changes' | 'history' | 'pr';

export type GitChangeScope =
  | { kind: 'uncommitted' }
  | { kind: 'turn'; turnId: string }
  | { kind: 'compare'; base: string };

export type GitPrimaryActionKind =
  | 'commit'
  | 'publish'
  | 'pull'
  | 'push'
  | 'sync'
  | 'upToDate'
  | 'disabled';

export interface GitPrimaryAction {
  kind: GitPrimaryActionKind;
  label: string;
  disabled: boolean;
  reason?: string | undefined;
}

export interface GitActionMenuEntry {
  id: 'fetch' | 'pull' | 'push' | 'stashPush' | 'stashPop' | 'newBranch';
  label: string;
  detail?: string | undefined;
  disabled: boolean;
  disabledReason?: string | undefined;
  separator?: boolean | undefined;
}

export interface PrimaryActionInput {
  hasRepository: boolean;
  status: GitStatus | null;
  commitMessage?: string | undefined;
  busy?: boolean | undefined;
}

/**
 * Pure decision table for the Git header's single primary split button:
 * - No repository or detached HEAD -> disabled with reason
 * - Changes to commit -> "Commit…" (or "Commit" when message is filled)
 * - Clean and no upstream -> "Publish branch"
 * - Clean and behind (not ahead) -> "Pull ↓n"
 * - Clean and ahead (not behind) -> "Push ↑n"
 * - Clean and both -> "Sync ↓n ↑m"
 * - Clean and up to date -> "Up to date" (disabled)
 */
export function resolvePrimaryGitAction(input: PrimaryActionInput): GitPrimaryAction {
  const { hasRepository, status, commitMessage = '', busy = false } = input;
  if (!hasRepository) {
    return { kind: 'disabled', label: gt('upToDate'), disabled: true, reason: gt('reasonNoRepo') };
  }
  if (!status) {
    return { kind: 'disabled', label: gt('upToDate'), disabled: true };
  }
  if (!status.branch) {
    return { kind: 'disabled', label: gt('detachedHead'), disabled: true, reason: gt('reasonDetached') };
  }
  if (status.files.length > 0) {
    return {
      kind: 'commit',
      label: commitMessage.trim() ? gt('commit') : gt('commitEllipsis'),
      disabled: busy,
      ...(busy ? { reason: gt('reasonBusy') } : {}),
    };
  }
  if (!status.upstream) {
    return {
      kind: 'publish',
      label: gt('publishBranch'),
      disabled: busy,
      ...(busy ? { reason: gt('reasonBusy') } : {}),
    };
  }
  const ahead = status.ahead ?? 0;
  const behind = status.behind ?? 0;
  if (behind > 0 && ahead > 0) {
    return {
      kind: 'sync',
      label: gt('syncCount', { behind: formatNumber(behind), ahead: formatNumber(ahead) }),
      disabled: busy,
      ...(busy ? { reason: gt('reasonBusy') } : {}),
    };
  }
  if (behind > 0) {
    return {
      kind: 'pull',
      label: gt('pullCount', { n: formatNumber(behind) }),
      disabled: busy,
      ...(busy ? { reason: gt('reasonBusy') } : {}),
    };
  }
  if (ahead > 0) {
    return {
      kind: 'push',
      label: gt('pushCount', { n: formatNumber(ahead) }),
      disabled: busy,
      ...(busy ? { reason: gt('reasonBusy') } : {}),
    };
  }
  return {
    kind: 'upToDate',
    label: gt('upToDate'),
    disabled: true,
    reason: gt('reasonUpToDate'),
  };
}

/**
 * Full action menu behind the split button's chevron: every action stays
 * visible with its label; unavailable ones carry an explicit reason (§11).
 */
export function buildGitActionMenuItems(input: {
  hasRepository: boolean;
  status: GitStatus | null;
  busy?: boolean | undefined;
}): GitActionMenuEntry[] {
  const { hasRepository, status, busy = false } = input;
  const detached = Boolean(status && !status.branch);
  const ahead = status?.ahead ?? 0;
  const behind = status?.behind ?? 0;
  const stashCount = status?.stashCount ?? 0;
  const dirty = (status?.files.length ?? 0) > 0;
  const hasUpstream = Boolean(status?.upstream);

  const repoOrBusy = !hasRepository ? gt('reasonNoRepo') : busy ? gt('reasonBusy') : undefined;

  const fetchDisabledReason = repoOrBusy;
  const pullDisabledReason = repoOrBusy
    ?? (detached ? gt('reasonDetached') : !hasUpstream ? gt('reasonNoUpstream') : undefined);
  const pushDisabledReason = repoOrBusy
    ?? (detached
      ? gt('reasonDetached')
      : hasUpstream && behind > 0
        ? gt('reasonBehind')
        : hasUpstream && ahead === 0
          ? gt('reasonNoLocalCommits')
          : undefined);
  const stashPushDisabledReason = repoOrBusy ?? (!dirty ? gt('reasonNothingToStash') : undefined);
  const stashPopDisabledReason = repoOrBusy ?? (stashCount <= 0 ? gt('reasonNoStash') : undefined);
  const newBranchDisabledReason = repoOrBusy;

  return [
    {
      id: 'fetch',
      label: gt('fetch'),
      disabled: Boolean(fetchDisabledReason),
      disabledReason: fetchDisabledReason,
    },
    {
      id: 'pull',
      label: gt('pull'),
      detail: behind > 0 ? `↓${formatNumber(behind)}` : undefined,
      disabled: Boolean(pullDisabledReason),
      disabledReason: pullDisabledReason,
    },
    {
      id: 'push',
      label: hasUpstream ? gt('push') : gt('publishBranch'),
      detail: hasUpstream && ahead > 0 ? `↑${formatNumber(ahead)}` : undefined,
      disabled: Boolean(pushDisabledReason),
      disabledReason: pushDisabledReason,
    },
    {
      id: 'stashPush',
      label: gt('stashPush'),
      disabled: Boolean(stashPushDisabledReason),
      disabledReason: stashPushDisabledReason,
      separator: true,
    },
    {
      id: 'stashPop',
      label: stashCount > 0 ? `${gt('stashPop')} (${formatNumber(stashCount)})` : gt('stashPop'),
      disabled: Boolean(stashPopDisabledReason),
      disabledReason: stashPopDisabledReason,
    },
    {
      id: 'newBranch',
      label: gt('newBranchEllipsis'),
      disabled: Boolean(newBranchDisabledReason),
      disabledReason: newBranchDisabledReason,
      separator: true,
    },
  ];
}

export type CommitMode = 'commit' | 'commitAndPush' | 'amend';

export interface CommitButtonState {
  label: string;
  disabled: boolean;
  disabledReason?: string | undefined;
  willStageAll: boolean;
}

/**
 * Resolve the Commit button's label and disabled state:
 * - Staged files present -> "Commit N files"
 * - Nothing staged, unstaged changes present -> "Commit all N files" (`all: true`)
 * - Amend mode -> "Amend last commit"
 */
export function resolveCommitButton(input: {
  stagedCount: number;
  unstagedCount: number;
  message: string;
  mode: CommitMode;
  busy?: boolean | undefined;
}): CommitButtonState {
  const { stagedCount, unstagedCount, message, mode, busy = false } = input;
  const totalCount = stagedCount > 0 ? stagedCount : unstagedCount;
  const willStageAll = stagedCount === 0 && unstagedCount > 0;
  const hasAnyFiles = stagedCount > 0 || unstagedCount > 0;

  let label: string;
  if (mode === 'amend') {
    label = gt('amend');
  } else if (mode === 'commitAndPush') {
    label = totalCount > 0
      ? gt('commitAndPushCount', { n: formatNumber(totalCount) })
      : gt('commitAndPush');
  } else if (stagedCount > 0) {
    label = stagedCount === 1
      ? gt('commitOneFile')
      : gt('commitFiles', { n: formatNumber(stagedCount) });
  } else if (unstagedCount > 0) {
    label = unstagedCount === 1
      ? gt('commitAllOneFile')
      : gt('commitAllFiles', { n: formatNumber(unstagedCount) });
  } else {
    label = gt('commit');
  }

  if (busy) {
    return { label, disabled: true, disabledReason: gt('reasonBusy'), willStageAll };
  }
  if (!hasAnyFiles && mode !== 'amend') {
    return { label, disabled: true, disabledReason: gt('noChangesToCommit'), willStageAll };
  }
  if (!message.trim()) {
    return { label, disabled: true, disabledReason: gt('enterCommitMessage'), willStageAll };
  }
  return { label, disabled: false, willStageAll };
}

export interface GroupedFileEntry {
  key: string;
  path: string;
  area: 'index' | 'worktree';
  change: FileChange;
  originalPath?: string | undefined;
  stat?: PatchFile | undefined;
}

/** Split `git/status` files into collapsible Staged (`index`) and Changes (`worktree`, including untracked) groups. */
export function groupWorkingTreeFiles(
  status: GitStatus | null,
  stagedStats: ReadonlyMap<string, PatchFile>,
  unstagedStats: ReadonlyMap<string, PatchFile>,
): { staged: GroupedFileEntry[]; unstaged: GroupedFileEntry[]; totalUnique: number } {
  if (!status) return { staged: [], unstaged: [], totalUnique: 0 };
  const staged: GroupedFileEntry[] = [];
  const unstaged: GroupedFileEntry[] = [];
  for (const file of status.files) {
    if (file.indexStatus !== ' ' && file.indexStatus !== '?') {
      staged.push({
        key: `index:${file.path}`,
        path: file.path,
        area: 'index',
        change: fileChange(file.indexStatus, file.worktreeStatus),
        originalPath: file.originalPath,
        stat: stagedStats.get(file.path),
      });
    }
    if (file.worktreeStatus !== ' ') {
      unstaged.push({
        key: `worktree:${file.path}`,
        path: file.path,
        area: 'worktree',
        change: fileChange(file.worktreeStatus === '?' ? '?' : file.worktreeStatus, file.indexStatus),
        originalPath: file.originalPath,
        stat: unstagedStats.get(file.path),
      });
    }
  }
  return { staged, unstaged, totalUnique: status.files.length };
}

export type BranchBadge = 'current' | 'remote' | 'default' | null;

/** Determine which local branch is the repository's default (`main` preferred over `master`). */
export function detectDefaultBranch(branches: readonly GitBranches['branches'][number][]): string | null {
  const localNames = new Set(branches.filter(b => !b.remote).map(b => b.name));
  if (localNames.has('main')) return 'main';
  if (localNames.has('master')) return 'master';
  return null;
}

/** At most one badge per branch row: current > remote > default. */
export function branchRowBadge(
  branch: GitBranches['branches'][number],
  currentBranch: string | null,
  defaultBranch: string | null,
): BranchBadge {
  if (!branch.remote && currentBranch && branch.name === currentBranch) return 'current';
  if (branch.remote) return 'remote';
  if (defaultBranch && branch.name === defaultBranch) return 'default';
  return null;
}

/** Translate known English checkpoint-unavailable reasons from the runtime. */
export function formatCheckpointUnavailableReason(reason: string | undefined | null): string {
  const trimmed = reason?.trim() ?? '';
  if (!trimmed || trimmed === 'Turn statistics unavailable') {
    return gt('turnNoSnapshot');
  }
  if (trimmed === 'Working copy first observed after the turn started') {
    return gt('turnObservedAfterStart');
  }
  return gt('turnSnapshotReason', { reason: trimmed });
}

/** Short 24-hour timestamp following the shared locale (never bare `toLocaleString()`). */
export function formatGitTime(iso: string, nowMs = Date.now()): string {
  const date = new Date(iso);
  if (Number.isNaN(date.getTime())) return iso;
  const now = new Date(nowMs);
  const locale = getLocale();
  const sameDay = date.getFullYear() === now.getFullYear()
    && date.getMonth() === now.getMonth()
    && date.getDate() === now.getDate();
  const sameYear = date.getFullYear() === now.getFullYear();
  if (sameDay) {
    return new Intl.DateTimeFormat(locale, { hour: '2-digit', minute: '2-digit', hourCycle: 'h23' }).format(date);
  }
  if (sameYear) {
    return new Intl.DateTimeFormat(locale, { month: 'short', day: 'numeric', hour: '2-digit', minute: '2-digit', hourCycle: 'h23' }).format(date);
  }
  return new Intl.DateTimeFormat(locale, { year: 'numeric', month: 'short', day: 'numeric' }).format(date);
}

/** Compact relative time for history commits & last-fetched notes. */
export function formatGitRelative(iso: string, nowMs = Date.now()): string {
  const date = new Date(iso);
  if (Number.isNaN(date.getTime())) return iso;
  const diffMs = Math.max(0, nowMs - date.getTime());
  const zh = getLocale() === 'zh-CN';
  if (diffMs < 60_000) return zh ? '刚刚' : 'just now';
  const mins = Math.floor(diffMs / 60_000);
  if (mins < 60) return zh ? `${formatNumber(mins)} 分钟前` : `${formatNumber(mins)}m ago`;
  const hours = Math.floor(mins / 60);
  if (hours < 24) return zh ? `${formatNumber(hours)} 小时前` : `${formatNumber(hours)}h ago`;
  const days = Math.floor(hours / 24);
  if (days < 7) return zh ? `${formatNumber(days)} 天前` : `${formatNumber(days)}d ago`;
  return formatGitTime(iso, nowMs);
}

/** Format a turn scope option label with short time and +a −d counts. */
export function formatTurnScopeLabel(
  turn: TurnCheckpoint,
  workingCopyId: string,
  latest: boolean,
  nowMs = Date.now(),
): { primary: string; meta: string; additions: number; deletions: number; files: number; available: boolean } {
  const copy = turn.workingCopies.find(item => item.workingCopyId === workingCopyId)
    ?? turn.workingCopies.find(item => item.available)
    ?? turn.workingCopies[0];
  const primary = latest ? gt('scopeLatestTurn') : gt('scopeTurnN', { n: formatNumber(turn.turnIndex) });
  const time = formatGitTime(turn.startedAt, nowMs);
  return {
    primary,
    meta: time,
    additions: copy?.available ? copy.additions : 0,
    deletions: copy?.available ? copy.deletions : 0,
    files: copy?.available ? copy.files : 0,
    available: Boolean(copy?.available),
  };
}
