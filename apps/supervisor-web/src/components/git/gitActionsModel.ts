import { formatNumber } from '@pockymoe/thread-ui/i18n';
import type { GitBranchEntry, GitStatus } from '../../lib/gitApi';
import { gitText as gt } from '../../lib/gitI18n';
import { conflictedPathsFromStatus } from './gitModel';
import type { PatchFile } from './patch';

export type RemoteSyncActionKind =
  | 'publish'
  | 'pull'
  | 'push'
  | 'sync'
  | 'upToDate'
  | 'detached'
  | 'conflicts'
  | 'offline'
  | 'disabled';

export interface RemoteSyncAction {
  kind: RemoteSyncActionKind;
  label: string;
  disabled: boolean;
  reason?: string | undefined;
}

export type RemoteSyncMenuActionId =
  | 'fetch'
  | 'pullFf'
  | 'pullMerge'
  | 'pullRebase'
  | 'push'
  | 'forcePushLease'
  | 'stashPush'
  | 'stashList'
  | 'newBranch';

export interface RemoteSyncMenuEntry {
  id: RemoteSyncMenuActionId;
  label: string;
  detail?: string | undefined;
  disabled: boolean;
  disabledReason?: string | undefined;
  separator?: boolean | undefined;
  tone?: 'danger' | undefined;
}

/**
 * Pure decision table for the Git header's remote sync split button (G1-10, G1-12):
 * NEVER turns into a second "Commit" button when the tree is dirty, so ahead/behind
 * remote status (`Pull ↓n`, `Push ↑n`, `Sync ↓n ↑m`, `Publish branch`) stays visible
 * at all times.
 */
function conflictBlockedMessage(count: number): string {
  return count === 1
    ? gt('commitBlockedByConflictOne')
    : gt('commitBlockedByConflicts', { n: formatNumber(count) });
}

export function resolveRemoteSyncAction(input: {
  hasRepository: boolean;
  status: GitStatus | null;
  busy?: boolean | undefined;
  offline?: boolean | undefined;
}): RemoteSyncAction {
  const { hasRepository, status, busy = false, offline = false } = input;
  if (!hasRepository) {
    return { kind: 'disabled', label: gt('upToDate'), disabled: true, reason: gt('reasonNoRepo') };
  }
  if (offline) {
    return { kind: 'offline', label: gt('syncOffline'), disabled: true, reason: gt('offlineReason') };
  }
  if (!status) {
    return { kind: 'disabled', label: gt('upToDate'), disabled: true };
  }
  const conflictCount = conflictedPathsFromStatus(status).length;
  if (conflictCount > 0) {
    return { kind: 'conflicts', label: gt('syncPausedConflicts'), disabled: true, reason: conflictBlockedMessage(conflictCount) };
  }
  if (!status.branch) {
    return { kind: 'detached', label: gt('detachedHead'), disabled: true, reason: gt('reasonDetached') };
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
 * Remote sync & workspace menu behind the split button's chevron (G1-02, G1-14, G1-27):
 * - Fetch, Pull (fast-forward), Pull (merge), Pull (rebase), Push / Publish
 * - Force push (--force-with-lease) when history may have been rewritten
 * - Stash changes, Stashes (N)… (opens stash list with apply/pop/drop)
 * - New branch… (opens new branch dialog with base-branch choice)
 */
export function buildRemoteSyncMenuItems(input: {
  hasRepository: boolean;
  status: GitStatus | null;
  busy?: boolean | undefined;
  offline?: boolean | undefined;
  forcePushSuggested?: boolean | undefined;
}): RemoteSyncMenuEntry[] {
  const { hasRepository, status, busy = false, offline = false, forcePushSuggested = false } = input;
  const detached = Boolean(status && !status.branch);
  const ahead = status?.ahead ?? 0;
  const behind = status?.behind ?? 0;
  const stashCount = status?.stashCount ?? 0;
  const conflictCount = conflictedPathsFromStatus(status).length;
  const conflictReason = conflictCount > 0 ? conflictBlockedMessage(conflictCount) : undefined;
  const dirty = (status?.files.length ?? 0) > 0;
  const hasUpstream = Boolean(status?.upstream);

  const repoOrBusy = !hasRepository
    ? gt('reasonNoRepo')
    : offline
      ? gt('offlineReason')
      : busy
        ? gt('reasonBusy')
        : undefined;
  const pullDisabledReason = repoOrBusy
    ?? conflictReason
    ?? (detached ? gt('reasonDetached') : !hasUpstream ? gt('reasonNoUpstream') : undefined);
  const pushDisabledReason = repoOrBusy
    ?? conflictReason
    ?? (detached
      ? gt('reasonDetached')
      : hasUpstream && behind > 0
        ? gt('reasonBehind')
        : hasUpstream && ahead === 0
          ? gt('reasonNoLocalCommits')
          : undefined);
  const forcePushDisabledReason = repoOrBusy
    ?? conflictReason
    ?? (detached
      ? gt('reasonDetached')
      : !hasUpstream
        ? gt('reasonNoUpstream')
        : ahead === 0 && !forcePushSuggested
          ? gt('reasonNoLocalCommits')
          : undefined);
  const stashPushDisabledReason = repoOrBusy ?? conflictReason ?? (!dirty ? gt('reasonNothingToStash') : undefined);
  const stashListDisabledReason = repoOrBusy ?? (stashCount <= 0 ? gt('reasonNoStash') : undefined);
  const newBranchDisabledReason = repoOrBusy ?? conflictReason;

  const behindDetail = behind > 0 ? `↓${formatNumber(behind)}` : undefined;
  // Offer --force-with-lease only when history diverged or after amending a pushed commit (never on normal linear ahead).
  const showForcePush = hasUpstream && !detached && (forcePushSuggested || (ahead > 0 && behind > 0));

  const items: RemoteSyncMenuEntry[] = [
    {
      id: 'fetch',
      label: gt('fetch'),
      disabled: Boolean(repoOrBusy),
      disabledReason: repoOrBusy,
    },
    {
      id: 'pullFf',
      label: gt('pullFfOnly'),
      detail: behindDetail,
      disabled: Boolean(pullDisabledReason),
      disabledReason: pullDisabledReason,
    },
    {
      id: 'pullMerge',
      label: gt('pullMerge'),
      detail: behindDetail,
      disabled: Boolean(pullDisabledReason),
      disabledReason: pullDisabledReason,
    },
    {
      id: 'pullRebase',
      label: gt('pullRebase'),
      detail: behindDetail,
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
  ];

  if (showForcePush) {
    items.push({
      id: 'forcePushLease',
      label: gt('forcePushLease'),
      disabled: Boolean(forcePushDisabledReason),
      disabledReason: forcePushDisabledReason,
      tone: 'danger',
    });
  }

  items.push(
    {
      id: 'stashPush',
      label: gt('stashPush'),
      disabled: Boolean(stashPushDisabledReason),
      disabledReason: stashPushDisabledReason,
      separator: true,
    },
    {
      id: 'stashList',
      label: gt('stashesMenu', { n: formatNumber(stashCount) }),
      disabled: Boolean(stashListDisabledReason),
      disabledReason: stashListDisabledReason,
    },
    {
      id: 'newBranch',
      label: gt('newBranchEllipsis'),
      disabled: Boolean(newBranchDisabledReason),
      disabledReason: newBranchDisabledReason,
      separator: true,
    },
  );

  return items;
}

export type CommitBoxMode = 'commit' | 'amend';

export interface CommitBoxState {
  isClean: boolean;
  collapsed: boolean;
  label: string;
  disabled: boolean;
  disabledReason?: string | undefined;
  willStageAll: boolean;
  isDetachedWarning: boolean;
  amendAlreadyPushed: boolean;
  canImmediatePush: boolean;
  immediatePushLabel: string;
  immediatePushDisabledReason?: string | undefined;
  immediatePushNeedsForceLease: boolean;
}

/**
 * Pure state resolver for CommitBox (G1-10, G1-11, G1-14):
 * - Clean tree collapses to one line unless amend mode is active
 * - Detached HEAD demotes primary styling & warns with "Create a branch here" first
 * - Amend warns when HEAD is already pushed to upstream (`ahead === 0 && upstream`)
 * - Separates mode choices (`commit` / `amend`) from immediate push actions
 */
export function resolveCommitBoxState(input: {
  stagedCount: number;
  unstagedCount: number;
  conflictedCount?: number | undefined;
  offline?: boolean | undefined;
  message: string;
  mode: CommitBoxMode;
  busy?: boolean | undefined;
  detached?: boolean | undefined;
  hasUpstream?: boolean | undefined;
  ahead?: number | undefined;
  behind?: number | undefined;
  hasHead?: boolean | undefined;
  hasConflicts?: boolean | undefined;
}): CommitBoxState {
  const {
    stagedCount,
    unstagedCount,
    conflictedCount = 0,
    offline = false,
    message,
    mode,
    busy = false,
    detached = false,
    hasUpstream = false,
    ahead = 0,
    behind = 0,
    hasHead = true,
    hasConflicts = false,
  } = input;

  const hasAnyFiles = stagedCount > 0 || unstagedCount > 0;
  const hasConflict = conflictedCount > 0 || hasConflicts;
  const isClean = !hasAnyFiles && !hasConflict;
  const collapsed = isClean && !offline && mode !== 'amend';
  const willStageAll = stagedCount === 0 && unstagedCount > 0 && mode !== 'amend';
  const amendAlreadyPushed = mode === 'amend' && hasUpstream && ahead === 0 && hasHead;
  const isDetachedWarning = detached && mode !== 'amend';

  let label: string;
  if (mode === 'amend') {
    label = gt('amend');
  } else if (detached) {
    label = gt('commitOnDetached');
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

  let disabled = false;
  let disabledReason: string | undefined;
  if (offline) {
    disabled = true;
    disabledReason = gt('offlineReason');
  } else if (busy) {
    disabled = true;
    disabledReason = gt('reasonBusy');
  } else if (conflictedCount > 0) {
    disabled = true;
    disabledReason = conflictBlockedMessage(conflictedCount);
  } else if (hasConflicts) {
    disabled = true;
    disabledReason = gt('errorConflictTitle');
  } else if (mode === 'amend' && !hasHead) {
    disabled = true;
    disabledReason = gt('noChangesToCommit');
  } else if (!hasAnyFiles && mode !== 'amend') {
    disabled = true;
    disabledReason = gt('noChangesToCommit');
  } else if (!message.trim()) {
    disabled = true;
    disabledReason = gt('enterCommitMessage');
  }

  const immediatePushNeedsForceLease = amendAlreadyPushed;
  const immediatePushLabel = immediatePushNeedsForceLease
    ? gt('commitAndForcePushNow')
    : hasUpstream
      ? gt('commitAndPushNow')
      : gt('commitAndPublishNow');

  let immediatePushDisabledReason: string | undefined;
  if (disabled) {
    immediatePushDisabledReason = disabledReason;
  } else if (detached) {
    immediatePushDisabledReason = gt('reasonDetached');
  } else if (hasUpstream && behind > 0 && !immediatePushNeedsForceLease) {
    immediatePushDisabledReason = gt('reasonBehind');
  }

  return {
    isClean,
    collapsed,
    label,
    disabled,
    disabledReason,
    willStageAll,
    isDetachedWarning,
    amendAlreadyPushed,
    canImmediatePush: !immediatePushDisabledReason,
    immediatePushLabel,
    immediatePushDisabledReason,
    immediatePushNeedsForceLease,
  };
}

export interface HunkSummary {
  path: string | null;
  startLine: number | null;
  endLine: number | null;
  additions: number;
  deletions: number;
  totalLines: number;
}

/** Extract target file, line range, and added/removed line counts from a unified hunk patch (G1-06). */
export function parseHunkSummary(patch: string): HunkSummary {
  let path: string | null = null;
  let startLine: number | null = null;
  let endLine: number | null = null;
  let additions = 0;
  let deletions = 0;

  for (const raw of patch.split(/\r?\n/)) {
    if (!path && raw.startsWith('+++ ')) {
      const candidate = raw.slice(4).trim();
      if (candidate !== '/dev/null') {
        path = candidate.startsWith('b/') ? candidate.slice(2) : candidate;
      }
    } else if (!path && raw.startsWith('--- ')) {
      const candidate = raw.slice(4).trim();
      if (candidate !== '/dev/null') {
        path = candidate.startsWith('a/') ? candidate.slice(2) : candidate;
      }
    } else if (startLine === null && raw.startsWith('@@')) {
      const match = /^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@/.exec(raw);
      if (match) {
        const newStart = Number(match[3]);
        const newCount = match[4] !== undefined ? Number(match[4]) : 1;
        const oldStart = Number(match[1]);
        const oldCount = match[2] !== undefined ? Number(match[2]) : 1;
        if (newCount > 0) {
          startLine = newStart;
          endLine = newStart + newCount - 1;
        } else {
          startLine = oldStart;
          endLine = Math.max(oldStart, oldStart + oldCount - 1);
        }
      }
    } else if (startLine !== null) {
      if (raw.startsWith('+') && !raw.startsWith('+++')) additions++;
      else if (raw.startsWith('-') && !raw.startsWith('---')) deletions++;
    }
  }

  return {
    path,
    startLine,
    endLine,
    additions,
    deletions,
    totalLines: additions + deletions,
  };
}

function formatLinesSummary(additions: number, deletions: number): string {
  const total = additions + deletions;
  if (total <= 0) return '';
  if (additions > 0 && deletions > 0) {
    return gt('changedLinesSummary', {
      added: formatNumber(additions),
      removed: formatNumber(deletions),
      total: formatNumber(total),
    });
  }
  return total === 1
    ? gt('changedLinesOne')
    : gt('changedLinesCount', { n: formatNumber(total) });
}

export interface DiscardConfirmation {
  title: string;
  description: string;
  confirmLabel: string;
  tone: 'danger';
}

/**
 * Build a precise, named confirmation dialog for any discard operation (G1-06):
 * - Single hunk: names file, line range, and changed line count
 * - Single untracked file: explicitly states permanent deletion from disk
 * - Single tracked file: names file and changed line count
 * - Multi-file discard: separates reverted vs permanently deleted untracked counts & names
 */
export function buildDiscardConfirmation(input: {
  paths?: readonly string[] | undefined;
  patch?: string | undefined;
  status?: GitStatus | null | undefined;
  unstagedStats?: ReadonlyMap<string, PatchFile> | undefined;
}): DiscardConfirmation {
  const { paths, patch, status, unstagedStats } = input;

  if (patch) {
    const info = parseHunkSummary(patch);
    const lines = formatLinesSummary(info.additions, info.deletions)
      || gt('changedLinesCount', { n: formatNumber(Math.max(1, info.totalLines)) });
    const range = info.startLine !== null
      ? (info.endLine !== null && info.endLine > info.startLine
        ? `${formatNumber(info.startLine)}–${formatNumber(info.endLine)}`
        : formatNumber(info.startLine))
      : '1';
    return {
      title: gt('discardHunkTitle'),
      description: info.path
        ? gt('discardHunkConfirm', { path: info.path, range, lines })
        : gt('discardHunkConfirmNoPath', { lines }),
      confirmLabel: gt('discardHunkAction'),
      tone: 'danger',
    };
  }

  const list = paths ? [...paths] : [];
  const fileByPath = new Map((status?.files ?? []).map(f => [f.path, f]));
  const isUntracked = (p: string) => {
    const f = fileByPath.get(p);
    return Boolean(f && (f.indexStatus === '?' || f.worktreeStatus === '?'));
  };

  if (list.length === 1) {
    const target = list[0]!;
    const stat = unstagedStats?.get(target);
    if (isUntracked(target)) {
      const count = stat && !stat.binary && stat.additions > 0 ? stat.additions : 0;
      return {
        title: gt('deleteUntrackedTitle'),
        description: count > 0
          ? gt('deleteUntrackedConfirm', { path: target, lines: gt('fileLinesCount', { n: formatNumber(count) }) })
          : gt('deleteUntrackedConfirmNoLines', { path: target }),
        confirmLabel: gt('deleteUntrackedAction'),
        tone: 'danger',
      };
    }
    const lines = stat && !stat.binary ? formatLinesSummary(stat.additions, stat.deletions) : '';
    return {
      title: gt('discardFileTitle'),
      description: lines
        ? gt('discardFileConfirm', { path: target, lines })
        : gt('discardFileConfirmNoLines', { path: target }),
      confirmLabel: gt('discardFileAction'),
      tone: 'danger',
    };
  }

  if (list.length > 1) {
    const untracked = list.filter(isUntracked);
    const tracked = list.filter(p => !isUntracked(p));
    const sample = list.slice(0, 5).join(', ');
    const listText = list.length > 5
      ? `${sample} ${gt('discardMoreFiles', { n: formatNumber(list.length - 5) })}`
      : sample;

    if (tracked.length > 0 && untracked.length > 0) {
      return {
        title: gt('discardFileTitle'),
        description: gt('discardMultiMixed', {
          tracked: formatNumber(tracked.length),
          untracked: formatNumber(untracked.length),
          list: listText,
        }),
        confirmLabel: gt('discardFileAction'),
        tone: 'danger',
      };
    }
    if (untracked.length > 0) {
      return {
        title: gt('deleteUntrackedTitle'),
        description: gt('discardMultiUntracked', {
          untracked: formatNumber(untracked.length),
          list: listText,
        }),
        confirmLabel: gt('deleteUntrackedAction'),
        tone: 'danger',
      };
    }
    return {
      title: gt('discardFileTitle'),
      description: gt('discardMultiTracked', {
        tracked: formatNumber(tracked.length),
        list: listText,
      }),
      confirmLabel: gt('discardFileAction'),
      tone: 'danger',
    };
  }

  return {
    title: gt('discard'),
    description: gt('discardConfirm'),
    confirmLabel: gt('discard'),
    tone: 'danger',
  };
}

export type FormattedGitErrorKind =
  | 'hook'
  | 'dirtyPull'
  | 'diverged'
  | 'conflict'
  | 'pushRejected'
  | 'branchLocked'
  | 'generic';

export interface FormattedGitError {
  kind: FormattedGitErrorKind;
  title: string;
  hint: string;
  /** Readable hook output shown expanded by default when a hook rejects commit/push (G1-05). */
  hookOutput?: string | undefined;
  /** Raw stderr/message tucked behind a "Details" disclosure. */
  rawDetail: string;
  recovery?: 'stashPullRestore' | 'chooseStrategy' | 'forcePushLease' | 'pullFirst' | undefined;
}

function stripErrorPrefix(raw: string): string {
  return raw
    .replace(/^Error:\s*/i, '')
    .replace(/^Git operation failed:\s*/i, '')
    .trim();
}

/**
 * Translate raw Git errors into plain Chinese/English headline + actionable next step,
 * placing raw stderr behind "Details" (or showing readable hook output next to CommitBox).
 */
export function formatGitActionError(
  error: unknown,
  context: { action?: string | undefined; justAmended?: boolean | undefined } = {},
): FormattedGitError {
  const rawMessage = error instanceof Error ? error.message : String(error ?? '');
  const clean = stripErrorPrefix(rawMessage);
  const lower = clean.toLowerCase();

  // Conflict state after pull / merge / rebase / stash pop
  if (
    /conflict \(|automatic merge failed|merge conflict in|could not apply|fix conflicts and then commit|resolve all conflicts manually/i.test(clean)
  ) {
    return {
      kind: 'conflict',
      title: gt('errorConflictTitle'),
      hint: gt('errorConflictHint'),
      rawDetail: clean,
    };
  }

  // Dirty tree blocked pull or rebase
  if (
    /would be overwritten by (?:merge|checkout)|please commit your changes or stash them|cannot pull with rebase: you have unstaged changes|untracked working tree files would be overwritten/i.test(clean)
  ) {
    return {
      kind: 'dirtyPull',
      title: gt('errorDirtyPullTitle'),
      hint: gt('errorDirtyPullHint'),
      rawDetail: clean,
      recovery: 'stashPullRestore',
    };
  }

  // Diverged branches on ff-only pull
  if (/not possible to fast-forward|diverging branches can't be fast-forwarded/i.test(clean)) {
    return {
      kind: 'diverged',
      title: gt('errorDivergedTitle'),
      hint: gt('errorDivergedHint'),
      rawDetail: clean,
      recovery: 'chooseStrategy',
    };
  }

  // Push rejected (non-fast-forward / stale lease)
  if (/non-fast-forward|\(fetch first\)|\[rejected\]|stale info|failed to push some refs/i.test(clean)) {
    if (/pre-push|hook declined/i.test(clean)) {
      return {
        kind: 'hook',
        title: gt('pushHookBlockedTitle'),
        hint: gt('pushHookBlockedHint'),
        hookOutput: clean,
        rawDetail: clean,
      };
    }
    return {
      kind: 'pushRejected',
      title: gt('errorPushRejectedTitle'),
      hint: gt('errorPushRejectedHint'),
      rawDetail: clean,
      recovery: context.justAmended ? 'forcePushLease' : 'pullFirst',
    };
  }

  // Branch checked out in another worktree
  if (/already used by worktree at|already checked out at/i.test(clean)) {
    return {
      kind: 'branchLocked',
      title: gt('errorBranchLockedTitle'),
      hint: gt('errorBranchLockedHint'),
      rawDetail: clean,
    };
  }

  // Repository hook rejected commit or push (G1-05)
  const isStandardCommitFailure = /nothing to commit|no changes added to commit|unmerged paths|cannot do a partial commit|author identity unknown|empty commit message/i.test(lower);
  if (
    (context.action === 'git/commit' && clean.length > 0 && !isStandardCommitFailure)
    || /pre-commit|commit-msg|pre-push|husky|lint-staged|hook declined/i.test(lower)
  ) {
    const isPush = context.action === 'git/push' || /pre-push/i.test(lower);
    return {
      kind: 'hook',
      title: isPush ? gt('pushHookBlockedTitle') : gt('hookBlockedTitle'),
      hint: isPush ? gt('pushHookBlockedHint') : gt('hookBlockedHint'),
      hookOutput: clean,
      rawDetail: clean,
    };
  }

  return {
    kind: 'generic',
    title: gt('errorGenericTitle'),
    hint: gt('errorGenericHint'),
    rawDetail: clean || rawMessage,
  };
}

/** Filter out stray remote HEAD symbolic refs (defensive for older Supervisors too, G1-16). */
export function filterSelectableBranches(branches: readonly GitBranchEntry[]): GitBranchEntry[] {
  return branches.filter(item => {
    if (!item.remote) return true;
    // Symbolic remote HEAD shortens to bare "origin" (no slash) or "<remote>/HEAD".
    if (!item.name.includes('/')) return false;
    if (item.name.endsWith('/HEAD')) return false;
    return true;
  });
}
