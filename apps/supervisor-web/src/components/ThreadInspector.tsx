import { lazy, Suspense, useCallback, useEffect, useRef, useState, type ReactNode } from 'react';
import { useLocation, useNavigate } from 'react-router-dom';
import { AppWindow, CalendarClock, Code2, Eye, FolderOpen, Frame, GitBranch, Globe, Network, PanelRight, RotateCw } from 'lucide-react';
import type { WebPanelContribution, WorkbenchInspector, WorkbenchToolPanel } from '@pockymoe/thread-ui';
import { QuoteScopeContext, StatusMark } from '@pockymoe/thread-ui';
import { translate, useI18n } from '@pockymoe/thread-ui/i18n';
import type { ThreadDto } from '@pockymoe/shared';
import { environmentText as et } from '../lib/environmentI18n';
import { threadFileLabel } from '../lib/threadFilesI18n';
import { preferencesText } from '../lib/preferencesI18n';
import { usePortMappingCount } from '../lib/portMappingCount';
import { PortMappingsControl } from './PortMappingsControl';
import { SitePreview, type SitePreviewControls } from './SitePreview';
import { useSchedulesAttention } from '../lib/schedules/data';
import { DshConsoleEmbed } from './DshConsoleEmbed';
import type { DshConsoleTarget } from './DshHarnessPanel';
import { WebPanelView } from './WebPanelView';
import { webPanelView } from './webPanels';
import './thread-inspector.css';

const ThreadGitPanel = lazy(() => import('./git/ThreadGitPanel').then(module => ({ default: module.ThreadGitPanel })));
const SchedulesContent = lazy(() => import('../pages/SchedulesPage').then(module => ({ default: module.SchedulesContent })));
const PullRequestsPanel = lazy(() => import('./git/pr/PullRequestsPanel').then(module => ({ default: module.PullRequestsPanel })));

export type DockBuiltInView = 'git' | 'schedules' | 'web' | 'ports';
/** The views behind the shared rail entry; Ports has an entry of its own. */
type SharedView = Exclude<DockBuiltInView, 'ports'>;
export type FileView = 'files' | 'preview' | 'canvas';
export type InspectorView = DockBuiltInView | 'dsh-console' | `panel:${string}`;

// Open state and last-used built-in view are stored separately (per browser):
// closing the dock clears open state so reload does not reopen it, while
// retaining the last-used built-in view so pressing the single rail entry
// returns to where the reader left off (default: Git).
const STORAGE_KEY = 'pockymoe.workbench.inspector';
const LAST_VIEW_KEY = 'pockymoe.workbench.inspector.last';

const isSharedView = (value: string | null | undefined): value is SharedView =>
  value === 'git' || value === 'schedules' || value === 'web';
const isBuiltInView = (value: string | null | undefined): value is DockBuiltInView =>
  value === 'ports' || isSharedView(value);

const readOpenView = (): DockBuiltInView | null => {
  try {
    const value = localStorage.getItem(STORAGE_KEY);
    return isBuiltInView(value) ? value : null;
  } catch {
    return null;
  }
};

const readLastView = (): SharedView => {
  try {
    const value = localStorage.getItem(LAST_VIEW_KEY);
    if (isSharedView(value)) return value;
    const open = localStorage.getItem(STORAGE_KEY);
    return isSharedView(open) ? open : 'git';
  } catch {
    return 'git';
  }
};

/**
 * The workbench's right dock for Git, schedules and
 * plugin web panels. Left stays navigation (rail and thread list), the center
 * the conversation; this dock inspects the open thread beside it without
 * covering it. A single rail entry toggles the built-in views (reopening the
 * last-used view, defaulting to Git); Ports has its own entry, which counts the
 * device's mapped ports. The dock header switches between all of them,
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
  schedulesAvailable = canManage,
  dshConsoleAvailable = false,
  openDshConsoleAction,
  dshConsoleExternalUrl,
  webPanels = [],
  filesOpen,
  fileDock,
  webPreview,
  closeFiles,
  onReviewQuote,
  quoteScope,
  onAskAgent,
  onOpenFile,
}: {
  thread: Pick<ThreadDto, 'id' | 'title' | 'status' | 'agentId' | 'provider' | 'providerSessionId' | 'updatedAt' | 'parentThreadId'> | null | undefined;
  deviceId: string | null | undefined;
  deviceOffline?: boolean | undefined;
  deviceLabel?: string | undefined;
  onAskAgent?: ((prompt: string) => void) | undefined;
  onReviewQuote?: ((quote: import('@pockymoe/thread-ui').PromptQuote, options?: import('@pockymoe/thread-ui').InsertQuoteOptions) => boolean) | undefined;
  /** The conversation's quoting: comments waiting in its composer show in the diffs. */
  quoteScope?: import('@pockymoe/thread-ui').QuoteScope | null | undefined;
  onOpenFile?: ((path: string) => void) | undefined;
  canManage: boolean;
  gitAvailable: boolean;
  schedulesAvailable?: boolean;
  /** Owner-only DeepSeek Harness embedded console in the thread dock (desktop & phone). */
  dshConsoleAvailable?: boolean;
  openDshConsoleAction?: (() => Promise<DshConsoleTarget>) | undefined;
  dshConsoleExternalUrl?: ((target: DshConsoleTarget) => Promise<string>) | undefined;
  /** Plugin web panels this reader may open here (`visibleWebPanels`). */
  webPanels?: WebPanelContribution[];
  filesOpen: boolean;
  fileDock?: { view: FileView; open(view: FileView): void } | undefined;
  webPreview?: SitePreviewControls | undefined;
  /** False when closing Files was refused (unsaved documents in another workspace). */
  closeFiles(): boolean | void;
}): {
  toolPanels: WorkbenchToolPanel[];
  inspector: WorkbenchInspector | null;
  filesHeaderActions: ReactNode;
  /** With a path (empty: none in particular) the view goes to what it names. */
  openDock(view: DockBuiltInView, path?: string, at?: { line: number; side: 'old' | 'new' }): void;
  openDshConsole(): void;
} {
  const { locale } = useI18n();
  const label = threadFileLabel(locale);
  const navigate = useNavigate();
  const [dshConsoleReload, setDshConsoleReload] = useState(0);
  // `?pr=URL` (from a PR review's "Open beside thread") opens the
  // Git dock on that PR's review once; the URL keeps no other dock state.
  const pullRequest = new URLSearchParams(useLocation().search).get('pr') ?? undefined;
  const [view, setViewState] = useState<InspectorView | null>(() => pullRequest ? 'git' : readOpenView());
  const [lastView, setLastView] = useState<SharedView>(() => pullRequest ? 'git' : readLastView());

  const setView = useCallback((next: InspectorView | null) => {
    setViewState(next);
    // A web panel or DSH console is not reopened by a reload: opening one starts its service.
    if (next === 'dsh-console' || next?.startsWith('panel:')) return;
    if (isBuiltInView(next)) {
      if (isSharedView(next)) setLastView(next);
      try {
        localStorage.setItem(STORAGE_KEY, next);
        if (isSharedView(next)) localStorage.setItem(LAST_VIEW_KEY, next);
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

  const allowWeb = Boolean(canManage && deviceId && webPreview);
  const allowPorts = allowWeb;
  const sharedViews: SharedView[] = [
    ...(gitAvailable ? (['git'] as const) : []),
    ...(schedulesAvailable ? (['schedules'] as const) : []),
    ...(allowWeb ? (['web'] as const) : []),
  ];
  const builtInViews: DockBuiltInView[] = [...sharedViews, ...(allowPorts ? (['ports'] as const) : [])];

  const panel = webPanels.find(entry => webPanelView(entry) === view);
  const shown: InspectorView | null =
    view === 'git' && gitAvailable ? 'git'
      : view === 'web' && allowWeb ? 'web'
      : view === 'ports' && allowPorts ? 'ports'
      : view === 'schedules' && schedulesAvailable ? 'schedules'
          : view === 'dsh-console' && dshConsoleAvailable && openDshConsoleAction ? 'dsh-console'
            : panel ? webPanelView(panel) : null;
  const shownBuiltIn = isBuiltInView(shown) ? shown : null;

  const schedulesAttention = useSchedulesAttention(
    schedulesAvailable ? thread?.id : undefined,
    deviceId,
    schedulesAvailable,
    shown === 'schedules',
  );

  const combinedAttention = schedulesAttention?.status;

  const portCount = usePortMappingCount(deviceId, {
    enabled: allowPorts,
    offline: Boolean(deviceOffline),
    paused: shown === 'ports',
    refreshKey: thread?.status ?? '',
  });
  const portsLabel = portCount === null ? preferencesText('portsUnknown') : portCount
    ? preferencesText('portsCount').replace('{count}', String(portCount))
    : translate('devices.portMappings');

  const toggleBuiltInDock = () => {
    if (isSharedView(shown)) { setView(null); return; }
    // Files stays open when the reader keeps unsaved documents: then nothing switches.
    if (filesOpen && closeFiles() === false) return;
    const target = sharedViews.includes(lastView) ? lastView : sharedViews[0];
    if (target) setView(target);
  };

  const toggleOwnEntry = (next: 'ports' | `panel:${string}`) => {
    if (shown === next) { setView(null); return; }
    if (filesOpen && closeFiles() === false) return;
    setView(next);
  };

  const schedulesLabel = schedulesAttention ? schedulesAttention.label : translate('schedules.title');

  const viewSummary = sharedViews
    .map(item => item === 'git' ? 'Git' : item === 'web' ? label('Web preview') : translate('schedules.title'))
    .join(' · ');
  const attentionReasons = schedulesAttention ? schedulesAttention.label : '';
  const dockShortLabel = translate('workbench.threadDock');
  const dockLabel = attentionReasons
    ? translate('workbench.threadDockAttention', { reason: attentionReasons })
    : dockShortLabel;
  const dockTooltip = attentionReasons
    ? `${translate('workbench.threadDockWithViews', { views: viewSummary })} · ${attentionReasons}`
    : translate('workbench.threadDockWithViews', { views: viewSummary });

  const switchItems: InspectorSwitchItem[] = builtInViews.map(id => {
    if (id === 'ports') return { id, label: preferencesText('portsShort'), icon: <Network aria-hidden="true" /> };
    if (id === 'web') return { id, label: label('Web preview'), icon: <Globe aria-hidden="true" /> };
    if (id === 'git') {
      return { id, label: 'Git', ariaLabel: 'Git', title: 'Git', icon: <GitBranch aria-hidden="true" /> };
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
  if (fileDock) switchItems.unshift(
    { id: 'files', label: label('Files'), icon: <FolderOpen aria-hidden="true" /> },
    { id: 'preview', label: label('Preview'), icon: <Eye aria-hidden="true" /> },
    { id: 'canvas', label: label('Canvas'), icon: <Frame aria-hidden="true" /> },
  );
  const switchView = (next: FileView | DockBuiltInView) => {
    if (!isBuiltInView(next)) { fileDock?.open(next); return; }
    if (filesOpen && closeFiles() === false) return;
    setView(next);
  };

  const toolPanels: WorkbenchToolPanel[] = [
    ...(sharedViews.length > 0 ? [{
      id: 'thread-dock',
      label: dockLabel,
      shortLabel: dockShortLabel,
      tooltip: dockTooltip,
      active: isSharedView(shown),
      attention: combinedAttention,
      icon: <DockRailIcon attention={combinedAttention} />,
      onToggle: toggleBuiltInDock,
      commands: sharedViews.map(id => ({ id, label: switchItems.find(item => item.id === id)!.label, icon: switchItems.find(item => item.id === id)!.icon, run: () => switchView(id) })),
    }] : []),
    ...(allowPorts ? [{
      id: 'thread-ports',
      label: portsLabel,
      shortLabel: translate('devices.portMappings'),
      active: shown === 'ports',
      icon: <PortsRailIcon count={portCount} />,
      onToggle: () => toggleOwnEntry('ports'),
    }] : []),
    ...webPanels.map(entry => ({
      id: webPanelView(entry),
      label: entry.label,
      active: shown === webPanelView(entry),
      onToggle: () => toggleOwnEntry(webPanelView(entry)),
      icon: entry.icon === 'code'
        ? <Code2 data-icon="web-panel" aria-hidden="true" />
        : <AppWindow data-icon="web-panel" aria-hidden="true" />,
    })),
  ];

  const scope = `${deviceId ?? 'local'}:${thread?.id ?? ''}`;
  const [link, setLink] = useState<{scope:string; panel:DockBuiltInView; path:string; key:number; at?: { line: number; side: 'old' | 'new' } | undefined} | null>(null);
  const target = link?.scope === scope && link.panel === shown ? link : null;
  useEffect(() => { if (!target) setLink(null); }, [target]);
  const inspector: WorkbenchInspector | null = shown && thread ? {
    id: shown,
    title: shown === 'git'
      ? 'Git'
      : shown === 'web' ? label('Web preview')
      : shown === 'ports' ? translate('devices.portMappings')
      : shown === 'schedules'
        ? translate('schedules.title')
        : shown === 'dsh-console'
          ? translate('settings.dshConsoleTitle')
          : panel?.label ?? '',
    subtitle: thread.title,
    compactHeader: Boolean(shownBuiltIn && switchItems.length > 1),
    actions: shownBuiltIn && switchItems.length > 1
      ? <InspectorSwitch items={switchItems} value={shownBuiltIn} onChange={switchView} />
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
    content: <Suspense fallback={<div className="product-skeleton h-24" aria-busy="true" />}>
      {shown === 'git'
      ? <QuoteScopeContext.Provider value={quoteScope ?? null}><ThreadGitPanel key={`git:${scope}:${pullRequest ?? ''}`} deliveryTarget={target} initialPullRequest={target ? undefined : pullRequest} canWrite={canManage} running={thread.status === 'running' || thread.status === 'recovering'} onReviewQuote={onReviewQuote} onViewThread={() => setView(null)} onAskAgent={onAskAgent} onOpenFile={onOpenFile} onOpenThread={targetId => navigate(deviceId ? `/devices/${encodeURIComponent(deviceId)}/threads/${encodeURIComponent(targetId)}` : `/threads/${encodeURIComponent(targetId)}`)} threadId={thread.id} deviceId={deviceId} deviceOffline={deviceOffline} deviceLabel={deviceLabel} refreshKey={thread.updatedAt} renderPullRequests={canManage ? props => <PullRequestsPanel {...props} deviceId={deviceId} /> : undefined} /></QuoteScopeContext.Provider>
      : shown === 'web' && deviceId && webPreview
        ? <SitePreview key={`${scope}:${webPreview.delivery?.id ?? ''}`} deviceId={deviceId} {...webPreview} manage={() => setView('ports')} />
      : shown === 'ports' && deviceId
        ? <div className="dock-ports" data-testid="thread-ports">
          <p className="settings-note host-muted">{preferencesText('portsHint')}</p>
          <PortMappingsControl key={deviceId} deviceId={deviceId} embedded />
        </div>
      : shown === 'schedules'
        ? <SchedulesContent key={`schedules:${scope}`} deliveryTarget={target} dock contextDeviceId={deviceId} contextThreadId={thread.id} />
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
          : panel && deviceId
            ? <WebPanelView key={`${shown}:${scope}`} deviceId={deviceId} threadId={thread.id} panel={panel} />
            : null}
    </Suspense>,
    onClose: () => setView(null),
  } : null;

  return {
    toolPanels,
    openDock: (panel, path, at) => {
      if (!builtInViews.includes(panel) || (filesOpen && closeFiles() === false)) return;
      setLink(path !== undefined ? {scope, panel, path, at, key: Date.now()} : null);
      setView(panel);
    },
    inspector,
    filesHeaderActions: fileDock && filesOpen
      ? <InspectorSwitch items={switchItems} value={fileDock.view} onChange={switchView} /> : null,
    openDshConsole: () => {
      if (!dshConsoleAvailable || !openDshConsoleAction) return;
      if (filesOpen && closeFiles() === false) return;
      setView('dsh-console');
    },
  };
}

/** The Ports entry: how many mappings can be used now, in the corner, or the
    unknown mark when nobody can tell (the name says it too). */
function PortsRailIcon({ count }: { count: number | null | undefined }) {
  return (
    <span className="inspector-rail-icon">
      <Network data-icon="ports" aria-hidden="true" />
      {count === null ? <span className="inspector-attention-mark" data-testid="ports-unknown" aria-hidden="true"><StatusMark status="unknown" /></span>
        : count ? <span className="inspector-rail-count" data-testid="ports-count" aria-hidden="true">{count > 99 ? '99+' : count}</span> : null}
    </span>
  );
}

/** Single rail entry icon for the right thread dock (Git and schedules). Any view needing attention shows the highest-priority thread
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
  id: DockBuiltInView | FileView;
  label: string;
  ariaLabel?: string;
  title?: string;
  icon: ReactNode;
  attention?: string | undefined;
}

/** View switch inside the dock header: icons and names, tooltips,
    `aria-pressed`, per-view attention marks, and arrow/Home/End navigation. */
function InspectorSwitch({
  items,
  value,
  onChange,
}: {
  items: InspectorSwitchItem[];
  value: DockBuiltInView | FileView;
  onChange(view: DockBuiltInView | FileView): void;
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
    const panels = event.currentTarget.closest('.workbench-panels');
    buttonRefs.current[nextIndex]?.focus();
    onChange(target.id);
    if (panels) requestAnimationFrame(() => {
      panels.querySelector<HTMLButtonElement>(`.workbench-tool-drawer:not([hidden]) [data-dock-view="${target.id}"][aria-pressed="true"]`)?.focus({ preventScroll: true });
    });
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
          aria-label={item.ariaLabel ?? item.label}
          title={item.title ?? item.label}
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
