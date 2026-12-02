import { formatNumber, getLocale } from '@pockymoe/thread-ui/i18n';
import type { GitBranches, GitStatus, ThreadWorkingContext, TurnCheckpoint, WorkingCopy } from '../../lib/gitApi';
import { gitText as gt } from '../../lib/gitI18n';
import type { ResolvedGenerationSource, SourceSettings } from './pr/api';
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
  offline?: boolean | undefined;
}

/** True when a porcelain v1 status pair indicates an unmerged/conflicted path (`U*`, `*U`, `AA`, `DD`). */
export function isConflictedStatus(indexStatus: string, worktreeStatus: string): boolean {
  const pair = `${indexStatus}${worktreeStatus}`;
  return pair.includes('U') || pair === 'AA' || pair === 'DD';
}

export function conflictedPathsFromStatus(status: GitStatus | null): string[] {
  if (!status) return [];
  const seen = new Set<string>();
  const list: string[] = [];
  for (const path of status.conflicted ?? []) {
    if (path && !seen.has(path)) {
      seen.add(path);
      list.push(path);
    }
  }
  for (const file of status.files) {
    if (isConflictedStatus(file.indexStatus, file.worktreeStatus) && !seen.has(file.path)) {
      seen.add(file.path);
      list.push(file.path);
    }
  }
  return list;
}

/**
 * Pure decision table for the Git header's single primary split button:
 * - No repository, offline, conflicts, or detached HEAD -> disabled with reason
 * - Changes to commit -> "Commit…" (or "Commit" when message is filled)
 * - Clean and no upstream -> "Publish branch"
 * - Clean and behind (not ahead) -> "Pull ↓n"
 * - Clean and ahead (not behind) -> "Push ↑n"
 * - Clean and both -> "Sync ↓n ↑m"
 * - Clean and up to date -> "Up to date" (disabled)
 */
function conflictBlockedMessage(count: number): string {
  return count === 1
    ? gt('commitBlockedByConflictOne')
    : gt('commitBlockedByConflicts', { n: formatNumber(count) });
}

export function resolvePrimaryGitAction(input: PrimaryActionInput): GitPrimaryAction {
  const { hasRepository, status, commitMessage = '', busy = false, offline = false } = input;
  if (!hasRepository) {
    return { kind: 'disabled', label: gt('upToDate'), disabled: true, reason: gt('reasonNoRepo') };
  }
  if (offline) {
    return { kind: 'disabled', label: gt('upToDate'), disabled: true, reason: gt('offlineReason') };
  }
  if (!status) {
    return { kind: 'disabled', label: gt('upToDate'), disabled: true };
  }
  const conflictCount = conflictedPathsFromStatus(status).length;
  if (conflictCount > 0) {
    return {
      kind: 'disabled',
      label: gt('commit'),
      disabled: true,
      reason: conflictBlockedMessage(conflictCount),
    };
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
  offline?: boolean | undefined;
}): GitActionMenuEntry[] {
  const { hasRepository, status, busy = false, offline = false } = input;
  const detached = Boolean(status && !status.branch);
  const ahead = status?.ahead ?? 0;
  const behind = status?.behind ?? 0;
  const stashCount = status?.stashCount ?? 0;
  const conflictCount = conflictedPathsFromStatus(status).length;
  const hasConflicts = conflictCount > 0;
  const conflictReason = hasConflicts ? conflictBlockedMessage(conflictCount) : undefined;
  const dirty = (status?.files.length ?? 0) > 0;
  const hasUpstream = Boolean(status?.upstream);

  const repoOrBusy = !hasRepository
    ? gt('reasonNoRepo')
    : offline
      ? gt('offlineReason')
      : busy
        ? gt('reasonBusy')
        : undefined;

  const fetchDisabledReason = repoOrBusy;
  const pullDisabledReason = repoOrBusy
    ?? (conflictReason
      ?? (detached
        ? gt('reasonDetached')
        : !hasUpstream
          ? gt('reasonNoUpstream')
          : undefined));
  const pushDisabledReason = repoOrBusy
    ?? (conflictReason
      ?? (detached
        ? gt('reasonDetached')
        : hasUpstream && behind > 0
          ? gt('reasonBehind')
          : hasUpstream && ahead === 0
            ? gt('reasonNoLocalCommits')
            : undefined));
  const stashPushDisabledReason = repoOrBusy
    ?? (conflictReason ?? (!dirty ? gt('reasonNothingToStash') : undefined));
  const stashPopDisabledReason = repoOrBusy
    ?? (conflictReason ?? (stashCount <= 0 ? gt('reasonNoStash') : undefined));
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
  conflictedCount?: number | undefined;
  message: string;
  mode: CommitMode;
  busy?: boolean | undefined;
  offline?: boolean | undefined;
}): CommitButtonState {
  const {
    stagedCount,
    unstagedCount,
    conflictedCount = 0,
    message,
    mode,
    busy = false,
    offline = false,
  } = input;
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

  if (offline) {
    return { label, disabled: true, disabledReason: gt('offlineReason'), willStageAll };
  }
  if (conflictedCount > 0) {
    return {
      label,
      disabled: true,
      disabledReason: conflictBlockedMessage(conflictedCount),
      willStageAll,
    };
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

export interface ConflictedFileEntry {
  key: string;
  path: string;
  area: 'conflicted';
  change: 'conflicted';
  indexStatus: string;
  worktreeStatus: string;
  stat?: PatchFile | undefined;
}

export interface GroupedFileEntry {
  key: string;
  path: string;
  area: 'index' | 'worktree';
  change: FileChange;
  originalPath?: string | undefined;
  stat?: PatchFile | undefined;
}

/**
 * Split `git/status` files into Conflicts (`U*`, `*U`, `AA`, `DD`), Staged (`index`),
 * and Unstaged (`worktree`, including untracked). Conflicted paths stay strictly in
 * `conflicted` so they never duplicate into Staged and Unstaged.
 */
export function groupWorkingTreeFiles(
  status: GitStatus | null,
  stagedStats: ReadonlyMap<string, PatchFile>,
  unstagedStats: ReadonlyMap<string, PatchFile>,
): {
  conflicted: ConflictedFileEntry[];
  staged: GroupedFileEntry[];
  unstaged: GroupedFileEntry[];
  totalUnique: number;
} {
  if (!status) return { conflicted: [], staged: [], unstaged: [], totalUnique: 0 };
  const conflictedSet = new Set(status.conflicted ?? []);
  const conflicted: ConflictedFileEntry[] = [];
  const staged: GroupedFileEntry[] = [];
  const unstaged: GroupedFileEntry[] = [];
  const seenConflicted = new Set<string>();

  for (const file of status.files) {
    if (conflictedSet.has(file.path) || isConflictedStatus(file.indexStatus, file.worktreeStatus)) {
      seenConflicted.add(file.path);
      conflicted.push({
        key: `conflicted:${file.path}`,
        path: file.path,
        area: 'conflicted',
        change: 'conflicted',
        indexStatus: file.indexStatus,
        worktreeStatus: file.worktreeStatus,
        stat: unstagedStats.get(file.path) ?? stagedStats.get(file.path),
      });
      continue;
    }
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
  for (const path of status.conflicted ?? []) {
    if (path && !seenConflicted.has(path)) {
      seenConflicted.add(path);
      conflicted.push({
        key: `conflicted:${path}`,
        path,
        area: 'conflicted',
        change: 'conflicted',
        indexStatus: 'U',
        worktreeStatus: 'U',
        stat: unstagedStats.get(path) ?? stagedStats.get(path),
      });
    }
  }
  const uniquePaths = new Set<string>([
    ...status.files.map(f => f.path),
    ...seenConflicted,
  ]);
  return { conflicted, staged, unstaged, totalUnique: uniquePaths.size };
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

/**
 * Human-readable label for the text-generation source backing the commit-message
 * ✨ button (matches `crates/runtime/src/service/text_generation.rs`).
 */
export function formatGenerationSourceLabel(
  generation?: SourceSettings['generation'] | null,
  overrideResolved?: ResolvedGenerationSource | null,
): string {
  const resolved = overrideResolved ?? generation?.resolved;
  if (resolved?.kind === 'codex') return 'Codex';
  if (resolved?.kind === 'claude') return 'Claude';
  if (resolved?.kind === 'upstream') {
    const name = resolved.connectionName?.trim() ?? '';
    const model = (resolved.model ?? generation?.model ?? '').trim();
    if (name && model) return `${name} (${model})`;
    if (model) return model;
    if (name) return name;
    return gt('savedConnection');
  }
  const configured = generation?.source;
  if (configured === 'codex') return 'Codex';
  if (configured === 'claude') return 'Claude';
  if (configured === 'upstream') {
    return generation?.model?.trim() || gt('savedConnection');
  }
  if (configured === 'auto') return gt('autoSourceFallback');
  return '';
}

export interface WorkingCopyEntry {
  copy: WorkingCopy;
  exists: boolean;
  isPrimary: boolean;
  isDefaultBranch: boolean;
  branchLabel: string;
  detached: boolean;
  relativePath: string;
  uncommittedFiles: number | null;
  lastUsedMs: number;
}

export interface RepositoryGroup {
  repositoryId: string;
  name: string;
  path: string;
  isWorkspace: boolean;
  inWorkspace: boolean;
  hasExisting: boolean;
  copies: WorkingCopyEntry[];
  existingCopies: WorkingCopyEntry[];
  missingCopies: WorkingCopyEntry[];
  lastUsedMs: number;
}

export function pathBaseName(raw: string): string {
  const trimmed = raw.replace(/[\\/]+$/, '');
  const parts = trimmed.split(/[\\/]/);
  return parts.at(-1) || raw;
}

export function pathParentDir(raw: string): string {
  const trimmed = raw.replace(/[\\/]+$/, '');
  const slash = Math.max(trimmed.lastIndexOf('/'), trimmed.lastIndexOf('\\'));
  if (slash <= 0) return '';
  return trimmed.slice(0, slash);
}

/**
 * Format a checkout path relative to the repository's parent directory
 * (e.g. `/home/ubuntu/dev/remoteCodex.worktrees/schedules-ui` -> `remoteCodex.worktrees/schedules-ui`
 * when the main repo is `/home/ubuntu/dev/remoteCodex`). Falls back to the full path if unrelated.
 */
export function relativePathToRepoParent(copyPath: string, repoPath: string): string {
  const parent = pathParentDir(repoPath);
  if (!parent) return copyPath;
  const normParent = parent.replace(/\\/g, '/').replace(/\/+$/, '');
  const normCopy = copyPath.replace(/\\/g, '/').replace(/\/+$/, '');
  const prefix = `${normParent}/`;
  if (normCopy.startsWith(prefix) && normCopy.length > prefix.length) {
    return normCopy.slice(prefix.length);
  }
  return copyPath;
}

/** Branch label for a checkout row: branch name, or "游离 HEAD abc1234" / "Detached HEAD abc1234". */
export function formatCopyBranchLabel(copy: Pick<WorkingCopy, 'branch' | 'head'>): { label: string; detached: boolean } {
  if (copy.branch) return { label: copy.branch, detached: false };
  if (copy.head) return { label: gt('detachedHeadShort', { sha: copy.head.slice(0, 7) }), detached: true };
  return { label: gt('detachedHeadLabel'), detached: true };
}

export function isMissingWorkingCopyError(error: unknown): boolean {
  const message = error instanceof Error ? error.message : String(error ?? '');
  return /working_copy_missing|directory no longer exists|no such file or directory|enoent/i.test(message);
}

function inferRepositoryMainPath(copies: readonly WorkingCopy[]): { path: string; name: string } {
  const explicit = copies.find(c => c.repositoryPath);
  if (explicit?.repositoryPath) {
    return {
      path: explicit.repositoryPath,
      name: explicit.repositoryName || pathBaseName(explicit.repositoryPath),
    };
  }
  // Fallback for older devices that omit `repositoryPath`:
  // 1. Prefer a checkout not inside a `.worktrees/` directory.
  const mainLike = [...copies]
    .filter(c => !/[\\/][^\\/]+\.worktrees[\\/]/.test(c.path))
    .sort((a, b) => a.path.length - b.path.length)[0];
  if (mainLike) {
    return { path: mainLike.path, name: mainLike.repositoryName || pathBaseName(mainLike.path) };
  }
  // 2. If all known copies live under `<parent>/<repo>.worktrees/<name>`, derive `<parent>/<repo>`.
  const first = copies[0]!;
  const wtMatch = /^(.*)[\\/]([^\\/]+)\.worktrees[\\/][^\\/]+$/.exec(first.path.replace(/[\\/]+$/, ''));
  if (wtMatch) {
    const inferred = `${wtMatch[1]}/${wtMatch[2]}`;
    return { path: inferred, name: wtMatch[2]! };
  }
  return { path: first.path, name: first.repositoryName || pathBaseName(first.path) };
}

function parseTimestampMs(iso: string | null | undefined): number {
  if (!iso) return 0;
  const parsed = Date.parse(iso);
  return Number.isFinite(parsed) ? parsed : 0;
}

function normalizeSlashPath(raw: string): string {
  return raw.replace(/\\/g, '/').replace(/\/+$/, '');
}

function isSameOrChildPath(candidate: string, ancestor: string): boolean {
  if (!candidate || !ancestor) return false;
  return candidate === ancestor || candidate.startsWith(`${ancestor}/`);
}

function isDirectWorkspaceSubRepo(repoPath: string, normWorkspace: string): boolean {
  if (!normWorkspace) return false;
  const normRepo = normalizeSlashPath(repoPath);
  const prefix = `${normWorkspace}/`;
  if (!normRepo.startsWith(prefix) || normRepo.length <= prefix.length) return false;
  const segments = normRepo.slice(prefix.length).split('/');
  return !segments.some(seg => !seg || seg.startsWith('.') || seg === 'node_modules');
}

/**
 * Combine the thread's associated working copies with any additional Git
 * repositories discovered directly inside the workspace folder, deduped by ID.
 */
export function allContextWorkingCopies(context: ThreadWorkingContext | null): WorkingCopy[] {
  if (!context) return [];
  const extras = context.workspaceRepositories ?? [];
  if (extras.length === 0) return context.workingCopies;
  const seen = new Set(context.workingCopies.map(copy => copy.id));
  const merged = [...context.workingCopies];
  for (const repo of extras) {
    if (seen.has(repo.id)) continue;
    seen.add(repo.id);
    merged.push(repo);
  }
  return merged;
}

/**
 * Group a thread's working copies by repository for the explicit Repository /
 * Working directory header controls:
 * - Workspace's repository first (only when the workspace folder itself is a Git
 *   repository), then repositories inside the workspace folder, then other
 *   external repositories touched by this thread.
 * - Inside each repository: thread's default checkout first, then by last use;
 *   checkouts whose directory no longer exists go last (or are hidden when
 *   `includeMissing` is false).
 */
export function buildWorkingCopyGroups(
  context: ThreadWorkingContext | null,
  options: {
    dirtyCounts?: ReadonlyMap<string, number> | undefined;
    lastSelectedAt?: ReadonlyMap<string, number> | undefined;
    graphDefaultBranch?: { repositoryId: string; branch: string | null } | null | undefined;
    includeMissing?: boolean | undefined;
  } = {},
): RepositoryGroup[] {
  const allCopies = allContextWorkingCopies(context);
  if (!context || allCopies.length === 0) return [];
  const {
    dirtyCounts,
    lastSelectedAt,
    graphDefaultBranch,
    includeMissing = true,
  } = options;

  const latestObservationMs = new Map<string, number>();
  for (const obs of context.observations) {
    const ms = parseTimestampMs(obs.observedAt);
    if (ms > (latestObservationMs.get(obs.workingCopyId) ?? 0)) {
      latestObservationMs.set(obs.workingCopyId, ms);
    }
  }

  const byRepo = new Map<string, WorkingCopy[]>();
  for (const copy of allCopies) {
    const list = byRepo.get(copy.repositoryId);
    if (list) list.push(copy);
    else byRepo.set(copy.repositoryId, [copy]);
  }

  const repoInfos = new Map<string, { path: string; name: string }>();
  for (const [repositoryId, rawCopies] of byRepo) {
    repoInfos.set(repositoryId, inferRepositoryMainPath(rawCopies));
  }

  const normWorkspace = normalizeSlashPath(context.workspacePath ?? context.configuredCwd);
  let workspaceRepoId = '';
  if (context.workspaceIsGitRepo === false) {
    workspaceRepoId = '';
  } else if (context.workspaceRepositoryId) {
    workspaceRepoId = context.workspaceRepositoryId;
  } else if (normWorkspace) {
    // Fallback for older devices that omit `workspaceIsGitRepo` / `workspaceRepositoryId`:
    // only mark a repository as "Workspace" when the workspace folder itself sits at or
    // inside that repository (never fall back to the first observed or deleted copy).
    for (const [repositoryId, rawCopies] of byRepo) {
      const info = repoInfos.get(repositoryId)!;
      const matchesCopy = rawCopies.some(copy => isSameOrChildPath(normWorkspace, normalizeSlashPath(copy.path)));
      const matchesMain = isSameOrChildPath(normWorkspace, normalizeSlashPath(info.path));
      if (matchesCopy || matchesMain) {
        workspaceRepoId = repositoryId;
        break;
      }
    }
  }

  const groups: RepositoryGroup[] = [];
  for (const [repositoryId, rawCopies] of byRepo) {
    const repoInfo = repoInfos.get(repositoryId)!;
    const repoDefaultBranch = rawCopies.find(c => c.defaultBranch)?.defaultBranch
      ?? (graphDefaultBranch?.repositoryId === repositoryId ? graphDefaultBranch.branch : null)
      ?? null;

    const entries: WorkingCopyEntry[] = [];
    for (const copy of rawCopies) {
      const exists = copy.exists !== false;
      if (!exists && !includeMissing) continue;
      const isPrimary = exists && copy.id === context.primaryWorkingCopyId;
      const { label: branchLabel, detached } = formatCopyBranchLabel(copy);
      const lastUsedMs = Math.max(
        lastSelectedAt?.get(copy.id) ?? 0,
        parseTimestampMs(copy.lastObservedAt),
        latestObservationMs.get(copy.id) ?? 0,
      );
      entries.push({
        copy,
        exists,
        isPrimary,
        isDefaultBranch: Boolean(exists && copy.branch && repoDefaultBranch && copy.branch === repoDefaultBranch),
        branchLabel,
        detached,
        relativePath: relativePathToRepoParent(copy.path, repoInfo.path),
        uncommittedFiles: exists ? (dirtyCounts?.get(copy.id) ?? null) : null,
        lastUsedMs,
      });
    }

    if (entries.length === 0) continue;

    const existingCopies = entries
      .filter(entry => entry.exists)
      .sort((a, b) => {
        if (a.isPrimary !== b.isPrimary) return a.isPrimary ? -1 : 1;
        if (a.lastUsedMs !== b.lastUsedMs) return b.lastUsedMs - a.lastUsedMs;
        const aMain = a.copy.path === repoInfo.path;
        const bMain = b.copy.path === repoInfo.path;
        if (aMain !== bMain) return aMain ? -1 : 1;
        return a.copy.path.localeCompare(b.copy.path);
      });

    const missingCopies = entries
      .filter(entry => !entry.exists)
      .sort((a, b) => {
        if (a.lastUsedMs !== b.lastUsedMs) return b.lastUsedMs - a.lastUsedMs;
        return a.copy.path.localeCompare(b.copy.path);
      });

    const ordered = [...existingCopies, ...missingCopies];
    const groupLastUsed = ordered.reduce((max, item) => Math.max(max, item.lastUsedMs), 0);
    const isWorkspace = Boolean(workspaceRepoId && repositoryId === workspaceRepoId);
    const inWorkspace = !isWorkspace
      && (rawCopies.some(copy => copy.source === 'workspace') || isDirectWorkspaceSubRepo(repoInfo.path, normWorkspace));

    groups.push({
      repositoryId,
      name: repoInfo.name,
      path: repoInfo.path,
      isWorkspace,
      inWorkspace,
      hasExisting: existingCopies.length > 0,
      copies: ordered,
      existingCopies,
      missingCopies,
      lastUsedMs: groupLastUsed,
    });
  }

  groups.sort((a, b) => {
    if (a.isWorkspace !== b.isWorkspace) return a.isWorkspace ? -1 : 1;
    if (a.inWorkspace !== b.inWorkspace) return a.inWorkspace ? -1 : 1;
    if (a.hasExisting !== b.hasExisting) return a.hasExisting ? -1 : 1;
    if (a.lastUsedMs !== b.lastUsedMs) return b.lastUsedMs - a.lastUsedMs;
    return a.name.localeCompare(b.name);
  });

  return groups;
}

export function isWorkspaceGitRepo(
  context: ThreadWorkingContext | null,
  groups: readonly RepositoryGroup[],
): boolean {
  if (context?.workspaceIsGitRepo !== undefined) return context.workspaceIsGitRepo;
  return groups.some(group => group.isWorkspace);
}

/**
 * Choose which working copy the Git panel should display:
 * - Preserves an explicit current selection while it remains in context.
 * - Otherwise prefers the live primary working copy, then the first existing
 *   working copy in grouped order (never defaulting to a deleted directory when
 *   an existing copy is available).
 */
export function selectDefaultWorkingCopyId(
  context: ThreadWorkingContext,
  currentSelectedId: string,
  options: {
    groups?: readonly RepositoryGroup[] | undefined;
    runtimeMissingIds?: ReadonlySet<string> | undefined;
  } = {},
): string {
  const copies = allContextWorkingCopies(context);
  if (copies.length === 0) return '';
  const isExisting = (copy: WorkingCopy) =>
    copy.exists !== false && !options.runtimeMissingIds?.has(copy.id);

  if (currentSelectedId && copies.some(copy => copy.id === currentSelectedId)) {
    return currentSelectedId;
  }

  if (context.primaryWorkingCopyId) {
    const primary = copies.find(copy => copy.id === context.primaryWorkingCopyId && isExisting(copy));
    if (primary) return primary.id;
  }

  const groups = options.groups ?? buildWorkingCopyGroups(context, { includeMissing: true });
  for (const group of groups) {
    const firstExisting = group.existingCopies.find(entry => isExisting(entry.copy));
    if (firstExisting) return firstExisting.copy.id;
  }

  return copies.find(isExisting)?.id ?? groups[0]?.copies[0]?.copy.id ?? copies[0]?.id ?? '';
}
