import { useCallback, useEffect, useId, useLayoutEffect, useRef, useState, type ReactNode, type RefObject } from 'react';
import { createPortal } from 'react-dom';
import {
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
  Sparkles,
} from 'lucide-react';
import { confirmAsync, ErrorMark, matchesSendModKey, useMenuKeyboard } from '@pockymoe/thread-ui';
import { formatNumber, useI18n } from '@pockymoe/thread-ui/i18n';
import { gitWrite, type GitStatus } from '../../lib/gitApi';
import { gitText as gt } from '../../lib/gitI18n';
import {
  buildGitActionMenuItems,
  formatGitRelative,
  resolveCommitButton,
  resolvePrimaryGitAction,
  type CommitMode,
  type GitActionMenuEntry,
  type GitPrimaryActionKind,
} from './gitModel';

export type Write = (action: string, input?: Record<string, unknown>, options?: { skipConfirm?: boolean; silent?: boolean }) => Promise<unknown>;

export interface GitWriteState {
  write: Write;
  busy: boolean;
  busyLabel: string | null;
  successNote: string | null;
  error: unknown;
  lastFetchedAt: string | null;
  clearError: () => void;
  clearFeedback: () => void;
  setFeedback: (note: string) => void;
  setFailed: (err: unknown) => void;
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
    case 'git/push': return input.setUpstream ? gt('runningPublish') : gt('runningPush');
    case 'git/commit': return gt('runningCommit');
    case 'git/stashPush': return gt('runningStash');
    case 'git/stashPop': return gt('runningStashPop');
    case 'git/checkout': return gt('runningCheckout');
    case 'git/branchCreate': return gt('runningBranchCreate');
    case 'git/abort': return gt('runningAbort');
    default: return gt('saved');
  }
}

export interface UseGitWriteOptions {
  offline?: boolean | undefined;
  onStatus?: ((status: GitStatus) => void) | undefined;
  onAfterWrite?: ((hadStatus: boolean) => void) | undefined;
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
  const [error, setError] = useState<unknown>(null);
  const [lastFetchedAt, setLastFetchedAt] = useState<string | null>(() => readLastFetch(workingCopyId));
  const busyRef = useRef(false);
  const accepted = useRef(false);
  const timer = useRef<number | null>(null);

  const clearFeedback = useCallback(() => {
    if (timer.current !== null) {
      window.clearTimeout(timer.current);
      timer.current = null;
    }
    setSuccessNote(null);
  }, []);

  useEffect(() => {
    accepted.current = false;
    setLastFetchedAt(readLastFetch(workingCopyId));
  }, [running, threadId, workingCopyId]);

  useEffect(() => {
    setError(null);
    clearFeedback();
  }, [threadId, workingCopyId, clearFeedback]);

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

  const write: Write = async (action, input = {}, options = {}) => {
    if (busyRef.current) return;
    if (hookOptions?.offline) {
      const offlineErr = new Error(gt('offlineReason'));
      if (!options.silent) setError(offlineErr);
      throw offlineErr;
    }
    if (running && !accepted.current) {
      if (!await confirmAsync({ title: 'Git', description: gt('runningConfirm'), confirmLabel: gt('continue') })) return;
      accepted.current = true;
    }
    if (action === 'git/discard' && !options.skipConfirm) {
      const paths = Array.isArray(input.paths) ? input.paths : null;
      const desc = paths && paths.length > 1 ? gt('discardAllConfirm', { n: formatNumber(paths.length) }) : gt('discardConfirm');
      if (!await confirmAsync({ title: gt('discard'), description: desc, confirmLabel: gt('discard'), tone: 'danger' })) return;
    }
    busyRef.current = true;
    setBusy(true);
    setBusyLabel(runningLabelFor(action, input));
    setError(null);
    clearFeedback();
    try {
      const result = await gitWrite(threadId, action, { ...input, workingCopyId, confirmRunning: running && accepted.current }, deviceId);
      if (action === 'git/fetch' || action === 'git/pull') markFetched();
      const nextStatus = result && typeof result === 'object' && 'status' in result
        ? (result as { status?: GitStatus }).status
        : undefined;
      if (nextStatus && hookOptions?.onStatus) {
        hookOptions.onStatus(nextStatus);
      }
      if (hookOptions?.onAfterWrite) {
        hookOptions.onAfterWrite(Boolean(nextStatus));
      } else {
        refresh();
      }
      return result;
    } catch (caught) {
      if (!options.silent) setError(caught);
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
    error,
    lastFetchedAt,
    clearError: () => setError(null),
    clearFeedback,
    setFeedback,
    setFailed: setError,
    markFetched,
  };
}

function primaryIcon(kind: GitPrimaryActionKind) {
  switch (kind) {
    case 'commit': return <GitCommitHorizontal size={14} aria-hidden="true" />;
    case 'publish': return <CloudUpload size={14} aria-hidden="true" />;
    case 'pull': return <ArrowDownToLine size={14} aria-hidden="true" />;
    case 'push': return <ArrowUpFromLine size={14} aria-hidden="true" />;
    case 'sync': return <ArrowUpDown size={14} aria-hidden="true" />;
    case 'upToDate': return <Check size={14} aria-hidden="true" />;
    default: return <GitCommitHorizontal size={14} aria-hidden="true" />;
  }
}

function menuIcon(id: GitActionMenuEntry['id']) {
  switch (id) {
    case 'fetch': return <Download size={14} aria-hidden="true" />;
    case 'pull': return <ArrowDownToLine size={14} aria-hidden="true" />;
    case 'push': return <ArrowUpFromLine size={14} aria-hidden="true" />;
    case 'stashPush': return <Archive size={14} aria-hidden="true" />;
    case 'stashPop': return <ArchiveRestore size={14} aria-hidden="true" />;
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
    const width = size?.width ?? 230;
    const height = size?.height ?? 240;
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

export interface GitSplitActionProps {
  hasRepository: boolean;
  status: GitStatus | null;
  commitMessage: string;
  gitWriteState: GitWriteState;
  spinner: ReactNode;
  offline?: boolean | undefined;
  hideInlineError?: boolean | undefined;
  onFocusCommit: () => void;
  onCommitNow: () => Promise<void>;
  onOpenNewBranch: () => void;
  onRunSync: () => Promise<void>;
}

/**
 * Header line 2: one context-aware split button plus a full named menu of all
 * Git actions (fetch, pull, push, stash, pop stash, new branch…).
 */
export function GitSplitAction({
  hasRepository,
  status,
  commitMessage,
  gitWriteState,
  spinner,
  offline = false,
  hideInlineError = false,
  onFocusCommit,
  onCommitNow,
  onOpenNewBranch,
  onRunSync,
}: GitSplitActionProps) {
  useI18n();
  const { write, busy, busyLabel, successNote, error, lastFetchedAt, setFeedback } = gitWriteState;
  const splitRef = useRef<HTMLDivElement>(null);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const menuRef = useRef<HTMLDivElement>(null);
  const [menuOpen, setMenuOpen] = useState(false);
  const closeMenu = useCallback((restore = false) => {
    setMenuOpen(false);
    if (restore) triggerRef.current?.focus();
  }, []);
  const pos = usePortalMenu(menuOpen, triggerRef, menuRef, closeMenu, 'left', splitRef);

  const primary = resolvePrimaryGitAction({ hasRepository, status, commitMessage, busy, offline });
  const menuItems = buildGitActionMenuItems({ hasRepository, status, busy, offline });

  const runAction = async (id: GitActionMenuEntry['id'] | 'publish' | 'sync') => {
    if (id === 'newBranch') { onOpenNewBranch(); return; }
    if (id === 'sync') { await onRunSync(); return; }
    if (id === 'fetch') {
      const ok = await write('git/fetch').catch(() => null);
      if (ok) setFeedback(gt('doneFetch'));
      return;
    }
    if (id === 'pull') {
      const ok = await write('git/pull', { mode: 'ffOnly' }).catch(() => null);
      if (ok) setFeedback(gt('donePull'));
      return;
    }
    if (id === 'publish' || (id === 'push' && !status?.upstream)) {
      const ok = await write('git/push', { setUpstream: true }).catch(() => null);
      if (ok) setFeedback(gt('donePublish'));
      return;
    }
    if (id === 'push') {
      const ahead = status?.ahead ?? 0;
      const ok = await write('git/push', {}).catch(() => null);
      if (ok) setFeedback(ahead === 1 ? gt('donePushOne') : ahead > 1 ? gt('donePushCount', { n: formatNumber(ahead) }) : gt('donePush'));
      return;
    }
    if (id === 'stashPush') {
      const ok = await write('git/stashPush').catch(() => null);
      if (ok) setFeedback(gt('doneStash'));
      return;
    }
    if (id === 'stashPop') {
      const ok = await write('git/stashPop').catch(() => null);
      if (ok) setFeedback(gt('doneStashPop'));
    }
  };

  const onPrimaryClick = () => {
    if (primary.disabled) return;
    if (primary.kind === 'commit') {
      if (commitMessage.trim()) void onCommitNow();
      else onFocusCommit();
      return;
    }
    if (primary.kind === 'publish' || primary.kind === 'pull' || primary.kind === 'push' || primary.kind === 'sync') {
      void runAction(primary.kind);
    }
  };

  const errorText = error ? String(error) : null;
  const errorHead = !hideInlineError && errorText ? errorText.split('\n')[0] ?? 'Git' : null;
  const buttonText = busy && busyLabel ? busyLabel : primary.label;
  const buttonTone = primary.kind !== 'disabled' && primary.kind !== 'upToDate' ? 'primary' : 'quiet';

  // Concise status hint beside the primary split button (file count / upstream / last fetch).
  const actionHintParts: string[] = [];
  if (status && !busy && !successNote && primary.kind !== 'disabled') {
    const dirtyCount = status.files.length;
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
    } else if (!status.upstream) {
      actionHintParts.push(gt('hintNoUpstream'));
    } else if (primary.kind === 'upToDate' && !lastFetchedAt) {
      actionHintParts.push(gt('hintUpstreamSynced', { upstream: status.upstream }));
    }
    if (lastFetchedAt) {
      actionHintParts.push(gt('lastFetched', { time: formatGitRelative(lastFetchedAt) }));
    }
  }
  const actionHint = actionHintParts.join(' · ');

  return (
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

      {successNote && !busy && !errorHead ? (
        <span className="thread-git-action-feedback" role="status" data-testid="git-action-feedback">
          <Check size={13} aria-hidden="true" className="thread-git-ok-icon" />
          <span>{successNote}</span>
        </span>
      ) : null}

      {actionHint && !errorHead ? (
        <span className="thread-git-action-hint" title={lastFetchedAt ? `${actionHint} (${lastFetchedAt})` : actionHint}>
          {actionHint}
        </span>
      ) : null}

      {primary.kind === 'disabled' && primary.reason && !error && !offline ? (
        <ErrorMark kind="unavailable" announce={false} message={primary.reason} />
      ) : null}

      {errorHead ? <ErrorMark message={errorHead} detail={errorText ?? undefined} /> : null}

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
    </div>
  );
}

export interface CommitBoxProps {
  stagedCount: number;
  unstagedCount: number;
  conflictedCount?: number | undefined;
  offline?: boolean | undefined;
  message: string;
  onMessageChange: (next: string) => void;
  mode: CommitMode;
  onModeChange: (next: CommitMode) => void;
  textareaRef: RefObject<HTMLTextAreaElement | null>;
  busy: boolean;
  generating: boolean;
  generatingLabel?: string | undefined;
  onCancelGenerate?: (() => void) | undefined;
  commitNotice?: ReactNode | undefined;
  canPush: boolean;
  pushDisabledReason?: string | undefined;
  generationSourceLabel?: string | undefined;
  generatedBy?: string | null | undefined;
  onOpenGenerationSettings?: (() => void) | undefined;
  onGenerate: () => void;
  onSubmit: (overrideMode?: CommitMode) => Promise<void>;
}

/**
 * Commit box placed beside the file list (above on wide docks, pinned below on
 * narrow docks/phones) with embedded Generate button and Commit / Commit & push / Amend split button.
 */
export function CommitBox({
  stagedCount,
  unstagedCount,
  conflictedCount = 0,
  offline = false,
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
  canPush,
  pushDisabledReason,
  generationSourceLabel,
  generatedBy,
  onOpenGenerationSettings,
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

  const commitState = resolveCommitButton({
    stagedCount,
    unstagedCount,
    conflictedCount,
    message,
    mode,
    busy: busy || generating,
    offline,
  });
  const hasAnyFiles = stagedCount > 0 || unstagedCount > 0;
  const generateLabel = generationSourceLabel
    ? gt('generateMessageWith', { source: generationSourceLabel })
    : gt('generateMessage');
  const blockedVisibleReason = (conflictedCount > 0 || offline) && Boolean(commitState.disabledReason);
  const needsMessageHint = !blockedVisibleReason && commitState.disabled && !busy && !generating && !message.trim() && (hasAnyFiles || mode === 'amend');
  const showInlineReason = (blockedVisibleReason || needsMessageHint) && Boolean(commitState.disabledReason);
  const showUnavailableMark = commitState.disabled && Boolean(commitState.disabledReason) && !busy && !generating && !showInlineReason;

  return (
    <form
      className="thread-git-commit-box"
      onSubmit={event => {
        event.preventDefault();
        if (!commitState.disabled) void onSubmit();
      }}
    >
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
            if (matchesSendModKey(event) && event.key === 'Enter' && !event.nativeEvent.isComposing && !commitState.disabled) {
              event.preventDefault();
              void onSubmit();
            }
          }}
        />
        <button
          type="button"
          className="thread-git-generate-btn"
          aria-label={generateLabel}
          title={offline ? gt('offlineReason') : conflictedCount > 0 ? gt('commitBlockedByConflicts', { n: formatNumber(conflictedCount) }) : hasAnyFiles ? generateLabel : gt('noChangesToCommit')}
          disabled={busy || generating || offline || conflictedCount > 0 || !hasAnyFiles}
          aria-busy={generating || undefined}
          onClick={onGenerate}
        >
          <Sparkles size={14} aria-hidden="true" />
        </button>
      </div>

      <div className="thread-git-commit-bar-row">
        <div className="thread-git-commit-split">
          <button
            type="submit"
            className="thread-git-commit-submit"
            disabled={commitState.disabled}
            aria-describedby={showInlineReason ? reasonId : undefined}
            title={commitState.disabledReason}
          >
            <span>{commitState.label}</span>
          </button>
          <button
            ref={triggerRef}
            type="button"
            className="thread-git-commit-caret"
            aria-label={gt('commitOptions')}
            title={offline ? gt('offlineReason') : gt('commitOptions')}
            aria-haspopup="menu"
            aria-expanded={menuOpen}
            disabled={busy || generating || offline || conflictedCount > 0}
            onClick={() => setMenuOpen(value => !value)}
          >
            <ChevronDown size={14} aria-hidden="true" />
          </button>
        </div>
        {showUnavailableMark && commitState.disabledReason ? (
          <ErrorMark kind="unavailable" announce={false} message={commitState.disabledReason} />
        ) : null}
      </div>

      {showInlineReason && commitState.disabledReason ? (
        <p id={reasonId} className="thread-git-commit-reason">
          {commitState.disabledReason}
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

      {commitNotice}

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

      {menuOpen && pos && createPortal(
        <div
          ref={menuRef}
          className="managed-menu thread-git-commit-menu"
          role="menu"
          aria-label={gt('commitOptions')}
          data-theme-effective={document.documentElement.dataset.themeEffective}
          style={pos}
        >
          <div className="managed-menu-row" role="none">
            <button
              type="button"
              role="menuitemradio"
              aria-checked={mode === 'commit'}
              onClick={() => {
                closeMenu(true);
                onModeChange('commit');
              }}
            >
              <span className="managed-menu-label">{gt('commit')}</span>
              {mode === 'commit' ? <Check className="managed-menu-check" aria-hidden="true" /> : null}
            </button>
          </div>
          <div className="managed-menu-row" role="none">
            <button
              type="button"
              role="menuitemradio"
              aria-checked={mode === 'commitAndPush'}
              disabled={!canPush}
              onClick={() => {
                closeMenu(true);
                onModeChange('commitAndPush');
                if (message.trim() && hasAnyFiles) void onSubmit('commitAndPush');
              }}
            >
              <span className="managed-menu-label">{gt('commitAndPush')}</span>
              {mode === 'commitAndPush' ? <Check className="managed-menu-check" aria-hidden="true" /> : null}
            </button>
            {!canPush && pushDisabledReason ? <ErrorMark kind="unavailable" announce={false} message={pushDisabledReason} /> : null}
          </div>
          <div className="managed-menu-row" role="none">
            <button
              type="button"
              role="menuitemradio"
              aria-checked={mode === 'amend'}
              onClick={() => {
                closeMenu(true);
                onModeChange('amend');
              }}
            >
              <span className="managed-menu-label">{gt('amend')}</span>
              {mode === 'amend' ? <Check className="managed-menu-check" aria-hidden="true" /> : null}
            </button>
          </div>
        </div>,
        document.body,
      )}
    </form>
  );
}
