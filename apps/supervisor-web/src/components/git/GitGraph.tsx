import {
  useCallback,
  useEffect,
  useId,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent,
} from 'react';
import { createPortal } from 'react-dom';
import { Info, Search, Tag, X } from 'lucide-react';
import {
  AgentChip,
  CopyButton,
  ErrorMark,
  formatLongTimestamp,
  formatRelativeTime,
  threadThemeAgentKey,
  useAgentArt,
  useVisibleClock,
} from '@pockymoe/thread-ui';
import { formatNumber, useI18n } from '@pockymoe/thread-ui/i18n';
import {
  fetchThreadGitGraph,
  isGitGraphUnsupported,
  type GitGraphCommit,
  type GitGraphQuery,
  type GitGraphRef,
  type GitGraphResponse,
  type GitGraphThread,
  type GitGraphWorkingCopy,
} from '../../lib/gitApi';
import { gitText as gt } from '../../lib/gitI18n';
import {
  appendGraphCommits,
  buildGraphDisplayRows,
  computeBranchReachableOids,
  countOverflowLanes,
  createGraphLayout,
  laneColorVar,
  type GraphDisplayRow,
  type GraphLayoutState,
} from './gitGraphLayout';
import './git-graph.css';

export interface GitGraphProps {
  threadId: string;
  workingCopyId?: string | undefined;
  deviceId?: string | null | undefined;
  refreshKey?: string | undefined;
  selectedOid?: string | null | undefined;
  onSelectCommit?: ((commit: GitGraphCommit) => void) | undefined;
  onOpenChanges?: ((workingCopyId: string) => void) | undefined;
  onWorkingCopiesChange?: ((workingCopies: GitGraphWorkingCopy[]) => void) | undefined;
  onUnsupported?: (() => void) | undefined;
  loadGraph?: ((query: GitGraphQuery, signal?: AbortSignal) => Promise<GitGraphResponse>) | undefined;
}

type FilterMode = 'all' | 'current' | 'remotes';

interface BranchCardItem {
  key: string;
  label: string;
  tipOid: string | null;
  colourIndex: number;
  workingCopy: GitGraphWorkingCopy | null;
  ref: GitGraphRef | null;
  lastCommitAt: string | null;
  isCurrentWorkingCopy: boolean;
}

interface PopoverState {
  commit: GitGraphCommit;
  refs: GitGraphRef[];
  anchorRect: DOMRect;
  pinned: boolean;
}

const PAGE_LIMIT = 200;
const OVERSCAN = 12;
const DESKTOP_ROW_HEIGHT = 30;
const PHONE_ROW_HEIGHT = 44;
const NARROW_WIDTH_PX = 450;
const NARROW_MAX_LANES = 5;
const WIDE_MAX_LANES = 10;
const MAX_EXTRA_BRANCH_CARDS = 6;

function shortOid(oid: string): string {
  return oid.slice(0, 7);
}

function baseDir(path: string): string {
  return path.replace(/[\\/]+$/, '').split(/[\\/]/).pop() || path;
}

function formatThreadStatus(thread: GitGraphThread, currentThreadId: string): { label: string; running: boolean } {
  const running = thread.status === 'running' || thread.status === 'recovering';
  if (thread.id === currentThreadId) {
    return { label: running ? gt('graphThreadRunning') : gt('graphThreadCurrent'), running };
  }
  if (running) return { label: gt('graphThreadRunning'), running: true };
  if (thread.status === 'failed' || thread.status === 'system_error') return { label: gt('graphThreadFailed'), running: false };
  if (thread.status === 'interrupted') return { label: gt('graphThreadInterrupted'), running: false };
  return { label: gt('graphThreadIdle'), running: false };
}

function agentKeyForThread(thread: GitGraphThread): string | undefined {
  return threadThemeAgentKey({
    provider: thread.provider,
    agentId: thread.agentId,
  });
}

function refSortOrder(ref: GitGraphRef): number {
  if (ref.current && ref.kind === 'local') return 0;
  if (ref.kind === 'head') return 1;
  if (ref.kind === 'local' && !ref.isDefault) return 2;
  if (ref.kind === 'local' && ref.isDefault) return 3;
  if (ref.kind === 'remote' && ref.isDefault) return 4;
  if (ref.kind === 'remote') return 5;
  return 6;
}

function refBadgeStyle(ref: GitGraphRef): 'solid' | 'outline' {
  if (ref.kind === 'local' && !ref.isDefault) return 'solid';
  if (ref.kind === 'head') return 'solid';
  return 'outline';
}

function rowKey(row: GraphDisplayRow): string {
  return row.kind === 'uncommitted' ? `uncommitted:${row.workingCopy.id}` : `commit:${row.commit.oid}`;
}

function usePhoneRows(): boolean {
  const [phone, setPhone] = useState(() => {
    if (typeof window === 'undefined' || typeof window.matchMedia !== 'function') return false;
    return window.matchMedia('(max-width: 640px), (pointer: coarse)').matches;
  });
  useEffect(() => {
    if (typeof window === 'undefined' || typeof window.matchMedia !== 'function') return;
    const mq = window.matchMedia('(max-width: 640px), (pointer: coarse)');
    const update = () => setPhone(mq.matches);
    update();
    mq.addEventListener?.('change', update);
    return () => mq.removeEventListener?.('change', update);
  }, []);
  return phone;
}

/** One SVG lane segment for a single virtualised row. Decorative (`aria-hidden`). */
function RowLanesSvg({
  row,
  rowHeight,
  visibleLaneCount,
  maxVisibleLanes,
  narrow,
}: {
  row: GraphDisplayRow;
  rowHeight: number;
  visibleLaneCount: number;
  maxVisibleLanes: number;
  narrow: boolean;
}) {
  const step = narrow ? 14 : 18;
  const pad = narrow ? 10 : 12;
  const lanes = Math.max(1, Math.min(visibleLaneCount, maxVisibleLanes));
  const width = pad * 2 + (lanes - 1) * step;
  const midY = rowHeight / 2;
  const xOf = (lane: number) => pad + Math.min(lane, lanes - 1) * step;
  const overflow = countOverflowLanes(row, lanes);

  const isMerge = row.kind === 'commit' && row.commit.parents.length > 1;
  const nodeColor = laneColorVar(row.colourIndex);
  const nodeX = xOf(row.lane);

  return (
    <span className="git-graph-lanes-wrap" aria-hidden="true">
      <svg
        className="git-graph-lanes"
        width={width}
        height={rowHeight}
        viewBox={`0 0 ${width} ${rowHeight}`}
      >
        {row.throughLanes
          .filter(t => t.lane < lanes)
          .map(t => (
            <path
              key={`t-${t.lane}`}
              d={`M${xOf(t.lane)} 0V${rowHeight}`}
              stroke={laneColorVar(t.colourIndex)}
              strokeWidth={2}
              fill="none"
            />
          ))}
        {row.kind === 'commit' && row.incomingUncommitted && (
          <path
            d={`M${nodeX} 0V${midY}`}
            stroke={nodeColor}
            strokeWidth={2}
            strokeDasharray="3 3"
            fill="none"
          />
        )}
        {row.edgesIn.map((edge, index) => {
          const x1 = xOf(edge.fromLane);
          const x2 = xOf(edge.toLane);
          const d = x1 === x2
            ? `M${x1} 0V${midY}`
            : `M${x1} 0C${x1} ${(midY * 0.6).toFixed(1)} ${x2} ${(midY * 0.4).toFixed(1)} ${x2} ${midY}`;
          return (
            <path
              key={`in-${index}-${edge.fromLane}-${edge.toLane}`}
              d={d}
              stroke={laneColorVar(edge.colourIndex)}
              strokeWidth={2}
              strokeDasharray={edge.dashed ? '3 3' : undefined}
              fill="none"
            />
          );
        })}
        {row.edgesOut.map((edge, index) => {
          const x1 = xOf(edge.fromLane);
          const x2 = xOf(edge.toLane);
          const span = rowHeight - midY;
          const d = x1 === x2
            ? `M${x1} ${midY}V${rowHeight}`
            : `M${x1} ${midY}C${x1} ${(midY + span * 0.6).toFixed(1)} ${x2} ${(midY + span * 0.4).toFixed(1)} ${x2} ${rowHeight}`;
          return (
            <path
              key={`out-${index}-${edge.fromLane}-${edge.toLane}`}
              d={d}
              stroke={laneColorVar(edge.colourIndex)}
              strokeWidth={2}
              strokeDasharray={edge.dashed ? '3 3' : undefined}
              fill="none"
            />
          );
        })}
        {row.kind === 'uncommitted' ? (
          <circle
            cx={nodeX}
            cy={midY}
            r={4.5}
            fill="var(--theme-panel)"
            stroke={nodeColor}
            strokeWidth={2}
            strokeDasharray="2.5 2"
          />
        ) : isMerge ? (
          <>
            <circle
              cx={nodeX}
              cy={midY}
              r={4.8}
              fill="var(--theme-panel)"
              stroke={nodeColor}
              strokeWidth={2}
            />
            <circle cx={nodeX} cy={midY} r={1.8} fill={nodeColor} />
          </>
        ) : (
          <circle
            cx={nodeX}
            cy={midY}
            r={4.2}
            fill={nodeColor}
            stroke="var(--theme-panel)"
            strokeWidth={1.5}
          />
        )}
      </svg>
      {overflow > 0 && (
        <span className="git-graph-lane-more" title={gt('graphMoreLanes', { n: overflow })}>
          +{overflow}
        </span>
      )}
    </span>
  );
}

/** Floating detail card for a hovered, keyboard-focused or tapped commit. */
function CommitDetailPopover({
  popover,
  clockNow,
  onMouseEnter,
  onMouseLeave,
  onClose,
}: {
  popover: PopoverState;
  clockNow: number;
  onMouseEnter: () => void;
  onMouseLeave: () => void;
  onClose: () => void;
}) {
  const cardRef = useRef<HTMLDivElement>(null);
  const [coords, setCoords] = useState<{ top: number; left: number }>(() => ({
    top: popover.anchorRect.bottom + 6,
    left: popover.anchorRect.left + 12,
  }));

  useLayoutEffect(() => {
    const el = cardRef.current;
    if (!el) return;
    const box = el.getBoundingClientRect();
    const vv = window.visualViewport;
    const vw = vv?.width ?? window.innerWidth;
    const vh = vv?.height ?? window.innerHeight;
    const offsetLeft = vv?.offsetLeft ?? 0;
    const offsetTop = vv?.offsetTop ?? 0;

    const preferredLeft = popover.anchorRect.left + 20;
    const left = Math.max(offsetLeft + 8, Math.min(preferredLeft, offsetLeft + vw - box.width - 8));
    let top = popover.anchorRect.bottom + 6;
    if (top + box.height > offsetTop + vh - 8) {
      top = Math.max(offsetTop + 8, popover.anchorRect.top - box.height - 6);
    }
    setCoords({ top, left });
  }, [popover]);

  useEffect(() => {
    const onPointerDown = (event: PointerEvent) => {
      const target = event.target as HTMLElement | null;
      if (cardRef.current?.contains(target) || target?.closest('.git-graph-inspect-btn')) return;
      onClose();
    };
    const onResize = () => onClose();
    document.addEventListener('pointerdown', onPointerDown);
    window.addEventListener('resize', onResize);
    return () => {
      document.removeEventListener('pointerdown', onPointerDown);
      window.removeEventListener('resize', onResize);
    };
  }, [onClose]);

  const { commit, refs } = popover;
  const currentLocal = refs.find(r => r.kind === 'local' && r.current);
  const displayRefs = refs.filter(r => !(r.kind === 'head' && currentLocal));

  return createPortal(
    <div
      ref={cardRef}
      role="dialog"
      aria-label={commit.subject}
      className="git-graph-popover"
      style={{ top: coords.top, left: coords.left }}
      onMouseEnter={onMouseEnter}
      onMouseLeave={onMouseLeave}
    >
      <p className="git-graph-popover-subject">{commit.subject}</p>
      <dl className="git-graph-popover-grid">
        <dt>{gt('graphAuthor')}</dt>
        <dd>{commit.author}</dd>
        <dt>{gt('graphDate')}</dt>
        <dd>
          <time dateTime={commit.authoredAt}>{formatLongTimestamp(commit.authoredAt)}</time>
          <span>·</span>
          <span>{formatRelativeTime(commit.authoredAt, clockNow)}</span>
        </dd>
        <dt>{gt('graphCommitId')}</dt>
        <dd>
          <span className="git-graph-popover-hash">
            <code>{commit.oid}</code>
            <CopyButton value={commit.oid} label={gt('graphCopyHash')} />
          </span>
        </dd>
        {displayRefs.length > 0 && (
          <>
            <dt>{gt('graphRefs')}</dt>
            <dd>
              {displayRefs.map(r => (
                <span
                  key={`${r.kind}:${r.name}`}
                  className="git-graph-ref"
                  data-kind={r.kind}
                  data-style={refBadgeStyle(r)}
                  style={{ '--ref-color': 'var(--theme-accent-strong, var(--theme-accent-solid))' } as React.CSSProperties}
                >
                  {r.current && r.kind === 'local' ? `HEAD → ${r.name}` : r.name}
                </span>
              ))}
            </dd>
          </>
        )}
        {commit.parents.length > 0 && (
          <>
            <dt>{gt('graphParents')}</dt>
            <dd>
              {commit.parents.map(parent => (
                <code key={parent}>{shortOid(parent)}</code>
              ))}
            </dd>
          </>
        )}
      </dl>
    </div>,
    document.body,
  );
}

/** Multi-branch commit graph: horizontal branch/agent cards, scope filters + find,
    and a virtualised commit graph with one SVG lane segment per row. */
export function GitGraph({
  threadId,
  workingCopyId,
  deviceId,
  refreshKey,
  selectedOid,
  onSelectCommit,
  onOpenChanges,
  onWorkingCopiesChange,
  onUnsupported,
  loadGraph,
}: GitGraphProps) {
  useI18n();
  const findInputId = useId();
  const rootRef = useRef<HTMLDivElement>(null);
  const scrollRef = useRef<HTMLDivElement>(null);
  const findInputRef = useRef<HTMLInputElement>(null);
  const hoverTimerRef = useRef<number | null>(null);
  const closeTimerRef = useRef<number | null>(null);
  const focusRafRef = useRef<number | null>(null);

  const [rootEl, setRootEl] = useState<HTMLDivElement | null>(null);
  const [containerWidth, setContainerWidth] = useState(0);
  const [scrollTop, setScrollTop] = useState(0);
  const [viewportHeight, setViewportHeight] = useState(480);

  const [filterMode, setFilterMode] = useState<FilterMode>('all');
  const [findOpen, setFindOpen] = useState(false);
  const [findQuery, setFindQuery] = useState('');
  const [focusedBranchKey, setFocusedBranchKey] = useState<string | null>(null);
  const [activeIndex, setActiveIndex] = useState(0);
  const [popover, setPopover] = useState<PopoverState | null>(null);

  const [meta, setMeta] = useState<Omit<GitGraphResponse, 'commits'> | null>(null);
  const [layout, setLayout] = useState<GraphLayoutState>(() => createGraphLayout());
  const [loading, setLoading] = useState(true);
  const [loadingMore, setLoadingMore] = useState(false);
  const [error, setError] = useState<unknown>(null);
  const [revision, setRevision] = useState(0);

  const isPhone = usePhoneRows();
  const rowHeight = isPhone ? PHONE_ROW_HEIGHT : DESKTOP_ROW_HEIGHT;
  const narrow = containerWidth > 0 && containerWidth <= NARROW_WIDTH_PX;
  const clockNow = useVisibleClock(true, 60_000, rootEl);

  const setRootNode = useCallback((node: HTMLDivElement | null) => {
    rootRef.current = node;
    setRootEl(node);
  }, []);

  // Measure container width & scroll viewport height without per-frame loops.
  useEffect(() => {
    const root = rootRef.current;
    const scroll = scrollRef.current;
    const measure = () => {
      if (root) setContainerWidth(root.clientWidth);
      if (scroll && scroll.clientHeight > 0) setViewportHeight(scroll.clientHeight);
    };
    measure();
    if (typeof ResizeObserver === 'undefined') return;
    const observer = new ResizeObserver(measure);
    if (root) observer.observe(root);
    if (scroll) observer.observe(scroll);
    return () => observer.disconnect();
  }, [loading, meta]);

  const onWorkingCopiesChangeRef = useRef(onWorkingCopiesChange);
  useEffect(() => {
    onWorkingCopiesChangeRef.current = onWorkingCopiesChange;
  }, [onWorkingCopiesChange]);

  const fetcher = useCallback(
    (query: GitGraphQuery, signal?: AbortSignal) => (
      loadGraph ? loadGraph(query, signal) : fetchThreadGitGraph(threadId, query, deviceId, signal)
    ),
    [loadGraph, threadId, deviceId],
  );

  // Initial / filter / refresh load.
  useEffect(() => {
    const controller = new AbortController();
    setLoading(true);
    setError(null);
    setPopover(null);
    const refsParam: 'all' | 'current' = filterMode === 'current' ? 'current' : 'all';
    const remotesParam = filterMode === 'remotes';
    void fetcher(
      { workingCopyId, refs: refsParam, remotes: remotesParam, limit: PAGE_LIMIT },
      controller.signal,
    ).then(response => {
      if (controller.signal.aborted) return;
      const headOid = response.refs.find(r => r.current)?.oid
        ?? response.workingCopies.find(wc => wc.id === response.workingCopyId)?.head
        ?? null;
      const { commits, ...rest } = response;
      setMeta(rest);
      onWorkingCopiesChangeRef.current?.(rest.workingCopies);
      setLayout(createGraphLayout({ currentHeadOid: headOid, initialCommits: commits }));
      setActiveIndex(0);
      setScrollTop(0);
      scrollRef.current?.scrollTo?.({ top: 0 });
    }).catch(caught => {
      if (controller.signal.aborted) return;
      if (isGitGraphUnsupported(caught)) {
        onUnsupported?.();
      }
      setError(caught);
    }).finally(() => {
      if (!controller.signal.aborted) setLoading(false);
    });
    return () => controller.abort();
  }, [fetcher, workingCopyId, filterMode, refreshKey, revision, onUnsupported]);

  // Incremental next-page loader (preserves existing lane assignments).
  const loadMore = useCallback(() => {
    if (!meta?.hasMore || !meta.nextCursor || loading || loadingMore) return;
    const cursor = meta.nextCursor;
    const refsParam: 'all' | 'current' = filterMode === 'current' ? 'current' : 'all';
    const remotesParam = filterMode === 'remotes';
    setLoadingMore(true);
    void fetcher({
      workingCopyId,
      refs: refsParam,
      remotes: remotesParam,
      limit: PAGE_LIMIT,
      cursor,
    }).then(response => {
      setLayout(prev => appendGraphCommits(prev, response.commits));
      setMeta(prev => (prev ? {
        ...prev,
        nextCursor: response.nextCursor,
        hasMore: response.hasMore,
        truncated: prev.truncated || response.truncated,
      } : null));
    }).catch(() => {
      // Background page load failure leaves already-loaded rows intact.
    }).finally(() => {
      setLoadingMore(false);
    });
  }, [meta, loading, loadingMore, filterMode, fetcher, workingCopyId]);

  const allCommits = useMemo(() => layout.rows.map(row => row.commit), [layout.rows]);

  // Group refs by OID for fast badge lookup.
  const refsByOid = useMemo(() => {
    const map = new Map<string, GitGraphRef[]>();
    for (const ref of meta?.refs ?? []) {
      const list = map.get(ref.oid) ?? [];
      list.push(ref);
      map.set(ref.oid, list);
    }
    return map;
  }, [meta?.refs]);

  const localRefByName = useMemo(() => {
    const map = new Map<string, GitGraphRef>();
    for (const ref of meta?.refs ?? []) {
      if (ref.kind === 'local') map.set(ref.name, ref);
    }
    return map;
  }, [meta?.refs]);

  const commitDateByOid = useMemo(() => {
    const map = new Map<string, string>();
    for (const row of layout.rows) {
      map.set(row.commit.oid, row.commit.authoredAt);
    }
    return map;
  }, [layout.rows]);

  // Build ordered branch overview cards: working copies first (current thread's first),
  // then recently active local branches without a working copy.
  const branchCards = useMemo<BranchCardItem[]>(() => {
    if (!meta) return [];
    const cards: BranchCardItem[] = [];
    const coveredBranches = new Set<string>();

    for (let i = 0; i < meta.workingCopies.length; i += 1) {
      const wc = meta.workingCopies[i]!;
      const ref = wc.branch ? localRefByName.get(wc.branch) ?? null : null;
      if (wc.branch) coveredBranches.add(wc.branch);
      const tipOid = wc.head ?? ref?.oid ?? null;
      const laneInfo = tipOid ? layout.oidToLane.get(tipOid) : undefined;
      cards.push({
        key: `wc:${wc.id}`,
        label: wc.branch ?? (wc.head ? `${gt('graphDetachedHead')} (${shortOid(wc.head)})` : gt('graphDetachedHead')),
        tipOid,
        colourIndex: laneInfo?.colourIndex ?? (i % 6),
        workingCopy: wc,
        ref,
        lastCommitAt: ref?.committerDate ?? (tipOid ? commitDateByOid.get(tipOid) ?? null : null),
        isCurrentWorkingCopy: wc.id === meta.workingCopyId,
      });
    }

    const extraLocals = meta.refs
      .filter(ref => ref.kind === 'local' && !coveredBranches.has(ref.name))
      .slice(0, MAX_EXTRA_BRANCH_CARDS);

    for (let i = 0; i < extraLocals.length; i += 1) {
      const ref = extraLocals[i]!;
      const laneInfo = layout.oidToLane.get(ref.oid);
      cards.push({
        key: `ref:${ref.name}`,
        label: ref.name,
        tipOid: ref.oid,
        colourIndex: laneInfo?.colourIndex ?? ((cards.length + i) % 6),
        workingCopy: null,
        ref,
        lastCommitAt: ref.committerDate ?? commitDateByOid.get(ref.oid) ?? null,
        isCurrentWorkingCopy: false,
      });
    }
    return cards;
  }, [meta, localRefByName, layout.oidToLane, commitDateByOid]);

  // Activate theme pack agent art on AgentChip elements when cards/themes change.
  useAgentArt(rootRef, [branchCards]);

  // Build display rows (commits + uncommitted rows above dirty working copies).
  const unfilteredRows = useMemo(
    () => buildGraphDisplayRows(layout.rows, meta?.workingCopies ?? []),
    [layout.rows, meta?.workingCopies],
  );

  // Filter rows by subject, hash, or author when Find is non-empty.
  const normalizedFind = findQuery.trim().toLowerCase();
  const displayRows = useMemo(() => {
    if (!normalizedFind) return unfilteredRows;
    return unfilteredRows.filter(row => {
      if (row.kind === 'uncommitted') {
        return (row.workingCopy.branch ?? '').toLowerCase().includes(normalizedFind)
          || gt('graphUncommitted').toLowerCase().includes(normalizedFind);
      }
      return row.commit.subject.toLowerCase().includes(normalizedFind)
        || row.commit.oid.toLowerCase().includes(normalizedFind)
        || row.commit.author.toLowerCase().includes(normalizedFind);
    });
  }, [unfilteredRows, normalizedFind]);

  // Reachable commit OIDs for the focused branch card (to dim unrelated branches).
  const focusedCard = useMemo(
    () => (focusedBranchKey ? branchCards.find(card => card.key === focusedBranchKey) ?? null : null),
    [branchCards, focusedBranchKey],
  );
  const focusedReachable = useMemo(
    () => (focusedCard?.tipOid ? computeBranchReachableOids(allCommits, focusedCard.tipOid) : null),
    [allCommits, focusedCard],
  );

  // Focus a branch card and scroll directly to its tip (or uncommitted row).
  const toggleFocusCard = useCallback((card: BranchCardItem) => {
    setFocusedBranchKey(prev => {
      const next = prev === card.key ? null : card.key;
      if (next) {
        const targetIndex = displayRows.findIndex(row => (
          (card.workingCopy && row.kind === 'uncommitted' && row.workingCopy.id === card.workingCopy.id)
          || (card.tipOid && row.kind === 'commit' && row.commit.oid === card.tipOid)
        ));
        if (targetIndex >= 0) {
          setActiveIndex(targetIndex);
          const scrollEl = scrollRef.current;
          if (scrollEl) {
            const targetTop = Math.max(0, targetIndex * rowHeight - rowHeight * 2);
            scrollEl.scrollTo?.({ top: targetTop, behavior: 'smooth' });
            setScrollTop(targetTop);
          }
        }
      }
      return next;
    });
  }, [displayRows, rowHeight]);

  // Virtual window computation.
  const maxVisibleLanes = narrow ? NARROW_MAX_LANES : WIDE_MAX_LANES;
  const visibleLaneCount = Math.min(Math.max(1, layout.maxLane + 1), maxVisibleLanes);

  const clampedActive = displayRows.length > 0 ? Math.min(activeIndex, displayRows.length - 1) : 0;
  const startIndex = Math.max(0, Math.floor(scrollTop / rowHeight) - OVERSCAN);
  const endIndex = Math.min(
    displayRows.length,
    Math.ceil((scrollTop + Math.max(viewportHeight, rowHeight * 10)) / rowHeight) + OVERSCAN,
  );
  const visibleSlice = displayRows.slice(startIndex, endIndex);
  const topSpacerHeight = startIndex * rowHeight;
  const bottomSpacerHeight = Math.max(0, (displayRows.length - endIndex) * rowHeight);

  // Trigger infinite scroll when approaching the bottom of loaded rows.
  useEffect(() => {
    if (!normalizedFind && meta?.hasMore && !loading && !loadingMore && displayRows.length > 0 && endIndex >= displayRows.length - 8) {
      loadMore();
    }
  }, [normalizedFind, meta?.hasMore, loading, loadingMore, displayRows.length, endIndex, loadMore]);

  // Hover & focus popover management.
  const clearTimers = useCallback(() => {
    if (hoverTimerRef.current !== null) {
      window.clearTimeout(hoverTimerRef.current);
      hoverTimerRef.current = null;
    }
    if (closeTimerRef.current !== null) {
      window.clearTimeout(closeTimerRef.current);
      closeTimerRef.current = null;
    }
    if (focusRafRef.current !== null) {
      window.cancelAnimationFrame(focusRafRef.current);
      focusRafRef.current = null;
    }
  }, []);

  useEffect(() => () => clearTimers(), [clearTimers]);

  const scheduleHoverOpen = useCallback((commit: GitGraphCommit, anchor: HTMLElement) => {
    clearTimers();
    const rect = anchor.getBoundingClientRect();
    hoverTimerRef.current = window.setTimeout(() => {
      setPopover({
        commit,
        refs: refsByOid.get(commit.oid) ?? [],
        anchorRect: rect,
        pinned: false,
      });
    }, 220);
  }, [clearTimers, refsByOid]);

  const scheduleHoverClose = useCallback(() => {
    clearTimers();
    closeTimerRef.current = window.setTimeout(() => {
      setPopover(prev => (prev?.pinned ? prev : null));
    }, 160);
  }, [clearTimers]);

  const openPinnedPopover = useCallback((commit: GitGraphCommit, anchor: HTMLElement) => {
    clearTimers();
    const rect = anchor.getBoundingClientRect();
    setPopover(prev => (
      prev && prev.commit.oid === commit.oid && prev.pinned
        ? null
        : { commit, refs: refsByOid.get(commit.oid) ?? [], anchorRect: rect, pinned: true }
    ));
  }, [clearTimers, refsByOid]);

  const closePopover = useCallback(() => {
    clearTimers();
    setPopover(null);
  }, [clearTimers]);

  const activateRow = useCallback((row: GraphDisplayRow) => {
    closePopover();
    if (row.kind === 'uncommitted') {
      onOpenChanges?.(row.workingCopy.id);
    } else {
      onSelectCommit?.(row.commit);
    }
  }, [closePopover, onOpenChanges, onSelectCommit]);

  const scrollToIndex = useCallback((index: number) => {
    const scrollEl = scrollRef.current;
    if (!scrollEl) return;
    const itemTop = index * rowHeight;
    const itemBottom = itemTop + rowHeight;
    const viewTop = scrollEl.scrollTop;
    const viewBottom = viewTop + (scrollEl.clientHeight || viewportHeight);
    if (itemTop < viewTop) {
      scrollEl.scrollTop = itemTop;
      setScrollTop(itemTop);
    } else if (itemBottom > viewBottom) {
      const nextTop = Math.max(0, itemBottom - (scrollEl.clientHeight || viewportHeight));
      scrollEl.scrollTop = nextTop;
      setScrollTop(nextTop);
    }
  }, [rowHeight, viewportHeight]);

  const focusRowIndex = useCallback((nextIndex: number) => {
    if (displayRows.length === 0) return;
    const bounded = Math.max(0, Math.min(nextIndex, displayRows.length - 1));
    setActiveIndex(bounded);
    scrollToIndex(bounded);
    if (focusRafRef.current !== null) {
      window.cancelAnimationFrame(focusRafRef.current);
    }
    focusRafRef.current = window.requestAnimationFrame(() => {
      focusRafRef.current = null;
      const el = scrollRef.current?.querySelector<HTMLElement>(`[data-row-index="${bounded}"]`);
      el?.focus();
    });
  }, [displayRows.length, scrollToIndex]);

  const onListKeyDown = useCallback((event: KeyboardEvent<HTMLDivElement>) => {
    if (displayRows.length === 0) return;
    if (event.key === 'ArrowDown') {
      event.preventDefault();
      focusRowIndex(clampedActive + 1);
    } else if (event.key === 'ArrowUp') {
      event.preventDefault();
      focusRowIndex(clampedActive - 1);
    } else if (event.key === 'Home') {
      event.preventDefault();
      focusRowIndex(0);
    } else if (event.key === 'End') {
      event.preventDefault();
      focusRowIndex(displayRows.length - 1);
    } else if (event.key === 'Enter' || event.key === ' ') {
      const target = event.target as HTMLElement | null;
      if (target?.closest('.git-graph-inspect-btn')) return;
      event.preventDefault();
      const row = displayRows[clampedActive];
      if (row) activateRow(row);
    } else if (event.key === 'Escape') {
      if (popover) {
        event.preventDefault();
        closePopover();
      }
    }
  }, [displayRows, clampedActive, focusRowIndex, activateRow, popover, closePopover]);

  const toggleFind = useCallback(() => {
    setFindOpen(prev => {
      const next = !prev;
      if (next) {
        window.requestAnimationFrame(() => findInputRef.current?.focus());
      } else {
        setFindQuery('');
      }
      return next;
    });
  }, []);

  // Compact summary hint on the right side of the filter bar (e.g. "main 之后的 15 个提交").
  const summaryText = useMemo(() => {
    if (normalizedFind) {
      return gt('graphMatches', { n: formatNumber(displayRows.length) });
    }
    const defaultBranch = meta?.defaultBranch;
    const targetRef = focusedCard?.ref ?? meta?.refs.find(r => r.kind === 'local' && r.current) ?? null;
    if (defaultBranch && targetRef && !targetRef.isDefault && targetRef.aheadOfDefault && targetRef.aheadOfDefault > 0) {
      return gt('graphCommitsAheadOf', { base: defaultBranch, n: formatNumber(targetRef.aheadOfDefault) });
    }
    return null;
  }, [normalizedFind, displayRows.length, meta?.defaultBranch, meta?.refs, focusedCard]);

  return (
    <div ref={setRootNode} className="git-graph" data-testid="git-graph" data-narrow={narrow || undefined}>
      {/* 1. Branch overview cards */}
      {branchCards.length > 0 && (
        <div className="git-graph-cards" role="region" aria-label={gt('graphBranchOverview')}>
          {branchCards.map(card => {
            const focused = focusedBranchKey === card.key;
            const primaryThread = card.workingCopy?.threads[0] ?? null;
            const extraThreadCount = Math.max(0, (card.workingCopy?.threads.length ?? 0) - 1);
            const threadState = primaryThread ? formatThreadStatus(primaryThread, threadId) : null;
            const dirtyFiles = card.workingCopy?.dirty?.files ?? 0;

            let distanceLabel: string | null = null;
            let distanceTitle: string | undefined;
            if (card.ref?.upstream) {
              distanceLabel = `↑${formatNumber(card.ref.ahead)} ↓${formatNumber(card.ref.behind)}`;
              distanceTitle = gt('graphAheadBehind', {
                ahead: formatNumber(card.ref.ahead),
                behind: formatNumber(card.ref.behind),
              });
            } else if (meta?.defaultBranch && card.ref && !card.ref.isDefault && card.ref.aheadOfDefault !== undefined) {
              distanceLabel = `${meta.defaultBranch} +${formatNumber(card.ref.aheadOfDefault)}`;
              distanceTitle = gt('graphAheadOfBase', {
                base: meta.defaultBranch,
                n: formatNumber(card.ref.aheadOfDefault),
              });
            } else if (card.ref?.isDefault) {
              distanceLabel = gt('graphDefaultBranch');
            }

            return (
              <div
                key={card.key}
                className="git-graph-card"
                data-focused={focused || undefined}
              >
                <button
                  type="button"
                  className="git-graph-card-focus"
                  aria-pressed={focused}
                  aria-label={focused ? gt('graphClearFocus', { name: card.label }) : gt('graphFocusBranch', { name: card.label })}
                  onClick={() => toggleFocusCard(card)}
                >
                  <span className="git-graph-card-head">
                    <span
                      className="git-graph-card-dot"
                      style={{ background: laneColorVar(card.colourIndex) }}
                      aria-hidden="true"
                    />
                    <span className="git-graph-card-branch" title={card.label}>{card.label}</span>
                  </span>
                  <span className="git-graph-card-who">
                    {primaryThread && threadState ? (
                      <>
                        <AgentChip agent={agentKeyForThread(primaryThread)} />
                        <span className="git-graph-card-who-text" title={primaryThread.title}>
                          {primaryThread.title}
                          {extraThreadCount > 0 ? ` +${extraThreadCount}` : ''}
                        </span>
                        <span aria-hidden="true">·</span>
                        <span className="git-graph-card-status" data-running={threadState.running || undefined}>
                          {threadState.label}
                        </span>
                      </>
                    ) : card.workingCopy ? (
                      <span className="git-graph-card-who-text">{baseDir(card.workingCopy.path)}</span>
                    ) : (
                      <span className="git-graph-card-who-text">
                        {card.ref?.isDefault ? gt('graphDefaultBranch') : gt('graphLocalBranch')}
                      </span>
                    )}
                  </span>
                </button>
                <span className="git-graph-card-meta">
                  {distanceLabel && (
                    <span className="git-graph-card-distance" title={distanceTitle}>{distanceLabel}</span>
                  )}
                  {card.workingCopy && (
                    dirtyFiles > 0 && onOpenChanges ? (
                      <button
                        type="button"
                        className="git-graph-card-dirty-btn"
                        aria-label={gt('graphOpenChanges', { name: card.label })}
                        title={gt('graphOpenChanges', { name: card.label })}
                        onClick={() => onOpenChanges(card.workingCopy!.id)}
                      >
                        {gt(dirtyFiles === 1 ? 'graphDirtyOne' : 'graphDirtyCount', { n: formatNumber(dirtyFiles) })}
                      </button>
                    ) : (
                      <span className={dirtyFiles > 0 ? 'git-graph-card-dirty' : undefined}>
                        {dirtyFiles > 0
                          ? gt(dirtyFiles === 1 ? 'graphDirtyOne' : 'graphDirtyCount', { n: formatNumber(dirtyFiles) })
                          : gt('graphTreeClean')}
                      </span>
                    )
                  )}
                  {card.lastCommitAt && (
                    <time dateTime={card.lastCommitAt} title={formatLongTimestamp(card.lastCommitAt)}>
                      {formatRelativeTime(card.lastCommitAt, clockNow)}
                    </time>
                  )}
                </span>
              </div>
            );
          })}
        </div>
      )}

      {/* 2. Scope filters & find */}
      <div className="git-graph-filters">
        <div className="git-graph-chips" role="group" aria-label={gt('graphFilterLabel')}>
          <button
            type="button"
            className="git-graph-chip"
            aria-pressed={filterMode === 'all'}
            onClick={() => setFilterMode('all')}
          >
            {gt('graphAllBranches')}
          </button>
          <button
            type="button"
            className="git-graph-chip"
            aria-pressed={filterMode === 'current'}
            onClick={() => setFilterMode('current')}
          >
            {gt('graphCurrentBranch')}
          </button>
          <button
            type="button"
            className="git-graph-chip"
            aria-pressed={filterMode === 'remotes'}
            onClick={() => setFilterMode('remotes')}
          >
            {gt('graphIncludeRemotes')}
          </button>
        </div>
        <div className="git-graph-filters-end">
          {summaryText && <span className="git-graph-summary">{summaryText}</span>}
          {error ? (
            <ErrorMark
              message={gt('graphLoadFailed')}
              detail={error instanceof Error ? error.message : String(error)}
              onRetry={() => setRevision(v => v + 1)}
            />
          ) : null}
          <button
            type="button"
            className="git-graph-icon-btn"
            aria-label={gt('graphFindLabel')}
            title={gt('graphFindLabel')}
            aria-expanded={findOpen}
            aria-controls={findOpen ? findInputId : undefined}
            onClick={toggleFind}
          >
            <Search aria-hidden="true" />
          </button>
        </div>
      </div>

      {findOpen && (
        <div className="git-graph-find">
          <Search className="git-graph-find-icon" aria-hidden="true" />
          <input
            ref={findInputRef}
            id={findInputId}
            type="search"
            value={findQuery}
            placeholder={gt('graphFindPlaceholder')}
            aria-label={gt('graphFindLabel')}
            onChange={event => {
              setFindQuery(event.target.value);
              setActiveIndex(0);
            }}
            onKeyDown={event => {
              if (event.key === 'Escape') {
                event.preventDefault();
                if (findQuery) {
                  setFindQuery('');
                } else {
                  setFindOpen(false);
                }
              }
            }}
          />
          {normalizedFind && (
            <span className="git-graph-find-count">{formatNumber(displayRows.length)}</span>
          )}
          <button
            type="button"
            className="git-graph-icon-btn"
            aria-label={gt('graphClearFind')}
            title={gt('graphClearFind')}
            onClick={() => {
              if (findQuery) setFindQuery('');
              else setFindOpen(false);
            }}
          >
            <X aria-hidden="true" />
          </button>
        </div>
      )}

      {/* 3. Virtualised commit graph */}
      <div
        ref={scrollRef}
        className="git-graph-scroll"
        onScroll={event => {
          setScrollTop(event.currentTarget.scrollTop);
          if (popover && !popover.pinned) closePopover();
        }}
      >
        {loading && displayRows.length === 0 ? (
          <p className="git-graph-empty" role="status">{gt('graphLoading')}</p>
        ) : !loading && displayRows.length === 0 ? (
          <p className="git-graph-empty">
            {normalizedFind ? gt('graphNoMatches') : gt('graphEmpty')}
          </p>
        ) : (
          <div
            className="git-graph-list"
            role="listbox"
            aria-label={gt('graphCommitHistory')}
            onKeyDown={onListKeyDown}
          >
            {topSpacerHeight > 0 && <div style={{ height: topSpacerHeight }} aria-hidden="true" />}
            {visibleSlice.map((row, localIdx) => {
              const absoluteIdx = startIndex + localIdx;
              const isActive = absoluteIdx === clampedActive;

              if (row.kind === 'uncommitted') {
                const wc = row.workingCopy;
                const dirty = wc.dirty!;
                const dimmed = focusedCard !== null && focusedCard.workingCopy?.id !== wc.id;
                const wcName = wc.branch ?? baseDir(wc.path);
                const fileLabel = gt(dirty.files === 1 ? 'oneFile' : 'files', { n: formatNumber(dirty.files) });
                const ariaParts = [
                  gt('graphUncommitted'),
                  wcName,
                  fileLabel,
                  dirty.additions > 0 ? `+${dirty.additions}` : '',
                  dirty.deletions > 0 ? `−${dirty.deletions}` : '',
                ].filter(Boolean).join(', ');

                return (
                  <div
                    key={rowKey(row)}
                    role="option"
                    tabIndex={isActive ? 0 : -1}
                    aria-selected={isActive}
                    aria-label={ariaParts}
                    data-row-index={absoluteIdx}
                    data-uncommitted=""
                    data-dimmed={dimmed || undefined}
                    className="git-graph-row"
                    onFocus={() => {
                      setActiveIndex(absoluteIdx);
                      closePopover();
                    }}
                    onClick={() => {
                      setActiveIndex(absoluteIdx);
                      activateRow(row);
                    }}
                  >
                    <RowLanesSvg
                      row={row}
                      rowHeight={rowHeight}
                      visibleLaneCount={visibleLaneCount}
                      maxVisibleLanes={maxVisibleLanes}
                      narrow={narrow}
                    />
                    <span className="git-graph-main">
                      <span className="git-graph-subject">
                        {gt('graphUncommitted')} · {fileLabel}
                        {(dirty.additions > 0 || dirty.deletions > 0) && (
                          <span className="git-graph-stat">
                            {dirty.additions > 0 && <ins>+{formatNumber(dirty.additions)}</ins>}
                            {dirty.deletions > 0 && <del>−{formatNumber(dirty.deletions)}</del>}
                          </span>
                        )}
                      </span>
                    </span>
                    <span className="git-graph-meta">
                      <span>{wc.id === meta?.workingCopyId ? gt('graphWorkingTree') : wcName}</span>
                    </span>
                  </div>
                );
              }

              const { commit } = row;
              const refs = refsByOid.get(commit.oid) ?? [];
              const currentLocal = refs.find(r => r.kind === 'local' && r.current);
              const badgeRefs = refs
                .filter(r => !(r.kind === 'head' && currentLocal))
                .sort((a, b) => refSortOrder(a) - refSortOrder(b));
              const maxInlineBadges = narrow ? 2 : 2;
              const visibleBadges = badgeRefs.slice(0, maxInlineBadges);
              const hiddenBadgeCount = Math.max(0, badgeRefs.length - visibleBadges.length);
              const relTime = formatRelativeTime(commit.authoredAt, clockNow);
              const isSelected = selectedOid === commit.oid;
              const dimmed = focusedReachable !== null && !focusedReachable.has(commit.oid);
              const refNames = badgeRefs.map(r => r.name).join(', ');
              const accessibleName = [commit.subject, refNames, relTime].filter(Boolean).join(', ');

              return (
                <div
                  key={rowKey(row)}
                  role="option"
                  tabIndex={isActive ? 0 : -1}
                  aria-selected={isSelected || isActive}
                  aria-label={accessibleName}
                  data-row-index={absoluteIdx}
                  data-oid={commit.oid}
                  data-selected={isSelected || undefined}
                  data-dimmed={dimmed || undefined}
                  className="git-graph-row"
                  onMouseEnter={event => scheduleHoverOpen(commit, event.currentTarget)}
                  onMouseLeave={scheduleHoverClose}
                  onFocus={event => {
                    setActiveIndex(absoluteIdx);
                    if (event.currentTarget.matches?.(':focus-visible')) {
                      clearTimers();
                      setPopover({
                        commit,
                        refs,
                        anchorRect: event.currentTarget.getBoundingClientRect(),
                        pinned: false,
                      });
                    }
                  }}
                  onClick={() => {
                    setActiveIndex(absoluteIdx);
                    activateRow(row);
                  }}
                >
                  <RowLanesSvg
                    row={row}
                    rowHeight={rowHeight}
                    visibleLaneCount={visibleLaneCount}
                    maxVisibleLanes={maxVisibleLanes}
                    narrow={narrow}
                  />
                  <span className="git-graph-main">
                    {visibleBadges.length > 0 && (
                      <span className="git-graph-refs" aria-hidden="true">
                        {visibleBadges.map(r => (
                          <span
                            key={`${r.kind}:${r.name}`}
                            className="git-graph-ref"
                            data-kind={r.kind}
                            data-style={refBadgeStyle(r)}
                            data-current={r.current || undefined}
                            style={{ '--ref-color': laneColorVar(row.colourIndex) } as React.CSSProperties}
                          >
                            {r.current && <span className="git-graph-ref-head-dot" />}
                            {r.kind === 'tag' && <Tag size={10} />}
                            <span className="git-graph-ref-name">{r.name}</span>
                          </span>
                        ))}
                        {hiddenBadgeCount > 0 && (
                          <span className="git-graph-ref" data-kind="more">
                            +{hiddenBadgeCount}
                          </span>
                        )}
                      </span>
                    )}
                    <span className="git-graph-subject">{commit.subject}</span>
                  </span>
                  <span className="git-graph-meta" aria-hidden="true">
                    <time className="git-graph-meta-time" dateTime={commit.authoredAt}>{relTime}</time>
                    <span className="git-graph-meta-sep">·</span>
                    <code className="git-graph-meta-hash">{shortOid(commit.oid)}</code>
                  </span>
                  <button
                    type="button"
                    className="git-graph-inspect-btn"
                    tabIndex={-1}
                    aria-label={gt('graphDetails')}
                    title={gt('graphDetails')}
                    onClick={event => {
                      event.stopPropagation();
                      const rowEl = event.currentTarget.closest<HTMLElement>('.git-graph-row');
                      openPinnedPopover(commit, rowEl ?? event.currentTarget);
                    }}
                  >
                    <Info aria-hidden="true" />
                  </button>
                </div>
              );
            })}
            {bottomSpacerHeight > 0 && <div style={{ height: bottomSpacerHeight }} aria-hidden="true" />}
          </div>
        )}

        {meta?.hasMore && !normalizedFind && displayRows.length > 0 && (
          <div className="git-graph-footer">
            <button
              type="button"
              className="git-graph-load-more"
              disabled={loadingMore}
              onClick={loadMore}
            >
              {loadingMore ? gt('graphLoadingMore') : gt('graphLoadMore')}
            </button>
          </div>
        )}
      </div>

      {popover && (
        <CommitDetailPopover
          popover={popover}
          clockNow={clockNow}
          onMouseEnter={clearTimers}
          onMouseLeave={scheduleHoverClose}
          onClose={closePopover}
        />
      )}
    </div>
  );
}
