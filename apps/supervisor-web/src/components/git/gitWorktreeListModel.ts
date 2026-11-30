import type {
  GitGraphDirtySummary,
  GitGraphRef,
  GitGraphThread,
  GitGraphWorkingCopy,
} from '../../lib/gitApi';

export const DEFAULT_VISIBLE_WORKTREE_ROWS = 5;
export const WORKTREE_LIST_OPEN_STORAGE_KEY = 'pockymoe.git.worktreeList.open';

export interface BaseBranchSummary {
  key: string;
  name: string;
  tipOid: string | null;
  colourIndex: number;
  upstream: string | null;
  upstreamAhead: number;
  upstreamBehind: number;
  /** True when at least one live worktree checks out this default branch. */
  hasWorktree: boolean;
  /** True when checking out this branch in the viewing working copy is valid. */
  canCheckoutInViewer: boolean;
  ref: GitGraphRef | null;
}

export interface WorktreeListItem {
  /** Stable key: `wc:<workingCopyId>`. */
  key: string;
  workingCopyId: string;
  /** Primary title: short directory name of this worktree (e.g. `remoteCodex`, `token-stats`). */
  directoryName: string;
  /** True when this working copy is the repository's main working directory (`.`). */
  isMainWorktree: boolean;
  /** Absolute path on device. */
  path: string;
  /** Path relative to repositoryRoot (`.` for main worktree, `../repo.worktrees/name` for siblings). */
  relativePath: string;
  /** Checked-out local branch name, or null when detached HEAD. */
  branch: string | null;
  /** Display label for the checked-out branch (or `Detached HEAD (abc1234)`). */
  branchLabel: string;
  /** True when this worktree currently has the default branch checked out. */
  isDefaultBranch: boolean;
  /** True ONLY for the viewing thread's own working copy (`workingCopyId`). */
  isViewingThreadCopy: boolean;
  /** Commit OID at this worktree's HEAD, used to focus the graph. */
  tipOid: string | null;
  /** Lane colour index matching the commit graph. */
  colourIndex: number;
  /** Threads actually working in this worktree (empty => "无线程"). */
  threads: GitGraphThread[];
  /** Matching local ref metadata (upstream, ahead/behind, aheadOfDefault/behindDefault). */
  ref: GitGraphRef | null;
  /** Commits ahead/behind the default branch (null on the default branch or when unknown). */
  aheadOfDefault: number | null;
  behindDefault: number | null;
  /** Upstream tracking branch and ahead/behind counts (separate from default-branch distance). */
  upstream: string | null;
  upstreamAhead: number;
  upstreamBehind: number;
  /** Uncommitted changes in this worktree against its own HEAD (null when clean). */
  dirty: GitGraphDirtySummary | null;
  /** Last commit timestamp for this worktree's tip. */
  lastCommitAt: string | null;
}

export interface WorktreeListModel {
  /** Comparison base branch shown once in the header bar (not as a peer worktree row). */
  baseBranch: BaseBranchSummary | null;
  /** Live working directories (worktrees) of this repository. Branches without a worktree are excluded. */
  items: WorktreeListItem[];
}

export interface BuildWorktreeListInput {
  workingCopyId: string;
  repositoryRoot?: string | null | undefined;
  defaultBranch: string | null;
  refs: readonly GitGraphRef[];
  workingCopies: readonly GitGraphWorkingCopy[];
  oidToLane: ReadonlyMap<string, { lane: number; colourIndex: number }>;
  commitDateByOid?: ReadonlyMap<string, string> | undefined;
  detachedHeadLabel?: string | undefined;
}

function normalizePosix(raw: string): string {
  const replaced = raw.replace(/\\/g, '/');
  if (replaced === '/') return '/';
  return replaced.replace(/\/+$/, '');
}

function splitPathSegments(normalized: string): string[] {
  return normalized.split('/').filter(Boolean);
}

export function worktreeDirectoryName(raw: string): string {
  const norm = normalizePosix(raw);
  const segs = splitPathSegments(norm);
  return segs[segs.length - 1] ?? raw;
}

/**
 * Formats a worktree path relative to the repository root so linked sibling
 * worktrees read as `../repo.worktrees/name` and the main worktree reads as `.`.
 */
export function formatRelativeWorktreePath(
  path: string,
  repositoryRoot: string | null | undefined,
): string {
  if (!repositoryRoot) return worktreeDirectoryName(path);
  const normPath = normalizePosix(path);
  const normRoot = normalizePosix(repositoryRoot);
  if (normPath === normRoot) return '.';

  const pathAbs = normPath.startsWith('/');
  const rootAbs = normRoot.startsWith('/');
  const pathSegs = splitPathSegments(normPath);
  const rootSegs = splitPathSegments(normRoot);

  if (pathAbs !== rootAbs) return normPath;
  if (!pathAbs && pathSegs[0] !== rootSegs[0]) return normPath;

  let common = 0;
  const minLen = Math.min(pathSegs.length, rootSegs.length);
  while (common < minLen && pathSegs[common] === rootSegs[common]) {
    common += 1;
  }
  if (common === 0 && !pathAbs) return normPath;

  const up = rootSegs.length - common;
  const relParts: string[] = [];
  for (let i = 0; i < up; i += 1) relParts.push('..');
  for (let i = common; i < pathSegs.length; i += 1) relParts.push(pathSegs[i]!);
  return relParts.length > 0 ? relParts.join('/') : '.';
}

/**
 * Compact display string for commits ahead/behind the default branch.
 * Uses real minus (`−`, U+2212) and hides zero halves so figures stay scannable.
 */
export function formatDefaultBranchDistance(
  ahead: number | null,
  behind: number | null,
  formatNum: (n: number) => string = String,
): string | null {
  if (ahead === null && behind === null) return null;
  const a = ahead ?? 0;
  const b = behind ?? 0;
  if (a === 0 && b === 0) return '0';
  if (a > 0 && b > 0) return `+${formatNum(a)} / −${formatNum(b)}`;
  if (a > 0) return `+${formatNum(a)}`;
  return `−${formatNum(b)}`;
}

/**
 * Builds the worktree-first overview model:
 * - `baseBranch`: the repository's default branch shown once at the top as the
 *   comparison base (`基准分支 main`), rather than inserted as a fake worktree row.
 * - `items`: strictly the live working directories (worktrees), each led by its
 *   directory name and checked-out branch, with viewer's own worktree first.
 *   Branches without a worktree are excluded (they remain in the graph & branch picker).
 */
export function buildWorktreeList(input: BuildWorktreeListInput): WorktreeListModel {
  const {
    workingCopyId,
    repositoryRoot,
    defaultBranch,
    refs,
    workingCopies,
    oidToLane,
    commitDateByOid,
    detachedHeadLabel = 'Detached HEAD',
  } = input;

  const localRefByName = new Map<string, GitGraphRef>();
  let defaultRemoteRef: GitGraphRef | null = null;
  for (const ref of refs) {
    if (ref.kind === 'local') {
      localRefByName.set(ref.name, ref);
    } else if (ref.kind === 'remote' && ref.isDefault && !defaultRemoteRef) {
      defaultRemoteRef = ref;
    }
  }

  // Order worktrees: viewer's own working copy first, then server priority order
  // (running threads -> active threads -> remaining worktrees).
  const orderedWcs = [...workingCopies].sort((a, b) => {
    const aView = a.id === workingCopyId ? 1 : 0;
    const bView = b.id === workingCopyId ? 1 : 0;
    return bView - aView;
  });

  const items: WorktreeListItem[] = orderedWcs.map((wc, idx) => {
    const localRef = wc.branch ? localRefByName.get(wc.branch) ?? null : null;
    const tipOid = wc.head ?? localRef?.oid ?? null;
    const laneInfo = tipOid ? oidToLane.get(tipOid) : undefined;
    const relativePath = formatRelativeWorktreePath(wc.path, repositoryRoot);
    const isDefaultBranch = Boolean(defaultBranch && wc.branch === defaultBranch);
    const hasUpstream = Boolean(localRef?.upstream);

    return {
      key: `wc:${wc.id}`,
      workingCopyId: wc.id,
      directoryName: worktreeDirectoryName(wc.path),
      isMainWorktree: relativePath === '.',
      path: wc.path,
      relativePath,
      branch: wc.branch,
      branchLabel: wc.branch ?? (wc.head ? `${detachedHeadLabel} (${wc.head.slice(0, 7)})` : detachedHeadLabel),
      isDefaultBranch,
      isViewingThreadCopy: wc.id === workingCopyId,
      tipOid,
      colourIndex: laneInfo?.colourIndex ?? (idx % 6),
      threads: wc.threads,
      ref: localRef,
      aheadOfDefault: isDefaultBranch || !defaultBranch ? null : (localRef?.aheadOfDefault ?? null),
      behindDefault: isDefaultBranch || !defaultBranch ? null : (localRef?.behindDefault ?? null),
      upstream: localRef?.upstream ?? null,
      upstreamAhead: hasUpstream ? (localRef?.ahead ?? 0) : 0,
      upstreamBehind: hasUpstream ? (localRef?.behind ?? 0) : 0,
      dirty: wc.dirty,
      lastCommitAt: localRef?.committerDate ?? (tipOid ? commitDateByOid?.get(tipOid) ?? null : null),
    };
  });

  let baseBranch: BaseBranchSummary | null = null;
  if (defaultBranch) {
    const localDef = localRefByName.get(defaultBranch) ?? null;
    const ref = localDef ?? defaultRemoteRef;
    const tipOid = ref?.oid ?? null;
    const laneInfo = tipOid ? oidToLane.get(tipOid) : undefined;
    const hasWorktree = items.some(item => item.isDefaultBranch);
    const hasUpstream = Boolean(localDef?.upstream);
    baseBranch = {
      key: `base:${defaultBranch}`,
      name: defaultBranch,
      tipOid,
      colourIndex: laneInfo?.colourIndex ?? 0,
      upstream: localDef?.upstream ?? null,
      upstreamAhead: hasUpstream ? (localDef?.ahead ?? 0) : 0,
      upstreamBehind: hasUpstream ? (localDef?.behind ?? 0) : 0,
      hasWorktree,
      canCheckoutInViewer: Boolean(localDef) && !hasWorktree,
      ref,
    };
  }

  return { baseBranch, items };
}
