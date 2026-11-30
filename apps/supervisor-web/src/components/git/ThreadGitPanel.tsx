import type { ReactNode, RefObject } from 'react';
import { useCallback, useEffect, useId, useLayoutEffect, useMemo, useRef, useState } from 'react';
import { createPortal } from 'react-dom';
import {
  Check,
  ChevronDown,
  ChevronLeft,
  ChevronRight,
  ChevronUp,
  Columns2,
  Copy,
  ExternalLink,
  FileDiff,
  GitCompareArrows,
  History,
  Info,
  MapPin,
  RefreshCw,
  Rows3,
  Search,
  Settings,
  WrapText,
  X,
} from 'lucide-react';
import { CopyButton, ErrorMark, PathChip, formatShortTimestamp, useAppShellNav, useMenuKeyboard } from '@pockymoe/thread-ui';
import { formatNumber, translate, useI18n } from '@pockymoe/thread-ui/i18n';
import { ApiError, request } from '../../lib/api';
import { useDeviceResource } from '../../lib/useDeviceResource';
import { sourceRoot, type ResolvedGenerationSource, type SourceSettings } from './pr/api';
import {
  fetchCheckpoints,
  fetchThreadGitCommits,
  fetchThreadGitDiff,
  fetchThreadGitStatus,
  fetchThreadWorkingContext,
  forgetMissingWorkingCopy,
  gitWrite,
  type GitCommit,
  type GitCommits,
  type GitDiff,
  type GitDiffArea,
  type GitGraphCommit,
  type GitGraphWorkingCopy,
  type GitStatus,
  type ThreadWorkingContext,
  type TurnCheckpoint,
  type WorkingCopy,
} from '../../lib/gitApi';
import { gitText as gt } from '../../lib/gitI18n';
import { BranchPicker } from './BranchPicker';
import { CompareBasePicker, resolveDefaultCompareBase } from './CompareBasePicker';
import { CommitBox, GitSplitAction, useGitWrite } from './GitActions';
import {
  FileViewToggle,
  GroupedFileList,
  ReadOnlyFileList,
  readFileViewMode,
  saveFileViewMode,
  type FileViewMode,
  type FlatFileEntry,
} from './GitFileList';
import { GitGraph } from './GitGraph';
import { HorizontalScrollStrip } from './HorizontalScrollStrip';
import {
  buildWorkingCopyGroups,
  formatGenerationSourceLabel,
  formatGitRelative,
  formatTurnScopeLabel,
  groupWorkingTreeFiles,
  isMissingWorkingCopyError,
  type CommitMode,
  type GitChangeScope,
  type GitTopView,
  type GroupedFileEntry,
} from './gitModel';
import { parsePatch, type PatchFile } from './patch';
import { ReviewPatch } from './ReviewPatch';
import { TurnControls } from './TurnControls';
import { WorkingCopySelectors } from './WorkingCopySelectors';
import './thread-git.css';
import './git-diff.css';

export interface ThreadGitPanelProps {
  threadId: string;
  onAskAgent?: ((prompt: string) => void) | undefined;
  running?: boolean;
  canWrite?: boolean;
  initialTurnId?: string | undefined;
  onReviewQuote?: ((quote: import('@pockymoe/thread-ui').PromptQuote) => boolean) | undefined;
  onViewThread?: (() => void) | undefined;
  onOpenFile?: ((path: string) => void) | undefined;
  onOpenThread?: ((threadId: string) => void) | undefined;
  renderPullRequests?: ((props: { threadId: string; workingCopyId?: string; initialUrl?: string | undefined }) => ReactNode) | undefined;
  /** Open the PR view on this pull request (a thread link with `?pr=`). */
  initialPullRequest?: string | undefined;
  deviceId?: string | null | undefined;
  /** Existing thread updates invalidate the open panel; no polling is started. */
  refreshKey?: string | undefined;
  /** Hard timeout (ms) for Git read requests so an unsettled request never spins forever. */
  requestTimeoutMs?: number | undefined;
}

class GitRequestTimeoutError extends Error {
  constructor(message: string) {
    super(message);
    this.name = 'GitRequestTimeoutError';
  }
}

const DEFAULT_REQUEST_TIMEOUT_MS = 25_000;

interface DiffPreferences {
  split?: boolean;
  whitespace?: boolean;
  collapsed?: boolean;
  wrap?: boolean;
}

interface SelectedFileTarget {
  area: 'index' | 'worktree' | 'readonly';
  path: string;
}

const SOURCE_KEY = {
  created: 'workbench.gitSourceCreated',
  adopted: 'workbench.gitSourceAdopted',
  observed: 'workbench.gitSourceObserved',
  configured: 'workbench.gitSourceConfigured',
} as const;
const PAGE = 30;
// Dock width (thread-git.css container query) from which list sits beside diff.
const WIDE = 720;
const MENU_MARGIN = 8;

const baseName = (path: string) => path.replace(/[\\/]+$/, '').split(/[\\/]/).pop() || path;
const shortOid = (oid: string) => oid.slice(0, 7);

function RelativeTime({ value }: { value: string }) {
  return (
    <time dateTime={value} title={Number.isNaN(Date.parse(value)) ? undefined : formatShortTimestamp(value)}>
      {formatGitRelative(value)}
    </time>
  );
}

function readPreferences(): DiffPreferences {
  try {
    return JSON.parse(localStorage.getItem('pockymoe.git.diff') ?? '{}') as DiffPreferences;
  } catch {
    return {};
  }
}

function savePreferences(next: DiffPreferences) {
  try {
    localStorage.setItem('pockymoe.git.diff', JSON.stringify(next));
  } catch {
    /* Optional preference. */
  }
}

function useAnchoredMenu(
  open: boolean,
  align: 'left' | 'right',
  triggerRef: RefObject<HTMLButtonElement | null>,
  menuRef: RefObject<HTMLDivElement | null>,
  close: (restore?: boolean) => void,
) {
  const [pos, setPos] = useState<{ left: number; top: number } | null>(null);
  const place = useCallback(() => {
    const box = triggerRef.current?.getBoundingClientRect();
    if (!box) return null;
    const vw = window.visualViewport?.width ?? window.innerWidth;
    const vh = window.visualViewport?.height ?? window.innerHeight;
    const size = menuRef.current?.getBoundingClientRect();
    const width = size?.width ?? 240;
    const height = size?.height ?? 220;
    const rawLeft = align === 'left' ? box.left : box.right - width;
    const left = Math.max(MENU_MARGIN, Math.min(rawLeft, vw - width - MENU_MARGIN));
    let top = box.bottom + 4;
    if (top + height > vh - MENU_MARGIN && box.top - 4 - height >= MENU_MARGIN) {
      top = box.top - 4 - height;
    }
    return { left, top: Math.max(MENU_MARGIN, top) };
  }, [align, triggerRef, menuRef]);

  useMenuKeyboard(menuRef, open && pos !== null, close);

  useLayoutEffect(() => {
    if (!open) { setPos(null); return; }
    setPos(place());
  }, [open, place]);

  useEffect(() => {
    if (!open) return;
    const onPointerDown = (event: PointerEvent) => {
      const target = event.target as Node;
      if (!menuRef.current?.contains(target) && !triggerRef.current?.contains(target)) close(false);
    };
    const onReposition = () => setPos(place());
    document.addEventListener('pointerdown', onPointerDown);
    window.addEventListener('resize', onReposition);
    window.addEventListener('scroll', onReposition, true);
    return () => {
      document.removeEventListener('pointerdown', onPointerDown);
      window.removeEventListener('resize', onReposition);
      window.removeEventListener('scroll', onReposition, true);
    };
  }, [open, close, place, menuRef, triggerRef]);

  return pos;
}

/**
 * The thread's Git inspector, docked beside the conversation (or full-screen on
 * a phone). Two-line header (branch picker + HEAD + details/refresh, then one
 * context-aware split action), three top views (Changes / History / PR), scope
 * dropdown inside Changes, grouped Staged + Changes file list with adjacent
 * commit box, and a one-line sticky diff toolbar (docs/worktrees.md).
 */
export function ThreadGitPanel({
  threadId,
  deviceId,
  refreshKey,
  running = false,
  canWrite = false,
  initialTurnId,
  renderPullRequests,
  onReviewQuote,
  onViewThread,
  onOpenFile,
  onOpenThread,
  onAskAgent,
  initialPullRequest,
  requestTimeoutMs = DEFAULT_REQUEST_TIMEOUT_MS,
}: ThreadGitPanelProps) {
  useI18n();
  const shellNav = useAppShellNav();
  const detailsId = useId();
  const panelRef = useRef<HTMLDivElement>(null);
  const changesRef = useRef<HTMLDivElement>(null);
  const listRef = useRef<HTMLElement>(null);
  const diffRef = useRef<HTMLElement>(null);
  const commitTextareaRef = useRef<HTMLTextAreaElement>(null);
  const scopeTriggerRef = useRef<HTMLButtonElement>(null);
  const scopeMenuRef = useRef<HTMLDivElement>(null);
  const diffMenuTriggerRef = useRef<HTMLButtonElement>(null);
  const diffMenuRef = useRef<HTMLDivElement>(null);

  const [isWide, setIsWide] = useState(false);
  const [turns, setTurns] = useState<TurnCheckpoint[]>([]);
  const [preferences, setPreferences] = useState<DiffPreferences>(readPreferences);
  const [fileViewMode, setFileViewMode] = useState<FileViewMode>(readFileViewMode);
  const [findOpen, setFindOpen] = useState(false);
  const [scopeMenuOpen, setScopeMenuOpen] = useState(false);
  const [diffMenuOpen, setDiffMenuOpen] = useState(false);
  const [listCollapsed, setListCollapsed] = useState(false);
  const [listHeight, setListHeight] = useState(40);
  const [listResized, setListResized] = useState(false);
  const [branchPickerReq, setBranchPickerReq] = useState(0);

  const [context, setContext] = useState<ThreadWorkingContext | null>(null);
  const [selected, setSelected] = useState('');
  const [topView, setTopView] = useState<GitTopView>(
    initialTurnId ? 'changes' : initialPullRequest && renderPullRequests ? 'pr' : 'changes',
  );
  const [scope, setScope] = useState<GitChangeScope>(
    initialTurnId ? { kind: 'turn', turnId: initialTurnId } : { kind: 'uncommitted' },
  );
  const [customCompareBase, setCustomCompareBase] = useState<string | null>(null);
  const [commit, setCommit] = useState<(GitCommit & { parents?: string[] | undefined }) | null>(null);
  const [lastCommitOid, setLastCommitOid] = useState<string | null>(null);
  const [graphUnsupported, setGraphUnsupported] = useState(false);
  const [otherWcNotice, setOtherWcNotice] = useState<GitGraphWorkingCopy | null>(null);
  const graphWorkingCopiesRef = useRef<GitGraphWorkingCopy[]>([]);
  const [selectedFile, setSelectedFile] = useState<SelectedFileTarget | null>(null);
  const [opened, setOpened] = useState(false);
  const [detailsOpen, setDetailsOpen] = useState(false);

  const [commitMessage, setCommitMessage] = useState('');
  const [commitMode, setCommitMode] = useState<CommitMode>('commit');
  const [generating, setGenerating] = useState(false);
  const [generatedBy, setGeneratedBy] = useState<string | null>(null);

  const [status, setStatus] = useState<GitStatus | null>(null);
  const [diff, setDiff] = useState<GitDiff | null>(null);
  const [diffArea, setDiffArea] = useState<GitDiffArea>('worktree');
  const [commits, setCommits] = useState<GitCommits | null>(null);
  const [stagedStats, setStagedStats] = useState<Map<string, PatchFile>>(() => new Map());
  const [unstagedStats, setUnstagedStats] = useState<Map<string, PatchFile>>(() => new Map());
  const [readonlyScopeFiles, setReadonlyScopeFiles] = useState<{ key: string; files: PatchFile[] } | null>(null);

  const [offset, setOffset] = useState(0);
  const [contextLoading, setContextLoading] = useState(true);
  const [contentLoading, setContentLoading] = useState(false);
  const [diffRefreshing, setDiffRefreshing] = useState(false);
  const [error, setError] = useState<unknown>(null);
  const [revision, setRevision] = useState(0);
  const [dataRefreshToken, setDataRefreshToken] = useState(0);
  const [visible, setVisible] = useState(document.visibilityState !== 'hidden');
  const [dirtyCounts, setDirtyCounts] = useState<Map<string, number>>(() => new Map());
  const [lastSelectedAt, setLastSelectedAt] = useState<Map<string, number>>(() => new Map());
  const [runtimeMissingIds, setRuntimeMissingIds] = useState<Set<string>>(() => new Set());
  const [forgettingId, setForgettingId] = useState<string | null>(null);
  const [forgetUnsupported, setForgetUnsupported] = useState(false);
  const showFailure = useRef(true);
  const loadedScope = useRef('');
  const loadedStatusKey = useRef('');
  const statusRef = useRef<GitStatus | null>(null);
  statusRef.current = status;
  const returnFocus = useRef<string | null>(null);
  const contentLoadingRef = useRef(false);
  const hasContentRef = useRef(false);
  const pendingRefreshRef = useRef(false);
  const prevRefreshKeyRef = useRef(refreshKey);
  const loading = contextLoading || contentLoading;

  const refresh = useCallback(() => {
    showFailure.current = true;
    setRevision(value => value + 1);
  }, []);

  useEffect(() => {
    setGraphUnsupported(false);
    setOtherWcNotice(null);
    setLastCommitOid(null);
    setGeneratedBy(null);
    setDirtyCounts(new Map());
    setLastSelectedAt(new Map());
    setRuntimeMissingIds(new Set());
    setForgettingId(null);
    setForgetUnsupported(false);
  }, [threadId, deviceId]);

  const handleGraphUnsupported = useCallback(() => {
    setGraphUnsupported(true);
  }, []);

  const handleGraphWorkingCopies = useCallback((copies: GitGraphWorkingCopy[]) => {
    graphWorkingCopiesRef.current = copies;
    setDirtyCounts(prev => {
      let changed = false;
      const next = new Map(prev);
      for (const item of copies) {
        const count = item.dirty?.files ?? 0;
        if (next.get(item.id) !== count) {
          next.set(item.id, count);
          changed = true;
        }
      }
      return changed ? next : prev;
    });
  }, []);

  // Measure dock width to decide default line-wrap and narrow/wide interactions.
  useEffect(() => {
    const node = panelRef.current;
    if (!node || typeof ResizeObserver === 'undefined') return;
    const update = () => setIsWide(node.clientWidth >= WIDE);
    update();
    const observer = new ResizeObserver(update);
    observer.observe(node);
    return () => observer.disconnect();
  }, []);

  // Switch to the requested turn if "View in Git" is clicked while already open.
  const prevInitialTurn = useRef(initialTurnId);
  useEffect(() => {
    if (initialTurnId && initialTurnId !== prevInitialTurn.current) {
      prevInitialTurn.current = initialTurnId;
      setTopView('changes');
      setScope({ kind: 'turn', turnId: initialTurnId });
      setCommit(null);
      setSelectedFile(null);
      setOpened(false);
    }
  }, [initialTurnId]);

  useEffect(() => {
    const update = () => {
      const next = document.visibilityState !== 'hidden';
      setVisible(next);
      if (next) {
        showFailure.current = false;
        setRevision(value => value + 1);
      }
    };
    document.addEventListener('visibilitychange', update);
    return () => document.removeEventListener('visibilitychange', update);
  }, []);

  // Keep ref in sync so background `refreshKey` updates never abort an in-flight slow/large repo load.
  useEffect(() => {
    if (prevRefreshKeyRef.current === refreshKey) return;
    prevRefreshKeyRef.current = refreshKey;
    if (contentLoadingRef.current) {
      pendingRefreshRef.current = true;
      return;
    }
    setDataRefreshToken(value => value + 1);
  }, [refreshKey]);

  useEffect(() => {
    if (!visible) {
      setContextLoading(false);
      return;
    }
    const controller = new AbortController();
    let timedOut = false;
    const timer = requestTimeoutMs > 0
      ? window.setTimeout(() => {
        if (controller.signal.aborted) return;
        timedOut = true;
        controller.abort();
        setContextLoading(false);
        setError(new GitRequestTimeoutError(gt('loadTimedOut')));
      }, requestTimeoutMs)
      : null;
    setError(null);
    setContextLoading(true);
    void fetchThreadWorkingContext(threadId, deviceId, controller.signal).then(value => {
      if (timedOut || controller.signal.aborted) return;
      setContext(value);
      setRuntimeMissingIds(prev => {
        if (prev.size === 0) return prev;
        const next = new Set(prev);
        for (const copy of value.workingCopies) {
          if (copy.exists !== false) next.delete(copy.id);
        }
        return next;
      });
      setSelected(current => {
        if (current && value.workingCopies.some(copy => copy.id === current)) return current;
        const primary = value.primaryWorkingCopyId
          ? value.workingCopies.find(copy => copy.id === value.primaryWorkingCopyId && copy.exists !== false)
          : undefined;
        if (primary) return primary.id;
        return value.workingCopies.find(copy => copy.exists !== false)?.id
          ?? value.primaryWorkingCopyId
          ?? value.workingCopies[0]?.id
          ?? '';
      });
    }).catch(caught => {
      if (timedOut || controller.signal.aborted) return;
      if (!context || showFailure.current) {
        setError(caught);
      }
    }).finally(() => {
      if (timer !== null) window.clearTimeout(timer);
      if (!timedOut && !controller.signal.aborted) {
        setContextLoading(false);
      }
    });
    return () => {
      if (timer !== null) window.clearTimeout(timer);
      controller.abort();
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [threadId, deviceId, revision, refreshKey, visible, requestTimeoutMs]);

  const gitWriteState = useGitWrite(threadId, selected, deviceId, running, refresh);
  const { write, busy } = gitWriteState;

  useEffect(() => {
    const controller = new AbortController();
    void fetchCheckpoints(threadId, deviceId, controller.signal)
      .then(value => { setTurns(value.turns); })
      .catch(() => {});
    return () => controller.abort();
  }, [threadId, deviceId, refreshKey, revision]);

  // Keep turn scope pointing at an existing turn if turns load later.
  useEffect(() => {
    if (scope.kind === 'turn' && !scope.turnId && turns.length > 0) {
      setScope({ kind: 'turn', turnId: turns.at(-1)!.turnId });
    }
  }, [scope, turns]);

  const isUncommitted = topView === 'changes' && scope.kind === 'uncommitted';
  const showCommitBox = isUncommitted && canWrite;
  const sourceSettings = useDeviceResource<SourceSettings>(
    deviceId ?? null,
    'source-control/settings',
    () => request<SourceSettings>(`${sourceRoot(deviceId)}/source-control/settings`),
    { enabled: showCommitBox },
  );
  const generationSourceLabel = formatGenerationSourceLabel(sourceSettings.data?.generation);
  const activeReadonlyArea: GitDiffArea | null =
    topView === 'pr'
      ? null
      : topView === 'history'
        ? (commit ? 'commit' : null)
        : scope.kind === 'turn'
          ? 'turn'
          : scope.kind === 'compare'
            ? 'branch'
            : null;
  const readonlyBase = activeReadonlyArea === 'commit' ? commit?.oid ?? '' : scope.kind === 'compare' ? scope.base : '';
  const readonlyTurnId = scope.kind === 'turn' ? scope.turnId : '';
  const activeTurnCopy = activeReadonlyArea === 'turn'
    ? turns.find(item => item.turnId === readonlyTurnId)?.workingCopies.find(copy => copy.workingCopyId === selected)
    : undefined;
  const turnSnapshotUnavailable = Boolean(activeReadonlyArea === 'turn' && activeTurnCopy && !activeTurnCopy.available);
  const readonlyScopeKey = JSON.stringify([selected, activeReadonlyArea, activeReadonlyArea === 'turn' ? readonlyTurnId : readonlyBase]);

  const effectiveContext = useMemo<ThreadWorkingContext | null>(() => {
    if (!context) return null;
    if (runtimeMissingIds.size === 0) return context;
    return {
      ...context,
      workingCopies: context.workingCopies.map(copy => (
        runtimeMissingIds.has(copy.id) ? { ...copy, exists: false } : copy
      )),
    };
  }, [context, runtimeMissingIds]);

  const canForgetMissing = canWrite && !forgetUnsupported;
  const repoGroups = useMemo(
    () => buildWorkingCopyGroups(effectiveContext, {
      dirtyCounts,
      lastSelectedAt,
      includeMissing: canForgetMissing,
    }),
    [effectiveContext, dirtyCounts, lastSelectedAt, canForgetMissing],
  );

  const workingCopy = effectiveContext?.workingCopies.find(copy => copy.id === selected);
  const selectedCopyMissing = Boolean(workingCopy && workingCopy.exists === false);
  const contextReady = Boolean(effectiveContext);
  const activeRepo = useMemo(() => (
    repoGroups.find(group => group.copies.some(entry => entry.copy.id === selected))
      ?? repoGroups[0]
      ?? null
  ), [repoGroups, selected]);
  const activeEntry = useMemo(() => (
    activeRepo?.copies.find(entry => entry.copy.id === selected)
      ?? activeRepo?.existingCopies[0]
      ?? activeRepo?.copies[0]
      ?? null
  ), [activeRepo, selected]);
  const primaryExistingCopy = useMemo(() => (
    effectiveContext?.primaryWorkingCopyId
      ? effectiveContext.workingCopies.find(copy => copy.id === effectiveContext.primaryWorkingCopyId && copy.exists !== false) ?? null
      : null
  ), [effectiveContext]);

  const recordDirtyCount = useCallback((copyId: string, count: number) => {
    setDirtyCounts(prev => {
      if (prev.get(copyId) === count) return prev;
      const next = new Map(prev);
      next.set(copyId, count);
      return next;
    });
  }, []);

  useEffect(() => {
    const clearLoading = () => {
      contentLoadingRef.current = false;
      setContentLoading(false);
      setDiffRefreshing(false);
    };
    if (!visible || !contextReady || topView === 'pr') {
      clearLoading();
      return;
    }
    if (activeReadonlyArea === 'turn' && !readonlyTurnId) {
      clearLoading();
      return;
    }
    if (!selected || selectedCopyMissing) {
      clearLoading();
      return;
    }

    const controller = new AbortController();
    let timedOut = false;
    const timer = requestTimeoutMs > 0
      ? window.setTimeout(() => {
        if (controller.signal.aborted) return;
        timedOut = true;
        controller.abort();
        contentLoadingRef.current = false;
        setContentLoading(false);
        setDiffRefreshing(false);
        setError(new GitRequestTimeoutError(gt('loadTimedOut')));
      }, requestTimeoutMs)
      : null;

    const ignoreWs = preferences.whitespace ? { ignoreWhitespace: true } : {};
    const statusKey = JSON.stringify([
      threadId, deviceId ?? '', selected, revision, dataRefreshToken, topView, scope, commit?.oid ?? '', offset, graphUnsupported,
    ]);
    const diffOnlyChange = statusKey === loadedStatusKey.current && Boolean(statusRef.current);
    contentLoadingRef.current = true;
    setContentLoading(true);
    setDiffRefreshing(diffOnlyChange);
    setError(null);
    const requestKey = JSON.stringify([
      selected, topView, scope, commit?.oid ?? '', selectedFile?.area ?? '', selectedFile?.path ?? '', offset, preferences.whitespace, graphUnsupported,
    ]);
    const scopeChanged = requestKey !== loadedScope.current;
    if (scopeChanged) {
      if (!diffOnlyChange) {
        setDiff(null);
      }
      if (topView === 'history' && !commit && graphUnsupported) setCommits(null);
      showFailure.current = true;
    }
    loadedScope.current = requestKey;

    const run = async () => {
      if (topView === 'history' && !commit) {
        if (!graphUnsupported) {
          const nextStatus = await fetchThreadGitStatus(threadId, selected, deviceId, controller.signal);
          if (controller.signal.aborted) return;
          loadedStatusKey.current = statusKey;
          setStatus(nextStatus);
          recordDirtyCount(nextStatus.workingCopyId, nextStatus.files.length);
          return;
        }
        const [nextStatus, nextCommits] = await Promise.all([
          fetchThreadGitStatus(threadId, selected, deviceId, controller.signal),
          fetchThreadGitCommits(threadId, selected, offset, deviceId, controller.signal),
        ]);
        if (controller.signal.aborted) return;
        loadedStatusKey.current = statusKey;
        setStatus(nextStatus);
        recordDirtyCount(nextStatus.workingCopyId, nextStatus.files.length);
        setCommits(nextCommits);
        return;
      }

      if (isUncommitted) {
        const nextStatus = diffOnlyChange
          ? statusRef.current!
          : await fetchThreadGitStatus(threadId, selected, deviceId, controller.signal);
        if (controller.signal.aborted) return;
        if (!diffOnlyChange) {
          loadedStatusKey.current = statusKey;
          setStatus(nextStatus);
          recordDirtyCount(nextStatus.workingCopyId, nextStatus.files.length);
        }

        const nextStaged = nextStatus.files.filter(f => f.indexStatus !== ' ' && f.indexStatus !== '?');
        const nextUnstaged = nextStatus.files.filter(f => f.worktreeStatus !== ' ');

        // Clear selected file if it was staged/unstaged/discarded out of its group.
        let effectiveTarget = selectedFile;
        if (effectiveTarget) {
          const exists = effectiveTarget.area === 'index'
            ? nextStaged.some(f => f.path === effectiveTarget!.path)
            : nextUnstaged.some(f => f.path === effectiveTarget!.path);
          if (!exists) {
            effectiveTarget = null;
            setSelectedFile(null);
            setOpened(false);
          }
        }

        if (effectiveTarget) {
          const targetArea: GitDiffArea = effectiveTarget.area === 'index' ? 'index' : 'worktree';
          const singleDiff = await fetchThreadGitDiff(
            threadId,
            selected,
            { area: targetArea, path: effectiveTarget.path, ...ignoreWs },
            deviceId,
            controller.signal,
          );
          if (controller.signal.aborted) return;
          setDiff(singleDiff);
          setDiffArea(targetArea);
          return;
        }

        if (!nextStaged.length && !nextUnstaged.length) {
          setStagedStats(new Map());
          setUnstagedStats(new Map());
          setDiff({ workingCopyId: selected, area: 'worktree', patch: '', truncated: false });
          setDiffArea('worktree');
          return;
        }

        const [worktreeDiff, indexDiff] = await Promise.all([
          nextUnstaged.length > 0
            ? fetchThreadGitDiff(threadId, selected, { area: 'worktree', ...ignoreWs }, deviceId, controller.signal)
            : Promise.resolve(null),
          nextStaged.length > 0
            ? fetchThreadGitDiff(threadId, selected, { area: 'index', ...ignoreWs }, deviceId, controller.signal)
            : Promise.resolve(null),
        ]);
        if (controller.signal.aborted) return;

        setUnstagedStats(new Map(worktreeDiff ? parsePatch(worktreeDiff.patch).files.map(f => [f.path, f]) : []));
        setStagedStats(new Map(indexDiff ? parsePatch(indexDiff.patch).files.map(f => [f.path, f]) : []));
        if (worktreeDiff) {
          setDiff(worktreeDiff);
          setDiffArea('worktree');
        } else if (indexDiff) {
          setDiff(indexDiff);
          setDiffArea('index');
        }
        return;
      }

      if (activeReadonlyArea) {
        if (turnSnapshotUnavailable) {
          const nextStatus = diffOnlyChange
            ? statusRef.current!
            : await fetchThreadGitStatus(threadId, selected, deviceId, controller.signal);
          if (controller.signal.aborted) return;
          if (!diffOnlyChange) {
            loadedStatusKey.current = statusKey;
            setStatus(nextStatus);
            recordDirtyCount(nextStatus.workingCopyId, nextStatus.files.length);
          }
          setDiff(null);
          setDiffArea('turn');
          setReadonlyScopeFiles({ key: readonlyScopeKey, files: [] });
          return;
        }
        const diffInput = {
          area: activeReadonlyArea,
          ...ignoreWs,
          ...(activeReadonlyArea === 'turn' ? { turnId: readonlyTurnId } : {}),
          ...(selectedFile?.path ? { path: selectedFile.path } : {}),
          ...(activeReadonlyArea === 'branch' || activeReadonlyArea === 'commit' ? { base: readonlyBase } : {}),
        };
        if (diffOnlyChange) {
          const nextDiff = await fetchThreadGitDiff(threadId, selected, diffInput, deviceId, controller.signal);
          if (controller.signal.aborted) return;
          setDiff(nextDiff);
          setDiffArea(activeReadonlyArea);
          if (!selectedFile?.path) {
            setReadonlyScopeFiles({ key: readonlyScopeKey, files: parsePatch(nextDiff.patch).files });
          }
          return;
        }
        const [nextStatus, nextDiff] = await Promise.all([
          fetchThreadGitStatus(threadId, selected, deviceId, controller.signal),
          fetchThreadGitDiff(threadId, selected, diffInput, deviceId, controller.signal),
        ]);
        if (controller.signal.aborted) return;
        loadedStatusKey.current = statusKey;
        setStatus(nextStatus);
        recordDirtyCount(nextStatus.workingCopyId, nextStatus.files.length);
        setDiff(nextDiff);
        setDiffArea(activeReadonlyArea);
        if (!selectedFile?.path) {
          setReadonlyScopeFiles({ key: readonlyScopeKey, files: parsePatch(nextDiff.patch).files });
        }
      }
    };

    void run()
      .catch(caught => {
        if (timedOut || controller.signal.aborted) return;
        if (isMissingWorkingCopyError(caught)) {
          setRuntimeMissingIds(prev => {
            const next = new Set(prev);
            next.add(selected);
            return next;
          });
        }
        if (!hasContentRef.current || scopeChanged || showFailure.current) {
          setError(caught);
        }
      })
      .finally(() => {
        if (timer !== null) window.clearTimeout(timer);
        if (!timedOut && !controller.signal.aborted) {
          contentLoadingRef.current = false;
          setContentLoading(false);
          setDiffRefreshing(false);
          showFailure.current = false;
          if (pendingRefreshRef.current) {
            pendingRefreshRef.current = false;
            if (selected === effectiveContext?.primaryWorkingCopyId) {
              setDataRefreshToken(value => value + 1);
            }
          }
        }
      });

    return () => {
      if (timer !== null) window.clearTimeout(timer);
      controller.abort();
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [threadId, deviceId, selected, contextReady, selectedCopyMissing, revision, dataRefreshToken, topView, scope, commit, selectedFile, offset, visible, preferences.whitespace, turnSnapshotUnavailable, graphUnsupported, requestTimeoutMs]);

  const manyCopies = (effectiveContext?.workingCopies.length ?? 0) > 1;
  const latestObservation = effectiveContext?.observations.filter(item => !item.agentId).sort((a, b) => b.observedAt.localeCompare(a.observedAt))[0];
  const observedOutside = latestObservation && latestObservation.workingCopyId !== effectiveContext?.primaryWorkingCopyId ? latestObservation : undefined;
  const observedCopy = observedOutside && effectiveContext?.workingCopies.find(copy => copy.id === observedOutside.workingCopyId && copy.exists !== false);
  const unavailable = error instanceof ApiError && [403, 404, 501].includes(error.statusCode);
  const errorMessage = error instanceof GitRequestTimeoutError
    ? gt('loadTimedOut')
    : isMissingWorkingCopyError(error)
      ? gt('missingCopyTitle')
      : error instanceof ApiError && error.statusCode === 403
        ? translate('workbench.gitAccessUnavailable')
        : unavailable
          ? translate('workbench.gitUnavailable')
          : translate('workbench.gitLoadFailed');

  const togglePreference = (key: keyof DiffPreferences) => {
    setPreferences(current => {
      const currentValue = key === 'wrap' ? (current.wrap ?? !isWide) : Boolean(current[key]);
      const next = { ...current, [key]: !currentValue };
      savePreferences(next);
      return next;
    });
  };
  const effectiveWrap = preferences.wrap ?? !isWide;

  const resetFile = useCallback(() => { setSelectedFile(null); setOpened(false); }, []);
  const selectCopy = useCallback((id: string) => {
    if (id === selected) return;
    setLastSelectedAt(prev => {
      const next = new Map(prev);
      next.set(id, Date.now());
      return next;
    });
    setSelected(id);
    setScope({ kind: 'uncommitted' });
    setCustomCompareBase(null);
    loadedStatusKey.current = '';
    statusRef.current = null;
    setStatus(null);
    setDiff(null);
    setCommits(null);
    setStagedStats(new Map());
    setUnstagedStats(new Map());
    setReadonlyScopeFiles(null);
    setCommit(null);
    setLastCommitOid(null);
    setOtherWcNotice(null);
    setGeneratedBy(null);
    setError(null);
    setOffset(0);
    resetFile();
    showFailure.current = true;
  }, [selected, resetFile]);
  const handleForgetMissing = useCallback(async (targetId: string) => {
    if (forgettingId) return;
    setForgettingId(targetId);
    try {
      await forgetMissingWorkingCopy(threadId, targetId, deviceId);
      setRuntimeMissingIds(prev => {
        if (!prev.has(targetId)) return prev;
        const next = new Set(prev);
        next.delete(targetId);
        return next;
      });
      setContext(prev => {
        if (!prev) return prev;
        const remaining = prev.workingCopies.filter(copy => copy.id !== targetId);
        return {
          ...prev,
          workingCopies: remaining,
          observations: prev.observations.filter(item => item.workingCopyId !== targetId),
        };
      });
      if (targetId === selected) {
        const fallback = primaryExistingCopy?.id
          ?? effectiveContext?.workingCopies.find(copy => copy.id !== targetId && copy.exists !== false)?.id
          ?? '';
        if (fallback) selectCopy(fallback);
        else setSelected('');
      }
      refresh();
    } catch (caught) {
      if (
        caught instanceof ApiError
        && (caught.statusCode === 404 || caught.statusCode === 501 || (caught.statusCode === 400 && /unknown git action/i.test(caught.message)))
      ) {
        setForgetUnsupported(true);
      } else {
        setError(caught);
      }
    } finally {
      setForgettingId(null);
    }
  }, [forgettingId, threadId, deviceId, selected, primaryExistingCopy, effectiveContext, selectCopy, refresh]);
  const selectTopView = (next: GitTopView) => { setTopView(next); setCommit(null); setOtherWcNotice(null); resetFile(); };
  const selectScope = (next: GitChangeScope) => { setTopView('changes'); setScope(next); setCommit(null); setOtherWcNotice(null); resetFile(); };
  const openCommit = useCallback((next: GitCommit & { parents?: string[] | undefined }) => {
    setCommit(next);
    setLastCommitOid(next.oid);
    setOtherWcNotice(null);
    resetFile();
  }, [resetFile]);
  const openGraphCommit = useCallback((next: GitGraphCommit) => {
    openCommit({ oid: next.oid, subject: next.subject, author: next.author, authoredAt: next.authoredAt, parents: next.parents });
  }, [openCommit]);
  const handleOpenGraphChanges = useCallback((targetWcId: string) => {
    const owned = effectiveContext?.workingCopies.some(copy => copy.id === targetWcId && copy.exists !== false) ?? false;
    if (owned || targetWcId === selected) {
      if (targetWcId !== selected) selectCopy(targetWcId);
      else {
        setScope({ kind: 'uncommitted' });
        setCommit(null);
        setOtherWcNotice(null);
        resetFile();
      }
      setTopView('changes');
      return;
    }
    const found = graphWorkingCopiesRef.current.find(copy => copy.id === targetWcId);
    if (found) setOtherWcNotice(found);
  }, [effectiveContext?.workingCopies, selected, selectCopy, resetFile]);

  const grouped = useMemo(
    () => groupWorkingTreeFiles(status, stagedStats, unstagedStats),
    [status, stagedStats, unstagedStats],
  );
  const knownReadonly = readonlyScopeFiles?.key === readonlyScopeKey ? readonlyScopeFiles.files : null;
  const readonlyFiles: FlatFileEntry[] = useMemo(() => (knownReadonly ?? []).map(file => ({
    key: `readonly:${file.path}`,
    path: file.path,
    area: 'readonly' as const,
    change: file.created ? 'added' : file.removed ? 'deleted' : file.oldPath ? 'renamed' : 'modified',
    originalPath: file.oldPath,
    stat: file,
  })), [knownReadonly]);

  const flatNavigationList: { area: 'index' | 'worktree' | 'readonly'; path: string; change: string; originalPath?: string | undefined; stat?: PatchFile | undefined }[] = useMemo(() => {
    if (isUncommitted) {
      return [...grouped.staged, ...grouped.unstaged];
    }
    return readonlyFiles;
  }, [isUncommitted, grouped.staged, grouped.unstaged, readonlyFiles]);

  const fileCount = isUncommitted ? grouped.totalUnique : readonlyFiles.length;
  const listReady = isUncommitted ? Boolean(status) : Boolean(knownReadonly);
  const parsed = useMemo(() => diff ? parsePatch(diff.patch) : null, [diff]);
  hasContentRef.current = topView === 'history' && !commit
    ? Boolean(status) && (!graphUnsupported || Boolean(commits))
    : Boolean(listReady || diff);

  const scopeTotals = useMemo(() => {
    const source = isUncommitted
      ? [...stagedStats.values(), ...unstagedStats.values()]
      : (knownReadonly ?? []);
    return source.reduce(
      (sum, file) => ({ additions: sum.additions + file.additions, deletions: sum.deletions + file.deletions }),
      { additions: 0, deletions: 0 },
    );
  }, [isUncommitted, stagedStats, unstagedStats, knownReadonly]);

  const currentIdx = selectedFile
    ? flatNavigationList.findIndex(item => item.path === selectedFile.path && item.area === selectedFile.area)
    : -1;
  const activeFileEntry = currentIdx >= 0 ? flatNavigationList[currentIdx] : null;
  const activeFileStat = activeFileEntry?.stat
    ?? (selectedFile && parsed?.files.length === 1 ? parsed.files[0] : undefined);
  const activeOldPath = activeFileEntry?.originalPath
    ?? (selectedFile && parsed?.files.length === 1 ? parsed.files[0]?.oldPath : undefined);
  const handleFileViewModeChange = (next: FileViewMode) => {
    setFileViewMode(next);
    saveFileViewMode(next);
  };

  const chooseUncommitted = (entry: GroupedFileEntry) => {
    setSelectedFile({ area: entry.area, path: entry.path });
    setOpened(true);
  };
  const chooseReadonly = (filePath: string) => {
    setSelectedFile(filePath ? { area: 'readonly', path: filePath } : null);
    setOpened(Boolean(filePath));
  };
  const chooseFromPatch = (filePath: string) => {
    if (!filePath) { resetFile(); return; }
    if (isUncommitted) {
      setSelectedFile({ area: diffArea === 'index' ? 'index' : 'worktree', path: filePath });
    } else {
      setSelectedFile({ area: 'readonly', path: filePath });
    }
    setOpened(true);
  };
  const backToFiles = () => {
    returnFocus.current = selectedFile ? `${selectedFile.area}:${selectedFile.path}` : null;
    resetFile();
  };

  useLayoutEffect(() => {
    const narrow = (panelRef.current?.clientWidth ?? 0) < WIDE;
    if (!narrow) { returnFocus.current = null; return; }
    if (opened) {
      diffRef.current?.scrollTo?.({ top: 0 });
      if (changesRef.current?.contains(document.activeElement)) {
        diffRef.current?.querySelector<HTMLElement>('.thread-git-back')?.focus();
      }
    } else if (returnFocus.current) {
      Array.from(listRef.current?.querySelectorAll<HTMLElement>('[data-file-key]') ?? [])
        .find(el => el.dataset.fileKey === returnFocus.current)?.focus();
      returnFocus.current = null;
    }
  }, [opened, selectedFile]);

  // Write action callbacks
  const handleCheckout = async (branchName: string, remote: boolean) => {
    const target = remote ? branchName.replace(/^[^/]+\//, '') : branchName;
    const ok = await write('git/checkout', { branch: target }).catch(() => null);
    if (ok) gitWriteState.setFeedback(gt('doneBranch', { name: target }));
  };

  const handleCreateBranch = async (name: string) => {
    const created = await write('git/branchCreate', { name }).catch(() => null);
    if (!created) return;
    const switched = await write('git/checkout', { branch: name }).catch(() => null);
    if (switched) gitWriteState.setFeedback(gt('doneBranch', { name }));
  };

  const handleRunSync = async () => {
    try {
      const pulled = await write('git/pull', { mode: 'ffOnly' }, { silent: true });
      if (!pulled) return;
    } catch (caught) {
      const msg = caught instanceof Error ? caught.message : String(caught);
      gitWriteState.setFailed(new Error(`${gt('reasonSyncPullFailed')}\n${msg}`));
      return;
    }
    const pushed = await write('git/push', {}).catch(() => null);
    if (pushed) gitWriteState.setFeedback(gt('doneSync'));
  };

  const handleFocusCommit = () => {
    setTopView('changes');
    setScope({ kind: 'uncommitted' });
    setCommit(null);
    setOpened(false);
    setListCollapsed(false);
    queueMicrotask(() => {
      commitTextareaRef.current?.focus();
    });
  };

  const handleCommitMessageChange = (next: string) => {
    setCommitMessage(next);
    if (!next.trim()) setGeneratedBy(null);
  };

  const handleGenerateMessage = async () => {
    if (generating || !selected) return;
    setGenerating(true);
    gitWriteState.clearError();
    try {
      const res = await gitWrite<{ message?: string; source?: ResolvedGenerationSource }>(
        threadId,
        'git/commitMessage',
        { workingCopyId: selected, all: grouped.staged.length === 0 },
        deviceId,
      );
      if (res?.message) {
        setCommitMessage(res.message);
        const used = formatGenerationSourceLabel(sourceSettings.data?.generation, res.source)
          || generationSourceLabel
          || gt('autoSourceFallback');
        setGeneratedBy(used);
      }
    } catch (caught) {
      gitWriteState.setFailed(caught);
    } finally {
      setGenerating(false);
    }
  };

  const handleCommit = async (overrideMode?: CommitMode) => {
    const activeMode = overrideMode ?? commitMode;
    const trimmed = commitMessage.trim();
    if (!trimmed) return;
    const all = grouped.staged.length === 0 && activeMode !== 'amend';
    const committed = await write('git/commit', { message: trimmed, amend: activeMode === 'amend', all }).catch(() => null);
    if (!committed) return;
    setCommitMessage('');
    setGeneratedBy(null);
    if (activeMode === 'commitAndPush') {
      const pushed = await write('git/push', status?.upstream ? {} : { setUpstream: true }).catch(() => null);
      if (pushed) gitWriteState.setFeedback(gt('doneCommitPush'));
      return;
    }
    gitWriteState.setFeedback(gt('doneCommit'));
  };

  // Drag resize for narrow file list height.
  const startResize = (event: React.PointerEvent<HTMLDivElement>) => {
    const container = changesRef.current;
    if (!container) return;
    event.preventDefault();
    const startY = event.clientY;
    const startPct = listHeight;
    const totalHeight = Math.max(200, container.getBoundingClientRect().height);
    const onMove = (moveEvent: PointerEvent) => {
      const deltaPct = ((moveEvent.clientY - startY) / totalHeight) * 100;
      setListResized(true);
      setListHeight(Math.round(Math.max(20, Math.min(70, startPct + deltaPct))));
    };
    const onUp = () => {
      window.removeEventListener('pointermove', onMove);
      window.removeEventListener('pointerup', onUp);
    };
    window.addEventListener('pointermove', onMove);
    window.addEventListener('pointerup', onUp);
  };

  // Scope menu portal positioning
  const closeScopeMenu = useCallback((restore = false) => {
    setScopeMenuOpen(false);
    if (restore) scopeTriggerRef.current?.focus();
  }, []);
  const scopeMenuPos = useAnchoredMenu(scopeMenuOpen, 'left', scopeTriggerRef, scopeMenuRef, closeScopeMenu);

  // Diff settings menu portal positioning
  const closeDiffMenu = useCallback((restore = false) => {
    setDiffMenuOpen(false);
    if (restore) diffMenuTriggerRef.current?.focus();
  }, []);
  const diffMenuPos = useAnchoredMenu(diffMenuOpen, 'right', diffMenuTriggerRef, diffMenuRef, closeDiffMenu);

  const turnsNewestFirst = useMemo(() => [...turns].reverse(), [turns]);
  const latestTurnId = turns.at(-1)?.turnId ?? '';

  const activeScopeSummary = useMemo(() => {
    if (scope.kind === 'uncommitted') {
      return {
        label: gt('scopeUncommitted'),
        meta: status && status.files.length > 0 ? formatNumber(status.files.length) : null,
      };
    }
    if (scope.kind === 'compare') {
      return { label: gt('scopeCompare', { base: scope.base }), meta: null };
    }
    const turn = turns.find(item => item.turnId === scope.turnId);
    if (!turn) return { label: gt('turn'), meta: null };
    const formatted = formatTurnScopeLabel(turn, selected, turn.turnId === latestTurnId);
    return { label: formatted.primary, meta: formatted.meta };
  }, [scope, status, turns, selected, latestTurnId]);

  const scopeEmpty = isUncommitted
    ? gt('clean')
    : scope.kind === 'compare'
      ? gt('noDifference', { base: scope.base })
      : gt('noFiles');

  const showChangesWorkspace = (topView === 'changes') || (topView === 'history' && Boolean(commit));
  const graphRefreshKey = `${refreshKey ?? ''}:${revision}`;
  const activeHead = status?.head ?? workingCopy?.head ?? null;
  const activeBranch = status?.branch ?? workingCopy?.branch ?? null;
  const defaultCompareBase = resolveDefaultCompareBase({
    defaultBranch: workingCopy?.defaultBranch,
    currentBranch: activeBranch,
    upstream: status?.upstream,
  });
  const canPushCommit = Boolean(workingCopy && status?.branch && (!status.upstream || (status.behind ?? 0) === 0));
  const pushCommitDisabledReason = !workingCopy
    ? gt('reasonNoRepo')
    : !status?.branch
      ? gt('reasonDetached')
      : (status.upstream && (status.behind ?? 0) > 0)
        ? gt('reasonBehind')
        : undefined;

  return (
    <div
      ref={panelRef}
      className="thread-git-panel"
      data-testid="thread-git"
      data-opened={opened || undefined}
      data-list-collapsed={listCollapsed || undefined}
    >
      {/* Header line 1: explicit Repository & Working directory selectors, branch picker, short HEAD + copy, details & refresh. */}
      {(workingCopy || !!error) && (
        <div className="thread-git-where">
          <div className="thread-git-where-main">
            {activeRepo && activeEntry ? (
              <WorkingCopySelectors
                groups={repoGroups}
                activeRepo={activeRepo}
                activeEntry={activeEntry}
                canForgetMissing={canForgetMissing}
                forgettingId={forgettingId}
                onSelectCopy={selectCopy}
                onForgetMissing={canForgetMissing ? (copyId => { void handleForgetMissing(copyId); }) : undefined}
              />
            ) : null}

            {workingCopy && !selectedCopyMissing ? (
              <div className="thread-git-ref-group">
                <BranchPicker
                  threadId={threadId}
                  workingCopyId={selected}
                  deviceId={deviceId}
                  branch={activeBranch}
                  canWrite={canWrite}
                  busy={busy}
                  openRequest={branchPickerReq}
                  onCheckout={handleCheckout}
                  onCreateBranch={handleCreateBranch}
                />

                {activeHead ? (
                  <span className="thread-git-head" title={activeHead}>
                    <code>{shortOid(activeHead)}</code>
                    <CopyButton value={activeHead} label={gt('copyHead')} />
                  </span>
                ) : null}
              </div>
            ) : null}
          </div>

          <span className="thread-git-where-end">
            {error ? (
              <ErrorMark
                message={errorMessage}
                detail={error instanceof Error ? error.message : undefined}
                kind={unavailable ? 'unavailable' : 'error'}
                onRetry={refresh}
              />
            ) : null}
            {workingCopy ? (
              <button
                type="button"
                className="thread-git-icon"
                aria-expanded={detailsOpen}
                aria-controls={detailsId}
                onClick={() => setDetailsOpen(value => !value)}
                aria-label={gt('details')}
                title={gt('details')}
              >
                <Info aria-hidden="true" />
              </button>
            ) : null}
            <button
              type="button"
              className="thread-git-icon"
              onClick={refresh}
              disabled={loading}
              aria-label={translate('workbench.gitRefresh')}
              title={translate('workbench.gitRefresh')}
            >
              <RefreshCw aria-hidden="true" className={loading ? 'request-spin' : ''} />
            </button>
          </span>
        </div>
      )}

      {/* Header line 2: one context-aware split action button + full actions menu. */}
      {canWrite && ((workingCopy && !selectedCopyMissing) || (!loading && !error && effectiveContext && !effectiveContext.workingCopies.length)) ? (
        <GitSplitAction
          hasRepository={Boolean(workingCopy && !selectedCopyMissing)}
          status={status}
          commitMessage={commitMessage}
          gitWriteState={gitWriteState}
          spinner={<RefreshCw size={14} className="request-spin" aria-hidden="true" />}
          onFocusCommit={handleFocusCommit}
          onCommitNow={() => handleCommit()}
          onOpenNewBranch={() => setBranchPickerReq(value => value + 1)}
          onRunSync={handleRunSync}
        />
      ) : null}

      <span role="status" className="thread-git-sr">{loading && workingCopy ? translate('workbench.gitLoading') : ''}</span>

      {workingCopy && detailsOpen && (
        <dl className="thread-git-details" id={detailsId} aria-label={gt('details')}>
          {activeRepo ? (
            <>
              <dt>{gt('repoLabel')}</dt>
              <dd>{activeRepo.name}</dd>
            </>
          ) : null}
          <dt>{gt('path')}</dt>
          <dd><PathChip path={workingCopy.path} label={translate('workbench.gitCopyAbsolutePath')} /></dd>
          {(manyCopies || workingCopy.source !== 'configured') && (
            <>
              <dt>{gt('kind')}</dt>
              <dd className="thread-git-tags">
                {manyCopies && (
                  <span className="thread-git-tag" data-primary={workingCopy.id === effectiveContext?.primaryWorkingCopyId || undefined}>
                    {workingCopy.id === effectiveContext?.primaryWorkingCopyId ? translate('workbench.gitPrimary') : translate('workbench.gitViewing')}
                  </span>
                )}
                {workingCopy.source !== 'configured' && (
                  <span className="thread-git-tag">{translate(SOURCE_KEY[workingCopy.source] ?? 'workbench.gitSourceConfigured')}</span>
                )}
              </dd>
            </>
          )}
          {observedOutside && (
            <>
              <dt>{gt('recent')}</dt>
              <dd className="thread-git-recent-where">
                <PathChip path={observedOutside.cwd} label={translate('workbench.gitCopyAbsolutePath')} />
                <time dateTime={observedOutside.observedAt}>{formatShortTimestamp(observedOutside.observedAt)}</time>
              </dd>
            </>
          )}
          {manyCopies && <dd className="thread-git-hint">{translate('workbench.gitViewOnly')}</dd>}
        </dl>
      )}

      {workingCopy && observedOutside && (
        <div className="thread-git-recent" role="note">
          <MapPin aria-hidden="true" />
          <span className="thread-git-recent-text">
            {observedCopy
              ? observedCopy.id === selected
                ? gt('recentHere')
                : gt('recentIn', { name: copyName(observedCopy) })
              : gt('recentElsewhere')}
          </span>
          <RelativeTime value={observedOutside.observedAt} />
          {observedCopy && observedCopy.id !== selected && (
            <button type="button" className="thread-git-link" onClick={() => selectCopy(observedCopy.id)} aria-label={gt('viewObservedLabel')}>
              {gt('viewObserved')}
            </button>
          )}
        </div>
      )}

      {!context?.workingCopies.length && !loading && !error && (
        <p className="thread-git-empty is-page">{translate('workbench.gitNoRepository')}</p>
      )}
      {!workingCopy && loading && (
        <p className="thread-git-empty is-page" aria-hidden="true">{translate('workbench.gitLoading')}</p>
      )}

      {workingCopy && (
        <>
          {/* Three top-level views: Changes · History · (PR) */}
          <div className="thread-git-nav-bar">
            <HorizontalScrollStrip
              size="compact"
              className="thread-git-views-strip"
              trackClassName="product-segmented is-compact thread-git-top-views"
              role="group"
              ariaLabel={translate('workbench.gitScope')}
              watchDeps={[Boolean(renderPullRequests), status?.files.length ?? 0]}
            >
              <button
                type="button"
                className="product-segment"
                aria-pressed={topView === 'changes'}
                onClick={() => selectTopView('changes')}
              >
                <span>{gt('changesView')}</span>
                {status && status.files.length > 0 ? (
                  <span className="thread-git-view-count">{formatNumber(status.files.length)}</span>
                ) : null}
              </button>
              <button
                type="button"
                className="product-segment"
                aria-pressed={topView === 'history'}
                onClick={() => selectTopView('history')}
              >
                <span>{gt('historyView')}</span>
              </button>
              {renderPullRequests ? (
                <button
                  type="button"
                  className="product-segment"
                  aria-pressed={topView === 'pr'}
                  onClick={() => selectTopView('pr')}
                >
                  <span>{gt('prView')}</span>
                </button>
              ) : null}
            </HorizontalScrollStrip>

            {topView === 'changes' ? (
              <button
                ref={scopeTriggerRef}
                type="button"
                className="thread-git-scope-trigger"
                aria-label={gt('scopeLabel')}
                aria-haspopup="menu"
                aria-expanded={scopeMenuOpen}
                onClick={() => setScopeMenuOpen(value => !value)}
                onKeyDown={event => {
                  if (!scopeMenuOpen && (event.key === 'ArrowDown' || event.key === 'ArrowUp')) {
                    event.preventDefault();
                    setScopeMenuOpen(true);
                  }
                }}
              >
                <span className="thread-git-scope-trigger-label">{activeScopeSummary.label}</span>
                {activeScopeSummary.meta ? <span className="thread-git-scope-trigger-meta">{activeScopeSummary.meta}</span> : null}
                <ChevronDown size={13} aria-hidden="true" className="thread-git-scope-caret" />
              </button>
            ) : null}
          </div>

          {scopeMenuOpen && scopeMenuPos && createPortal(
            <div
              ref={scopeMenuRef}
              className="managed-menu thread-git-scope-menu"
              role="menu"
              aria-label={gt('scopeLabel')}
              data-theme-effective={document.documentElement.dataset.themeEffective}
              style={scopeMenuPos}
            >
              <div className="managed-menu-row" role="none">
                <button
                  type="button"
                  role="menuitemradio"
                  aria-checked={scope.kind === 'uncommitted'}
                  onClick={() => { closeScopeMenu(true); selectScope({ kind: 'uncommitted' }); }}
                >
                  <span className="managed-menu-label">{gt('scopeUncommitted')}</span>
                  {status && status.files.length > 0 ? (
                    <span className="managed-menu-detail">{formatNumber(status.files.length)}</span>
                  ) : null}
                  {scope.kind === 'uncommitted' ? <Check className="managed-menu-check" aria-hidden="true" /> : null}
                </button>
              </div>

              {turnsNewestFirst.map((turn, idx) => {
                const info = formatTurnScopeLabel(turn, selected, turn.turnId === latestTurnId);
                const active = scope.kind === 'turn' && scope.turnId === turn.turnId;
                return (
                  <div key={turn.turnId} className="managed-menu-row" role="none" data-separated={idx === 0 || undefined}>
                    {idx === 0 ? <span role="separator" className="sr-only" /> : null}
                    <button
                      type="button"
                      role="menuitemradio"
                      aria-checked={active}
                      onClick={() => { closeScopeMenu(true); selectScope({ kind: 'turn', turnId: turn.turnId }); }}
                    >
                      <span className="managed-menu-icon" aria-hidden="true"><History size={13} /></span>
                      <span className="managed-menu-label">{info.primary}</span>
                      <span className="managed-menu-detail">{info.meta}</span>
                      {info.available && (info.additions > 0 || info.deletions > 0) ? (
                        <span className="thread-git-stat">
                          {info.additions > 0 ? <ins>+{formatNumber(info.additions)}</ins> : null}
                          {info.deletions > 0 ? <del>−{formatNumber(info.deletions)}</del> : null}
                        </span>
                      ) : null}
                      {active ? <Check className="managed-menu-check" aria-hidden="true" /> : null}
                    </button>
                  </div>
                );
              })}

              <div className="managed-menu-row" role="none" data-separated="true">
                <span role="separator" className="sr-only" />
                <button
                  type="button"
                  role="menuitemradio"
                  aria-checked={scope.kind === 'compare'}
                  onClick={() => {
                    closeScopeMenu(true);
                    selectScope({ kind: 'compare', base: customCompareBase || defaultCompareBase });
                  }}
                >
                  <span className="managed-menu-icon" aria-hidden="true"><GitCompareArrows size={13} /></span>
                  <span className="managed-menu-label">
                    {scope.kind === 'compare' ? gt('scopeCompare', { base: scope.base }) : gt('scopeCompareOption')}
                  </span>
                  {scope.kind === 'compare' ? <Check className="managed-menu-check" aria-hidden="true" /> : null}
                </button>
              </div>
            </div>,
            document.body,
          )}

          {topView === 'changes' && scope.kind === 'turn' && (
            <TurnControls
              turns={turns}
              turnId={scope.turnId}
              workingCopyId={selected}
              threadId={threadId}
              deviceId={deviceId}
              write={write}
              canWrite={canWrite}
              busy={busy || running}
            />
          )}

          {topView === 'changes' && scope.kind === 'compare' && (
            <CompareBasePicker
              threadId={threadId}
              workingCopyId={selected}
              deviceId={deviceId}
              base={scope.base}
              currentBranch={activeBranch}
              defaultBranch={workingCopy?.defaultBranch}
              upstream={status?.upstream}
              onResolveDefaultBase={!customCompareBase ? (resolved => {
                setScope(current => (current.kind === 'compare' && current.base !== resolved ? { kind: 'compare', base: resolved } : current));
              }) : undefined}
              onSelectBase={nextBase => {
                setCustomCompareBase(nextBase);
                setScope({ kind: 'compare', base: nextBase });
                resetFile();
              }}
            />
          )}

          <div className="thread-git-body">
            {selectedCopyMissing ? (
              <div className="thread-git-error-state" role="alert" data-testid="git-missing-state">
                <strong>{gt('missingCopyTitle')}</strong>
                <PathChip path={workingCopy.path} label={translate('workbench.gitCopyAbsolutePath')} />
                <p className="thread-git-error-detail">{gt('missingCopyHint')}</p>
                <div className="thread-git-error-actions">
                  {canForgetMissing ? (
                    <button
                      type="button"
                      className="thread-git-button"
                      disabled={forgettingId === workingCopy.id}
                      onClick={() => { void handleForgetMissing(workingCopy.id); }}
                    >
                      {gt('removeMissing')}
                    </button>
                  ) : null}
                  {primaryExistingCopy && primaryExistingCopy.id !== workingCopy.id ? (
                    <button
                      type="button"
                      className="thread-git-button"
                      onClick={() => selectCopy(primaryExistingCopy.id)}
                    >
                      {gt('backToPrimaryDir')}
                    </button>
                  ) : null}
                  <button type="button" className="thread-git-button" onClick={refresh}>
                    {gt('retry')}
                  </button>
                </div>
              </div>
            ) : (
            <>
            {topView === 'history' && !graphUnsupported && (
              <section
                className="thread-git-history is-graph"
                data-covered={Boolean(commit) || undefined}
                aria-hidden={Boolean(commit) || undefined}
                inert={Boolean(commit) || undefined}
                aria-label={translate('workbench.gitCommits')}
              >
                {otherWcNotice && (
                  <div className="thread-git-other-wc" role="status">
                    <span className="thread-git-other-wc-text">
                      {otherWcNotice.threads[0]
                        ? gt('otherWorkingCopyWithThread', {
                          name: otherWcNotice.branch ?? baseName(otherWcNotice.path),
                          thread: otherWcNotice.threads[0].title,
                        })
                        : gt('otherWorkingCopyNote', {
                          name: otherWcNotice.branch ?? baseName(otherWcNotice.path),
                        })}
                    </span>
                    {otherWcNotice.threads[0] && onOpenThread ? (
                      <button
                        type="button"
                        className="thread-git-link"
                        onClick={() => onOpenThread(otherWcNotice.threads[0]!.id)}
                      >
                        {gt('openThread')}
                      </button>
                    ) : null}
                    <button
                      type="button"
                      className="thread-git-icon"
                      aria-label={gt('closeNotice')}
                      title={gt('closeNotice')}
                      onClick={() => setOtherWcNotice(null)}
                    >
                      <X aria-hidden="true" />
                    </button>
                  </div>
                )}
                <GitGraph
                  threadId={threadId}
                  workingCopyId={selected}
                  deviceId={deviceId}
                  refreshKey={graphRefreshKey}
                  selectedOid={commit?.oid ?? lastCommitOid}
                  onSelectCommit={openGraphCommit}
                  onOpenChanges={handleOpenGraphChanges}
                  onOpenThread={onOpenThread}
                  onWorkingCopiesChange={handleGraphWorkingCopies}
                  onUnsupported={handleGraphUnsupported}
                />
              </section>
            )}

            {topView === 'history' && commit && (
              <div className="thread-git-bar thread-git-commit-bar">
                <button
                  type="button"
                  className="thread-git-icon"
                  onClick={() => { setCommit(null); resetFile(); }}
                  aria-label={gt('backToCommits')}
                  title={gt('backToCommits')}
                >
                  <ChevronLeft aria-hidden="true" />
                </button>
                <span className="thread-git-head">
                  <code>{shortOid(commit.oid)}</code>
                  <CopyButton value={commit.oid} label={translate('workbench.gitCopyCommit')} />
                </span>
                <span className="thread-git-commit-bar-subject" title={commit.subject}>{commit.subject}</span>
                {commit.parents && commit.parents.length > 1 ? (
                  <span className="thread-git-commit-bar-parent">{gt('mergeDiffFirstParent', { sha: shortOid(commit.parents[0]!) })}</span>
                ) : null}
              </div>
            )}

            {topView === 'pr' ? (
              renderPullRequests?.({ threadId, workingCopyId: selected, initialUrl: initialPullRequest })
            ) : showChangesWorkspace && error && !listReady && !diff ? (
              <div className="thread-git-error-state" role="alert" data-testid="git-error-state">
                <strong>{errorMessage}</strong>
                {error instanceof Error && error.message && error.message !== errorMessage ? (
                  <p className="thread-git-error-detail">{error.message}</p>
                ) : null}
                <div className="thread-git-error-actions">
                  <button type="button" className="thread-git-button" onClick={refresh}>
                    {gt('retry')}
                  </button>
                  {primaryExistingCopy && primaryExistingCopy.id !== selected ? (
                    <button
                      type="button"
                      className="thread-git-button"
                      onClick={() => selectCopy(primaryExistingCopy.id)}
                    >
                      {gt('backToPrimaryDir')}
                    </button>
                  ) : null}
                </div>
              </div>
            ) : showChangesWorkspace ? (
              <div
                ref={changesRef}
                className="thread-git-changes"
              data-empty={listReady && fileCount === 0 || undefined}
              data-has-commit={showCommitBox || undefined}
              data-list-resized={listResized || undefined}
              style={{ '--thread-git-list-height': `${listHeight}%` } as React.CSSProperties}
            >
              {showCommitBox ? (
                <div className="thread-git-commit-slot">
                  <CommitBox
                    stagedCount={grouped.staged.length}
                    unstagedCount={grouped.unstaged.length}
                    message={commitMessage}
                    onMessageChange={handleCommitMessageChange}
                    mode={commitMode}
                    onModeChange={setCommitMode}
                    textareaRef={commitTextareaRef}
                    busy={busy}
                    generating={generating}
                    canPush={canPushCommit}
                    pushDisabledReason={pushCommitDisabledReason}
                    generationSourceLabel={generationSourceLabel || undefined}
                    generatedBy={generatedBy}
                    onOpenGenerationSettings={shellNav?.openSettingsSection ? () => shellNav.openSettingsSection!('sourceControl', deviceId) : undefined}
                    onGenerate={() => { void handleGenerateMessage(); }}
                    onSubmit={handleCommit}
                  />
                </div>
              ) : null}

              <aside ref={listRef} className="thread-git-files" aria-label={translate('workbench.gitChangedFiles')}>
                {listReady && fileCount > 0 && (
                  <div className="thread-git-summary">
                    <button
                      type="button"
                      className="thread-git-collapse-list"
                      aria-expanded={!listCollapsed}
                      aria-label={listCollapsed ? gt('expandFiles') : gt('collapseFiles')}
                      title={listCollapsed ? gt('expandFiles') : gt('collapseFiles')}
                      onClick={() => setListCollapsed(value => !value)}
                    >
                      {listCollapsed ? <ChevronRight size={14} aria-hidden="true" /> : <ChevronDown size={14} aria-hidden="true" />}
                    </button>
                    <span className="thread-git-summary-text">
                      {gt(fileCount === 1 ? 'oneFile' : 'files', { n: formatNumber(fileCount) })}
                      <Stat file={scopeTotals} />
                    </span>
                    <FileViewToggle mode={fileViewMode} onChange={handleFileViewModeChange} />
                    <button
                      type="button"
                      className="thread-git-all"
                      aria-pressed={!selectedFile}
                      onClick={resetFile}
                    >
                      <FileDiff aria-hidden="true" />
                      <span>{gt('allDiffs')}</span>
                    </button>
                  </div>
                )}

                {!listCollapsed && (
                  <div className="thread-git-files-scroll">
                    {contentLoading && !listReady ? (
                      <div className="thread-git-skeleton-list" data-testid="git-list-skeleton" aria-label={gt('loadingCheckout')}>
                        <span className="product-skeleton thread-git-skel-row" style={{ width: '78%' }} />
                        <span className="product-skeleton thread-git-skel-row" style={{ width: '62%' }} />
                        <span className="product-skeleton thread-git-skel-row" style={{ width: '86%' }} />
                        <span className="product-skeleton thread-git-skel-row" style={{ width: '54%' }} />
                      </div>
                    ) : null}

                    {listReady && fileCount > 0 && isUncommitted ? (
                      <GroupedFileList
                        staged={grouped.staged}
                        unstaged={grouped.unstaged}
                        selectedKey={selectedFile ? `${selectedFile.area}:${selectedFile.path}` : ''}
                        canWrite={canWrite}
                        busy={busy}
                        viewMode={fileViewMode}
                        onSelect={chooseUncommitted}
                        onStage={paths => { void write('git/stage', { paths }).catch(() => {}); }}
                        onUnstage={paths => { void write('git/unstage', { paths }).catch(() => {}); }}
                        onDiscard={paths => { void write('git/discard', { paths }).catch(() => {}); }}
                        onOpenFile={onOpenFile}
                      />
                    ) : null}

                    {listReady && fileCount > 0 && !isUncommitted ? (
                      <ReadOnlyFileList
                        files={readonlyFiles}
                        selectedPath={selectedFile?.path ?? ''}
                        viewMode={fileViewMode}
                        onSelect={chooseReadonly}
                        onOpenFile={onOpenFile}
                      />
                    ) : null}

                    {listReady && fileCount === 0 && !turnSnapshotUnavailable && (
                      <p className="thread-git-empty">
                        {isUncommitted && !status?.files.length ? <Check aria-hidden="true" /> : null}
                        {scopeEmpty}
                      </p>
                    )}

                    {!!status?.conflicted?.length && isUncommitted && (
                      <div className="thread-git-note thread-git-conflicts">
                        <strong>{gt('conflicts')}</strong>
                        <div className="thread-git-conflict-paths">
                          {status.conflicted.map(item => <PathChip key={item} path={item} />)}
                        </div>
                        {onAskAgent && (
                          <button
                            type="button"
                            className="thread-git-button"
                            onClick={() => onAskAgent(`${gt('resolve')}:\n${status.conflicted!.join('\n')}`)}
                          >
                            {gt('resolve')}
                          </button>
                        )}
                      </div>
                    )}

                    {status?.truncated && (
                      <p role="status" className="thread-git-hint thread-git-note">{translate('workbench.gitTruncated')}</p>
                    )}
                  </div>
                )}
              </aside>

              {/* Drag resizer between file list and diff on narrow desktop docks */}
              {listReady && fileCount > 0 && !listCollapsed && (
                <div
                  className="thread-git-resizer"
                  role="separator"
                  aria-orientation="horizontal"
                  aria-label={gt('resizeList')}
                  aria-valuenow={listHeight}
                  aria-valuemin={20}
                  aria-valuemax={70}
                  tabIndex={0}
                  onPointerDown={startResize}
                  onKeyDown={event => {
                    if (event.key === 'ArrowUp') { event.preventDefault(); setListResized(true); setListHeight(v => Math.max(20, v - 5)); }
                    if (event.key === 'ArrowDown') { event.preventDefault(); setListResized(true); setListHeight(v => Math.min(70, v + 5)); }
                  }}
                />
              )}

              <section ref={diffRef} className="thread-git-diff" aria-label={selectedFile?.path || translate('workbench.gitAllFiles')}>
                {/* One-line sticky diff toolbar */}
                <div className="thread-git-diff-head">
                  <button
                    type="button"
                    className="thread-git-icon thread-git-back"
                    aria-label={gt('backToFiles')}
                    title={gt('backToFiles')}
                    onClick={backToFiles}
                  >
                    <ChevronLeft aria-hidden="true" />
                  </button>

                  <span className="thread-git-diff-title">
                    {selectedFile ? <PathChip path={selectedFile.path} /> : <span>{translate('workbench.gitAllFiles')}</span>}
                    {activeFileStat?.binary ? (
                      <span className="thread-git-dim thread-git-file-kind">{gt('binary')}</span>
                    ) : activeFileStat ? (
                      <Stat file={activeFileStat} />
                    ) : !selectedFile ? (
                      <Stat file={scopeTotals} />
                    ) : null}
                  </span>

                  <div className="thread-git-diff-tools">
                    {selectedFile && currentIdx >= 0 && flatNavigationList.length > 1 && (
                      <>
                        <button
                          type="button"
                          className="thread-git-icon thread-git-diff-desktop-tool"
                          disabled={currentIdx <= 0}
                          onClick={() => {
                            const prev = flatNavigationList[currentIdx - 1];
                            if (prev) setSelectedFile({ area: prev.area, path: prev.path });
                          }}
                          aria-label={gt('previousFile')}
                          title={gt('previousFile')}
                        >
                          <ChevronUp aria-hidden="true" />
                        </button>
                        <button
                          type="button"
                          className="thread-git-icon thread-git-diff-desktop-tool"
                          disabled={currentIdx >= flatNavigationList.length - 1}
                          onClick={() => {
                            const next = flatNavigationList[currentIdx + 1];
                            if (next) setSelectedFile({ area: next.area, path: next.path });
                          }}
                          aria-label={gt('nextFile')}
                          title={gt('nextFile')}
                        >
                          <ChevronDown aria-hidden="true" />
                        </button>
                      </>
                    )}

                    {selectedFile && onOpenFile && activeFileEntry?.change !== 'deleted' && (
                      <button
                        type="button"
                        className="thread-git-icon thread-git-diff-desktop-tool"
                        aria-label={`${gt('openFile')}: ${selectedFile.path}`}
                        title={gt('openFile')}
                        onClick={() => onOpenFile(selectedFile.path)}
                      >
                        <ExternalLink aria-hidden="true" />
                      </button>
                    )}

                    <button
                      type="button"
                      className="thread-git-icon thread-git-diff-desktop-tool"
                      aria-pressed={Boolean(preferences.split)}
                      aria-label={gt('diffLayout')}
                      title={`${gt('diffLayout')} (${preferences.split ? gt('split') : gt('unified')})`}
                      onClick={() => togglePreference('split')}
                    >
                      {preferences.split ? <Rows3 aria-hidden="true" /> : <Columns2 aria-hidden="true" />}
                    </button>

                    <button
                      type="button"
                      className="thread-git-icon"
                      aria-pressed={effectiveWrap}
                      aria-label={gt('wrapLines')}
                      title={gt('wrapLines')}
                      onClick={() => togglePreference('wrap')}
                    >
                      <WrapText aria-hidden="true" />
                    </button>

                    <button
                      type="button"
                      className="thread-git-icon"
                      aria-pressed={findOpen}
                      aria-label={gt('find')}
                      title={gt('find')}
                      onClick={() => setFindOpen(value => !value)}
                    >
                      <Search aria-hidden="true" />
                    </button>

                    <button
                      ref={diffMenuTriggerRef}
                      type="button"
                      className="thread-git-icon"
                      aria-haspopup="menu"
                      aria-expanded={diffMenuOpen}
                      aria-label={gt('diffSettings')}
                      title={gt('diffSettings')}
                      onClick={() => setDiffMenuOpen(value => !value)}
                    >
                      <Settings aria-hidden="true" />
                    </button>
                  </div>
                </div>

                {diffMenuOpen && diffMenuPos && createPortal(
                  <div
                    ref={diffMenuRef}
                    className="managed-menu thread-git-diff-menu"
                    role="menu"
                    aria-label={gt('diffSettings')}
                    data-theme-effective={document.documentElement.dataset.themeEffective}
                    style={diffMenuPos}
                  >
                    <div className="managed-menu-row" role="none">
                      <button
                        type="button"
                        role="menuitemcheckbox"
                        aria-checked={Boolean(preferences.whitespace)}
                        onClick={() => { togglePreference('whitespace'); closeDiffMenu(true); }}
                      >
                        <span className="managed-menu-label">{gt('whitespace')}</span>
                        {preferences.whitespace ? <Check className="managed-menu-check" aria-hidden="true" /> : null}
                      </button>
                    </div>
                    <div className="managed-menu-row" role="none">
                      <button
                        type="button"
                        role="menuitemcheckbox"
                        aria-checked={Boolean(preferences.collapsed)}
                        onClick={() => { togglePreference('collapsed'); closeDiffMenu(true); }}
                      >
                        <span className="managed-menu-label">{gt('collapse')}</span>
                        {preferences.collapsed ? <Check className="managed-menu-check" aria-hidden="true" /> : null}
                      </button>
                    </div>
                    <div className="managed-menu-row" role="none" data-separated="true">
                      <span role="separator" className="sr-only" />
                      <button
                        type="button"
                        role="menuitem"
                        disabled={!diff?.patch}
                        onClick={() => {
                          if (diff?.patch) void navigator.clipboard?.writeText(diff.patch).catch(() => {});
                          closeDiffMenu(true);
                        }}
                      >
                        <span className="managed-menu-icon" aria-hidden="true"><Copy size={14} /></span>
                        <span className="managed-menu-label">{translate('workbench.gitCopyPatch')}</span>
                      </button>
                    </div>
                    {selectedFile && onOpenFile && activeFileEntry?.change !== 'deleted' ? (
                      <div className="managed-menu-row" role="none">
                        <button
                          type="button"
                          role="menuitem"
                          onClick={() => {
                            onOpenFile(selectedFile.path);
                            closeDiffMenu(true);
                          }}
                        >
                          <span className="managed-menu-icon" aria-hidden="true"><ExternalLink size={14} /></span>
                          <span className="managed-menu-label">{gt('openFile')}</span>
                        </button>
                      </div>
                    ) : null}
                  </div>,
                  document.body,
                )}

                {diff?.truncated && (
                  <p role="status" className="thread-git-hint thread-git-note">{translate('workbench.gitTruncated')}</p>
                )}

                {!diff && contentLoading && !error ? (
                  <div className="thread-git-skeleton-diff" data-testid="git-diff-skeleton" aria-hidden="true">
                    <span className="product-skeleton thread-git-skel-head" />
                    <span className="product-skeleton thread-git-skel-line" style={{ width: '90%' }} />
                    <span className="product-skeleton thread-git-skel-line" style={{ width: '74%' }} />
                    <span className="product-skeleton thread-git-skel-line" style={{ width: '82%' }} />
                    <span className="product-skeleton thread-git-skel-line" style={{ width: '66%' }} />
                    <span className="product-skeleton thread-git-skel-line" style={{ width: '78%' }} />
                  </div>
                ) : null}

                {!diff && error && !contentLoading ? (
                  <div className="thread-git-error-state" role="alert" data-testid="git-diff-error-state">
                    <strong>{errorMessage}</strong>
                    {error instanceof Error && error.message && error.message !== errorMessage ? (
                      <p className="thread-git-error-detail">{error.message}</p>
                    ) : null}
                    <div className="thread-git-error-actions">
                      <button type="button" className="thread-git-button" onClick={refresh}>
                        {gt('retry')}
                      </button>
                    </div>
                  </div>
                ) : null}

                {diff && (parsed && (parsed.files.length || parsed.preamble.length) ? (
                  <ReviewPatch
                    patch={diff.patch}
                    parsed={parsed}
                    single={Boolean(selectedFile)}
                    onSelect={chooseFromPatch}
                    onReviewQuote={onReviewQuote}
                    onViewThread={onViewThread}
                    onOpenFile={onOpenFile}
                    split={Boolean(preferences.split)}
                    collapsed={Boolean(preferences.collapsed)}
                    wrap={effectiveWrap}
                    hideFind
                    findOpen={findOpen}
                    onFindOpenChange={setFindOpen}
                    area={diffArea}
                    write={canWrite && isUncommitted && !preferences.whitespace && !diff.truncated ? write : undefined}
                    hunkActionsDisabledReason={
                      canWrite && isUncommitted
                        ? (preferences.whitespace ? 'whitespace' : diff.truncated ? 'truncated' : undefined)
                        : undefined
                    }
                    onDisableIgnoreWhitespace={preferences.whitespace ? () => togglePreference('whitespace') : undefined}
                    renamedFrom={selectedFile ? activeOldPath : undefined}
                    refreshing={diffRefreshing}
                    busy={busy}
                  />
                ) : (
                  <p className="thread-git-empty">
                    {selectedFile && ['untracked', 'added'].includes(activeFileEntry?.change ?? '') ? gt('emptyFile') : gt('noDiff')}
                  </p>
                ))}
              </section>
            </div>
            ) : graphUnsupported ? (
              <section className="thread-git-history" aria-label={translate('workbench.gitCommits')}>
                {error && !commits ? (
                  <div className="thread-git-error-state" role="alert" data-testid="git-history-error-state">
                    <strong>{errorMessage}</strong>
                    {error instanceof Error && error.message && error.message !== errorMessage ? (
                      <p className="thread-git-error-detail">{error.message}</p>
                    ) : null}
                    <div className="thread-git-error-actions">
                      <button type="button" className="thread-git-button" onClick={refresh}>
                        {gt('retry')}
                      </button>
                    </div>
                  </div>
                ) : null}
                {contentLoading && !commits && !error ? (
                  <div className="thread-git-skeleton-list" data-testid="git-history-skeleton" aria-hidden="true">
                    <span className="product-skeleton thread-git-skel-row" style={{ width: '82%' }} />
                    <span className="product-skeleton thread-git-skel-row" style={{ width: '68%' }} />
                    <span className="product-skeleton thread-git-skel-row" style={{ width: '75%' }} />
                  </div>
                ) : null}
                {commits && !!commits.commits.length && (
                  <ol className="thread-git-commits">
                    {commits.commits.map(item => (
                      <li key={item.oid}>
                        <button
                          type="button"
                          className="thread-git-commit"
                          onClick={() => openCommit(item)}
                          aria-label={translate('workbench.gitOpenCommit', { subject: item.subject })}
                        >
                          <span className="thread-git-commit-main">
                            <span className="thread-git-commit-subject">{item.subject}</span>
                            <span className="thread-git-commit-meta">
                              <code>{shortOid(item.oid)}</code>
                              <span className="thread-git-commit-author">{item.author}</span>
                              <RelativeTime value={item.authoredAt} />
                            </span>
                          </span>
                          <ChevronRight aria-hidden="true" className="thread-git-chevron" />
                        </button>
                      </li>
                    ))}
                  </ol>
                )}
                {commits && !commits.commits.length && (
                  <p className="thread-git-empty">{translate('workbench.gitNoCommits')}</p>
                )}
                {(offset > 0 || commits?.hasMore) && (
                  <div className="thread-git-pagination">
                    <button
                      type="button"
                      className="thread-git-icon"
                      disabled={loading || offset === 0}
                      onClick={() => setOffset(value => Math.max(0, value - PAGE))}
                      aria-label={translate('workbench.gitPrevious')}
                      title={translate('workbench.gitPrevious')}
                    >
                      <ChevronLeft aria-hidden="true" />
                    </button>
                    <span className="thread-git-dim">{gt('page', { n: formatNumber(offset / PAGE + 1) })}</span>
                    <button
                      type="button"
                      className="thread-git-icon"
                      disabled={loading || !commits?.hasMore}
                      onClick={() => setOffset(value => value + PAGE)}
                      aria-label={translate('workbench.gitNext')}
                      title={translate('workbench.gitNext')}
                    >
                      <ChevronRight aria-hidden="true" />
                    </button>
                  </div>
                )}
              </section>
            ) : null}
            </>
            )}
          </div>
        </>
      )}
    </div>
  );
}

/** A working copy's short name: its branch, or its directory when detached. */
function copyName(copy: WorkingCopy) { return copy.branch ?? baseName(copy.path); }

/** Lines added and removed; a side with none is left out, not shown as a red 0. */
function Stat({ file }: { file: Pick<PatchFile, 'additions' | 'deletions'> }) {
  if (!file.additions && !file.deletions) return null;
  return (
    <span className="thread-git-stat" title={gt('statTitle', { added: formatNumber(file.additions), removed: formatNumber(file.deletions) })}>
      {file.additions > 0 && <ins>+{formatNumber(file.additions)}</ins>}
      {file.deletions > 0 && <del>−{formatNumber(file.deletions)}</del>}
    </span>
  );
}
