import { devicesHref } from './lib/devicesRoute';
import { PageSearch } from './components/PageSearch';
import { useHostSurface } from './desktop/surface';
import { MobileHostBoundary, MobileActivity } from './mobile/MobileHost';
import { useSessionRevision } from './lib/useSessionRevision';
import { sessionRevision } from './lib/sessionActor';
import { prioritizeThread } from './lib/relayStartup';
import { BoundedThreadOutlet, RetainedDesktopRoute } from './desktop/RetainedRoute';
import { useOpeningThread } from './lib/openingThread';
import { HostScopeRouteGate } from './components/HostScopeRouteGate';
import {
  AUTO_COLLAPSE_COMPLETED_TURNS_STORAGE_KEY,
  readAutoCollapseCompletedTurns,
  TRANSCRIPT_PREFERENCE_EVENT,
} from './lib/transcriptPreferences';
import { appUrl, webBase } from './lib/webBase';
import { HostCapabilitiesProvider, UnscopedOnly, useHostScope } from './lib/hostCapabilities';
import { relayDeviceIdFromPath, threadIdFromPath } from './lib/relayRoutes';
import { AccountSessionGate } from './components/AccountSessionGate';
import { SessionReconnect } from './components/auth/SessionReconnect';
import { WorkspaceDocumentNavigationGuard } from "./components/WorkspaceDocumentNavigationGuard";
import { translate, useI18n } from '@pockymoe/thread-ui/i18n';
import { installNotificationRouteResponder } from './lib/relayPush';
import { PortPreviewPage } from './pages/PortPreviewPage';
import { AccountUnlockPrompt } from './components/AccountUnlockPrompt';
import {
  BrowserRouter,
  Navigate,
  Route,
  Routes,
  useLocation,
  useNavigate,
  useParams,
} from 'react-router-dom';
import { lazy, Suspense, useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from 'react';
import { PluginProvider, ThreadOpeningBar, ThreadPluginScope } from '@pockymoe/thread-ui';

import type {
  AgentBackendIdDto,
  AuthSessionDto,
  RelaySessionDto,
} from '../../../packages/shared/src/index';
import {
  defaultAgentBackendId,
  normalizeAgentBackendId,
} from '@pockymoe/shared';
import {
  AppShellNavContext,
  type PhoneHand,
  type ThemeMode,
} from './components/AppShellNavContext';
import {
  AppShellSettingsDialog,
} from './components/AppShellNavigation';
import { DEVICE_SETTINGS_SECTIONS } from './components/AppShellSettingsDialog';
import { DeviceSettingsDialog } from './components/DeviceSettingsDialog';
import { TourProvider } from './components/onboarding/TourProvider';
import { ThreadMapProvider } from './components/ThreadMapHost';
import { LoginPage } from './pages/LoginPage';
import { SharePendingPage } from './pages/SharePendingPage';
import { SiteInboxNotice } from './components/inbox/SiteInboxNotice';
import { onSharePending, SHARE_PENDING_PATH, sharePendingHref } from './lib/sharePending';
import { DevicesEntryRoute } from './pages/DevicesEntryRoute';
import { RelayPortalPage } from './pages/RelayPortalPage';
import { prepareDesktopThread, ThreadDetailPage } from './pages/ThreadDetailPage';
import { CreateWindowsProvider } from './components/create/CreateWindows';
import { NewThreadRoute, NewWorkspaceRoute } from './components/create/CreateRoutes';
import { ThreadsPage } from './pages/ThreadsPage';
import { WorkspacesPage } from './pages/WorkspacesPage';
import {
  ApiError,
  fetchAuthSession,
  readSelectedRelayDeviceId,
  fetchRelaySession,
  watchRelaySession,
  login,
  relayModeActive,
} from './lib/api';
import { builtinFrontendPlugins } from './plugins/builtin-plugin-modules';
import { devicePluginAdapter } from './plugins/devicePluginAdapter';
import { useComposerPreferences } from './lib/useComposerPreferences';
import { useReasoningSummaries } from './lib/useReasoningSummaries';
import { startQuietEnrollment } from './lib/quietEnrollment';
import { effectiveColorMode, themeChromeColor, useThemeRegistry } from './lib/themePacks';

// The relay admin console is for the relay's administrator only.
const RelayAdminPage = lazy(() => import('./pages/RelayAdminPage').then(module => ({ default: module.RelayAdminPage })));
const SchedulesPage = lazy(() => import('./pages/SchedulesPage').then(module => ({ default: module.SchedulesPage })));
const OrgsPage = lazy(() => import('./pages/orgs/OrgsPage').then(module => ({ default: module.OrgsPage })));
const ProjectPage = lazy(() => import('./pages/projects/ProjectPage').then(module => ({ default: module.ProjectPage })));
const HelpPage = lazy(() => import('./pages/HelpPage').then(module => ({ default: module.HelpPage })));
const ThreadImportPage = lazy(() => import('./pages/ThreadImportPage').then(module => ({ default: module.ThreadImportPage })));
const RelayGuidePage = lazy(() => import('./pages/RelayGuidePage').then(module => ({ default: module.RelayGuidePage })));
const PublicThreadPage = lazy(() => import('./pages/PublicThreadPage').then(module => ({ default: module.PublicThreadPage })));
const RelayAccountPage = lazy(() => import('./pages/RelayAccountPage').then(module => ({ default: module.RelayAccountPage })));
const RelaySettingsPage = lazy(() => import('./pages/RelaySettingsPage').then(module => ({ default: module.RelaySettingsPage })));
const SharedInvitePage = lazy(() => import('./pages/SharedInvitePage').then(module => ({ default: module.SharedInvitePage })));
const DesktopWindowFrame = lazy(() => import('./desktop/DesktopWindowFrame'));
const DesktopEntry = lazy(() => import('./desktop/DesktopEntry'));
const DesktopDevicesRoute = lazy(() => import('./desktop/DevicesRoute'));
const loadWebEntry = () => import('./desktop/WebEntry');
const WebEntry = lazy(loadWebEntry);
const WebDevicesRoute = lazy(() => import('./desktop/WebDevicesRoute'));

const PHONE_DOCK_STORAGE_KEY = 'pockymoe.phoneDock';
const PHONE_HAND_STORAGE_KEY = 'pockymoe.phoneHand';

const THEME_STORAGE_KEY = 'remote-codex-theme-mode';
const BACKEND_STORAGE_KEY = 'remote-codex-default-backend';

function RoutePluginProvider({ children }: { children: ReactNode }) {
  const { locale: i18nLocale } = useI18n();
  const location = useLocation();
  const deviceId = relayDeviceIdFromPath(location.pathname) ?? (relayModeActive() ? readSelectedRelayDeviceId() ?? undefined : null);
  const adapter = useMemo(() => devicePluginAdapter(deviceId), [deviceId]);
  // This provider first mounts after both relay gates. Subsequent navigations
  // already have preparation and cancellation in BoundedThreadOutlet.
  const initialPath = useRef(location.pathname);
  const surface = useHostSurface();
  useLayoutEffect(() => {
    if (surface !== 'browser' || !relayModeActive() || !window.matchMedia('(min-width: 640px)').matches) return;
    const device = relayDeviceIdFromPath(initialPath.current);
    const thread = threadIdFromPath(initialPath.current);
    if (device && thread && /^[0-9a-f-]{36}$/i.test(thread)) {
      return prioritizeThread(prepareDesktopThread(thread, device));
    }
  }, [surface]);

  return (
    // The device's plugins swap in place: a key here remounted the whole app on a
    // move to another device's conversation and blanked the page.
    <PluginProvider scope={deviceId ?? 'default'} adapter={adapter} builtinPlugins={builtinFrontendPlugins}>
      {children}
    </PluginProvider>
  );
}

/**
 * The opened conversation's plugin scope: its renderers, panels and actions follow
 * its own switches. It follows the thread in place (never showing one thread's
 * answers as another's), so switching conversations keeps the workbench mounted:
 * tabs, sidebar and composer stay, drafts survive, only the conversation changes.
 * A different device swaps its provider's plugins in place (RoutePluginProvider).
 */
function ThreadRoutePluginScope({ children }: { children: ReactNode }) {
  const { id = '' } = useParams();
  return (
    <ThreadPluginScope threadId={id}>
      {children}
    </ThreadPluginScope>
  );
}

function readInitialThemeMode(): ThemeMode {
  if (typeof window === 'undefined') {
    return 'system';
  }

  const stored = window.localStorage.getItem(THEME_STORAGE_KEY);
  if (stored === 'light' || stored === 'dark' || stored === 'system') {
    return stored;
  }

  return 'system';
}

function readInitialBackend(): AgentBackendIdDto {
  if (typeof window === 'undefined') {
    return defaultAgentBackendId;
  }

  const stored = window.localStorage.getItem(BACKEND_STORAGE_KEY);
  return normalizeAgentBackendId(stored) ?? defaultAgentBackendId;
}

function readInitialAutoCollapseCompletedTurns() {
  if (typeof window === 'undefined') {
    return true;
  }

  return readAutoCollapseCompletedTurns();
}

function formatDocumentTitle(pageTitle?: string | null) {
  const trimmed = pageTitle?.trim();
  return trimmed || 'Pockymoe';
}

function routeDocumentTitle(pathname: string) {
  if (pathname === '/relay-portal') {
    return translate("workbench.relayPortal");
  }
  if (pathname === '/') {
    return relayModeActive() ? translate("desktopDevices.devices") : translate("workbench.workspaces");
  }
  if (pathname.startsWith('/desktop/orgs')) {
    return translate('orgs.title');
  }
  if (pathname === '/relay-guide') {
    return translate("workbench.relaySetup");
  }
  if (pathname === '/help' || pathname.startsWith('/help/')) {
    return translate('common.help');
  }
  if (pathname === '/relay-admin') {
    return translate("workbench.relayAdmin");
  }
  if (pathname === '/relay-account') {
    return translate("workbench.account");
  }
  if (pathname === '/schedules') {
    return translate('schedules.title');
  }
  if (pathname === '/relay-devices' || pathname.startsWith('/desktop/devices')) {
    return translate("desktopDevices.devices");
  }
  if (pathname === SHARE_PENDING_PATH) {
    return translate('sharing.tabSharing');
  }
  if (pathname === '/relay-settings') {
    return translate("workbench.settings");
  }
  if (
    pathname === '/workspaces' ||
    /^\/devices\/[^/]+\/workspaces$/.test(pathname)
  ) {
    return translate("workbench.workspaces");
  }
  if (
    pathname === '/workspaces/new' ||
    /^\/devices\/[^/]+\/workspaces\/new$/.test(pathname)
  ) {
    return translate("workbench.newWorkspace");
  }
  if (
    pathname === '/threads' ||
    /^\/devices\/[^/]+\/threads$/.test(pathname)
  ) {
    return translate("workbench.threads");
  }
  if (
    pathname === '/threads/import' ||
    /^\/devices\/[^/]+\/threads\/import$/.test(pathname)
  ) {
    return translate("workbench.importThread");
  }
  if (
    pathname === '/threads/new' ||
    /^\/devices\/[^/]+\/threads\/new$/.test(pathname)
  ) {
    return translate("workbench.newThread");
  }
  if (
    /^\/threads\/[^/]+$/.test(pathname) ||
    /^\/devices\/[^/]+\/threads\/[^/]+$/.test(pathname)
  ) {
    return translate("workbench.thread");
  }

  return null;
}

function DocumentTitleUpdater() {
  const { locale: i18nLocale } = useI18n();
  useEffect(installNotificationRouteResponder, []);
  useEffect(() => {
    if (!navigator.serviceWorker) return;
    const sync = () => navigator.serviceWorker.controller?.postMessage({ type: 'remote-codex-locale', locale: i18nLocale });
    sync();
    navigator.serviceWorker.addEventListener('controllerchange', sync);
    return () => navigator.serviceWorker.removeEventListener('controllerchange', sync);
  }, [i18nLocale]);
  const location = useLocation();

  useEffect(() => {
    document.title = formatDocumentTitle(routeDocumentTitle(location.pathname));
  }, [location.pathname, i18nLocale]);

  return null;
}

function systemThemePreference(): 'light' | 'dark' {
  if (
    typeof window !== 'undefined' &&
    typeof window.matchMedia === 'function' &&
    window.matchMedia('(prefers-color-scheme: dark)').matches
  ) {
    return 'dark';
  }

  return 'light';
}

function ScopedTourProvider({ children }: { children: ReactNode }) {
  return useHostScope() ? children : <TourProvider>{children}</TourProvider>;
}

function AppShell({
  themeMode,
  setThemeMode,
  effectiveTheme,
}: {
  themeMode: ThemeMode;
  setThemeMode: (mode: ThemeMode) => void;
  effectiveTheme: 'light' | 'dark';
}) {
  const surface = useHostSurface();
  const { locale: i18nLocale } = useI18n();
  const [navOpen, setNavOpen] = useState(false);
  const composerPreferences = useComposerPreferences();
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [settingsSection, setSettingsSection] = useState<string | null>(null);
  const [deviceSettings, setDeviceSettings] = useState<{
    open: boolean;
    deviceId: string | null;
    section: string | null;
    token: number;
  }>({ open: false, deviceId: null, section: null, token: 0 });
  const closeParentSettingsRef = useRef<(() => void) | null>(null);
  const [showReasoningSummaries, setShowReasoningSummaries] = useReasoningSummaries();
  const [defaultBackend, setDefaultBackendState] = useState<AgentBackendIdDto>(readInitialBackend);
  const [autoCollapseCompletedTurns, setAutoCollapseCompletedTurnsState] = useState(
    readInitialAutoCollapseCompletedTurns,
  );
  // One-handed phone layout, on unless turned off in Preferences.
  const [phoneDock, setPhoneDockState] = useState(() => {
    try { return localStorage.getItem(PHONE_DOCK_STORAGE_KEY) !== 'off'; } catch { return true; }
  });
  const [phoneHand, setPhoneHandState] = useState<PhoneHand>(() => {
    try { return localStorage.getItem(PHONE_HAND_STORAGE_KEY) === 'left' ? 'left' : 'right'; } catch { return 'right'; }
  });
  const location = useLocation();
  const openingThread = useOpeningThread();
  const settledPathnameRef = useRef(location.pathname);
  if (!openingThread || openingThread.committed) {
    settledPathnameRef.current = location.pathname;
  }
  const layoutPathname = openingThread && !openingThread.committed ? settledPathnameRef.current : location.pathname;
  const isThreadUtilityRoute =
    /^\/threads\/(?:import|new)$/.test(layoutPathname) ||
    /^\/devices\/[^/]+\/threads\/(?:import|new)$/.test(layoutPathname);
  const isThreadDetailRoute =
    !isThreadUtilityRoute &&
    (/^\/threads\/[^/]+$/.test(layoutPathname) ||
      /^\/devices\/[^/]+\/threads\/[^/]+$/.test(layoutPathname));
  const isThreadsRoute =
    layoutPathname === '/threads' ||
    /^\/devices\/[^/]+\/threads$/.test(layoutPathname);
  const isViewportLockedRoute = isThreadDetailRoute || isThreadsRoute;
  const isThreadWorkspaceRoute =
    isThreadsRoute || isThreadDetailRoute;
  const isWorkspacesRoute =
    layoutPathname === '/workspaces' ||
    /^\/devices\/[^/]+\/workspaces$/.test(layoutPathname);
  const isSettingsRoute = layoutPathname === '/relay-settings';
  const [wideBrowser, setWideBrowser] = useState(() => window.matchMedia('(min-width: 640px)').matches);
  useEffect(() => {
    const media = window.matchMedia('(min-width: 640px)');
    const update = () => setWideBrowser(media.matches);
    media.addEventListener('change', update);
    return () => media.removeEventListener('change', update);
  }, []);
  // `/threads/new` and `/workspaces/new` only open a window over a workspace page:
  // they keep that page's shell, so following one does not rebuild the navigation.
  const isCreateLinkRoute = /^(?:\/devices\/[^/]+)?\/(?:threads|workspaces)\/new$/.test(layoutPathname);
  const webNavigation = surface === 'browser' && wideBrowser && relayModeActive() && (isCreateLinkRoute || layoutPathname.startsWith('/desktop/devices') || layoutPathname === '/relay-account' || layoutPathname === '/schedules' || layoutPathname.startsWith('/desktop/orgs') || layoutPathname.startsWith('/desktop/projects') || isThreadWorkspaceRoute || isWorkspacesRoute);
  const isNativeApp =
    new URLSearchParams(location.search).get('nativeApp') === '1';

  useEffect(() => {
    setNavOpen(false);
  }, [location.pathname, location.search]);

  function setDefaultBackend(backend: AgentBackendIdDto) {
    setDefaultBackendState(backend);
    window.localStorage.setItem(BACKEND_STORAGE_KEY, backend);
  }

  function setPhoneDock(enabled: boolean) {
    setPhoneDockState(enabled);
    try { localStorage.setItem(PHONE_DOCK_STORAGE_KEY, enabled ? 'on' : 'off'); } catch { /* Private browsing may disable storage. */ }
  }

  function setPhoneHand(hand: PhoneHand) {
    setPhoneHandState(hand);
    try { localStorage.setItem(PHONE_HAND_STORAGE_KEY, hand); } catch { /* Private browsing may disable storage. */ }
  }

  function setAutoCollapseCompletedTurns(enabled: boolean) {
    setAutoCollapseCompletedTurnsState(enabled);
    window.localStorage.setItem(
      AUTO_COLLAPSE_COMPLETED_TURNS_STORAGE_KEY,
      enabled ? 'true' : 'false',
    );
    window.dispatchEvent(new Event(TRANSCRIPT_PREFERENCE_EVENT));
  }

  const shellNavValue = {
    homeIsDevices: relayModeActive(),
    ...composerPreferences,
    navOpen,
    openNav: () => setNavOpen(true),
    toggleNav: () => setNavOpen((current) => !current),
    closeNav: () => setNavOpen(false),
    settingsOpen,
    settingsSection,
    openSettings: () => {
      setNavOpen(false);
      setSettingsSection(null);
      setSettingsOpen(true);
    },
    openSettingsSection: (sectionId: string, deviceId?: string | null) => {
      setNavOpen(false);
      // In Relay mode a device-level settings request opens the second-level device
      // settings window directly without navigating away from the current page.
      if (relayModeActive() && DEVICE_SETTINGS_SECTIONS.has(sectionId)) {
        closeParentSettingsRef.current = null;
        setDeviceSettings((current) => ({
          open: true,
          deviceId: deviceId ?? null,
          section: sectionId,
          token: current.token + 1,
        }));
        return;
      }
      setSettingsSection(sectionId);
      setSettingsOpen(true);
    },
    closeSettings: () => {
      setSettingsOpen(false);
      if (isSettingsRoute && isNativeApp) {
        window.location.assign(appUrl('__native/close'));
      }
    },
    deviceSettingsOpen: deviceSettings.open,
    deviceSettingsDeviceId: deviceSettings.deviceId,
    deviceSettingsSection: deviceSettings.section,
    deviceSettingsToken: deviceSettings.token,
    openDeviceSettings: (deviceId?: string | null, section?: string, options?: { closeParent?: () => void }) => {
      setNavOpen(false);
      closeParentSettingsRef.current = options?.closeParent ?? null;
      setDeviceSettings((current) => ({
        open: true,
        deviceId: deviceId ?? null,
        section: section ?? null,
        token: current.token + 1,
      }));
    },
    closeDeviceSettings: () => {
      closeParentSettingsRef.current = null;
      setDeviceSettings((current) => (current.open ? { ...current, open: false } : current));
      if (isSettingsRoute && isNativeApp && !settingsOpen) {
        window.location.assign(appUrl('__native/close'));
      }
    },
    closeAllSettings: () => {
      const closeParent = closeParentSettingsRef.current;
      closeParentSettingsRef.current = null;
      setDeviceSettings((current) => (current.open ? { ...current, open: false } : current));
      setSettingsOpen(false);
      closeParent?.();
    },
    themeMode,
    setThemeMode,
    effectiveTheme,
    defaultBackend,
    setDefaultBackend,
    autoCollapseCompletedTurns,
    setAutoCollapseCompletedTurns,
    phoneDock,
    setPhoneDock,
    phoneHand,
    setPhoneHand,
    showReasoningSummaries,
    setShowReasoningSummaries,
  };

  // The account-wide desktop map must outlive a device scope's discovery gate;
  // only routed device content waits for that Supervisor's capabilities.
  // The create windows sit above every shell, so a window opened on one stays
  // open when the page under it is drawn by another (a phone page to the wide browser's).
  const withCreateWindows = (shell: ReactNode) => <CreateWindowsProvider shellNav={shellNavValue}>{shell}</CreateWindowsProvider>;

  if (surface === 'desktop') return withCreateWindows(
    <AppShellNavContext.Provider value={shellNavValue}>
      <Suspense fallback={<DesktopOpening />}><DesktopEntry>
        <RetainedDesktopRoute />
      </DesktopEntry></Suspense>
    </AppShellNavContext.Provider>
  );

  if (surface !== 'pending' && location.pathname === '/') {
    return withCreateWindows(<Navigate to={relayModeActive() ? devicesHref() : '/workspaces'} replace />);
  }

  if (webNavigation) return withCreateWindows(<AppShellNavContext.Provider value={shellNavValue}><ScopedTourProvider>
    <Suspense fallback={<DesktopOpening />}><WebEntry>
      <BoundedThreadOutlet />
      <AppShellSettingsDialog />
      <DeviceSettingsDialog />
    </WebEntry></Suspense>
  </ScopedTourProvider></AppShellNavContext.Provider>);

  return withCreateWindows(
    <MobileActivity>
    <HostCapabilitiesProvider scope={relayDeviceIdFromPath(layoutPathname) ?? 'local'}>
    <AppShellNavContext.Provider value={shellNavValue}>
      <ThreadMapProvider>
      <ScopedTourProvider>
      <div
        className={`bg-[var(--app-bg)] text-[var(--app-fg)] ${
          isViewportLockedRoute || isSettingsRoute
            ? 'fixed inset-0 overflow-hidden overscroll-none'
            : 'min-h-screen'
        }`}
      >
        {!isThreadWorkspaceRoute && openingThread ? (
          <ThreadOpeningBar active className="fixed inset-x-0 top-0 z-50" />
        ) : null}
        <main
          className={`mx-auto w-full ${
            isThreadWorkspaceRoute ? 'max-w-none' : 'max-w-[1600px]'
          } ${
            isThreadWorkspaceRoute
              ? 'absolute inset-0 pb-0'
              : isViewportLockedRoute || isSettingsRoute
              ? 'absolute inset-0 pb-0 sm:pb-4'
              : 'pb-4'
          } ${
            isSettingsRoute
              ? 'pt-0'
              : isThreadWorkspaceRoute
                ? 'pt-0'
                : isWorkspacesRoute
                  ? 'pt-[env(safe-area-inset-top)] sm:pt-4'
                  : 'pt-4'
          } ${
            isViewportLockedRoute || isSettingsRoute
              ? 'overflow-hidden overscroll-none px-0'
              : 'px-4 sm:px-6'
          }`}
        >
          <section
            className={`min-w-0 ${
              isViewportLockedRoute
                ? isThreadDetailRoute
                  ? 'h-full min-h-0 overflow-hidden overscroll-none'
                  : 'h-full overflow-hidden overscroll-none'
                : ''
            }`}
          >
            <HostScopeRouteGate><BoundedThreadOutlet bare /></HostScopeRouteGate>
          </section>
        </main>
      </div>
      <UnscopedOnly><AppShellSettingsDialog /><DeviceSettingsDialog /><PageSearch /></UnscopedOnly>
      </ScopedTourProvider>
      </ThreadMapProvider>
    </AppShellNavContext.Provider>
    </HostCapabilitiesProvider>
    </MobileActivity>
  );
}

function AuthGate({ children }: { children: React.ReactNode }) {
  const { locale: i18nLocale } = useI18n();
  const [state, setState] = useState<
    | { status: 'checking' }
    | { status: 'authenticated' }
    | { status: 'loginRequired'; session: AuthSessionDto; error: string | null }
    | { status: 'unavailable'; error: string }
  >({ status: 'checking' });

  async function checkSession(cancelled?: () => boolean) {
    try {
      const session = await fetchAuthSession();
      if (cancelled?.()) {
        return;
      }
      setState(
        !session.authRequired || session.authenticated
          ? { status: 'authenticated' }
          : { status: 'loginRequired', session, error: null },
      );
    } catch (caught) {
      if (cancelled?.()) {
        return;
      }
      if (caught instanceof ApiError && caught.statusCode === 401) {
        setState({
          status: 'loginRequired',
          session: {
            authenticated: false,
            username: null,
            expiresAt: null,
            mode: 'server',
            authRequired: true,
          },
          error: null,
        });
        return;
      }
      setState({
        status: 'unavailable',
        error: caught instanceof Error ? caught.message : translate("workbench.unableToCheckSupervisorAccess"),
      });
    }
  }

  useEffect(() => {
    let cancelled = false;
    void checkSession(() => cancelled);
    return () => {
      cancelled = true;
    };
  }, []);

  async function handleLogin(input: { username: string; password: string }) {
    await login(input);
    setState({ status: 'authenticated' });
  }

  function handleRetry() {
    setState({ status: 'checking' });
    void checkSession();
  }

  if (state.status === 'checking') {
    return (
      <main className="flex min-h-screen items-center justify-center bg-[var(--app-bg)] px-4 text-sm text-[var(--theme-fg-muted)]">
        <DelayedText>{translate("workbench.checkingSupervisorAccess")}</DelayedText></main>
    );
  }

  if (state.status === 'unavailable') {
    return (
      <main className="flex min-h-screen items-center justify-center bg-[var(--app-bg)] px-4 text-[var(--app-fg)]">
        <section className="w-full max-w-md rounded-lg border border-[var(--theme-border)] bg-[var(--theme-panel)] p-5 shadow-[var(--theme-shadow)] sm:p-6">
          <p className="text-xs font-semibold uppercase tracking-[0.22em] text-[var(--theme-fg-muted)]">
            {translate("workbench.supervisorAccess")}</p>
          <h1 className="mt-2 text-2xl font-semibold tracking-normal text-[var(--theme-fg)]">
            {translate("workbench.unableToReachSupervisor")}</h1>
          <p className="mt-3 text-sm leading-6 text-[var(--theme-fg-muted)]">
            {state.error}
          </p>
          <button
            className="mt-5 h-11 rounded-lg bg-[var(--theme-accent-solid)] px-4 text-sm font-semibold text-[var(--theme-accent-solid-fg)] transition hover:bg-[var(--theme-accent-solid-hover)] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--theme-accent-border)]"
            onClick={handleRetry}
            type="button"
          >
            {translate("workbench.retry")}</button>
        </section>
      </main>
    );
  }

  if (state.status === 'loginRequired') {
    return (
      <>
        {state.error && (
          <div className="fixed left-1/2 top-4 z-50 w-[min(28rem,calc(100vw-2rem))] -translate-x-1/2 rounded-lg border border-[var(--status-warning-border)] bg-[var(--status-warning-bg)] px-3 py-2 text-sm text-[var(--status-warning-fg)]">
            {state.error}
          </div>
        )}
        <LoginPage onLogin={handleLogin} passcode={state.session.passcode === true} />
      </>
    );
  }

  return children;
}

export function RelayGate({ children }: { children: React.ReactNode }) {
  const { locale: i18nLocale } = useI18n();
  const location = useLocation();
  const [attempt, setAttempt] = useState(0);
  const [state, setState] = useState<
    | { status: 'checking' }
    | { status: 'reconnect'; message: string }
    | { status: 'authenticated'; session: RelaySessionDto; revision: number }
    | { status: 'loginRequired' }
  >({ status: 'checking' });

  useEffect(() => {
    let cancelled = false;
    if (!window.pockymoeHost && threadIdFromPath(location.pathname) &&
        window.matchMedia('(min-width: 640px)').matches) {
      void loadWebEntry().catch(() => {});
    }
    fetchRelaySession()
      .then((session) => {
        if (cancelled) {
          return;
        }
        setState(
          session.authenticated && session.user?.role !== 'admin'
            ? { status: 'authenticated', session, revision: sessionRevision() }
            : { status: 'loginRequired' },
        );
      })
      .catch((error) => {
        if (!cancelled) {
          setState({ status: 'reconnect', message: error instanceof Error ? error.message : String(error) });
        }
      });
    return () => {
      cancelled = true;
    };
  }, [attempt]);

  useEffect(() => state.status === 'authenticated' ? watchRelaySession() : undefined, [state.status]);

  if (state.status === 'reconnect') return <SessionReconnect error={state.message} retry={() => {
    setState({ status: 'checking' });
    setAttempt(current => current + 1);
  }} />;

  if (state.status === 'checking') {
    return (
      <main className="flex min-h-screen items-center justify-center bg-[var(--app-bg)] px-4 text-sm text-[var(--theme-fg-muted)]">
        <DelayedText>{translate("workbench.checkingRelayAccess")}</DelayedText>
      </main>
    );
  }

  if (state.status === 'loginRequired') {
    const returnTo = `${location.pathname}${location.search}${location.hash}`;
    return (
      <Navigate
        to={`/relay-portal?returnTo=${encodeURIComponent(returnTo)}`}
        replace
      />
    );
  }

  return <AccountSessionGate initial={state}>{children}</AccountSessionGate>;
}

/** A new device's protection finishes by itself while the account is unlocked. */
function QuietEnrollment() {
  useEffect(() => (relayModeActive() ? startQuietEnrollment() : undefined), []);
  return null;
}

function SupervisorAccessGate({ children }: { children: React.ReactNode }) {
  const { locale: i18nLocale } = useI18n();
  const content = <RoutePluginProvider>{children}</RoutePluginProvider>;
  return relayModeActive() ? <RelayGate>{content}</RelayGate> : <AuthGate>{content}</AuthGate>;
}

function DesktopOpening() {
  return <div className="product-page space-y-4" role="status" aria-busy="true"><span className="sr-only">{translate('workbench.loadingThreadDetail')}</span><div className="product-skeleton h-6 w-40" /><div className="product-skeleton h-24 w-full" /></div>;
}

function DesktopFrameBoundary({ children, effectiveTheme }: { children: ReactNode; effectiveTheme: 'light' | 'dark' }) {
  const surface = useHostSurface();
  if (surface === 'pending') return null;
  if (surface === 'mobile') return <MobileHostBoundary effectiveTheme={effectiveTheme}>{children}</MobileHostBoundary>;
  return surface === 'desktop' ? <Suspense fallback={<DesktopOpening />}><DesktopWindowFrame effectiveTheme={effectiveTheme}>{children}</DesktopWindowFrame></Suspense> : children;
}

export function RootRoute() {
  const surface = useHostSurface();
  return surface === 'desktop'
    ? null
    : <Navigate to={relayModeActive() ? devicesHref() : '/workspaces'} replace />;
}

function SupervisorRoutes({
  themeMode,
  setThemeMode,
  effectiveTheme,
}: {
  themeMode: ThemeMode;
  setThemeMode: (mode: ThemeMode) => void;
  effectiveTheme: 'light' | 'dark';
}) {
  const surface = useHostSurface();
  const { locale: i18nLocale } = useI18n();
  const accountRevision = useSessionRevision();
  return (<>
    <Routes>
      <Route
        element={
          <AppShell key={accountRevision}
            themeMode={themeMode}
            setThemeMode={setThemeMode}
            effectiveTheme={effectiveTheme}
          />
        }
      >
        <Route path="/" element={<RootRoute />} />
        <Route path="/desktop/devices" element={<Suspense fallback={<DesktopOpening />}>{surface === 'desktop' ? <DesktopDevicesRoute /> : <WebDevicesRoute />}</Suspense>} />
        <Route path="/desktop/devices/:id" element={<Suspense fallback={<DesktopOpening />}>{surface === 'desktop' ? <DesktopDevicesRoute /> : <WebDevicesRoute />}</Suspense>} />
        {/* A recipient's own setup on a device shared with them (docs/device-profiles.md#web). */}
        <Route path="/desktop/devices/:id/setup" element={<Suspense fallback={<DesktopOpening />}>{surface === 'desktop' ? <DesktopDevicesRoute /> : <WebDevicesRoute />}</Suspense>} />
        <Route path="/workspaces" element={<WorkspacesPage />} />
        <Route path="/workspaces/new" element={<NewWorkspaceRoute />} />
        <Route path="/relay-account" element={<Suspense fallback={<DesktopOpening />}><RelayAccountPage /></Suspense>} />
        <Route path="/schedules" element={<Suspense fallback={<DesktopOpening />}><SchedulesPage /></Suspense>} />
        <Route path="/desktop/orgs" element={<Suspense fallback={<DesktopOpening />}><OrgsPage /></Suspense>} />
        <Route path="/desktop/orgs/:orgId" element={<Suspense fallback={<DesktopOpening />}><OrgsPage /></Suspense>} />
        <Route path="/desktop/orgs/:orgId/sandboxes/:sandboxId" element={<Suspense fallback={<DesktopOpening />}><OrgsPage /></Suspense>} />
        <Route path="/desktop/projects/:projectId" element={<Suspense fallback={<DesktopOpening />}><ProjectPage /></Suspense>} />
        <Route path="/relay-devices" element={<DevicesEntryRoute />} />
        <Route path={SHARE_PENDING_PATH} element={<SharePendingPage />} />
        <Route path="/relay-settings" element={<Suspense fallback={<DesktopOpening />}><RelaySettingsPage /></Suspense>} />
        <Route path="/threads" element={<ThreadsPage />} />
        <Route path="/threads/import" element={<Suspense fallback={<DesktopOpening />}><ThreadImportPage /></Suspense>} />
        <Route path="/threads/new" element={<NewThreadRoute />} />
        <Route path="/threads/:id" element={<ThreadRoutePluginScope><ThreadDetailPage /></ThreadRoutePluginScope>} />
        <Route path="/devices/:relayDeviceId/workspaces" element={<WorkspacesPage />} />
        <Route path="/devices/:relayDeviceId/workspaces/new" element={<NewWorkspaceRoute />} />
        <Route path="/devices/:relayDeviceId/threads" element={<ThreadsPage />} />
        <Route path="/devices/:relayDeviceId/threads/import" element={<Suspense fallback={<DesktopOpening />}><ThreadImportPage /></Suspense>} />
        <Route path="/devices/:relayDeviceId/threads/new" element={<NewThreadRoute />} />
        <Route path="/devices/:relayDeviceId/threads/:id" element={<ThreadRoutePluginScope><ThreadDetailPage /></ThreadRoutePluginScope>} />
        <Route
          path="*"
          element={
            <Navigate
              to={relayModeActive() ? devicesHref() : '/workspaces'}
              replace
            />
          }
        />
      </Route>
    </Routes>
    <SiteInboxNotice key={accountRevision} />
  </>);
}

export function App() {
  const surface = useHostSurface();
  const { locale: i18nLocale } = useI18n();
  const [themeMode, setThemeMode] = useState<ThemeMode>(() => readInitialThemeMode());
  const [systemTheme, setSystemTheme] = useState<'light' | 'dark'>(() =>
    systemThemePreference(),
  );
  const themeRegistry = useThemeRegistry();
  const appliedTheme = themeRegistry.applied;
  // A single-mode pack fixes the color mode while it is applied; the user's
  // setting stays stored and returns with a pack that has both modes.
  const effectiveTheme = effectiveColorMode(themeMode === 'system' ? systemTheme : themeMode, themeRegistry);
  // The mode the shells show (`data-theme-mode` selects their palettes too).
  const shownThemeMode: ThemeMode = themeRegistry.fixedMode ?? themeMode;

  useEffect(() => {
    if (typeof window === 'undefined' || typeof window.matchMedia !== 'function') {
      return;
    }

    const mediaQuery = window.matchMedia('(prefers-color-scheme: dark)');
    const update = () => {
      setSystemTheme(mediaQuery.matches ? 'dark' : 'light');
    };

    update();
    if (typeof mediaQuery.addEventListener === 'function') {
      mediaQuery.addEventListener('change', update);
    } else {
      mediaQuery.addListener(update);
    }
    return () => {
      if (typeof mediaQuery.removeEventListener === 'function') {
        mediaQuery.removeEventListener('change', update);
      } else {
        mediaQuery.removeListener(update);
      }
    };
  }, []);

  useEffect(() => {
    if (typeof window === 'undefined') {
      return;
    }

    window.localStorage.setItem(THEME_STORAGE_KEY, themeMode);
  }, [themeMode]);

  useLayoutEffect(() => {
    const root = document.documentElement;
    root.dataset.themeMode = shownThemeMode;
    root.dataset.themeEffective = effectiveTheme;
    root.style.colorScheme = effectiveTheme;
    document
      .querySelector<HTMLMetaElement>('meta[name="theme-color"]')
      ?.setAttribute('content', themeChromeColor(effectiveTheme));
    // index.html paints this before the next load; keep the page behind the app
    // in the same colour after a theme change too.
    const background = getComputedStyle(root).getPropertyValue('--theme-bg').trim();
    if (background) root.style.backgroundColor = background;
    try {
      localStorage.setItem('pockymoe.paint', JSON.stringify({ effective: effectiveTheme, fixed: Boolean(themeRegistry.fixedMode), background }));
    } catch { /* Private browsing: the next load paints the default first. */ }
  }, [effectiveTheme, shownThemeMode, appliedTheme, themeRegistry.fixedMode]);

  return (
    <div className="theme-shell">
      {/* Desktop owns preparation transitions; cached returns must commit before
          paint instead of being deferred by BrowserRouter's default transition. */}
      <BrowserRouter basename={webBase} {...(surface === 'desktop' ? { useTransitions: false } : {})}>
        <DesktopFrameBoundary effectiveTheme={effectiveTheme}>
        <WorkspaceDocumentNavigationGuard>
        <DocumentTitleUpdater />
        <AccountUnlockPrompt />
        <QuietEnrollment />
        <SharePendingRedirect />
          <Routes>
            <Route path="/shared" element={<Suspense fallback={<DesktopOpening />}><SharedInvitePage /></Suspense>} />
            <Route path="/devices/:deviceId/ports/:mappingId" element={<RelayGate><PortPreviewPage /></RelayGate>} />
            <Route path="/s/:id" element={<Suspense fallback={<DesktopOpening />}><PublicThreadPage /></Suspense>} />
            <Route path="/relay-guide" element={<Suspense fallback={<DesktopOpening />}><RelayGuidePage /></Suspense>} />
            <Route path="/help" element={<Suspense fallback={<DesktopOpening />}><HelpPage /></Suspense>} />
            <Route path="/help/:topic" element={<Suspense fallback={<DesktopOpening />}><HelpPage /></Suspense>} />
            <Route path="/relay-portal" element={<RelayPortalPage />} />
            <Route path="/relay-admin" element={<Suspense fallback={null}><RelayAdminPage /></Suspense>} />
            <Route
              path="/*"
              element={
                <SupervisorAccessGate>
                  <SupervisorRoutes
                    themeMode={shownThemeMode}
                    setThemeMode={setThemeMode}
                    effectiveTheme={effectiveTheme}
                  />
                </SupervisorAccessGate>
              }
            />
          </Routes>
        </WorkspaceDocumentNavigationGuard>
        </DesktopFrameBoundary>
      </BrowserRouter>
    </div>
  );
}

/** Shared access its recipient has not accepted refuses every request under
    it; the first refusal takes them to the invitation. */
function SharePendingRedirect() {
  const navigate = useNavigate();
  const location = useLocation();
  const onPendingPage = location.pathname === SHARE_PENDING_PATH;
  useEffect(() => onSharePending(share => {
    if (!onPendingPage) navigate(sharePendingHref(share));
  }), [navigate, onPendingPage]);
  return null;
}

/** Status text for a wait that is usually too short to read: the page stays a
    plain background unless the wait passes half a second. */
function DelayedText({ children }: { children: ReactNode }) {
  const [shown, setShown] = useState(false);
  useEffect(() => {
    const timer = window.setTimeout(() => setShown(true), 500);
    return () => window.clearTimeout(timer);
  }, []);
  return shown ? <>{children}</> : null;
}
