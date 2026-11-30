import { PullRequestsPanel } from './git/pr/PullRequestsPanel';
import { useCallback, useEffect, useState } from 'react';
import { useLocation, useNavigate } from 'react-router-dom';
import { AppWindow, Box, Code2, GitBranch } from 'lucide-react';
import type { WebPanelContribution, WorkbenchInspector, WorkbenchToolPanel } from '@pockymoe/thread-ui';
import { StatusMark } from '@pockymoe/thread-ui';
import { useI18n } from '@pockymoe/thread-ui/i18n';
import type { ThreadDto } from '@pockymoe/shared';
import { environmentText as et } from '../lib/environmentI18n';
import { ThreadGitPanel } from './git/ThreadGitPanel';
import { ThreadIsolationPanel, isolationMenuLabel, useIsolationAttention } from './environments/ThreadIsolationPanel';
import { requestMark } from './environments/ui';
import { WebPanelView } from './WebPanelView';
import { webPanelView } from './webPanels';
import './thread-inspector.css';

export type InspectorView = 'git' | 'isolation' | `panel:${string}`;
// Only which inspector was open is remembered (per browser), never its content.
const STORAGE_KEY = 'pockymoe.workbench.inspector';
const readView = (): InspectorView | null => {
  try { const value = localStorage.getItem(STORAGE_KEY); return value === 'git' || value === 'isolation' ? value : null; } catch { return null; }
};

/**
 * The workbench's right dock for Git and isolation. Left stays navigation (rail
 * and thread list), the center the conversation; this dock inspects the open
 * thread beside it without covering it. The rail toggles each view, Files shares
 * the dock (opening one closes the other) and on a phone the dock is a full
 * view that Back closes (docs/ui-principles.md §4).
 */
export function useThreadInspector({ thread, deviceId, canManage, gitAvailable, isolationAvailable, webPanels = [], filesOpen, closeFiles, onReviewQuote, onAskAgent, onOpenFile }: {
  thread: Pick<ThreadDto, 'id' | 'title' | 'status' | 'agentId' | 'provider' | 'providerSessionId' | 'updatedAt' | 'parentThreadId'> | null | undefined;
  deviceId: string | null | undefined;
  onAskAgent?: ((prompt: string) => void) | undefined;
  onReviewQuote?: ((quote: import('@pockymoe/thread-ui').PromptQuote) => boolean) | undefined;
  onOpenFile?: ((path: string) => void) | undefined;
  canManage: boolean;
  gitAvailable: boolean;
  isolationAvailable: boolean;
  /** Plugin web panels this reader may open here (`visibleWebPanels`). */
  webPanels?: WebPanelContribution[];
  filesOpen: boolean;
  /** False when closing Files was refused (unsaved documents in another workspace). */
  closeFiles(): boolean | void;
}): { toolPanels: WorkbenchToolPanel[]; inspector: WorkbenchInspector | null; openTurn(id: string): void } {
  useI18n();
  const navigate = useNavigate();
  const [turnId, setTurnId] = useState<string>();
  // `?pr=URL` (from the Pull requests page's "Open beside thread") opens the
  // Git dock on that PR's review once; the URL keeps no other dock state.
  const pullRequest = new URLSearchParams(useLocation().search).get('pr') ?? undefined;
  const [view, setViewState] = useState<InspectorView | null>(() => pullRequest ? 'git' : readView());
  const setView = useCallback((next: InspectorView | null) => {
    setViewState(next);
    // A web panel is not reopened by a reload: opening one starts its service.
    if (next?.startsWith('panel:')) return;
    try { if (next) localStorage.setItem(STORAGE_KEY, next); else localStorage.removeItem(STORAGE_KEY); } catch { /* Optional preference. */ }
  }, []);
  // Files and the inspectors share the dock: Files opening closes an inspector,
  // and forgets it, so a reload does not bring back the view Files replaced.
  useEffect(() => { if (filesOpen) setView(null); }, [filesOpen, setView]);
  useEffect(() => { if (pullRequest) setViewState('git'); }, [pullRequest]);
  const panel = webPanels.find(entry => webPanelView(entry) === view);
  const shown: InspectorView | null = view === 'git' && gitAvailable ? 'git' : view === 'isolation' && isolationAvailable ? 'isolation' : panel ? webPanelView(panel) : null;
  const attention = useIsolationAttention(isolationAvailable ? thread?.id : undefined, thread?.status, deviceId, shown === 'isolation');
  const toggle = (next: InspectorView) => {
    if (shown === next) { setView(null); return; }
    // Files stays open when the reader keeps unsaved documents: then nothing switches.
    if (filesOpen && closeFiles() === false) return;
    setView(next);
  };
  const isolationLabel = isolationMenuLabel(attention);
  const toolPanels: WorkbenchToolPanel[] = [
    ...(gitAvailable ? [{ id: 'git', label: 'Git', icon: <GitBranch data-icon="git" />, active: shown === 'git', onToggle: () => toggle('git') }] : []),
    ...(isolationAvailable ? [{ id: 'isolation', label: isolationLabel, active: shown === 'isolation', onToggle: () => toggle('isolation'),
      attention: attention ? requestMark(attention.state) : undefined,
      icon: <IsolationIcon attention={attention ? requestMark(attention.state) : undefined} /> }] : []),
    ...webPanels.map(entry => ({ id: webPanelView(entry), label: entry.label, active: shown === webPanelView(entry),
      onToggle: () => toggle(webPanelView(entry)),
      icon: entry.icon === 'code' ? <Code2 data-icon="web-panel" aria-hidden="true" /> : <AppWindow data-icon="web-panel" aria-hidden="true" /> })),
  ];
  const scope = `${deviceId ?? 'local'}:${thread?.id ?? ''}`;
  const inspector: WorkbenchInspector | null = shown && thread ? {
    id: shown,
    title: shown === 'git' ? 'Git' : panel && shown === webPanelView(panel) ? panel.label : et('title'),
    subtitle: thread.title,
    actions: gitAvailable && isolationAvailable && (shown === 'git' || shown === 'isolation') ? <InspectorSwitch value={shown} onChange={setView} isolationLabel={isolationLabel} attention={attention ? requestMark(attention.state) : undefined} /> : undefined,
    // Keyed by device and thread: switching threads never shows the previous
    // thread's diff, request or decision target.
    content: shown === 'git'
      ? <ThreadGitPanel key={`git:${scope}:${turnId ?? ''}:${pullRequest ?? ''}`} initialTurnId={turnId} initialPullRequest={pullRequest} canWrite={canManage} running={thread.status === 'running' || thread.status === 'recovering'} onReviewQuote={onReviewQuote} onAskAgent={onAskAgent} onOpenFile={onOpenFile} onOpenThread={targetId => navigate(deviceId ? `/devices/${encodeURIComponent(deviceId)}/threads/${encodeURIComponent(targetId)}` : `/threads/${encodeURIComponent(targetId)}`)} threadId={thread.id} deviceId={deviceId} refreshKey={thread.updatedAt} renderPullRequests={canManage ? props => <PullRequestsPanel {...props} deviceId={deviceId} /> : undefined} />
      : shown === 'isolation' || !panel || !deviceId
        ? <ThreadIsolationPanel key={`isolation:${scope}`} thread={thread} deviceId={deviceId} canManage={canManage} />
        : <WebPanelView key={`${shown}:${scope}`} deviceId={deviceId} threadId={thread.id} panel={panel} />,
    onClose: () => setView(null),
  } : null;
  return { toolPanels, inspector, openTurn: (id: string) => { if (filesOpen && closeFiles() === false) return; setTurnId(id); setView('git'); } };
}

/** The isolation entry's icon. A request that needs a look carries the thread
    status mark itself (waiting bubble, running ring, failed diamond), so it is
    told apart by shape in every theme (docs/ui-principles.md §6). */
function IsolationIcon({ attention }: { attention: string | undefined }) {
  return <span className="inspector-rail-icon" data-attention={attention}>
    <Box data-icon="isolation" aria-hidden="true" />
    {attention ? <span className="inspector-attention-mark" aria-hidden="true"><StatusMark status={attention} /></span> : null}
  </span>;
}

/** Switch the dock between Git and isolation without leaving it. */
function InspectorSwitch({ value, onChange, isolationLabel, attention }: { value: 'git' | 'isolation'; onChange(view: InspectorView): void; isolationLabel: string; attention: string | undefined }) {
  return <div className="inspector-switch" role="group" aria-label={et('inspectorViews')}>
    <button type="button" aria-pressed={value === 'git'} aria-label="Git" title="Git" onClick={() => onChange('git')}><GitBranch aria-hidden="true" /></button>
    <button type="button" aria-pressed={value === 'isolation'} aria-label={isolationLabel} title={isolationLabel} onClick={() => onChange('isolation')}>
      <IsolationIcon attention={attention} />
    </button>
  </div>;
}
