import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type MouseEvent,
  type ReactNode,
} from 'react';
import { createPortal } from 'react-dom';
import {
  Check,
  ChevronDown,
  ChevronRight,
  Copy,
  Ellipsis,
  ExternalLink,
  FileDiff,
  FolderGit2,
  GitBranch,
  Info,
  TriangleAlert,
  X,
} from 'lucide-react';
import {
  AgentChip,
  CopyButton,
  MiddleName,
  PathChip,
  StatusMark,
  copyText,
  threadThemeAgentKey,
  useAgentArt,
  useLongPress,
  useMenuKeyboard,
  useModalFocus,
} from '@pockymoe/thread-ui';
import { formatNumber, translate, useI18n } from '@pockymoe/thread-ui/i18n';
import type { GitGraphThread } from '../../lib/gitApi';
import { gitText as gt } from '../../lib/gitI18n';
import { useSheetViewport } from '../../lib/useSheetViewport';
import { laneColorVar } from './gitGraphLayout';
import { HorizontalScrollStrip } from './HorizontalScrollStrip';
import {
  WORKTREE_LIST_OPEN_STORAGE_KEY,
  formatDefaultBranchDistance,
  type BaseBranchSummary,
  type WorktreeListItem,
} from './gitWorktreeListModel';

export interface GitWorktreeListProps {
  baseBranch: BaseBranchSummary | null;
  items: readonly WorktreeListItem[];
  focusedKey: string | null;
  narrow: boolean;
  isPhone: boolean;
  phoneSheetOpen: boolean;
  onClosePhoneSheet: () => void;
  onFocusWorktree: (item: WorktreeListItem) => void;
  onFocusBaseBranch: (base: BaseBranchSummary) => void;
  onOpenChanges?: ((workingCopyId: string) => void) | undefined;
  onOpenThread?: ((threadId: string) => void) | undefined;
  /** The thread whose Git panel this is; its own directory names only the other threads. */
  viewingThreadId?: string | undefined;
}

interface WorktreeHoverState {
  item: WorktreeListItem;
  anchorRect: DOMRect;
  pinned: boolean;
}

const MENU_MARGIN = 8;

function readSavedOpen(): boolean {
  try {
    const raw = localStorage.getItem(WORKTREE_LIST_OPEN_STORAGE_KEY);
    if (raw === '0' || raw === 'false') return false;
    if (raw === '1' || raw === 'true') return true;
  } catch {
    // Storage may be unavailable.
  }
  return true;
}

// The directories other than the viewing thread's own one fold under one toggle.
const OTHERS_OPEN_STORAGE_KEY = 'pockymoe.git.worktreeList.othersOpen';

function readOthersOpen(): boolean {
  try {
    return localStorage.getItem(OTHERS_OPEN_STORAGE_KEY) !== '0';
  } catch {
    return true;
  }
}

function saveOthersOpen(open: boolean) {
  try {
    localStorage.setItem(OTHERS_OPEN_STORAGE_KEY, open ? '1' : '0');
  } catch {
    // Optional preference.
  }
}

function saveOpenState(open: boolean) {
  try {
    localStorage.setItem(WORKTREE_LIST_OPEN_STORAGE_KEY, open ? '1' : '0');
  } catch {
    // Optional preference.
  }
}

function viewportBox() {
  const vv = window.visualViewport;
  return {
    left: vv?.offsetLeft ?? 0,
    top: vv?.offsetTop ?? 0,
    width: vv?.width ?? window.innerWidth,
    height: vv?.height ?? window.innerHeight,
  };
}

function agentKeyForThread(thread: GitGraphThread): string | undefined {
  return threadThemeAgentKey({
    provider: thread.provider,
    agentId: thread.agentId,
  });
}

function threadStatusToMark(status: string): string | null {
  if (status === 'recovering') return 'unknown';
  if (status === 'running') return 'running';
  if (status === 'failed' || status === 'system_error') return 'failed';
  if (status === 'interrupted') return 'interrupted';
  return null;
}

function uncommittedCountText(files: number): string {
  return gt(files === 1 ? 'oneFile' : 'files', { n: formatNumber(files) });
}

function uncommittedTooltip(item: WorktreeListItem): string {
  if (!item.dirty) return gt('graphTreeClean');
  return gt('graphUncommittedTooltip', {
    files: uncommittedCountText(item.dirty.files),
    additions: formatNumber(item.dirty.additions),
    deletions: formatNumber(item.dirty.deletions),
  });
}

function upstreamTooltip(item: WorktreeListItem): string | undefined {
  if (!item.upstream) return undefined;
  return gt('graphUpstreamTooltip', {
    upstream: item.upstream,
    ahead: formatNumber(item.upstreamAhead),
    behind: formatNumber(item.upstreamBehind),
  });
}

function vsBaseTooltip(item: WorktreeListItem, baseName: string | null): string | undefined {
  if (item.isDefaultBranch) return gt('graphDefaultBranch');
  if (!baseName || (item.aheadOfDefault === null && item.behindDefault === null)) return undefined;
  return gt('graphVsBaseTooltip', {
    base: baseName,
    ahead: formatNumber(item.aheadOfDefault ?? 0),
    behind: formatNumber(item.behindDefault ?? 0),
  });
}

/** Portalled detail card showing full selectable/copyable branch name, absolute PathChip, and exact bases. */
function WorktreeDetailPopover({
  state,
  baseBranchName,
  onMouseEnter,
  onMouseLeave,
  onClose,
}: {
  state: WorktreeHoverState;
  baseBranchName: string | null;
  onMouseEnter: () => void;
  onMouseLeave: () => void;
  onClose: () => void;
}) {
  useI18n();
  const cardRef = useRef<HTMLDivElement>(null);
  const [coords, setCoords] = useState<{ top: number; left: number }>(() => ({
    top: state.anchorRect.bottom + 6,
    left: state.anchorRect.left,
  }));

  useLayoutEffect(() => {
    const el = cardRef.current;
    if (!el) return;
    const box = el.getBoundingClientRect();
    const view = viewportBox();
    const left = Math.max(
      view.left + MENU_MARGIN,
      Math.min(state.anchorRect.left, view.left + view.width - box.width - MENU_MARGIN),
    );
    let top = state.anchorRect.bottom + 6;
    if (top + box.height > view.top + view.height - MENU_MARGIN) {
      top = Math.max(view.top + MENU_MARGIN, state.anchorRect.top - box.height - 6);
    }
    setCoords({ top, left });
  }, [state]);

  useEffect(() => {
    const onPointerDown = (event: PointerEvent) => {
      const target = event.target as HTMLElement | null;
      if (cardRef.current?.contains(target) || target?.closest('.git-wt-inspect-btn')) return;
      onClose();
    };
    const onKeyDown = (event: globalThis.KeyboardEvent) => {
      if (event.key === 'Escape') onClose();
    };
    const onResize = () => onClose();
    document.addEventListener('pointerdown', onPointerDown);
    document.addEventListener('keydown', onKeyDown);
    window.addEventListener('resize', onResize);
    return () => {
      document.removeEventListener('pointerdown', onPointerDown);
      document.removeEventListener('keydown', onKeyDown);
      window.removeEventListener('resize', onResize);
    };
  }, [onClose]);

  const { item } = state;
  const copyTarget = item.branch ?? item.tipOid ?? item.branchLabel;
  const distText = formatDefaultBranchDistance(item.aheadOfDefault, item.behindDefault, formatNumber);

  return createPortal(
    <div
      ref={cardRef}
      role="dialog"
      aria-label={item.branchLabel}
      className="git-graph-popover git-wt-popover"
      style={{ top: coords.top, left: coords.left }}
      onMouseEnter={onMouseEnter}
      onMouseLeave={onMouseLeave}
    >
      <div className="git-wt-popover-head">
        <span
          className="git-wt-dot"
          style={{ background: laneColorVar(item.colourIndex) }}
          aria-hidden="true"
        />
        <code className="git-wt-popover-branch">{item.branch ?? item.branchLabel}</code>
        <CopyButton value={copyTarget} label={gt('graphCopyBranch')} />
      </div>
      <dl className="git-graph-popover-grid">
        <dt>{gt('graphColDir')}</dt>
        <dd>
          <PathChip
            path={item.path}
            display={item.relativePath === '.' ? item.path : item.relativePath}
            copyValue={item.path}
            label={translate('workbench.gitCopyAbsolutePath')}
          />
        </dd>
        <dt>{gt('graphColThread')}</dt>
        <dd>
          {item.threads.length > 0
            ? item.threads.map(t => t.title).join(' · ')
            : gt('graphNoThread')}
        </dd>
        {baseBranchName && !item.isDefaultBranch && distText && (
          <>
            <dt>{gt('graphColVsBase', { base: baseBranchName })}</dt>
            <dd>{vsBaseTooltip(item, baseBranchName) ?? distText}</dd>
          </>
        )}
        <dt>{gt('graphColUpstream')}</dt>
        <dd>
          {item.upstream
            ? (upstreamTooltip(item) ?? `${item.upstream} ↑${formatNumber(item.upstreamAhead)} ↓${formatNumber(item.upstreamBehind)}`)
            : gt('graphUnpublished')}
        </dd>
        <dt>{gt('graphColUncommitted')}</dt>
        <dd>{uncommittedTooltip(item)}</dd>
      </dl>
    </div>,
    document.body,
  );
}

/**
 * Per-worktree ⋯ menu (docs/ui-principles.md §2 inline copy feedback & §3
 * portalled role=menu, useMenuKeyboard, right-click & touch long-press).
 */
function useWorktreeMenu({
  item,
  onOpenChanges,
  onOpenThread,
  onAfterAction,
}: {
  item: WorktreeListItem;
  onOpenChanges?: ((workingCopyId: string) => void) | undefined;
  onOpenThread?: ((threadId: string) => void) | undefined;
  onAfterAction?: (() => void) | undefined;
}) {
  useI18n();
  const triggerRef = useRef<HTMLButtonElement>(null);
  const menuRef = useRef<HTMLDivElement>(null);
  const anchorRef = useRef({ x: 0, y: 0, alignEnd: true });
  const copyTimerRef = useRef<number | null>(null);
  const [position, setPosition] = useState<{ left: number; top: number } | null>(null);
  const [copyFeedback, setCopyFeedback] = useState<{ kind: 'branch' | 'path'; state: 'copied' | 'failed' } | null>(null);

  const clearCopyTimer = useCallback(() => {
    if (copyTimerRef.current !== null) {
      window.clearTimeout(copyTimerRef.current);
      copyTimerRef.current = null;
    }
  }, []);

  useEffect(() => () => clearCopyTimer(), [clearCopyTimer]);

  const close = useCallback((restore = false) => {
    clearCopyTimer();
    setCopyFeedback(null);
    setPosition(null);
    if (restore) triggerRef.current?.focus();
  }, [clearCopyTimer]);

  const place = useCallback(() => {
    const box = triggerRef.current?.getBoundingClientRect();
    if (!box) return null;
    const view = viewportBox();
    if (
      box.bottom < view.top
      || box.top > view.top + view.height
      || box.right < view.left
      || box.left > view.left + view.width
    ) {
      return null;
    }
    const size = menuRef.current?.getBoundingClientRect();
    const width = size?.width ?? 216;
    const height = size?.height ?? 160;
    const x = box.left + anchorRef.current.x - (anchorRef.current.alignEnd ? width : 0);
    let y = box.top + anchorRef.current.y;
    if (
      anchorRef.current.alignEnd
      && y + height > view.top + view.height - MENU_MARGIN
      && box.top - 4 - height >= view.top + MENU_MARGIN
    ) {
      y = box.top - 4 - height;
    }
    return {
      left: Math.max(view.left + MENU_MARGIN, Math.min(x, view.left + view.width - width - MENU_MARGIN)),
      top: Math.max(view.top + MENU_MARGIN, Math.min(y, view.top + view.height - height - MENU_MARGIN)),
    };
  }, []);

  const openAtPoint = useCallback((x: number, y: number, alignEnd: boolean) => {
    const box = triggerRef.current?.getBoundingClientRect();
    if (!box) return;
    clearCopyTimer();
    setCopyFeedback(null);
    anchorRef.current = { x: x - box.left, y: y - box.top, alignEnd };
    setPosition(place() ?? { left: x, top: y });
  }, [clearCopyTimer, place]);

  const openFromTrigger = useCallback(() => {
    const box = triggerRef.current?.getBoundingClientRect();
    if (!box) return;
    openAtPoint(box.right, box.bottom + 4, true);
  }, [openAtPoint]);

  const open = Boolean(position);
  useMenuKeyboard(menuRef, open, close);

  useLayoutEffect(() => {
    if (!open) return;
    const next = place();
    if (next) {
      setPosition(prev => (prev && (prev.left !== next.left || prev.top !== next.top) ? next : prev));
    }
  }, [open, place]);

  useEffect(() => {
    if (!open) return;
    const onOutside = (event: Event) => {
      const target = event.target as Node | null;
      if (!menuRef.current?.contains(target) && !triggerRef.current?.contains(target)) {
        close();
      }
    };
    const reposition = () => {
      const next = place();
      if (next) setPosition(next);
      else close();
    };
    const onScroll = (event: Event) => {
      if (!menuRef.current?.contains(event.target as Node)) reposition();
    };
    document.addEventListener('pointerdown', onOutside);
    window.addEventListener('scroll', onScroll, true);
    window.addEventListener('resize', reposition);
    window.visualViewport?.addEventListener('resize', reposition);
    window.visualViewport?.addEventListener('scroll', reposition);
    return () => {
      document.removeEventListener('pointerdown', onOutside);
      window.removeEventListener('scroll', onScroll, true);
      window.removeEventListener('resize', reposition);
      window.visualViewport?.removeEventListener('resize', reposition);
      window.visualViewport?.removeEventListener('scroll', reposition);
    };
  }, [open, place, close]);

  const longPress = useLongPress(point => openAtPoint(point.x, point.y, false));
  const contextProps = {
    ...longPress,
    onContextMenu(event: MouseEvent) {
      if ((event.target as HTMLElement).closest?.('input, textarea, [contenteditable="true"]')) return;
      event.preventDefault();
      openAtPoint(event.clientX, event.clientY, false);
    },
  };

  const handleCopy = async (kind: 'branch' | 'path', value: string) => {
    clearCopyTimer();
    const ok = await copyText(value);
    setCopyFeedback({ kind, state: ok ? 'copied' : 'failed' });
    if (ok) {
      copyTimerRef.current = window.setTimeout(() => close(true), 700);
    }
  };

  const copyBranchTarget = item.branch ?? item.tipOid ?? item.branchLabel;
  const actionLabel = gt('graphBranchActions', { name: item.directoryName });

  const renderCopyItem = (kind: 'branch' | 'path', label: string, value: string, actionId: string) => {
    const active = copyFeedback?.kind === kind ? copyFeedback.state : null;
    return (
      <div className="managed-menu-row" role="none">
        <button
          type="button"
          role="menuitem"
          data-action={actionId}
          data-tone={active === 'failed' ? 'danger' : undefined}
          onClick={() => { void handleCopy(kind, value); }}
        >
          <span className="managed-menu-icon" aria-hidden="true">
            {active === 'copied'
              ? <Check size={15} />
              : active === 'failed'
                ? <TriangleAlert size={15} />
                : <Copy size={15} />}
          </span>
          <span className="managed-menu-label">
            {active === 'copied'
              ? translate('common.copied')
              : active === 'failed'
                ? translate('common.copyFailed')
                : label}
          </span>
        </button>
        <span className="git-graph-sr" role="status">
          {active === 'copied'
            ? translate('common.copied')
            : active === 'failed'
              ? translate('common.copyFailed')
              : ''}
        </span>
      </div>
    );
  };

  const menuTrigger: ReactNode = (
    <>
      <button
        ref={triggerRef}
        type="button"
        className="managed-menu-trigger git-wt-menu-btn"
        aria-label={actionLabel}
        aria-haspopup="menu"
        aria-expanded={open}
        onClick={event => {
          event.stopPropagation();
          if (open) close();
          else openFromTrigger();
        }}
        onKeyDown={event => {
          if (!open && (event.key === 'ArrowDown' || event.key === 'ArrowUp')) {
            event.preventDefault();
            openFromTrigger();
          }
        }}
      >
        <Ellipsis size={15} aria-hidden="true" />
      </button>
      {position && createPortal(
        <div
          ref={menuRef}
          className="managed-menu git-wt-menu"
          role="menu"
          aria-label={actionLabel}
          data-theme-effective={document.documentElement.dataset.themeEffective}
          style={position}
          onClick={event => event.stopPropagation()}
        >
          {renderCopyItem('branch', gt('graphMenuCopyBranch'), copyBranchTarget, 'copy-branch')}
          {renderCopyItem('path', translate('workbench.gitCopyAbsolutePath'), item.path, 'copy-path')}

          {onOpenThread && item.threads.length === 1 && (
            <div className="managed-menu-row" role="none" data-separated="">
              <span role="separator" className="sr-only" />
              <button
                type="button"
                role="menuitem"
                data-action="open-thread"
                onClick={() => {
                  close(true);
                  onAfterAction?.();
                  onOpenThread(item.threads[0]!.id);
                }}
              >
                <span className="managed-menu-icon" aria-hidden="true"><ExternalLink size={15} /></span>
                <span className="managed-menu-label">{gt('graphMenuOpenThread')}</span>
              </button>
            </div>
          )}

          {onOpenThread && item.threads.length > 1 && item.threads.map((t, i) => (
            <div key={t.id} className="managed-menu-row" role="none" data-separated={i === 0 ? '' : undefined}>
              {i === 0 ? <span role="separator" className="sr-only" /> : null}
              <button
                type="button"
                role="menuitem"
                data-action="open-thread"
                onClick={() => {
                  close(true);
                  onAfterAction?.();
                  onOpenThread(t.id);
                }}
              >
                <span className="managed-menu-icon" aria-hidden="true"><ExternalLink size={15} /></span>
                <span className="managed-menu-label">{gt('graphMenuOpenThreadNamed', { title: t.title })}</span>
              </button>
            </div>
          ))}

          {onOpenChanges && (
            <div className="managed-menu-row" role="none" data-separated={!(onOpenThread && item.threads.length > 0) ? '' : undefined}>
              {!(onOpenThread && item.threads.length > 0) ? <span role="separator" className="sr-only" /> : null}
              <button
                type="button"
                role="menuitem"
                data-action="view-changes"
                onClick={() => {
                  close(true);
                  onAfterAction?.();
                  onOpenChanges(item.workingCopyId);
                }}
              >
                <span className="managed-menu-icon" aria-hidden="true"><FileDiff size={15} /></span>
                <span className="managed-menu-label">{gt('graphMenuViewChanges')}</span>
              </button>
            </div>
          )}
        </div>,
        document.body,
      )}
    </>
  );

  return { menuTrigger, contextProps };
}

/**
 * The threads working in a directory, behind a label that says so. On the
 * viewing thread's own directory it names only the other threads ("also working
 * here"), so the line never reads as if the card belonged to one of them. More
 * than one thread: the first is named and "and N more" opens the full list
 * (hover on desktop, tap or Enter everywhere; docs/ui-principles.md §8).
 */
function WorktreeThreadsLine({
  item,
  viewingThreadId,
  onOpenThread,
  onAfterNavigate,
}: {
  item: WorktreeListItem;
  viewingThreadId?: string | undefined;
  onOpenThread?: ((threadId: string) => void) | undefined;
  onAfterNavigate?: (() => void) | undefined;
}) {
  useI18n();
  const ownCopy = item.isViewingThreadCopy;
  const threads = ownCopy && viewingThreadId
    ? item.threads.filter(thread => thread.id !== viewingThreadId)
    : item.threads;
  if (threads.length === 0) {
    return <span className="git-wt-muted">{gt(ownCopy ? 'graphOnlyThisThread' : 'graphNoThreadHere')}</span>;
  }
  const primary = threads[0]!;
  const mark = threadStatusToMark(primary.status);
  const label = gt(ownCopy ? 'graphAlsoWorkingHere' : 'graphWorkingHere');
  const listLabel = gt(ownCopy ? 'graphOtherThreadsHere' : 'graphThreadsHere', {
    name: item.directoryName,
    n: formatNumber(threads.length),
  });

  return (
    <span className="git-wt-thread-wrap">
      <span className="git-wt-thread-label">{label}</span>
      <AgentChip agent={agentKeyForThread(primary)} />
      {onOpenThread ? (
        <button
          type="button"
          className="git-wt-thread-link"
          title={primary.title}
          onClick={event => {
            event.stopPropagation();
            onAfterNavigate?.();
            onOpenThread(primary.id);
          }}
        >
          <span className="git-wt-thread-title">{primary.title}</span>
        </button>
      ) : (
        <span className="git-wt-thread-title" title={primary.title}>{primary.title}</span>
      )}
      {mark && <StatusMark status={mark} />}
      {threads.length > 1 && (
        <WorktreeThreadsMore
          threads={threads}
          label={listLabel}
          onOpenThread={onOpenThread}
          onAfterNavigate={onAfterNavigate}
        />
      )}
    </span>
  );
}

/** "and N more": a button whose list of every thread opens on hover or press. */
function WorktreeThreadsMore({
  threads,
  label,
  onOpenThread,
  onAfterNavigate,
}: {
  threads: readonly GitGraphThread[];
  label: string;
  onOpenThread?: ((threadId: string) => void) | undefined;
  onAfterNavigate?: (() => void) | undefined;
}) {
  useI18n();
  const triggerRef = useRef<HTMLButtonElement>(null);
  const cardRef = useRef<HTMLDivElement>(null);
  const timerRef = useRef<number | null>(null);
  const [state, setState] = useState<{ rect: DOMRect; pinned: boolean } | null>(null);
  const [coords, setCoords] = useState<{ top: number; left: number } | null>(null);
  useAgentArt(cardRef, [state]);

  const clearTimer = useCallback(() => {
    if (timerRef.current !== null) {
      window.clearTimeout(timerRef.current);
      timerRef.current = null;
    }
  }, []);
  useEffect(() => () => clearTimer(), [clearTimer]);

  const close = useCallback((restore = false) => {
    clearTimer();
    setState(null);
    setCoords(null);
    if (restore) triggerRef.current?.focus();
  }, [clearTimer]);

  const openAt = (pinned: boolean) => {
    const rect = triggerRef.current?.getBoundingClientRect();
    if (rect) setState({ rect, pinned });
  };

  useLayoutEffect(() => {
    const el = cardRef.current;
    if (!state || !el) return;
    const box = el.getBoundingClientRect();
    const view = viewportBox();
    const left = Math.max(
      view.left + MENU_MARGIN,
      Math.min(state.rect.left, view.left + view.width - box.width - MENU_MARGIN),
    );
    let top = state.rect.bottom + 6;
    if (top + box.height > view.top + view.height - MENU_MARGIN) {
      top = Math.max(view.top + MENU_MARGIN, state.rect.top - box.height - 6);
    }
    setCoords({ top, left });
    if (state.pinned) el.querySelector<HTMLElement>('button')?.focus({ preventScroll: true });
  }, [state]);

  const open = Boolean(state);
  useEffect(() => {
    if (!open) return;
    const onPointerDown = (event: PointerEvent) => {
      const target = event.target as Node | null;
      if (cardRef.current?.contains(target) || triggerRef.current?.contains(target)) return;
      close();
    };
    const onKeyDown = (event: globalThis.KeyboardEvent) => {
      if (event.key === 'Escape') {
        event.stopPropagation();
        close(true);
      }
    };
    // Anchored on a card that may scroll away: close rather than float off it.
    const onScroll = (event: Event) => {
      if (!cardRef.current?.contains(event.target as Node)) close();
    };
    const onResize = () => close();
    document.addEventListener('pointerdown', onPointerDown);
    document.addEventListener('keydown', onKeyDown, true);
    window.addEventListener('scroll', onScroll, true);
    window.addEventListener('resize', onResize);
    return () => {
      document.removeEventListener('pointerdown', onPointerDown);
      document.removeEventListener('keydown', onKeyDown, true);
      window.removeEventListener('scroll', onScroll, true);
      window.removeEventListener('resize', onResize);
    };
  }, [open, close]);

  const hoverOpen = () => {
    clearTimer();
    if (state) return;
    timerRef.current = window.setTimeout(() => openAt(false), 240);
  };
  const hoverClose = () => {
    clearTimer();
    timerRef.current = window.setTimeout(() => {
      setState(prev => (prev?.pinned ? prev : null));
    }, 160);
  };

  return (
    <>
      <button
        ref={triggerRef}
        type="button"
        className="git-wt-thread-more"
        aria-label={label}
        aria-haspopup="dialog"
        aria-expanded={open}
        onClick={event => {
          event.stopPropagation();
          clearTimer();
          if (state?.pinned) close();
          else openAt(true);
        }}
        onPointerEnter={event => { if (event.pointerType === 'mouse') hoverOpen(); }}
        onPointerLeave={event => { if (event.pointerType === 'mouse') hoverClose(); }}
      >
        {gt('graphMoreThreads', { n: formatNumber(threads.length), more: formatNumber(threads.length - 1) })}
      </button>
      {state && createPortal(
        <div
          ref={cardRef}
          role="dialog"
          aria-label={label}
          className="git-graph-popover git-wt-threads-popover"
          data-theme-effective={document.documentElement.dataset.themeEffective}
          style={coords ?? { top: state.rect.bottom + 6, left: state.rect.left, visibility: 'hidden' }}
          onPointerEnter={event => { if (event.pointerType === 'mouse') clearTimer(); }}
          onPointerLeave={event => { if (event.pointerType === 'mouse') hoverClose(); }}
        >
          <p className="git-wt-threads-popover-title">{label}</p>
          <ul className="git-wt-threads-popover-list" data-floating-scroll="">
            {threads.map(thread => {
              const mark = threadStatusToMark(thread.status);
              const body = (
                <>
                  <AgentChip agent={agentKeyForThread(thread)} />
                  <span className="git-wt-thread-title">{thread.title}</span>
                  {mark && <StatusMark status={mark} />}
                </>
              );
              return (
                <li key={thread.id}>
                  {onOpenThread ? (
                    <button
                      type="button"
                      className="git-wt-threads-popover-item"
                      title={thread.title}
                      onClick={() => {
                        close();
                        onAfterNavigate?.();
                        onOpenThread(thread.id);
                      }}
                    >
                      {body}
                    </button>
                  ) : (
                    <span className="git-wt-threads-popover-item" title={thread.title}>{body}</span>
                  )}
                </li>
              );
            })}
          </ul>
        </div>,
        document.body,
      )}
    </>
  );
}

function WorktreeUncommittedDisplay({
  item,
  onOpenChanges,
  onAfterNavigate,
}: {
  item: WorktreeListItem;
  onOpenChanges?: ((workingCopyId: string) => void) | undefined;
  onAfterNavigate?: (() => void) | undefined;
}) {
  if (!item.dirty) {
    return <span className="git-wt-muted" title={gt('graphTreeClean')}>{gt('graphTreeClean')}</span>;
  }
  const label = uncommittedCountText(item.dirty.files);
  const tip = uncommittedTooltip(item);
  if (onOpenChanges) {
    return (
      <button
        type="button"
        className="git-wt-dirty-link"
        aria-label={gt('graphOpenChanges', { name: item.branchLabel })}
        title={tip}
        onClick={event => {
          event.stopPropagation();
          onAfterNavigate?.();
          onOpenChanges(item.workingCopyId);
        }}
      >
        {label}
      </button>
    );
  }
  return <span className="git-wt-dirty-text" title={tip}>{label}</span>;
}

/** Candidate B card: worktree-led, branch as second strong element, labelled 3-column metrics footer. */
function WorktreeStripCard({
  item,
  baseBranchName,
  focused,
  onFocusWorktree,
  onOpenChanges,
  onOpenThread,
  onHoverItem,
  onLeaveItem,
  onPinItem,
  viewingThreadId,
}: {
  item: WorktreeListItem;
  viewingThreadId?: string | undefined;
  baseBranchName: string | null;
  focused: boolean;
  onFocusWorktree: (item: WorktreeListItem) => void;
  onOpenChanges?: ((workingCopyId: string) => void) | undefined;
  onOpenThread?: ((threadId: string) => void) | undefined;
  onHoverItem: (item: WorktreeListItem, anchor: HTMLElement) => void;
  onLeaveItem: () => void;
  onPinItem: (item: WorktreeListItem, anchor: HTMLElement) => void;
}) {
  const { menuTrigger, contextProps } = useWorktreeMenu({
    item,
    onOpenChanges,
    onOpenThread,
  });

  const distText = item.isDefaultBranch
    ? gt('graphDefaultBranch')
    : (formatDefaultBranchDistance(item.aheadOfDefault, item.behindDefault, formatNumber) ?? '—');
  const distTip = vsBaseTooltip(item, baseBranchName);
  const upText = item.upstream
    ? `↑${formatNumber(item.upstreamAhead)} ↓${formatNumber(item.upstreamBehind)}`
    : gt('graphUnpublished');
  const upTip = upstreamTooltip(item);

  return (
    <div
      className="git-wt-card"
      role="listitem"
      data-focused={focused || undefined}
      data-viewer={item.isViewingThreadCopy || undefined}
      data-worktree={item.directoryName}
      data-branch={item.branch ?? undefined}
      style={{ '--wt-lane': laneColorVar(item.colourIndex) } as React.CSSProperties}
      {...contextProps}
    >
      <div className="git-wt-card-top">
        <button
          type="button"
          className="git-wt-card-focus"
          aria-pressed={focused}
          aria-label={focused
            ? gt('graphClearFocus', { name: item.branchLabel })
            : gt('graphFocusBranch', { name: item.branchLabel })}
          onClick={() => onFocusWorktree(item)}
        >
          <span className="git-wt-card-dir-row">
            <FolderGit2 size={13} className="git-wt-dir-icon" aria-hidden="true" />
            <span className="git-wt-dir-title" title={item.path}>{item.directoryName}</span>
            {item.isViewingThreadCopy ? (
              <span className="git-wt-badge" data-kind="viewer">{gt('thisThreadBadge')}</span>
            ) : item.isMainWorktree ? (
              <span className="git-wt-badge" data-kind="main">{gt('graphMainDirectory')}</span>
            ) : null}
          </span>
          <span
            className="git-wt-card-branch-row"
            title={item.branch ?? item.branchLabel}
            onMouseEnter={event => onHoverItem(item, event.currentTarget)}
            onMouseLeave={onLeaveItem}
          >
            <span className="git-wt-dot" style={{ background: laneColorVar(item.colourIndex) }} aria-hidden="true" />
            <MiddleName name={item.branchLabel} className="git-wt-branch-name" />
            {item.isDefaultBranch && (
              <span className="git-wt-badge" data-kind="default">{gt('graphDefaultBranch')}</span>
            )}
          </span>
        </button>
        <div className="git-wt-card-actions">
          <button
            type="button"
            className="git-wt-inspect-btn"
            aria-label={gt('graphInspectBranch')}
            title={gt('graphInspectBranch')}
            onClick={event => {
              event.stopPropagation();
              onPinItem(item, event.currentTarget);
            }}
          >
            <Info size={12} aria-hidden="true" />
          </button>
          {menuTrigger}
        </div>
      </div>

      <div className="git-wt-card-thread">
        <WorktreeThreadsLine item={item} viewingThreadId={viewingThreadId} onOpenThread={onOpenThread} />
      </div>

      <div className="git-wt-card-metrics">
        {baseBranchName && (
          <div className="git-wt-metric" title={distTip}>
            <span className="git-wt-metric-label">{gt('graphColVsBase', { base: baseBranchName })}</span>
            <span className={distText === '—' || item.isDefaultBranch ? 'git-wt-muted' : 'git-wt-num'}>
              {distText}
            </span>
          </div>
        )}
        <div className="git-wt-metric" title={upTip}>
          <span className="git-wt-metric-label">{gt('graphColUpstream')}</span>
          <span className={item.upstream ? 'git-wt-num' : 'git-wt-muted'}>{upText}</span>
        </div>
        <div className="git-wt-metric">
          <span className="git-wt-metric-label">{gt('graphColUncommitted')}</span>
          <WorktreeUncommittedDisplay item={item} onOpenChanges={onOpenChanges} />
        </div>
      </div>
    </div>
  );
}

/** Phone bottom-sheet row: worktree directory first, branch second, labelled figures. */
function WorktreePhoneRow({
  item,
  baseBranchName,
  focused,
  onFocusWorktree,
  onOpenChanges,
  onOpenThread,
  onHoverItem,
  onLeaveItem,
  onPinItem,
  onAfterAction,
  viewingThreadId,
}: {
  item: WorktreeListItem;
  viewingThreadId?: string | undefined;
  baseBranchName: string | null;
  focused: boolean;
  onFocusWorktree: (item: WorktreeListItem) => void;
  onOpenChanges?: ((workingCopyId: string) => void) | undefined;
  onOpenThread?: ((threadId: string) => void) | undefined;
  onHoverItem: (item: WorktreeListItem, anchor: HTMLElement) => void;
  onLeaveItem: () => void;
  onPinItem: (item: WorktreeListItem, anchor: HTMLElement) => void;
  onAfterAction?: (() => void) | undefined;
}) {
  const { menuTrigger, contextProps } = useWorktreeMenu({
    item,
    onOpenChanges,
    onOpenThread,
    onAfterAction,
  });

  const distText = item.isDefaultBranch
    ? '—'
    : (formatDefaultBranchDistance(item.aheadOfDefault, item.behindDefault, formatNumber) ?? '—');
  const distTip = vsBaseTooltip(item, baseBranchName);
  const upText = item.upstream
    ? `↑${formatNumber(item.upstreamAhead)} ↓${formatNumber(item.upstreamBehind)}`
    : gt('graphUnpublished');
  const upTip = upstreamTooltip(item);

  return (
    <div
      className="git-wt-row is-compact"
      role="listitem"
      data-focused={focused || undefined}
      data-viewer={item.isViewingThreadCopy || undefined}
      data-worktree={item.directoryName}
      data-branch={item.branch ?? undefined}
      {...contextProps}
    >
      <div className="git-wt-compact-line1">
        <button
          type="button"
          className="git-wt-row-focus"
          aria-pressed={focused}
          aria-label={focused
            ? gt('graphClearFocus', { name: item.branchLabel })
            : gt('graphFocusBranch', { name: item.branchLabel })}
          title={item.path}
          onClick={() => onFocusWorktree(item)}
        >
          <FolderGit2 size={14} className="git-wt-dir-icon" aria-hidden="true" />
          <span className="git-wt-dir-title">{item.directoryName}</span>
          {item.isViewingThreadCopy ? (
            <span className="git-wt-badge" data-kind="viewer">{gt('thisThreadBadge')}</span>
          ) : item.isMainWorktree ? (
            <span className="git-wt-badge" data-kind="main">{gt('graphMainDirectory')}</span>
          ) : null}
        </button>
        <div className="git-wt-compact-actions">
          <button
            type="button"
            className="git-wt-inspect-btn"
            aria-label={gt('graphInspectBranch')}
            title={gt('graphInspectBranch')}
            onClick={event => {
              event.stopPropagation();
              onPinItem(item, event.currentTarget);
            }}
          >
            <Info size={13} aria-hidden="true" />
          </button>
          {menuTrigger}
        </div>
      </div>

      <div className="git-wt-compact-sub">
        <span
          className="git-wt-branch-cell-inner"
          title={item.branch ?? item.branchLabel}
          onMouseEnter={event => onHoverItem(item, event.currentTarget)}
          onMouseLeave={onLeaveItem}
        >
          <span className="git-wt-dot" style={{ background: laneColorVar(item.colourIndex) }} aria-hidden="true" />
          <MiddleName name={item.branchLabel} className="git-wt-branch-name" />
          {item.isDefaultBranch && (
            <span className="git-wt-badge" data-kind="default">{gt('graphDefaultBranch')}</span>
          )}
        </span>
      </div>

      <div className="git-wt-compact-thread">
        <WorktreeThreadsLine
          item={item}
          viewingThreadId={viewingThreadId}
          onOpenThread={onOpenThread}
          onAfterNavigate={onAfterAction}
        />
      </div>

      <div className="git-wt-card-metrics git-wt-compact-metrics">
        {baseBranchName && (
          <div className="git-wt-metric" title={distTip}>
            <span className="git-wt-metric-label">{gt('graphColVsBase', { base: baseBranchName })}</span>
            <span className={distText === '—' || item.isDefaultBranch ? 'git-wt-muted' : 'git-wt-num'}>
              {distText}
            </span>
          </div>
        )}
        <div className="git-wt-metric" title={upTip}>
          <span className="git-wt-metric-label">{gt('graphColUpstream')}</span>
          <span className={item.upstream ? 'git-wt-num' : 'git-wt-muted'}>{upText}</span>
        </div>
        <div className="git-wt-metric">
          <span className="git-wt-metric-label">{gt('graphColUncommitted')}</span>
          <WorktreeUncommittedDisplay
            item={item}
            onOpenChanges={onOpenChanges}
            onAfterNavigate={onAfterAction}
          />
        </div>
      </div>

      <div className="git-wt-compact-path" onClick={event => event.stopPropagation()}>
        <PathChip
          path={item.path}
          display={item.relativePath}
          copyValue={item.path}
          label={translate('workbench.gitCopyAbsolutePath')}
          className="git-wt-path-chip"
        />
      </div>
    </div>
  );
}

/**
 * Worktree-first overview above the commit graph:
 * - Heading explicitly names working directories (`工作目录 (worktree) · N 个`)
 * - Comparison base (`基准分支 main`) sits once in the header bar (not as a fake worktree row)
 * - Desktop: refined horizontal strip of worktree cards with labelled figures, vertical
 *   mouse-wheel horizontal scrolling, theme-token fade edges, and ‹ › arrow buttons
 * - Phone (< 640px): bottom sheet opened from the `工作目录 (N)` button
 */
export function GitWorktreeList({
  baseBranch,
  items,
  focusedKey,
  narrow,
  isPhone,
  phoneSheetOpen,
  onClosePhoneSheet,
  onFocusWorktree,
  onFocusBaseBranch,
  onOpenChanges,
  onOpenThread,
  viewingThreadId,
}: GitWorktreeListProps) {
  useI18n();
  const [open, setOpen] = useState<boolean>(readSavedOpen);
  const [othersOpen, setOthersOpen] = useState<boolean>(readOthersOpen);
  // The thread's own directory leads; the ones it made for delegates or only
  // looked at follow under "Other working directories · N".
  const viewerItem = items.find(item => item.isViewingThreadCopy) ?? null;
  const otherItems = viewerItem ? items.filter(item => item !== viewerItem) : items;
  const grouped = Boolean(viewerItem) && otherItems.length > 0;
  const focusInOthers = grouped && otherItems.some(item => item.key === focusedKey);
  useEffect(() => {
    if (focusInOthers) setOthersOpen(true);
  }, [focusInOthers]);
  const toggleOthers = () => {
    setOthersOpen(prev => {
      saveOthersOpen(!prev);
      return !prev;
    });
  };
  const [hoverCard, setHoverCard] = useState<WorktreeHoverState | null>(null);
  const hoverTimerRef = useRef<number | null>(null);
  const closeTimerRef = useRef<number | null>(null);
  const sheetRef = useRef<HTMLDivElement>(null);
  const sheetStyle = useSheetViewport(isPhone && phoneSheetOpen);

  useModalFocus(sheetRef, isPhone && phoneSheetOpen, onClosePhoneSheet);
  useAgentArt(sheetRef, [items, isPhone, phoneSheetOpen]);

  const clearTimers = useCallback(() => {
    if (hoverTimerRef.current !== null) {
      window.clearTimeout(hoverTimerRef.current);
      hoverTimerRef.current = null;
    }
    if (closeTimerRef.current !== null) {
      window.clearTimeout(closeTimerRef.current);
      closeTimerRef.current = null;
    }
  }, []);

  useEffect(() => () => clearTimers(), [clearTimers]);

  const scheduleHoverOpen = useCallback((item: WorktreeListItem, anchor: HTMLElement) => {
    clearTimers();
    const rect = anchor.getBoundingClientRect();
    hoverTimerRef.current = window.setTimeout(() => {
      setHoverCard({ item, anchorRect: rect, pinned: false });
    }, 240);
  }, [clearTimers]);

  const scheduleHoverClose = useCallback(() => {
    clearTimers();
    closeTimerRef.current = window.setTimeout(() => {
      setHoverCard(prev => (prev?.pinned ? prev : null));
    }, 160);
  }, [clearTimers]);

  const openPinnedCard = useCallback((item: WorktreeListItem, anchor: HTMLElement) => {
    clearTimers();
    const rect = anchor.getBoundingClientRect();
    setHoverCard(prev => (
      prev && prev.item.key === item.key && prev.pinned
        ? null
        : { item, anchorRect: rect, pinned: true }
    ));
  }, [clearTimers]);

  const closeHoverCard = useCallback(() => {
    clearTimers();
    setHoverCard(null);
  }, [clearTimers]);

  const toggleOpen = () => {
    setOpen(prev => {
      const next = !prev;
      saveOpenState(next);
      return next;
    });
  };

  if (items.length === 0 && !baseBranch) return null;

  const baseName = baseBranch?.name ?? null;
  const headerTitle = gt('graphWorktreesHeader', { n: formatNumber(items.length) });
  const legendText = baseName
    ? gt('graphLegend', { base: baseName })
    : gt('graphLegendNoBase');
  const baseFocused = Boolean(baseBranch && focusedKey === baseBranch.key);

  const groupedItems = (render: (item: WorktreeListItem) => ReactNode): ReactNode => {
    if (!grouped || !viewerItem) return items.map(render);
    const othersLabel = gt('graphOtherDirectories', { n: formatNumber(otherItems.length) });
    return (
      <>
        {render(viewerItem)}
        <div role="listitem" className="git-wt-group-item">
          <button
            type="button"
            className="git-wt-group-toggle"
            aria-expanded={othersOpen}
            onClick={toggleOthers}
          >
            {othersOpen ? <ChevronDown size={14} aria-hidden="true" /> : <ChevronRight size={14} aria-hidden="true" />}
            <span>{othersLabel}</span>
          </button>
        </div>
        {othersOpen && otherItems.map(render)}
      </>
    );
  };

  const basePill = baseBranch ? (
    <button
      type="button"
      className="git-wt-base-pill"
      aria-pressed={baseFocused}
      title={gt('graphBaseBranchTip')}
      onClick={() => {
        onFocusBaseBranch(baseBranch);
        if (isPhone) onClosePhoneSheet();
      }}
    >
      <GitBranch size={12} aria-hidden="true" />
      <span>{gt('graphBaseBranchLabel', { base: baseBranch.name })}</span>
      {baseBranch.upstream && (
        <span className="git-wt-base-up">
          ↑{formatNumber(baseBranch.upstreamAhead)} ↓{formatNumber(baseBranch.upstreamBehind)}
        </span>
      )}
    </button>
  ) : null;

  // Phone (< 640px): bottom sheet opened by the "工作目录 (N)" trigger button.
  if (isPhone) {
    if (!phoneSheetOpen) return null;
    return (
      <>
        {createPortal(
          <div
            className="git-wt-sheet-overlay"
            data-theme-effective={document.documentElement.dataset.themeEffective}
            onClick={event => {
              if (event.target === event.currentTarget) onClosePhoneSheet();
            }}
          >
            <div
              ref={sheetRef}
              role="dialog"
              aria-modal="true"
              aria-label={headerTitle}
              className="git-wt-sheet"
              {...(sheetStyle ? { style: sheetStyle } : {})}
            >
              <div className="git-wt-sheet-head">
                <span className="git-wt-sheet-title">{headerTitle}</span>
                <button
                  type="button"
                  className="git-wt-sheet-close"
                  aria-label={gt('graphCloseSheet')}
                  title={gt('graphCloseSheet')}
                  onClick={onClosePhoneSheet}
                >
                  <X size={18} aria-hidden="true" />
                </button>
              </div>
              {basePill && <div className="git-wt-sheet-base">{basePill}</div>}
              <div className="git-wt-sheet-body" data-floating-scroll="">
                <div className="git-wt-rows" role="list" aria-label={gt('graphWorktreeOverview')}>
                  {groupedItems(item => (
                    <WorktreePhoneRow
                      key={item.key}
                      item={item}
                      viewingThreadId={viewingThreadId}
                      baseBranchName={baseName}
                      focused={focusedKey === item.key}
                      onFocusWorktree={picked => {
                        onFocusWorktree(picked);
                        onClosePhoneSheet();
                      }}
                      onOpenChanges={onOpenChanges}
                      onOpenThread={onOpenThread}
                      onHoverItem={scheduleHoverOpen}
                      onLeaveItem={scheduleHoverClose}
                      onPinItem={openPinnedCard}
                      onAfterAction={onClosePhoneSheet}
                    />
                  ))}
                </div>
                <p className="git-wt-legend">{legendText}</p>
              </div>
            </div>
          </div>,
          document.body,
        )}
        {hoverCard && (
          <WorktreeDetailPopover
            state={hoverCard}
            baseBranchName={baseName}
            onMouseEnter={clearTimers}
            onMouseLeave={scheduleHoverClose}
            onClose={closeHoverCard}
          />
        )}
      </>
    );
  }

  return (
    <section
      className="git-wt-section"
      aria-label={gt('graphWorktreeOverview')}
      data-open={open || undefined}
      data-compact={narrow || undefined}
    >
      <div className="git-wt-section-bar">
        <button
          type="button"
          className="git-wt-toggle"
          aria-expanded={open}
          aria-label={open ? gt('graphCollapseBranchList') : gt('graphExpandBranchList')}
          onClick={toggleOpen}
        >
          {open ? <ChevronDown size={14} aria-hidden="true" /> : <ChevronRight size={14} aria-hidden="true" />}
          <span className="git-wt-section-title">{headerTitle}</span>
        </button>
        {basePill && <div className="git-wt-section-end">{basePill}</div>}
      </div>

      {open && (
        <div className="git-wt-strip-wrap">
          <HorizontalScrollStrip
            size="card"
            className="git-wt-hscroll"
            trackClassName="git-wt-strip-track"
            role="list"
            ariaLabel={gt('graphWorktreeOverview')}
            watchDeps={[items.length, narrow, othersOpen]}
          >
            {groupedItems(item => (
              <WorktreeStripCard
                key={item.key}
                item={item}
                viewingThreadId={viewingThreadId}
                baseBranchName={baseName}
                focused={focusedKey === item.key}
                onFocusWorktree={onFocusWorktree}
                onOpenChanges={onOpenChanges}
                onOpenThread={onOpenThread}
                onHoverItem={scheduleHoverOpen}
                onLeaveItem={scheduleHoverClose}
                onPinItem={openPinnedCard}
              />
            ))}
          </HorizontalScrollStrip>
          <div className="git-wt-footer">
            <p className="git-wt-legend">{legendText}</p>
          </div>
        </div>
      )}

      {hoverCard && (
        <WorktreeDetailPopover
          state={hoverCard}
          baseBranchName={baseName}
          onMouseEnter={clearTimers}
          onMouseLeave={scheduleHoverClose}
          onClose={closeHoverCard}
        />
      )}
    </section>
  );
}
