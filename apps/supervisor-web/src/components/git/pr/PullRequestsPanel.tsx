import { PublishRepository } from './RepositoryActions';
import { useCallback, useEffect, useId, useLayoutEffect, useRef, useState } from 'react';
import { createPortal } from 'react-dom';
import {
  Check,
  ChevronDown,
  ChevronLeft,
  ExternalLink,
  Eye,
  EyeOff,
  GitBranchPlus,
  GitMerge,
  GitPullRequest,
  MessageSquareText,
  MoreHorizontal,
  Pencil,
  RefreshCw,
  Send,
  X,
} from 'lucide-react';
import { Link } from 'react-router-dom';
import { relayScopedPath } from '../../../lib/relayRoutes';
import { PullRequestList } from './review/PullRequestList';
import { PullRequestReview } from './review/PullRequestReview';
import { DEFAULT_QUERY, normalizeQuery } from './review/listModel';
import { Body, MenuButton, PullStateMark, type MenuItem } from './review/parts';
import {
  fetchPullRequests,
  fetchViews,
  saveViews,
  type ListQuery,
  type PageResponse,
  type PullState,
  type SavedView,
} from './review/reviewApi';
import { rt } from './review/reviewText';
import { Select, confirmAsync, ErrorMark, PathChip, matchesSendModKey, useMenuKeyboard } from '@pockymoe/thread-ui';
import { formatNumber, useI18n } from '@pockymoe/thread-ui/i18n';
import { request } from '../../../lib/api';
import { ReviewPatch } from '../ReviewPatch';
import { parsePatch } from '../patch';
import { sourceAction, sourceRoot, type ItemLink } from './api';
import { prText as t } from './text';
import './review/review.css';
import './pr.css';

type Data = Record<string, unknown>;
export type PrListState = 'open' | 'merged' | 'closed' | 'all';
type DetailTab = 'comments' | 'checks' | 'reviews' | 'commits' | 'files';
type MergeMethod = 'squash' | 'merge' | 'rebase';

const LIST_STATE_KEY = 'pockymoe.pr.listState';
const MERGE_METHODS: { value: MergeMethod; label: string }[] = [
  { value: 'squash', label: 'Squash' },
  { value: 'merge', label: 'Merge' },
  { value: 'rebase', label: 'Rebase' },
];
const ALL_QUERY_KEY = (device: string | null | undefined) => `pockymoe.pullRequests.query:${device ?? 'local'}`;

function readListState(): PrListState {
  try {
    const raw = localStorage.getItem(LIST_STATE_KEY);
    if (raw === 'open' || raw === 'merged' || raw === 'closed' || raw === 'all') return raw;
  } catch { /* optional */ }
  return 'open';
}

function saveListState(state: PrListState) {
  try { localStorage.setItem(LIST_STATE_KEY, state); } catch { /* optional */ }
}

function readAllQuery(deviceId: string | null | undefined): ListQuery {
  try {
    return normalizeQuery(JSON.parse(localStorage.getItem(ALL_QUERY_KEY(deviceId)) ?? 'null'));
  } catch {
    return DEFAULT_QUERY;
  }
}

function asString(value: unknown) {
  return typeof value === 'string' ? value : '';
}

function normalizePullState(data: Data | null): PullState {
  if (!data) return 'open';
  if (data.merged === true || asString(data.merged_at)) return 'merged';
  const raw = (asString(data.state) || asString(data.status)).toLowerCase();
  if (['merged', 'completed'].includes(raw)) return 'merged';
  if (['closed', 'declined', 'abandoned'].includes(raw)) return 'closed';
  return 'open';
}

function stateLabel(value: unknown) {
  const state = asString(value).toLowerCase();
  if (['open', 'opened', 'active'].includes(state)) return t('open');
  if (['closed', 'declined', 'abandoned'].includes(state)) return t('closed');
  if (['merged', 'completed'].includes(state)) return t('merged');
  return state;
}

function listStateLabel(state: PrListState) {
  switch (state) {
    case 'open': return t('stateOpen');
    case 'merged': return t('stateMerged');
    case 'closed': return t('stateClosed');
    case 'all': return t('stateAll');
  }
}

function headOid(data: Data) {
  return asString((data.head as Data)?.sha)
    || asString(data.sha)
    || asString(((data.source as Data)?.commit as Data)?.hash)
    || asString((data.lastMergeSourceCommit as Data)?.commitId);
}

function extractRows(value: unknown): Data[] {
  if (!value || typeof value !== 'object') return [];
  if (Array.isArray(value)) return value.filter((item): item is Data => Boolean(item && typeof item === 'object'));
  const data = value as Data;
  const nested = data.check_runs || data.statuses || data.values || data.items || data.value
    || data.reviewers || data.participants || data.approved_by || data.changeEntries;
  if (Array.isArray(nested)) {
    return nested.filter((item): item is Data => Boolean(item && typeof item === 'object'));
  }
  return [];
}

function MergeSplitButton({
  method,
  onMethodChange,
  disabled,
  disabledReason,
  onMerge,
}: {
  method: MergeMethod;
  onMethodChange: (next: MergeMethod) => void;
  disabled: boolean;
  disabledReason?: string | undefined;
  onMerge: () => void;
}) {
  const [open, setOpen] = useState(false);
  const [pos, setPos] = useState<{ left: number; top: number } | null>(null);
  const splitRef = useRef<HTMLDivElement>(null);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const menuRef = useRef<HTMLDivElement>(null);

  const close = useCallback((restore = false) => {
    setOpen(false);
    if (restore) triggerRef.current?.focus();
  }, []);

  useMenuKeyboard(menuRef, open && pos !== null, close);

  const place = useCallback(() => {
    const box = splitRef.current?.getBoundingClientRect();
    if (!box) return null;
    const vw = window.visualViewport?.width ?? window.innerWidth;
    const vh = window.visualViewport?.height ?? window.innerHeight;
    const width = menuRef.current?.getBoundingClientRect().width ?? 180;
    const height = menuRef.current?.getBoundingClientRect().height ?? 128;
    const left = Math.max(8, Math.min(box.left, vw - width - 8));
    let top = box.bottom + 4;
    if (top + height > vh - 8 && box.top - 4 - height >= 8) {
      top = box.top - 4 - height;
    }
    return { left, top: Math.max(8, top) };
  }, []);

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
    const onMove = () => setPos(place());
    document.addEventListener('pointerdown', onPointerDown);
    window.addEventListener('resize', onMove);
    window.addEventListener('scroll', onMove, true);
    return () => {
      document.removeEventListener('pointerdown', onPointerDown);
      window.removeEventListener('resize', onMove);
      window.removeEventListener('scroll', onMove, true);
    };
  }, [open, close, place]);

  const methodLabel = MERGE_METHODS.find(item => item.value === method)?.label ?? 'Squash';

  return (
    <div ref={splitRef} className="pr-merge-split" data-disabled={disabled || undefined}>
      <button
        type="button"
        className="pr-merge-main"
        disabled={disabled}
        title={disabled ? disabledReason : `${t('merge')} (${methodLabel})`}
        onClick={onMerge}
      >
        <GitMerge size={14} aria-hidden="true" />
        <span>{t('merge')}</span>
        <span className="pr-split-method">· {methodLabel}</span>
      </button>
      <button
        ref={triggerRef}
        type="button"
        className="pr-merge-caret"
        aria-label={t('mergeMethod')}
        title={t('mergeMethod')}
        aria-haspopup="menu"
        aria-expanded={open}
        disabled={disabled}
        onClick={() => setOpen(value => !value)}
        onKeyDown={event => {
          if (!open && (event.key === 'ArrowDown' || event.key === 'ArrowUp')) {
            event.preventDefault();
            setOpen(true);
          }
        }}
      >
        <ChevronDown size={14} aria-hidden="true" />
      </button>
      {open && pos && createPortal(
        <div
          ref={menuRef}
          role="menu"
          aria-label={t('mergeMethod')}
          className="pr-menu"
          style={{ left: pos.left, top: pos.top }}
        >
          {MERGE_METHODS.map(item => (
            <button
              key={item.value}
              type="button"
              role="menuitemradio"
              aria-checked={method === item.value}
              onClick={() => {
                onMethodChange(item.value);
                close(true);
              }}
            >
              <span>{item.label}</span>
              {method === item.value ? <Check size={14} aria-hidden="true" style={{ marginLeft: 'auto' }} /> : null}
            </button>
          ))}
        </div>,
        document.body,
      )}
    </div>
  );
}

/**
 * In-dock "All pull requests" list so opening the list stays inside the Git
 * dock instead of replacing the thread page. Offers an explicit "Open in new
 * page" link for the standalone `/pull-requests` page.
 */
function DockAllPullRequests({
  deviceId,
  onBack,
  onOpenPull,
}: {
  deviceId?: string | null | undefined;
  onBack: () => void;
  onOpenPull: (url: string) => void;
}) {
  const [query, setQueryState] = useState<ListQuery>(() => readAllQuery(deviceId));
  const [page, setPage] = useState<PageResponse | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [views, setViews] = useState<SavedView[]>([]);
  const [revision, setRevision] = useState(0);

  const setQuery = useCallback((next: ListQuery) => {
    setQueryState(next);
    try { localStorage.setItem(ALL_QUERY_KEY(deviceId), JSON.stringify(next)); } catch { /* optional */ }
  }, [deviceId]);

  useEffect(() => {
    const controller = new AbortController();
    setLoading(true);
    setError(null);
    void fetchPullRequests(deviceId, query.state, controller.signal)
      .then(next => { setPage(next); setError(null); })
      .catch(caught => {
        if (!controller.signal.aborted) setError(caught instanceof Error ? caught.message : String(caught));
      })
      .finally(() => {
        if (!controller.signal.aborted) setLoading(false);
      });
    return () => controller.abort();
  }, [deviceId, query.state, revision]);

  useEffect(() => {
    void fetchViews(deviceId)
      .then(value => setViews(value.views.map(view => ({ ...view, query: normalizeQuery(view.query) }))))
      .catch(() => {});
  }, [deviceId]);

  const updateViews = useCallback(async (next: SavedView[]) => {
    const saved = await saveViews(deviceId, next);
    setViews(saved.views.map(view => ({ ...view, query: normalizeQuery(view.query) })));
  }, [deviceId]);

  return (
    <section className="pr-dock-all" aria-label={rt('allPullRequests')} data-testid="pr-dock-all">
      <div className="pr-dock-all-head">
        <button
          type="button"
          className="pr-icon-btn"
          onClick={onBack}
          aria-label={t('back')}
          title={t('back')}
        >
          <ChevronLeft size={16} aria-hidden="true" />
        </button>
        <strong>{rt('allPullRequests')}</strong>
        <Link className="pr-page-open-link" to={relayScopedPath('/pull-requests', deviceId)}>
          <ExternalLink size={13} aria-hidden="true" />
          <span>{t('openInNewPage')}</span>
        </Link>
      </div>
      <PullRequestList
        page={page}
        loading={loading}
        error={error}
        query={query}
        onQuery={setQuery}
        views={views}
        onViews={updateViews}
        selected={null}
        onOpen={pull => onOpenPull(pull.url)}
        onRefresh={() => setRevision(value => value + 1)}
      />
    </section>
  );
}

export function PullRequestsPanel({
  threadId,
  workingCopyId,
  deviceId,
  initialUrl,
}: {
  threadId: string;
  workingCopyId?: string | undefined;
  deviceId?: string | null | undefined;
  initialUrl?: string | undefined;
}) {
  useI18n();
  const tabsId = useId();
  const [reviewing, setReviewing] = useState<string | null>(initialUrl ?? null);
  const [browsingAll, setBrowsingAll] = useState(false);

  const [links, setLinks] = useState<ItemLink[]>([]);
  const [url, setUrl] = useState('');
  const [error, setError] = useState('');
  const [busy, setBusy] = useState(false);

  const [itemKind, setItemKind] = useState<'pr' | 'issue'>('pr');
  const [listState, setListState] = useState<PrListState>(readListState);
  const [search, setSearch] = useState('');
  const [browseResult, setBrowseResult] = useState<{ kind: 'pr' | 'issue'; state: PrListState; items: Data[] } | null>(null);

  const [creating, setCreating] = useState(false);
  const [title, setTitle] = useState('');
  const [body, setBody] = useState('');
  const [head, setHead] = useState('');
  const [base, setBase] = useState('main');
  const [draft, setDraft] = useState(true);
  const [stackOn, setStackOn] = useState('');

  const [selected, setSelected] = useState<ItemLink | null>(null);
  const [detail, setDetail] = useState<Data | null>(null);
  const [editingBody, setEditingBody] = useState(false);
  const [detailTab, setDetailTab] = useState<DetailTab>('comments');
  const [tabData, setTabData] = useState<Partial<Record<DetailTab, unknown>>>({});
  const [tabLoading, setTabLoading] = useState<DetailTab | null>(null);
  const [tabError, setTabError] = useState<Partial<Record<DetailTab, string>>>({});
  const [comment, setComment] = useState('');
  const [method, setMethod] = useState<MergeMethod>('squash');
  const [watching, setWatching] = useState(false);
  const [actionResult, setActionResult] = useState<unknown>(null);

  const tabButtonRefs = useRef<Partial<Record<DetailTab, HTMLButtonElement | null>>>({});
  const copyGenerationRef = useRef(0);
  const prevWorkingCopyRef = useRef(workingCopyId);

  const reload = useCallback(async () => {
    const result = await request<{ links: ItemLink[] }>(`${sourceRoot(deviceId)}/threads/${encodeURIComponent(threadId)}/pull-requests`);
    setLinks(result.links);
  }, [deviceId, threadId]);

  useEffect(() => {
    let alive = true;
    void reload().catch(caught => { if (alive) setError(String(caught)); });
    return () => { alive = false; };
  }, [reload]);

  // Rebind PR state when the Git header switches to another repository / working directory.
  useEffect(() => {
    if (prevWorkingCopyRef.current === workingCopyId) return;
    prevWorkingCopyRef.current = workingCopyId;
    copyGenerationRef.current += 1;
    setSelected(null);
    setDetail(null);
    setEditingBody(false);
    setTabData({});
    setTabLoading(null);
    setTabError({});
    setBrowseResult(null);
    setActionResult(null);
    setCreating(false);
    setWatching(false);
    setBrowsingAll(false);
    setError('');
    setBusy(false);
  }, [workingCopyId]);

  const run = async (action: string, input: Record<string, unknown> = {}) => {
    const gen = copyGenerationRef.current;
    setBusy(true);
    setError('');
    try {
      const result = await sourceAction<Data>(threadId, action, { workingCopyId, ...input }, deviceId);
      if (copyGenerationRef.current !== gen) return null;
      await reload();
      return result;
    } catch (caught) {
      if (copyGenerationRef.current !== gen) return null;
      if (String(caught).includes('confirmRunning') && await confirmAsync({ title: t('create'), description: t('runningConfirm'), confirmLabel: t('create') })) {
        try {
          const result = await sourceAction<Data>(threadId, action, { workingCopyId, ...input, confirmRunning: true }, deviceId);
          if (copyGenerationRef.current !== gen) return null;
          await reload();
          return result;
        } catch (retry) {
          if (copyGenerationRef.current === gen) setError(String(retry));
          return null;
        }
      }
      setError(String(caught));
      return null;
    } finally {
      if (copyGenerationRef.current === gen) setBusy(false);
    }
  };

  const runBrowse = async (kind: 'pr' | 'issue', state: PrListState, queryText: string) => {
    const effectiveState: PrListState = kind === 'issue' && state === 'merged' ? 'closed' : state;
    const result = await run('list', { kind, search: queryText, state: effectiveState });
    if (result) {
      setBrowseResult({ kind, state: effectiveState, items: extractRows(result.data) });
    }
  };

  const handleListStateChange = (next: string) => {
    const valid: PrListState = next === 'merged' || next === 'closed' || next === 'all' ? next : 'open';
    setListState(valid);
    saveListState(valid);
    if (browseResult) {
      void runBrowse(itemKind, valid, search);
    }
  };

  const handleKindChange = (next: string) => {
    const kind: 'pr' | 'issue' = next === 'issue' ? 'issue' : 'pr';
    setItemKind(kind);
    if (browseResult) {
      void runBrowse(kind, listState, search);
    }
  };

  const open = async (link: ItemLink) => {
    setSelected(link);
    setDetail(null);
    setEditingBody(false);
    setDetailTab('comments');
    setTabData({});
    setTabError({});
    setActionResult(null);
    const result = await run('show', { number: link.number, kind: link.kind, url: link.url });
    if (result) {
      const data = result.data as Data;
      setDetail(data);
      setTitle(asString(data.title));
      setBody(asString(data.body) || asString(data.description));
      const watch = await run('watchStatus');
      setWatching(Boolean((watch?.state as Data)?.active));
      void fetchDetailTab(link, data, 'comments', true);
    }
  };

  const itemInput = () => ({ number: selected?.number, kind: selected?.kind, url: selected?.url });

  const fetchDetailTab = async (link: ItemLink, detailData: Data, tab: DetailTab, force = false) => {
    if (!force && tabData[tab] !== undefined) return;
    setTabLoading(tab);
    setTabError(current => {
      if (!current[tab]) return current;
      const next = { ...current };
      delete next[tab];
      return next;
    });
    try {
      const result = await sourceAction<Data>(
        threadId,
        tab,
        { workingCopyId, number: link.number, kind: link.kind, url: link.url, headSha: headOid(detailData) },
        deviceId,
      );
      setTabData(current => ({ ...current, [tab]: result?.data ?? [] }));
    } catch (caught) {
      setTabError(current => ({ ...current, [tab]: String(caught) }));
    } finally {
      setTabLoading(current => (current === tab ? null : current));
    }
  };

  const loadDetailTab = async (tab: DetailTab, force = false) => {
    setDetailTab(tab);
    if (!selected || !detail) return;
    await fetchDetailTab(selected, detail, tab, force);
  };

  if (reviewing) {
    return (
      <PullRequestReview
        key={reviewing}
        url={reviewing}
        deviceId={deviceId}
        onBack={() => setReviewing(null)}
        onOpenPull={setReviewing}
      />
    );
  }

  if (browsingAll) {
    return (
      <DockAllPullRequests
        deviceId={deviceId}
        onBack={() => setBrowsingAll(false)}
        onOpenPull={nextUrl => setReviewing(nextUrl)}
      />
    );
  }

  const effectiveFilterState: PrListState = itemKind === 'issue' && listState === 'merged' ? 'closed' : listState;
  const stateOptions = itemKind === 'pr'
    ? [
      { value: 'open', label: t('stateOpen') },
      { value: 'merged', label: t('stateMerged') },
      { value: 'closed', label: t('stateClosed') },
      { value: 'all', label: t('stateAll') },
    ]
    : [
      { value: 'open', label: t('stateOpen') },
      { value: 'closed', label: t('stateClosed') },
      { value: 'all', label: t('stateAll') },
    ];

  const detailState = normalizePullState(detail);
  const detailDraft = Boolean(detail?.draft);
  const detailHead = detail ? headOid(detail) : '';
  const detailTerminal = detailState === 'merged' || detailState === 'closed';
  const mergeDisabled = busy || !detailHead || detailTerminal;
  const mergeDisabledReason = detailTerminal ? t('mergeUnavailable') : undefined;
  const detailTabs: DetailTab[] = selected?.kind === 'pr'
    ? ['comments', 'checks', 'reviews', 'commits', 'files']
    : ['comments'];

  const secondaryMenuItems: MenuItem[] = selected ? [
    ...(selected.kind === 'pr' ? [
      {
        label: t('ready'),
        icon: <Check size={14} aria-hidden="true" />,
        disabled: busy || detailTerminal,
        onSelect: () => {
          if (detail) void run('ready', { ...itemInput(), nodeId: detail.node_id, title });
        },
      },
      {
        label: watching ? t('unwatch') : t('watch'),
        icon: watching ? <EyeOff size={14} aria-hidden="true" /> : <Eye size={14} aria-hidden="true" />,
        disabled: busy,
        onSelect: () => {
          void run(watching ? 'unwatch' : 'watch', itemInput()).then(v => { if (v) setWatching(!watching); });
        },
      },
      {
        label: t('workOn'),
        icon: <GitBranchPlus size={14} aria-hidden="true" />,
        disabled: busy,
        onSelect: () => {
          void run('workOn', itemInput()).then(v => { if (v) setActionResult(v); });
        },
      },
      {
        label: rt('viewLink'),
        icon: <MessageSquareText size={14} aria-hidden="true" />,
        onSelect: () => setReviewing(selected.url),
      },
      { label: '', separator: true },
    ] : []),
    {
      label: t('openInBrowser'),
      icon: <ExternalLink size={14} aria-hidden="true" />,
      href: selected.url,
    },
  ] : [];

  const browseSummary = browseResult
    ? (() => {
      const stateName = listStateLabel(browseResult.state);
      const count = browseResult.items.length;
      if (browseResult.kind === 'issue') {
        return count === 1
          ? t('listSummaryIssueOne', { state: stateName })
          : t('listSummaryIssue', { state: stateName, n: formatNumber(count) });
      }
      return count === 1
        ? t('listSummaryPrOne', { state: stateName })
        : t('listSummaryPr', { state: stateName, n: formatNumber(count) });
    })()
    : null;

  return (
    <section className="pr-panel pr-dock-panel" aria-label={t('title')}>
      {/* Fixed header & browse filter bar */}
      <div className="pr-dock-header">
        <div className="pr-dock-title-bar">
          <strong>{t('title')}</strong>
          <button
            type="button"
            className="pr-icon-btn"
            onClick={() => setBrowsingAll(true)}
            aria-label={rt('allPullRequests')}
            title={rt('allPullRequests')}
          >
            <GitPullRequest size={15} aria-hidden="true" />
          </button>
          <Link
            className="pr-icon-btn"
            to={relayScopedPath('/pull-requests', deviceId)}
            aria-label={t('openInNewPage')}
            title={t('openInNewPage')}
          >
            <ExternalLink size={15} aria-hidden="true" />
          </Link>
          <button
            type="button"
            className="pr-icon-btn"
            disabled={busy}
            onClick={() => {
              void run('scan').then(v => { if (v) setActionResult({ repository: v.repository, authenticated: v.authenticated }); });
            }}
            title={t('refresh')}
            aria-label={t('refresh')}
          >
            <RefreshCw size={15} aria-hidden="true" />
          </button>
          <button
            type="button"
            className="pr-toolbar-btn"
            onClick={() => {
              setCreating(value => !value);
              setSelected(null);
              setTitle('');
              setBody('');
            }}
          >
            {creating ? t('cancel') : t('newPr')}
          </button>
        </div>

        <form
          className="pr-browse-bar"
          onSubmit={event => {
            event.preventDefault();
            void runBrowse(itemKind, effectiveFilterState, search);
          }}
        >
          <Select
            aria-label={t('kind')}
            value={itemKind}
            onValueChange={handleKindChange}
            options={[{ value: 'pr', label: t('title') }, { value: 'issue', label: t('issues') }]}
          />
          <Select
            aria-label={t('stateFilter')}
            value={effectiveFilterState}
            onValueChange={handleListStateChange}
            options={stateOptions}
          />
          <div className="pr-browse-search-group">
            <input
              aria-label={t('search')}
              placeholder={t('search')}
              value={search}
              onChange={event => setSearch(event.target.value)}
            />
            <button type="submit" disabled={busy}>{t('browse')}</button>
          </div>
        </form>
      </div>

      {/* Single scrollable content area */}
      <div className="pr-dock-scroll" data-testid="pr-dock-scroll">
        {error ? <ErrorMark message={error} /> : null}

        <form
          className="pr-dock-link-row"
          onSubmit={event => {
            event.preventDefault();
            void run('link', { url }).then(v => { if (v) setUrl(''); });
          }}
        >
          <input
            aria-label={t('url')}
            placeholder={t('url')}
            type="url"
            required
            value={url}
            onChange={event => setUrl(event.target.value)}
          />
          <button type="submit" disabled={busy}>{t('link')}</button>
        </form>

        {creating ? (
          <form
            className="pr-form"
            onSubmit={event => {
              event.preventDefault();
              void run('create', {
                title,
                body,
                head,
                draft,
                kind: itemKind,
                ...(itemKind === 'pr' && stackOn ? { stackOn: Number(stackOn) } : { base }),
              }).then(v => { if (v) setCreating(false); });
            }}
          >
            <label>{t('prTitle')}<input required value={title} onChange={event => setTitle(event.target.value)} /></label>
            {itemKind === 'pr' ? (
              <>
                <label>{t('head')}<input required value={head} onChange={event => setHead(event.target.value)} /></label>
                <label>
                  {rt('stackOn')}
                  <input
                    inputMode="numeric"
                    pattern="[0-9]*"
                    value={stackOn}
                    onChange={event => setStackOn(event.target.value.replace(/\D/g, ''))}
                  />
                </label>
                {!stackOn ? <label>{t('base')}<input required value={base} onChange={event => setBase(event.target.value)} /></label> : null}
              </>
            ) : null}
            <label>{t('body')}<textarea value={body} onChange={event => setBody(event.target.value)} /></label>
            <label className="pr-checkbox">
              <input type="checkbox" checked={draft} onChange={event => setDraft(event.target.checked)} />
              {t('draft')}
            </label>
            <div className="pr-toolbar">
              <button
                type="button"
                disabled={busy}
                onClick={() => {
                  void run('generate', { head, base }).then(v => {
                    if (v) { setTitle(asString(v.title)); setBody(asString(v.body)); }
                  });
                }}
              >
                {t('generate')}
              </button>
              <button type="submit" className="pr-primary" disabled={busy}>{t('create')}</button>
            </div>
          </form>
        ) : null}

        {browseResult ? (
          <div className="pr-card" data-testid="pr-browse-results">
            <div className="pr-card-head">
              <span className="pr-card-head-title">{t('browseResults')}</span>
              <span className="pr-card-summary" role="status">{browseSummary}</span>
              <button
                type="button"
                className="pr-icon-btn"
                aria-label={t('close')}
                title={t('close')}
                onClick={() => setBrowseResult(null)}
              >
                <X size={14} aria-hidden="true" />
              </button>
            </div>
            {browseResult.items.length === 0 ? (
              <p className="pr-dock-empty">{t('noItems')}</p>
            ) : (
              <ul className="pr-browse-list">
                {browseResult.items.map((row, index) => {
                  const rowTitle = asString(row.title) || asString(row.name) || `#${asString(row.number) || String(row.number ?? row.iid ?? index + 1)}`;
                  const rowNumber = typeof row.number === 'number' ? row.number : typeof row.iid === 'number' ? row.iid : null;
                  const rowState = normalizePullState(row);
                  const rowHref = asString(row.html_url) || asString(row.web_url);
                  const author = asString((row.user as Data)?.login) || asString((row.author as Data)?.username) || asString((row.author as Data)?.login);
                  return (
                    <li key={rowHref || `${rowNumber ?? index}`} className="pr-browse-row">
                      {browseResult.kind === 'pr' ? <PullStateMark state={rowState} draft={Boolean(row.draft)} /> : null}
                      <div className="pr-browse-main">
                        <span className="pr-browse-title">
                          {rowNumber ? `#${rowNumber} ` : ''}{rowTitle}
                        </span>
                        <span className="pr-browse-meta">
                          <span>{stateLabel(rowState)}</span>
                          {author ? <span>{author}</span> : null}
                        </span>
                      </div>
                      <span className="pr-browse-actions">
                        {/^https?:\/\//.test(rowHref) ? (
                          <button type="button" disabled={busy} onClick={() => { void run('link', { url: rowHref }); }}>
                            {t('link')}
                          </button>
                        ) : null}
                        {/^https?:\/\//.test(rowHref) ? (
                          <a className="pr-icon-btn" href={rowHref} target="_blank" rel="noreferrer" aria-label={t('openInBrowser')} title={t('openInBrowser')}>
                            <ExternalLink size={14} aria-hidden="true" />
                          </a>
                        ) : null}
                      </span>
                    </li>
                  );
                })}
              </ul>
            )}
          </div>
        ) : null}

        <div className="pr-dock-utility-row">
          <span className="pr-dock-section-label">{t('linkedSection')}</span>
          <button
            type="button"
            className="pr-quiet-btn"
            disabled={busy}
            onClick={() => { void run('cleanup').then(v => { if (v) setActionResult(v); }); }}
          >
            {t('cleanup')}
          </button>
        </div>

        {!links.length ? <PublishRepository threadId={threadId} deviceId={deviceId} /> : null}
        {!links.length ? <p className="pr-dock-empty">{t('empty')}</p> : null}

        {links.length > 0 ? (
          <ul className="pr-linked-list">
            {links.map(link => (
              <li key={link.url} className="pr-linked-row">
                <button
                  className="pr-linked-item"
                  type="button"
                  aria-current={selected?.url === link.url || undefined}
                  onClick={() => { void open(link); }}
                >
                  <span className="pr-linked-item-text">
                    {link.repository.owner}/{link.repository.name} · {link.kind === 'issue' ? t('issues') : 'PR'} #{link.number}
                  </span>
                </button>
                {link.kind === 'pr' ? (
                  <button
                    type="button"
                    className="pr-icon-btn"
                    aria-label={`${rt('viewLink')} #${link.number}`}
                    title={rt('viewLink')}
                    onClick={() => setReviewing(link.url)}
                  >
                    <MessageSquareText size={14} aria-hidden="true" />
                  </button>
                ) : null}
                <a
                  className="pr-icon-btn"
                  href={link.url}
                  target="_blank"
                  rel="noreferrer"
                  aria-label={link.url}
                  title={t('openInBrowser')}
                >
                  <ExternalLink size={14} aria-hidden="true" />
                </a>
                <button
                  type="button"
                  className="pr-icon-btn"
                  disabled={busy}
                  aria-label={`${t('unlink')} #${link.number}`}
                  title={t('unlink')}
                  onClick={() => {
                    if (selected?.url === link.url) { setSelected(null); setDetail(null); }
                    void run('unlink', { url: link.url });
                  }}
                >
                  <X size={14} aria-hidden="true" />
                </button>
              </li>
            ))}
          </ul>
        ) : null}

        {selected ? (
          <article className="pr-detail-card" data-testid="pr-detail-card">
            <header className="pr-detail-head">
              {selected.kind === 'pr' ? <PullStateMark state={detailState} draft={detailDraft} /> : null}
              <div className="pr-detail-title-wrap">
                <h4>#{selected.number} {detail ? asString(detail.title) : ''}</h4>
                {detail ? (
                  <p className="pr-detail-meta">
                    <span>{t('state')}: {stateLabel(detail.merged === true || asString(detail.merged_at) ? 'merged' : detail.state || detail.status)}</span>
                    {watching ? <span>· {t('watching')}</span> : null}
                    {selected.kind === 'pr' && (detail.mergeable === false || detail.has_conflicts === true || detail.mergeStatus === 'conflicts') ? (
                      <span className="is-conflict">· {t('conflicts')}</span>
                    ) : selected.kind === 'pr' && (detail.mergeable === true || detail.mergeStatus === 'succeeded') ? (
                      <span className="is-mergeable">· {t('mergeable')}</span>
                    ) : null}
                  </p>
                ) : null}
              </div>
              <button
                type="button"
                className="pr-icon-btn"
                aria-label={t('close')}
                title={t('close')}
                onClick={() => { setSelected(null); setDetail(null); setEditingBody(false); }}
              >
                <X size={15} aria-hidden="true" />
              </button>
            </header>

            {!detail ? (
              <p className="pr-dock-empty">{t('loading')}</p>
            ) : (
              <>
                {/* Grouped actions: Merge split + Auto-merge primary; secondary in ⋯ menu */}
                <div className="pr-detail-actions">
                  {selected.kind === 'pr' ? (
                    <>
                      <MergeSplitButton
                        method={method}
                        onMethodChange={setMethod}
                        disabled={mergeDisabled}
                        disabledReason={mergeDisabledReason}
                        onMerge={() => {
                          void confirmAsync({
                            title: t('merge'),
                            description: t('mergeBody'),
                            confirmLabel: t('merge'),
                            tone: 'danger',
                          }).then(ok => {
                            if (ok) {
                              void run('merge', { ...itemInput(), expectedHead: detailHead, method })
                                .then(v => { if (v) void open(selected); });
                            }
                          });
                        }}
                      />
                      <button
                        type="button"
                        className="pr-action-btn"
                        disabled={mergeDisabled}
                        title={mergeDisabledReason}
                        onClick={() => {
                          void run('autoMerge', { ...itemInput(), nodeId: detail.node_id, expectedHead: detailHead, method });
                        }}
                      >
                        {t('autoMerge')}
                      </button>
                    </>
                  ) : null}
                  <span className="pr-detail-actions-end">
                    <MenuButton
                      label={t('moreActions')}
                      icon={<MoreHorizontal size={15} aria-hidden="true" />}
                      items={secondaryMenuItems}
                    />
                  </span>
                </div>

                {/* Body collapsed to rendered preview with Edit toggle */}
                <div className="pr-detail-description">
                  {editingBody ? (
                    <form
                      className="pr-edit-form"
                      onSubmit={event => {
                        event.preventDefault();
                        void run('update', { ...itemInput(), title, body }).then(v => {
                          if (v) {
                            setDetail(current => (current ? { ...current, title, body, description: body } : current));
                            setEditingBody(false);
                          }
                        });
                      }}
                    >
                      <label>{t('prTitle')}<input value={title} onChange={event => setTitle(event.target.value)} /></label>
                      <label>{t('body')}<textarea value={body} onChange={event => setBody(event.target.value)} /></label>
                      <div className="pr-edit-actions">
                        <button
                          type="button"
                          onClick={() => {
                            setTitle(asString(detail.title));
                            setBody(asString(detail.body) || asString(detail.description));
                            setEditingBody(false);
                          }}
                        >
                          {t('cancel')}
                        </button>
                        <button type="submit" className="pr-primary" disabled={busy}>{t('update')}</button>
                      </div>
                    </form>
                  ) : (
                    <>
                      <div className="pr-detail-description-head">
                        <span className="pr-dock-section-label">{rt('description')}</span>
                        <button
                          type="button"
                          className="pr-quiet-btn"
                          onClick={() => setEditingBody(true)}
                        >
                          <Pencil size={12} aria-hidden="true" />
                          <span>{t('edit')}</span>
                        </button>
                      </div>
                      <div className="pr-detail-description-body">
                        <Body text={body} empty={rt('noDescription')} />
                      </div>
                    </>
                  )}
                </div>

                {/* Detail sections as accessible tabs */}
                <div className="pr-detail-tabs" role="tablist" aria-label={t('details')}>
                  {detailTabs.map((tab, index) => {
                    const isSelected = detailTab === tab;
                    return (
                      <button
                        key={tab}
                        ref={node => { tabButtonRefs.current[tab] = node; }}
                        id={`${tabsId}-tab-${tab}`}
                        type="button"
                        role="tab"
                        className="pr-detail-tab"
                        aria-selected={isSelected}
                        aria-controls={`${tabsId}-panel-${tab}`}
                        tabIndex={isSelected ? 0 : -1}
                        onClick={() => { void loadDetailTab(tab); }}
                        onKeyDown={event => {
                          let nextIndex: number | null = null;
                          if (event.key === 'ArrowRight') nextIndex = (index + 1) % detailTabs.length;
                          else if (event.key === 'ArrowLeft') nextIndex = (index - 1 + detailTabs.length) % detailTabs.length;
                          else if (event.key === 'Home') nextIndex = 0;
                          else if (event.key === 'End') nextIndex = detailTabs.length - 1;
                          if (nextIndex !== null) {
                            event.preventDefault();
                            const nextTab = detailTabs[nextIndex]!;
                            tabButtonRefs.current[nextTab]?.focus();
                            void loadDetailTab(nextTab);
                          }
                        }}
                      >
                        {t(tab)}
                      </button>
                    );
                  })}
                </div>

                <div
                  id={`${tabsId}-panel-${detailTab}`}
                  role="tabpanel"
                  aria-labelledby={`${tabsId}-tab-${detailTab}`}
                  className="pr-detail-tabpanel"
                >
                  {detailTab === 'comments' ? (
                    <>
                      {tabLoading === 'comments' ? <p className="pr-dock-empty">{t('loading')}</p> : null}
                      {tabError.comments ? (
                        <ErrorMark message={tabError.comments} onRetry={() => { void loadDetailTab('comments', true); }} />
                      ) : tabData.comments !== undefined ? (
                        <DetailSectionRows tab="comments" value={tabData.comments} />
                      ) : null}
                      <form
                        className="pr-comment-form"
                        onSubmit={event => {
                          event.preventDefault();
                          void run('comment', { ...itemInput(), body: comment }).then(v => {
                            if (v) {
                              setComment('');
                              void loadDetailTab('comments', true);
                            }
                          });
                        }}
                      >
                        <label>
                          {t('comment')}
                          <textarea
                            required
                            value={comment}
                            onChange={event => setComment(event.target.value)}
                            onKeyDown={event => {
                              if (matchesSendModKey(event) && event.key === 'Enter' && comment.trim() && !busy) {
                                event.preventDefault();
                                event.currentTarget.form?.requestSubmit();
                              }
                            }}
                          />
                        </label>
                        <div className="pr-comment-form-actions">
                          <button type="submit" className="pr-primary" disabled={busy || !comment.trim()}>
                            <Send size={13} aria-hidden="true" style={{ marginRight: 5 }} />
                            {t('comment')}
                          </button>
                        </div>
                      </form>
                    </>
                  ) : tabLoading === detailTab ? (
                    <p className="pr-dock-empty">{t('loading')}</p>
                  ) : tabError[detailTab] ? (
                    <ErrorMark message={tabError[detailTab]!} onRetry={() => { void loadDetailTab(detailTab, true); }} />
                  ) : (
                    <DetailSectionRows tab={detailTab} value={tabData[detailTab]} />
                  )}
                </div>
              </>
            )}
          </article>
        ) : null}

        {actionResult !== null ? (
          <div className="pr-card" data-testid="pr-action-result">
            <div className="pr-card-head">
              <span className="pr-card-head-title">{t('details')}</span>
              <button
                type="button"
                className="pr-icon-btn"
                aria-label={t('close')}
                title={t('close')}
                onClick={() => setActionResult(null)}
              >
                <X size={14} aria-hidden="true" />
              </button>
            </div>
            <ActionResultDetails
              value={actionResult}
              onRemove={id => {
                void confirmAsync({
                  title: t('removeWorktree'),
                  description: t('removeWorktreeBody'),
                  confirmLabel: t('removeWorktree'),
                }).then(ok => {
                  if (ok) {
                    void run('removeWorktree', { workingCopyId: id })
                      .then(() => run('cleanup'))
                      .then(v => { if (v) setActionResult(v); });
                  }
                });
              }}
            />
          </div>
        ) : null}
      </div>
    </section>
  );
}

function DetailSectionRows({ tab, value }: { tab: DetailTab; value: unknown }) {
  const rows = extractRows(value);
  if (rows.length === 0) {
    const emptyKey = tab === 'comments' ? 'noComments' : tab === 'checks' ? 'noChecks' : tab === 'reviews' ? 'noReviews' : tab === 'commits' ? 'noCommits' : 'noFiles';
    return <p className="pr-dock-empty">{t(emptyKey)}</p>;
  }
  return (
    <ul className="pr-tab-list">
      {rows.map((row, index) => {
        const heading = asString(row.filename)
          || asString(row.path)
          || asString((row.new_file as Data)?.path)
          || asString(row.name)
          || asString(row.title)
          || asString((row.commit as Data)?.message)?.split('\n')[0]
          || asString((row.user as Data)?.login)
          || asString((row.author as Data)?.username)
          || asString((row.author as Data)?.login)
          || asString(row.state)
          || asString(row.status);
        const body = asString(row.body) || asString(row.description) || asString((row.content as Data)?.raw) || asString(row.message);
        const state = asString(row.conclusion) || asString(row.status) || asString(row.state);
        const href = asString(row.html_url) || asString(row.web_url) || asString(row.details_url) || asString(row.target_url);
        const rawPatch = tab === 'files' ? asString(row.patch) : '';
        const syntheticPatch = rawPatch && heading
          ? `diff --git a/${heading} b/${heading}\n--- a/${heading}\n+++ b/${heading}\n${rawPatch}\n`
          : '';
        return (
          <li key={index} className="pr-tab-entry">
            <div className="pr-tab-entry-head">
              <strong>{heading}</strong>
              {state && state !== heading ? <span className="pr-tab-entry-state">{state}</span> : null}
              {/^https?:\/\//.test(href) ? (
                <a className="pr-tab-entry-link" href={href} target="_blank" rel="noreferrer">{t('openInBrowser')}</a>
              ) : null}
            </div>
            {body && body !== heading ? <Body text={body} /> : null}
            {syntheticPatch ? (
              <ReviewPatch
                patch={syntheticPatch}
                parsed={parsePatch(syntheticPatch)}
                single
                onSelect={() => {}}
                split={false}
                collapsed={false}
                wrap
                hideFind
                area="pr"
                write={undefined}
                busy={false}
              />
            ) : null}
          </li>
        );
      })}
    </ul>
  );
}

function ActionResultDetails({
  value,
  onRemove,
}: {
  value: unknown;
  onRemove: (id: string) => void;
}) {
  if (!value || typeof value !== 'object') return <p className="pr-dock-empty">{asString(value) || t('result')}</p>;
  const data = value as Data;
  if (data.workingCopy) {
    const copy = data.workingCopy as Data;
    const setup = data.setup as Data | undefined;
    return (
      <div className="pr-tab-list">
        <p style={{ margin: 0 }}>{setup?.completed === false ? t('setupFailed') : setup?.completed === true ? t('setupComplete') : t('result')}</p>
        <PathChip path={asString(copy.path)} />
        {typeof setup?.error === 'string' ? <ErrorMark message={setup.error} /> : null}
        {Array.isArray(setup?.output) ? <pre>{setup.output.filter((line): line is string => typeof line === 'string').join('\n')}</pre> : null}
      </div>
    );
  }
  if (data.authenticated !== undefined) {
    return <p style={{ margin: 0 }}>{data.authenticated ? t('signedIn') : t('signedOut')}</p>;
  }
  if (Array.isArray(data.suggestions)) {
    const items = data.suggestions as Data[];
    if (items.length === 0) return <p className="pr-dock-empty">{t('noItems')}</p>;
    return (
      <ul className="pr-tab-list">
        {items.map(copy => (
          <li key={asString(copy.workingCopyId)} className="pr-linked-row">
            <PathChip path={asString(copy.path)} />
            <button type="button" className="pr-danger" onClick={() => onRemove(asString(copy.workingCopyId))}>
              {t('removeWorktree')}
            </button>
          </li>
        ))}
      </ul>
    );
  }
  return <p className="pr-dock-empty">{t('result')}</p>;
}
