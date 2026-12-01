import { PullRequestsPanel } from './git/pr/PullRequestsPanel';
import { useCallback, useEffect, useRef, useState, type ReactNode } from 'react';
import { useLocation, useNavigate } from 'react-router-dom';
import { AppWindow, Box, CalendarClock, Code2, GitBranch, PanelRight, RotateCw } from 'lucide-react';
import type { WebPanelContribution, WorkbenchInspector, WorkbenchToolPanel } from '@pockymoe/thread-ui';
import { StatusMark } from '@pockymoe/thread-ui';
import { translate, useI18n } from '@pockymoe/thread-ui/i18n';
import type { ThreadDto } from '@pockymoe/shared';
import { environmentText as et } from '../lib/environmentI18n';
import { useSchedulesAttention } from '../lib/schedules/data';
import { SchedulesContent } from '../pages/SchedulesPage';
import { DshConsoleEmbed } from './DshConsoleEmbed';
import type { DshConsoleTarget } from './DshHarnessPanel';
import { ThreadGitPanel } from './git/ThreadGitPanel';
import { ThreadIsolationPanel, isolationMenuLabel, useIsolationAttention } from './environments/ThreadIsolationPanel';
import { requestMark } from './environments/ui';
import { WebPanelView } from './WebPanelView';
import { webPanelView } from './webPanels';
import './thread-inspector.css';

export type DockBuiltInView = 'git' | 'isolation' | 'schedules';
export type InspectorView = DockBuiltInView | 'dsh-console' | `panel:${string}`;

// Open state and last-used built-in view are stored separately (per browser):
// closing the dock clears open state so reload does not reopen it, while
// retaining the last-used built-in view so pressing the single rail entry
// returns to where the reader left off (default: Git).
const STORAGE_KEY = 'pockymoe.workbench.inspector';
const LAST_VIEW_KEY = 'pockymoe.workbench.inspector.last';

const isBuiltInView = (value: string | null | undefined): value is DockBuiltInView =>
  value === 'git' || value === 'isolation' || value === 'schedules';

const readOpenView = (): DockBuiltInView | null => {
  try {
    const value = localStorage.getItem(STORAGE_KEY);
    return isBuiltInView(value) ? value : null;
  } catch {
    return null;
  }
};

const readLastView = (): DockBuiltInView => {
  try {
    const value = localStorage.getItem(LAST_VIEW_KEY);
    if (isBuiltInView(value)) return value;
    const open = localStorage.getItem(STORAGE_KEY);
    return isBuiltInView(open) ? open : 'git';
  } catch {
    return 'git';
  }
};

const attentionRank = (status: string | undefined) =>
  status === 'failed' ? 3 : status === 'waiting' ? 2 : status === 'running' ? 1 : 0;

/**
 * The workbench's right dock for Git, isolated environments, schedules and
 * plugin web panels. Left stays navigation (rail and thread list), the center
 * the conversation; this dock inspects the open thread beside it without
 * covering it. A single rail entry toggles the built-in views (reopening the
 * last-used view, defaulting to Git), the dock header switches between them,
 * Files shares the dock (opening one closes the other) and on a phone the dock
 * is a full view that Back closes (docs/ui-principles.md §4).
 */
export function useThreadInspector({
  thread,
  deviceId,
  deviceOffline = false,
  deviceLabel,
  canManage,
  gitAvailable,
  isolationAvailable,
  schedulesAvailable = canManage,
  dshConsoleAvailable = false,
  openDshConsoleAction,
  dshConsoleExternalUrl,
  webPanels = [],
  filesOpen,
  closeFiles,
  onReviewQuote,
  onAskAgent,
  onOpenFile,
}: {
  thread: Pick<ThreadDto, 'id' | 'title' | 'status' | 'agentId' | 'provider' | 'providerSessionId' | 'updatedAt' | 'parentThreadId'> | null | undefined;
  deviceId: string | null | undefined;
  deviceOffline?: boolean | undefined;
  deviceLabel?: string | undefined;
  onAskAgent?: ((prompt: string) => void) | undefined;
  onReviewQuote?: ((quote: import('@pockymoe/thread-ui').PromptQuote) => boolean) | undefined;
  onOpenFile?: ((path: string) => void) | undefined;
  canManage: boolean;
  gitAvailable: boolean;
  isolationAvailable: boolean;
  schedulesAvailable?: boolean;
  /** Owner-only DeepSeek Harness embedded console in the thread dock (desktop & phone). */
  dshConsoleAvailable?: boolean;
  openDshConsoleAction?: (() => Promise<DshConsoleTarget>) | undefined;
  dshConsoleExternalUrl?: ((target: DshConsoleTarget) => Promise<string>) | undefined;
  /** Plugin web panels this reader may open here (`visibleWebPanels`). */
  webPanels?: WebPanelContribution[];
  filesOpen: boolean;
  /** False when closing Files was refused (unsaved documents in another workspace). */
  closeFiles(): boolean | void;
}): {
  toolPanels: WorkbenchToolPanel[];
  inspector: WorkbenchInspector | null;
  openTurn(id: string): void;
  openDshConsole(): void;
} {
  useI18n();
  const navigate = useNavigate();
  const [turnId, setTurnId] = useState<string>();
  const [dshConsoleReload, setDshConsoleReload] = useState(0);
  // `?pr=URL` (from the Pull requests page's "Open beside thread") opens the
  // Git dock on that PR's review once; the URL keeps no other dock state.
  const pullRequest = new URLSearchParams(useLocation().search).get('pr') ?? undefined;
  const [view, setViewState] = useState<InspectorView | null>(() => pullRequest ? 'git' : readOpenView());
  const [lastView, setLastView] = useState<DockBuiltInView>(() => pullRequest ? 'git' : readLastView());

  const setView = useCallback((next: InspectorView | null) => {
    setViewState(next);
    // A web panel or DSH console is not reopened by a reload: opening one starts its service.
    if (next === 'dsh-console' || next?.startsWith('panel:')) return;
    if (isBuiltInView(next)) {
      setLastView(next);
      try {
        localStorage.setItem(STORAGE_KEY, next);
        localStorage.setItem(LAST_VIEW_KEY, next);
      } catch {
        /* Optional preference. */
      }
      return;
    }
    try {
      localStorage.removeItem(STORAGE_KEY);
    } catch {
      /* Optional preference. */
    }
  }, []);

  // Files and the inspectors share the dock: Files opening closes an inspector,
  // and forgets open state, so a reload does not bring back the view Files replaced.
  useEffect(() => { if (filesOpen) setView(null); }, [filesOpen, setView]);
  useEffect(() => {
    if (pullRequest) {
      setViewState('git');
      setLastView('git');
    }
  }, [pullRequest]);

  const builtInViews: DockBuiltInView[] = [
    ...(gitAvailable ? (['git'] as const) : []),
    ...(isolationAvailable ? (['isolation'] as const) : []),
    ...(schedulesAvailable ? (['schedules'] as const) : []),
  ];

  const panel = webPanels.find(entry => webPanelView(entry) === view);
  const shown: InspectorView | null =
    view === 'git' && gitAvailable ? 'git'
      : view === 'isolation' && isolationAvailable ? 'isolation'
        : view === 'schedules' && schedulesAvailable ? 'schedules'
          : view === 'dsh-console' && dshConsoleAvailable && openDshConsoleAction ? 'dsh-console'
            : panel ? webPanelView(panel) : null;
  const shownBuiltIn = isBuiltInView(shown) ? shown : null;

  const isolationAttention = useIsolationAttention(
    isolationAvailable ? thread?.id : undefined,
    thread?.status,
    deviceId,
    shown === 'isolation',
  );
  const isolationMark = isolationAttention ? requestMark(isolationAttention.state) : undefined;
  const schedulesAttention = useSchedulesAttention(
    schedulesAvailable ? thread?.id : undefined,
    deviceId,
    schedulesAvailable,
    shown === 'schedules',
  );

  const combinedAttention = attentionRank(isolationMark) >= attentionRank(schedulesAttention?.status)
    ? isolationMark
    : schedulesAttention?.status;

  const toggleBuiltInDock = () => {
    if (shownBuiltIn) { setView(null); return; }
    // Files stays open when the reader keeps unsaved documents: then nothing switches.
    if (filesOpen && closeFiles() === false) return;
    const target = builtInViews.includes(lastView) ? lastView : builtInViews[0];
    if (target) setView(target);
  };

  const toggleWebPanel = (next: `panel:${string}`) => {
    if (shown === next) { setView(null); return; }
    if (filesOpen && closeFiles() === false) return;
    setView(next);
  };

  const isolationLabel = isolationMenuLabel(isolationAttention);
  const schedulesLabel = schedulesAttention ? schedulesAttention.label : translate('schedules.title');

  const viewSummary = builtInViews
    .map(item => (item === 'git' ? 'Git' : item === 'isolation' ? et('shortTitle') : translate('schedules.title')))
    .join(' · ');
  const attentionReasons = [
    isolationAttention ? isolationLabel : null,
    schedulesAttention ? schedulesAttention.label : null,
  ].filter(Boolean).join(' · ');
  const dockShortLabel = translate('workbench.threadDock');
  const dockLabel = attentionReasons
    ? translate('workbench.threadDockAttention', { reason: attentionReasons })
    : dockShortLabel;
  const dockTooltip = attentionReasons
    ? `${translate('workbench.threadDockWithViews', { views: viewSummary })} · ${attentionReasons}`
    : translate('workbench.threadDockWithViews', { views: viewSummary });

  const toolPanels: WorkbenchToolPanel[] = [
    ...(builtInViews.length > 0 ? [{
      id: 'thread-dock',
      label: dockLabel,
      shortLabel: dockShortLabel,
      tooltip: dockTooltip,
      active: Boolean(shownBuiltIn),
      attention: combinedAttention,
      icon: <DockRailIcon attention={combinedAttention} />,
      onToggle: toggleBuiltInDock,
    }] : []),
    ...webPanels.map(entry => ({
      id: webPanelView(entry),
      label: entry.label,
      active: shown === webPanelView(entry),
      onToggle: () => toggleWebPanel(webPanelView(entry)),
      icon: entry.icon === 'code'
        ? <Code2 data-icon="web-panel" aria-hidden="true" />
        : <AppWindow data-icon="web-panel" aria-hidden="true" />,
    })),
  ];

  const switchItems: InspectorSwitchItem[] = builtInViews.map(id => {
    if (id === 'git') {
      return { id, label: 'Git', ariaLabel: 'Git', title: 'Git', icon: <GitBranch aria-hidden="true" /> };
    }
    if (id === 'isolation') {
      return {
        id,
        label: et('shortTitle'),
        ariaLabel: isolationLabel,
        title: isolationLabel,
        icon: <Box aria-hidden="true" />,
        attention: isolationMark,
      };
    }
    return {
      id,
      label: translate('schedules.title'),
      ariaLabel: schedulesLabel,
      title: schedulesLabel,
      icon: <CalendarClock aria-hidden="true" />,
      attention: schedulesAttention?.status,
    };
  });

  const scope = `${deviceId ?? 'local'}:${thread?.id ?? ''}`;
  const inspector: WorkbenchInspector | null = shown && thread ? {
    id: shown,
    title: shown === 'git'
      ? 'Git'
      : shown === 'isolation'
        ? et('title')
        : shown === 'schedules'
          ? translate('schedules.title')
          : shown === 'dsh-console'
            ? translate('settings.dshConsoleTitle')
            : (panel && shown === webPanelView(panel) ? panel.label : et('title')),
    subtitle: thread.title,
    compactHeader: Boolean(shownBuiltIn && switchItems.length > 1),
    actions: shownBuiltIn && switchItems.length > 1
      ? <InspectorSwitch items={switchItems} value={shownBuiltIn} onChange={setView} />
      : shown === 'dsh-console'
        ? (
          <button
            type="button"
            className="dsh-console-icon-btn"
            aria-label={translate('settings.dshConsoleReload')}
            title={translate('settings.dshConsoleReload')}
            onClick={() => setDshConsoleReload((value) => value + 1)}
          >
            <RotateCw size={14} aria-hidden="true" />
          </button>
        )
        : undefined,
    // Keyed by device and thread: switching threads never shows the previous
    // thread's diff, request, schedules scope or decision target.
    content: shown === 'git'
      ? <ThreadGitPanel key={`git:${scope}:${turnId ?? ''}:${pullRequest ?? ''}`} initialTurnId={turnId} initialPullRequest={pullRequest} canWrite={canManage} running={thread.status === 'running' || thread.status === 'recovering'} onReviewQuote={onReviewQuote} onViewThread={() => setView(null)} onAskAgent={onAskAgent} onOpenFile={onOpenFile} onOpenThread={targetId => navigate(deviceId ? `/devices/${encodeURIComponent(deviceId)}/threads/${encodeURIComponent(targetId)}` : `/threads/${encodeURIComponent(targetId)}`)} threadId={thread.id} deviceId={deviceId} deviceOffline={deviceOffline} deviceLabel={deviceLabel} refreshKey={thread.updatedAt} renderPullRequests={canManage ? props => <PullRequestsPanel {...props} deviceId={deviceId} /> : undefined} />
      : shown === 'schedules'
        ? <SchedulesContent key={`schedules:${scope}`} dock contextDeviceId={deviceId} contextThreadId={thread.id} />
        : shown === 'dsh-console' && openDshConsoleAction
          ? (
            <DshConsoleEmbed
              key={`dsh-console:${scope}`}
              openConsole={openDshConsoleAction}
              deviceId={deviceId}
              title={translate('settings.dshConsoleTitle')}
              resolveExternalUrl={dshConsoleExternalUrl}
              reloadToken={dshConsoleReload}
            />
          )
          : shown === 'isolation' || !panel || !deviceId
            ? <ThreadIsolationPanel key={`isolation:${scope}`} thread={thread} deviceId={deviceId} canManage={canManage} />
            : <WebPanelView key={`${shown}:${scope}`} deviceId={deviceId} threadId={thread.id} panel={panel} />,
    onClose: () => setView(null),
  } : null;

  return {
    toolPanels,
    inspector,
    openTurn: (id: string) => {
      if (filesOpen && closeFiles() === false) return;
      setTurnId(id);
      setView('git');
    },
    openDshConsole: () => {
      if (!dshConsoleAvailable || !openDshConsoleAction) return;
      if (filesOpen && closeFiles() === false) return;
      setView('dsh-console');
    },
  };
}

/** Single rail entry icon for the right thread dock (Git, isolated environments,
    schedules). Any view needing attention shows the highest-priority thread
    status mark itself (failed diamond, waiting bubble, running ring; UI §6). */
function DockRailIcon({ attention }: { attention: string | undefined }) {
  return (
    <span className="inspector-rail-icon" data-attention={attention}>
      <PanelRight data-icon="thread-dock" aria-hidden="true" />
      {attention ? <span className="inspector-attention-mark" aria-hidden="true"><StatusMark status={attention} /></span> : null}
    </span>
  );
}

interface InspectorSwitchItem {
  id: DockBuiltInView;
  label: string;
  ariaLabel: string;
  title: string;
  icon: ReactNode;
  attention?: string | undefined;
}

/** Three-way view switch inside the dock header: icons and names, tooltips,
    `aria-pressed`, per-view attention marks, and arrow/Home/End navigation. */
function InspectorSwitch({
  items,
  value,
  onChange,
}: {
  items: InspectorSwitchItem[];
  value: DockBuiltInView;
  onChange(view: DockBuiltInView): void;
}) {
  const buttonRefs = useRef<Array<HTMLButtonElement | null>>([]);
  const onKeyDown = (event: React.KeyboardEvent<HTMLDivElement>) => {
    const activeIndex = items.findIndex((_, index) => buttonRefs.current[index] === document.activeElement);
    const currentIndex = activeIndex >= 0 ? activeIndex : items.findIndex(item => item.id === value);
    if (currentIndex < 0) return;
    let nextIndex = -1;
    if (event.key === 'ArrowRight' || event.key === 'ArrowDown') {
      nextIndex = (currentIndex + 1) % items.length;
    } else if (event.key === 'ArrowLeft' || event.key === 'ArrowUp') {
      nextIndex = (currentIndex - 1 + items.length) % items.length;
    } else if (event.key === 'Home') {
      nextIndex = 0;
    } else if (event.key === 'End') {
      nextIndex = items.length - 1;
    }
    if (nextIndex < 0) return;
    event.preventDefault();
    const target = items[nextIndex]!;
    buttonRefs.current[nextIndex]?.focus();
    onChange(target.id);
  };

  return (
    <div
      className="inspector-switch"
      role="group"
      aria-label={et('inspectorViews')}
      data-testid="inspector-switch"
      onKeyDown={onKeyDown}
    >
      {items.map((item, index) => (
        <button
          key={item.id}
          ref={node => { buttonRefs.current[index] = node; }}
          type="button"
          data-dock-view={item.id}
          data-attention={item.attention}
          aria-pressed={value === item.id}
          aria-label={item.ariaLabel}
          title={item.title}
          onClick={() => onChange(item.id)}
        >
          <span className="inspector-switch-icon" aria-hidden="true">
            {item.icon}
          </span>
          <span className="inspector-switch-label">{item.label}</span>
          {item.attention ? (
            <span className="inspector-switch-attention" aria-hidden="true">
              <StatusMark status={item.attention} />
            </span>
          ) : null}
        </button>
      ))}
    </div>
  );
}
