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
import { FolderGit2, Info, Search, Tag, X } from 'lucide-react';
import {
  CopyButton,
  ErrorMark,
  MiddleName,
  formatLongTimestamp,
  formatRelativeTime,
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
import {
  buildWorktreeList,
  type BaseBranchSummary,
  type WorktreeListItem,
} from './gitWorktreeListModel';
import { GitWorktreeList } from './GitWorktreeList';
import { HorizontalScrollStrip } from './HorizontalScrollStrip';
import './git-graph.css';
import './git-diff.css';

export interface GitGraphProps {
  threadId: string;
  workingCopyId?: string | undefined;
  deviceId?: string | null | undefined;
  refreshKey?: string | undefined;
  selectedOid?: string | null | undefined;
  onSelectCommit?: ((commit: GitGraphCommit) => void) | undefined;
  onOpenChanges?: ((workingCopyId: string) => void) | undefined;
  onOpenThread?: ((threadId: string) => void) | undefined;
  onWorkingCopiesChange?: ((workingCopies: GitGraphWorkingCopy[]) => void) | undefined;
  onUnsupported?: (() => void) | undefined;
  loadGraph?: ((query: GitGraphQuery, signal?: AbortSignal) => Promise<GitGraphResponse>) | undefined;
}

type FilterMode = 'all' | 'current' | 'remotes';

interface PopoverState {
  commit: GitGraphCommit;
  refs: GitGraphRef[];
  colourIndex: number;
  anchorRect: DOMRect;
  pinned: boolean;
}

const PAGE_LIMIT = 200;
const OVERSCAN = 12;
const DESKTOP_ROW_HEIGHT = 30;
const DESKTOP_STACKED_ROW_HEIGHT = 52;
const PHONE_ROW_HEIGHT = 44;
const PHONE_STACKED_ROW_HEIGHT = 60;
const PHONE_UNCOMMITTED_ROW_HEIGHT = 56;
const PHONE_COMMIT_ROW_HEIGHT = 66;
const PHONE_REF_ROW_HEIGHT = 76;
const NARROW_LANES_WIDTH_PX = 450;
const NARROW_LIST_WIDTH_PX = 680;
const PHONE_MAX_LANES = 4;
const NARROW_MAX_LANES = 5;
const WIDE_MAX_LANES = 10;

function shortOid(oid: string): string {
  return oid.slice(0, 7);
}

function baseDir(path: string): string {
  return path.replace(/[\\/]+$/, '').split(/[\\/]/).pop() || path;
}

function refSortOrder(ref: GitGraphRef): number {
  if (ref.current && ref.kind === 'local') return 0;
  if (ref.kind === 'head') return 1;
  if (ref.kind === 'local' && ref.isDefault) return 2;
  if (ref.kind === 'local') return 3;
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

function useMediaFlag(query: string): boolean {
  const [matches, setMatches] = useState(() => {
    if (typeof window === 'undefined' || typeof window.matchMedia !== 'function') return false;
    return window.matchMedia(query).matches;
  });
  useEffect(() => {
    if (typeof window === 'undefined' || typeof window.matchMedia !== 'function') return;
    const mq = window.matchMedia(query);
    const update = () => setMatches(mq.matches);
    update();
    mq.addEventListener?.('change', update);
    return () => mq.removeEventListener?.('change', update);
  }, [query]);
  return matches;
}

function findIndexAtOffset(tops: readonly number[], heights: readonly number[], offset: number): number {
  let lo = 0;
  let hi = tops.length;
  while (lo < hi) {
    const mid = (lo + hi) >>> 1;
    if (tops[mid]! + heights[mid]! <= offset) {
      lo = mid + 1;
    } else {
      hi = mid;
    }
  }
  return lo;
}

/** One SVG lane segment for a single virtualised row. Decorative (`aria-hidden`). */
function RowLanesSvg({
  row,
  rowHeight,
  visibleLaneCount,
  maxVisibleLanes,
  narrow,
  phone = false,
}: {
  row: GraphDisplayRow;
  rowHeight: number;
  visibleLaneCount: number;
  maxVisibleLanes: number;
  narrow: boolean;
  phone?: boolean;
}) {
  const step = phone ? 12 : narrow ? 14 : 18;
  const pad = phone ? 8 : narrow ? 10 : 12;
  const lanes = Math.max(1, Math.min(visibleLaneCount, maxVisibleLanes));
  const width = pad * 2 + (lanes - 1) * step;
  const midY = rowHeight / 2;
  const xOf = (lane: number) => pad + Math.min(lane, lanes - 1) * step;
  const overflow = countOverflowLanes(row, lanes);

  const isMerge = row.kind === 'commit' && row.commit.parents.length > 1;
  const nodeColor = laneColorVar(row.colourIndex);
  const nodeX = xOf(row.lane);

  return (
    <span className="git-graph-lanes-wrap" style={{ height: rowHeight }} aria-hidden="true">
      <svg
        className="git-graph-lanes"
        width={width}
        height={rowHeight}
        style={{ height: rowHeight }}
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

/** Floating detail card for a hovered, keyboard-focused or tapped commit (lists every ref untruncated). */
function CommitDetailPopover({
  popover,
  clockNow,
  onMouseEnter,
  onMouseLeave,
  onClose,
  onJumpToParent,
}: {
  popover: PopoverState;
  clockNow: number;
  onMouseEnter: () => void;
  onMouseLeave: () => void;
  onClose: () => void;
  onJumpToParent: (parentOid: string) => void;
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
  const displayRefs = refs
    .filter(r => !(r.kind === 'head' && currentLocal))
    .sort((a, b) => refSortOrder(a) - refSortOrder(b));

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
                  className="git-graph-ref git-graph-popover-ref"
                  data-kind={r.kind}
                  data-style={refBadgeStyle(r)}
                  style={{ '--ref-color': laneColorVar(popover.colourIndex) } as React.CSSProperties}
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
                <button
                  key={parent}
                  type="button"
                  className="git-graph-parent-link"
                  aria-label={gt('graphJumpToParent', { sha: shortOid(parent) })}
                  title={parent}
                  onClick={() => onJumpToParent(parent)}
                >
                  {shortOid(parent)}
                </button>
              ))}
            </dd>
          </>
        )}
      </dl>
    </div>,
    document.body,
  );
}

/** Multi-branch commit graph: collapsible worktree overview with comparison base,
    scope filters + find, and a virtualised commit graph with SVG lanes. */
export function GitGraph({
  threadId,
  workingCopyId,
  deviceId,
  refreshKey,
  selectedOid,
  onSelectCommit,
  onOpenChanges,
  onOpenThread,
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
  const [focusedKey, setFocusedKey] = useState<string | null>(null);
  const [phoneSheetOpen, setPhoneSheetOpen] = useState(false);
  const [activeIndex, setActiveIndex] = useState(0);
  const [popover, setPopover] = useState<PopoverState | null>(null);

  const [meta, setMeta] = useState<Omit<GitGraphResponse, 'commits'> | null>(null);
  const [layout, setLayout] = useState<GraphLayoutState>(() => createGraphLayout());
  const [loading, setLoading] = useState(true);
  const [loadingMore, setLoadingMore] = useState(false);
  const [error, setError] = useState<unknown>(null);
  const [revision, setRevision] = useState(0);

  const isPhoneRows = useMediaFlag('(max-width: 640px), (pointer: coarse)');
  const isPhoneViewport = useMediaFlag('(max-width: 639px)');
  const baseRowHeight = isPhoneRows ? PHONE_ROW_HEIGHT : DESKTOP_ROW_HEIGHT;
  const stackedRowHeight = isPhoneRows ? PHONE_STACKED_ROW_HEIGHT : DESKTOP_STACKED_ROW_HEIGHT;
  const narrowLanes = containerWidth > 0 && containerWidth <= NARROW_LANES_WIDTH_PX;
  const narrowList = containerWidth > 0 && containerWidth < NARROW_LIST_WIDTH_PX;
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

  // Group refs by OID for fast badge lookup (sorted with current & default first).
  const refsByOid = useMemo(() => {
    const map = new Map<string, GitGraphRef[]>();
    for (const ref of meta?.refs ?? []) {
      const list = map.get(ref.oid) ?? [];
      list.push(ref);
      map.set(ref.oid, list);
    }
    return map;
  }, [meta?.refs]);

  const badgeRefsByOid = useMemo(() => {
    const map = new Map<string, GitGraphRef[]>();
    for (const [oid, refs] of refsByOid.entries()) {
      const currentLocal = refs.find(r => r.kind === 'local' && r.current);
      const sorted = refs
        .filter(r => !(r.kind === 'head' && currentLocal))
        .sort((a, b) => refSortOrder(a) - refSortOrder(b));
      map.set(oid, sorted);
    }
    return map;
  }, [refsByOid]);

  const commitDateByOid = useMemo(() => {
    const map = new Map<string, string>();
    for (const row of layout.rows) {
      map.set(row.commit.oid, row.commit.authoredAt);
    }
    return map;
  }, [layout.rows]);

  // Build worktree-first overview model (baseBranch in header, live worktrees as items).
  const worktreeModel = useMemo(() => {
    if (!meta) return { baseBranch: null, items: [] as WorktreeListItem[] };
    return buildWorktreeList({
      workingCopyId: meta.workingCopyId,
      repositoryRoot: meta.repositoryRoot,
      defaultBranch: meta.defaultBranch,
      refs: meta.refs,
      workingCopies: meta.workingCopies,
      oidToLane: layout.oidToLane,
      commitDateByOid,
      detachedHeadLabel: gt('graphDetachedHead'),
    });
  }, [meta, layout.oidToLane, commitDateByOid]);

  // Activate theme pack agent art on AgentChip elements inside the worktree overview.
  useAgentArt(rootRef, [worktreeModel.items]);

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

  // Focused target (either a worktree item or the header's comparison base branch).
  const focusedWorktree = useMemo(
    () => (focusedKey ? worktreeModel.items.find(item => item.key === focusedKey) ?? null : null),
    [worktreeModel.items, focusedKey],
  );
  const focusedBase = useMemo(
    () => (focusedKey && worktreeModel.baseBranch?.key === focusedKey ? worktreeModel.baseBranch : null),
    [worktreeModel.baseBranch, focusedKey],
  );
  const focusedTipOid = focusedWorktree?.tipOid ?? focusedBase?.tipOid ?? null;
  const focusedReachable = useMemo(
    () => (focusedTipOid ? computeBranchReachableOids(allCommits, focusedTipOid) : null),
    [allCommits, focusedTipOid],
  );

  // Variable row heights: on phone viewports use dedicated 2-line rows; on desktop,
  // commits with >= 2 refs stack a single horizontal ref strip above the subject.
  const isFiltered = Boolean(normalizedFind);
  const maxVisibleLanes = isPhoneViewport ? PHONE_MAX_LANES : narrowLanes ? NARROW_MAX_LANES : WIDE_MAX_LANES;
  const visibleLaneCount = Math.min(Math.max(1, layout.maxLane + 1), maxVisibleLanes);

  const rowMetrics = useMemo(() => {
    const heights: number[] = new Array(displayRows.length);
    const tops: number[] = new Array(displayRows.length);
    const stackedFlags: boolean[] = new Array(displayRows.length);
    let y = 0;

    for (let i = 0; i < displayRows.length; i += 1) {
      const row = displayRows[i]!;
      tops[i] = y;
      if (isPhoneViewport) {
        const hasRefs = row.kind === 'commit' && (badgeRefsByOid.get(row.commit.oid)?.length ?? 0) > 0;
        const h = row.kind === 'uncommitted'
          ? PHONE_UNCOMMITTED_ROW_HEIGHT
          : hasRefs ? PHONE_REF_ROW_HEIGHT : PHONE_COMMIT_ROW_HEIGHT;
        heights[i] = h;
        stackedFlags[i] = false;
        y += h;
      } else {
        const isStacked = row.kind === 'commit' && (badgeRefsByOid.get(row.commit.oid)?.length ?? 0) >= 2;
        const h = isStacked ? stackedRowHeight : baseRowHeight;
        heights[i] = h;
        stackedFlags[i] = isStacked;
        y += h;
      }
    }

    return { heights, tops, stackedFlags, totalHeight: y };
  }, [displayRows, badgeRefsByOid, baseRowHeight, stackedRowHeight, isPhoneViewport]);

  const scrollToRowTarget = useCallback((targetIndex: number) => {
    if (targetIndex < 0) return;
    setActiveIndex(targetIndex);
    const scrollEl = scrollRef.current;
    if (scrollEl) {
      const targetTop = Math.max(0, (rowMetrics.tops[targetIndex] ?? 0) - baseRowHeight * 2);
      scrollEl.scrollTo?.({ top: targetTop, behavior: 'smooth' });
      setScrollTop(targetTop);
    }
  }, [rowMetrics.tops, baseRowHeight]);

  const toggleFocusWorktree = useCallback((item: WorktreeListItem) => {
    setFocusedKey(prev => {
      const next = prev === item.key ? null : item.key;
      if (next) {
        const targetIndex = displayRows.findIndex(row => (
          (row.kind === 'uncommitted' && row.workingCopy.id === item.workingCopyId)
          || (item.tipOid && row.kind === 'commit' && row.commit.oid === item.tipOid)
        ));
        scrollToRowTarget(targetIndex);
      }
      return next;
    });
  }, [displayRows, scrollToRowTarget]);

  const toggleFocusBaseBranch = useCallback((base: BaseBranchSummary) => {
    setFocusedKey(prev => {
      const next = prev === base.key ? null : base.key;
      if (next && base.tipOid) {
        const targetIndex = displayRows.findIndex(row => (
          row.kind === 'commit' && row.commit.oid === base.tipOid
        ));
        scrollToRowTarget(targetIndex);
      }
      return next;
    });
  }, [displayRows, scrollToRowTarget]);

  // Virtual window computation over cumulative row offsets.
  const clampedActive = displayRows.length > 0 ? Math.min(activeIndex, displayRows.length - 1) : 0;
  const rawStart = findIndexAtOffset(rowMetrics.tops, rowMetrics.heights, scrollTop);
  const rawEnd = findIndexAtOffset(
    rowMetrics.tops,
    rowMetrics.heights,
    scrollTop + Math.max(viewportHeight, baseRowHeight * 10),
  );
  const startIndex = Math.max(0, rawStart - OVERSCAN);
  const endIndex = Math.min(displayRows.length, rawEnd + OVERSCAN + 1);
  const visibleSlice = displayRows.slice(startIndex, endIndex);
  const topSpacerHeight = startIndex < rowMetrics.tops.length ? rowMetrics.tops[startIndex]! : 0;
  const renderedBottom = endIndex < rowMetrics.tops.length ? rowMetrics.tops[endIndex]! : rowMetrics.totalHeight;
  const bottomSpacerHeight = Math.max(0, rowMetrics.totalHeight - renderedBottom);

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

  const scheduleHoverOpen = useCallback((commit: GitGraphCommit, colourIndex: number, anchor: HTMLElement) => {
    clearTimers();
    const rect = anchor.getBoundingClientRect();
    hoverTimerRef.current = window.setTimeout(() => {
      setPopover({
        commit,
        refs: refsByOid.get(commit.oid) ?? [],
        colourIndex,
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

  const openPinnedPopover = useCallback((commit: GitGraphCommit, colourIndex: number, anchor: HTMLElement) => {
    clearTimers();
    const rect = anchor.getBoundingClientRect();
    setPopover(prev => (
      prev && prev.commit.oid === commit.oid && prev.pinned
        ? null
        : { commit, refs: refsByOid.get(commit.oid) ?? [], colourIndex, anchorRect: rect, pinned: true }
    ));
  }, [clearTimers, refsByOid]);

  const closePopover = useCallback(() => {
    clearTimers();
    setPopover(null);
  }, [clearTimers]);

  const jumpToParent = useCallback((parentOid: string) => {
    closePopover();
    const loadedParent = layout.rows.find(row => row.commit.oid === parentOid);
    if (loadedParent) {
      const idxInDisplay = displayRows.findIndex(row => row.kind === 'commit' && row.commit.oid === parentOid);
      if (idxInDisplay >= 0) {
        scrollToRowTarget(idxInDisplay);
      } else {
        setFindQuery('');
        const idxAll = unfilteredRows.findIndex(row => row.kind === 'commit' && row.commit.oid === parentOid);
        if (idxAll >= 0) setActiveIndex(idxAll);
      }
      onSelectCommit?.(loadedParent.commit);
      return;
    }
    onSelectCommit?.({
      oid: parentOid,
      parents: [],
      subject: shortOid(parentOid),
      author: '',
      authoredAt: '',
    });
  }, [closePopover, layout.rows, displayRows, unfilteredRows, scrollToRowTarget, onSelectCommit]);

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
    if (!scrollEl || index < 0 || index >= rowMetrics.tops.length) return;
    const itemTop = rowMetrics.tops[index]!;
    const itemBottom = itemTop + rowMetrics.heights[index]!;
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
  }, [rowMetrics.tops, rowMetrics.heights, viewportHeight]);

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
    const targetRef = focusedWorktree?.ref ?? meta?.refs.find(r => r.kind === 'local' && r.current) ?? null;
    if (defaultBranch && targetRef && !targetRef.isDefault && targetRef.aheadOfDefault && targetRef.aheadOfDefault > 0) {
      return gt('graphCommitsAheadOf', { base: defaultBranch, n: formatNumber(targetRef.aheadOfDefault) });
    }
    return null;
  }, [normalizedFind, displayRows.length, meta?.defaultBranch, meta?.refs, focusedWorktree]);

  return (
    <div ref={setRootNode} className="git-graph" data-testid="git-graph" data-narrow={narrowLanes || undefined}>
      {/* 1. Worktree-first overview with comparison base */}
      <GitWorktreeList
        baseBranch={worktreeModel.baseBranch}
        items={worktreeModel.items}
        focusedKey={focusedKey}
        narrow={narrowList}
        isPhone={isPhoneViewport}
        phoneSheetOpen={phoneSheetOpen}
        onClosePhoneSheet={() => setPhoneSheetOpen(false)}
        onFocusWorktree={toggleFocusWorktree}
        onFocusBaseBranch={toggleFocusBaseBranch}
        onOpenChanges={onOpenChanges}
        onOpenThread={onOpenThread}
        viewingThreadId={threadId}
      />

      {/* 2. Scope filters (horizontal wheel-scroll strip), phone worktree-sheet trigger & find */}
      <div className="git-graph-filters">
        {isPhoneViewport && worktreeModel.items.length > 0 && (
          <button
            type="button"
            className="git-graph-chip git-graph-worktrees-trigger"
            aria-haspopup="dialog"
            aria-expanded={phoneSheetOpen}
            data-has-focus={Boolean(focusedKey) || undefined}
            onClick={() => setPhoneSheetOpen(true)}
          >
            <FolderGit2 size={13} aria-hidden="true" />
            <span>{gt('graphWorktreesButton', { n: formatNumber(worktreeModel.items.length) })}</span>
          </button>
        )}
        <HorizontalScrollStrip
          size="compact"
          className="git-graph-chips-strip"
          trackClassName="git-graph-chips"
          role="group"
          ariaLabel={gt('graphFilterLabel')}
          watchDeps={[containerWidth, isPhoneViewport]}
        >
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
        </HorizontalScrollStrip>
        <div className="git-graph-filters-end">
          {summaryText && <span className="git-graph-summary" data-find={isFiltered || undefined}>{summaryText}</span>}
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
            type="text"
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
            data-filtered={isFiltered || undefined}
            onKeyDown={onListKeyDown}
          >
            {topSpacerHeight > 0 && <div style={{ height: topSpacerHeight }} aria-hidden="true" />}
            {visibleSlice.map((row, localIdx) => {
              const absoluteIdx = startIndex + localIdx;
              const isActive = absoluteIdx === clampedActive;
              const thisRowHeight = rowMetrics.heights[absoluteIdx] ?? baseRowHeight;
              const isStacked = rowMetrics.stackedFlags[absoluteIdx] ?? false;

              if (row.kind === 'uncommitted') {
                const wc = row.workingCopy;
                const dirty = wc.dirty!;
                const dimmed = focusedKey !== null && focusedWorktree?.workingCopyId !== wc.id;
                const wcName = wc.branch ?? baseDir(wc.path);
                const fileLabel = gt(dirty.files === 1 ? 'oneFile' : 'files', { n: formatNumber(dirty.files) });
                const ariaParts = [
                  gt('graphUncommitted'),
                  wcName,
                  fileLabel,
                  dirty.additions > 0 ? `+${dirty.additions}` : '',
                  dirty.deletions > 0 ? `−${dirty.deletions}` : '',
                ].filter(Boolean).join(', ');
                const treeLabel = wc.id === meta?.workingCopyId ? gt('graphWorkingTree') : wcName;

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
                    data-phone-row={isPhoneViewport || undefined}
                    className="git-graph-row"
                    style={{ height: thisRowHeight }}
                    onFocus={() => {
                      setActiveIndex(absoluteIdx);
                      closePopover();
                    }}
                    onClick={() => {
                      setActiveIndex(absoluteIdx);
                      activateRow(row);
                    }}
                  >
                    {isFiltered ? (
                      <span className="git-graph-filtered-dot-wrap" aria-hidden="true">
                        <span
                          className="git-graph-filtered-dot"
                          data-kind="uncommitted"
                          style={{ '--dot-color': laneColorVar(row.colourIndex) } as React.CSSProperties}
                        />
                      </span>
                    ) : (
                      <RowLanesSvg
                        row={row}
                        rowHeight={thisRowHeight}
                        visibleLaneCount={visibleLaneCount}
                        maxVisibleLanes={maxVisibleLanes}
                        narrow={narrowLanes}
                        phone={isPhoneViewport}
                      />
                    )}
                    {isPhoneViewport ? (
                      <span className="git-graph-phone-body">
                        <span className="git-graph-subject">
                          {gt('graphUncommitted')} · {fileLabel}
                          {(dirty.additions > 0 || dirty.deletions > 0) && (
                            <span className="git-graph-stat">
                              {dirty.additions > 0 && <ins>+{formatNumber(dirty.additions)}</ins>}
                              {dirty.deletions > 0 && <del>−{formatNumber(dirty.deletions)}</del>}
                            </span>
                          )}
                        </span>
                        <span className="git-graph-phone-sub">
                          <span className="git-graph-meta"><span>{treeLabel}</span></span>
                        </span>
                      </span>
                    ) : (
                      <>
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
                          <span>{treeLabel}</span>
                        </span>
                      </>
                    )}
                  </div>
                );
              }

              const { commit } = row;
              const refs = refsByOid.get(commit.oid) ?? [];
              const badgeRefs = badgeRefsByOid.get(commit.oid) ?? [];
              const relTime = formatRelativeTime(commit.authoredAt, clockNow);
              const isSelected = selectedOid === commit.oid;
              const dimmed = focusedReachable !== null && !focusedReachable.has(commit.oid);
              const refNames = badgeRefs.map(r => r.name).join(', ');
              const accessibleName = [commit.subject, refNames, relTime].filter(Boolean).join(', ');

              const renderBadges = () => badgeRefs.map(r => (
                <span
                  key={`${r.kind}:${r.name}`}
                  className="git-graph-ref"
                  data-kind={r.kind}
                  data-style={refBadgeStyle(r)}
                  data-current={r.current || undefined}
                  title={r.name}
                  style={{ '--ref-color': laneColorVar(row.colourIndex) } as React.CSSProperties}
                >
                  {r.current && <span className="git-graph-ref-head-dot" aria-hidden="true" />}
                  {r.kind === 'tag' && <Tag size={10} aria-hidden="true" />}
                  <MiddleName name={r.name} className="git-graph-ref-name" />
                </span>
              ));

              const metaNode = (
                <span className="git-graph-meta" aria-hidden="true">
                  <time className="git-graph-meta-time" dateTime={commit.authoredAt}>{relTime}</time>
                  <span className="git-graph-meta-sep">·</span>
                  <code className="git-graph-meta-hash">{shortOid(commit.oid)}</code>
                </span>
              );

              const inspectButton = (
                <button
                  type="button"
                  className="git-graph-inspect-btn"
                  tabIndex={-1}
                  aria-label={gt('graphDetails')}
                  title={gt('graphDetails')}
                  onClick={event => {
                    event.stopPropagation();
                    const rowEl = event.currentTarget.closest<HTMLElement>('.git-graph-row');
                    openPinnedPopover(commit, row.colourIndex, rowEl ?? event.currentTarget);
                  }}
                >
                  <Info aria-hidden="true" />
                </button>
              );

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
                  data-stacked={isStacked || undefined}
                  data-phone-row={isPhoneViewport || undefined}
                  className="git-graph-row"
                  style={{ height: thisRowHeight }}
                  onMouseEnter={event => scheduleHoverOpen(commit, row.colourIndex, event.currentTarget)}
                  onMouseLeave={scheduleHoverClose}
                  onFocus={event => {
                    setActiveIndex(absoluteIdx);
                    if (event.currentTarget.matches?.(':focus-visible')) {
                      clearTimers();
                      setPopover({
                        commit,
                        refs,
                        colourIndex: row.colourIndex,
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
                  {isFiltered ? (
                    <span className="git-graph-filtered-dot-wrap" aria-hidden="true">
                      <span
                        className="git-graph-filtered-dot"
                        data-kind={commit.parents.length > 1 ? 'merge' : 'commit'}
                        style={{ '--dot-color': laneColorVar(row.colourIndex) } as React.CSSProperties}
                      />
                    </span>
                  ) : (
                    <RowLanesSvg
                      row={row}
                      rowHeight={thisRowHeight}
                      visibleLaneCount={visibleLaneCount}
                      maxVisibleLanes={maxVisibleLanes}
                      narrow={narrowLanes}
                      phone={isPhoneViewport}
                    />
                  )}
                  {isPhoneViewport ? (
                    <>
                      <span className="git-graph-phone-body">
                        <span className="git-graph-subject">{commit.subject}</span>
                        <span className="git-graph-phone-sub">
                          {badgeRefs.length > 0 ? (
                            <HorizontalScrollStrip
                              size="compact"
                              className="git-graph-refs-strip git-graph-phone-refs"
                              trackClassName="git-graph-refs"
                              watchDeps={[badgeRefs.length, containerWidth]}
                            >
                              {renderBadges()}
                            </HorizontalScrollStrip>
                          ) : null}
                          {metaNode}
                        </span>
                      </span>
                      {inspectButton}
                    </>
                  ) : isStacked ? (
                    <>
                      <span className="git-graph-main is-stacked">
                        <HorizontalScrollStrip
                          size="compact"
                          className="git-graph-refs-strip"
                          trackClassName="git-graph-refs"
                          watchDeps={[badgeRefs.length, containerWidth]}
                        >
                          {renderBadges()}
                        </HorizontalScrollStrip>
                        <span className="git-graph-commit-line">
                          <span className="git-graph-subject">{commit.subject}</span>
                          {metaNode}
                        </span>
                      </span>
                      {inspectButton}
                    </>
                  ) : (
                    <>
                      <span className="git-graph-main">
                        {badgeRefs.length > 0 && (
                          <span className="git-graph-refs">{renderBadges()}</span>
                        )}
                        <span className="git-graph-subject">{commit.subject}</span>
                      </span>
                      {metaNode}
                      {inspectButton}
                    </>
                  )}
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
          onJumpToParent={jumpToParent}
        />
      )}
    </div>
  );
}
