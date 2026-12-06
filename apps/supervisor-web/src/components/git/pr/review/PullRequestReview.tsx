import { useCallback, useEffect, useId, useRef, useState, type CSSProperties } from 'react';
import { ChevronLeft, ExternalLink, Eye, EyeOff, FileCode2, GitBranchPlus, GitCommitHorizontal, GitMerge, Link2, ListChecks, Map as MapIcon, MessageSquareText, MessagesSquare, MoreHorizontal, Pencil, RefreshCw, X, type LucideIcon } from 'lucide-react';
import { ErrorMark, PathChip, Select, confirmAsync, copyText, matchesSendModKey } from '@pockymoe/thread-ui';
import { useI18n } from '@pockymoe/thread-ui/i18n';
import { useNavigate } from 'react-router-dom';
import { FormDialog } from '../../../FormDialog';
import { threadHref } from '../../../../lib/relayRoutes';
import { seedThreadDraft } from '../../../../pages/useThreadDrafts';
import { useCreateWindows } from '../../../create/CreateWindows';
import { HorizontalScrollStrip } from '../../HorizontalScrollStrip';
import '../../git-graph.css';
import { sourceAction } from '../api';
import { reviewAction, type DetailResponse, type Draft, type GuideState, type PullDetail, type PullFile, type ReviewEvent } from './reviewApi';
import { ConversationTab } from './ConversationTab';
import { StackBar } from './StackBar';
import { CodeTab } from './CodeTab';
import { ChecksTab, CommitsTab, GuideTab } from './OtherTabs';
import { checkCounts } from './listModel';
import { Ago, ChecksMark, DecisionMark, MenuButton, PullStateBadge, normalizeReviewState, type MenuItem } from './parts';
import { rt, type ReviewMessage } from './reviewText';
import './review.css';

export type ReviewTab = 'conversation' | 'code' | 'commits' | 'checks' | 'guide';
const TABS: ReviewTab[] = ['conversation', 'code', 'commits', 'checks', 'guide'];
const TAB_LABEL: Record<ReviewTab, ReviewMessage> = { conversation: 'conversation', code: 'code', commits: 'commits', checks: 'checksTab', guide: 'guide' };
const TAB_ICON: Record<ReviewTab, LucideIcon> = { conversation: MessagesSquare, code: FileCode2, commits: GitCommitHorizontal, checks: ListChecks, guide: MapIcon };
const EVENT_LABEL: Record<ReviewEvent, ReviewMessage> = { comment: 'eventComment', approve: 'eventApprove', requestChanges: 'eventRequestChanges' };
const METHOD_LABEL: Record<string, ReviewMessage> = { squash: 'squash', merge: 'mergeCommit', rebase: 'rebase' };
const MERGE_STATE: Record<string, ReviewMessage> = { clean: 'mergeable', conflicts: 'conflicts', blocked: 'blocked', behind: 'behind', unstable: 'unstable' };
const POLL = 60_000;

const message = (caught: unknown) => caught instanceof Error ? caught.message : String(caught);

interface WorktreeResult {
  path: string;
  setupCompleted?: boolean | undefined;
  setupError?: string | undefined;
  setupOutput?: string[] | undefined;
}

export interface PullRequestReviewProps {
  url: string;
  deviceId?: string | null | undefined;
  threadId?: string | undefined;
  workingCopyId?: string | undefined;
  inDock?: boolean | undefined;
  tab?: ReviewTab | undefined;
  onTab?: ((tab: ReviewTab) => void) | undefined;
  onBack?: (() => void) | undefined;
  /** Called after a write that changes the list row (state, merge, review). */
  onChanged?: (() => void) | undefined;
  /** Called whenever PR detail loads so the dock list can keep row summaries fresh. */
  onDetailLoaded?: ((detail: PullDetail) => void) | undefined;
  /** Open another PR in place (a stack layer). */
  onOpenPull?: ((url: string) => void) | undefined;
}

/** One pull request under review: the header with the actions the host allows,
    a notice when the head moved, then Conversation, Code, Commits, Checks and
    Guide. Every review and merge carries the head the reader loaded. */
export function PullRequestReview({ url, deviceId, threadId, workingCopyId, inDock, tab: controlledTab, onTab, onBack, onChanged, onDetailLoaded, onOpenPull }: PullRequestReviewProps) {
  useI18n();
  const navigate = useNavigate();
  const { openNewThread } = useCreateWindows();
  const tabsId = useId();
  const [data, setData] = useState<DetailResponse | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);
  const [busy, setBusy] = useState(false);
  const [ownTab, setOwnTab] = useState<ReviewTab>('conversation');
  const tab = controlledTab ?? ownTab;
  const setTab = (next: ReviewTab) => { setOwnTab(next); onTab?.(next); };
  const [files, setFiles] = useState<{ headSha: string; files: PullFile[]; viewedOnHost: boolean } | null>(null);
  const [filesError, setFilesError] = useState<string | null>(null);
  const [drafts, setDrafts] = useState<Draft[]>([]);
  const [guide, setGuide] = useState<GuideState>({ guide: null, stale: false, run: null });
  const [shownHead, setShownHead] = useState('');
  const [latestHead, setLatestHead] = useState('');
  const [dialog, setDialog] = useState<null | 'review' | 'merge' | 'ask' | 'edit'>(null);
  const [ask, setAsk] = useState('');
  const [focusPath, setFocusPath] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [watching, setWatching] = useState(false);
  const [worktreeResult, setWorktreeResult] = useState<WorktreeResult | null>(null);
  const filesWanted = useRef(false);
  const tabButtonRefs = useRef<Partial<Record<ReviewTab, HTMLButtonElement | null>>>({});
  // Comments shown inside the diff's <pre> keep the page's (the theme pack's) text font.
  const [bodyFont] = useState(() => typeof document === 'undefined' ? '' : getComputedStyle(document.body).fontFamily);

  const onDetailLoadedRef = useRef(onDetailLoaded);
  onDetailLoadedRef.current = onDetailLoaded;

  const load = useCallback(async (moveHead: boolean) => {
    setLoading(true);
    try {
      const next = await reviewAction<DetailResponse>(deviceId, 'detail', url);
      setData(next); setDrafts(next.drafts); setGuide(next.guide); setError(null);
      setShownHead(current => !current || moveHead ? next.detail.headSha : current);
      setLatestHead(next.detail.headSha);
      onDetailLoadedRef.current?.(next.detail);
      return next;
    } catch (caught) { setError(message(caught)); return null; } finally { setLoading(false); }
  }, [deviceId, url]);
  const loadFiles = useCallback(async () => {
    filesWanted.current = true;
    try { setFiles(await reviewAction(deviceId, 'files', url)); setFilesError(null); } catch (caught) { setFilesError(message(caught)); }
  }, [deviceId, url]);
  useEffect(() => { setData(null); setFiles(null); setShownHead(''); setWorktreeResult(null); filesWanted.current = false; void load(true); }, [load]);
  useEffect(() => { if ((tab === 'code' || tab === 'guide') && !filesWanted.current) void loadFiles(); }, [tab, loadFiles]);
  useEffect(() => {
    if (!threadId) { setWatching(false); return; }
    let alive = true;
    void sourceAction<{ state?: { active?: boolean } }>(threadId, 'watchStatus', { workingCopyId }, deviceId)
      .then(result => { if (alive) setWatching(Boolean(result?.state?.active)); })
      .catch(() => {});
    return () => { alive = false; };
  }, [threadId, workingCopyId, deviceId, url]);
  // New commits during a review: poll the head (cheap), and when the page shows again.
  useEffect(() => {
    if (!data || normalizeReviewState(data.detail.state) !== 'open') return;
    const check = () => { if (document.visibilityState === 'visible') void reviewAction<{ headSha: string }>(deviceId, 'head', url).then(value => setLatestHead(value.headSha)).catch(() => {}); };
    const timer = window.setInterval(check, POLL);
    document.addEventListener('visibilitychange', check);
    return () => { window.clearInterval(timer); document.removeEventListener('visibilitychange', check); };
  }, [data, deviceId, url]);
  // Another device may have changed the drafts: reread them when the page shows.
  useEffect(() => {
    const reread = () => { if (document.visibilityState === 'visible') void reviewAction<{ drafts: Draft[] }>(deviceId, 'drafts', url).then(value => setDrafts(value.drafts)).catch(() => {}); };
    document.addEventListener('visibilitychange', reread);
    return () => document.removeEventListener('visibilitychange', reread);
  }, [deviceId, url]);
  const running = guide.run?.state === 'running';
  useEffect(() => {
    if (!running) return;
    const timer = window.setInterval(() => { void reviewAction<GuideState>(deviceId, 'guideShow', url, { headSha: shownHead }).then(setGuide).catch(() => {}); }, 5000);
    return () => window.clearInterval(timer);
  }, [running, deviceId, url, shownHead]);

  const act = useCallback(async (action: string, input: Record<string, unknown> = {}, options: { files?: boolean } = {}) => {
    setBusy(true); setActionError(null);
    try {
      const result = await reviewAction<Record<string, unknown>>(deviceId, action, url, input);
      if (action === 'guide') setGuide(result as unknown as GuideState);
      else if (action !== 'viewed') { await load(false); onChanged?.(); }
      if (options.files) void loadFiles();
      return result ?? true;
    } catch (caught) {
      const text = message(caught);
      setActionError(text);
      if (/head moved/i.test(text)) void reviewAction<{ headSha: string }>(deviceId, 'head', url).then(value => setLatestHead(value.headSha)).catch(() => {});
      return false;
    } finally { setBusy(false); }
  }, [deviceId, url, load, loadFiles, onChanged]);

  const toggleWatch = useCallback(async () => {
    if (!threadId || !data) return;
    setBusy(true); setActionError(null);
    try {
      const nextAction = watching ? 'unwatch' : 'watch';
      await sourceAction(threadId, nextAction, { number: data.detail.number, kind: 'pr', url: data.detail.url, workingCopyId }, deviceId);
      setWatching(!watching);
    } catch (caught) {
      setActionError(message(caught));
    } finally { setBusy(false); }
  }, [threadId, data, watching, workingCopyId, deviceId]);

  const createWorktree = useCallback(async () => {
    if (!data) return;
    if (data.workspace && !threadId) {
      const result = await act('workOn');
      const thread = (result as { thread?: { id: string } })?.thread;
      if (thread) navigate(threadHref(thread.id, deviceId ?? undefined));
      return;
    }
    if (threadId) {
      setBusy(true); setActionError(null);
      try {
        const result = await sourceAction<Record<string, unknown>>(
          threadId,
          'workOn',
          { number: data.detail.number, kind: 'pr', url: data.detail.url, workingCopyId },
          deviceId,
        );
        const thread = result?.thread as { id?: string } | undefined;
        const copy = result?.workingCopy as { path?: string } | undefined;
        const setup = result?.setup as { completed?: boolean; error?: string; output?: unknown[] } | undefined;
        if (copy?.path) {
          setWorktreeResult({
            path: copy.path,
            setupCompleted: setup?.completed,
            setupError: typeof setup?.error === 'string' ? setup.error : undefined,
            setupOutput: Array.isArray(setup?.output) ? setup.output.filter((line): line is string => typeof line === 'string') : undefined,
          });
        } else if (thread?.id) {
          navigate(threadHref(thread.id, deviceId ?? undefined));
        }
      } catch (caught) {
        setActionError(message(caught));
      } finally { setBusy(false); }
      return;
    }
    const result = await act('workOn');
    const thread = (result as { thread?: { id: string } })?.thread;
    if (thread) navigate(threadHref(thread.id, deviceId ?? undefined));
  }, [data, threadId, act, navigate, deviceId, workingCopyId]);

  const saveDraft = useCallback(async (input: Partial<Draft> & { kind: Draft['kind'] }) => {
    try { const result = await reviewAction<{ drafts: Draft[] }>(deviceId, 'draftSave', url, input); setDrafts(result.drafts); return true; }
    catch (caught) { setActionError(message(caught)); return false; }
  }, [deviceId, url]);
  const deleteDraft = useCallback((id: string) => {
    void reviewAction<{ drafts: Draft[] }>(deviceId, 'draftDelete', url, { id }).then(result => setDrafts(result.drafts)).catch(caught => setActionError(message(caught)));
  }, [deviceId, url]);
  const setViewed = useCallback((paths: string[], viewed: boolean) => {
    // Shown at once; the store or the host follows.
    setFiles(current => current && { ...current, files: current.files.map(file => paths.includes(file.path) ? { ...file, viewed: viewed ? 'viewed' : 'unviewed' } : file) });
    const revisions = Object.fromEntries((files?.files ?? []).filter(file => paths.includes(file.path)).map(file => [file.path, file.digest]));
    void reviewAction(deviceId, 'viewed', url, { paths, viewed, revisions }).catch(caught => { setActionError(message(caught)); void loadFiles(); });
  }, [deviceId, url, files, loadFiles]);
  const loadNew = async () => { const next = await load(true); if (next && filesWanted.current) void loadFiles(); };
  const openAsk = (context: string) => { setAsk(context); setDialog('ask'); };

  if (!data) return <div className="pr-review" aria-busy={loading}>
    <div className="pr-review-head">{onBack && <button type="button" className="pr-icon pr-back" onClick={onBack} aria-label={rt('back')} title={rt('back')}><ChevronLeft aria-hidden="true" /></button>}</div>
    {error ? <p className="pr-empty"><ErrorMark message={error} onRetry={() => { void load(true); }} /></p> : <p className="pr-empty">{rt('loading')}</p>}
  </div>;
  const { detail } = data;
  const state = normalizeReviewState(detail.state);
  const caps = detail.capabilities;
  const open = state === 'open';
  const moved = open && !!latestHead && !!shownHead && latestHead !== shownHead;
  const pendingCount = drafts.filter(draft => draft.kind !== 'summary').length;
  const counts = checkCounts(detail.checkRuns);
  const visibleTabs = TABS.filter(item => item !== 'guide' || data.workspace || guide.guide);
  const otherLinkedThreads = data.linkedThreads.filter(thread => !inDock || thread.id !== threadId).slice(0, 5);
  const canEditDetails = open || caps.close;
  const rawMenu: MenuItem[] = [
    ...(canEditDetails ? [{ label: rt('editDetails'), icon: <Pencil aria-hidden="true" />, onSelect: () => setDialog('edit') }] : []),
    ...(threadId && open ? [{ label: watching ? rt('unwatch') : rt('watch'), icon: watching ? <EyeOff aria-hidden="true" /> : <Eye aria-hidden="true" />, disabled: busy, onSelect: () => { void toggleWatch(); } }] : []),
    ...(data.workspace || threadId ? [{ label: threadId ? rt('createWorktree') : rt('workOn'), icon: <GitBranchPlus aria-hidden="true" />, disabled: busy, onSelect: () => { void createWorktree(); } }] : []),
    ...otherLinkedThreads.map(thread => ({ label: `${rt('openBeside')}: ${thread.title}`, onSelect: () => navigate(`${threadHref(thread.id, deviceId ?? undefined)}?${new URLSearchParams({ pr: detail.url })}`) })),
    { label: '', separator: true },
    { label: rt('openHost'), icon: <ExternalLink aria-hidden="true" />, href: detail.url },
    { label: rt('copyLink'), icon: <Link2 aria-hidden="true" />, onSelect: () => { void copyText(detail.url); } },
    { label: '', separator: true },
    ...(open && detail.draft && caps.ready ? [{ label: rt('ready'), onSelect: () => { void act('state', { state: 'ready' }); } }] : []),
    ...(open && !detail.draft && caps.convertToDraft ? [{ label: rt('toDraft'), onSelect: () => { void act('state', { state: 'draft' }); } }] : []),
    ...(open && detail.autoMerge && caps.autoMerge ? [{ label: rt('autoMergeOff'), onSelect: () => { void act('autoMerge', { enable: false }); } }] : []),
    ...(data.workspace ? [{ label: guide.guide ? rt('rewriteGuide') : rt('writeGuide'), disabled: running, onSelect: () => { setTab('guide'); void act('guide'); } }] : []),
    { label: '', separator: true },
    ...(open && caps.close ? [{ label: rt('close'), danger: true, onSelect: () => { void confirmAsync({ title: rt('closeConfirm', { n: detail.number }), description: rt('closeBody'), confirmLabel: rt('close'), tone: 'danger' }).then(ok => { if (ok) void act('state', { state: 'close' }); }); } }] : []),
    ...(state === 'closed' && caps.reopen ? [{ label: rt('reopen'), onSelect: () => { void act('state', { state: 'reopen' }); } }] : []),
    ...(state === 'merged' && caps.revert ? [{ label: rt('revert'), danger: true, onSelect: () => { void confirmAsync({ title: rt('revertConfirm', { n: detail.number }), description: rt('revertBody'), confirmLabel: rt('revert'), tone: 'primary' }).then(ok => { if (ok) void act('revert').then(result => { const opened = result as { url?: string }; if (opened?.url) setNotice(`${rt('revertOpened')}: ${opened.url}`); }); }); } }] : []),
  ];
  const menu: MenuItem[] = rawMenu.filter((item, index, all) => !(item.separator && (index === 0 || all[index - 1]?.separator || index === all.length - 1)));
  return <div className="pr-review" data-testid="pr-review" data-state={state} style={{ '--pr-body-font': bodyFont } as CSSProperties}>
    <header className="pr-review-head">
      {onBack && <button type="button" className="pr-icon pr-back" onClick={onBack} aria-label={rt('back')} title={rt('back')}><ChevronLeft aria-hidden="true" /></button>}
      <div className="pr-review-title">
        <h2><span>{detail.title}</span> <span className="pr-dim">#{detail.number}</span></h2>
        <p className="pr-row-meta">
          <PullStateBadge state={state} draft={detail.draft} />
          {watching && open ? <span className="pr-tag">{rt('watching')}</span> : null}
          <span>{detail.repository.owner}/{detail.repository.name}</span>
          {detail.author && <span>{detail.author.login}</span>}
          <span className="pr-branches"><code>{detail.headRef}</code>→<code>{detail.baseRef}</code></span>
          <Ago value={detail.updatedAt} />
          <ChecksMark checks={detail.checks} /><DecisionMark decision={detail.reviewDecision} />
        </p>
      </div>
      <div className="pr-review-actions">
        <button type="button" className="pr-icon" onClick={() => { void load(false); if (filesWanted.current) void loadFiles(); }} disabled={loading} aria-label={rt('refresh')} title={rt('refresh')}><RefreshCw aria-hidden="true" className={loading ? 'request-spin' : undefined} /></button>
        {open && caps.submit.length > 0 && <button type="button" className="pr-button" onClick={() => setDialog('review')}><MessageSquareText aria-hidden="true" />{rt('reviewButton')}{pendingCount > 0 && <span className="pr-badge" aria-label={pendingCount === 1 ? rt('pendingOne') : rt('pendingComments', { n: pendingCount })}>{pendingCount}</span>}</button>}
        {open && (caps.merge || caps.autoMerge) && (detail.autoMerge
          ? <span className="pr-tag" title={rt('autoMergeArmed')}>{rt('autoMerge')}</span>
          : <button type="button" className="pr-button pr-merge" onClick={() => setDialog('merge')}><GitMerge aria-hidden="true" />{rt('merge')}</button>)}
        <MenuButton label={rt('more')} icon={<MoreHorizontal aria-hidden="true" />} items={menu} />
      </div>
    </header>
    {moved && <div className="pr-banner" role="status"><span>{rt('newCommits', { sha: shownHead.slice(0, 7) })}</span><button type="button" onClick={() => { void loadNew(); }}>{rt('loadNew')}</button></div>}
    {data.stack && <StackBar stack={data.stack} detail={detail} busy={busy} canRebase={!!data.workspace?.id}
      onOpen={layer => { if (onOpenPull) onOpenPull(layer.url); else window.open(layer.url, '_blank', 'noreferrer'); }}
      onAct={async (action, input) => { const result = await act(action, input, { files: true }); if (result) setNotice(rt('stackDone')); return result; }} />}
    {(actionError || notice) && <div className="pr-banner" data-tone={actionError ? 'error' : undefined}>{actionError ? <><span>{rt('failed')}</span><ErrorMark message={actionError} /></> : <span>{notice}</span>}</div>}
    {worktreeResult && (
      <div className="pr-worktree-result" role="status">
        <div className="pr-worktree-result-head">
          <strong>{worktreeResult.setupCompleted === false ? rt('setupFailed') : rt('setupComplete')}</strong>
          <button type="button" className="pr-icon" aria-label={rt('closeNotice')} title={rt('closeNotice')} onClick={() => setWorktreeResult(null)}><X aria-hidden="true" /></button>
        </div>
        <PathChip path={worktreeResult.path} />
        {worktreeResult.setupError ? <ErrorMark message={worktreeResult.setupError} /> : null}
        {worktreeResult.setupOutput?.length ? <pre className="pr-worktree-output">{worktreeResult.setupOutput.join('\n')}</pre> : null}
      </div>
    )}
    <HorizontalScrollStrip
      size="compact"
      className="pr-tabs-strip"
      trackClassName="pr-tabs"
      role="tablist"
      ariaLabel={rt('page')}
      watchDeps={[visibleTabs.length, detail.changedFiles, detail.commits.length, counts.failed, detail.threads.length]}
    >
      {visibleTabs.map((item, index) => {
        const Icon = TAB_ICON[item];
        const selected = tab === item;
        return (
          <button
            key={item}
            ref={node => { tabButtonRefs.current[item] = node; }}
            id={`${tabsId}-tab-${item}`}
            type="button"
            role="tab"
            aria-selected={selected}
            aria-controls={`${tabsId}-panel`}
            tabIndex={selected ? 0 : -1}
            title={rt(TAB_LABEL[item])}
            onClick={() => setTab(item)}
            onKeyDown={event => {
              let nextIndex: number | null = null;
              if (event.key === 'ArrowRight') nextIndex = (index + 1) % visibleTabs.length;
              else if (event.key === 'ArrowLeft') nextIndex = (index - 1 + visibleTabs.length) % visibleTabs.length;
              else if (event.key === 'Home') nextIndex = 0;
              else if (event.key === 'End') nextIndex = visibleTabs.length - 1;
              if (nextIndex !== null) {
                event.preventDefault();
                const nextTab = visibleTabs[nextIndex]!;
                tabButtonRefs.current[nextTab]?.focus();
                setTab(nextTab);
              }
            }}
          >
            <Icon aria-hidden="true" className="pr-tab-icon" />
            <span className="pr-tab-label">{rt(TAB_LABEL[item])}</span>
            {item === 'code' && detail.changedFiles ? <span className="pr-count">{detail.changedFiles}</span> : null}
            {item === 'commits' && detail.commits.length ? <span className="pr-count">{detail.commits.length}</span> : null}
            {item === 'checks' && counts.failed ? <span className="pr-count" data-tone="failed">{counts.failed}</span> : null}
            {item === 'conversation' && detail.threads.some(thread => !thread.resolved) ? <span className="pr-count">{detail.threads.filter(thread => !thread.resolved).length}</span> : null}
          </button>
        );
      })}
    </HorizontalScrollStrip>
    <div id={`${tabsId}-panel`} className="pr-tab-panel" role="tabpanel" aria-labelledby={`${tabsId}-tab-${tab}`}>
      {open && detail.mergeState && MERGE_STATE[detail.mergeState] && tab === 'conversation' && <p className="pr-merge-state" data-state={detail.mergeState}>{rt(MERGE_STATE[detail.mergeState]!)}{detail.checkRuns.length ? ` · ${rt('checksSummary', counts)}` : ''}</p>}
      {tab === 'conversation' && <ConversationTab data={data} act={act} busy={busy} onEdit={canEditDetails ? () => setDialog('edit') : undefined} />}
      {tab === 'code' && <CodeTab key={focusPath ?? ''} detail={detail} files={files} filesError={filesError} drafts={drafts} shownHead={shownHead} act={act} busy={busy} saveDraft={saveDraft} deleteDraft={deleteDraft} setViewed={setViewed} onAsk={openAsk} onRetry={() => { void loadFiles(); }} focusPath={focusPath} />}
      {tab === 'commits' && <CommitsTab detail={detail} />}
      {tab === 'checks' && <ChecksTab detail={detail} act={act} busy={busy} />}
      {tab === 'guide' && <GuideTab detail={detail} guide={guide} shownHead={shownHead} act={act} busy={busy} drafts={drafts} saveDraft={saveDraft} onAsk={openAsk} onOpenFile={path => { setFocusPath(path); setTab('code'); }} />}
    </div>
    {dialog === 'review' && open && <SubmitDialog drafts={drafts} events={caps.submit} head={shownHead} moved={moved} busy={busy} host={detail.repository.kind}
      onSummary={body => { void saveDraft({ kind: 'summary', body }); }} onDiscardAll={() => { void reviewAction<{ drafts: Draft[] }>(deviceId, 'draftDelete', url, { all: true }).then(result => setDrafts(result.drafts)); }}
      onLoadNew={() => { void loadNew(); }} onClose={() => setDialog(null)}
      onSubmit={async (event, body) => { const ok = await act('submit', { event, body, expectedHead: shownHead }); if (ok) setDialog(null); return !!ok; }} />}
    {dialog === 'merge' && open && <MergeDialog data={data} head={shownHead} moved={moved} busy={busy} deviceId={deviceId} onClose={() => setDialog(null)} onLoadNew={() => { void loadNew(); }}
      onMerge={async (input, auto) => { const ok = await act(auto ? 'autoMerge' : 'merge', { ...input, expectedHead: shownHead, enable: true }); if (ok) setDialog(null); }} />}
    {dialog === 'edit' && <EditDetailsDialog title={detail.title} body={detail.body} busy={busy} onClose={() => setDialog(null)}
      onSave={async (nextTitle, nextBody) => { const ok = await act('update', { title: nextTitle, body: nextBody }); if (ok) setDialog(null); }} />}
    {dialog === 'ask' && <AskDialog context={ask} data={data} onClose={() => setDialog(null)} onSend={(target, prompt) => {
      setDialog(null);
      const key = `${deviceId ?? 'local'}:${target}`;
      if (target !== 'new') { seedThreadDraft(key, prompt, false); navigate(threadHref(target, deviceId ?? undefined)); return; }
      // The question is the new thread's first prompt, in the new-thread window over this review.
      openNewThread({ deviceId, workspaceId: data.workspace?.id ?? null, title: `PR #${detail.number}`, prompt });
    }} />}
  </div>;
}

function SubmitDialog({ drafts, events, head, moved, busy, host, onSummary, onDiscardAll, onSubmit, onClose, onLoadNew }: {
  drafts: Draft[]; events: ReviewEvent[]; head: string; moved: boolean; busy: boolean; host: string;
  onSummary(body: string): void; onDiscardAll(): void; onSubmit(event: ReviewEvent, body: string): Promise<boolean>; onClose(): void; onLoadNew(): void;
}) {
  const saved = drafts.find(draft => draft.kind === 'summary')?.body ?? '';
  const [body, setBody] = useState(saved);
  const [event, setEvent] = useState<ReviewEvent>(events.includes('comment') ? 'comment' : events[0]!);
  const pending = drafts.filter(draft => draft.kind !== 'summary');
  const needsBody = event === 'requestChanges' && host === 'forgejo';
  const ready = event === 'approve' || !!body.trim() || (!needsBody && pending.length > 0);
  // The summary is a draft too: kept on the device while the window is closed.
  const persist = () => { if (body !== saved) onSummary(body); };
  return <FormDialog secondary title={rt('submitReview')} description={rt('reviewHead', { sha: head.slice(0, 7) })} onClose={() => { persist(); onClose(); }} busy={busy}>
    <form className="pr-review-form" onSubmit={eventObject => { eventObject.preventDefault(); persist(); void onSubmit(event, body); }}>
      <div className="product-segmented pr-events" role="radiogroup" aria-label={rt('reviewButton')}>
        {events.map(item => <button key={item} type="button" role="radio" className="product-segment" aria-checked={event === item} data-event={item} onClick={() => setEvent(item)}>{rt(EVENT_LABEL[item])}</button>)}
      </div>
      <label>{needsBody ? rt('summaryRequired') : rt('summaryOptional')}<textarea value={body} onChange={change => setBody(change.target.value)} onBlur={persist}
        onKeyDown={key => { if (matchesSendModKey(key) && key.key === 'Enter') key.currentTarget.form?.requestSubmit(); }} /></label>
      <p className="pr-dim pr-pending-line">{pending.length ? (pending.length === 1 ? rt('pendingOne') : rt('pendingComments', { n: pending.length })) : rt('noPending')}
        {pending.length > 0 && <button type="button" className="pr-link pr-danger" onClick={() => { void confirmAsync({ title: rt('discardConfirm', { n: pending.length }), description: rt('pendingNote'), confirmLabel: rt('discard'), tone: 'danger' }).then(ok => { if (ok) onDiscardAll(); }); }}>{rt('discardAll')}</button>}</p>
      {moved && <div className="pr-banner"><span>{rt('newCommits', { sha: head.slice(0, 7) })}</span><button type="button" onClick={onLoadNew}>{rt('loadNew')}</button></div>}
      <div className="form-dialog-actions"><button type="button" data-dialog-cancel onClick={() => { persist(); onClose(); }}>{rt('cancel')}</button><button type="submit" className="relay-button-primary" disabled={busy || !ready || (needsBody && !body.trim())}>{rt('submitReview')}</button></div>
    </form>
  </FormDialog>;
}

function MergeDialog({ data, head, moved, busy, deviceId, onClose, onMerge, onLoadNew }: {
  data: DetailResponse; head: string; moved: boolean; busy: boolean; deviceId?: string | null | undefined;
  onClose(): void; onMerge(input: { method: string; removeAgentCredits: boolean }, auto: boolean): Promise<void>; onLoadNew(): void;
}) {
  const { detail } = data;
  const [method, setMethod] = useState(detail.mergeMethods[0] ?? 'squash');
  const [strip, setStrip] = useState(data.removeAgentCredits);
  const [preview, setPreview] = useState<{ title: string; body: string } | null>(null);
  const [previewError, setPreviewError] = useState<string | null>(null);
  const canStrip = detail.capabilities.removeCredits && method !== 'rebase';
  const checksPassing = detail.checks === 'passed' || detail.checks === 'none';
  useEffect(() => {
    if (!strip || !canStrip) { setPreview(null); return; }
    let alive = true;
    setPreview(null); setPreviewError(null);
    void reviewAction<{ title: string; body: string }>(deviceId, 'mergeMessage', detail.url, { method }).then(value => { if (alive) setPreview(value); }).catch(caught => { if (alive) setPreviewError(message(caught)); });
    return () => { alive = false; };
  }, [strip, canStrip, method, deviceId, detail.url]);
  return <FormDialog secondary title={rt('mergeTitle', { n: detail.number })} description={rt('mergeHead', { sha: head.slice(0, 7) })} onClose={onClose} busy={busy}>
    <form className="pr-review-form" onSubmit={event => { event.preventDefault(); void onMerge({ method, removeAgentCredits: strip && canStrip }, false); }}>
      {detail.mergeMethods.length > 1 && <label>{rt('mergeMethod')}<Select value={method} onValueChange={setMethod} options={detail.mergeMethods.map(item => ({ value: item, label: rt(METHOD_LABEL[item] ?? 'mergeCommit') }))} /></label>}
      {detail.capabilities.removeCredits && <label className="pr-check"><input type="checkbox" checked={strip && canStrip} disabled={!canStrip} onChange={event => setStrip(event.target.checked)} />{rt('removeCredits')}</label>}
      <p className="pr-dim">{canStrip ? rt('removeCreditsHint') : detail.capabilities.removeCredits ? rt('removeCreditsRebase') : null}</p>
      {strip && canStrip && (preview ? <div className="pr-message-preview" aria-label={rt('mergeMessage')}><strong>{preview.title}</strong>{preview.body && <pre>{preview.body}</pre>}</div> : previewError ? <ErrorMark message={previewError} /> : <p className="pr-dim">{rt('loading')}</p>)}
      {detail.mergeState && MERGE_STATE[detail.mergeState] && <p className="pr-merge-state" data-state={detail.mergeState}>{rt(MERGE_STATE[detail.mergeState]!)}</p>}
      {moved && <div className="pr-banner"><span>{rt('newCommits', { sha: head.slice(0, 7) })}</span><button type="button" onClick={onLoadNew}>{rt('loadNew')}</button></div>}
      <div className="form-dialog-actions">
        <button type="button" data-dialog-cancel onClick={onClose}>{rt('cancel')}</button>
        {detail.capabilities.autoMerge && !checksPassing && <button type="button" disabled={busy || moved} onClick={() => { void onMerge({ method, removeAgentCredits: strip && canStrip }, true); }}>{rt('autoMergeOn')}</button>}
        {detail.capabilities.merge && <button type="submit" className="ui-action-danger pr-dialog-danger" disabled={busy || moved || detail.mergeable === false}>{rt('merge')}</button>}
      </div>
    </form>
  </FormDialog>;
}

function AskDialog({ context, data, onClose, onSend }: { context: string; data: DetailResponse; onClose(): void; onSend(target: string, prompt: string): void }) {
  const [question, setQuestion] = useState(context.includes('\n\n') ? context.slice(context.lastIndexOf('\n\n') + 2) : '');
  const [target, setTarget] = useState(data.linkedThreads[0]?.id ?? 'new');
  const quoted = context.includes('\n\n') ? context.slice(0, context.lastIndexOf('\n\n')) : context;
  const prompt = `${data.detail.url}\n${quoted}\n\n${question}`.trim();
  return <FormDialog secondary title={rt('askTitle')} onClose={onClose}>
    <form className="pr-review-form" onSubmit={event => { event.preventDefault(); onSend(target, prompt); }}>
      {quoted && <pre className="pr-ask-context">{quoted}</pre>}
      <label>{rt('askQuestion')}<textarea autoFocus value={question} onChange={event => setQuestion(event.target.value)} /></label>
      <label>{rt('askTarget')}<Select value={target} onValueChange={setTarget} options={[...data.linkedThreads.map(thread => ({ value: thread.id, label: thread.title })), ...(data.workspace?.id ? [{ value: 'new', label: rt('askNew') }] : [])]} /></label>
      <div className="form-dialog-actions"><button type="button" data-dialog-cancel onClick={onClose}>{rt('cancel')}</button><button type="submit" className="relay-button-primary" disabled={!question.trim() || (target === 'new' && !data.workspace?.id)}>{rt('askSend')}</button></div>
    </form>
  </FormDialog>;
}

function EditDetailsDialog({ title: initialTitle, body: initialBody, busy, onClose, onSave }: {
  title: string; body: string; busy: boolean; onClose(): void; onSave(title: string, body: string): Promise<void>;
}) {
  const [title, setTitle] = useState(initialTitle);
  const [body, setBody] = useState(initialBody);
  return (
    <FormDialog secondary title={rt('editDetailsTitle')} onClose={onClose} busy={busy}>
      <form className="pr-review-form" onSubmit={event => { event.preventDefault(); if (title.trim()) void onSave(title.trim(), body); }}>
        <label>
          {rt('prTitle')}
          <input required value={title} autoFocus onChange={event => setTitle(event.target.value)} />
        </label>
        <label>
          {rt('prBody')}
          <textarea
            value={body}
            rows={8}
            onChange={event => setBody(event.target.value)}
            onKeyDown={event => {
              if (matchesSendModKey(event) && event.key === 'Enter' && title.trim() && !busy) {
                event.preventDefault();
                event.currentTarget.form?.requestSubmit();
              }
            }}
          />
        </label>
        <div className="form-dialog-actions">
          <button type="button" data-dialog-cancel onClick={onClose}>{rt('cancel')}</button>
          <button type="submit" className="relay-button-primary" disabled={busy || !title.trim()}>{rt('save')}</button>
        </div>
      </form>
    </FormDialog>
  );
}
