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
  X,
} from 'lucide-react';
import { confirmAsync, CopyButton, ErrorMark, matchesSendModKey, useMenuKeyboard } from '@pockymoe/thread-ui';
import { formatNumber, useI18n } from '@pockymoe/thread-ui/i18n';
import { fetchGitStashes, gitWrite, type GitStash, type GitStatus } from '../../lib/gitApi';
import { gitText as gt } from '../../lib/gitI18n';
import { FormDialog } from '../FormDialog';
import { formatGitRelative } from './gitModel';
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
  setFeedback: (note: string) => void;
  setFailed: (err: unknown, action?: string, justAmended?: boolean) => void;
  setCommitFailed: (err: unknown, action?: string, justAmended?: boolean) => void;
  markFetched: () => void;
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
    default: return gt('saved');
  }
}

export function useGitWrite(
  threadId: string,
  workingCopyId: string,
  deviceId: string | null | undefined,
  running: boolean,
  refresh: () => void,
  context?: {
    status?: GitStatus | null | undefined;
    unstagedStats?: ReadonlyMap<string, PatchFile> | undefined;
  },
): GitWriteState {
  const [busy, setBusy] = useState(false);
  const [busyLabel, setBusyLabel] = useState<string | null>(null);
  const [successNote, setSuccessNote] = useState<string | null>(null);
  const [errorRecord, setErrorRecord] = useState<GitWriteErrorRecord | null>(null);
  const [commitError, setCommitError] = useState<GitWriteErrorRecord | null>(null);
  const [lastFetchedAt, setLastFetchedAt] = useState<string | null>(() => readLastFetch(workingCopyId));
  const busyRef = useRef(false);
  const accepted = useRef(false);
  const timer = useRef<number | null>(null);
  const contextRef = useRef(context);
  contextRef.current = context;

  const currentBranch = context?.status?.branch ?? null;

  useEffect(() => {
    accepted.current = false;
    setLastFetchedAt(readLastFetch(workingCopyId));
    setErrorRecord(null);
    setCommitError(null);
  }, [running, threadId, workingCopyId]);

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
    if (running && !accepted.current) {
      if (!await confirmAsync({ title: 'Git', description: gt('runningConfirm'), confirmLabel: gt('continue') })) return;
      accepted.current = true;
    }
    if (action === 'git/discard' && !options.skipConfirm) {
      const paths = Array.isArray(input.paths) ? input.paths.map(String) : undefined;
      const patch = typeof input.patch === 'string' ? input.patch : undefined;
      const conf = buildDiscardConfirmation({
        paths,
        patch,
        status: contextRef.current?.status,
        unstagedStats: contextRef.current?.unstagedStats,
      });
      if (!await confirmAsync(conf)) return;
    }
    busyRef.current = true;
    setBusy(true);
    setBusyLabel(runningLabelFor(action, input));
    if (action === 'git/commit') setCommitError(null);
    else setErrorRecord(null);
    setSuccessNote(null);
    try {
      const result = await gitWrite(
        threadId,
        action,
        { ...input, workingCopyId, confirmRunning: running && accepted.current },
        deviceId,
      );
      if (action === 'git/fetch' || action === 'git/pull') markFetched();
      refresh();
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
    setFeedback,
    setFailed,
    setCommitFailed,
    markFetched,
  };
}

export interface GitInlineErrorProps {
  record: GitWriteErrorRecord;
  note?: string | undefined;
  onDismiss: () => void;
  onStashPullRestore?: (() => void) | undefined;
  onChooseStrategy?: (() => void) | undefined;
  onForcePushLease?: (() => void) | undefined;
  onPullFirst?: (() => void) | undefined;
}

/**
 * Plain-language inline error block rendered next to the control that caused it
 * (G1-02, G1-05, G1-14): shows readable hook output directly when a hook blocks
 * commit/push, and tucks raw Git stderr behind a "Details" disclosure otherwise.
 */
export function GitInlineError({
  record,
  note,
  onDismiss,
  onStashPullRestore,
  onChooseStrategy,
  onForcePushLease,
  onPullFirst,
}: GitInlineErrorProps) {
  useI18n();
  const formatted = formatGitActionError(record.error, {
    action: record.action,
    justAmended: record.justAmended,
  });

  return (
    <div className="git-inline-error" role="alert" data-error-kind={formatted.kind}>
      <div className="git-inline-error-head">
        <span className="git-inline-error-title">
          <AlertTriangle size={14} aria-hidden="true" />
          <span>{note ? `${note} ${formatted.title}` : formatted.title}</span>
        </span>
        <button
          type="button"
          className="git-inline-error-dismiss"
          aria-label={gt('dismissError')}
          title={gt('dismissError')}
          onClick={onDismiss}
        >
          <X size={13} aria-hidden="true" />
        </button>
      </div>

      <p className="git-inline-error-hint">{formatted.hint}</p>

      {formatted.hookOutput ? (
        <div className="git-hook-output-wrap">
          <div className="git-hook-output-bar">
            <span>{gt('hookOutputLabel')}</span>
            <CopyButton value={formatted.hookOutput} label={gt('errorDetailsToggle')} />
          </div>
          <pre className="git-hook-output">{formatted.hookOutput}</pre>
        </div>
      ) : null}

      {(formatted.recovery === 'stashPullRestore' && onStashPullRestore)
      || (formatted.recovery === 'chooseStrategy' && onChooseStrategy)
      || (formatted.recovery === 'forcePushLease' && onForcePushLease)
      || (formatted.recovery === 'pullFirst' && onPullFirst) ? (
        <div className="git-inline-error-actions">
          {formatted.recovery === 'stashPullRestore' && onStashPullRestore ? (
            <button type="button" className="thread-git-button" onClick={onStashPullRestore}>
              <ArchiveRestore size={13} aria-hidden="true" />
              <span>{gt('stashPullRestore')}</span>
            </button>
          ) : null}
          {formatted.recovery === 'chooseStrategy' && onChooseStrategy ? (
            <button type="button" className="thread-git-button" onClick={onChooseStrategy}>
              <ArrowUpDown size={13} aria-hidden="true" />
              <span>{gt('chooseCombineStrategy')}</span>
            </button>
          ) : null}
          {formatted.recovery === 'forcePushLease' && onForcePushLease ? (
            <button type="button" className="git-stash-btn is-danger" onClick={onForcePushLease}>
              <ShieldAlert size={13} aria-hidden="true" />
              <span>{gt('forcePushLease')}</span>
            </button>
          ) : null}
          {formatted.recovery === 'pullFirst' && onPullFirst ? (
            <button type="button" className="thread-git-button" onClick={onPullFirst}>
              <ArrowDownToLine size={13} aria-hidden="true" />
              <span>{gt('pull')}</span>
            </button>
          ) : null}
        </div>
      ) : null}

      {!formatted.hookOutput && formatted.rawDetail ? (
        <details className="git-err-details">
          <summary>{gt('errorDetailsToggle')}</summary>
          <div className="git-err-details-body">
            <div className="git-hook-output-wrap">
              <div className="git-hook-output-bar">
                <span>Git</span>
                <CopyButton value={formatted.rawDetail} label={gt('errorDetailsToggle')} />
              </div>
              <pre className="git-hook-output">{formatted.rawDetail}</pre>
            </div>
          </div>
        </details>
      ) : null}
    </div>
  );
}

function primaryIcon(kind: RemoteSyncActionKind) {
  switch (kind) {
    case 'publish': return <CloudUpload size={14} aria-hidden="true" />;
    case 'pull': return <ArrowDownToLine size={14} aria-hidden="true" />;
    case 'push': return <ArrowUpFromLine size={14} aria-hidden="true" />;
    case 'sync': return <ArrowUpDown size={14} aria-hidden="true" />;
    case 'upToDate': return <Check size={14} aria-hidden="true" />;
    case 'detached': return <AlertTriangle size={14} aria-hidden="true" />;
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
  forcePushSuggested?: boolean | undefined;
  onClearForcePushSuggestion?: (() => void) | undefined;
  onOpenNewBranch: () => void;
  onRefresh?: (() => void) | undefined;
}

/**
 * Header line 2 (G1-02, G1-10, G1-12, G1-14, G1-27):
 * Remote sync split button ONLY (never duplicates Commit), keeping ahead/behind
 * visible even when the working tree is dirty, with diverged-branch strategy
 * chooser, dirty-tree "stash, pull, restore", force-with-lease confirmation,
 * and stash list management.
 */
export function GitSplitAction({
  threadId,
  workingCopyId,
  deviceId,
  hasRepository,
  status,
  gitWriteState,
  spinner,
  forcePushSuggested = false,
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

  const primary = resolveRemoteSyncAction({ hasRepository, status, busy });
  const menuItems = buildRemoteSyncMenuItems({ hasRepository, status, busy, forcePushSuggested });
  const dirtyCount = status?.files.length ?? 0;

  const loadStashes = useCallback(() => {
    if (!workingCopyId) return;
    setStashesLoading(true);
    setStashesError(null);
    void fetchGitStashes(threadId, workingCopyId, deviceId)
      .then(result => setStashes(result.stashes))
      .catch(caught => setStashesError(caught instanceof Error ? caught.message : String(caught)))
      .finally(() => setStashesLoading(false));
  }, [threadId, workingCopyId, deviceId]);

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
      // A pull ending in conflicts leaves the repo in conflict state; refresh so state UI renders it.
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
      onRefresh?.();
      const formatted = formatGitActionError(caught, { action: 'git/stashPop' });
      setFailed(new Error(`${gt('stashPopConflictAfterPull')}\n${formatted.rawDetail}`), 'git/stashPop');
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

  const buttonText = busy && busyLabel ? busyLabel : successNote ? successNote : primary.label;
  const buttonTone = primary.kind !== 'disabled' && primary.kind !== 'upToDate' && primary.kind !== 'detached' && !successNote
    ? 'primary'
    : 'quiet';

  // Status hint beside the remote sync button: always show uncommitted count alongside remote status (G1-12).
  const actionHintParts: string[] = [];
  if (status && !busy && !successNote && primary.kind !== 'disabled') {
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

  return (
    <div className="git-sync-wrap">
      <div className="thread-git-action-line">
        <div ref={splitRef} className="thread-git-split" data-tone={buttonTone} data-success={Boolean(successNote) || undefined}>
          <button
            type="button"
            className="thread-git-split-main"
            disabled={primary.disabled && !busy}
            aria-busy={busy || undefined}
            title={primary.disabled && primary.reason ? primary.reason : undefined}
            onClick={onPrimaryClick}
          >
            {busy ? spinner : successNote ? <Check size={14} aria-hidden="true" className="thread-git-ok-icon" /> : primaryIcon(primary.kind)}
            <span className="thread-git-split-label">{buttonText}</span>
          </button>
          <button
            ref={triggerRef}
            type="button"
            className="thread-git-split-caret"
            aria-label={gt('moreGitActions')}
            title={gt('moreGitActions')}
            aria-haspopup="menu"
            aria-expanded={menuOpen}
            disabled={!hasRepository || busy}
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

        {actionHint ? (
          <span className="thread-git-action-hint" title={lastFetchedAt ? `${actionHint} (${lastFetchedAt})` : actionHint}>
            {actionHint}
          </span>
        ) : null}

        {(primary.kind === 'disabled' || primary.kind === 'detached') && primary.reason && !errorRecord ? (
          <ErrorMark kind="unavailable" announce={false} message={primary.reason} />
        ) : null}
      </div>

      {errorRecord ? (
        <div className="git-sync-error-slot">
          <GitInlineError
            record={errorRecord}
            onDismiss={clearError}
            onStashPullRestore={() => {
              clearError();
              void executeStashPullRestore(lastPullMode, lastPullPushAfter);
            }}
            onChooseStrategy={() => {
              clearError();
              setDivergedStash(dirtyCount > 0);
              setDivergedOpen(true);
            }}
            onForcePushLease={status?.upstream && status.branch ? () => {
              clearError();
              void runForcePushWithLease();
            } : undefined}
            onPullFirst={status?.upstream && status.branch ? () => {
              clearError();
              if (aheadCount > 0 && behindCount > 0) {
                setDivergedStash(dirtyCount > 0);
                setDivergedOpen(true);
              } else {
                startPull('ffOnly', false);
              }
            } : undefined}
          />
        </div>
      ) : null}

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
                      disabled={busy}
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
                      disabled={busy}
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
                      disabled={busy}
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
  status: GitStatus | null;
  message: string;
  onMessageChange: (next: string) => void;
  mode: CommitBoxMode;
  onModeChange: (next: CommitBoxMode) => void;
  textareaRef: RefObject<HTMLTextAreaElement | null>;
  busy: boolean;
  generating: boolean;
  commitError?: GitWriteErrorRecord | null | undefined;
  commitErrorNote?: string | undefined;
  onClearCommitError?: (() => void) | undefined;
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
 * - Warns on detached HEAD and offers "Create a branch here" first
 * - Pre-fills the last commit message on Amend, names the rewritten commit, and warns if already pushed
 * - Clearly separates mode toggles (Commit / Amend) from immediate actions (Commit & push)
 * - Shows hook rejections and commit errors directly beside the commit box
 */
export function CommitBox({
  stagedCount,
  unstagedCount,
  status,
  message,
  onMessageChange,
  mode,
  onModeChange,
  textareaRef,
  busy,
  generating,
  commitError,
  commitErrorNote,
  onClearCommitError,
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
  const hasConflicts = Boolean(status?.conflicted?.length);

  const state = resolveCommitBoxState({
    stagedCount,
    unstagedCount,
    message,
    mode,
    busy: busy || generating,
    detached,
    hasUpstream,
    ahead,
    behind,
    hasHead,
    hasConflicts,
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

  // Clean working tree collapses CommitBox to one line (G1-10).
  if (state.collapsed) {
    if (!status) return null;
    return (
      <div className="git-commit-collapsed-wrap">
        {detached ? (
          <div className="git-commit-banner" data-tone="warn" role="status">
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
        {commitError && onClearCommitError ? (
          <GitInlineError
            record={commitError}
            note={commitErrorNote}
            onDismiss={onClearCommitError}
            onForcePushLease={onForcePushLease}
          />
        ) : null}
        <div className="git-commit-collapsed" data-testid="git-commit-collapsed">
          <span className="git-commit-collapsed-label">
            <Check size={13} aria-hidden="true" />
            <span>{gt('commitCleanOneLine')}</span>
          </span>
          {hasHead ? (
            <button
              type="button"
              className="git-commit-collapsed-btn"
              disabled={busy || generating}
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
  const needsMessageHint = state.disabled && !busy && !generating && !message.trim() && (hasAnyFiles || mode === 'amend');
  const showUnavailableMark = state.disabled && Boolean(state.disabledReason) && !busy && !generating && !needsMessageHint;

  return (
    <form
      className="thread-git-commit-box"
      onSubmit={event => {
        event.preventDefault();
        if (!state.disabled) void handleSubmit();
      }}
    >
      {/* Detached HEAD warning + Create a branch here FIRST (G1-11). */}
      {detached ? (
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

      {/* Inline commit / hook error directly beside the commit box (G1-05). */}
      {commitError && onClearCommitError ? (
        <GitInlineError
          record={commitError}
          note={commitErrorNote}
          onDismiss={onClearCommitError}
          onForcePushLease={onForcePushLease}
        />
      ) : null}

      <div className="thread-git-commit-field">
        <textarea
          ref={textareaRef}
          rows={2}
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
          title={hasAnyFiles ? generateLabel : gt('noChangesToCommit')}
          disabled={busy || generating || !hasAnyFiles}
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
            aria-describedby={needsMessageHint ? reasonId : undefined}
            title={state.disabledReason}
          >
            <span>{state.label}</span>
          </button>
          <button
            ref={triggerRef}
            type="button"
            className="thread-git-commit-caret"
            aria-label={gt('commitOptions')}
            title={gt('commitOptions')}
            aria-haspopup="menu"
            aria-expanded={menuOpen}
            disabled={busy || generating}
            onClick={() => setMenuOpen(value => !value)}
          >
            <ChevronDown size={14} aria-hidden="true" />
          </button>
        </div>
        {showUnavailableMark && state.disabledReason ? (
          <ErrorMark kind="unavailable" announce={false} message={state.disabledReason} />
        ) : null}
      </div>

      {needsMessageHint && state.disabledReason ? (
        <p id={reasonId} className="thread-git-commit-reason">
          {state.disabledReason}
        </p>
      ) : null}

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
