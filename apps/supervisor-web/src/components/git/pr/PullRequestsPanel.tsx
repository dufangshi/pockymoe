import { PublishRepository } from './RepositoryActions';
import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  ChevronLeft,
  ExternalLink,
  GitPullRequest,
  Pencil,
  RefreshCw,
  Send,
  X,
} from 'lucide-react';
import { Link } from 'react-router-dom';
import { relayScopedPath } from '../../../lib/relayRoutes';
import { fetchGitBranches, type GitBranches } from '../../../lib/gitApi';
import { gitText } from '../../../lib/gitI18n';
import { PullRequestList } from './review/PullRequestList';
import { PullRequestReview } from './review/PullRequestReview';
import { DEFAULT_QUERY, normalizeQuery } from './review/listModel';
import { Body, ChecksMark, PullStateBadge, PullStateMark, normalizeReviewState } from './review/parts';
import {
  fetchPullRequests,
  fetchViews,
  saveViews,
  type ChecksState,
  type ListQuery,
  type PageResponse,
  type PullDetail,
  type PullState,
  type SavedView,
} from './review/reviewApi';
import { rt } from './review/reviewText';
import { Select, confirmAsync, ErrorMark, PathChip, matchesSendModKey } from '@pockymoe/thread-ui';
import { formatNumber, useI18n } from '@pockymoe/thread-ui/i18n';
import { request } from '../../../lib/api';
import { sourceAction, sourceRoot, type ItemLink } from './api';
import { prText as t } from './text';
import './review/review.css';
import './pr.css';

type Data = Record<string, unknown>;
export type PrListState = 'open' | 'merged' | 'closed' | 'all';

interface LinkedPullMeta {
  title: string;
  state: PullState;
  draft: boolean;
  checks: ChecksState | null;
}

const LIST_STATE_KEY = 'pockymoe.pr.listState';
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
  const merged = data.merged === true || Boolean(asString(data.merged_at));
  return normalizeReviewState(asString(data.state) || asString(data.status), merged);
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

/** Collect clean branch names for the New PR base selector (default branch first). */
function collectBaseBranches(
  branchInfo: GitBranches | null,
  defaultBranch: string,
  currentBase: string,
): string[] {
  const names = new Set<string>();
  if (defaultBranch) names.add(defaultBranch);
  if (currentBase) names.add(currentBase);
  for (const entry of branchInfo?.branches ?? []) {
    const clean = entry.remote ? entry.name.replace(/^[^/]+\//, '') : entry.name;
    if (!clean || clean === 'HEAD' || clean.endsWith('/HEAD')) continue;
    names.add(clean);
  }
  return [...names];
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

export interface PullRequestsPanelProps {
  threadId: string;
  workingCopyId?: string | undefined;
  deviceId?: string | null | undefined;
  initialUrl?: string | undefined;
  currentBranch?: string | null | undefined;
  defaultBranch?: string | null | undefined;
  hasRemote?: boolean | undefined;
  repoLabel?: string | undefined;
  onDetailOpenChange?: ((open: boolean) => void) | undefined;
}

export function PullRequestsPanel({
  threadId,
  workingCopyId,
  deviceId,
  initialUrl,
  currentBranch,
  defaultBranch,
  hasRemote,
  repoLabel,
  onDetailOpenChange,
}: PullRequestsPanelProps) {
  useI18n();
  const [reviewing, setReviewing] = useState<string | null>(initialUrl ?? null);
  const [browsingAll, setBrowsingAll] = useState(false);

  const [links, setLinks] = useState<ItemLink[]>([]);
  const [pullMeta, setPullMeta] = useState<Record<string, LinkedPullMeta>>({});
  const [branchInfo, setBranchInfo] = useState<GitBranches | null>(null);
  const [scanHasRepo, setScanHasRepo] = useState(false);
  const [cleanupSuggestions, setCleanupSuggestions] = useState<Data[]>([]);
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
  const [head, setHead] = useState(() => currentBranch ?? '');
  const [base, setBase] = useState(() => defaultBranch || 'main');
  const [draft, setDraft] = useState(true);
  const [stackOn, setStackOn] = useState('');

  // Linked issues keep a lightweight detail view (PullRequestReview is PR-only).
  const [selectedIssue, setSelectedIssue] = useState<ItemLink | null>(null);
  const [issueDetail, setIssueDetail] = useState<Data | null>(null);
  const [issueComments, setIssueComments] = useState<Data[] | null>(null);
  const [issueCommentsLoading, setIssueCommentsLoading] = useState(false);
  const [editingIssue, setEditingIssue] = useState(false);
  const [issueTitle, setIssueTitle] = useState('');
  const [issueBody, setIssueBody] = useState('');
  const [issueComment, setIssueComment] = useState('');

  const [actionResult, setActionResult] = useState<unknown>(null);

  const copyGenerationRef = useRef(0);
  const prevWorkingCopyRef = useRef(workingCopyId);

  const resolvedCurrentBranch = currentBranch || branchInfo?.current || '';
  const resolvedDefaultBranch = useMemo(() => {
    if (defaultBranch) return defaultBranch;
    const names = (branchInfo?.branches ?? []).map(entry => (entry.remote ? entry.name.replace(/^[^/]+\//, '') : entry.name));
    if (names.includes('main')) return 'main';
    if (names.includes('master')) return 'master';
    return 'main';
  }, [defaultBranch, branchInfo]);

  const baseBranchOptions = useMemo(
    () => collectBaseBranches(branchInfo, resolvedDefaultBranch, base),
    [branchInfo, resolvedDefaultBranch, base],
  );

  // Notify ThreadGitPanel so phones collapse the outer Git header to one back bar while reviewing a PR.
  useEffect(() => {
    onDetailOpenChange?.(Boolean(reviewing));
    return () => { onDetailOpenChange?.(false); };
  }, [reviewing, onDetailOpenChange]);

  const reload = useCallback(async () => {
    const result = await request<{ links: ItemLink[] }>(`${sourceRoot(deviceId)}/threads/${encodeURIComponent(threadId)}/pull-requests`);
    setLinks(result.links);
  }, [deviceId, threadId]);

  useEffect(() => {
    let alive = true;
    void reload().catch(caught => { if (alive) setError(String(caught)); });
    return () => { alive = false; };
  }, [reload]);

  // Opportunistically enrich linked PR rows with title, state badge and check mark.
  const hasLinkedPr = links.some(item => item.kind === 'pr');
  useEffect(() => {
    if (!hasLinkedPr) return;
    const controller = new AbortController();
    void fetchPullRequests(deviceId, 'all', controller.signal)
      .then(page => {
        if (controller.signal.aborted || !Array.isArray(page?.pulls)) return;
        setPullMeta(current => {
          const next = { ...current };
          for (const pull of page.pulls) {
            next[pull.url] = {
              title: pull.title,
              state: normalizeReviewState(pull.state),
              draft: pull.draft,
              checks: pull.checks,
            };
          }
          return next;
        });
      })
      .catch(() => {});
    return () => controller.abort();
  }, [deviceId, hasLinkedPr, links.length]);

  // Load local/remote branches (for New PR pre-fill & remote detection) and local cleanup suggestions.
  useEffect(() => {
    let alive = true;
    setBranchInfo(null);
    setScanHasRepo(false);
    setCleanupSuggestions([]);
    if (workingCopyId) {
      void fetchGitBranches(threadId, workingCopyId, deviceId)
        .then(info => { if (alive && info && Array.isArray(info.branches)) setBranchInfo(info); })
        .catch(() => {});
    }
    void sourceAction<Data>(threadId, 'cleanup', { workingCopyId }, deviceId)
      .then(result => {
        if (alive && Array.isArray(result?.suggestions)) {
          setCleanupSuggestions(result.suggestions as Data[]);
        }
      })
      .catch(() => {});
    return () => { alive = false; };
  }, [threadId, workingCopyId, deviceId]);

  // Rebind PR state when the Git header switches to another repository / working directory.
  useEffect(() => {
    if (prevWorkingCopyRef.current === workingCopyId) return;
    prevWorkingCopyRef.current = workingCopyId;
    copyGenerationRef.current += 1;
    setReviewing(null);
    setSelectedIssue(null);
    setIssueDetail(null);
    setIssueComments(null);
    setEditingIssue(false);
    setBrowseResult(null);
    setActionResult(null);
    setCreating(false);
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
      const items = extractRows(result.data);
      setBrowseResult({ kind, state: effectiveState, items });
      if (kind === 'pr') {
        setPullMeta(current => {
          const next = { ...current };
          for (const row of items) {
            const href = asString(row.html_url) || asString(row.web_url);
            const rowTitle = asString(row.title);
            if (href && rowTitle) {
              next[href] = {
                title: rowTitle,
                state: normalizePullState(row),
                draft: Boolean(row.draft),
                checks: current[href]?.checks ?? null,
              };
            }
          }
          return next;
        });
      }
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

  const openLinkedItem = (link: ItemLink) => {
    if (link.kind === 'pr') {
      setSelectedIssue(null);
      setReviewing(link.url);
      return;
    }
    void openIssue(link);
  };

  const openIssue = async (link: ItemLink) => {
    setSelectedIssue(link);
    setIssueDetail(null);
    setIssueComments(null);
    setEditingIssue(false);
    const result = await run('show', { number: link.number, kind: link.kind, url: link.url });
    if (result) {
      const data = result.data as Data;
      setIssueDetail(data);
      setIssueTitle(asString(data.title));
      setIssueBody(asString(data.body) || asString(data.description));
      setIssueCommentsLoading(true);
      try {
        const commentsRes = await sourceAction<Data>(
          threadId,
          'comments',
          { workingCopyId, number: link.number, kind: link.kind, url: link.url },
          deviceId,
        );
        setIssueComments(extractRows(commentsRes?.data));
      } catch {
        setIssueComments([]);
      } finally {
        setIssueCommentsLoading(false);
      }
    }
  };

  const handleDetailLoaded = useCallback((detail: PullDetail) => {
    setPullMeta(current => ({
      ...current,
      [detail.url]: {
        title: detail.title,
        state: normalizeReviewState(detail.state),
        draft: detail.draft,
        checks: detail.checks,
      },
    }));
  }, []);

  const toggleCreateForm = () => {
    setCreating(current => {
      const opening = !current;
      if (opening) {
        setSelectedIssue(null);
        setTitle('');
        setBody('');
        setStackOn('');
        setHead(resolvedCurrentBranch);
        setBase(resolvedDefaultBranch);
      }
      return opening;
    });
  };

  if (reviewing) {
    return (
      <div className="pr-dock-review" data-testid="pr-dock-review">
        <div className="pr-phone-bar" data-testid="pr-phone-bar">
          <button type="button" className="pr-phone-back" onClick={() => setReviewing(null)}>
            <ChevronLeft size={16} aria-hidden="true" />
            <span>{rt('backToPullRequests')}</span>
          </button>
          {repoLabel ? <span className="pr-phone-bar-meta" title={repoLabel}>{repoLabel}</span> : null}
        </div>
        <PullRequestReview
          key={reviewing}
          url={reviewing}
          deviceId={deviceId}
          threadId={threadId}
          workingCopyId={workingCopyId}
          inDock
          onBack={() => setReviewing(null)}
          onChanged={() => { void reload(); }}
          onDetailLoaded={handleDetailLoaded}
          onOpenPull={setReviewing}
        />
      </div>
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

  // Only offer "Publish repository" when we know the repo has no remote yet.
  const branchHasRemote = Boolean(branchInfo?.branches.some(entry => entry.remote || Boolean(entry.upstream)));
  const remoteConfirmedAbsent = !links.length
    && !scanHasRepo
    && hasRemote !== true
    && (hasRemote === false || (branchInfo !== null && !branchHasRemote));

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
              void run('scan').then(v => {
                if (v) {
                  if (v.repository) setScanHasRepo(true);
                  setActionResult({ repository: v.repository, authenticated: v.authenticated });
                }
              });
            }}
            title={t('refresh')}
            aria-label={t('refresh')}
          >
            <RefreshCw size={15} aria-hidden="true" />
          </button>
          <button
            type="button"
            className="pr-toolbar-btn"
            onClick={toggleCreateForm}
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
            options={[{ value: 'pr', label: gitText('prView') }, { value: 'issue', label: t('issues') }]}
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
            data-testid="pr-create-form"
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
                {!stackOn ? (
                  baseBranchOptions.length > 1 ? (
                    <label>
                      {t('base')}
                      <Select
                        aria-label={t('base')}
                        value={base}
                        onValueChange={setBase}
                        options={baseBranchOptions.map(name => ({ value: name, label: name }))}
                      />
                    </label>
                  ) : (
                    <label>{t('base')}<input required value={base} onChange={event => setBase(event.target.value)} /></label>
                  )
                ) : null}
                <details className="pr-advanced" open={Boolean(stackOn) || undefined}>
                  <summary>{t('advancedOptions')}</summary>
                  <div className="pr-advanced-body">
                    <label>
                      {rt('stackOn')}
                      <input
                        inputMode="numeric"
                        pattern="[0-9]*"
                        value={stackOn}
                        onChange={event => setStackOn(event.target.value.replace(/\D/g, ''))}
                      />
                    </label>
                    <p className="pr-field-hint">{t('stackOnHint')}</p>
                  </div>
                </details>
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
                  const canOpenReview = browseResult.kind === 'pr' && /^https?:\/\//.test(rowHref);
                  return (
                    <li key={rowHref || `${rowNumber ?? index}`} className="pr-browse-row">
                      {browseResult.kind === 'pr' ? <PullStateMark state={rowState} draft={Boolean(row.draft)} /> : null}
                      <div className="pr-browse-main">
                        {canOpenReview ? (
                          <button type="button" className="pr-browse-open-btn" onClick={() => setReviewing(rowHref)}>
                            {rowNumber ? `#${rowNumber} ` : ''}{rowTitle}
                          </button>
                        ) : (
                          <span className="pr-browse-title">
                            {rowNumber ? `#${rowNumber} ` : ''}{rowTitle}
                          </span>
                        )}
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
          {cleanupSuggestions.length > 0 ? (
            <button
              type="button"
              className="pr-quiet-btn"
              disabled={busy}
              onClick={() => { setActionResult({ suggestions: cleanupSuggestions }); }}
            >
              {t('cleanupAvailable', { n: formatNumber(cleanupSuggestions.length) })}
            </button>
          ) : null}
        </div>

        {remoteConfirmedAbsent ? <PublishRepository threadId={threadId} deviceId={deviceId} /> : null}
        {!links.length ? <p className="pr-dock-empty">{t('empty')}</p> : null}

        {links.length > 0 ? (
          <ul className="pr-linked-list">
            {links.map(link => {
              const meta = link.kind === 'pr' ? pullMeta[link.url] : undefined;
              return (
                <li key={link.url} className="pr-linked-row">
                  <button
                    className="pr-linked-item"
                    type="button"
                    aria-current={selectedIssue?.url === link.url || undefined}
                    onClick={() => openLinkedItem(link)}
                  >
                    {link.kind === 'pr' ? (
                      <PullStateMark state={meta?.state ?? 'open'} draft={Boolean(meta?.draft)} />
                    ) : null}
                    <span className="pr-linked-item-body">
                      <span className="pr-linked-item-primary">
                        {meta ? (
                          <>
                            <span className="pr-linked-num">#{link.number}</span>
                            <span className="pr-linked-item-text">{meta.title}</span>
                          </>
                        ) : (
                          <span className="pr-linked-item-text">
                            {link.repository.owner}/{link.repository.name} · {link.kind === 'issue' ? t('issues') : 'PR'} #{link.number}
                          </span>
                        )}
                      </span>
                      {meta ? (
                        <span className="pr-linked-item-meta">
                          <PullStateBadge state={meta.state} draft={meta.draft} />
                          <ChecksMark checks={meta.checks} />
                          <span>{link.repository.owner}/{link.repository.name}</span>
                        </span>
                      ) : null}
                    </span>
                  </button>
                  <a
                    className="pr-icon-btn"
                    href={link.url}
                    target="_blank"
                    rel="noreferrer"
                    aria-label={t('openInBrowser')}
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
                      if (selectedIssue?.url === link.url) { setSelectedIssue(null); setIssueDetail(null); }
                      void run('unlink', { url: link.url });
                    }}
                  >
                    <X size={14} aria-hidden="true" />
                  </button>
                </li>
              );
            })}
          </ul>
        ) : null}

        {selectedIssue ? (
          <article className="pr-detail-card" data-testid="pr-issue-card">
            <header className="pr-detail-head">
              <div className="pr-detail-title-wrap">
                <h4>#{selectedIssue.number} {issueDetail ? asString(issueDetail.title) : ''}</h4>
                {issueDetail ? (
                  <p className="pr-detail-meta">
                    <span>{t('state')}: {stateLabel(issueDetail.state || issueDetail.status)}</span>
                  </p>
                ) : null}
              </div>
              <button
                type="button"
                className="pr-icon-btn"
                aria-label={t('close')}
                title={t('close')}
                onClick={() => { setSelectedIssue(null); setIssueDetail(null); setEditingIssue(false); }}
              >
                <X size={15} aria-hidden="true" />
              </button>
            </header>

            {!issueDetail ? (
              <p className="pr-dock-empty">{t('loading')}</p>
            ) : (
              <>
                <div className="pr-detail-description">
                  {editingIssue ? (
                    <form
                      className="pr-edit-form"
                      onSubmit={event => {
                        event.preventDefault();
                        void run('update', { number: selectedIssue.number, kind: selectedIssue.kind, url: selectedIssue.url, title: issueTitle, body: issueBody }).then(v => {
                          if (v) {
                            setIssueDetail(current => (current ? { ...current, title: issueTitle, body: issueBody, description: issueBody } : current));
                            setEditingIssue(false);
                          }
                        });
                      }}
                    >
                      <label>{t('prTitle')}<input value={issueTitle} onChange={event => setIssueTitle(event.target.value)} /></label>
                      <label>{t('body')}<textarea value={issueBody} onChange={event => setIssueBody(event.target.value)} /></label>
                      <div className="pr-edit-actions">
                        <button type="button" onClick={() => { setIssueTitle(asString(issueDetail.title)); setIssueBody(asString(issueDetail.body) || asString(issueDetail.description)); setEditingIssue(false); }}>{t('cancel')}</button>
                        <button type="submit" className="pr-primary" disabled={busy}>{t('update')}</button>
                      </div>
                    </form>
                  ) : (
                    <>
                      <div className="pr-detail-description-head">
                        <span className="pr-dock-section-label">{rt('description')}</span>
                        <button type="button" className="pr-quiet-btn" onClick={() => setEditingIssue(true)}>
                          <Pencil size={12} aria-hidden="true" />
                          <span>{t('edit')}</span>
                        </button>
                      </div>
                      <div className="pr-detail-description-body">
                        <Body text={issueBody} empty={rt('noDescription')} />
                      </div>
                    </>
                  )}
                </div>

                <div className="pr-detail-tabpanel">
                  {issueCommentsLoading ? <p className="pr-dock-empty">{t('loading')}</p> : issueComments && issueComments.length > 0 ? (
                    <ul className="pr-tab-list">
                      {issueComments.map((row, index) => {
                        const author = asString((row.user as Data)?.login) || asString((row.author as Data)?.username) || asString((row.author as Data)?.login);
                        const text = asString(row.body) || asString(row.description) || asString((row.content as Data)?.raw);
                        return (
                          <li key={index} className="pr-tab-entry">
                            <div className="pr-tab-entry-head"><strong>{author || '—'}</strong></div>
                            {text ? <Body text={text} /> : null}
                          </li>
                        );
                      })}
                    </ul>
                  ) : (
                    <p className="pr-dock-empty">{t('noComments')}</p>
                  )}
                  <form
                    className="pr-comment-form"
                    onSubmit={event => {
                      event.preventDefault();
                      void run('comment', { number: selectedIssue.number, kind: selectedIssue.kind, url: selectedIssue.url, body: issueComment }).then(v => {
                        if (v) {
                          setIssueComment('');
                          void openIssue(selectedIssue);
                        }
                      });
                    }}
                  >
                    <label>
                      {t('comment')}
                      <textarea
                        required
                        value={issueComment}
                        onChange={event => setIssueComment(event.target.value)}
                        onKeyDown={event => {
                          if (matchesSendModKey(event) && event.key === 'Enter' && issueComment.trim() && !busy) {
                            event.preventDefault();
                            event.currentTarget.form?.requestSubmit();
                          }
                        }}
                      />
                    </label>
                    <div className="pr-comment-form-actions">
                      <button type="submit" className="pr-primary" disabled={busy || !issueComment.trim()}>
                        <Send size={13} aria-hidden="true" style={{ marginRight: 5 }} />
                        {t('comment')}
                      </button>
                    </div>
                  </form>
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
                      .then(v => {
                        if (v) {
                          setActionResult(v);
                          if (Array.isArray(v.suggestions)) setCleanupSuggestions(v.suggestions as Data[]);
                        }
                      });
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
