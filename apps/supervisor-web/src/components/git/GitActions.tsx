import { useCallback, useEffect, useId, useLayoutEffect, useRef, useState, type ReactNode, type RefObject } from 'react';
import { createPortal } from 'react-dom';
import {
  AlertTriangle,
  Archive,
  ArchiveRestore,
  ArrowDownToLine,
  ArrowUpDown,
  ArrowUpFromLine,
  Check,
  ChevronDown,
  CloudUpload,
  Download,
  GitBranchPlus,
  GitCommitHorizontal,
  GitMerge,
  GitPullRequestArrow,
  History,
  List,
  ShieldAlert,
  Sparkles,
  Trash2,
  WifiOff,
} from 'lucide-react';
import { confirmAsync, ErrorMark, matchesSendModKey, useMenuKeyboard } from '@pockymoe/thread-ui';
import { formatNumber, useI18n } from '@pockymoe/thread-ui/i18n';
import { fetchGitStashes, gitWrite, type GitStash, type GitStatus } from '../../lib/gitApi';
import { gitText as gt } from '../../lib/gitI18n';
import { FormDialog } from '../FormDialog';
import { GitNotice, type GitNoticeAction } from './GitNotice';
import { formatGitError } from './gitErrors';
import { conflictedPathsFromStatus, formatGitRelative } from './gitModel';
import type { PatchFile } from './patch';
import {
  buildDiscardConfirmation,
  buildRemoteSyncMenuItems,
  formatGitActionError,
  resolveCommitBoxState,
  resolveRemoteSyncAction,
  type CommitBoxMode,
  type RemoteSyncActionKind,
  type RemoteSyncMenuActionId,
} from './gitActionsModel';
import './git-actions.css';

export type Write = (
  action: string,
  input?: Record<string, unknown>,
  options?: { skipConfirm?: boolean; silent?: boolean },
) => Promise<unknown>;

export interface GitWriteErrorRecord {
  error: unknown;
  action: string;
  justAmended?: boolean | undefined;
}

export interface GitWriteState {
  write: Write;
  busy: boolean;
  busyLabel: string | null;
  successNote: string | null;
  error: unknown;
  errorRecord: GitWriteErrorRecord | null;
  commitError: GitWriteErrorRecord | null;
  lastFetchedAt: string | null;
  clearError: () => void;
  clearCommitError: () => void;
  clearFeedback: () => void;
  setFeedback: (note: string) => void;
  setFailed: (err: unknown, action?: string, justAmended?: boolean) => void;
  setCommitFailed: (err: unknown, action?: string, justAmended?: boolean) => void;
  markFetched: () => void;
}

export interface UseGitWriteOptions {
  offline?: boolean | undefined;
  onStatus?: ((status: GitStatus) => void) | undefined;
  onAfterWrite?: ((hadStatus: boolean) => void) | undefined;
  status?: GitStatus | null | undefined;
  unstagedStats?: ReadonlyMap<string, PatchFile> | undefined;
  workingCopyName?: string | undefined;
}

const FETCH_STORAGE_PREFIX = 'pockymoe.git.lastFetch.';

function readLastFetch(workingCopyId: string): string | null {
  if (!workingCopyId) return null;
  try { return sessionStorage.getItem(`${FETCH_STORAGE_PREFIX}${workingCopyId}`); } catch { return null; }
}

function saveLastFetch(workingCopyId: string, iso: string) {
  if (!workingCopyId) return;
  try { sessionStorage.setItem(`${FETCH_STORAGE_PREFIX}${workingCopyId}`, iso); } catch { /* optional */ }
}

function runningLabelFor(action: string, input: Record<string, unknown>): string {
  switch (action) {
    case 'git/fetch': return gt('runningFetch');
    case 'git/pull': return gt('runningPull');
    case 'git/push':
      if (input.forceWithLease) return gt('runningForcePush');
      return input.setUpstream ? gt('runningPublish') : gt('runningPush');
    case 'git/commit': return gt('runningCommit');
    case 'git/stashPush': return gt('runningStash');
    case 'git/stashPop': return gt('runningStashPop');
    case 'git/stashApply': return gt('runningStashApply');
    case 'git/stashDrop': return gt('runningStashDrop');
    case 'git/checkout': return gt('runningCheckout');
    case 'git/branchCreate': return gt('runningBranchCreate');
    case 'git/abort': return gt('runningAbort');
    default: return gt('saved');
  }
}

function actionDisplayName(action: string, input: Record<string, unknown>): string {
  switch (action) {
    case 'git/stage': return gt('stage');
    case 'git/unstage': return gt('unstage');
    case 'git/discard': return gt('discard');
    case 'git/commit': return input.amend ? gt('amend') : gt('commit');
    case 'git/pull': return gt('pull');
    case 'git/push':
      if (input.forceWithLease) return gt('forcePushAction');
      return input.setUpstream ? gt('publishBranch') : gt('push');
    case 'git/stashPush': return gt('stashPush');
    case 'git/stashPop': return gt('stashPop');
    case 'git/stashApply': return gt('stashApply');
    case 'git/stashDrop': return gt('stashDrop');
    case 'git/checkout': return gt('switchBranch');
    case 'git/branchCreate': return gt('createBranch');
    case 'git/abort': return gt('abortMerge');
    case 'checkpoints/restore': return gt('restoreConfirmAction');
    case 'checkpoints/undo': return gt('undo');
    default: return action;
  }
}

export function useGitWrite(
  threadId: string,
  workingCopyId: string,
  deviceId: string | null | undefined,
  running: boolean,
  refresh: () => void,
  hookOptions?: UseGitWriteOptions,
): GitWriteState {
  const [busy, setBusy] = useState(false);
  const [busyLabel, setBusyLabel] = useState<string | null>(null);
  const [successNote, setSuccessNote] = useState<string | null>(null);
  const [errorRecord, setErrorRecord] = useState<GitWriteErrorRecord | null>(null);
  const [commitError, setCommitError] = useState<GitWriteErrorRecord | null>(null);
  const [lastFetchedAt, setLastFetchedAt] = useState<string | null>(() => readLastFetch(workingCopyId));
  const busyRef = useRef(false);
  const acceptedKinds = useRef<Set<string>>(new Set());
  const timer = useRef<number | null>(null);
  const optionsRef = useRef(hookOptions);
  optionsRef.current = hookOptions;

  const currentBranch = hookOptions?.status?.branch ?? null;

  const clearFeedback = useCallback(() => {
    if (timer.current !== null) {
      window.clearTimeout(timer.current);
      timer.current = null;
    }
    setSuccessNote(null);
  }, []);

  useEffect(() => {
    acceptedKinds.current.clear();
    setLastFetchedAt(readLastFetch(workingCopyId));
  }, [running, threadId, workingCopyId]);

  useEffect(() => {
    setErrorRecord(null);
    setCommitError(null);
    clearFeedback();
  }, [threadId, workingCopyId, clearFeedback]);

  useEffect(() => {
    setErrorRecord(null);
  }, [currentBranch]);

  useEffect(() => () => {
    if (timer.current !== null) window.clearTimeout(timer.current);
  }, []);

  const setFeedback = useCallback((note: string) => {
    setSuccessNote(note);
    if (timer.current !== null) window.clearTimeout(timer.current);
    timer.current = window.setTimeout(() => { setSuccessNote(null); }, 4500);
  }, []);

  const markFetched = useCallback(() => {
    const now = new Date().toISOString();
    saveLastFetch(workingCopyId, now);
    setLastFetchedAt(now);
  }, [workingCopyId]);

  const setFailed = useCallback((err: unknown, action = 'git/action', justAmended?: boolean) => {
    setErrorRecord(err ? { error: err, action, justAmended } : null);
  }, []);

  const setCommitFailed = useCallback((err: unknown, action = 'git/commit', justAmended?: boolean) => {
    setCommitError(err ? { error: err, action, justAmended } : null);
  }, []);

  const write: Write = async (action, input = {}, options = {}) => {
    if (busyRef.current) return;
    if (optionsRef.current?.offline) {
      const offlineErr = new Error(gt('offlineReason'));
      if (!options.silent) setErrorRecord({ error: offlineErr, action });
      throw offlineErr;
    }
    // Fetch only updates remote-tracking refs without touching working-tree files;
    // working-tree writes prompt per action kind (never caching destructive discards).
    const skipsRunningConfirm = action === 'git/fetch';
    const kindKey = action === 'git/commit' && input.amend ? 'git/commit:amend' : action;
    const cacheable = action !== 'git/discard';
    if (running && !skipsRunningConfirm && (!cacheable || !acceptedKinds.current.has(kindKey))) {
      const actionLabel = actionDisplayName(action, input);
      const dirLabel = optionsRef.current?.workingCopyName || workingCopyId || gt('workingDirLabel');
      const destructive = action === 'git/discard' || action === 'git/checkout' || action === 'git/pull' || action === 'git/stashPop' || action === 'git/stashDrop' || action === 'git/abort';
      if (!await confirmAsync({
        title: gt('runningConfirmTitle'),
        description: gt('runningConfirmNamed', { dir: dirLabel, action: actionLabel }),
        confirmLabel: gt('runningConfirmAction', { action: actionLabel }),
        ...(destructive ? { tone: 'danger' as const } : {}),
      })) return;
      if (cacheable) acceptedKinds.current.add(kindKey);
    }
    if (action === 'git/discard' && !options.skipConfirm) {
      const paths = Array.isArray(input.paths) ? input.paths.map(String) : undefined;
      const patch = typeof input.patch === 'string' ? input.patch : undefined;
      const conf = buildDiscardConfirmation({
        paths,
        patch,
        status: optionsRef.current?.status,
        unstagedStats: optionsRef.current?.unstagedStats,
      });
      if (!await confirmAsync(conf)) return;
    }
    busyRef.current = true;
    setBusy(true);
    setBusyLabel(runningLabelFor(action, input));
    if (action === 'git/commit') setCommitError(null);
    else setErrorRecord(null);
    clearFeedback();
    try {
      const result = await gitWrite(
        threadId,
        action,
        { ...input, workingCopyId, confirmRunning: running },
        deviceId,
      );
      if (action === 'git/fetch' || action === 'git/pull') markFetched();
      const nextStatus = result && typeof result === 'object' && 'status' in result
        ? (result as { status?: GitStatus }).status
        : undefined;
      if (nextStatus && optionsRef.current?.onStatus) {
        optionsRef.current.onStatus(nextStatus);
      }
      if (optionsRef.current?.onAfterWrite) {
        optionsRef.current.onAfterWrite(Boolean(nextStatus));
      } else {
        refresh();
      }
      return result;
    } catch (caught) {
      if (!options.silent) {
        if (action === 'git/commit') {
          setCommitError({ error: caught, action });
        } else {
          setErrorRecord({ error: caught, action });
        }
      }
      throw caught;
    } finally {
      busyRef.current = false;
      setBusy(false);
      setBusyLabel(null);
    }
  };

  return {
    write,
    busy,
    busyLabel,
    successNote,
    error: errorRecord?.error ?? null,
    errorRecord,
    commitError,
    lastFetchedAt,
    clearError: useCallback(() => setErrorRecord(null), []),
    clearCommitError: useCallback(() => setCommitError(null), []),
    clearFeedback,
    setFeedback,
    setFailed,
    setCommitFailed,
    markFetched,
  };
}

function primaryIcon(kind: RemoteSyncActionKind) {
  switch (kind) {
    case 'publish': return <CloudUpload size={14} aria-hidden="true" />;
    case 'pull': return <ArrowDownToLine size={14} aria-hidden="true" />;
    case 'push': return <ArrowUpFromLine size={14} aria-hidden="true" />;
    case 'sync': return <ArrowUpDown size={14} aria-hidden="true" />;
    case 'upToDate': return <Check size={14} aria-hidden="true" />;
    case 'detached':
    case 'conflicts': return <AlertTriangle size={14} aria-hidden="true" />;
    case 'offline': return <WifiOff size={14} aria-hidden="true" />;
    default: return <Download size={14} aria-hidden="true" />;
  }
}

function menuIcon(id: RemoteSyncMenuActionId) {
  switch (id) {
    case 'fetch': return <Download size={14} aria-hidden="true" />;
    case 'pullFf': return <ArrowDownToLine size={14} aria-hidden="true" />;
    case 'pullMerge': return <GitMerge size={14} aria-hidden="true" />;
    case 'pullRebase': return <GitPullRequestArrow size={14} aria-hidden="true" />;
    case 'push': return <ArrowUpFromLine size={14} aria-hidden="true" />;
    case 'forcePushLease': return <ShieldAlert size={14} aria-hidden="true" />;
    case 'stashPush': return <Archive size={14} aria-hidden="true" />;
    case 'stashList': return <List size={14} aria-hidden="true" />;
    case 'newBranch': return <GitBranchPlus size={14} aria-hidden="true" />;
  }
}

const MENU_MARGIN = 8;

function usePortalMenu(
  open: boolean,
  triggerRef: RefObject<HTMLElement | null>,
  menuRef: RefObject<HTMLDivElement | null>,
  close: (restore?: boolean) => void,
  align: 'left' | 'right' = 'right',
  anchorRef?: RefObject<HTMLElement | null>,
) {
  const [pos, setPos] = useState<{ left: number; top: number } | null>(null);
  const place = useCallback(() => {
    const box = (anchorRef?.current ?? triggerRef.current)?.getBoundingClientRect();
    if (!box) return null;
    const vw = window.visualViewport?.width ?? window.innerWidth;
    const vh = window.visualViewport?.height ?? window.innerHeight;
    const size = menuRef.current?.getBoundingClientRect();
    const width = size?.width ?? 240;
    const height = size?.height ?? 260;
    const rawLeft = align === 'left' ? box.left : box.right - width;
    const left = Math.max(MENU_MARGIN, Math.min(rawLeft, vw - width - MENU_MARGIN));
    let top = box.bottom + 4;
    if (top + height > vh - MENU_MARGIN && box.top - 4 - height >= MENU_MARGIN) {
      top = box.top - 4 - height;
    }
    return { left, top: Math.max(MENU_MARGIN, top) };
  }, [align, anchorRef, triggerRef, menuRef]);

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

export type PullStrategy = 'ffOnly' | 'merge' | 'rebase';

export interface GitSplitActionProps {
  threadId: string;
  workingCopyId: string;
  deviceId?: string | null | undefined;
  hasRepository: boolean;
  status: GitStatus | null;
  gitWriteState: GitWriteState;
  spinner: ReactNode;
  offline?: boolean | undefined;
  /** Suppress inline error banner when ThreadGitPanel renders errors in its prioritized GitNotice slot. */
  hideInlineError?: boolean | undefined;
  forcePushSuggested?: boolean | undefined;
  /** Increment to programmatically open the diverged Merge/Rebase/Fetch strategy dialog (e.g. from GitNotice). */
  openDivergedRequest?: number | undefined;
  /** Increment to trigger dirty-tree "Stash, pull, restore" from GitNotice. */
  stashPullRequest?: number | undefined;
  /** Increment to programmatically open the Stashes dialog from GitNotice (e.g. stash pop conflict). */
  openStashesRequest?: number | undefined;
  onClearForcePushSuggestion?: (() => void) | undefined;
  onOpenNewBranch: () => void;
  onRefresh?: (() => void) | undefined;
}

/**
 * Header line 2 (G1-02, G1-10, G1-12, G1-14, G1-15, G1-27):
 * Remote sync split button ONLY (never duplicates Commit), keeping ahead/behind
 * visible even when the working tree is dirty, with inline success feedback
 * beside the button, diverged-branch strategy chooser, dirty-tree "stash, pull,
 * restore", confirmed force-with-lease, and stash list management.
 */
export function GitSplitAction({
  threadId,
  workingCopyId,
  deviceId,
  hasRepository,
  status,
  gitWriteState,
  spinner,
  offline = false,
  hideInlineError = false,
  forcePushSuggested = false,
  openDivergedRequest = 0,
  stashPullRequest = 0,
  openStashesRequest = 0,
  onClearForcePushSuggestion,
  onOpenNewBranch,
  onRefresh,
}: GitSplitActionProps) {
  useI18n();
  const {
    write,
    busy,
    busyLabel,
    successNote,
    error,
    errorRecord,
    lastFetchedAt,
    clearError,
    setFeedback,
    setFailed,
  } = gitWriteState;

  const splitRef = useRef<HTMLDivElement>(null);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const menuRef = useRef<HTMLDivElement>(null);
  const [menuOpen, setMenuOpen] = useState(false);
  const [divergedOpen, setDivergedOpen] = useState(false);
  const [divergedStash, setDivergedStash] = useState(true);
  const [dirtyPullModal, setDirtyPullModal] = useState<{ mode: PullStrategy; pushAfter: boolean } | null>(null);
  const [stashDialogOpen, setStashDialogOpen] = useState(false);
  const [stashes, setStashes] = useState<GitStash[] | null>(null);
  const [stashesLoading, setStashesLoading] = useState(false);
  const [stashesError, setStashesError] = useState<string | null>(null);
  const [lastPullMode, setLastPullMode] = useState<PullStrategy>('ffOnly');
  const [lastPullPushAfter, setLastPullPushAfter] = useState(false);

  const closeMenu = useCallback((restore = false) => {
    setMenuOpen(false);
    if (restore) triggerRef.current?.focus();
  }, []);
  const pos = usePortalMenu(menuOpen, triggerRef, menuRef, closeMenu, 'left', splitRef);

  const primary = resolveRemoteSyncAction({ hasRepository, status, busy, offline });
  const menuItems = buildRemoteSyncMenuItems({ hasRepository, status, busy, offline, forcePushSuggested });
  const dirtyCount = status?.files.length ?? 0;
  const conflictCount = conflictedPathsFromStatus(status).length;

  const loadStashes = useCallback(() => {
    if (!workingCopyId || offline) return;
    setStashesLoading(true);
    setStashesError(null);
    void fetchGitStashes(threadId, workingCopyId, deviceId)
      .then(result => setStashes(result.stashes))
      .catch(caught => setStashesError(caught instanceof Error ? caught.message : String(caught)))
      .finally(() => setStashesLoading(false));
  }, [threadId, workingCopyId, deviceId, offline]);

  useEffect(() => {
    if (stashDialogOpen) loadStashes();
  }, [stashDialogOpen, loadStashes]);

  const executePull = async (mode: PullStrategy, pushAfter: boolean) => {
    setLastPullMode(mode);
    setLastPullPushAfter(pushAfter);
    try {
      const pulled = await write('git/pull', { mode }, { silent: true });
      if (!pulled) return;
    } catch (caught) {
      // A pull ending in conflicts leaves the repo in conflict state; refresh so the
      // state delegate's conflict notice & Abort action take over immediately.
      onRefresh?.();
      setFailed(caught, 'git/pull');
      return;
    }
    if (pushAfter) {
      try {
        const pushed = await write('git/push', {}, { silent: true });
        if (pushed) {
          onClearForcePushSuggestion?.();
          setFeedback(gt('doneSync'));
        }
      } catch (caught) {
        setFailed(caught, 'git/push', forcePushSuggested);
      }
      return;
    }
    setFeedback(gt('donePull'));
  };

  const executeStashPullRestore = async (mode: PullStrategy, pushAfter: boolean) => {
    setLastPullMode(mode);
    setLastPullPushAfter(pushAfter);
    const stashed = await write('git/stashPush', { message: 'Pockymoe auto-stash before pull' }, { silent: true })
      .catch(caught => {
        setFailed(caught, 'git/stashPush');
        return null;
      });
    if (!stashed) return;

    try {
      const pulled = await write('git/pull', { mode }, { silent: true });
      if (!pulled) return;
    } catch (caught) {
      onRefresh?.();
      const formatted = formatGitActionError(caught, { action: 'git/pull' });
      if (formatted.kind === 'conflict') {
        // Never pop stash on top of merge/rebase conflicts; leave stash safely stored.
        setFailed(new Error(`${gt('pullConflictKeptStash')}\n${formatted.rawDetail}`), 'git/pull');
      } else {
        setFailed(caught, 'git/pull');
      }
      return;
    }

    try {
      await write('git/stashPop', { index: 0 }, { silent: true });
    } catch (caught) {
      // Preserve raw git stash pop output (stdout/stderr) so formatGitError + GitNotice
      // shows a plain-language stash-pop-conflict explanation with Open stashes,
      // and refresh status so conflict state appears immediately (never "working tree clean").
      onRefresh?.();
      setFailed(caught, 'git/stashPop');
      return;
    }

    if (pushAfter) {
      try {
        const pushed = await write('git/push', {}, { silent: true });
        if (pushed) {
          onClearForcePushSuggestion?.();
          setFeedback(gt('doneSync'));
        }
      } catch (caught) {
        setFailed(caught, 'git/push', forcePushSuggested);
      }
      return;
    }
    setFeedback(gt('doneStashPullRestore'));
  };

  const prevDivergedReq = useRef(openDivergedRequest);
  useEffect(() => {
    if (openDivergedRequest === prevDivergedReq.current) return;
    prevDivergedReq.current = openDivergedRequest;
    setDivergedStash(dirtyCount > 0);
    setDivergedOpen(true);
  }, [openDivergedRequest, dirtyCount]);

  const prevStashPullReq = useRef(stashPullRequest);
  useEffect(() => {
    if (stashPullRequest === prevStashPullReq.current) return;
    prevStashPullReq.current = stashPullRequest;
    void executeStashPullRestore(lastPullMode, lastPullPushAfter);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [stashPullRequest]);

  const prevOpenStashesReq = useRef(openStashesRequest);
  useEffect(() => {
    if (openStashesRequest === prevOpenStashesReq.current) return;
    prevOpenStashesReq.current = openStashesRequest;
    setStashDialogOpen(true);
  }, [openStashesRequest]);

  const startPull = (mode: PullStrategy, pushAfter = false) => {
    if (dirtyCount > 0) {
      setDirtyPullModal({ mode, pushAfter });
      return;
    }
    void executePull(mode, pushAfter);
  };

  const runForcePushWithLease = async () => {
    if (!status?.branch || !status.upstream) return;
    const confirmed = await confirmAsync({
      title: gt('forcePushTitle'),
      description: gt('forcePushConfirm', { branch: status.branch, upstream: status.upstream }),
      confirmLabel: gt('forcePushAction'),
      tone: 'danger',
    });
    if (!confirmed) return;
    const ok = await write('git/push', { forceWithLease: true }).catch(() => null);
    if (ok) {
      onClearForcePushSuggestion?.();
      setFeedback(gt('doneForcePush'));
    }
  };

  const runAction = async (id: RemoteSyncMenuActionId | 'publish' | 'sync' | 'pull') => {
    if (id === 'newBranch') { onOpenNewBranch(); return; }
    if (id === 'stashList') { setStashDialogOpen(true); return; }
    if (id === 'sync') {
      setDivergedStash(dirtyCount > 0);
      setDivergedOpen(true);
      return;
    }
    if (id === 'fetch') {
      const ok = await write('git/fetch').catch(() => null);
      if (ok) setFeedback(gt('doneFetch'));
      return;
    }
    if (id === 'pull' || id === 'pullFf') {
      startPull('ffOnly', false);
      return;
    }
    if (id === 'pullMerge') {
      startPull('merge', false);
      return;
    }
    if (id === 'pullRebase') {
      startPull('rebase', false);
      return;
    }
    if (id === 'forcePushLease') {
      await runForcePushWithLease();
      return;
    }
    if (id === 'publish' || (id === 'push' && !status?.upstream)) {
      const ok = await write('git/push', { setUpstream: true }).catch(() => null);
      if (ok) {
        onClearForcePushSuggestion?.();
        setFeedback(gt('donePublish'));
      }
      return;
    }
    if (id === 'push') {
      const ahead = status?.ahead ?? 0;
      try {
        const ok = await write('git/push', {}, { silent: true });
        if (ok) {
          onClearForcePushSuggestion?.();
          setFeedback(ahead === 1 ? gt('donePushOne') : ahead > 1 ? gt('donePushCount', { n: formatNumber(ahead) }) : gt('donePush'));
        }
      } catch (caught) {
        setFailed(caught, 'git/push', forcePushSuggested);
      }
      return;
    }
    if (id === 'stashPush') {
      const ok = await write('git/stashPush').catch(() => null);
      if (ok) setFeedback(gt('doneStash'));
    }
  };

  const onPrimaryClick = () => {
    if (primary.disabled) return;
    if (primary.kind === 'publish' || primary.kind === 'pull' || primary.kind === 'push' || primary.kind === 'sync') {
      void runAction(primary.kind);
    }
  };

  // Never cover the primary split button with success feedback so the next action
  // (e.g. Publish branch) remains immediately readable and clickable (G1-15).
  const buttonText = busy && busyLabel ? busyLabel : primary.label;
  const buttonTone = primary.kind !== 'disabled'
    && primary.kind !== 'upToDate'
    && primary.kind !== 'detached'
    && primary.kind !== 'conflicts'
    && primary.kind !== 'offline'
    ? 'primary'
    : 'quiet';

  // Status hint beside the remote sync button: always show uncommitted count alongside remote status (G1-12).
  const actionHintParts: string[] = [];
  if (status && !busy && primary.kind !== 'disabled' && primary.kind !== 'conflicts' && primary.kind !== 'offline') {
    const stagedCount = status.files.filter(f => f.indexStatus !== ' ' && f.indexStatus !== '?').length;
    if (dirtyCount > 0) {
      actionHintParts.push(
        dirtyCount === 1
          ? gt('hintChangedOne')
          : gt('hintChangedMany', { n: formatNumber(dirtyCount) }),
      );
      if (stagedCount > 0) {
        actionHintParts.push(gt('hintStagedSuffix', { n: formatNumber(stagedCount) }));
      }
    } else if (!status.upstream && primary.kind !== 'detached') {
      actionHintParts.push(gt('hintNoUpstream'));
    } else if (primary.kind === 'upToDate' && !lastFetchedAt && status.upstream) {
      actionHintParts.push(gt('hintUpstreamSynced', { upstream: status.upstream }));
    }
    if (lastFetchedAt) {
      actionHintParts.push(gt('lastFetched', { time: formatGitRelative(lastFetchedAt) }));
    }
  }
  const actionHint = actionHintParts.join(' · ');

  const aheadCount = status?.ahead ?? 0;
  const behindCount = status?.behind ?? 0;

  // Standalone fallback error notice (when ThreadGitPanel is not hosting the unified GitNotice slot).
  const standaloneErrorNotice = !hideInlineError && errorRecord ? (() => {
    const formatted = formatGitError(errorRecord.error, {
      action: errorRecord.action === 'git/stashPop' ? 'stashPop' : undefined,
    });
    const actions: GitNoticeAction[] = [];
    if (formatted.kind === 'stashPopConflict') {
      actions.push({
        id: 'open-stashes',
        label: gt('openStashesAction'),
        tone: 'primary',
        onClick: () => setStashDialogOpen(true),
      });
    } else if (formatted.kind === 'diverged') {
      actions.push({
        id: 'choose-strategy',
        label: gt('chooseCombineStrategy'),
        tone: 'primary',
        onClick: () => {
          clearError();
          setDivergedStash(dirtyCount > 0);
          setDivergedOpen(true);
        },
      });
    } else if (formatted.kind === 'overwrite') {
      actions.push({
        id: 'stash-pull-restore',
        label: gt('stashPullRestore'),
        tone: 'primary',
        onClick: () => {
          clearError();
          void executeStashPullRestore(lastPullMode, lastPullPushAfter);
        },
      });
    } else if (formatted.kind === 'rejectedPush' && status?.upstream && status.branch) {
      actions.push({
        id: 'pull-first',
        label: gt('pull'),
        tone: 'primary',
        onClick: () => {
          clearError();
          if (aheadCount > 0 && behindCount > 0) {
            setDivergedStash(dirtyCount > 0);
            setDivergedOpen(true);
          } else {
            startPull('ffOnly', false);
          }
        },
      });
      if (errorRecord.justAmended || forcePushSuggested) {
        actions.push({
          id: 'force-push-lease',
          label: gt('forcePushLease'),
          tone: 'danger',
          onClick: () => {
            clearError();
            void runForcePushWithLease();
          },
        });
      }
    }
    return (
      <div className="git-sync-error-slot">
        <GitNotice
          compact
          tone="danger"
          testId="git-notice-error"
          title={formatted.title}
          body={formatted.body}
          details={formatted.details}
          defaultDetailsOpen={formatted.kind === 'hook'}
          actions={actions}
          onDismiss={clearError}
        />
      </div>
    );
  })() : null;

  const showUnavailableMark = (primary.kind === 'disabled' || primary.kind === 'detached' || primary.kind === 'conflicts')
    && Boolean(primary.reason)
    && !error
    && !offline
    && !(hideInlineError && (conflictCount > 0 || primary.kind === 'detached' || primary.kind === 'conflicts'));

  return (
    <div className="git-sync-wrap">
      <div className="thread-git-action-line">
        <div ref={splitRef} className="thread-git-split" data-tone={buttonTone}>
          <button
            type="button"
            className="thread-git-split-main"
            disabled={primary.disabled && !busy}
            aria-busy={busy || undefined}
            title={primary.disabled && primary.reason ? primary.reason : undefined}
            onClick={onPrimaryClick}
          >
            {busy ? spinner : primaryIcon(primary.kind)}
            <span className="thread-git-split-label">{buttonText}</span>
          </button>
          <button
            ref={triggerRef}
            type="button"
            className="thread-git-split-caret"
            aria-label={gt('moreGitActions')}
            title={offline ? gt('offlineReason') : gt('moreGitActions')}
            aria-haspopup="menu"
            aria-expanded={menuOpen}
            disabled={!hasRepository || busy || offline}
            onClick={() => setMenuOpen(value => !value)}
            onKeyDown={event => {
              if (!menuOpen && (event.key === 'ArrowDown' || event.key === 'ArrowUp')) {
                event.preventDefault();
                setMenuOpen(true);
              }
            }}
          >
            <ChevronDown size={14} aria-hidden="true" />
          </button>
        </div>

        {successNote && !busy ? (
          <span className="thread-git-action-feedback" role="status" data-testid="git-action-feedback">
            <Check size={13} aria-hidden="true" className="thread-git-ok-icon" />
            <span>{successNote}</span>
          </span>
        ) : null}

        {actionHint ? (
          <span className="thread-git-action-hint" title={lastFetchedAt ? `${actionHint} (${lastFetchedAt})` : actionHint}>
            {actionHint}
          </span>
        ) : null}

        {showUnavailableMark && primary.reason ? (
          <ErrorMark kind="unavailable" announce={false} message={primary.reason} />
        ) : null}
      </div>

      {standaloneErrorNotice}

      {menuOpen && pos && createPortal(
        <div
          ref={menuRef}
          className="managed-menu thread-git-action-menu"
          role="menu"
          aria-label={gt('moreGitActions')}
          data-theme-effective={document.documentElement.dataset.themeEffective}
          style={pos}
        >
          {menuItems.map(item => (
            <div key={item.id} className="managed-menu-row" role="none" data-separated={item.separator || undefined}>
              {item.separator ? <span role="separator" className="sr-only" /> : null}
              <button
                type="button"
                role="menuitem"
                className={item.tone === 'danger' ? 'git-menu-item-danger' : undefined}
                disabled={item.disabled}
                onClick={() => { closeMenu(true); void runAction(item.id); }}
              >
                <span className="managed-menu-icon" aria-hidden="true">{menuIcon(item.id)}</span>
                <span className="managed-menu-label">{item.label}</span>
                {item.detail ? <span className="managed-menu-detail">{item.detail}</span> : null}
              </button>
              {item.disabledReason ? <ErrorMark kind="unavailable" announce={false} message={item.disabledReason} /> : null}
            </div>
          ))}
        </div>,
        document.body,
      )}

      {/* Diverged branch strategy dialog (G1-02). */}
      {divergedOpen ? (
        <FormDialog
          secondary
          className="git-action-dialog"
          title={gt('divergedTitle')}
          description={gt('divergedDesc', { ahead: formatNumber(aheadCount), behind: formatNumber(behindCount) })}
          busy={busy}
          onClose={() => setDivergedOpen(false)}
        >
          {dirtyCount > 0 ? (
            <label className="git-dirty-check">
              <input
                type="checkbox"
                checked={divergedStash}
                onChange={event => setDivergedStash(event.target.checked)}
              />
              <span>{gt('dirtyPullDesc', { n: formatNumber(dirtyCount) })}</span>
            </label>
          ) : null}

          <div className="git-strategy-list">
            <button
              type="button"
              className="git-strategy-card"
              disabled={busy}
              onClick={() => {
                const useStash = dirtyCount > 0 && divergedStash;
                setDivergedOpen(false);
                if (useStash) void executeStashPullRestore('merge', true);
                else void executePull('merge', true);
              }}
            >
              <span className="git-strategy-card-title">
                <GitMerge size={15} aria-hidden="true" />
                <span>{gt('divergedMerge')}</span>
              </span>
              <span className="git-strategy-card-desc">
                {gt('divergedMergeHint', { behind: formatNumber(behindCount) })}
              </span>
            </button>

            <button
              type="button"
              className="git-strategy-card"
              disabled={busy}
              onClick={() => {
                const useStash = dirtyCount > 0 && divergedStash;
                setDivergedOpen(false);
                if (useStash) void executeStashPullRestore('rebase', true);
                else void executePull('rebase', true);
              }}
            >
              <span className="git-strategy-card-title">
                <GitPullRequestArrow size={15} aria-hidden="true" />
                <span>{gt('divergedRebase')}</span>
              </span>
              <span className="git-strategy-card-desc">
                {gt('divergedRebaseHint', { ahead: formatNumber(aheadCount) })}
              </span>
            </button>

            <button
              type="button"
              className="git-strategy-card"
              disabled={busy}
              onClick={() => {
                setDivergedOpen(false);
                void runAction('fetch');
              }}
            >
              <span className="git-strategy-card-title">
                <Download size={15} aria-hidden="true" />
                <span>{gt('divergedFetchOnly')}</span>
              </span>
              <span className="git-strategy-card-desc">{gt('divergedFetchOnlyHint')}</span>
            </button>
          </div>

          <div className="form-dialog-actions">
            <button type="button" className="relay-button-secondary min-h-10 px-4 text-sm" data-dialog-cancel onClick={() => setDivergedOpen(false)}>
              {gt('cancel')}
            </button>
          </div>
        </FormDialog>
      ) : null}

      {/* Dirty working tree pull confirmation offering "Stash, pull, restore" (G1-02). */}
      {dirtyPullModal ? (
        <FormDialog
          secondary
          className="git-action-dialog"
          title={gt('dirtyPullTitle')}
          description={gt('dirtyPullDesc', { n: formatNumber(dirtyCount) })}
          busy={busy}
          onClose={() => setDirtyPullModal(null)}
        >
          <div className="form-dialog-actions">
            <button type="button" className="relay-button-secondary min-h-10 px-4 text-sm" data-dialog-cancel onClick={() => setDirtyPullModal(null)}>
              {gt('cancel')}
            </button>
            <button
              type="button"
              className="relay-button-secondary min-h-10 px-4 text-sm"
              disabled={busy}
              onClick={() => {
                const { mode, pushAfter } = dirtyPullModal;
                setDirtyPullModal(null);
                void executePull(mode, pushAfter);
              }}
            >
              {gt('pullDirectly')}
            </button>
            <button
              type="button"
              className="relay-button-primary min-h-10 px-4 text-sm"
              disabled={busy}
              onClick={() => {
                const { mode, pushAfter } = dirtyPullModal;
                setDirtyPullModal(null);
                void executeStashPullRestore(mode, pushAfter);
              }}
            >
              {gt('stashPullRestore')}
            </button>
          </div>
        </FormDialog>
      ) : null}

      {/* Stash list dialog with Apply / Pop / Drop (drop confirmed) (G1-27). */}
      {stashDialogOpen ? (
        <FormDialog
          secondary
          className="git-action-dialog"
          title={gt('stashesTitle')}
          busy={busy}
          onClose={() => setStashDialogOpen(false)}
        >
          {stashesLoading && !stashes ? (
            <p className="thread-git-dim" role="status">{gt('stashesLoading')}</p>
          ) : stashesError ? (
            <div className="thread-git-popover-error">
              <span>{stashesError}</span>
              <ErrorMark message={stashesError} onRetry={loadStashes} />
            </div>
          ) : !stashes || stashes.length === 0 ? (
            <p className="thread-git-dim">{gt('stashesEmpty')}</p>
          ) : (
            <ul className="git-stash-list">
              {stashes.map((stash, idx) => (
                <li key={`${stash.name}:${stash.oid}`} className="git-stash-row">
                  <div className="git-stash-head">
                    <span className="git-stash-ref">{stash.name}</span>
                    {stash.createdAt ? (
                      <span className="git-stash-time">{formatGitRelative(stash.createdAt)}</span>
                    ) : null}
                  </div>
                  <p className="git-stash-subject">{stash.subject || stash.name}</p>
                  <div className="git-stash-actions">
                    <button
                      type="button"
                      className="git-stash-btn"
                      disabled={busy || offline}
                      onClick={() => {
                        void write('git/stashApply', { index: idx }).then(ok => {
                          if (ok) {
                            setFeedback(gt('doneStashApply'));
                            setStashDialogOpen(false);
                          }
                        }).catch(() => {});
                      }}
                    >
                      <ArchiveRestore size={13} aria-hidden="true" />
                      <span>{gt('stashApply')}</span>
                    </button>
                    <button
                      type="button"
                      className="git-stash-btn"
                      disabled={busy || offline}
                      onClick={() => {
                        void write('git/stashPop', { index: idx }).then(ok => {
                          if (ok) {
                            setFeedback(gt('doneStashPop'));
                            setStashDialogOpen(false);
                          }
                        }).catch(() => {});
                      }}
                    >
                      <History size={13} aria-hidden="true" />
                      <span>{gt('stashPopShort')}</span>
                    </button>
                    <button
                      type="button"
                      className="git-stash-btn is-danger"
                      disabled={busy || offline}
                      onClick={() => {
                        void confirmAsync({
                          title: gt('stashDropTitle'),
                          description: gt('stashDropConfirm', { name: stash.name, subject: stash.subject || stash.name }),
                          confirmLabel: gt('stashDrop'),
                          tone: 'danger',
                        }).then(confirmed => {
                          if (!confirmed) return;
                          return write('git/stashDrop', { index: idx }).then(ok => {
                            if (ok) {
                              setFeedback(gt('doneStashDrop'));
                              loadStashes();
                            }
                          }).catch(() => {});
                        });
                      }}
                    >
                      <Trash2 size={13} aria-hidden="true" />
                      <span>{gt('stashDrop')}</span>
                    </button>
                  </div>
                </li>
              ))}
            </ul>
          )}

          <div className="form-dialog-actions">
            <button type="button" className="relay-button-secondary min-h-10 px-4 text-sm" data-dialog-cancel onClick={() => setStashDialogOpen(false)}>
              {gt('cancel')}
            </button>
          </div>
        </FormDialog>
      ) : null}
    </div>
  );
}

export interface CommitBoxProps {
  stagedCount: number;
  unstagedCount: number;
  conflictedCount?: number | undefined;
  offline?: boolean | undefined;
  status: GitStatus | null;
  message: string;
  onMessageChange: (next: string) => void;
  mode: CommitBoxMode;
  onModeChange: (next: CommitBoxMode) => void;
  textareaRef: RefObject<HTMLTextAreaElement | null>;
  busy: boolean;
  generating: boolean;
  generatingLabel?: string | undefined;
  onCancelGenerate?: (() => void) | undefined;
  /** Unified inline GitNotice rendered by ThreadGitPanel (commit, hook, push, or generation errors). */
  commitNotice?: ReactNode | undefined;
  /** Standalone fallback error record (used only when commitNotice is not supplied). */
  commitError?: GitWriteErrorRecord | null | undefined;
  onClearCommitError?: (() => void) | undefined;
  /** True when the panel's prioritized GitNotice slot is already displaying the detached-HEAD notice + CTA. */
  detachedNoticeShown?: boolean | undefined;
  generationSourceLabel?: string | undefined;
  generatedBy?: string | null | undefined;
  onOpenGenerationSettings?: (() => void) | undefined;
  onCreateBranchHere?: (() => void) | undefined;
  onForcePushLease?: (() => void) | undefined;
  onGenerate: () => void;
  onSubmit: (options?: { mode?: CommitBoxMode; pushAfter?: boolean; forceWithLease?: boolean }) => Promise<void>;
}

/**
 * The single commit control in the Git panel (G1-05, G1-10, G1-11, G1-14):
 * - Collapses to one line when the tree is clean (with quick "Amend last commit" trigger)
 * - Coordinates with the panel's detached-HEAD GitNotice so there is one warning & one CTA,
 *   while demoting the commit submit button and confirming before committing on detached HEAD
 * - Pre-fills the last commit message on Amend, names the rewritten commit, and warns if already pushed
 * - Clearly separates mode toggles (Commit / Amend) from immediate actions (Commit & push)
 * - Blocks cleanly with visible reasons when unresolved conflicts or offline state exist
 * - Renders hook rejections and commit/generation errors through the unified GitNotice component
 */
export function CommitBox({
  stagedCount,
  unstagedCount,
  conflictedCount = 0,
  offline = false,
  status,
  message,
  onMessageChange,
  mode,
  onModeChange,
  textareaRef,
  busy,
  generating,
  generatingLabel,
  onCancelGenerate,
  commitNotice,
  commitError,
  onClearCommitError,
  detachedNoticeShown = false,
  generationSourceLabel,
  generatedBy,
  onOpenGenerationSettings,
  onCreateBranchHere,
  onForcePushLease,
  onGenerate,
  onSubmit,
}: CommitBoxProps) {
  useI18n();
  const reasonId = useId();
  const [menuOpen, setMenuOpen] = useState(false);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const menuRef = useRef<HTMLDivElement>(null);
  const closeMenu = useCallback((restore = false) => {
    setMenuOpen(false);
    if (restore) triggerRef.current?.focus();
  }, []);
  const pos = usePortalMenu(menuOpen, triggerRef, menuRef, closeMenu);

  const detached = Boolean(status && !status.branch);
  const hasUpstream = Boolean(status?.upstream);
  const ahead = status?.ahead ?? 0;
  const behind = status?.behind ?? 0;
  const hasHead = Boolean(status?.head);
  const resolvedConflictedCount = conflictedCount || conflictedPathsFromStatus(status).length;

  const state = resolveCommitBoxState({
    stagedCount,
    unstagedCount,
    conflictedCount: resolvedConflictedCount,
    offline,
    message,
    mode,
    busy: busy || generating,
    detached,
    hasUpstream,
    ahead,
    behind,
    hasHead,
    hasConflicts: resolvedConflictedCount > 0,
  });

  const enterAmendMode = () => {
    onModeChange('amend');
    if (!message.trim()) {
      const prefill = status?.headMessage?.trim() || status?.headSubject?.trim() || '';
      if (prefill) onMessageChange(prefill);
    }
    queueMicrotask(() => textareaRef.current?.focus());
  };

  const exitAmendMode = () => {
    onModeChange('commit');
  };

  const handleSubmit = async (options?: { mode?: CommitBoxMode; pushAfter?: boolean; forceWithLease?: boolean }) => {
    const activeMode = options?.mode ?? mode;
    if (detached && activeMode !== 'amend') {
      const ok = await confirmAsync({
        title: gt('detachedCommitConfirmTitle'),
        description: gt('detachedCommitConfirmBody'),
        confirmLabel: gt('commitOnDetached'),
        tone: 'danger',
      });
      if (!ok) return;
    }
    if (options?.forceWithLease && status?.branch && status.upstream) {
      const confirmed = await confirmAsync({
        title: gt('forcePushTitle'),
        description: gt('forcePushConfirm', { branch: status.branch, upstream: status.upstream }),
        confirmLabel: gt('forcePushAction'),
        tone: 'danger',
      });
      if (!confirmed) return;
    }
    await onSubmit(options);
  };

  const shortHead = status?.head ? status.head.slice(0, 7) : '';

  // Standalone fallback notice via unified GitNotice + formatGitError (when ThreadGitPanel didn't supply commitNotice).
  const resolvedCommitNotice = commitNotice ?? (commitError && !offline ? (() => {
    const formatted = formatGitError(commitError.error, {
      action: commitError.action === 'git/push' ? 'commitAndPush' : 'commit',
    });
    const actions: GitNoticeAction[] = [];
    if (formatted.kind === 'rejectedPush' && onForcePushLease && commitError.justAmended) {
      actions.push({
        id: 'force-push-lease',
        label: gt('forcePushLease'),
        tone: 'danger',
        onClick: onForcePushLease,
      });
    }
    return (
      <GitNotice
        compact
        tone="danger"
        testId="git-commit-notice"
        title={formatted.title}
        body={formatted.body}
        details={formatted.details}
        defaultDetailsOpen={formatted.kind === 'hook'}
        actions={actions}
        onDismiss={onClearCommitError}
      />
    );
  })() : null);

  // Clean working tree collapses CommitBox to one line (G1-10).
  if (state.collapsed) {
    if (!status) return null;
    return (
      <div className="git-commit-collapsed-wrap">
        {detached && !detachedNoticeShown ? (
          <div className="git-commit-banner" data-tone="warn" role="status" data-testid="git-detached-warning">
            <div className="git-commit-banner-head">
              <span className="git-commit-banner-title">
                <AlertTriangle size={13} aria-hidden="true" />
                <span>{shortHead ? gt('detachedWarningTitle', { sha: shortHead }) : gt('detachedWarningTitleNoSha')}</span>
              </span>
              {onCreateBranchHere ? (
                <button type="button" className="git-commit-banner-cta" onClick={onCreateBranchHere}>
                  <GitBranchPlus size={12} aria-hidden="true" />
                  <span>{gt('createBranchHere')}</span>
                </button>
              ) : null}
            </div>
          </div>
        ) : null}
        {resolvedCommitNotice}
        <div className="git-commit-collapsed" data-testid="git-commit-collapsed">
          <span className="git-commit-collapsed-label">
            <Check size={13} aria-hidden="true" />
            <span>{gt('commitCleanOneLine')}</span>
          </span>
          {hasHead ? (
            <button
              type="button"
              className="git-commit-collapsed-btn"
              disabled={busy || generating || offline}
              onClick={enterAmendMode}
            >
              {gt('amend')}
            </button>
          ) : null}
        </div>
      </div>
    );
  }

  const hasAnyFiles = stagedCount > 0 || unstagedCount > 0;
  const generateLabel = generationSourceLabel
    ? gt('generateMessageWith', { source: generationSourceLabel })
    : gt('generateMessage');
  const blockedVisibleReason = (resolvedConflictedCount > 0 || offline) && Boolean(state.disabledReason);
  const needsMessageHint = !blockedVisibleReason && state.disabled && !busy && !generating && !message.trim() && (hasAnyFiles || mode === 'amend');
  const showInlineReason = (blockedVisibleReason || needsMessageHint) && Boolean(state.disabledReason);
  const showUnavailableMark = state.disabled && Boolean(state.disabledReason) && !busy && !generating && !showInlineReason;

  return (
    <form
      className="thread-git-commit-box"
      onSubmit={event => {
        event.preventDefault();
        if (!state.disabled) void handleSubmit();
      }}
    >
      {/* Detached HEAD warning + Create a branch here FIRST when not already shown in the top GitNotice slot (G1-11). */}
      {detached && !detachedNoticeShown ? (
        <div className="git-commit-banner" data-tone="warn" role="status" data-testid="git-detached-warning">
          <div className="git-commit-banner-head">
            <span className="git-commit-banner-title">
              <AlertTriangle size={13} aria-hidden="true" />
              <span>{shortHead ? gt('detachedWarningTitle', { sha: shortHead }) : gt('detachedWarningTitleNoSha')}</span>
            </span>
          </div>
          <p className="git-commit-banner-body">{gt('detachedWarningBody')}</p>
          {onCreateBranchHere ? (
            <div className="git-commit-banner-actions">
              <button type="button" className="git-commit-banner-cta" onClick={onCreateBranchHere}>
                <GitBranchPlus size={13} aria-hidden="true" />
                <span>{gt('createBranchHere')}</span>
              </button>
            </div>
          ) : null}
        </div>
      ) : null}

      {/* Amend banner showing exact rewritten commit & already-pushed warning (G1-14). */}
      {mode === 'amend' ? (
        <div className="git-commit-banner" data-tone={state.amendAlreadyPushed ? 'warn' : 'info'} data-testid="git-amend-banner">
          <div className="git-commit-banner-head">
            <span className="git-commit-banner-title">
              <GitCommitHorizontal size={13} aria-hidden="true" />
              <span>{gt('amendingBanner', { sha: shortHead || 'HEAD' })}</span>
            </span>
            <button type="button" className="git-commit-collapsed-btn" onClick={exitAmendMode}>
              {gt('cancelAmend')}
            </button>
          </div>
          {status?.headSubject ? (
            <p className="git-commit-banner-subject" title={status.headSubject}>
              {status.headSubject}
            </p>
          ) : null}
          {state.amendAlreadyPushed && status?.upstream ? (
            <p className="git-commit-banner-body">
              {gt('amendAlreadyPushedWarn', { upstream: status.upstream })}
            </p>
          ) : null}
        </div>
      ) : null}

      <div className="thread-git-commit-field">
        <textarea
          ref={textareaRef}
          rows={2}
          disabled={offline}
          aria-label={gt('commitMessage')}
          placeholder={gt('commitMessagePlaceholder')}
          value={message}
          onChange={event => onMessageChange(event.target.value)}
          onKeyDown={event => {
            if (matchesSendModKey(event) && event.key === 'Enter' && !event.nativeEvent.isComposing && !state.disabled) {
              event.preventDefault();
              void handleSubmit();
            }
          }}
        />
        <button
          type="button"
          className="thread-git-generate-btn"
          aria-label={generateLabel}
          title={offline
            ? gt('offlineReason')
            : resolvedConflictedCount > 0
              ? (resolvedConflictedCount === 1 ? gt('commitBlockedByConflictOne') : gt('commitBlockedByConflicts', { n: formatNumber(resolvedConflictedCount) }))
              : hasAnyFiles ? generateLabel : gt('noChangesToCommit')}
          disabled={busy || generating || offline || resolvedConflictedCount > 0 || !hasAnyFiles}
          aria-busy={generating || undefined}
          onClick={onGenerate}
        >
          <Sparkles size={14} aria-hidden="true" />
        </button>
      </div>

      <div className="thread-git-commit-bar-row">
        <div className="thread-git-commit-split" data-detached={state.isDetachedWarning || undefined}>
          <button
            type="submit"
            className="thread-git-commit-submit"
            disabled={state.disabled}
            aria-describedby={showInlineReason ? reasonId : undefined}
            title={state.disabledReason}
          >
            <span>{state.label}</span>
          </button>
          <button
            ref={triggerRef}
            type="button"
            className="thread-git-commit-caret"
            aria-label={gt('commitOptions')}
            title={offline ? gt('offlineReason') : gt('commitOptions')}
            aria-haspopup="menu"
            aria-expanded={menuOpen}
            disabled={busy || generating || offline || resolvedConflictedCount > 0}
            onClick={() => setMenuOpen(value => !value)}
          >
            <ChevronDown size={14} aria-hidden="true" />
          </button>
        </div>
        {showUnavailableMark && state.disabledReason ? (
          <ErrorMark kind="unavailable" announce={false} message={state.disabledReason} />
        ) : null}
      </div>

      {showInlineReason && state.disabledReason ? (
        <p id={reasonId} className="thread-git-commit-reason">
          {state.disabledReason}
        </p>
      ) : null}

      {generating ? (
        <div className="thread-git-commit-generating" role="status">
          <span>{generatingLabel ?? gt('generatingDefault')}</span>
          {onCancelGenerate ? (
            <button type="button" className="thread-git-commit-cancel-link" onClick={onCancelGenerate}>
              {gt('cancel')}
            </button>
          ) : null}
        </div>
      ) : null}

      {/* Inline commit / hook / generation notice via unified GitNotice (G1-05, G1-13). */}
      {resolvedCommitNotice}

      {generatedBy ? (
        <p className="thread-git-commit-meta-line">
          <span>{gt('generatedBy', { source: generatedBy })}</span>
          {onOpenGenerationSettings ? (
            <>
              <span aria-hidden="true">·</span>
              <button type="button" className="thread-git-commit-change-link" onClick={onOpenGenerationSettings}>
                {gt('changeGenerationSource')}
              </button>
            </>
          ) : null}
        </p>
      ) : null}

      {/* Menu visibly distinguishes Modes (radio toggles) vs Actions (immediate execution) (G1-10). */}
      {menuOpen && pos && createPortal(
        <div
          ref={menuRef}
          className="managed-menu thread-git-commit-menu"
          role="menu"
          aria-label={gt('commitOptions')}
          data-theme-effective={document.documentElement.dataset.themeEffective}
          style={pos}
        >
          <div className="git-menu-heading" role="presentation">{gt('commitMenuModes')}</div>
          <div className="managed-menu-row" role="none">
            <button
              type="button"
              role="menuitemradio"
              aria-checked={mode === 'commit'}
              onClick={() => {
                closeMenu(true);
                exitAmendMode();
              }}
            >
              <span className="managed-menu-label">{gt('commitOnlyMode')}</span>
              {mode === 'commit' ? <Check className="managed-menu-check" aria-hidden="true" /> : null}
            </button>
          </div>
          <div className="managed-menu-row" role="none">
            <button
              type="button"
              role="menuitemradio"
              aria-checked={mode === 'amend'}
              disabled={!hasHead}
              onClick={() => {
                closeMenu(true);
                enterAmendMode();
              }}
            >
              <span className="managed-menu-label">{gt('amend')}</span>
              {mode === 'amend' ? <Check className="managed-menu-check" aria-hidden="true" /> : null}
            </button>
          </div>

          <div className="managed-menu-row" role="none" data-separated="true">
            <span role="separator" className="sr-only" />
            <div className="git-menu-heading" role="presentation">{gt('commitMenuActions')}</div>
          </div>
          <div className="managed-menu-row" role="none">
            <button
              type="button"
              role="menuitem"
              className={state.immediatePushNeedsForceLease ? 'git-menu-item-danger' : undefined}
              disabled={!state.canImmediatePush}
              onClick={() => {
                closeMenu(true);
                void handleSubmit({
                  mode,
                  pushAfter: true,
                  forceWithLease: state.immediatePushNeedsForceLease,
                });
              }}
            >
              <span className="managed-menu-icon" aria-hidden="true">
                {state.immediatePushNeedsForceLease
                  ? <ShieldAlert size={14} />
                  : hasUpstream
                    ? <ArrowUpFromLine size={14} />
                    : <CloudUpload size={14} />}
              </span>
              <span className="managed-menu-label">{state.immediatePushLabel}</span>
            </button>
            {!state.canImmediatePush && state.immediatePushDisabledReason ? (
              <ErrorMark kind="unavailable" announce={false} message={state.immediatePushDisabledReason} />
            ) : null}
          </div>
        </div>,
        document.body,
      )}
    </form>
  );
}
