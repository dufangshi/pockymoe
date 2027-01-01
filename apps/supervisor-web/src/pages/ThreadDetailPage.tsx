import { useHandoffModelNames } from './useHandoffModelNames';
import { insertThreadTurns } from '@pockymoe/shared';
import { changePath, FileChangesContext, type PromptQuote, type QuoteScope, type SearchMode } from '@pockymoe/thread-ui';
import { useSendQuotes } from './useSendQuotes';
import { useThreadChangesStore } from '../lib/threadChanges';
import type { RespondThreadActionRequestInput } from '@pockymoe/shared';
import { RewindDialog } from '../components/git/RewindDialog';
import { RelayUserMenu } from '../components/RelayUserMenu';
import { SiteInboxTrigger } from '../components/inbox/SiteInboxTrigger';
import { useRetainedRouteActive } from '../desktop/context';
import { getThreadCaches, hasPreparedThread, rememberThreadDetail, setPinnedThreadCacheKeys } from './threadCaches';
import { useDesktopSurface, useDesktopWorkbench } from '../desktop/context';
import { TurnNotification } from '../components/TurnNotification';
import { useBrowserStateKey } from '../lib/browserStateScope';
import { TRANSCRIPT_PREFERENCE_EVENT } from '../lib/transcriptPreferences';
import { SupervisorHeartbeat, SUPERVISOR_HEARTBEAT_TIMEOUT_MS } from '../lib/supervisorHeartbeat';
import { appUrl } from '../lib/webBase';
import { devicesHref } from '../lib/devicesRoute';
import { workbenchUrls } from '../lib/workbenchUrls';
import { HostFeatureGate, useHostCapabilities, useHostScope, UnscopedOnly } from '../lib/hostCapabilities';
import { useThreadDrafts, useThreadDraftTitle } from './useThreadDrafts';
import { useWorkbenchReference } from './useWorkbenchReference';
import { WorkbenchThreadPicker } from '../components/WorkbenchThreadPicker';
import { WorkbenchTerminal, terminalTargetKey, type TerminalOpenRequest } from '../components/WorkbenchTerminal';
import { WorkbenchReferencePane } from '../components/WorkbenchReferencePane';
import { SideChatsControl } from '../components/SideChatsControl';
import { SideChatOpeningPane } from '../components/SideChatOpeningPane';
import { sideChatParent, useSideChat } from './useSideChat';
import { useQuickAsk } from './useQuickAsk';
import { QuickAskPanel } from '../components/QuickAskPanel';
import { QuickAskChip, quickAskStatus } from '../components/QuickAskChip';
import { WorkbenchCollaboration } from '../components/WorkbenchCollaboration';
import { FileAskBar } from '../components/FileAskBar';
import { translate, useI18n } from '@pockymoe/thread-ui/i18n';
import { DeviceMonitor } from '../components/DeviceMonitor';
import { TourLauncherButton } from '../components/onboarding/TourProvider';
import { HarnessSettingsDialog, HarnessSettingsFields } from '../components/HarnessSettingsDialog';
import { DshPluginPanel, type DshConsoleTarget, type DshPanelAction, type DshPanelResult } from '../components/DshHarnessPanel';
import { ConversationSearch } from '../components/ConversationSearch';
import { searchHitHref } from '../components/usePageSearch';
import { useSearchMessages } from '../components/searchMessages';
import { detailActivity, useWorkbenchNavigation, workbenchThreadStatus } from './useWorkbenchNavigation';
import {
  beginOpeningThread,
  finishOpeningThread,
  isOpeningThread,
  threadKeyFromHref,
  useOpeningThread,
} from '../lib/openingThread';
import { useThreadDirectory } from './useThreadDirectory';
import { useScopedState } from './useScopedState';
import { settingsError, takeAutoApprovalNote } from '../lib/autoApproval';
import { useOptimisticAttachmentPreviews } from './useOptimisticAttachmentPreviews';
import { getInitialThreadFollowTail, ImageFallbackProvider, ImageRecoveryProvider, ImageDiagnosisProvider } from '@pockymoe/thread-ui';
import { diagnoseChatImage } from '../lib/chatImageDiagnosis';
import { refreshSubscriptionUsage, useSubscriptionUsage } from './useSubscriptionUsage';
import { useComposerBranch } from './useComposerBranch';
import { useThreadFileSearch } from './useThreadFileSearch';
import { useThreadTabStatus } from '../lib/useThreadTabStatus';
import { DeviceEncryptionStatus, useConnectionDownShown } from '../components/DeviceEncryptionStatus';
import { ThreadPublicLinks } from '../components/ThreadPublicLinks';
import { useThreadShares, type ThreadShareTarget } from '../components/ThreadShareDialog';
import { ThreadWatchesControl } from '../components/ThreadWatchesControl';
import { ThreadSourceLinksControl } from '../components/git/pr/ThreadSourceLinksControl';
import { visibleWebPanels } from '../components/webPanels';
import { useThreadInspector, type FileView } from '../components/ThreadInspector';
import { ArtifactView } from '../components/ArtifactView';
import { requestThreadPageCatalog, seedRoutePageContext } from './threadPageCatalog';
import { useModelPickerSource } from './useModelPickerSource';
import { composerAgentLabel } from './threadAgentLabel';
import { ThreadSubagentsControl } from '../components/ThreadSubagentsControl';
import { PortMappingsControl } from '../components/PortMappingsControl';
import { announcePortsChanged } from '../lib/portMappingCount';
import { VsCodeOpenLink } from '../components/VsCodeOpenLink';
import { startTransition, useCallback, useContext, useEffect, useMemo, useRef, useState, type SetStateAction } from 'react';
import { useLocation, useNavigate, useParams } from 'react-router-dom';
import { Download, Link2, MessageCircleQuestion, MonitorSmartphone, Puzzle, Users } from 'lucide-react';

import { RecentThreadMenu } from '../components/RecentThreadMenu';
import {
  AgentProviderCapabilitiesDto,
  AgentBackendManagementSchemaDto,
  AgentRuntimeStatusDto,
  ModelOptionDto,
  RelayEffectiveAccessDto,
  SupervisorSocketServerEnvelope,
  ThreadDetailDto,
  ThreadLivePlanDto,
  ThreadHistoryItemDto,
  ThreadDto,
  ThreadEventEnvelope,
  ThreadTurnPriceEstimateDto,
  ThreadTurnTokenUsageDto,
  truncateAutoThreadTitle,
} from '../../../../packages/shared/src/index';
import { appSettingsSections, useAppSettingsChrome } from '../components/AppShellSettingsDialog';
import { IndexedDeviceSwitcher } from '../components/DeviceSwitcher';
import { ThreadFiles } from '../components/ThreadFiles';
import { DeliveryCards } from '../components/DeliveryCards';
import { shouldPresent, useDeliveries, visualFile, type Delivery } from '../lib/deliveries';
import { buildComposerAttachmentDrafts, getDirtyWorkspaceDocumentCount, relativeWorkspacePath, resolveModelSupportsImages } from '@pockymoe/thread-ui';
import { ThreadProjectBadge } from '../components/projects/ThreadProjectBadge';
import { ThreadProfileChip, threadProfileComposer, useThreadProfile } from '../components/deviceSetup/ThreadProfile';
import { ThreadProjectMail } from '../components/projects/ThreadProjectMail';
import { DesktopStoreContext } from '../desktop/data/context';
import { OpenFullPageButton } from '../components/OpenFullPageButton';
import { useAppShellNav } from '../components/AppShellNavContext';
import {
  ConfirmDialog,
  ErrorMark,
  confirmWorkspaceDocumentLeave,
  LongTextDialog,
  ThreadActionsDialog,
  createSubagentDirectory,
  SubagentDirectoryContext,
  ThreadDetailSurface,
  ThreadPluginScope,
  ThreadPluginsControl,
  useWorkbenchPresentation,
  splitShown,
  ThreadShellPanel,
  ThreadTimeline,
  type ThreadShellControlState,
  type ThreadShellPanelHandle,
  type ThreadComposerProps,
  type ThreadContextInspector,
  type ThreadTimelineProps,
  type ThreadGraphWorkspaceFeatures,
} from '@pockymoe/thread-ui';
import {
  navigationStatusLabel,
  themeAgentName,
  threadAgentKey,
  threadStatusLabel,
  threadThemeAgentKey,
  type ThreadOpeningMeta,
} from '@pockymoe/thread-ui';
import { closeFilesPatch, openFilesPatch, permissionModeOf, promptHistoryFromTurns, usePlugins } from '@pockymoe/thread-ui';
import {
  isInvisibleThreadError,
  sendWasNotAnswered,
  ApiError,
  compactThread,
  fetchThreadContext,
  fetchThreadContextSteps,
  connectSupervisorEvents,
  connectShellSocket,
  createThreadShell,
  disconnectThread,
  deleteThread,
  fetchThreadCapabilitySnapshot,
  postThreadHarnessAction,
  dshConsoleUrl,
  fetchThreadModels,
  fetchThreadGroup,
  fetchProviderHostFile,
  fetchRelayAccess,
  fetchRelayPortal,
  fetchRelaySession,
  fetchThreadHistoryItemDetail,
  fetchThreadTurnDetail,
  fetchThreadTurnOutline,
  fetchThreadShellState,
  fetchSupervisorHealth,
  fetchThreads,
  canReadLinkedFiles,
  fetchThreadDetail,
  fetchThreadDelivery,
  interruptThread,
  respondToThreadRequest,
  resumeThread,
  relayModeActive,
  relaySharingActive,
  sendThreadPrompt,
  type PromptAttachmentUpload,
  type SendThreadPromptRequestInput,
  updateThread,
  updateShell,
  updateProviderHostFile,
  updateThreadSettings,
  terminateShell,
  buildThreadImageAssetUrl,
  refreshChatImageUrl,
  recoverChatImage,
  cancelPendingSteer,
  resumePendingPrompt,
  setUsageLimitResume,
  steerPendingPrompt,
  steerSubmittedPrompt,
  threadPluginAdapter,
  isConnectionError,
} from '../lib/api';
import { canUseTerminal, filesConfinedToWorkspace, newThreadScope, searchesDevice, TERMINAL_PLUGIN_ID, workspaceShare } from '../lib/shareRules';
import {
  appendLiveAgentDeltaToItems,
  appendLatestTurns,
  applyLiveItemTimestampsToTurns,
  applyTurnSettlement,
  createClientRequestId,
  findMaterializedOptimisticTurn,
  findTurnWithUserMessage,
  getReasoningEffortAvailability,
  isThreadActionRequest,
  mergeGoalHistory,
  mergeLiveHistoryItem,
  mergeMonotonicThreadDetail,
  mergePendingRequestIntoDetail,
  mergePendingRequests,
  latestLivePlan,
  mergeThreadGroup,
  mergeThreadIntoList,
  mergeTurnTokenUsage,
  normalizeGoalHistory,
  prependTurns,
  reconcileLiveItemsWithDetail,
  appendManualCompaction,
  mergeThreadContextUsage,
  resolveThreadContextUsage,
  removePendingRequestFromDetail,
  requestIsGone,
  turnHasPhotoAttachment,
  promptHasPhotoPlaceholder,
  turnHasUserMessage,
} from './threadDetailModel';
import {
  currentRelayDeviceIdFromPath,
  currentThreadHref,
  threadHref,
  currentThreadsHref,
  relayDeviceIdFromPath,
  threadIdFromPath,
  workspacesHref,
} from '../lib/relayRoutes';
import { useMediaQuery } from '../lib/useMediaQuery';
import { useMobileComposerLayout } from './useMobileComposerLayout';
import { useThreadAuxiliaryActions } from './useThreadAuxiliaryActions';
import { useThreadListPolling } from './useThreadListPolling';
import { useEventDrivenRefresh } from '../lib/useEventDrivenRefresh';
import { useAttachmentUploads } from '../lib/threadUploads';
import { useThreadView } from '../lib/threadView';
import { announceHarnessRuntimeEvent } from '../lib/harnessRuntimeEvents';
import { useFileTabs } from './useFileTabs';
import { useThreadWorkspaceAdapter } from './useThreadWorkspaceAdapter';
import { useCreateWindows } from '../components/create/CreateWindows';

const INITIAL_DETAIL_TURN_PAGE_SIZE = 3;
// Paging back: ten turns a step, so a long thread does not take fifty clicks.
const DETAIL_TURN_PAGE_SIZE = 10;
const SUPERVISOR_SOCKET_RECONNECT_DELAY_MS = 1_000;
const SUPERVISOR_HEALTHCHECK_INTERVAL_MS = 2_000;
const SUPERVISOR_CONNECTION_STALE_MS = SUPERVISOR_HEARTBEAT_TIMEOUT_MS;
/** Summary re-read while a turn runs and no socket delivers its events. */
const ACTIVE_THREAD_REFRESH_INTERVAL_MS = 3_000;
/** Capability snapshot fallback; events and connection changes refresh it sooner. */
const CAPABILITY_FALLBACK_REFRESH_MS = 60_000;
/** ACP agents announce commands shortly after a session opens. */
const CAPABILITY_SETTLE_DELAYS_MS = [1_500, 6_000];
/** Turn end without a following thread.updated (older Supervisors). */
const TURN_END_REFRESH_GRACE_MS = 1_500;
const DETAIL_REFRESH_COALESCE_MS = 150;
// Other threads' events that change what the thread list shows.
const THREAD_LIST_EVENT_TYPES = new Set([
  'thread.turn.started',
  'thread.turn.completed',
  'thread.turn.failed',
  'thread.updated',
]);
// Current-thread events after which the capability snapshot may differ.
const CAPABILITY_EVENT_TYPES = new Set([
  'thread.harness.ready',
  'thread.turn.started',
  'thread.turn.completed',
  'thread.turn.failed',
  'thread.updated',
  'thread.collaboration.updated',
]);
const isPendingSteerUpdate = (event: ThreadEventEnvelope) =>
  event.type === 'thread.updated' && event.payload.reason === 'pending_steer_updated';
const threadIsActive = (detail: ThreadDetailDto | null) =>
  Boolean(detail && (detail.thread.activeTurnId != null || detail.thread.status === 'running' || detail.thread.status === 'recovering'));
const SOCKET_CONNECTING = 0;

const SOCKET_OPEN = 1;
const SOCKET_CLOSED = 3;
const EMPTY_ACTIVITY_NOTES: NonNullable<ThreadDetailDto['activityNotes']> = [];
const EMPTY_PENDING_STEERS: NonNullable<ThreadDetailDto['pendingSteers']> = [];
const RECENT_PREPARE_ERROR_TTL_MS = 5_000;
const RELAY_ACCESS_RETRY_DELAYS_MS = [500, 1_500, 4_000] as const;
export { hasPreparedThread } from './threadCaches';

function loadRelayAccess(
  caches: ReturnType<typeof getThreadCaches>,
  deviceId: string,
  threadId: string,
): Promise<RelayEffectiveAccessDto> {
  const key = `${deviceId}:${threadId}`;
  let pending = caches.pendingRelayAccess.get(key);
  if (!pending) {
    pending = fetchRelayAccess({ deviceId, threadId })
      .then(access => {
        caches.recentRelayAccess.set(key, access);
        return access;
      })
      .catch(caught => {
        caches.recentRelayAccess.delete(key);
        throw caught;
      })
      .finally(() => {
        if (caches.pendingRelayAccess.get(key) === pending) {
          caches.pendingRelayAccess.delete(key);
        }
      });
    caches.pendingRelayAccess.set(key, pending);
  }
  return pending;
}

/** Prime the existing bounded detail cache before revealing an unseen thread.
 * Bounded callers commit early if this takes longer than the 200ms threshold;
 * failures are recorded once so an early-settled error reaches the error view
 * without firing a duplicate request. */
export function prepareDesktopThread(threadId: string, deviceId: string | null) {
  const caches = getThreadCaches();
  const { recentThreadDetails, pendingThreadDetails, navigationPreparedKeys, recentPrepareErrors } = caches;
  const key = `${deviceId ?? 'local'}:${threadId}`;
  if (deviceId && relaySharingActive() && !caches.recentRelayAccess.has(key)) {
    void loadRelayAccess(caches, deviceId, threadId).catch(() => {});
  }
  if (recentThreadDetails.has(key)) {
    recentPrepareErrors.delete(key);
    return Promise.resolve();
  }
  recentPrepareErrors.delete(key);
  let pending = pendingThreadDetails.get(key);
  if (!pending) {
    pending = fetchThreadDetail(threadId, { limit: INITIAL_DETAIL_TURN_PAGE_SIZE }, deviceId);
    pendingThreadDetails.set(key, pending);
  }
  navigationPreparedKeys.add(key);
  return pending
    .then(detail => {
      recentPrepareErrors.delete(key);
      caches.freshlyPreparedKeys.add(key);
      rememberThreadDetail(caches, key, detail);
    }, cause => {
      recentPrepareErrors.set(key, { error: cause, at: Date.now() });
      throw cause;
    })
    .finally(() => {
      if (pendingThreadDetails.get(key) === pending) pendingThreadDetails.delete(key);
      navigationPreparedKeys.delete(key);
    });
}
const UNAVAILABLE_AGENT_CAPABILITIES: AgentProviderCapabilitiesDto = {
  sessions: {
    list: false,
    read: false,
    resume: false,
    importLocal: false,
    load: false,
    close: false,
    delete: false,
  },
  turns: {
    start: false,
    streamInput: false,
    steer: false,
    interrupt: false,
    compact: false,
  },
  branching: {
    fork: false,
    hardRollback: false,
    resumeAt: false,
    rewindFiles: false,
  },
  controls: {
    planMode: false,
    permissionRequests: false,
    sandboxMode: false,
    performanceMode: false,
    goals: false,
  },
  management: {
    models: false,
    mcpStatus: false,
    skills: false,
    hooks: false,
    hookTrust: false,
    hostConfigFiles: false,
    providerSettings: false,
  },
  usage: {
    contextWindow: false,
    tokenUsage: false,
    costUsd: false,
  },
};
const SUPERVISOR_WORKSPACE_FEATURES: ThreadGraphWorkspaceFeatures = {
  workspace: true,
  toolUsage: false,
  guide: false,
  threadGraph: false,
  extensions: false,
  defaultTab: 'workspace',
};

function actionErrorMessage(caught: unknown, fallback: string) {
  return caught instanceof ApiError
    ? caught.payload.message
    : caught instanceof Error
      ? caught.message
      : fallback;
}

function relayThreadAccessLabel(access: RelayEffectiveAccessDto['threadAccess']) {
  return access === 'read' ? translate("workbench.viewOnly") : translate("workbench.collaborator");
}

function relayWorkspaceAccessLabel(access: RelayEffectiveAccessDto['workspaceAccess']) {
  switch (access) {
    case 'write':
      return translate("workbench.workspaceWrite");
    case 'read':
      return translate("workbench.workspaceRead");
    case 'none':
    default:
      return translate("workbench.noWorkspace");
  }
}

type RealtimeConnectionStatus =
  | 'checking'
  | 'connected'
  | 'reconnecting'
  | 'offline';


interface RealtimeConnectionSnapshot {
  status: RealtimeConnectionStatus;
  browserOnline: boolean;
  healthOk: boolean;
  socketOpen: boolean;
  lastHealthyAt: string | null;
}

interface OptimisticTurnState {
  id: string;
  serverTurnId: string | null;
  startedAt: string;
  status: 'sending' | 'inProgress' | 'completed' | 'interrupted' | 'failed' | 'recovering';
  error: string | null;
  prompt: string;
  attachmentPreviews: OptimisticAttachmentPreview[];
  model: string | null;
  reasoningEffort: ThreadDetailDto['thread']['reasoningEffort'];
  reasoningEffortAvailable: boolean | null;
  tokenUsage: ThreadTurnTokenUsageDto | null;
  priceEstimate: ThreadTurnPriceEstimateDto | null;
  /** The request that started it: its row in the server's queue is this turn. */
  clientRequestId?: string | null;
}

interface OptimisticAttachmentPreview {
  path: string;
  url: string;
}

interface OptimisticSteerState {
  id: string;
  clientRequestId: string;
  turnId: string;
  prompt: string;
  createdAt: string;
  status: 'steering' | 'accepted';
  /** Steered into the running turn, or queued after it. */
  delivery: 'steer' | 'continuation';
}

/** The server holds a sent prompt as it was meant: a steer only once its row is
    a steer (it is accepted as a queued row first, then steered). Until then the
    page keeps showing its own copy, in the place the prompt is going. */
function steerAcknowledged(steer: OptimisticSteerState, rows: ThreadDetailDto['pendingSteers']) {
  return (rows ?? []).some(row => row.clientRequestId === steer.clientRequestId
    && (steer.delivery === 'continuation' || row.delivery === 'steer'));
}

interface WorkspaceFocusPathRequest {
  path: string;
  view?: FileView;
  refresh?: boolean;
  source?: boolean;
  line?: number;
  requestId: number;
}

type PendingThreadSettings = Partial<
  Pick<
    ThreadDto,
    'model' | 'reasoningEffort' | 'fastMode' | 'collaborationMode' | 'sandboxMode' | 'approvalMode'
  >
>;

function photoPlaceholderPath(placeholder: string) {
  return placeholder.match(/^\[PHOTO\s+([^\]]+)\]$/)?.[1]?.trim() ?? null;
}

function buildOptimisticAttachmentPreviews(
  attachments: PromptAttachmentUpload[] | undefined,
): OptimisticAttachmentPreview[] {
  if (!attachments?.length || typeof URL.createObjectURL !== 'function') {
    return [];
  }

  return attachments.flatMap((attachment) => {
    if (attachment.kind !== 'photo') {
      return [];
    }

    const path = photoPlaceholderPath(attachment.placeholder);
    if (!path) {
      return [];
    }

    return [
      {
        path,
        url: URL.createObjectURL(attachment.file),
      },
    ];
  });
}

function relativeWorkspaceLinkPath(path: string, workspaceAbsPath: string) {
  const normalizedPath = path.trim().replace(/\\/g, '/').replace(/\/+$/, '');
  const normalizedRoot = workspaceAbsPath.trim().replace(/\\/g, '/').replace(/\/+$/, '');
  if (!normalizedPath) {
    return null;
  }
  if (!normalizedPath.startsWith('/')) {
    return normalizedPath.replace(/^\.\/+/, '').replace(/^\/+/, '');
  }
  if (normalizedPath === normalizedRoot) {
    return '';
  }
  const rootPrefix = `${normalizedRoot}/`;
  if (!normalizedPath.startsWith(rootPrefix)) {
    return null;
  }
  return normalizedPath.slice(rootPrefix.length);
}

function threadConnectionSummary(isLoaded: boolean, connection: RealtimeConnectionSnapshot) {
  if (!isLoaded) {
    return translate("workbench.threadDisconnected");
  }

  switch (connection.status) {
    case 'connected':
      return translate("workbench.realtimeUpdatesConnected");
    case 'reconnecting':
      return translate("workbench.realtimeUpdatesReconnecting");
    case 'offline':
      return translate("workbench.browserOffline");
    case 'checking':
      return translate("workbench.checkingRealtimeConnection");
  }
}

const TERMINAL_OPEN_KEY = 'remote-codex.terminal-open:';

/** Per browser tab, so a reload restores an open terminal without reopening it elsewhere. */
function readTerminalOpen(routeKey: string) {
  try { return sessionStorage.getItem(TERMINAL_OPEN_KEY + routeKey) === '1'; } catch { return false; }
}

function writeTerminalOpen(routeKey: string, open: boolean) {
  try {
    if (open) sessionStorage.setItem(TERMINAL_OPEN_KEY + routeKey, '1');
    else sessionStorage.removeItem(TERMINAL_OPEN_KEY + routeKey);
  } catch { /* Optional preference. */ }
}


function detailIsRouteThread(detail: { thread: { id: string } } | null, id: string | undefined) {
  return Boolean(detail && id && detail.thread.id === id);
}

export function ThreadDetailPage() {
  const caches = getThreadCaches();
  const routeActive = useRetainedRouteActive();
  const routeActiveRef = useRef(routeActive); routeActiveRef.current = routeActive;
  const { recentThreadDetails, pendingThreadDetails, navigationPreparedKeys, freshlyPreparedKeys, recentPrepareErrors, recentRelayAccess, lastThreadLists } = caches;
  const hostScope = useHostScope();
  const { locale: i18nLocale } = useI18n();
  const { id = '' } = useParams();
  const subagentDirectory = useMemo(() => createSubagentDirectory(), [id]);
  const activeThreadIdRef = useRef(id);
  activeThreadIdRef.current = id;
  const location = useLocation();
  const relayRouteDeviceId = relayDeviceIdFromPath(location.pathname);
  const routeKey = `${relayRouteDeviceId ?? 'local'}:${id}`;
  const activeRouteRef = useRef(routeKey);
  activeRouteRef.current = routeKey;
  const applyDetailResponseRef = useRef<
    (
      detail: ThreadDetailDto,
      options?: { fromResume?: boolean; authoritative?: boolean; askedAt?: number },
    ) => boolean
  >(() => false);
  // Warm a thread on this device before it opens (a pressed row, a dock swipe
  // away), so the switch paints its conversation instead of a spinner.
  const prefetchingRef = useRef(new Set<string>());
  const prefetchThread = useCallback((href: string) => {
    if (!routeActiveRef.current) return;
    const threadId = threadIdFromPath(href);
    if (!threadId || threadId === id || relayDeviceIdFromPath(href) !== (relayRouteDeviceId ?? null)) return;
    const key = `${relayRouteDeviceId ?? 'local'}:${threadId}`;
    if (recentThreadDetails.has(key) || prefetchingRef.current.has(key)) return;
    prefetchingRef.current.add(key);
    const request = fetchThreadDetail(threadId, { limit: INITIAL_DETAIL_TURN_PAGE_SIZE }, relayRouteDeviceId);
    pendingThreadDetails.set(key, request);
    void request
      .then(detail => { if (!recentThreadDetails.has(key)) rememberThreadDetail(caches, key, detail); })
      .catch(() => { /* Opened normally instead. */ })
      .finally(() => { prefetchingRef.current.delete(key); pendingThreadDetails.delete(key); });
  }, [id, relayRouteDeviceId]);
  const navigate = useNavigate();
  const shellNav = useAppShellNav();
  const plugins = usePlugins();
  const liveOutputBufferRef = useRef('');
  const liveOutputFrameRef = useRef<number | null>(null);
  const supervisorSocketRef = useRef<WebSocket | null>(null);
  const supervisorReconnectTimerRef = useRef<number | null>(null);
  const supervisorHealthInFlightRef = useRef(false);
  const supervisorHealthOkAtRef = useRef<string | null>(null);
  const supervisorHeartbeatRef = useRef(new SupervisorHeartbeat());
  const supervisorBrowserOnlineRef = useRef(
    typeof navigator === 'undefined' ? true : navigator.onLine,
  );
  const supervisorRecoveryPendingRef = useRef(false);
  const shellPanelRef = useRef<ThreadShellPanelHandle | null>(null);
  const composerHostRef = useRef<HTMLDivElement | null>(null);
  const loadRequestIdRef = useRef(0);
  const detailMutationInFlightByRouteRef = useRef(new Map<string, number>());
  const detailMutationChainRef = useRef<Promise<void>>(Promise.resolve());
  const detailRefreshPendingByRouteRef = useRef(new Set<string>());
  const activeDetailLoadRef = useRef<{
    routeKey: string;
    requestId: number;
    limit: number;
    startedAt: number;
  } | null>(null);
  const trailingDetailRefreshRef = useRef<{
    routeKey: string;
    authoritative?: boolean;
  } | null>(null);
  const loadThreadDetailRef = useRef<
    (options?: {
      showLoading?: boolean;
      clearError?: boolean;
      reportError?: boolean;
      fromRetry?: boolean;
      limit?: number;
      authoritative?: boolean;
    }) => Promise<void>
  >(async () => {});
  const detailLoadsInFlightRef = useRef(0);
  const detailLoadStartedAtRef = useRef(0);
  // The socket opened while the first summary was loading: re-read it only if
  // the thread turns out to be running (its events may predate the socket).
  const recheckAfterFirstOpenRef = useRef(false);
  const initialLoadRetriesRef = useRef(0);
  const pageContextRequestIdRef = useRef(0);
  const pageContextProviderRef = useRef<ThreadDto['provider'] | null>(null);
  const terminalTurnPendingRef = useRef<string | null>(null);
  const detailRef = useRef<ThreadDetailDto | null>(null);
  const promptSubmissionOwnerRef = useRef({ routeKey, inFlight: false });
  if (promptSubmissionOwnerRef.current.routeKey !== routeKey)
    promptSubmissionOwnerRef.current = { routeKey, inFlight: false };
  const promptSubmissionOwner = promptSubmissionOwnerRef.current;
  const interruptingRef = useRef(false);
  const pendingThreadSettingsRef = useRef<PendingThreadSettings | null>(null);
  const resolvedRequestIdsRef = useRef<Set<string>>(new Set());
  const requestArrivalsRef = useRef<Map<string, number>>(new Map());
  // A conversation seen recently shows at once on the switch's first render: the
  // workbench (tabs, sidebar, composer) stays mounted and only the conversation
  // changes, with no blank frame between. A fresh one is loaded below as before.
  const [detail, setDetail] = useScopedState<ThreadDetailDto | null>(routeKey, recentThreadDetails.get(routeKey) ?? null);
  const threadListScope = relayRouteDeviceId ?? 'local';
  // A thread switch on another device remounts this page; the tab strip keeps the device's last
  // list until the fresh read answers, so only the highlight moves.
  const [threads, setThreads] = useScopedState<ThreadDto[]>(threadListScope, lastThreadLists.get(threadListScope) ?? []);
  useEffect(() => { lastThreadLists.set(threadListScope, threads); }, [threadListScope, threads]);
  // The first read of the thread list on this device has answered (or failed).
  const [threadListSettled, setThreadListSettled] = useScopedState(relayRouteDeviceId ?? 'local', false);
  detailRef.current = detail;
  const [modelOptions, setModelOptions] = useState<ModelOptionDto[]>([]);
  const [agentOptions, setAgentOptions] = useState<ModelOptionDto[]>([]);
  const [status, setStatus] = useState<AgentRuntimeStatusDto | null>(null);
  const [backendCapabilities, setBackendCapabilities] = useState<AgentProviderCapabilitiesDto | null>(null);
  const [negotiatedImageCapable, setNegotiatedImageCapable] = useState<boolean | null>(null);
  const subscriptionUsage = useSubscriptionUsage({
    deviceId: relayRouteDeviceId,
    threadId: id,
    provider: hostScope ? undefined : detail?.thread.provider,
    agentId: detail?.thread.agentId,
  });
  const subscriptionUsageModel = useMemo(() => {
    const modelId = detail?.thread.model ?? null;
    if (!modelId) return null;
    const option = modelOptions.find((entry) => entry.model === modelId) ?? null;
    return { id: modelId, displayName: option?.displayName ?? null };
  }, [detail?.thread.model, modelOptions]);
  const [backendManagementSchema, setBackendManagementSchema] =
    useState<AgentBackendManagementSchemaDto | null>(null);
  const [liveOutput, setLiveOutput] = useState('');
  const [backendProgress, setBackendProgress] = useState<{ threadId: string; turnId: string; receivedAt: string } | null>(null);
  const [livePlan, setLivePlan] = useState<ThreadLivePlanDto | null>(null);
  const [liveItems, setLiveItems] = useState<
    NonNullable<ThreadDetailDto['liveItems']> | null
  >(null);
  const liveItemsRef = useRef<
    NonNullable<ThreadDetailDto['liveItems']> | null
  >(null);
  const [followTail, setFollowTail] = useScopedState(
    routeKey,
    getInitialThreadFollowTail(routeKey),
  );
  const [scrollRequestKey, setScrollRequestKey] = useState(0);
  const [previousTurnScrollRequestKey, setPreviousTurnScrollRequestKey] = useState(0);
  const [nextTurnScrollRequestKey, setNextTurnScrollRequestKey] = useState(0);
  const [canJumpToPreviousTurn, setCanJumpToPreviousTurn] = useState(false);
  const [canJumpToNextTurn, setCanJumpToNextTurn] = useState(false);
  const [loading, setLoading] = useScopedState(routeKey, !recentThreadDetails.has(routeKey));
  const [detailFresh, setDetailFresh] = useScopedState(
    routeKey,
    !recentThreadDetails.has(routeKey) || freshlyPreparedKeys.has(routeKey),
  );
  const [detailRefreshFailed, setDetailRefreshFailed] = useScopedState(routeKey, false);
  const prevRouteActiveRef = useRef(routeActive);
  const returningToCachedRoute =
    routeActive && !prevRouteActiveRef.current && detail?.thread.id === id;
  prevRouteActiveRef.current = routeActive;
  if (returningToCachedRoute && detailFresh) {
    setDetailFresh(false);
    setDetailRefreshFailed(false);
  }
  const [loadingEarlier, setLoadingEarlier] = useState(false);
  const [mutationBusy, setBusy] = useScopedState(routeKey, false);
  const autoConnectionAttempt = useRef<{ key: string; promise: Promise<ThreadDetailDto> | null } | null>(null);
  const [autoConnectingRoute, setAutoConnectingRoute] = useState<string | null>(null);
  const busy = mutationBusy || autoConnectingRoute === routeKey;
  const [activeView, setActiveView] = useState<'chat' | 'shell'>('chat');
  const searchLabels = useSearchMessages();
  // What the search field is open for: this thread (Mod+F) or the palette (Mod+K).
  const [searchMode, setSearchMode] = useState<SearchMode | null>(null);
  const [searchTarget, setSearchTarget] = useState<{ turnId: string; itemId: string; key: number; query?: string }>();
  // Global search opens a message through a shareable, device-scoped deep link.
  // Load only the destination turn, including turns outside the summary page.
  useEffect(() => {
    if (!id || detail?.thread.id !== id) return;
    const params = new URLSearchParams(location.search);
    const turnId = params.get('searchTurn'), itemId = params.get('searchItem'), query = params.get('searchQuery');
    if (!turnId || !itemId) return;
    let cancelled = false;
    void fetchThreadTurnDetail(id, turnId, relayRouteDeviceId).then(turn => {
      if (cancelled) return;
      setDetail(current => current?.thread.id === id ? {
        ...current,
        turns: insertThreadTurns(current.turns.map(existing => existing.id === turnId ? turn : existing), [turn]),
      } : current);
      setSearchTarget({ turnId, itemId, key: Date.now(), ...(query ? { query } : {}) });
    }).catch(caught => { if (!cancelled) setError(caught instanceof Error ? caught.message : searchLabels.openFailed); });
    return () => { cancelled = true; };
  }, [id, detail?.thread.id, location.search]);
  const [actionMode, setActionMode] = useState<'share' | 'link' | 'html'>('share');
  const [workspaceFocusPathRequest, setWorkspaceFocusPathRequest] =
    useScopedState<WorkspaceFocusPathRequest | null>(routeKey, null);
  const [siteRequest, setSiteRequest] = useScopedState<Extract<Delivery, {kind:'site'}> | null>(routeKey, null);
  const terminalPluginEnabled = !hostScope && plugins.getThreadPanels().some(
    (panel) => panel.kind === 'terminal',
  );
  useEffect(() => { if (!terminalPluginEnabled) setActiveView('chat'); }, [terminalPluginEnabled]);

  useEffect(() => {
    liveItemsRef.current = liveItems;
  }, [liveItems]);

  const localShellAdapter = useMemo(
    () => ({
      fetchState: fetchThreadShellState,
      createShell: createThreadShell,
      terminateShell,
      updateShell,
      connectSocket: connectShellSocket,
    }),
    [],
  );
  const getThreadHref = useCallback(
    (threadId: string) => appUrl(currentThreadHref(threadId)),
    [],
  );
  const openThread = useCallback(
    (threadId: string) => {
      const path = currentThreadHref(threadId);
      if (isOpeningThread(path)) return;
      if (!hasPreparedThread(threadId, relayRouteDeviceId)) beginOpeningThread(path);
      navigate(path);
    },
    [navigate, relayRouteDeviceId],
  );
  const { openNewThread: openCreateWindow } = useCreateWindows();
  const openNewThread = useCallback(
    ({ workspaceId }: { workspaceId?: string | null }) => openCreateWindow({ workspaceId: workspaceId ?? null }),
    [openCreateWindow],
  );
  const [harnessSettingsTarget, setHarnessSettingsTarget] = useState<{
    pane: 'primary' | 'reference'; deviceId: string; threadId: string; composerFocusOwner?: string;
  } | null>(null);
  const getThreadImageAssetUrl = useCallback(
    ({ threadId, path, variant }: { threadId: string; path: string; variant?: 'thumbnail' }) =>
      buildThreadImageAssetUrl(threadId, { path, variant }),
    [],
  );
  const [nativeResult, setNativeResult] = useScopedState<{ title: string; text: string } | null>(routeKey, null);
  const [shellControlState, setShellControlState] =
    useState<ThreadShellControlState | null>(null);
  const [pendingShellConnectionToggle, setPendingShellConnectionToggle] =
    useState(false);
  const [settingsBusy, setSettingsBusy] = useScopedState(routeKey, false);
  const [compactBusy, setCompactBusy] = useScopedState(routeKey, false);
  const [compactResult, setCompactResult] = useScopedState<{ message: string; failed?: boolean } | null>(routeKey, null);
  useEffect(() => {
    if (!compactResult || compactResult.failed) return;
    const timer = window.setTimeout(() => setCompactResult(null), 4500);
    return () => window.clearTimeout(timer);
  }, [compactResult, setCompactResult]);
  const attachmentUploads = useAttachmentUploads(id ?? null, undefined);
  const [respondingRequestId, setRespondingRequestId] = useScopedState<string | null>(routeKey, null);
  const [realtimeConnection, setRealtimeConnection] =
    useState<RealtimeConnectionSnapshot>({
      status: supervisorBrowserOnlineRef.current ? 'checking' : 'offline',
      browserOnline: supervisorBrowserOnlineRef.current,
      healthOk: false,
      socketOpen: false,
      lastHealthyAt: null,
    });
  const [optimisticTurn, setOptimisticTurn] = useScopedState<OptimisticTurnState | null>(routeKey, null);
  const [optimisticSteers, setOptimisticSteers] = useScopedState<OptimisticSteerState[]>(routeKey, []);
  useOptimisticAttachmentPreviews(optimisticTurn?.attachmentPreviews);
  const [deletingThread, setDeletingThread] = useState<ThreadDto | null>(null);
  const [deletingThreadBusy, setDeletingThreadBusy] = useState(false);
  const [error, setError] = useScopedState<string | null>(routeKey, null);
  // The agent stopped reviewing approvals itself, so the thread asks first.
  const [autoApprovalEnded, setAutoApprovalEnded] = useScopedState(routeKey, false);
  useEffect(() => { if (takeAutoApprovalNote(id)) setAutoApprovalEnded(true); }, [id, setAutoApprovalEnded]);
  // The last send got no answer, so it may have arrived. Sending the same text
  // again carries the same id, which the Supervisor accepts only once.
  const [sendUnconfirmed, setSendUnconfirmed] = useScopedState(routeKey, false);
  const unconfirmedSend = useRef<{ routeKey: string; prompt: string; attachments: number; clientRequestId: string } | null>(null);
  // A connection failure ("offline", "busy") shown here clears itself once the
  // thread reads again; other errors stay until the next action.
  const connectionErrorRef = useRef<string | null>(null);
  const showConnectionError = (caught: unknown, message: string) => {
    connectionErrorRef.current = isConnectionError(caught) ? message : null;
    setError(message);
  };
  const clearConnectionError = () => {
    const stale = connectionErrorRef.current;
    if (stale === null) return;
    connectionErrorRef.current = null;
    setError(current => (current === stale ? null : current));
  };
  const mcpProviderConfigFileName =
    backendManagementSchema?.hostConfigFiles.find((file) => file.roles?.includes('mcp'))
      ?.name ?? null;
  const {
    exportBusy,
    exportDialogOpen,
    exportTurnsState,
    forkTurnOptionsState,
    goalState,
    handleCreateHook,
    handleExportTranscript,
    handleForkLatest,
    handleForkTurn,
    handleOpenForkTurns,
    handleOpenGoal,
    handleOpenHooks,
    handleOpenMcp,
    handleOpenSkills,
    handleTrustHook,
    handleUntrustHook,
    handleUpdateGoal,
    handleUpdateHook,
    hooksState,
    loadExportTurns,
    mcpState,
    setExportDialogOpen,
    setGoalState,
    skillsState,
  } = useThreadAuxiliaryActions({
    detailRef,
    id,
    navigate,
    setDetail,
    setError,
    setThreads,
  });
  const relayAccessScopeKey =
    relaySharingActive() && relayRouteDeviceId && id
      ? `${relayRouteDeviceId}:${id}`
      : 'local';
  const knownRelayAccess =
    relayAccessScopeKey === 'local' ? undefined : recentRelayAccess.get(relayAccessScopeKey);
  const [relayAccessState, setRelayAccessState] = useScopedState<{
    status: 'idle' | 'loading' | 'ready' | 'failed';
    access: RelayEffectiveAccessDto | null;
    error: string | null;
  }>(
    relayAccessScopeKey,
    relayAccessScopeKey === 'local'
      ? { status: 'idle', access: null, error: null }
      : knownRelayAccess
        ? { status: 'ready', access: knownRelayAccess, error: null }
        : { status: 'loading', access: null, error: null },
  );
  const workbenchNavigation = useWorkbenchNavigation(detail, threads, relayRouteDeviceId, id, { sharesDeviceThreads: true });
  const desktopWorkbench = useDesktopWorkbench(workbenchNavigation);
  const desktopSurface = useDesktopSurface();
  // Once this thread shows, the other open tabs are read one by one in the
  // background, so switching to any of them (any workspace, not only a pointed-at
  // one) paints its conversation at once instead of waiting for the device.
  const pinnedOpenTabKeys = workbenchNavigation.openTabs.map(tab => tab.key).join('\n');
  useEffect(() => {
    setPinnedThreadCacheKeys(pinnedOpenTabKeys ? pinnedOpenTabKeys.split('\n') : []);
  }, [pinnedOpenTabKeys]);
  const openTabHrefs = workbenchNavigation.openTabs
    .filter(tab => !tab.rootKey || tab.rootKey === tab.key)
    .map(tab => tab.href)
    .slice(0, 11)
    .join('\n');
  const threadShown = detail?.thread.id === id;
  useEffect(() => {
    if (!routeActive || !threadShown || !openTabHrefs) return;
    const hrefs = openTabHrefs.split('\n');
    let index = 0;
    let timer = 0;
    const next = () => {
      if (document.visibilityState === 'hidden') { timer = window.setTimeout(next, 2000); return; }
      const href = hrefs[index++];
      if (href === undefined) return;
      prefetchThread(href);
      timer = window.setTimeout(next, 400);
    };
    timer = window.setTimeout(next, 1500);
    return () => window.clearTimeout(timer);
  }, [routeActive, threadShown, openTabHrefs, prefetchThread]);
  // Task senders and a sub-thread's parent read by their titles.
  const describeThread = useThreadDirectory({
    device: relayRouteDeviceId ?? 'local',
    detail,
    threads,
    listSettled: threadListSettled || threads.some(thread => thread.id !== detail?.thread.id),
    workspaceLabel: workbenchNavigation.workspaceLabel,
  });
  const relayDeviceRouteActive =
    relaySharingActive() && Boolean(relayRouteDeviceId);
  const relayAccess = relayAccessState.access;
  const relayAccessPending =
    relayDeviceRouteActive &&
    (relayAccessState.status === 'idle' || relayAccessState.status === 'loading');
  const relayThreadIsOwner =
    !hostScope && (!relayDeviceRouteActive || relayAccess?.kind === 'owner');
  const relayThreadCanControl =
    Boolean(hostScope) || relayThreadIsOwner ||
    (relayAccess?.kind === 'shared' && relayAccess.threadAccess === 'control');
  const relayThreadCanShare =
    relayDeviceRouteActive && relayAccess?.kind === 'owner';
  // Whoever controls the thread reads its analysis, through the page's own device
  // route. Turning it on administers the device, so that link is for its owner.
  // A new inspector means another thread or device, and drops what was read: only
  // those decide its identity, not the shell's handlers.
  const openSettingsSection = useRef(shellNav?.openSettingsSection);
  openSettingsSection.current = shellNav?.openSettingsSection;
  const contextInspector = useMemo<ThreadContextInspector | null>(() => relayThreadCanControl && !hostScope ? {
    load: options => fetchThreadContext(id, options, relayRouteDeviceId),
    loadSteps: () => fetchThreadContextSteps(id, relayRouteDeviceId),
    ...(relayThreadIsOwner ? { openSettings: () => openSettingsSection.current?.('resources'), openUpdate: () => openSettingsSection.current?.('device') } : {}),
  } : null, [hostScope, id, relayRouteDeviceId, relayThreadCanControl, relayThreadIsOwner]);
  // Terminals are the owner's only; no share or grant gets one (docs/account-key-trust.md#sharing).
  const terminalAvailable = terminalPluginEnabled && canUseTerminal(relayAccess, relayDeviceRouteActive);
  const terminalRefused = relayDeviceRouteActive && relayAccess !== null && !canUseTerminal(relayAccess, true);
  useEffect(() => { if (terminalRefused) setActiveView('chat'); }, [terminalRefused]);
  // A share starts threads only with control and that choice; a workspace share only there.
  const newThreadsAllowed = Boolean(hostScope) || newThreadScope(relayAccess, relayDeviceRouteActive).allowed;
  const sharedWorkspaceId = workspaceShare(relayAccess) ? relayAccess.workspaceId : null;
  // Files a reply links to outside the workspace: the owner, or a whole device shared with write access.
  const relayThreadReadsLinkedFiles = relayThreadIsOwner || canReadLinkedFiles(relayAccess);
  const currentWorkspaceId =
    detail?.workspace.id ?? detail?.thread.workspaceId ?? null;
  const [presentationAccount, setPresentationAccount] = useScopedState<string | null>(relayRouteDeviceId ?? 'local', relayDeviceRouteActive ? null : 'local');
  const [presentationDeviceName, setPresentationDeviceName] = useScopedState<string | null>(relayRouteDeviceId ?? 'local', null);
  useEffect(() => {
    if (!relayDeviceRouteActive) return;
    let alive = true;
    void fetchRelaySession().then(session => { if (alive) setPresentationAccount(session.user?.id ?? null); }).catch(() => {});
    void fetchRelayPortal().then(portal => { if (alive) setPresentationDeviceName(portal.devices.find(device => device.id === relayRouteDeviceId)?.name ?? null); }).catch(() => {});
    return () => { alive = false; };
  }, [relayRouteDeviceId, relayDeviceRouteActive, setPresentationAccount, setPresentationDeviceName]);
  // Keep the workspace profile through a primary swap while the route is loading.
  const presentationWorkspace = useRef<{ device: string | null; id: string | null }>({ device: relayRouteDeviceId, id: currentWorkspaceId });
  if (presentationWorkspace.current.device !== relayRouteDeviceId || currentWorkspaceId) presentationWorkspace.current = { device: relayRouteDeviceId, id: currentWorkspaceId };
  const browserStateScope = useBrowserStateKey('remote-codex.presentation.v1');
  const presentationScope = presentationAccount && presentationWorkspace.current.id ? `${browserStateScope}:${JSON.stringify([window.location.origin, presentationAccount, relayRouteDeviceId ?? 'local', presentationWorkspace.current.id])}` : null;
  const workbenchPresentation = useWorkbenchPresentation(presentationScope, routeKey);
  const referenceDevice = workbenchPresentation.value.referenceDeviceId ?? relayRouteDeviceId ?? 'local';
  const referenceAllowed = !hostScope || !workbenchPresentation.value.referenceId || (
    referenceDevice === 'local' && threads.some(thread =>
      thread.id === workbenchPresentation.value.referenceId)
  );
  // A side chat is shown only beside its own thread (docs/side-chats.md).
  const referenceSideParent = sideChatParent(referenceDevice, workbenchPresentation.value.referenceId);
  const referenceOtherSide = Boolean(referenceSideParent) && (referenceSideParent !== id || referenceDevice !== (relayRouteDeviceId ?? 'local'));
  const referenceId = !referenceAllowed || referenceOtherSide || (
    workbenchPresentation.value.referenceId === id && referenceDevice === (relayRouteDeviceId ?? 'local')
  ) ? null : workbenchPresentation.value.referenceId;
  const [focusedPane, setFocusedPane] = useScopedState<'primary' | 'reference'>(`${routeKey}:${referenceDevice}:${referenceId ?? ''}`, 'primary');
  const [storedTerminalOpen, setTerminalOpenState] = useScopedState(routeKey, readTerminalOpen(routeKey));
  const terminalOpen = !hostScope && storedTerminalOpen;
  // One tools drawer: the terminal or the DeepSeek Harness panel.
  const [dshOpen, setDshOpen] = useScopedState(routeKey, false);
  // Restored after a reload; an explicit open also focuses and may create a terminal.
  const setTerminalOpen = useCallback((action: SetStateAction<boolean>) => {
    setTerminalOpenState(current => {
      const next = typeof action === 'function' ? action(current) : action;
      writeTerminalOpen(routeKey, next);
      return next;
    });
  }, [routeKey, setTerminalOpenState]);
  const [terminalOpenRequest, setTerminalOpenRequest] = useState<TerminalOpenRequest | null>(null);
  const [chatDraft, setChatDraft, referenceDraft, setReferenceDraft] = useThreadDrafts(routeKey, `${referenceDevice}:${referenceId ?? ''}`);
  // A files view opened over the split keeps it beside it (and may browse its files).
  const referenceShown = Boolean(referenceId) && splitShown(workbenchPresentation.value);
  // A closed split keeps its reference for reopening but must not keep polling it.
  const referenceController = useWorkbenchReference(referenceDevice, referenceShown ? referenceId : null, relayRouteDeviceId ?? 'local', referenceShown);
  useThreadDraftTitle(routeKey, detail && detail.thread.id === id ? detail.thread.title : threads.find(thread => thread.id === id)?.title);
  useThreadDraftTitle(referenceId ? `${referenceDevice}:${referenceId}` : '', referenceController.detail && referenceController.detail.thread.id === referenceId ? referenceController.detail.thread.title : threads.find(thread => thread.id === referenceId)?.title);
  useEffect(() => {
    if (!hostScope || !referenceId || !referenceController.unavailable) return;
    void workbenchNavigation.onThreadRemoved(`local:${referenceId}`);
    setThreads(previous => previous.filter(thread => thread.id !== referenceId));
    workbenchPresentation.update({ referenceId: null, mode: 'focus' });
  }, [hostScope, referenceId, referenceController.unavailable, workbenchPresentation.update]);
  // The Supervisor keeps displayed harnesses loaded: the primary thread and a
  // split showing a conversation on the same device (the split reports its own
  // device). View-only shares never count.
  const threadView = useThreadView(supervisorSocketRef, [
    ...(relayThreadCanControl ? [id] : []),
    ...(referenceShown && referenceController.canControl && referenceDevice === (relayRouteDeviceId ?? 'local') ? [referenceId!] : []),
  ]);
  const referenceEventRef = useRef(referenceController.onEvent);
  referenceEventRef.current = referenceController.onEvent;
  // A file's own tab covers the conversations; what points into them shows them first.
  const showConversation = useRef<() => void>(() => {});
  const onCompareThread = useCallback((threadId: string) => {
    if (threadId === activeThreadIdRef.current) return;
    if (!confirmWorkspaceDocumentLeave()) return;
    workbenchPresentation.update({ referenceId: threadId, referenceDeviceId: null, mode: 'thread' });
    showConversation.current();
    setFocusedPane('primary');
  }, [workbenchPresentation.update, setFocusedPane]);
  const makeReferencePrimary = () => {
    if (!referenceId) return;
    // The file guard can cancel navigation. Keep reference membership unchanged
    // until that decision succeeds, or cancellation would hide the chosen peer.
    if (!confirmWorkspaceDocumentLeave()) return;
    workbenchPresentation.update({ referenceId: id, referenceDeviceId: relayRouteDeviceId, mode: 'thread' });
    navigate(threadHref(referenceId, referenceDevice === 'local' ? null : referenceDevice), {
      state: { workbenchSwap: { targetDevice: referenceDevice, targetThread: referenceId, referenceId: id, referenceDeviceId: relayRouteDeviceId } },
    });
  };
  // A desktop tab dropped beside the conversation: on the right it opens as the
  // split; on the left it becomes the conversation and this one moves right.
  const splitFromTab = (key: string, side: 'left' | 'right') => {
    const at = key.indexOf(':');
    const device = key.slice(0, at), threadId = key.slice(at + 1);
    if (at < 0 || !threadId || (threadId === id && device === (relayRouteDeviceId ?? 'local'))) return;
    const deviceId = device === 'local' ? null : device;
    if (side === 'right') { selectSplitThread({ deviceId, workspaceId: '', threadId, title: '' }); return; }
    if (!confirmWorkspaceDocumentLeave()) return;
    workbenchPresentation.update({ referenceId: id, referenceDeviceId: relayRouteDeviceId, mode: 'thread' });
    navigate(threadHref(threadId, deviceId), {
      state: { workbenchSwap: { targetDevice: device, targetThread: threadId, referenceId: id, referenceDeviceId: relayRouteDeviceId } },
    });
  };
  const effectiveWorkspaceAccess: 'none' | 'read' | 'write' =
    hostScope ? 'read' : !relayDeviceRouteActive
      ? 'write'
      : relayAccess?.kind === 'owner'
        ? 'write'
        : relayAccess?.kind === 'shared' &&
            // Whole-device grants cover every workspace and have no workspaceId.
            // Resource-scoped grants must still match this workspace explicitly.
            ((relayAccess.scope === 'device' && relayAccess.workspaceScope !== 'selected') ||
              (relayAccess.workspaceId && relayAccess.workspaceId === currentWorkspaceId))
          ? relayAccess.workspaceAccess
          : 'none';
  const appliedSwap = useRef<unknown>(null);
  useEffect(() => {
    const state = location.state as {workbenchSwap?: {targetDevice:string; targetThread:string; referenceId:string; referenceDeviceId:string|null}} | null;
    const swap = state?.workbenchSwap;
    if (!swap || appliedSwap.current === swap || swap.targetDevice !== (relayRouteDeviceId ?? 'local') || swap.targetThread !== id) return;
    appliedSwap.current = swap;
    // Carry the old primary across workspace/device scopes through route state;
    // the presentation hook retains this action while identity is loading.
    workbenchPresentation.update({referenceId:swap.referenceId, referenceDeviceId:swap.referenceDeviceId, mode:'thread'});
    navigate(`${location.pathname}${location.search}${location.hash}`, {replace:true, state:null});
  }, [location.state, location.pathname, location.search, location.hash, relayRouteDeviceId, id, navigate, workbenchPresentation.update]);
  const toolsUseReference = focusedPane === 'reference' && referenceShown;
  // The files' prompt edits the draft of the conversation it sends to, so text
  // typed there is in that composer too; an accepted send clears it.
  const toolsDraft = toolsUseReference ? referenceDraft : chatDraft;
  const setToolsDraft = toolsUseReference ? setReferenceDraft : setChatDraft;
  // The file the files pane shows; a question asked there names it.
  const [toolsFile, setToolsFile] = useState<string | null>(null);
  const sendFromFiles = async (prompt: string) => {
    const { attachments } = toolsDraft;
    const input = { prompt, ...(attachments.length ? { attachments } : {}) };
    if (!toolsUseReference) return handlePrompt(input);
    const sent = await referenceController.send(input);
    if (sent) setReferenceDraft({ prompt: '', attachments: [] });
    return sent;
  };
  const toolsDetail = toolsUseReference ? referenceController.detail : detail;
  const toolsDevice = toolsUseReference ? referenceDevice : (relayRouteDeviceId ?? 'local');
  const toolsAccess = toolsUseReference ? referenceController.access : relayAccess;
  const toolsRelay = toolsDevice !== 'local' && relayModeActive();
  const toolsWorkspaceAccess = !toolsRelay || toolsAccess?.kind === 'owner' ? 'write'
    : toolsAccess?.kind === 'shared' && ((toolsAccess.scope === 'device' && toolsAccess.workspaceScope !== 'selected') || toolsAccess.workspaceId === toolsDetail?.workspace.id)
      ? toolsAccess.workspaceAccess : 'none';
  const toolsCanControl = toolsUseReference ? referenceController.canControl : relayThreadCanControl;
  const [fileView, setFileView] = useScopedState<FileView>(JSON.stringify([toolsDevice, toolsDetail?.thread.id, workspaceFocusPathRequest?.requestId]), workspaceFocusPathRequest?.view ?? 'files');
  const { previews } = useHostCapabilities();
  const indexStore = useContext(DesktopStoreContext);
  const indexSnapshot = indexStore?.getSnapshot() ?? null;
  const indexedDevice = relayRouteDeviceId
    ? indexSnapshot?.devices.find(device => device.id === relayRouteDeviceId) ?? null
    : null;
  const indexedThread = indexSnapshot?.threads.find(thread => thread.key === routeKey) ?? null;
  const indexedWorkspace = indexedThread
    ? indexSnapshot?.workspaces.find(workspace => workspace.key === `${indexedThread.deviceId}:${indexedThread.workspaceId}`) ?? null
    : null;
  const listedThread = threads.find(thread => thread.id === id) ?? null;
  const navKnownThread = [...workbenchNavigation.openTabs, ...workbenchNavigation.workspaceThreads, ...workbenchNavigation.threads]
    .find(thread => thread.key === routeKey) ?? null;
  const deviceLabel = presentationDeviceName ?? indexedDevice?.name ?? (relayRouteDeviceId ? relayRouteDeviceId.slice(0, 8) : translate('workbench.localDeviceName'));
  const openingMeta = useMemo<ThreadOpeningMeta>(() => {
    const sourceThread = detail?.thread ?? indexedThread ?? listedThread;
    const agent = (sourceThread ? threadThemeAgentKey(sourceThread) : navKnownThread?.agent) ?? null;
    const agentName = sourceThread && agent
      ? themeAgentName(threadAgentKey(sourceThread) || sourceThread.provider, agent)
      : agent ? themeAgentName(agent, agent) : null;
    const statusValue = detail
      ? workbenchThreadStatus(detailActivity(detail))
      : indexedThread
        ? (indexedThread.requests.length ? 'waiting' : workbenchThreadStatus(indexedThread, indexedThread.lastViewedAt ?? indexedThread.firstIndexedCompletedAt))
        : listedThread
          ? workbenchThreadStatus(listedThread)
          : navKnownThread?.status ?? null;
    const workspaceLabelValue = detail?.workspace.label
      ?? indexedWorkspace?.label
      ?? (sourceThread?.workspaceId ? workbenchNavigation.workspaceLabel(sourceThread.workspaceId) : undefined)
      ?? (navKnownThread?.subtitle || null);
    return {
      title: detail?.thread.title ?? indexedThread?.title ?? listedThread?.title ?? navKnownThread?.title ?? null,
      agent,
      agentName,
      status: statusValue,
      deviceLabel: relayRouteDeviceId ? deviceLabel : null,
      workspaceLabel: workspaceLabelValue,
      modelLabel: detail?.thread.model ?? indexedThread?.model ?? listedThread?.model ?? null,
    };
  }, [
    detail,
    indexedThread,
    indexedWorkspace?.label,
    listedThread,
    navKnownThread?.agent,
    navKnownThread?.status,
    navKnownThread?.subtitle,
    navKnownThread?.title,
    relayRouteDeviceId,
    deviceLabel,
    workbenchNavigation,
  ]);
  // The rail is for navigation: on every computer this conversation's device and
  // its labelled readings end the sidebar; phones keep them in the top bar.
  const phoneWidth = useMediaQuery('(max-width: 639px)');
  const settingsChrome = useAppSettingsChrome();
  // A computer's navigation shell starts the sidebar with the device switcher (issue #115).
  const sidebarSwitcher = indexStore && !hostScope && !phoneWidth && relayRouteDeviceId ? <div className="desktop-workspace-device"><IndexedDeviceSwitcher currentId={relayRouteDeviceId} hrefFor={workspacesHref} /></div> : null;
  const sidebarDevice = !hostScope && !phoneWidth ? <>
    <MonitorSmartphone aria-hidden="true" className="matter-sidebar-device-icon" />
    <span className="matter-sidebar-device-name" title={deviceLabel}>{deviceLabel}</span>
    <DeviceMonitor key={relayRouteDeviceId ?? 'local'} deviceId={relayRouteDeviceId ?? undefined} />
  </> : null;
  const toolsTargetLabel = `${toolsDevice === (relayRouteDeviceId ?? 'local') ? (presentationDeviceName ?? translate('workbench.localDeviceName')) : toolsDevice.slice(0,8)} · ${toolsDetail?.workspace.label ?? ''} · ${toolsDetail?.thread.title ?? ''}`;
  const focusPane = useCallback((pane: 'primary' | 'reference') => {
    if (pane === focusedPane) return true;
    if (pane === 'reference' && !referenceId) return false;
    const target = pane === 'reference' ? referenceController.detail : detail;
    const device = pane === 'reference' ? referenceDevice : (relayRouteDeviceId ?? 'local');
    if ((device !== toolsDevice || target?.workspace.id !== toolsDetail?.workspace.id) && !confirmWorkspaceDocumentLeave()) return false;
    setFocusedPane(pane);
    setWorkspaceFocusPathRequest(null);
    return true;
  }, [focusedPane, referenceId, referenceController.detail, detail, referenceDevice, relayRouteDeviceId, toolsDevice, toolsDetail?.workspace.id, setFocusedPane, setWorkspaceFocusPathRequest]);
  const changePresentation = useCallback((patch: Partial<typeof workbenchPresentation.value>) => {
    if (patch.mode === 'focus' || patch.mode === 'collaboration') {
      if (toolsUseReference && (toolsDevice !== (relayRouteDeviceId ?? 'local') || toolsDetail?.workspace.id !== detail?.workspace.id) && !confirmWorkspaceDocumentLeave()) return false;
      setFocusedPane('primary');
    }
    workbenchPresentation.update(patch);
    if (patch.mode === 'thread') showConversation.current();
    return true;
  }, [workbenchPresentation.update, toolsUseReference, toolsDevice, toolsDetail?.workspace.id, relayRouteDeviceId, detail?.workspace.id, setFocusedPane]);
  const sideChat = useSideChat({
    threadId: id,
    detail: detail && detail.thread.id === id ? detail : null,
    deviceId: relayRouteDeviceId,
    enabled: relayThreadIsOwner && !hostScope,
    referenceId,
    referenceThread: referenceController.detail?.thread.id === referenceId ? referenceController.detail.thread : null,
    showReference: sideId => { workbenchPresentation.update({ referenceId: sideId, referenceDeviceId: null, mode: 'thread' }); showConversation.current(); },
    hideReference: () => { changePresentation({ mode: 'focus' }); },
    focusReference: () => setFocusedPane('reference'),
    onCreated: () => setDetail(current => current && current.thread.id === id ? { ...current, thread: { ...current.thread, sideChatCount: (current.thread.sideChatCount ?? 0) + 1 } } : current),
  });
  // Quick ask (docs/quick-ask.md): only where the thread's harness offers it,
  // for the device's owner, in the thread itself (not a side chat or host view).
  // A Supervisor that keeps no conversations (before 0.14.33) offers none here.
  const quickAskOffered = Boolean(backendCapabilities?.controls.quickAsk && backendCapabilities.controls.quickAskConversations) && relayThreadIsOwner && !hostScope && !detail?.thread.sideOfThreadId;
  const quickAsk = useQuickAsk({
    threadId: id,
    detail: detail && detail.thread.id === id ? detail : null,
    deviceId: relayRouteDeviceId,
    enabled: quickAskOffered,
  });
  const quickAskRef = useRef(quickAsk);
  quickAskRef.current = quickAsk;
  const quickAskMark = quickAskStatus(quickAsk.summary);
  const quickAskColumn = useCallback(() => Array.from(document.querySelectorAll<HTMLElement>('.thread-timeline-surface')).find(node => !node.closest('[data-testid="reference-pane"]') && node.getClientRects().length > 0) ?? null, []);
  const referenceIsSide = Boolean(sideChatParent(referenceDevice, referenceId) ?? (referenceController.detail?.thread.id === referenceId ? referenceController.detail?.thread.sideOfThreadId : null));
  // The conversation's quoting, for the Git panel beside it.
  const [quoteScope, setQuoteScope] = useState<QuoteScope | null>(null);
  const [rewindTurnId, setRewindTurnId] = useState<string | null>(null);
  const gitOpenFileRef = useRef<((path: string) => void) | null>(null);
  // Git, schedules and DSH console dock at the right of the conversation (ThreadInspector).
  const gitDeviceOffline = Boolean((indexedDevice && !indexedDevice.connected) || realtimeConnection.status === 'offline');
  const openPrimaryDshConsoleAction = useCallback(async () => {
    if (!detail?.thread.id) throw new Error(translate('settings.dshConsoleUnavailable'));
    const response = await postThreadHarnessAction<DshPanelResult>(
      detail.thread.id,
      { kind: 'console' },
      relayRouteDeviceId,
    );
    if (!response.console) throw new Error(translate('settings.dshConsoleUnavailable'));
    return response.console;
  }, [detail?.thread.id, relayRouteDeviceId]);
  const primaryDshConsoleExternalUrl = useCallback(
    (target: DshConsoleTarget) => dshConsoleUrl(detail!.thread.id, target, relayRouteDeviceId),
    [detail?.thread.id, relayRouteDeviceId],
  );
  // Uncommitted changes, read once per thread for the file tree, the tab bar and finished turns.
  const threadRunning = (value: ThreadDetailDto | null) => value?.thread.status === 'running' || value?.thread.status === 'recovering';
  const gitChanges = useThreadChangesStore({
    threadId: detail?.thread.id, deviceId: relayRouteDeviceId, enabled: !hostScope && relayThreadReadsLinkedFiles,
    revision: detail?.thread.updatedAt, running: threadRunning(detail),
  });
  const referenceChanges = useThreadChangesStore({
    threadId: toolsUseReference ? toolsDetail?.thread.id : null, deviceId: toolsDevice,
    enabled: toolsUseReference && !hostScope && (!toolsRelay || toolsAccess?.kind === 'owner'),
    revision: toolsUseReference ? toolsDetail?.thread.updatedAt : null, running: toolsUseReference && threadRunning(toolsDetail),
  });
  const threadInspector = useThreadInspector({
    onAskAgent: prompt => setChatDraft(draft => ({ ...draft, prompt: draft.prompt ? `${draft.prompt}\n\n${prompt}` : prompt })),
    onReviewQuote: (quote, options) => quoteScope?.insert(quote, options) ?? false, quoteScope,
    onOpenFile: path => gitOpenFileRef.current?.(path),
    thread: detail?.thread, deviceId: relayRouteDeviceId, deviceOffline: gitDeviceOffline, deviceLabel, canManage: relayThreadIsOwner,
    gitAvailable: !hostScope && relayThreadReadsLinkedFiles,
    schedulesAvailable: !hostScope && relayThreadIsOwner,
    dshConsoleAvailable: !hostScope && relayThreadIsOwner && detail?.thread.agentId === 'deepseek',
    openDshConsoleAction: openPrimaryDshConsoleAction,
    dshConsoleExternalUrl: primaryDshConsoleExternalUrl,
    webPanels: visibleWebPanels({ panels: plugins.getWebPanels?.() ?? [], phone: phoneWidth, owner: relayThreadIsOwner, relayDevice: !hostScope && relayDeviceRouteActive }),
    filesOpen: workbenchPresentation.value.mode === 'files',
    fileDock: !hostScope && toolsWorkspaceAccess !== 'none' && toolsDetail ? {
      view: fileView,
      open: next => {
        if (sideChat.opening) return;
        if (workbenchPresentation.value.mode !== 'files') changePresentation(openFilesPatch(workbenchPresentation.value));
        setFileView(next);
      },
    } : undefined,
    webPreview: previews && !hostScope && relayDeviceRouteActive ? { delivery: siteRequest, threadId: id ?? '', clearDelivery: () => setSiteRequest(null) } : undefined,
    closeFiles: () => changePresentation(closeFilesPatch(workbenchPresentation.value)),
  });
  const composerBranch = useComposerBranch({
    threadId: detail?.thread.id,
    deviceId: relayRouteDeviceId,
    enabled: !hostScope && relayThreadReadsLinkedFiles && !phoneWidth && !gitDeviceOffline,
    paused: Boolean(detail?.thread.activeTurnId),
    // The dock may have switched the branch while it was open.
    refreshKey: `${detail?.thread.updatedAt ?? ''}|${threadInspector.inspector?.id ?? ''}`,
    onOpen: () => threadInspector.openDock('git'),
  });
  const searchFiles = useThreadFileSearch({
    threadId: detail?.thread.id,
    deviceId: relayRouteDeviceId,
    enabled: !hostScope && effectiveWorkspaceAccess !== 'none',
  });
  const openDshConsoleRef = useRef(threadInspector.openDshConsole);
  openDshConsoleRef.current = threadInspector.openDshConsole;
  const selectSplitThread = useCallback((selection: {deviceId: string | null; workspaceId: string; threadId: string; title: string}) => {
    if (toolsUseReference && (toolsDevice !== (relayRouteDeviceId ?? 'local') || toolsDetail?.workspace.id !== detail?.workspace.id) && !confirmWorkspaceDocumentLeave()) return;
    workbenchPresentation.update({ referenceId: selection.threadId, referenceDeviceId: selection.deviceId, mode: 'thread' });
    showConversation.current();
    setFocusedPane('primary');
  }, [toolsUseReference, toolsDevice, toolsDetail?.workspace.id, relayRouteDeviceId, detail?.workspace.id, workbenchPresentation.update, setFocusedPane]);
  const { bringForward } = sideChat;
  const sendQuotes = useSendQuotes({
    deviceId: relayRouteDeviceId, workspace: detail?.workspace,
    open: useCallback((selection: Parameters<typeof selectSplitThread>[0]) => { selectSplitThread(selection); bringForward(); }, [selectSplitThread, bringForward]),
  });
  const { connect: connectSendQuotes } = sendQuotes;
  const { onReferenceQuoteScope } = sideChat;
  const registerReferenceQuoteScope = useCallback((scope: QuoteScope | null) => {
    connectSendQuotes(referenceDevice, referenceId, scope);
    if (referenceIsSide) onReferenceQuoteScope(scope);
  }, [connectSendQuotes, referenceDevice, referenceId, referenceIsSide, onReferenceQuoteScope]);
  // Closing the drawer closes whichever panel it shows.
  const closeTerminal = useCallback(() => { setTerminalOpen(false); setDshOpen(false); }, [setTerminalOpen, setDshOpen]);
  const toolsTargetKey = toolsDetail ? terminalTargetKey(toolsDevice, toolsDetail.thread.id) : null;
  const toggleTerminal = useCallback(() => {
    if (!terminalOpen && toolsTargetKey) {
      setTerminalOpenRequest(current => ({ token: (current?.token ?? 0) + 1, target: toolsTargetKey }));
    }
    if (!terminalOpen) setDshOpen(false);
    setTerminalOpen(!terminalOpen);
  }, [setTerminalOpen, setDshOpen, terminalOpen, toolsTargetKey]);
  const loadToolsCapabilities = useCallback(() => fetchThreadCapabilitySnapshot(toolsDetail!.thread.id, toolsDevice), [toolsDetail?.thread.id, toolsDevice]);
  // The thread the tools pane shows decides: every DeepSeek Harness thread has
  // its panel, in either pane of a split, with no plugin switch.
  const dshPanelAvailable = !hostScope && toolsDetail?.thread.agentId === 'deepseek';
  const dshPanelOpen = dshOpen && dshPanelAvailable;
  const toggleDshPanel = useCallback(() => {
    if (!dshPanelOpen) setTerminalOpen(false);
    setDshOpen(!dshPanelOpen);
  }, [dshPanelOpen, setDshOpen, setTerminalOpen]);
  // Harness panel actions edit the device's DSH profile: owner-only on Relay.
  const referenceHarnessOwner = !hostScope && referenceController.canControl
    && (referenceController.access?.kind === 'owner' || referenceDevice === 'local' || !relayModeActive());
  const toolsHarnessOwner = toolsUseReference ? referenceHarnessOwner : relayThreadIsOwner;
  // The tools drawer's terminal follows the focused pane's owner, like its harness panel.
  const toolsTerminalAvailable = terminalPluginEnabled && toolsHarnessOwner;
  const toolsTerminalOpen = terminalOpen && toolsTerminalAvailable;
  const deliveryThread = routeActive && relayThreadIsOwner && id && detail?.thread.id === id ? id : null;
  const deliveryDevice = relayRouteDeviceId ?? 'local';
  const webDelivery = Boolean(previews && relayDeviceRouteActive && relayThreadIsOwner);
  const primaryWorkspaceAdapter = useThreadWorkspaceAdapter({ setError, threadId: detail?.thread.id, workspaceId: detail?.workspace.id ?? null, deviceId: relayRouteDeviceId ?? 'local', access: effectiveWorkspaceAccess, allowLinkedFiles: relayThreadReadsLinkedFiles, confined: filesConfinedToWorkspace(relayAccess, relayDeviceRouteActive) });
  const fileTabs = useFileTabs({
    enabled: !phoneWidth && Boolean(id),
    thread: threadHref(id ?? '', relayRouteDeviceId),
    navigation: workbenchNavigation,
    view: detail && detail.thread.id === id ? {
      detail, status, plugins, workspaceAdapter: primaryWorkspaceAdapter, features: SUPERVISOR_WORKSPACE_FEATURES,
      device: relayRouteDeviceId ?? 'local', owner: relayThreadIsOwner,
    } : null,
  });
  showConversation.current = fileTabs.showConversation;
  // The tree may belong to the reference conversation; its files are this one's only in the same workspace.
  const filesAreThisWorkspace = !toolsUseReference || (toolsDevice === (relayRouteDeviceId ?? 'local') && toolsDetail?.workspace.id === detail?.workspace.id);
  const openDelivery = (item: Delivery, target?: FileView) => {
    if (!detail || !deliveryThread || sideChat.opening || !focusPane('primary')) return;
    if (item.kind === 'dock') {
      threadInspector.openDock(item.presentation, item.path || undefined);
      return;
    }
    if (item.kind === 'site') {
      if (webDelivery) { setSiteRequest(item); threadInspector.openDock('web'); }
      return;
    }
    const view = target ?? (item.presentation === 'source' || !visualFile(item.path) ? 'files' : item.presentation === 'canvas' ? 'canvas' : 'preview');
    setActiveView('chat');
    setWorkspaceFocusPathRequest(current => ({path: relativeWorkspacePath(item.path, detail.workspace.absPath) ?? item.path,
      requestId: (current?.requestId ?? 0) + 1, view, refresh: true, source: view === 'files'}));
    changePresentation(openFilesPatch(workbenchPresentation.value));
  };
  const filesShown = workbenchPresentation.value.mode === 'files';
  const webShown = threadInspector.inspector?.id === 'web';
  const lastPanel = useRef({ routeKey, open: false, dismissed: false });
  useEffect(() => {
    const open = filesShown || webShown;
    const previous = lastPanel.current;
    lastPanel.current = {routeKey, open, dismissed: previous.routeKey === routeKey && !open && (previous.open || previous.dismissed)};
    if (!webShown && siteRequest) setSiteRequest(null);
  }, [routeKey, filesShown, webShown, siteRequest, setSiteRequest]);
  const deliveries = useDeliveries(deliveryDevice, deliveryThread, detail?.thread.status, (item, mode) => {
    if (!deliveryThread || !detail || document.hidden || toolsUseReference || referenceShown || toolsTerminalOpen || sideChat.opening ||
      workbenchPresentation.value.mode === 'collaboration' || getDirtyWorkspaceDocumentCount() || document.querySelector('[aria-modal="true"]')) return;
    if (filesShown && !document.querySelector('.workbench-tool-target :is(.artifact-mark,.element-tools,.artifact-pan)')) {
      const path = relativeWorkspacePath(item.path, detail.workspace.absPath) ?? item.path;
      if (item.kind === 'file' && toolsFile === path && fileView !== 'files') openDelivery(item, fileView);
      return;
    }
    if (webShown && item.kind === 'site' && siteRequest?.mappingId === item.mappingId && item.path === siteRequest.path) {
      setSiteRequest(item);
      return;
    }
    if (filesShown || phoneWidth || threadInspector.inspector || lastPanel.current.dismissed || detail.thread.parentThreadId ||
      (item.kind === 'file' && !relativeWorkspacePath(item.path, detail.workspace.absPath)) || !shouldPresent(item, mode)) return;
    openDelivery(item);
  });
  const deliveryActions = useRef({openDelivery, changeMode: deliveries.changeMode});
  deliveryActions.current = {openDelivery, changeMode: deliveries.changeMode};
  const renderDeliveries = useCallback((turn: string | null) => {
    if (!deliveryThread || !detail?.workspace.absPath) return null;
    const items = deliveries.items.filter(item => item.turnId === turn);
    if (!items.length) return null;
    return <DeliveryCards key={`${routeKey}:${turn}`} items={items} device={deliveryDevice} threadId={deliveryThread} root={detail.workspace.absPath}
      adapter={primaryWorkspaceAdapter} mode={deliveries.mode} latest={deliveries.items[0]?.turnId === turn} web={webDelivery}
      open={(item, view) => deliveryActions.current.openDelivery(item, view)} changeMode={next => deliveryActions.current.changeMode(next)}
      add={path => setChatDraft(draft => ({ ...draft, prompt: [draft.prompt, path].filter(Boolean).join('\n\n') }))} />;
  }, [deliveryThread, detail?.workspace.absPath, deliveries.items, deliveries.mode, routeKey, deliveryDevice, primaryWorkspaceAdapter, webDelivery, setChatDraft]);
  const openDockedDshConsole = useCallback(() => {
    setDshOpen(false);
    openDshConsoleRef.current();
  }, [setDshOpen]);
  // Harness panel actions stay on the device that owns the thread.
  const harnessPanel = useCallback(
    (threadId: string, deviceId: string | null | undefined, allowDock = false) => ({
      deviceId,
      runHarnessAction: (action: DshPanelAction) => postThreadHarnessAction<DshPanelResult>(threadId, action, deviceId),
      dshConsoleUrl: (target: DshConsoleTarget) => dshConsoleUrl(threadId, target, deviceId),
      ...(allowDock ? { onOpenEmbeddedConsole: openDockedDshConsole } : {}),
    }),
    [openDockedDshConsole],
  );
  const dshPanelProps = useMemo(
    () => toolsDetail ? harnessPanel(toolsDetail.thread.id, toolsDevice, !toolsUseReference && relayThreadIsOwner) : null,
    [harnessPanel, toolsDetail?.thread.id, toolsDevice, toolsUseReference, relayThreadIsOwner],
  );
  const loadDialogCapabilities = useCallback(() => fetchThreadCapabilitySnapshot(harnessSettingsTarget!.threadId, harnessSettingsTarget!.deviceId), [harnessSettingsTarget?.threadId, harnessSettingsTarget?.deviceId]);
  const referencePluginAdapter = useMemo(
    () => threadPluginAdapter(referenceDevice === 'local' ? null : referenceDevice),
    [referenceDevice],
  );
  const openReferenceThread = useCallback((threadId: string) => navigate(threadHref(threadId, referenceDevice === 'local' ? null : referenceDevice)), [navigate, referenceDevice]);
  // Shared with the thread's menu (ThreadShareDialog): this thread, its workspace or the device.
  const shareTarget: ThreadShareTarget | null = relayDeviceRouteActive && relayRouteDeviceId && detail
    ? {
        deviceId: relayRouteDeviceId,
        threadId: detail.thread.id,
        threadTitle: detail.thread.title,
        workspaceId: detail.workspace.id ?? detail.thread.workspaceId ?? null,
        workspaceLabel: detail.workspace.label ?? null,
      }
    : null;
  const {
    state: threadShareState,
    busy: shareBusy,
    load: loadThreadShares,
    create: handleCreateThreadShare,
    update: handleUpdateThreadShare,
    revoke: handleRevokeThreadShare,
    ownProfileOffer: threadShareOwnProfileOffer,
  } = useThreadShares(shareTarget, setError, exportDialogOpen && relayThreadCanShare);
  useEffect(() => {
    if (detail?.thread.id && relayThreadCanShare) {
      void loadThreadShares();
    }
  }, [detail?.thread.id, relayThreadCanShare, exportDialogOpen, loadThreadShares]);
  const accessThreadId = detail?.thread.id ?? id;
  useEffect(() => {
    const deviceId = relayRouteDeviceId ?? currentRelayDeviceIdFromPath();
    if (!relaySharingActive() || !deviceId || !accessThreadId) {
      setRelayAccessState({
        status: 'idle',
        access: null,
        error: null,
      });
      return;
    }

    let cancelled = false;
    let retryTimer: number | null = null;
    let inFlight = false;
    let failedState = false;
    const accessKey = `${deviceId}:${accessThreadId}`;
    const known = recentRelayAccess.get(accessKey);
    setRelayAccessState(known
      ? { status: 'ready', access: known, error: null }
      : { status: 'loading', access: null, error: null });

    const run = (retryIndex: number) => {
      if (cancelled || inFlight) return;
      inFlight = true;
      failedState = false;
      void loadRelayAccess(caches, deviceId, accessThreadId)
        .then((access) => {
          inFlight = false;
          if (cancelled) return;
          setRelayAccessState({
            status: 'ready',
            access,
            error: null,
          });
        })
        .catch((caught) => {
          inFlight = false;
          if (cancelled) return;
          const nextDelay = RELAY_ACCESS_RETRY_DELAYS_MS[retryIndex];
          if (nextDelay !== undefined) {
            setRelayAccessState((current) =>
              current.status === 'ready'
                ? current
                : { status: 'loading', access: null, error: null },
            );
            retryTimer = window.setTimeout(() => {
              retryTimer = null;
              run(retryIndex + 1);
            }, nextDelay);
            return;
          }
          failedState = true;
          setRelayAccessState({
            status: 'failed',
            access: null,
            error: actionErrorMessage(caught, translate("workbench.unableToVerifyRelayPermissions")),
          });
        });
    };

    const retryOnRecovery = () => {
      if (cancelled || !failedState) return;
      if (retryTimer !== null) {
        window.clearTimeout(retryTimer);
        retryTimer = null;
      }
      setRelayAccessState({ status: 'loading', access: null, error: null });
      run(0);
    };
    const onVisible = () => {
      if (document.visibilityState === 'visible') retryOnRecovery();
    };
    window.addEventListener('online', retryOnRecovery);
    window.addEventListener('pockymoe-images-reconnected', retryOnRecovery);
    document.addEventListener('visibilitychange', onVisible);

    run(0);

    return () => {
      cancelled = true;
      if (retryTimer !== null) window.clearTimeout(retryTimer);
      window.removeEventListener('online', retryOnRecovery);
      window.removeEventListener('pockymoe-images-reconnected', retryOnRecovery);
      document.removeEventListener('visibilitychange', onVisible);
    };
  }, [relayRouteDeviceId, accessThreadId, caches, recentRelayAccess, setRelayAccessState]);
  // One list for the page, its tabs and the workbench navigation. Other
  // threads' socket events refresh it; the fallback covers renames and deletes.
  const threadList = useThreadListPolling({
    enabled: routeActive && Boolean(id),
    setThreads,
    includeAgentThreads: true,
    live: realtimeConnection.socketOpen,
    sharedWorkspaceId,
  });
  const threadListRef = useRef(threadList);
  threadListRef.current = threadList;

  const flushBufferedLiveOutput = useCallback(() => {
    const buffered = liveOutputBufferRef.current;
    liveOutputBufferRef.current = '';
    liveOutputFrameRef.current = null;

    if (!buffered) {
      return;
    }

    startTransition(() => {
      setLiveOutput((current) => current + buffered);
    });
  }, []);

  const queueLiveOutputDelta = useCallback(
    (delta: string) => {
      liveOutputBufferRef.current += delta;
      if (liveOutputFrameRef.current !== null) {
        return;
      }

      liveOutputFrameRef.current = window.requestAnimationFrame(() => {
        flushBufferedLiveOutput();
      });
    },
    [flushBufferedLiveOutput],
  );

  const upsertLiveTimelineItem = useCallback(
    (turnId: string, item: ThreadHistoryItemDto) => {
      setLiveItems((current) => {
        const currentItems =
          current?.turnId === turnId ? current.items : [];
        const existingIndex = currentItems.findIndex((entry) => entry.id === item.id);
        const nextItem = mergeLiveHistoryItem(currentItems[existingIndex], item);
        const nextItems =
          existingIndex >= 0
            ? currentItems.map((entry, index) => (index === existingIndex ? nextItem : entry))
            : [...currentItems, nextItem];
        return {
          turnId,
          items: nextItems,
          updatedAt: new Date().toISOString(),
        };
      });
    },
    [],
  );

  const appendLiveAgentDelta = useCallback(
    (
      turnId: string,
      itemId: string,
      delta: string,
      sequence: number | null,
      createdAt?: string | null,
      text?: string | null,
    ) => {
      setLiveItems((current) => appendLiveAgentDeltaToItems(
        current,
        detailRef.current?.turns ?? [],
        { turnId, itemId, delta, sequence, createdAt: createdAt ?? null, text: text ?? null },
      ));
    },
    [],
  );

  const clearBufferedLiveOutput = useCallback(() => {
    liveOutputBufferRef.current = '';
    if (liveOutputFrameRef.current !== null) {
      window.cancelAnimationFrame(liveOutputFrameRef.current);
      liveOutputFrameRef.current = null;
    }
  }, []);

  const applyDetailResponse = useCallback(
    (
      detailResponse: ThreadDetailDto,
      options: { fromResume?: boolean; authoritative?: boolean; askedAt?: number } = {},
    ) => {
      if (!caches.isCurrent() || activeRouteRef.current !== routeKey || detailResponse.thread.id !== id) return false;
      const previousDetail = detailRef.current;
      const monotonic = mergeMonotonicThreadDetail(previousDetail, detailResponse, options);
      if (!monotonic.accepted) {
        if (monotonic.detail !== previousDetail) {
          rememberThreadDetail(caches, routeKey, monotonic.detail);
          detailRef.current = monotonic.detail;
          setDetail((current) => {
            if (!current || current.thread.id !== id) return monotonic.detail;
            return {
              ...current,
              thread: {
                ...current.thread,
                isLoaded: monotonic.detail.thread.isLoaded,
                status: monotonic.detail.thread.status,
                lastError: monotonic.detail.thread.lastError,
              },
            };
          });
          setThreads((current) =>
            mergeThreadIntoList(current, monotonic.detail.thread),
          );
        }
        return false;
      }
      const pendingThreadSettings = pendingThreadSettingsRef.current;
      const nextDetail =
        pendingThreadSettings && Object.keys(pendingThreadSettings).length > 0
          ? {
              ...detailResponse,
              thread: {
                ...detailResponse.thread,
                ...pendingThreadSettings,
              },
            }
          : detailResponse;
      const nextDetailWithLiveTimestamps = {
        ...nextDetail,
        totalTurnCount: nextDetail.totalTurnCount ?? detailRef.current?.totalTurnCount ?? nextDetail.turns.length,
        turns: applyLiveItemTimestampsToTurns(nextDetail.turns, liveItemsRef.current),
      };
      setLivePlan((current) => latestLivePlan(
        current, nextDetailWithLiveTimestamps.livePlan ?? null, nextDetailWithLiveTimestamps.thread.activeTurnId ?? null,
      ));
      const mergedTurns = appendLatestTurns(
        previousDetail?.turns ?? [],
        nextDetailWithLiveTimestamps.turns,
        nextDetailWithLiveTimestamps.thread.activeTurnId,
      );
      detailRef.current = {
        ...nextDetailWithLiveTimestamps,
        turns: mergedTurns,
      };
      // Cache AFTER merging latest turns onto earlier loaded pages so a routine
      // ?limit=3 refresh never drops earlier pages when the reader switches tabs.
      rememberThreadDetail(caches, routeKey, detailRef.current);
      setLiveItems((current) =>
        reconcileLiveItemsWithDetail(
          current,
          nextDetailWithLiveTimestamps.liveItems ?? null,
          mergedTurns,
        ),
      );
      setGoalState((current) =>
        current.status === 'idle'
          ? current
          : {
              ...current,
              data: nextDetailWithLiveTimestamps.goal ?? null,
            },
      );
      const threadHasEnded =
        nextDetailWithLiveTimestamps.thread.activeTurnId === null &&
        nextDetailWithLiveTimestamps.thread.status !== 'running';

      setDetail((current) =>
        current && !nextDetailWithLiveTimestamps.goalHistory
          ? {
              ...nextDetailWithLiveTimestamps,
              turns: appendLatestTurns(
                current.turns,
                nextDetailWithLiveTimestamps.turns,
                nextDetailWithLiveTimestamps.thread.activeTurnId,
              ),
              pendingRequests: mergePendingRequests(
                current.pendingRequests,
                nextDetailWithLiveTimestamps.pendingRequests,
                resolvedRequestIdsRef.current,
                { arrivals: requestArrivalsRef.current, askedAt: options.askedAt },
              ),
              ...(current.goalHistory ? { goalHistory: current.goalHistory } : {}),
            }
          : current
            ? {
                ...nextDetailWithLiveTimestamps,
                turns: appendLatestTurns(
                  current.turns,
                  nextDetailWithLiveTimestamps.turns,
                  nextDetailWithLiveTimestamps.thread.activeTurnId,
                ),
                pendingRequests: mergePendingRequests(
                  current.pendingRequests,
                  nextDetailWithLiveTimestamps.pendingRequests,
                  resolvedRequestIdsRef.current,
                  { arrivals: requestArrivalsRef.current, askedAt: options.askedAt },
                ),
              }
            : {
                ...nextDetailWithLiveTimestamps,
                turns: mergedTurns,
              },
      );
      setThreads((current) =>
        mergeThreadIntoList(current, nextDetailWithLiveTimestamps.thread),
      );
      const nextTurnsById = new Map(
        nextDetailWithLiveTimestamps.turns.map((turn) => [turn.id, turn] as const),
      );
      setOptimisticSteers((current) =>
        current.filter((steer) => {
          if (steerAcknowledged(steer, nextDetailWithLiveTimestamps.pendingSteers)) {
            return false;
          }

          const targetTurn = nextTurnsById.get(steer.turnId);
          if (!targetTurn) {
            return false;
          }

          if (turnHasUserMessage(targetTurn, steer.prompt)) {
            return false;
          }

          if (
            nextDetailWithLiveTimestamps.thread.activeTurnId !== steer.turnId &&
            targetTurn.status !== 'inProgress'
          ) {
            return false;
          }

          return true;
        }),
      );
      setOptimisticTurn((current) => {
        if (!current) {
          return current;
        }
        if (
          current.id.startsWith('optimistic-goal-') &&
          nextDetailWithLiveTimestamps.activityNotes?.some(
            (note) => note.kind === 'goal' && note.text === current.prompt,
          )
        ) {
          return null;
        }

        const resolvedTurnId = current.serverTurnId ?? current.id;
        const hasMaterializedTurn = nextDetailWithLiveTimestamps.turns.some(
          (turn) => turn.id === resolvedTurnId,
        );
        const materializedTurn = nextTurnsById.get(resolvedTurnId) ?? null;
        const promptTurn = findTurnWithUserMessage(
          nextDetailWithLiveTimestamps.turns,
          current.prompt,
        );
        const hasMaterializedPrompt = Boolean(promptTurn);
        if (promptTurn && !current.serverTurnId) {
          return {
            ...current,
            id: promptTurn.id,
            serverTurnId: promptTurn.id,
            status:
              current.status === 'failed'
                ? current.status
                : promptTurn.status === 'inProgress'
                  ? 'inProgress'
                  : current.status,
          };
        }
        if (materializedTurn && current.serverTurnId) {
          const hasMaterializedUserMessage = materializedTurn.items.some(
            (item) => item.kind === 'userMessage',
          );
          if (!hasMaterializedUserMessage) {
            return {
              ...current,
              id: materializedTurn.id,
              serverTurnId: materializedTurn.id,
              status:
                current.status === 'failed'
                  ? current.status
                  : materializedTurn.status === 'inProgress'
                    ? 'inProgress'
                    : materializedTurn.status === 'failed'
                      ? 'failed'
                      : 'completed',
            };
          }

          return materializedTurn.status === 'inProgress'
            ? {
                ...current,
                id: materializedTurn.id,
                serverTurnId: materializedTurn.id,
                status: current.status === 'failed' ? current.status : 'inProgress',
              }
            : null;
        }
        if (
          !current.serverTurnId &&
          promptHasPhotoPlaceholder(current.prompt) &&
          nextDetailWithLiveTimestamps.thread.activeTurnId &&
          nextDetailWithLiveTimestamps.thread.status === 'running'
        ) {
          const activeTurn = nextTurnsById.get(
            nextDetailWithLiveTimestamps.thread.activeTurnId,
          );
          if (activeTurn && turnHasPhotoAttachment(activeTurn)) {
            return {
              ...current,
              id: activeTurn.id,
              serverTurnId: activeTurn.id,
              status: current.status === 'failed' ? current.status : 'inProgress',
            };
          }
        }
        return hasMaterializedTurn || (threadHasEnded && hasMaterializedPrompt)
          ? null
          : current;
      });
      if (
        threadHasEnded ||
        (terminalTurnPendingRef.current &&
          nextDetailWithLiveTimestamps.turns.some(
            (turn) => turn.id === terminalTurnPendingRef.current,
          ))
      ) {
        terminalTurnPendingRef.current = null;
        clearBufferedLiveOutput();
        setLiveOutput('');
        setLivePlan(null);
        setLiveItems(null);
      }
      return true;
    },
    [clearBufferedLiveOutput, routeKey, id, setDetail, setThreads],
  );
  applyDetailResponseRef.current = applyDetailResponse;

  useEffect(() => {
    detailRef.current = detail;
  }, [detail]);

  useThreadTabStatus(detail?.thread ?? null, (detail?.pendingRequests.length ?? 0) > 0);

  const refreshCapabilities = useCallback(async () => {
    if (!routeActiveRef.current || !caches.isCurrent()) return;
    if (!id) return;
    const snapshot = await fetchThreadCapabilitySnapshot(id, relayRouteDeviceId);
    if (activeThreadIdRef.current !== id) return;
    const imagePrompt = (snapshot.negotiated as { promptCapabilities?: { image?: unknown } | null } | null)?.promptCapabilities?.image;
    setNegotiatedImageCapable(typeof imagePrompt === 'boolean' ? imagePrompt : null);
    setBackendCapabilities(snapshot.effectiveCapabilities ?? UNAVAILABLE_AGENT_CAPABILITIES);
    setBackendManagementSchema((current) => ({
      hostConfigFiles: current?.hostConfigFiles ?? [],
      toolboxItems: snapshot.toolboxItems ?? [],
      hookCommandTemplates: current?.hookCommandTemplates ?? [],
      providerConfigFormat: current?.providerConfigFormat ?? 'none',
      mcpConfigFormat: current?.mcpConfigFormat ?? 'none',
      configArchives: current?.configArchives ?? false,
      buildRestart: current?.buildRestart ?? false,
    }));
  }, [id]);
  // The page context reads the first snapshot. Afterwards the thread's events,
  // its connection, a reconnect or a return to the tab refresh it; failures
  // keep the last snapshot.
  const capabilityRefresh = useEventDrivenRefresh({
    enabled: routeActive && Boolean(id),
    refresh: refreshCapabilities,
    fallbackMs: CAPABILITY_FALLBACK_REFRESH_MS,
    coalesceMs: 500,
  });
  const capabilityRefreshRef = useRef(capabilityRefresh);
  capabilityRefreshRef.current = capabilityRefresh;
  const threadConnectionKey = detail?.thread.id === id && detail.thread.isLoaded
    ? `${id}:${detail.thread.provider}:${threadAgentKey(detail.thread) ?? ''}:${detail.thread.providerSessionId ?? ''}`
    : null;
  const previousConnectionKeyRef = useRef<{ id: string; key: string | null } | null>(null);
  useEffect(() => {
    const previous = previousConnectionKeyRef.current;
    previousConnectionKeyRef.current = { id, key: threadConnectionKey };
    // Only a connection made while the page is open; the first snapshot covers
    // a thread that was already connected.
    if (!threadConnectionKey || !previous || previous.id !== id || previous.key === threadConnectionKey) return;
    const timers = CAPABILITY_SETTLE_DELAYS_MS.map(delay =>
      window.setTimeout(() => capabilityRefreshRef.current.request(0), delay));
    return () => timers.forEach(timer => window.clearTimeout(timer));
  }, [id, threadConnectionKey]);

  const loadPageContext = useCallback(
    async ({ seedThread }: { seedThread?: ThreadDto | null } = {}) => {
      if (!routeActiveRef.current || !caches.isCurrent()) return;
      const requestId = pageContextRequestIdRef.current + 1;
      pageContextRequestIdRef.current = requestId;
      const provider =
        seedThread?.provider ?? detailRef.current?.thread.provider ?? 'codex';
      // The agent key: an ACP Codex thread reads the ACP adapter's models, not native Codex's.
      const agentThread = seedThread ?? detailRef.current?.thread;
      const agentId = agentThread ? threadAgentKey(agentThread) : null;
      const cwd = detailRef.current?.workspace.absPath ?? null;
      const threadId = seedThread?.id ?? detailRef.current?.thread.id;
      setModelOptions([]);
      // Context is unknown until the binding resolves; never carry Host readiness
      // or management paths from the previous thread into an isolated thread.
      setAgentOptions([]);
      setStatus(null);
      setBackendCapabilities(null);
      setNegotiatedImageCapable(null);
      setBackendManagementSchema(null);
      const { modelRequest, agentRequest, statusRequest } = requestThreadPageCatalog({
        provider, agentId, cwd, threadId, deviceId: relayRouteDeviceId,
        isCurrent: () => routeActiveRef.current && caches.isCurrent()
          && pageContextRequestIdRef.current === requestId,
      });
      const capabilityRequest = threadId
        ? fetchThreadCapabilitySnapshot(threadId, relayRouteDeviceId)
        : Promise.resolve(null);
      // Claim the provider before awaiting: detail loads that finish meanwhile
      // (socket open, recovery) must not start the same bundle again.
      pageContextProviderRef.current = provider;

      // Without the whole list (a share, a lost read) only this conversation is
      // read, or only this thread: that updates the list and never replaces it.
      const readGroup = async (groupId: string) => ({ threads: await fetchThreadGroup(groupId), groupId });
      const readThreads = fetchThreads(true).then(
        (list) => ({ threads: list, groupId: null }),
        (error: unknown) => {
          if (!threadId) throw error;
          return readGroup(seedThread?.rootThreadId ?? threadId).catch(() => readGroup(threadId));
        },
      );
      const [threadResult, statusResult, modelResult, agentResult, capabilityResult] = await Promise.allSettled([
        readThreads,
        statusRequest,
        modelRequest,
        agentRequest,
        capabilityRequest,
      ]);

      if (!routeActiveRef.current || !caches.isCurrent() || pageContextRequestIdRef.current !== requestId) {
        return;
      }
      if (statusResult.status === 'rejected' && modelResult.status === 'rejected') {
        // Let the next detail load retry the context.
        pageContextProviderRef.current = null;
      }

      if (threadResult.status === 'fulfilled') {
        const { threads: read, groupId } = threadResult.value;
        if (groupId === null) threadListRef.current.markFresh();
        setThreads((current) => {
          const next = groupId === null ? read : mergeThreadGroup(current, read, groupId);
          return seedThread ? mergeThreadIntoList(next, seedThread) : next;
        });
      } else if (seedThread) {
        setThreads((current) => mergeThreadIntoList(current, seedThread));
      }
      setThreadListSettled(true);

      if (statusResult.status === 'fulfilled' && statusResult.value) {
        setStatus(statusResult.value.status);
        setBackendCapabilities(statusResult.value.capabilities);
        setBackendManagementSchema(statusResult.value.managementSchema);
      }

      if (modelResult.status === 'fulfilled') {
        setModelOptions(modelResult.value);
      }
      if (agentResult.status === 'fulfilled') {
        setAgentOptions(agentResult.value);
      }
      if (capabilityResult.status === 'fulfilled' && capabilityResult.value) {
        capabilityRefreshRef.current.markFresh();
        const capabilitySnapshot = capabilityResult.value;
        const imagePrompt = (capabilitySnapshot.negotiated as { promptCapabilities?: { image?: unknown } | null } | null)?.promptCapabilities?.image;
        setNegotiatedImageCapable(typeof imagePrompt === 'boolean' ? imagePrompt : null);
        setBackendCapabilities(
          capabilitySnapshot.effectiveCapabilities ??
            UNAVAILABLE_AGENT_CAPABILITIES,
        );
        setBackendManagementSchema((current) => ({
          hostConfigFiles: current?.hostConfigFiles ?? [],
          toolboxItems:
            capabilitySnapshot.toolboxItems ?? current?.toolboxItems ?? [],
          hookCommandTemplates: current?.hookCommandTemplates ?? [],
          providerConfigFormat: current?.providerConfigFormat ?? 'none',
          mcpConfigFormat: current?.mcpConfigFormat ?? 'none',
          configArchives: current?.configArchives ?? false,
          buildRestart: current?.buildRestart ?? false,
        }));
        if (!capabilitySnapshot.effectiveCapabilities) {
          setError((current) => current ??
            `The selected ACP agent is ${capabilitySnapshot.availability.replaceAll('_', ' ')}. Install or repair its adapter before continuing.`);
        }
      }
    },
    [relayRouteDeviceId, setThreads, setThreadListSettled],
  );

  const loadThreadDetail = useCallback(
    async ({
      showLoading = true,
      clearError = true,
      reportError = true,
      fromRetry = false,
      limit = INITIAL_DETAIL_TURN_PAGE_SIZE,
      authoritative = false,
    }: {
      showLoading?: boolean;
      clearError?: boolean;
      reportError?: boolean;
      fromRetry?: boolean;
      limit?: number;
      authoritative?: boolean;
    } = {}) => {
      if (!routeActiveRef.current || !caches.isCurrent()) return;
      if ((detailMutationInFlightByRouteRef.current.get(routeKey) ?? 0) > 0) {
        detailRefreshPendingByRouteRef.current.add(routeKey);
        return;
      }
      // Single-flight for silent refreshes on the active route: never supersede
      // and discard an in-flight read when a socket open or event burst arrives
      // faster than the relay RTT; coalesce into one trailing follow-up read.
      const activeLoad = activeDetailLoadRef.current;
      if (
        activeLoad &&
        activeLoad.routeKey === routeKey &&
        !showLoading &&
        !fromRetry &&
        !authoritative &&
        limit <= activeLoad.limit
      ) {
        trailingDetailRefreshRef.current = { routeKey };
        return;
      }

      const requestId = loadRequestIdRef.current + 1;
      loadRequestIdRef.current = requestId;
      activeDetailLoadRef.current = {
        routeKey,
        requestId,
        limit,
        startedAt: Date.now(),
      };
      if (showLoading) {
        setLoading(true);
      }
      setDetailRefreshFailed(false);
      if (clearError) {
        setError(null);
      }

      detailLoadsInFlightRef.current += 1;
      const askedAt = Date.now();
      detailLoadStartedAtRef.current = askedAt;
      try {
        const recentPrepareError = !fromRetry && limit === INITIAL_DETAIL_TURN_PAGE_SIZE
          ? recentPrepareErrors.get(routeKey)
          : undefined;
        if (recentPrepareError) {
          recentPrepareErrors.delete(routeKey);
          if (Date.now() - recentPrepareError.at <= RECENT_PREPARE_ERROR_TTL_MS) {
            throw recentPrepareError.error;
          }
        }
        const prefetched = !fromRetry && limit === INITIAL_DETAIL_TURN_PAGE_SIZE ? pendingThreadDetails.get(routeKey) : undefined;
        const preparedForNavigation = Boolean(prefetched && navigationPreparedKeys.has(routeKey));
        const detailResponse = await (
          prefetched
            ? preparedForNavigation
              ? prefetched
              : prefetched.catch(() => fetchThreadDetail(id, { limit }, relayRouteDeviceId))
            : fetchThreadDetail(id, { limit }, relayRouteDeviceId)
        );
        if (!caches.isCurrent() || loadRequestIdRef.current !== requestId || activeRouteRef.current !== routeKey) {
          return;
        }

        // A response prepared before this load was asked for earlier than this.
        applyDetailResponse(detailResponse, { authoritative, ...(prefetched ? {} : { askedAt }) });
        freshlyPreparedKeys.delete(routeKey);
        setDetailFresh(true);
        finishOpeningThread(routeKey);
        clearConnectionError();
        if (pageContextProviderRef.current !== detailResponse.thread.provider) {
          void loadPageContext({ seedThread: detailResponse.thread });
        }
        if (recheckAfterFirstOpenRef.current) {
          recheckAfterFirstOpenRef.current = false;
          if (threadIsActive(detailResponse)) {
            window.setTimeout(() => {
              void loadThreadDetailRef.current({ showLoading: false, clearError: false, reportError: false });
            }, 0);
          }
        }
      } catch (caught) {
        if (!caches.isCurrent() || loadRequestIdRef.current !== requestId || activeRouteRef.current !== routeKey) return;
        finishOpeningThread(routeKey);
        if (hostScope && isInvisibleThreadError(caught)) {
          await workbenchNavigation.onThreadRemoved(`local:${id}`);
          setThreads(previous => previous.filter(thread => thread.id !== id));
          navigate('/threads', { replace: true });
          return;
        }
        if (!reportError) return;
        setDetailRefreshFailed(true);
        showConnectionError(
          caught,
          caught instanceof Error
            ? caught.message
            : translate("workbench.unableToLoadThreadDetail"),
        );
      } finally {
        detailLoadsInFlightRef.current -= 1;
        if (activeDetailLoadRef.current?.requestId === requestId) {
          activeDetailLoadRef.current = null;
        }
        if (loadRequestIdRef.current === requestId) {
          setLoading(false);
        }
        const trailing = trailingDetailRefreshRef.current;
        if (
          trailing &&
          trailing.routeKey === routeKey &&
          activeRouteRef.current === routeKey &&
          routeActiveRef.current &&
          caches.isCurrent()
        ) {
          trailingDetailRefreshRef.current = null;
          window.setTimeout(() => {
            if (activeRouteRef.current === routeKey && routeActiveRef.current) {
              void loadThreadDetailRef.current({
                showLoading: false,
                clearError: false,
                reportError: false,
                ...(trailing.authoritative ? { authoritative: true } : {}),
              });
            }
          }, 0);
        }
      }
    },
    [applyDetailResponse, freshlyPreparedKeys, id, loadPageContext, routeKey, hostScope, navigate, relayRouteDeviceId, setDetailFresh, setDetailRefreshFailed],
  );
  loadThreadDetailRef.current = loadThreadDetail;
  useEffect(() => {
    if (detail && !loading) finishOpeningThread(routeKey);
  }, [detail, loading, routeKey]);

  // A first load that failed retries with backoff while the tab is visible.
  const initialLoadFailed = !loading && detail === null && error !== null;
  useEffect(() => {
    if (!initialLoadFailed) return;
    const delay = Math.min(60_000, 3_000 * 2 ** initialLoadRetriesRef.current);
    let timer: number | null = null;
    const retry = () => {
      if (document.visibilityState === 'hidden') return;
      document.removeEventListener('visibilitychange', retry);
      initialLoadRetriesRef.current += 1;
      void loadThreadDetail({ showLoading: false });
    };
    timer = window.setTimeout(() => {
      timer = null;
      if (document.visibilityState === 'hidden') document.addEventListener('visibilitychange', retry);
      else retry();
    }, delay);
    return () => {
      if (timer !== null) window.clearTimeout(timer);
      document.removeEventListener('visibilitychange', retry);
    };
  }, [initialLoadFailed, loadThreadDetail]);

  useEffect(() => {
    const refresh = () => {void loadThreadDetail({showLoading:false,clearError:false,authoritative:true});};
    window.addEventListener('model-pricing-updated', refresh);
    // Keeping completed turns open asks the summary for their narration.
    window.addEventListener(TRANSCRIPT_PREFERENCE_EVENT, refresh);
    return () => {
      window.removeEventListener('model-pricing-updated', refresh);
      window.removeEventListener(TRANSCRIPT_PREFERENCE_EVENT, refresh);
    };
  }, [loadThreadDetail]);

  const runDetailMutation = useCallback(
    <T extends ThreadDetailDto,>(operation: () => Promise<T>) => {
      const mutationRouteKey = activeRouteRef.current;
      const scheduled = detailMutationChainRef.current.then(async () => {
        const nextCount = (detailMutationInFlightByRouteRef.current.get(mutationRouteKey) ?? 0) + 1;
        detailMutationInFlightByRouteRef.current.set(mutationRouteKey, nextCount);
        // Invalidate a detail request for THIS route that began before this
        // mutation, without ever cancelling or blocking another thread's read.
        if (activeRouteRef.current === mutationRouteKey) {
          loadRequestIdRef.current += 1;
          activeDetailLoadRef.current = null;
        }
        try {
          const askedAt = Date.now();
          const updated = await operation();
          if (activeRouteRef.current === mutationRouteKey && updated.thread.id === activeThreadIdRef.current) {
            applyDetailResponseRef.current(updated, { authoritative: true, askedAt });
            setDetailFresh(true);
            if (pageContextProviderRef.current !== updated.thread.provider) {
              void loadPageContext({ seedThread: updated.thread });
            }
          }
          return updated;
        } finally {
          const remaining = (detailMutationInFlightByRouteRef.current.get(mutationRouteKey) ?? 1) - 1;
          if (remaining <= 0) {
            detailMutationInFlightByRouteRef.current.delete(mutationRouteKey);
          } else {
            detailMutationInFlightByRouteRef.current.set(mutationRouteKey, remaining);
          }
          window.setTimeout(() => {
            if (
              (detailMutationInFlightByRouteRef.current.get(mutationRouteKey) ?? 0) === 0 &&
              detailRefreshPendingByRouteRef.current.has(mutationRouteKey)
            ) {
              detailRefreshPendingByRouteRef.current.delete(mutationRouteKey);
              if (activeRouteRef.current === mutationRouteKey) {
                void loadThreadDetailRef.current({
                  showLoading: false,
                  clearError: false,
                  reportError: false,
                });
              }
            }
          }, 0);
        }
      });

      detailMutationChainRef.current = scheduled.then(
        () => undefined,
        () => undefined,
      );
      return scheduled;
    },
    [loadPageContext, setDetailFresh],
  );

  useEffect(() => {
    const current = detailRef.current;
    if (!current || current.thread.id !== id || !relayThreadCanControl) return;
    // One attempt per visit, including StrictMode effect replay. A failed
    // connection remains retryable through the connection indicator.
    // Reading and resuming run in parallel: auto-resume never goes through
    // runDetailMutation, so it cannot discard or block loadThreadDetail.
    if (autoConnectionAttempt.current?.key !== routeKey) {
      const needsConnection = !current.thread.isLoaded || current.thread.status === 'recovering';
      // Wait for fresh detail before concluding no resume is needed (the harness
      // may have been released while away); if cached state already knows it is
      // unloaded/recovering, start resuming immediately in parallel with reads.
      if (!needsConnection && !detailFresh) return;
      const resumeRouteKey = routeKey;
      const resumeThreadId = id;
      const resumeDeviceId = relayRouteDeviceId;
      autoConnectionAttempt.current = {
        key: resumeRouteKey,
        promise: needsConnection ? (async () => {
          if (activeRouteRef.current !== resumeRouteKey) return current;
          const resumed = await resumeThread(
            resumeThreadId,
            current.thread.model ? { model: current.thread.model } : {},
            resumeDeviceId,
          );
          if (!caches.isCurrent()) return resumed;
          if (activeRouteRef.current === resumeRouteKey && resumed.thread.id === resumeThreadId) {
            applyDetailResponseRef.current(resumed, { fromResume: true });
            setDetailFresh(true);
            if (pageContextProviderRef.current !== resumed.thread.provider) {
              void loadPageContext({ seedThread: resumed.thread });
            }
          } else {
            const cached = recentThreadDetails.get(resumeRouteKey) ?? null;
            const mergedResult = mergeMonotonicThreadDetail(cached, resumed, { fromResume: true });
            const merged = cached && mergedResult.accepted
              ? {
                  ...mergedResult.detail,
                  turns: appendLatestTurns(
                    cached.turns,
                    mergedResult.detail.turns,
                    mergedResult.detail.thread.activeTurnId,
                  ),
                }
              : mergedResult.detail;
            rememberThreadDetail(caches, resumeRouteKey, merged);
          }
          return resumed;
        })() : null,
      };
    }
    const pending = autoConnectionAttempt.current.promise;
    if (!pending) return;
    let cancelled = false;
    setAutoConnectingRoute(routeKey);
    void pending.catch((caught) => {
      if (!cancelled) showConnectionError(caught, caught instanceof Error ? caught.message : translate("workbench.unableToConnectToThisThread"));
    }).finally(() => {
      if (!cancelled) setAutoConnectingRoute(null);
    });
    return () => { cancelled = true; };
  }, [routeKey, id, relayRouteDeviceId, detail?.thread.id, detail?.thread.isLoaded, detail?.thread.status, detailFresh, relayThreadCanControl, caches, recentThreadDetails, loadPageContext, setDetailFresh]);

  const syncRealtimeConnectionState = useCallback(() => {
    const socketState = supervisorSocketRef.current?.readyState ?? SOCKET_CLOSED;
    const socketOpen = socketState === SOCKET_OPEN;
    const browserOnline = supervisorBrowserOnlineRef.current;
    const now = Date.now();
    const hasRecentHealth =
      supervisorHealthOkAtRef.current !== null &&
      now - Date.parse(supervisorHealthOkAtRef.current) <= SUPERVISOR_CONNECTION_STALE_MS;
    const hasRecentPong =
      supervisorHeartbeatRef.current.responsive(now);

    let status: RealtimeConnectionStatus;
    if (!browserOnline) {
      status = 'offline';
    } else if (socketOpen && hasRecentPong) {
      status = 'connected';
    } else if (
      socketState === SOCKET_CONNECTING ||
      supervisorReconnectTimerRef.current !== null ||
      hasRecentHealth ||
      hasRecentPong ||
      supervisorHealthInFlightRef.current
    ) {
      status = 'reconnecting';
    } else {
      status = 'checking';
    }

    setRealtimeConnection((current) => {
      if (
        current.status === status &&
        current.browserOnline === browserOnline &&
        current.healthOk === hasRecentHealth &&
        current.socketOpen === socketOpen &&
        current.lastHealthyAt === supervisorHealthOkAtRef.current
      ) {
        return current;
      }

      return {
        status,
        browserOnline,
        healthOk: hasRecentHealth,
        socketOpen,
        lastHealthyAt: supervisorHealthOkAtRef.current,
      };
    });
  }, []);

  useEffect(() => {
    loadRequestIdRef.current += 1;
    activeDetailLoadRef.current = null;
    trailingDetailRefreshRef.current = null;
    pageContextRequestIdRef.current += 1;
    pageContextProviderRef.current = null;
    recheckAfterFirstOpenRef.current = false;
    initialLoadRetriesRef.current = 0;
    const key = `${relayRouteDeviceId ?? 'local'}:${id}`;
    if (autoConnectionAttempt.current?.key !== key) {
      autoConnectionAttempt.current = null;
    }
    const recent = recentThreadDetails.get(key) ?? null;
    const wasFreshlyPrepared = freshlyPreparedKeys.delete(key);
    // A thread read recently shows at once; the load below refreshes it while
    // marking cached content as refreshing until fresh detail lands.
    setDetail(recent);
    setDetailFresh(!recent || wasFreshlyPrepared);
    setDetailRefreshFailed(false);
    setError(null);
    setLoading(!recent);
    setLoadingEarlier(false);
    setOptimisticTurn(null);
    setOptimisticSteers([]);
    setLiveItems(null);
    pendingThreadSettingsRef.current = null;
    terminalTurnPendingRef.current = null;
    resolvedRequestIdsRef.current = new Set();
    requestArrivalsRef.current = new Map();
    supervisorHealthOkAtRef.current = null;
    supervisorHeartbeatRef.current.reset();
    supervisorRecoveryPendingRef.current = false;
    supervisorBrowserOnlineRef.current =
      typeof navigator === 'undefined' ? true : navigator.onLine;
    setRealtimeConnection({
      status: supervisorBrowserOnlineRef.current ? 'checking' : 'offline',
      browserOnline: supervisorBrowserOnlineRef.current,
      healthOk: false,
      socketOpen: false,
      lastHealthyAt: null,
    });
    if (recent) applyDetailResponseRef.current(recent, { authoritative: true });
  }, [id, relayRouteDeviceId]);


  useEffect(() => {
    if (typeof document === 'undefined') {
      return;
    }

    const { documentElement, body } = document;
    documentElement.classList.add('thread-detail-scroll-locked');
    body.classList.add('thread-detail-scroll-locked');

    return () => {
      documentElement.classList.remove('thread-detail-scroll-locked');
      body.classList.remove('thread-detail-scroll-locked');
    };
  }, []);

  useEffect(() => {
    if (!routeActive) return;
    const recent = recentThreadDetails.get(routeKey);
    seedRoutePageContext(pageContextProviderRef, recent?.thread, (seed) => {
      void loadPageContext(seed);
    });
    void loadThreadDetail({
      showLoading: !recent,
      limit: INITIAL_DETAIL_TURN_PAGE_SIZE,
    });
  }, [loadThreadDetail, loadPageContext, recentThreadDetails, routeActive, routeKey]);

  useEffect(() => {
    if (!routeActive) return;
    let isDisposed = false;
    let heartbeatIntervalId: number | null = null;
    let detailRefreshTimer: number | null = null;
    const turnEndTimers = new Set<number>();
    let socketOpenedBefore = false;
    let wasHidden = document.visibilityState === 'hidden';

    // Events often arrive together (turn start and status); read once.
    const refreshThreadDetailSilently = () => {
      if (interruptingRef.current || detailRefreshTimer !== null) {
        return;
      }
      detailRefreshTimer = window.setTimeout(() => {
        detailRefreshTimer = null;
        if (isDisposed || interruptingRef.current) return;
        void loadThreadDetail({
          showLoading: false,
          clearError: false,
          reportError: false,
        });
      }, DETAIL_REFRESH_COALESCE_MS);
    };

    const clearReconnectTimer = () => {
      if (supervisorReconnectTimerRef.current !== null) {
        window.clearTimeout(supervisorReconnectTimerRef.current);
        supervisorReconnectTimerRef.current = null;
      }
    };

    const scheduleReconnect = () => {
      if (
        isDisposed ||
        !routeActiveRef.current ||
        !supervisorBrowserOnlineRef.current ||
        supervisorReconnectTimerRef.current !== null
      ) {
        return;
      }

      supervisorReconnectTimerRef.current = window.setTimeout(() => {
        supervisorReconnectTimerRef.current = null;
        if (isDisposed) {
          return;
        }

        connectSocket();
      }, SUPERVISOR_SOCKET_RECONNECT_DELAY_MS);
      syncRealtimeConnectionState();
    };

    const closeSupervisorSocket = () => {
      const activeSocket = supervisorSocketRef.current;
      supervisorSocketRef.current = null;
      if (activeSocket) {
        try {
          activeSocket.close();
        } catch {
          // Ignore socket close errors during reconnect cleanup.
        }
      }
    };

    const handleSocketEvent = (event: ThreadEventEnvelope) => {
      referenceEventRef.current(event);
      announceHarnessRuntimeEvent(event);
      // Account allowance is device-wide: any thread's harness report refreshes it.
      if (event.type === 'runtime.subscription.updated') {
        refreshSubscriptionUsage(relayRouteDeviceId, event.payload.provider);
        return;
      }
      // Device-wide too: the Ports count and an open manager read again.
      if (event.type === 'device.ports.changed') {
        announcePortsChanged(relayRouteDeviceId);
        return;
      }
      // The list is also the source for the sidebar and open tabs. Refresh it
      // for the current thread too; previously only other-thread events did so,
      // leaving a completed turn marked as running until navigation or polling.
      if (THREAD_LIST_EVENT_TYPES.has(event.type) && !isPendingSteerUpdate(event)) {
        threadListRef.current.refresh();
      }
      if (event.threadId !== id) {
        return;
      }
      if (event.type === 'thread.updated' && event.payload.reason === 'artifact_published') {
        deliveries.refresh.current(event.payload.deliveryId);
        return;
      }
      // The owner's asides beside the thread (docs/quick-ask.md), not the thread's own.
      if (event.type === 'thread.quickAsk.updated' || event.type === 'thread.quickAsk.delta') {
        quickAskRef.current.onEvent(event);
        return;
      }
      if (event.type === 'thread.updated' && event.payload.autoApprovalUnavailable) setAutoApprovalEnded(true);
      if (CAPABILITY_EVENT_TYPES.has(event.type) && !isPendingSteerUpdate(event)) {
        capabilityRefreshRef.current.request();
      }
      // Record receipt, not rendering, polling or socket keepalive time.
      if (event.type.startsWith('thread.item.') || event.type.startsWith('thread.turn.')
        || ['thread.output.delta', 'thread.plan.updated', 'thread.context.updated', 'thread.subagents.updated', 'thread.request.created'].includes(event.type)) {
        const turnId = 'turnId' in event.payload && typeof event.payload.turnId === 'string' ? event.payload.turnId : detailRef.current?.thread.activeTurnId;
        if (turnId) setBackendProgress({ threadId: id!, turnId, receivedAt: new Date().toISOString() });
      }

      if (
        event.type === 'thread.output.delta' &&
        typeof event.payload.delta === 'string'
      ) {
        const eventTurnId =
          typeof event.payload.turnId === 'string' ? event.payload.turnId : null;
        const itemId =
          typeof event.payload.itemId === 'string' ? event.payload.itemId : null;
        const sequence =
          typeof event.payload.sequence === 'number' &&
          Number.isFinite(event.payload.sequence)
            ? event.payload.sequence
            : null;
        if (eventTurnId && itemId) {
          appendLiveAgentDelta(
            eventTurnId,
            itemId,
            event.payload.delta,
            sequence,
            event.payload.createdAt ?? event.timestamp,
            event.payload.text,
          );
        } else {
          queueLiveOutputDelta(event.payload.delta);
        }
        if (eventTurnId) {
          setOptimisticTurn((current) =>
            current &&
            (current.serverTurnId === null || current.serverTurnId === eventTurnId)
              ? {
                  ...current,
                  serverTurnId: eventTurnId,
                  id: eventTurnId,
                  status: current.status === 'failed' ? current.status : 'inProgress',
                  tokenUsage: current.tokenUsage,
                }
            : current,
          );
        }
      }

      if (event.type === 'thread.context.updated') {
        const nextContextUsage =
          event.payload.contextUsage &&
          typeof event.payload.contextUsage === 'object'
            ? event.payload.contextUsage
            : null;
        if (nextContextUsage) {
          const normalizedContextUsage =
            nextContextUsage as NonNullable<ThreadDto['contextUsage']>;
          setDetail((current) =>
            current
              ? {
                  ...current,
                  thread: {
                    ...current.thread,
                    contextUsage: mergeThreadContextUsage(current.thread.contextUsage, normalizedContextUsage),
                  },
                }
              : current,
          );
          setThreads((current) =>
            current.map((entry) =>
              entry.id === id
                ? {
                    ...entry,
                    contextUsage: mergeThreadContextUsage(entry.contextUsage, normalizedContextUsage),
                  }
                : entry,
            ),
          );
        }
      }

      if (event.type === 'thread.subagents.updated') {
        const activeSubagents = Array.isArray(event.payload.activeSubagents)
          ? event.payload.activeSubagents
          : [];
        setDetail((current) =>
          current ? { ...current, activeSubagents } : current,
        );
        if (detailRef.current) {
          detailRef.current = { ...detailRef.current, activeSubagents };
        }
      }

      if (
        event.type === 'thread.turn.token.updated' &&
        typeof event.payload.turnId === 'string' &&
        event.payload.tokenUsage &&
        typeof event.payload.tokenUsage === 'object'
      ) {
        const eventTurnId = event.payload.turnId;
        const tokenUsage = event.payload.tokenUsage as ThreadTurnTokenUsageDto;
        const metadata = {
          ...(typeof event.payload.model === 'string'
            ? { model: event.payload.model }
            : {}),
          ...(typeof event.payload.reasoningEffort === 'string'
            ? { reasoningEffort: event.payload.reasoningEffort as ThreadDto['reasoningEffort'] }
            : {}),
          ...(typeof event.payload.reasoningEffortAvailable === 'boolean'
            ? { reasoningEffortAvailable: event.payload.reasoningEffortAvailable }
            : {}),
        };
        const priceEstimate =
          event.payload.priceEstimate &&
          typeof event.payload.priceEstimate === 'object'
            ? (event.payload.priceEstimate as ThreadTurnPriceEstimateDto)
            : null;

        setDetail((current) => {
          if (!current) {
            return current;
          }

          const nextTurns = mergeTurnTokenUsage(
            current.turns,
            eventTurnId,
            tokenUsage,
            priceEstimate,
            metadata,
          );

          return nextTurns === current.turns
            ? current
            : {
                ...current,
                turns: nextTurns,
              };
        });

        setOptimisticTurn((current) =>
          current &&
          (current.serverTurnId === eventTurnId || current.id === eventTurnId)
            ? {
                ...current,
                ...metadata,
                tokenUsage,
                priceEstimate,
              }
            : current,
        );
      }

      if (event.type === 'thread.persistence.failed') {
        setError(String(event.payload.message ?? translate("workbench.unableToSaveOutput")));
      }
      if (event.type === 'thread.updated' && event.payload.reason === 'model_pricing_updated') {
        window.dispatchEvent(new Event('model-catalog-updated'));
      }
      if (event.type === 'thread.updated' && Array.isArray(event.payload.pendingSteers)) {
        const pendingSteers = event.payload.pendingSteers as ThreadDetailDto['pendingSteers'];
        setDetail(current => current ? {...current, pendingSteers} : current);
        if (detailRef.current) detailRef.current = {...detailRef.current, pendingSteers};
        setOptimisticSteers(current => current.filter(item => !steerAcknowledged(item, pendingSteers)));
        return;
      }
      if (
        event.type === 'thread.turn.started' ||
        event.type === 'thread.turn.completed' ||
        event.type === 'thread.turn.failed' ||
        event.type === 'thread.updated' ||
        event.type === 'thread.goal.updated' ||
        event.type === 'thread.goal.cleared' ||
        event.type === 'thread.request.created' ||
        event.type === 'thread.request.resolved'
      ) {
        if (event.type === 'thread.turn.completed' || event.type === 'thread.turn.failed' || event.type === 'thread.updated') {
          if (detailRef.current) detailRef.current = applyTurnSettlement(detailRef.current, event);
          setDetail(current => current ? applyTurnSettlement(current, event) : current);
        }
        if (event.type === 'thread.updated' && ['children_changed','child_deleted'].includes(String(event.payload.reason))) {
          void loadPageContext({seedThread:detailRef.current?.thread ?? null});
        }
        if (event.type === 'thread.goal.updated') {
          const goal =
            event.payload.goal && typeof event.payload.goal === 'object'
              ? (event.payload.goal as NonNullable<ThreadDetailDto['goal']>)
              : null;
          const goalHistory =
            Array.isArray(event.payload.goalHistory)
              ? (event.payload.goalHistory as NonNullable<ThreadDetailDto['goalHistory']>)
              : null;
          setGoalState({
            status: 'ready',
            data: goal,
            error: null,
          });
          setDetail((current) =>
            current
              ? goalHistory
                ? {
                    ...current,
                    goal,
                    goalHistory,
                  }
                : goal
                  ? {
                      ...current,
                      goal,
                      goalHistory: mergeGoalHistory(current.goalHistory ?? [], goal),
                    }
                  : {
                      ...current,
                      goal,
                    }
              : current,
          );
        }
        if (event.type === 'thread.goal.cleared') {
          const goalHistory =
            Array.isArray(event.payload.goalHistory)
              ? (event.payload.goalHistory as NonNullable<ThreadDetailDto['goalHistory']>)
              : null;
          setGoalState({
            status: 'ready',
            data: null,
            error: null,
          });
          setDetail((current) =>
            current
              ? goalHistory
                ? {
                    ...current,
                    goal: null,
                    goalHistory,
                  }
                : {
                    ...current,
                    goal: null,
                  }
              : current,
          );
        }
        if (event.type !== 'thread.turn.completed') {
          refreshThreadDetailSilently();
        }
        if (event.type === 'thread.turn.started') {
          clearBufferedLiveOutput();
          setLiveOutput('');
          setLiveItems(null);
          terminalTurnPendingRef.current = null;
          const eventTurnId =
            typeof event.payload.turnId === 'string' ? event.payload.turnId : null;
          if (eventTurnId) {
            setOptimisticTurn((current) =>
              current
                ? {
                    ...current,
                    serverTurnId: eventTurnId,
                    id: eventTurnId,
                    status: current.status === 'failed' ? current.status : 'inProgress',
                    error: null,
                    tokenUsage: current.tokenUsage,
                  }
                : current,
            );
          }
        }
        if ((event.type === 'thread.turn.completed' || (event.type === 'thread.turn.failed' && !event.payload.willRetry))
          && (!detailRef.current?.thread.activeTurnId || detailRef.current.thread.activeTurnId === event.payload.turnId)) {
          // The Supervisor follows a turn end with thread.updated once it has
          // persisted the turn. Read the summary anyway if none follows.
          const endedAt = Date.now();
          const timer = window.setTimeout(() => {
            turnEndTimers.delete(timer);
            if (!isDisposed && detailLoadStartedAtRef.current < endedAt) refreshThreadDetailSilently();
          }, TURN_END_REFRESH_GRACE_MS);
          turnEndTimers.add(timer);
          clearBufferedLiveOutput();
          setLiveOutput('');
          const eventTurnId =
            typeof event.payload.turnId === 'string' ? event.payload.turnId : null;
          if (eventTurnId) {
            terminalTurnPendingRef.current = eventTurnId;
            const terminalStatus =
              event.type === 'thread.turn.failed'
                ? 'failed'
                : event.payload.status;
            const terminalError =
              typeof event.payload.error === 'string'
                ? event.payload.error
                : event.type === 'thread.turn.failed'
                  ? translate("workbench.unableToCompleteTheTurn")
                  : null;
            setOptimisticTurn((current) =>
              current &&
              (current.serverTurnId === eventTurnId || current.id === eventTurnId)
                ? {
                    ...current,
                    status: terminalStatus,
                    error: terminalError,
                    tokenUsage: current.tokenUsage,
                  }
                : current,
            );
          }
        }
      }

      if (
        event.type === 'thread.request.created' &&
        isThreadActionRequest(event.payload.request)
      ) {
        resolvedRequestIdsRef.current.delete(event.payload.request.id);
        requestArrivalsRef.current.set(event.payload.request.id, Date.now());
        setDetail((current) =>
          current ? mergePendingRequestIntoDetail(current, event.payload.request) : current,
        );
      }

      if (
        event.type === 'thread.request.resolved' &&
        typeof event.payload.requestId === 'string'
      ) {
        const requestId = event.payload.requestId;
        resolvedRequestIdsRef.current.add(requestId);
        setDetail((current) =>
          current ? removePendingRequestFromDetail(current, requestId) : current,
        );
      }

      if (
        (event.type === 'thread.item.started' ||
          event.type === 'thread.item.completed') &&
        event.payload.item &&
        typeof event.payload.item === 'object' &&
        typeof event.payload.turnId === 'string'
      ) {
        const eventTurnId = event.payload.turnId;
        const liveItem = event.payload.item as ThreadDetailDto['turns'][number]['items'][number];
        if (typeof liveItem.id === 'string' && typeof liveItem.text === 'string') {
          if (liveItem.kind === 'contextCompaction' && liveItem.id.startsWith('manual-compact:')) {
            setDetail(current => current ? appendManualCompaction(current, liveItem) : current);
          } else {
            upsertLiveTimelineItem(eventTurnId, liveItem);
          }
        }
      }

      if (
        event.type === 'thread.plan.updated' &&
        Array.isArray(event.payload.plan)
      ) {
        setLivePlan({
          turnId: String(event.payload.turnId ?? ''),
          explanation:
            typeof event.payload.explanation === 'string'
              ? event.payload.explanation
              : null,
          plan: event.payload.plan as Array<{ step: string; status: string }>,
          updatedAt: event.timestamp,
        });
      }
    };

    const sendSupervisorPing = () => {
      const activeSocket = supervisorSocketRef.current;
      if (!activeSocket || activeSocket.readyState !== SOCKET_OPEN) {
        return;
      }

      try {
        activeSocket.send(
          JSON.stringify({
            type: 'supervisor.ping',
            timestamp: new Date().toISOString(),
          }),
        );
      } catch {
        supervisorRecoveryPendingRef.current = true;
        closeSupervisorSocket();
        scheduleReconnect();
        syncRealtimeConnectionState();
      }
    };

    const connectSocket = () => {
      if (isDisposed || !routeActiveRef.current || !supervisorBrowserOnlineRef.current) {
        syncRealtimeConnectionState();
        return;
      }
      if (document.visibilityState === 'hidden') return;

      const socketState = supervisorSocketRef.current?.readyState ?? SOCKET_CLOSED;
      if (socketState === SOCKET_CONNECTING || socketState === SOCKET_OPEN) {
        syncRealtimeConnectionState();
        return;
      }

      const nextSocket = connectSupervisorEvents(handleSocketEvent, { deviceId: relayRouteDeviceId, threadId: id });
      supervisorSocketRef.current = nextSocket;
      syncRealtimeConnectionState();

      nextSocket.addEventListener('message', (message) => {
        if (supervisorSocketRef.current !== nextSocket) {
          return;
        }

        try {
          const parsed = JSON.parse(
            message.data as string,
          ) as SupervisorSocketServerEnvelope;
          if (
            parsed.type === 'supervisor.connected' ||
            parsed.type === 'supervisor.pong'
          ) {
            supervisorHeartbeatRef.current.receive(Date.now());
            syncRealtimeConnectionState();
          }
        } catch {
          // Ignore malformed socket payloads.
        }
      });

      nextSocket.addEventListener('open', () => {
        if (supervisorSocketRef.current !== nextSocket) {
          return;
        }

        supervisorHeartbeatRef.current.probe(Date.now());
        const reconnected = socketOpenedBefore;
        socketOpenedBefore = true;
        supervisorRecoveryPendingRef.current = false;
        const known = detailRef.current?.thread.id === id ? detailRef.current : null;
        if (reconnected) {
          // Events may have been missed while the socket was down.
          refreshThreadDetailSilently();
          threadListRef.current.refresh(0);
          capabilityRefreshRef.current.request(0);
          quickAskRef.current.refresh();
        } else if (known) {
          // The first summary is current unless a running turn's events
          // slipped in before the socket subscribed.
          if (threadIsActive(known)) refreshThreadDetailSilently();
        } else if (detailLoadsInFlightRef.current > 0) {
          recheckAfterFirstOpenRef.current = true;
        } else {
          refreshThreadDetailSilently();
        }
        threadView.socketOpened();
        sendSupervisorPing();
        syncRealtimeConnectionState();
      });

      nextSocket.addEventListener('close', () => {
        if (isDisposed || supervisorSocketRef.current !== nextSocket) return;
        closeSupervisorSocket();
        supervisorRecoveryPendingRef.current = true;
        scheduleReconnect();
        syncRealtimeConnectionState();
      });

      nextSocket.addEventListener('error', () => {
        if (isDisposed || supervisorSocketRef.current !== nextSocket) return;
        closeSupervisorSocket();
        supervisorRecoveryPendingRef.current = true;
        scheduleReconnect();
        syncRealtimeConnectionState();
      });
    };

    const runHealthCheck = async () => {
      if (
        isDisposed ||
        !routeActiveRef.current ||
        !supervisorBrowserOnlineRef.current ||
        supervisorHealthInFlightRef.current
      ) {
        return;
      }

      supervisorHealthInFlightRef.current = true;
      syncRealtimeConnectionState();

      try {
        await fetchSupervisorHealth(relayRouteDeviceId);
        supervisorHealthOkAtRef.current = new Date().toISOString();
        const socketState = supervisorSocketRef.current?.readyState ?? SOCKET_CLOSED;
        // A socket that opens refreshes the thread itself; read it here only
        // while the socket stays down.
        if (supervisorRecoveryPendingRef.current && socketState === SOCKET_CLOSED) {
          supervisorRecoveryPendingRef.current = false;
          refreshThreadDetailSilently();
        }
        if (socketState !== SOCKET_OPEN) {
          connectSocket();
        }
      } catch {
        supervisorHealthOkAtRef.current = null;
        supervisorRecoveryPendingRef.current = true;
        scheduleReconnect();
      } finally {
        supervisorHealthInFlightRef.current = false;
        syncRealtimeConnectionState();
      }
    };

    const handleBrowserOnline = () => {
      supervisorBrowserOnlineRef.current = true;
      supervisorRecoveryPendingRef.current = true;
      syncRealtimeConnectionState();
      connectSocket();
      void runHealthCheck();
    };

    const handleBrowserOffline = () => {
      supervisorBrowserOnlineRef.current = false;
      supervisorHealthOkAtRef.current = null;
      supervisorHeartbeatRef.current.reset();
      supervisorRecoveryPendingRef.current = true;
      clearReconnectTimer();
      closeSupervisorSocket();
      syncRealtimeConnectionState();
    };

    const runHeartbeat = () => {
      // A missed "online" event (sleep, a network switch) must not leave the
      // page offline until a reload.
      if (!isDisposed && !supervisorBrowserOnlineRef.current && navigator.onLine) {
        handleBrowserOnline();
        return;
      }
      if (isDisposed || !routeActiveRef.current || !supervisorBrowserOnlineRef.current) {
        syncRealtimeConnectionState();
        return;
      }
      if (document.visibilityState === 'hidden') return;

      const socketState = supervisorSocketRef.current?.readyState ?? SOCKET_CLOSED;
      if (
        socketState === SOCKET_OPEN &&
        supervisorHeartbeatRef.current.timedOut(Date.now())
      ) {
        supervisorRecoveryPendingRef.current = true;
        closeSupervisorSocket();
        scheduleReconnect();
      } else if (socketState === SOCKET_OPEN) {
        sendSupervisorPing();
      } else if (socketState !== SOCKET_CONNECTING) {
        connectSocket();
      }

      // The socket's pongs prove the Supervisor is reachable; check HTTP
      // health only while it is down, and not from a hidden tab.
      if ((supervisorSocketRef.current?.readyState ?? SOCKET_CLOSED) !== SOCKET_OPEN) {
        void runHealthCheck();
      }
      syncRealtimeConnectionState();
    };

    const handleVisibilityChange = () => {
      if (document.visibilityState === 'hidden') {
        wasHidden = true;
        return;
      }
      const returned = wasHidden;
      wasHidden = false;
      supervisorHeartbeatRef.current.probe(Date.now());
      // A suspended tab's socket can stop delivering without closing, so a
      // running turn may have missed events. A socket that reopens reads the
      // summary itself; one that still looks open does not, so read it here.
      if (returned && threadIsActive(detailRef.current)
        && (supervisorSocketRef.current?.readyState ?? SOCKET_CLOSED) === SOCKET_OPEN) {
        refreshThreadDetailSilently();
      }
      runHeartbeat();
    };

    window.addEventListener('online', handleBrowserOnline);
    window.addEventListener('offline', handleBrowserOffline);
    document.addEventListener('visibilitychange', handleVisibilityChange);
    connectSocket();
    heartbeatIntervalId = window.setInterval(
      runHeartbeat,
      SUPERVISOR_HEALTHCHECK_INTERVAL_MS,
    );

    return () => {
      isDisposed = true;
      window.removeEventListener('online', handleBrowserOnline);
      window.removeEventListener('offline', handleBrowserOffline);
      document.removeEventListener('visibilitychange', handleVisibilityChange);
      clearReconnectTimer();
      if (heartbeatIntervalId !== null) {
        window.clearInterval(heartbeatIntervalId);
      }
      if (detailRefreshTimer !== null) window.clearTimeout(detailRefreshTimer);
      turnEndTimers.forEach(timer => window.clearTimeout(timer));
      clearBufferedLiveOutput();
      closeSupervisorSocket();
    };
  }, [
    appendLiveAgentDelta,
    clearBufferedLiveOutput,
    deliveries.refresh,
    id,
    routeActive,
    relayRouteDeviceId,
    loadThreadDetail,
    queueLiveOutputDelta,
    loadPageContext,
    syncRealtimeConnectionState,
    threadView,
    upsertLiveTimelineItem,
  ]);

  // Socket events drive a running turn. Poll its summary only while no socket
  // is open, after the first load, and never from a hidden tab.
  const realtimeSocketOpen = realtimeConnection.socketOpen;
  const turnActivityPending =
    detail != null &&
    (detail.thread.activeTurnId != null ||
      detail.thread.status === 'running' ||
      optimisticTurn !== null ||
      optimisticSteers.length > 0 ||
      liveOutput.length > 0 ||
      livePlan !== null ||
      liveItems !== null);
  useEffect(() => {
    if (!routeActive || !turnActivityPending || realtimeSocketOpen) {
      return;
    }

    const intervalId = window.setInterval(() => {
      if (document.visibilityState === 'hidden') return;
      void loadThreadDetail({
        showLoading: false,
        clearError: false,
        reportError: false,
      });
    }, ACTIVE_THREAD_REFRESH_INTERVAL_MS);

    return () => {
      window.clearInterval(intervalId);
    };
  }, [routeActive, turnActivityPending, realtimeSocketOpen, loadThreadDetail]);

  const handleLoadEarlierTurns = useCallback(async () => {
    if (!detail || detail.turns.length === 0 || loadingEarlier) {
      return;
    }

    const requestRouteKey = routeKey;
    setLoadingEarlier(true);
    setError(null);

    try {
      const earliestLoadedTurnId = detail.turns[0]?.id;
      const earlier = await fetchThreadDetail(id, {
        limit: DETAIL_TURN_PAGE_SIZE,
        ...(earliestLoadedTurnId ? { beforeTurnId: earliestLoadedTurnId } : {}),
      }, relayRouteDeviceId);
      if (!caches.isCurrent()) return;
      const mergeWith = (base: ThreadDetailDto | null): ThreadDetailDto =>
        base
          ? {
              ...base,
              turns: prependTurns(base.turns, earlier.turns),
              totalTurnCount: Math.max(
                base.totalTurnCount ?? base.turns.length,
                earlier.totalTurnCount ?? earlier.turns.length,
              ),
            }
          : earlier;
      const cachedBase =
        activeRouteRef.current === requestRouteKey
          ? (detailRef.current ?? recentThreadDetails.get(requestRouteKey) ?? detail)
          : (recentThreadDetails.get(requestRouteKey) ?? null);
      const nextCached = mergeWith(cachedBase);
      rememberThreadDetail(caches, requestRouteKey, nextCached);
      if (activeRouteRef.current !== requestRouteKey) return;
      detailRef.current = nextCached;
      setDetail((current) => mergeWith(current));
    } catch (caught) {
      if (activeRouteRef.current !== requestRouteKey) return;
      setError(
        caught instanceof Error
          ? caught.message
          : translate("workbench.unableToLoadEarlierTurns"),
      );
    } finally {
      if (activeRouteRef.current === requestRouteKey) {
        setLoadingEarlier(false);
      }
    }
  }, [caches, detail, id, loadingEarlier, recentThreadDetails, relayRouteDeviceId, routeKey]);

  async function performPromptSubmission(input: SendThreadPromptRequestInput) {
    if (activeView === 'shell') {
      if (detail?.thread.isLoaded === false) {
        await handleThreadConnectionToggle({ attachShell: true });
        return false;
      }

      let attemptedShellConnection = false;
      if (shellControlState?.shellInputEnabled !== true) {
        if (
          shellControlState?.loading === false &&
          shellControlState?.isConnecting !== true &&
          shellControlState?.status !== 'creating' &&
          shellControlState?.status !== 'workspace_missing'
        ) {
          await shellPanelRef.current?.toggleConnection();
          attemptedShellConnection = true;
        }
        if (shellControlState?.isConnecting === true) {
          setError(translate("workbench.connectingToTheShellTryAgainAfter"));
          return false;
        }
      }

      const sent = shellPanelRef.current?.sendCommand(input.prompt) ?? false;
      if (!sent) {
        setError(
          attemptedShellConnection
            ? translate("workbench.shellIsStillAttachingTryAgainAfter")
            : translate("workbench.connectTheShellBeforeSendingCommands"),
        );
        return false;
      } else {
        setError(null);
      }
      return true;
    }

    if (promptDisabledReason) {
      setError(promptDisabledReason);
      return false;
    }
    if ((input.attachments?.length ?? 0) > 10) {
      setError(translate("workbench.aPromptCanIncludeAtMost10"));
      return false;
    }
    if (input.delivery === 'steer' && detailRef.current?.thread.status === 'running'
      && backendCapabilities?.turns.steer === false) {
      setError(translate("workbench.thisBackendDoesNotSupportSteeringAn"));
      return false;
    }

    setBusy(true);
    setError(null);
    // A sent prompt shows only in the transcript: the composer empties now and
    // the send key spins. A prompt that is not sent goes back to the composer,
    // ahead of anything typed meanwhile. The setter stays bound to this thread.
    const restoreChatDraft = setChatDraft;
    let sentDraft: { prompt: string; attachments: PromptAttachmentUpload[] } | null = null;
    restoreChatDraft((current) => {
      sentDraft ??= current;
      return { prompt: '', attachments: [] };
    });
    const activeDetail = detailRef.current;
    const effectiveThread = activeDetail
      ? {
          ...activeDetail.thread,
          ...(pendingThreadSettingsRef.current ?? {}),
        }
      : null;
    const optimisticModel = effectiveThread?.model ?? null;
    const optimisticReasoningEffort = effectiveThread?.reasoningEffort ?? null;
    const typed = { routeKey, prompt: input.prompt, attachments: input.attachments?.length ?? 0 };
    const earlier = unconfirmedSend.current;
    const resending = earlier && earlier.routeKey === typed.routeKey && earlier.prompt === typed.prompt && earlier.attachments === typed.attachments ? earlier : null;
    unconfirmedSend.current = null;
    setSendUnconfirmed(false);
    const clientRequestId = resending?.clientRequestId ?? createClientRequestId();
    const optimisticTurnId = `optimistic-${Date.now()}`;
    const optimisticSteerId = `optimistic-steer-${clientRequestId}`;
    const optimisticStartedAt = new Date().toISOString();
    let optimisticAttachmentPreviews: OptimisticAttachmentPreview[] = [];
    let pendingShownAs: 'turn' | 'steer' | null = null;
    const showPendingPrompt = (steerTurnId: string | null) => {
      if (steerTurnId) {
        if (pendingShownAs === 'turn') {
          setOptimisticTurn((current) => current && current.id === optimisticTurnId ? null : current);
        }
        setOptimisticSteers((current) => [
          ...current.filter((steer) => steer.id !== optimisticSteerId),
          {
            id: optimisticSteerId,
            clientRequestId,
            turnId: steerTurnId,
            prompt: input.prompt,
            createdAt: optimisticStartedAt,
            status: 'steering',
            delivery: input.delivery === 'steer' ? 'steer' : 'continuation',
          },
        ]);
        pendingShownAs = 'steer';
        return;
      }
      if (pendingShownAs === 'steer') {
        setOptimisticSteers((current) => current.filter((steer) => steer.id !== optimisticSteerId));
      }
      if (pendingShownAs === 'turn') return;
      optimisticAttachmentPreviews = buildOptimisticAttachmentPreviews(
        input.attachments,
      );
      clearBufferedLiveOutput();
      setLiveOutput('');
      setOptimisticTurn({
        id: optimisticTurnId,
        clientRequestId,
        serverTurnId: null,
        startedAt: optimisticStartedAt,
        status: 'sending',
        error: null,
        prompt: input.prompt,
        attachmentPreviews: optimisticAttachmentPreviews,
        model: optimisticModel,
        reasoningEffort: optimisticReasoningEffort,
        reasoningEffortAvailable: getReasoningEffortAvailability(
          modelOptions,
          optimisticModel,
        ),
        tokenUsage: null,
        priceEstimate: null,
      });
      pendingShownAs = 'turn';
    };
    const withdrawPendingPrompt = () => {
      setOptimisticSteers((current) =>
        current.filter((steer) => steer.clientRequestId !== clientRequestId),
      );
      setOptimisticTurn((current) =>
        current && current.id === optimisticTurnId ? null : current,
      );
      restoreChatDraft((current) => {
        const sent = sentDraft;
        if (!sent || (!sent.prompt && sent.attachments.length === 0)) return current;
        if (!current.prompt && current.attachments.length === 0) return sent;
        return {
          prompt: [sent.prompt, current.prompt].filter(Boolean).join('\n\n'),
          attachments: [...sent.attachments, ...current.attachments],
        };
      });
    };
    const runningTurnId = (thread: ThreadDto | null | undefined) =>
      activeView === 'chat' && thread?.status === 'running' ? thread.activeTurnId : null;

    setScrollRequestKey((current) => current + 1);
    if (input.attachments?.length) {
      // The prompt shows while its files upload; their progress stays in the composer.
      showPendingPrompt(runningTurnId(effectiveThread));
      try {
        const prepared = await attachmentUploads.upload(input);
        if (!prepared || activeRouteRef.current !== routeKey) {
          withdrawPendingPrompt();
          setBusy(false);
          return false;
        }
        input = prepared;
        // Large files are uploaded first and their placeholders become paths.
        const preparedPrompt = prepared.prompt;
        setOptimisticTurn((current) => current && current.id === optimisticTurnId ? { ...current, prompt: preparedPrompt } : current);
        setOptimisticSteers((current) => current.map((steer) => steer.id === optimisticSteerId ? { ...steer, prompt: preparedPrompt } : steer));
      } catch (caught) {
        withdrawPendingPrompt();
        setError(caught instanceof ApiError ? caught.payload.message : caught instanceof Error ? caught.message : translate("workbench.unableToSendPrompt"));
        setBusy(false);
        return false;
      }
    }

    try {
      let currentDetail = detailRef.current;
      if (currentDetail && !currentDetail.thread.isLoaded && currentDetail.thread.status !== 'recovering') {
        const resumeSeedThread = {
          ...currentDetail.thread,
          ...(pendingThreadSettingsRef.current ?? {}),
        };
        const resumed = await resumeThread(
          id,
          {
            ...(currentDetail.thread.model ? { model: currentDetail.thread.model } : {}),
          },
        );
        if (activeRouteRef.current !== routeKey) {
          withdrawPendingPrompt();
          return false;
        }
        const resumedDetail = {
          ...resumed,
          thread: {
            ...resumed.thread,
            model: resumeSeedThread.model ?? resumed.thread.model,
            reasoningEffort:
              resumeSeedThread.reasoningEffort ?? resumed.thread.reasoningEffort,
            collaborationMode:
              resumeSeedThread.collaborationMode ??
              resumed.thread.collaborationMode,
          },
        };
        currentDetail = resumedDetail;
        detailRef.current = resumedDetail;
        setDetail((current) =>
          current
            ? {
                ...resumedDetail,
                turns: appendLatestTurns(
                  current.turns,
                  resumedDetail.turns,
                  resumedDetail.thread.activeTurnId,
                ),
              }
            : resumedDetail,
        );
        setThreads((current) =>
          current.map((entry) =>
            entry.id === resumedDetail.thread.id ? resumedDetail.thread : entry,
          ),
        );
      }

      const currentEffectiveThread = currentDetail
        ? {
            ...currentDetail.thread,
            ...(pendingThreadSettingsRef.current ?? {}),
          }
        : null;
      const steerTargetTurnId = runningTurnId(currentEffectiveThread);
      const shouldSteer = Boolean(steerTargetTurnId);
      showPendingPrompt(steerTargetTurnId);

      const promptInput = {
        prompt: input.prompt,
        clientRequestId,
        ...(currentEffectiveThread?.model ? { model: currentEffectiveThread.model } : {}),
        ...(currentEffectiveThread?.reasoningEffort
          ? { reasoningEffort: currentEffectiveThread.reasoningEffort }
          : {}),
        ...(currentEffectiveThread?.collaborationMode
          ? { collaborationMode: currentEffectiveThread.collaborationMode }
          : {}),
        ...(input.attachments?.length ? { attachments: input.attachments } : {}),
      };
      let thread: ThreadDto;
      try {
        thread = await sendThreadPrompt(id, promptInput);
      } catch (caught) {
        if (sendWasNotAnswered(caught)) {
          unconfirmedSend.current = { ...typed, clientRequestId };
          setSendUnconfirmed(true);
          throw caught;
        }
        // The id is taken: the send that got no answer had arrived.
        if (!resending || !(caught instanceof ApiError && caught.statusCode === 409)) throw caught;
        thread = (await fetchThreadDelivery(id)).thread;
      }
      if (resending && activeRouteRef.current === routeKey) {
        // It may have run and ended meanwhile: show what the device has.
        setOptimisticSteers((current) => current.filter((steer) => steer.clientRequestId !== clientRequestId));
        setOptimisticTurn((current) => current && current.id === optimisticTurnId ? null : current);
        await runDetailMutation(() => fetchThreadDetail(id, {}, relayRouteDeviceId));
        return true;
      }
      if (activeRouteRef.current !== routeKey) return true;
      const nextThread =
        pendingThreadSettingsRef.current &&
        Object.keys(pendingThreadSettingsRef.current).length > 0
          ? {
              ...thread,
              ...pendingThreadSettingsRef.current,
            }
          : thread;
      setDetail((current) => (current ? { ...current, thread: nextThread } : current));
      setThreads((current) =>
        current.map((entry) => (entry.id === nextThread.id ? nextThread : entry)),
      );
      if (shouldSteer && steerTargetTurnId) {
        // The prompt response acknowledges persistence. Read only the queue if
        // its WebSocket receipt has not arrived; never wait for a history poll.
        if (!detailRef.current?.pendingSteers.some((item) => item.clientRequestId === clientRequestId)) {
          // A later load or mutation (such as Steer on this row) is newer than
          // this read; applying it would put the steered row back (issue #171).
          const epoch = loadRequestIdRef.current;
          void fetchThreadDelivery(id).then((delivery) => {
            if (activeThreadIdRef.current !== id || loadRequestIdRef.current !== epoch) return;
            setDetail((current) => current ? { ...current, pendingSteers: delivery.pendingSteers } : current);
            setOptimisticSteers((current) => current.filter((item) => !steerAcknowledged(item, delivery.pendingSteers)));
          }).catch(() => { /* Realtime or the normal summary poll can recover. */ });
        }
        const fellBackToNewTurn =
          nextThread.activeTurnId !== null &&
          nextThread.activeTurnId !== steerTargetTurnId &&
          nextThread.lastTurnStartedAt !== currentEffectiveThread?.lastTurnStartedAt;

        if (fellBackToNewTurn) {
          optimisticAttachmentPreviews = buildOptimisticAttachmentPreviews(
            input.attachments,
          );
          clearBufferedLiveOutput();
          setLiveOutput('');
          setLivePlan(null);
          setOptimisticSteers((current) =>
            current.filter((steer) => steer.id !== optimisticSteerId),
          );
          setOptimisticTurn({
            id: optimisticTurnId,
            clientRequestId,
            serverTurnId: nextThread.activeTurnId,
            startedAt: nextThread.lastTurnStartedAt ?? optimisticStartedAt,
            status: 'inProgress',
            error: null,
            prompt: input.prompt,
            attachmentPreviews: optimisticAttachmentPreviews,
            model: optimisticModel,
            reasoningEffort: optimisticReasoningEffort,
            reasoningEffortAvailable: getReasoningEffortAvailability(
              modelOptions,
              optimisticModel,
            ),
            tokenUsage: null,
            priceEstimate: null,
          });
        } else {
          setOptimisticSteers((current) =>
            current.map((steer) =>
              steer.id === optimisticSteerId
                ? {
                    ...steer,
                    turnId: nextThread.activeTurnId ?? steer.turnId,
                    status: 'accepted',
                  }
                : steer,
            ),
          );
        }
      } else {
        // A turn that was already running when this was sent is not this prompt's
        // (the server may still have been finishing it): wait for the new one.
        const startedTurnId = nextThread.activeTurnId && nextThread.activeTurnId !== currentEffectiveThread?.activeTurnId
          ? nextThread.activeTurnId : null;
        setOptimisticTurn((current) =>
          current && current.id === optimisticTurnId
            ? {
                ...current,
                id: startedTurnId ?? current.id,
                serverTurnId: startedTurnId ?? current.serverTurnId,
                status: 'inProgress',
                error: null,
                tokenUsage: current.tokenUsage,
                priceEstimate: current.priceEstimate,
              }
            : current,
        );
        setLivePlan(null);
      }
      if (input.delivery === 'steer' && shouldSteer && steerTargetTurnId) {
        try {
          await runDetailMutation(() => steerSubmittedPrompt(id, clientRequestId, steerTargetTurnId));
        } catch (caught) {
          // Acceptance succeeded. Keep the durable message and clear the draft,
          // rather than inviting a second submission of the same prompt. It stays
          // queued on the server, so it shows under Queued.
          setOptimisticSteers((current) => current.map((steer) => steer.clientRequestId === clientRequestId ? { ...steer, delivery: 'continuation' } : steer));
          setError(translate("workbench.messageSavedButSteerCouldNotBe", { value1: caught instanceof Error ? caught.message : translate("workbench.tryTheQueuedMessageAfterReconnecting") }));
        }
      }
      return true;
    } catch (caught) {
      const message =
        caught instanceof ApiError
          ? caught.payload.message
          : caught instanceof Error
            ? caught.message
            : translate("workbench.unableToSendPrompt");
      if (caught instanceof ApiError) {
        setError(caught.payload.message);
      } else {
        setError(message);
      }
      withdrawPendingPrompt();
      return false;
    } finally {
      setBusy(false);
    }
  }

  // The compact detail leaves the goal out; a harness with goals loads it once
  // per opened thread, so the composer can show a running goal (§12 modes).
  const goalsAvailable = Boolean(backendCapabilities?.controls.goals);
  const goalLoadedFor = useRef<string | null>(null);
  useEffect(() => {
    if (!goalsAvailable || !detailIsRouteThread(detail, id) || goalLoadedFor.current === routeKey) return;
    goalLoadedFor.current = routeKey;
    void handleOpenGoal();
    // eslint-disable-next-line react-hooks/exhaustive-deps -- once per opened thread
  }, [goalsAvailable, detail?.thread.id, routeKey]);

  async function handlePrompt(input: SendThreadPromptRequestInput) {
    if (activeRouteRef.current !== routeKey || promptSubmissionOwner.inFlight) return false;
    promptSubmissionOwner.inFlight = true;
    try {
      return await performPromptSubmission(input);
    } finally {
      promptSubmissionOwner.inFlight = false;
    }
  }

  async function ensureThreadConnectedForGoal() {
    const currentDetail = detailRef.current;
    if (!currentDetail) {
      setError(translate("workbench.threadDetailIsStillLoading"));
      return false;
    }

    if (currentDetail.thread.isLoaded) {
      return true;
    }

    setBusy(true);
    setError(null);

    try {
      const resumed = await resumeThread(
        id,
        {
          ...(currentDetail.thread.model ? { model: currentDetail.thread.model } : {}),
        },
        relayRouteDeviceId,
      );
      if (activeRouteRef.current === routeKey) {
        applyDetailResponseRef.current(resumed, { fromResume: true });
        setDetailFresh(true);
      }
      return true;
    } catch (caught) {
      setError(
        caught instanceof Error
          ? caught.message
          : translate("workbench.unableToConnectThisThreadBeforeSetting"),
      );
      return false;
    } finally {
      setBusy(false);
    }
  }

  async function handleComposerGoalSubmit(input: {
    objective?: string | null;
    status?: NonNullable<ThreadDetailDto['goal']>['status'] | null;
    tokenBudget?: number | null;
  }) {
    const objective = input.objective?.trim() ?? '';
    const optimisticTurnId = objective
      ? `optimistic-goal-${Date.now()}`
      : null;
    const startedAt = new Date().toISOString();
    const currentDetail = detailRef.current;
    const optimisticThread = currentDetail?.thread ?? null;

    if (optimisticTurnId) {
      setScrollRequestKey((current) => current + 1);
      setOptimisticTurn({
        id: optimisticTurnId,
        serverTurnId: null,
        startedAt,
        status: 'sending',
        error: null,
        prompt: objective,
        attachmentPreviews: [],
        model: optimisticThread?.model ?? null,
        reasoningEffort: optimisticThread?.reasoningEffort ?? null,
        reasoningEffortAvailable: getReasoningEffortAvailability(
          modelOptions,
          optimisticThread?.model ?? null,
        ),
        tokenUsage: null,
        priceEstimate: null,
      });
    }

    try {
      await handleUpdateGoal(input);
      await loadThreadDetail({
        showLoading: false,
        clearError: false,
        reportError: false,
      });
      if (optimisticTurnId) {
        setOptimisticTurn((current) =>
          current && current.id === optimisticTurnId
            ? {
                ...current,
                status: 'completed',
                error: null,
              }
            : current,
        );
      }
    } catch (caught) {
      const message =
        caught instanceof ApiError
          ? caught.payload.message
          : caught instanceof Error
            ? caught.message
            : translate("workbench.unableToSetGoal");
      setError(message);
      if (optimisticTurnId) {
        setOptimisticTurn((current) =>
          current && current.id === optimisticTurnId
            ? {
                ...current,
                status: 'failed',
                error: message,
              }
            : current,
        );
      }
      throw caught;
    }
  }

  async function handleThreadConnectionToggle(options?: { attachShell?: boolean }) {
    if (!detail) {
      return;
    }

    setBusy(true);
    setError(null);
    clearBufferedLiveOutput();
    setLiveOutput('');

    try {
      if (detail.thread.isLoaded && detail.thread.status !== 'recovering') {
        const disconnected = await disconnectThread(id);
        setDetail((current) =>
          current
            ? {
                ...disconnected,
                turns: appendLatestTurns(
                  current.turns,
                  disconnected.turns,
                  disconnected.thread.activeTurnId,
                ),
              }
            : disconnected,
        );
        setShellControlState(null);
        setThreads((current) =>
          current.map((entry) =>
            entry.id === disconnected.thread.id ? disconnected.thread : entry,
          ),
        );
        setPendingShellConnectionToggle(false);
        return;
      }

      const resumed = await resumeThread(
        id,
        {
          ...(detail.thread.model ? { model: detail.thread.model } : {}),
        },
        relayRouteDeviceId,
      );
      if (activeRouteRef.current === routeKey) {
        applyDetailResponseRef.current(resumed, { fromResume: true });
        setDetailFresh(true);
      }
      if (options?.attachShell && activeView === 'shell') {
        setPendingShellConnectionToggle(true);
      }
    } catch (caught) {
      setError(
        caught instanceof Error ? caught.message : translate("workbench.unableToChangeConnectionState"),
      );
    } finally {
        setBusy(false);
    }
  }

  async function handleInterrupt() {
    if (activeView === 'shell') {
      const sent = shellPanelRef.current?.sendControl('ctrl_c') ?? false;
      if (!sent) {
        setError(translate("workbench.connectTheShellBeforeSendingCtrlC"));
      } else {
        setError(null);
      }
      return;
    }

    setBusy(true);
    setError(null);
    interruptingRef.current = true;

    try {
      await runDetailMutation(async () => {
        if (detail?.thread.activeTurnId) {
          await interruptThread(id, { turnId: detail.thread.activeTurnId });
        } else {
          await interruptThread(id);
        }
        return fetchThreadDetail(id, {}, relayRouteDeviceId);
      });
      clearBufferedLiveOutput();
      setLiveOutput('');
    } catch (caught) {
      setError(
        caught instanceof Error ? caught.message : translate("workbench.unableToInterruptTurn"),
      );
    } finally {
      interruptingRef.current = false;
      setBusy(false);
    }
  }

  // A model's reasoning efforts are learned as the harness shows them, so the
  // list is fetched again where it is about to be read and after a switch.
  const refreshModelOptions = useCallback(() => {
    const threadId = detailRef.current?.thread.id;
    if (!threadId) return;
    void fetchThreadModels(threadId).then((models) => {
      if (models.length && detailRef.current?.thread.id === threadId) setModelOptions(models);
    }).catch(() => {});
  }, []);

  async function handleUpdateThreadSettings(input: {
    model?: string;
    reasoningEffort?: ThreadDto['reasoningEffort'];
    fastMode?: boolean;
    collaborationMode?: ThreadDto['collaborationMode'];
    sandboxMode?: ThreadDto['sandboxMode'];
    approvalMode?: ThreadDto['approvalMode'];
  }) {
    if (!detail) {
      return;
    }

    const previousDetail = detail;
    const mergedPendingThreadSettings: PendingThreadSettings = {
      ...(pendingThreadSettingsRef.current ?? {}),
      ...(input.model !== undefined ? { model: input.model } : {}),
      ...(input.reasoningEffort !== undefined
        ? { reasoningEffort: input.reasoningEffort }
        : {}),
      ...(input.fastMode !== undefined ? { fastMode: input.fastMode } : {}),
      ...(input.collaborationMode !== undefined
        ? { collaborationMode: input.collaborationMode }
        : {}),
      // The Supervisor sets how approvals are answered from the access level.
      ...(input.sandboxMode ? {
        sandboxMode: input.sandboxMode,
        approvalMode: input.sandboxMode === 'danger-full-access' ? 'yolo' as const : 'guarded' as const,
      } : {}),
      ...(input.approvalMode === 'auto' ? { sandboxMode: 'workspace-write' as const, approvalMode: input.approvalMode } : {}),
    };
    if (input.sandboxMode || input.approvalMode) setAutoApprovalEnded(false);
    const optimisticThread = {
      ...detail.thread,
      ...mergedPendingThreadSettings,
    };

    setSettingsBusy(true);
    pendingThreadSettingsRef.current = mergedPendingThreadSettings;
    detailRef.current = {
      ...detail,
      thread: optimisticThread,
    };
    setDetail((current) =>
      current
        ? {
            ...current,
            thread: optimisticThread,
          }
        : current,
    );
    setThreads((current) =>
      current.map((entry) =>
        entry.id === optimisticThread.id ? { ...entry, ...optimisticThread } : entry,
      ),
    );

    try {
      const updated = await updateThreadSettings(id, {
        ...(input.model !== undefined ? { model: input.model } : {}),
        ...(input.reasoningEffort !== undefined
          ? { reasoningEffort: input.reasoningEffort }
          : {}),
        ...(input.fastMode !== undefined ? { fastMode: input.fastMode } : {}),
        ...(input.collaborationMode !== undefined
          ? { collaborationMode: input.collaborationMode }
          : {}),
        ...(input.sandboxMode ? { sandboxMode: input.sandboxMode } : {}),
        ...(input.approvalMode ? { approvalMode: input.approvalMode } : {}),
      });
      pendingThreadSettingsRef.current = null;
      detailRef.current = previousDetail
        ? {
            ...previousDetail,
            thread: updated,
          }
        : null;
      setDetail((current) =>
        current
          ? {
              ...current,
              thread: updated,
            }
          : current,
      );
      setThreads((current) =>
        current.map((entry) => (entry.id === updated.id ? updated : entry)),
      );
      if (input.model !== undefined) refreshModelOptions();
    } catch (caught) {
      pendingThreadSettingsRef.current = null;
      detailRef.current = previousDetail;
      setDetail(previousDetail);
      setThreads((current) =>
        current.map((entry) =>
          entry.id === previousDetail.thread.id ? previousDetail.thread : entry,
        ),
      );
      setError(settingsError(caught, translate("workbench.unableToUpdateThreadSettings")));
    } finally {
      setSettingsBusy(false);
    }
  }

  const handleRespondToRequest = useCallback(async (
    requestId: string,
    input: RespondThreadActionRequestInput,
  ) => {
    if (!relayThreadCanControl) throw new Error(translate("workbench.thisSharedSessionIsViewOnly"));
    setRespondingRequestId(requestId);

    // The card shows a failure next to the answer it is about, with a retry.
    try {
      await runDetailMutation(async () => {
        const updated = await respondToThreadRequest(id, requestId, input);
        resolvedRequestIdsRef.current.add(requestId);
        return updated;
      });
    } catch (caught) {
      if (!requestIsGone(caught)) throw caught;
      resolvedRequestIdsRef.current.add(requestId);
      setDetail((current) => current ? removePendingRequestFromDetail(current, requestId) : current);
      void loadThreadDetailRef.current({ showLoading: false, clearError: false, reportError: false });
      return 'gone' as const;
    } finally {
      setRespondingRequestId(null);
    }
  }, [id, relayThreadCanControl, runDetailMutation]);

  const handleLoadHistoryItemDetail = useCallback(
    (itemId: string) => fetchThreadHistoryItemDetail(id, itemId),
    [id],
  );

  const handleLoadTurnDetail = useCallback(
    (turnId: string, options?: { tail?: number }) =>
      fetchThreadTurnDetail(id, turnId, relayRouteDeviceId, options),
    [id, relayRouteDeviceId],
  );

  const handleCancelPendingSteer = useCallback(
    async (threadId: string, pendingSteerId: string) => {
      setError(null);
      try {
        await runDetailMutation(() =>
          cancelPendingSteer(threadId, pendingSteerId),
        );
      } catch (caught) {
        setError(
          caught instanceof Error
            ? caught.message
            : translate("workbench.unableToCancelQueuedPrompt"),
        );
        throw caught;
      }
    },
    [runDetailMutation],
  );

  const handleSteerPendingPrompt = useCallback(
    async (threadId: string, pendingSteerId: string) => {
      setError(null);
      try {
        await runDetailMutation(() =>
          steerPendingPrompt(threadId, pendingSteerId),
        );
      } catch (caught) {
        setError(
          caught instanceof Error
            ? caught.message
            : translate("workbench.unableToSteerQueuedPrompt"),
        );
        throw caught;
      }
    },
    [runDetailMutation],
  );

  const handleResumePendingPrompt = useCallback(
    async (threadId: string, pendingSteerId: string) => {
      setError(null);
      try {
        await runDetailMutation(() => resumePendingPrompt(threadId, pendingSteerId));
      } catch (caught) {
        setError(caught instanceof Error ? caught.message : translate("workbench.unableToSendPausedPrompt"));
        throw caught;
      }
    },
    [runDetailMutation],
  );

  // The bar shows its own failure.
  const handleUsageLimitResume = useCallback(
    async (threadId: string, resume: boolean) => {
      await runDetailMutation(() => setUsageLimitResume(threadId, resume));
    },
    [runDetailMutation],
  );

  async function handleCompactThread() {
    if (!detail || compactBusy) return;
    setCompactBusy(true);
    setCompactResult(null);
    try {
      const { compactionItem, ...updated } = await compactThread(id);
      if (activeRouteRef.current !== routeKey) return;
      // A delayed compact response must not overwrite a new turn or changes
      // to other thread settings. A socket reading may already be newer.
      const apply = (thread: ThreadDto): ThreadDto => {
        const next = updated.contextUsage;
        if (thread.id !== updated.id || !next ||
            Date.parse(thread.contextUsage?.updatedAt ?? '') > Date.parse(next.updatedAt ?? '')) return thread;
        return { ...thread, contextUsage: next };
      };
      setDetail(current => {
        if (!current || current.thread.id !== id) return current;
        const next = { ...current, thread: apply(current.thread) };
        return compactionItem ? appendManualCompaction(next, compactionItem) : next;
      });
      setThreads(current => current.map(apply));
      const measured = updated.contextUsage?.availability === 'available'
        && updated.contextUsage.updatedAt !== detail.thread.contextUsage?.updatedAt;
      setCompactResult({ message: translate(measured ? 'chat.contextCompacted' : 'chat.compactedAwaitingUsage') });
    } catch (caught) {
      setCompactResult({ failed: true, message: caught instanceof Error
        ? caught.message : translate("workbench.unableToCompactThisThreadContext") });
    } finally {
      setCompactBusy(false);
    }
  }

  async function handleRenameThread(threadId: string, title: string) {
    try {
      const updated = await updateThread(threadId, { title });
      setThreads((current) =>
        current.map((entry) =>
          entry.id === updated.id
            ? {
                ...entry,
                title: updated.title,
                updatedAt: updated.updatedAt,
              }
            : entry,
        ),
      );
      setDetail((current) =>
        current && current.thread.id === updated.id
          ? {
              ...current,
              thread: {
                ...current.thread,
                title: updated.title,
                updatedAt: updated.updatedAt,
              },
            }
          : current,
      );
    } catch (caught) {
      setError(caught instanceof Error ? caught.message : translate("workbench.unableToRenameThread"));
      throw caught;
    }
  }

  async function handleDeleteThread() {
    if (!deletingThread) {
      return;
    }

    setDeletingThreadBusy(true);
    setError(null);
    try {
      await deleteThread(deletingThread.id);
      // Its tab goes for good, in every browser of the account. Tidying the recents may fail; the thread is deleted either way.
      void workbenchNavigation.onThreadRemoved(`${relayRouteDeviceId ?? 'local'}:${deletingThread.id}`).catch(() => undefined);
      setThreads((current) =>
        current.filter((thread) => thread.id !== deletingThread.id),
      );
      const deletedCurrentThread = deletingThread.id === detail?.thread.id;
      setDeletingThread(null);
      if (deletedCurrentThread) {
        navigate(currentThreadsHref(deletingThread.workspaceId), { replace: true });
      }
    } catch (caught) {
      setError(caught instanceof Error ? caught.message : translate("workbench.unableToDeleteThread"));
    } finally {
      setDeletingThreadBusy(false);
    }
  }

  function handleToggleView() {
    toggleTerminal();
  }

  async function handleShellCopy() {
    const copied = await shellPanelRef.current?.copyLastCommandOutput();
    if (!copied) {
      setError(translate("workbench.unableToCopyTheLastShellCommand"));
    } else {
      setError(null);
    }
  }

  function handleShellControl(
    action: 'ctrl_c' | 'ctrl_d' | 'esc' | 'tab' | 'up' | 'down' | 'clear',
  ) {
    const sent =
      action === 'clear'
        ? (shellPanelRef.current?.sendCommand('clear') ?? false)
        : (shellPanelRef.current?.sendControl(action) ?? false);
    if (!sent) {
      setError(translate("workbench.connectTheShellBeforeSendingControlInput"));
    } else {
      setError(null);
    }
  }

  useEffect(() => {
    if (
      !pendingShellConnectionToggle ||
      activeView !== 'shell' ||
      !shellPanelRef.current ||
      detail?.thread.isLoaded === false ||
      shellControlState?.loading !== false
    ) {
      return;
    }

    if (shellControlState?.status === 'attached') {
      setPendingShellConnectionToggle(false);
      return;
    }

    setPendingShellConnectionToggle(false);
    void shellPanelRef.current.toggleConnection();
  }, [
    activeView,
    detail?.thread.isLoaded,
    pendingShellConnectionToggle,
    shellControlState?.loading,
    shellControlState?.status,
  ]);

  useEffect(() => {
    if (activeView !== 'shell') {
      return;
    }

    const frame = window.requestAnimationFrame(() => {
      shellPanelRef.current?.refreshLayout({ syncBackendSize: false });
    });

    return () => {
      window.cancelAnimationFrame(frame);
    };
  }, [activeView]);

  // Whose sign-ins the thread runs with (docs/device-profiles.md): a person's
  // thread is read-only for anyone but that person and the owner, and for
  // everyone once their setup is disabled; the device enforces the same.
  const threadProfile = useThreadProfile({
    deviceId: relayDeviceRouteActive ? relayRouteDeviceId ?? null : null,
    profileUserId: detail?.thread.profileUserId,
    access: relayAccess,
    owner: relayAccess?.kind === 'owner',
    threadCreatedAt: detail?.thread.createdAt,
  });
  const profileComposer = threadProfileComposer(threadProfile);
  const promptDisabledReason = detail
    ? detail.workspacePathStatus === 'missing'
      ? translate("workbench.restoreThisWorkspacePathOnTheCurrent")
      : relayDeviceRouteActive && relayAccessState.status === 'loading'
        ? translate("workbench.checkingRelayPermissions")
      : relayDeviceRouteActive && relayAccessState.status === 'failed'
        ? relayAccessState.error ?? translate("workbench.unableToVerifyRelayPermissions")
      : relayAccess?.kind === 'shared' && relayAccess.threadAccess === 'read'
        ? translate("workbench.thisSharedSessionIsViewOnly")
      : profileComposer.disabledReason
        ? profileComposer.disabledReason
      : !relayThreadCanControl
        ? translate("workbench.checkingRelayPermissions")
      : null
    : null;
  // The workbench composer sits inside the chat panel, which reserves its own
  // scroll space; a second timeline spacer would hide replies in a short chat
  // (for example above an open terminal).
  const { floatingMobileComposerBottomOffset } = useMobileComposerLayout({
    activeView,
    composerHostRef,
    threadId: detail?.thread.id ?? id,
  });


  const settingsContent = toolsDetail ? <div data-testid="workbench-session-settings" data-device={toolsDevice} data-thread={toolsDetail.thread.id}>
    <p className="mb-3 text-sm text-[var(--theme-fg-muted)]">{toolsDetail.workspace.label} · {toolsDetail.thread.title}</p>
    <HarnessSettingsFields key={`${toolsDevice}:${toolsDetail.thread.id}`} thread={toolsDetail.thread}
      models={toolsUseReference ? referenceController.models : modelOptions}
      busy={toolsUseReference ? referenceController.busy : settingsBusy} readOnly={!toolsCanControl}
      onChange={async input => { if (toolsUseReference) await referenceController.updateSettings(input); else await handleUpdateThreadSettings(input); }}
      {...(toolsUseReference ? {} : { onOpen: refreshModelOptions })}
      liveModelSwitch={Boolean((toolsUseReference ? referenceController.capabilities : backendCapabilities)?.controls.liveModelSwitch)}
      loadCapabilities={loadToolsCapabilities}
      {...harnessPanel(toolsDetail.thread.id, toolsDevice, !toolsUseReference && relayThreadIsOwner)} harnessReadOnly={!toolsHarnessOwner} />
  </div> : null;
  const dialogUseReference = harnessSettingsTarget?.pane === 'reference';
  const dialogDetail = dialogUseReference ? referenceController.detail : detail;
  const dialogDevice = dialogUseReference ? referenceDevice : (relayRouteDeviceId ?? 'local');
  const settingsDialogVisible = Boolean(harnessSettingsTarget && dialogDetail?.thread.id === harnessSettingsTarget.threadId && dialogDevice === harnessSettingsTarget.deviceId);

  const optimisticMaterializedTurn =
    optimisticTurn && detail
      ? findMaterializedOptimisticTurn(detail.turns, optimisticTurn)
      : null;
  const timelineOptimisticTurn = useMemo(
    () =>
      optimisticTurn && !optimisticMaterializedTurn
        ? {
            id: optimisticTurn.id,
            clientRequestId: optimisticTurn.clientRequestId ?? null,
            startedAt: optimisticTurn.startedAt,
            status: optimisticTurn.status,
            error: optimisticTurn.error,
            model: optimisticTurn.model,
            reasoningEffort: optimisticTurn.reasoningEffort,
            reasoningEffortAvailable: optimisticTurn.reasoningEffortAvailable,
            tokenUsage: optimisticTurn.tokenUsage,
            priceEstimate: optimisticTurn.priceEstimate,
            items: [
              {
                id: `${optimisticTurn.id}-user-message`,
                kind: 'userMessage' as const,
                text: optimisticTurn.prompt,
                attachmentPreviewUrls: Object.fromEntries(
                  optimisticTurn.attachmentPreviews.map((preview) => [
                    preview.path,
                    preview.url,
                  ]),
                ),
              },
            ],
          }
        : null,
    [optimisticMaterializedTurn, optimisticTurn],
  );

  const threadLoaded = detail?.thread.isLoaded ?? false;
  // While the device's connection is down (as the bar's mark shows it, after
  // the same grace), the send key greys out and says why; the draft stays.
  const connectionDown = useConnectionDownShown(realtimeConnection.status, threadLoaded && detail?.thread.status !== 'recovering');
  const sendUnavailableReason = connectionDown.shown
    ? translate(connectionDown.offline ? 'auth.connectionOfflineShort' : 'workbench.deviceUnreachable')
    : null;
  const realtimeConnectionLabel = threadConnectionSummary(threadLoaded, realtimeConnection);
  const sessionConnectionIndicator = (
    <DeviceEncryptionStatus hideHealthy deviceId={relayRouteDeviceId ?? undefined} connection={{
      loaded: threadLoaded && detail?.thread.status !== 'recovering',
      busy: busy || !detail,
      state: realtimeConnection.status,
      label: detail?.thread.status === 'recovering' ? translate("workbench.statusUnconfirmedReconnectToVerify") : realtimeConnectionLabel,
      onConnect: () => void handleThreadConnectionToggle(),
    }} />
  );
  const mobileSessionConnectionControl = sessionConnectionIndicator;
  const currentGoal = goalState.data ?? detail?.goal ?? null;
  const goalHistory = detail?.goalHistory ?? [];
  const monitorGoals = currentGoal
    ? mergeGoalHistory(goalHistory, currentGoal)
    : normalizeGoalHistory(goalHistory);
  const relayAccessBadge = useMemo(
    () => <>
      {/* Others reach this conversation through a project: the project says so, for its members and for the owner (issue #193). */}
      <ThreadProjectBadge access={relayAccess} deviceId={relayRouteDeviceId ?? null} workspaceId={detail?.workspace.id ?? null} />
      {/* Another account's threads wrote to this one through a project: its owner reads that mail here (issue #195). */}
      <ThreadProjectMail access={relayAccess} deviceId={relayRouteDeviceId ?? null} threadId={detail?.thread.id ?? null} />
      {/* A thread pinned to a person's own sign-ins says whose (docs/device-profiles.md). */}
      <ThreadProfileChip profile={threadProfile} deviceId={relayRouteDeviceId ?? null} />
      {relayAccess?.kind === 'shared' ? (
        <div
          className="host-secondary-button inline-flex max-w-[10rem] items-center gap-1.5 rounded-full border px-2.5 py-1 text-[11px] font-medium sm:max-w-[16rem]"
          title={`${relayThreadAccessLabel(relayAccess.threadAccess)} / ${relayWorkspaceAccessLabel(relayAccess.workspaceAccess)}`}
        >
          <span>{relayThreadAccessLabel(relayAccess.threadAccess)}</span>
          <span className="host-muted">/</span>
          <span className="truncate">
            {relayWorkspaceAccessLabel(relayAccess.workspaceAccess)}
          </span>
        </div>
      ) : null}
    </>,
    [relayAccess, i18nLocale, relayRouteDeviceId, detail?.workspace.id, detail?.thread.id, threadProfile],
  );
  const threadActionsButton = <div>
    {/* Sharing goes through a Relay: on a local address both stay, greyed, with the reason on a mark (docs/ui-principles.md §11). */}
    {!hostScope && (relaySharingActive()
      ? <button aria-label={translate("workbench.shareAsLink")} title={translate("workbench.createAndCopyReadOnlyLink")} onClick={() => { setActionMode('link'); setExportDialogOpen(true); }}><Link2 data-icon="share-link" /></button>
      : <span className="matter-thread-tools-unavailable"><button aria-label={translate("workbench.shareAsLink")} disabled><Link2 data-icon="share-link" /></button><ErrorMark kind="unavailable" message={translate('workbench.sharingNeedsRelay')} /></span>)}
    {!hostScope && (relaySharingActive()
      ? <button aria-label={translate("workbench.sharingPermissions")} title={translate("workbench.sharingPermissions")} onClick={() => { setActionMode('share'); setExportDialogOpen(true); }}><Users data-icon="sharing" /></button>
      : <span className="matter-thread-tools-unavailable"><button aria-label={translate("workbench.sharingPermissions")} disabled><Users data-icon="sharing" /></button><ErrorMark kind="unavailable" message={translate('workbench.sharingNeedsRelay')} /></span>)}
    <button aria-label={translate("workbench.downloadTranscript")} title={translate("workbench.downloadTranscript")} disabled={!detail} onClick={() => { setActionMode('html'); setExportDialogOpen(true); }}><Download data-icon="download" /></button>
    {/* The owner's Remote Tunnel, at the thread's checkout (docs/vscode.md). */}
    {!hostScope && <VsCodeOpenLink deviceId={relayRouteDeviceId ?? null} folder={detail?.thread.worktreePath ?? detail?.workspace.absPath} owner={relayThreadIsOwner} />}
  </div>;
  const mobileSessionConnectionButton = useMemo(
    () => (
      <div className="relative flex items-center justify-end gap-1.5">
        {relayAccessBadge}
        {mobileSessionConnectionControl}
      </div>
    ),
    [mobileSessionConnectionControl, relayAccessBadge],
  );
  const surfaceActions = useMemo(
    () => (
      <div className="flex items-center justify-end gap-2">
        {relayAccessBadge}
        {sessionConnectionIndicator}
      </div>
    ),
    [sessionConnectionIndicator, relayAccessBadge, relayRouteDeviceId],
  );
  // Replies offer a fork at their turn where the harness forks at a chosen turn.
  const forkTurnRef = useRef(handleForkTurn);
  forkTurnRef.current = handleForkTurn;
  const onForkTurn = useCallback((turnId: string) => forkTurnRef.current(turnId), []);
  const canForkAtTurn = Boolean(
    !hostScope && relayThreadCanControl && backendCapabilities?.branching.forkAt
      && detail && detail.thread.status !== 'running',
  );
  // A stable function: the timeline passes it to every turn row, and a new one
  // on each streamed piece made every loaded turn render again.
  const renderTurnNotification = useCallback(
    (turnId: string) => <TurnNotification key={`${relayRouteDeviceId}:${id}:${turnId}`} deviceId={relayRouteDeviceId} threadId={id!} turnId={turnId} />,
    [id, relayRouteDeviceId],
  );
  const describeHandoffModel = useHandoffModelNames(detail?.turns, relayRouteDeviceId, detail?.harnessSwitches);
  // A thread moved to another agent (the model picker, the CLI or another window):
  // its models, capabilities and commands follow the new agent.
  const contextAgentRef = useRef<string | null>(null);
  useEffect(() => {
    const thread = detail?.thread;
    if (!thread) return;
    const key = `${thread.id}\u0000${thread.provider}\u0000${threadAgentKey(thread) ?? ''}`;
    const previous = contextAgentRef.current;
    contextAgentRef.current = key;
    if (previous && previous !== key && previous.startsWith(`${thread.id}\u0000`)) void loadPageContext({ seedThread: thread });
  }, [detail?.thread, loadPageContext]);
  const modelPicker = useModelPickerSource({
    thread: detail?.thread,
    deviceId: relayRouteDeviceId,
    cwd: detail?.workspace.absPath,
    agentOptions,
    canSwitch: relayThreadIsOwner,
    onSwitched: (thread) => {
      setDetail((current) => (current && current.thread.id === thread.id ? { ...current, thread } : current));
      setThreads((current) => mergeThreadIntoList(current, thread));
    },
    onForked: (thread) => {
      setThreads((current) => mergeThreadIntoList(current, thread));
      openThread(thread.id);
    },
  });
  // The split pane's thread may live on another device: its own source.
  const referenceModelPicker = useModelPickerSource({
    thread: referenceController.detail?.thread,
    deviceId: referenceDevice === 'local' ? null : referenceDevice,
    cwd: referenceController.detail?.workspace.absPath,
    canSwitch: referenceHarnessOwner,
    onSwitched: () => referenceController.retry(),
  });
  const detailRefreshing = Boolean(
    detail && detail.thread.id === id && (!detailFresh || returningToCachedRoute) && !detailRefreshFailed,
  );
  // The composer's chip follows the running plan; the transcript does not repeat it.
  const runningPlan = livePlan && livePlan.turnId === detail?.thread.activeTurnId ? livePlan : null;
  const planInComposer = runningPlan !== null;
  const timelineProps = useMemo<Partial<ThreadTimelineProps>>(
    () => ({
      stateKey: routeKey,
      livePlan,
      planInComposer,
      liveItems,
      detailRefreshing,
      renderTurnNotification,
      renderDeliveries,
      describeHandoffModel,
      backendProgress: backendProgress?.threadId === id ? backendProgress : null,
      backgroundAgentCount: detail?.activeSubagents?.filter((agent) => agent.isBackground && agent.status === 'running').length ?? 0,
      respondingRequestId,
      ...(relayThreadCanControl ? { onRespondToRequest: handleRespondToRequest } : {}),
      scrollRequestKey,
      previousTurnScrollRequestKey,
      nextTurnScrollRequestKey,
      ...(searchTarget ? { searchTarget } : {}),
      className: 'thread-timeline-surface min-h-0 flex-1',
      onTailVisibilityChange: setFollowTail,
      onPreviousTurnAvailabilityChange: setCanJumpToPreviousTurn,
      onNextTurnAvailabilityChange: setCanJumpToNextTurn,
      loadingEarlier,
      onLoadEarlier: handleLoadEarlierTurns,
      onOpenThread: openThread,
      activityNotes: detail?.activityNotes ?? EMPTY_ACTIVITY_NOTES,
      pendingSteers: detail?.pendingSteers ?? EMPTY_PENDING_STEERS,
      optimisticSteers,
      optimisticTurn: timelineOptimisticTurn,
    }),
    [
      describeHandoffModel,
      renderDeliveries,
      detail?.activityNotes,
      detail?.pendingSteers,
      detail?.activeSubagents,
      handleLoadEarlierTurns,
      handleRespondToRequest,
      relayThreadCanControl,
      liveItems,
      detailRefreshing,
      livePlan,
      planInComposer,
      backendProgress,
      id,
      relayRouteDeviceId,
      routeKey,
      loadingEarlier,
      openThread,
      optimisticSteers,
      respondingRequestId,
      scrollRequestKey,
      previousTurnScrollRequestKey,
      nextTurnScrollRequestKey,
      searchTarget,
      timelineOptimisticTurn,
    ],
  );
  const chatComposerProps = detail
    ? ({
        sendShortcut: shellNav?.sendShortcut ?? 'ctrlEnter',
        busy: activeView === 'chat' ? busy : false,
        settingsBusy,
        error: null,
        sendUnconfirmed,
        model: detail.thread.model,
        agentLabel: composerAgentLabel(detail.thread, agentOptions),
        reasoningEffort: detail.thread.reasoningEffort,
        fastMode: detail.thread.fastMode ?? false,
        collaborationMode: detail.thread.collaborationMode,
        permissionMode: permissionModeOf(detail.thread),
        modelOptions,
        contextUsage: resolveThreadContextUsage(detail),
        contextInspector,
        subscriptionUsage,
        capabilities: hostScope && backendCapabilities ? { ...backendCapabilities, branching: { ...backendCapabilities.branching, fork: false, forkAt: false, resumeAt: false }, management: { ...backendCapabilities.management, hooks: false, hostConfigFiles: false } } : backendCapabilities,
        negotiatedImageCapable,
        toolboxItems: hostScope ? [] : backendManagementSchema?.toolboxItems ?? [],
        onOpenHarness: (composerFocusOwner?: string) => setHarnessSettingsTarget({ pane: 'primary', deviceId: relayRouteDeviceId ?? 'local', threadId: id, ...(composerFocusOwner ? {composerFocusOwner} : {}) }),
        modelPicker,
        hookCommandTemplates:
          backendManagementSchema?.hookCommandTemplates ?? [],
        mcpConfigFormat: backendManagementSchema?.mcpConfigFormat ?? 'none',
        followTail,
        threadConnected: detail.thread.isLoaded,
        shellAvailable: terminalAvailable,
        disabled: Boolean(promptDisabledReason),
        sendUnavailableReason,
        notice: compactResult ? (compactResult.failed
          ? <span role="alert">{translate('workbench.unableToCompactThisThreadContext')} <ErrorMark message={compactResult.message} onRetry={() => void handleCompactThread()} /></span>
          : <span role="status">{compactResult.message}</span>) : promptDisabledReason ? null
          : autoApprovalEnded && permissionModeOf(detail.thread) === 'ask' ? translate('chat.autoApprovalUnavailable') : profileComposer.notice,
        ...(promptDisabledReason
          ? { disabledPlaceholder: promptDisabledReason }
          : {}),
        shellControlState,
        draftPrompt: chatDraft.prompt,
        draftAttachments: chatDraft.attachments,
        onDraftChange: setChatDraft,
        onSearchFiles: searchFiles,
        // A guest's own prompts carry their account; until it is known, none are offered.
        promptHistory: () => relayThreadIsOwner || hostScope ? promptHistoryFromTurns(detail.turns)
          : presentationAccount ? promptHistoryFromTurns(detail.turns, presentationAccount) : [],
        branch: composerBranch,
        ...(relayThreadIsOwner && !hostScope && !detail.thread.sideOfThreadId ? { onOpenSideChat: () => sideChat.ask() } : {}),
        livePlan: runningPlan,
        canInterrupt: Boolean(
          detail.thread.activeTurnId && relayThreadCanControl,
        ),
        ...(relayThreadCanControl ? { onInterrupt: handleInterrupt } : {}),
        ...(relayThreadCanControl
          ? {
              onCompact: handleCompactThread,
              ...(!hostScope ? {
                onOpenForkTurns: handleOpenForkTurns,
                onForkLatest: handleForkLatest,
                onForkTurn: handleForkTurn,
              } : {}),
              onOpenSkills: handleOpenSkills,
              onOpenMcp: handleOpenMcp,
              ...(!hostScope ? { onOpenHooks: handleOpenHooks } : {}),
              ...(!hostScope ? {
                onCreateHook: handleCreateHook,
                onUpdateHook: handleUpdateHook,
                onTrustHook: handleTrustHook,
                onUntrustHook: handleUntrustHook,
              } : {}),
            }
          : {}),
        // The thread already says which goal runs; show it before /goal loads.
        goalState: !goalState.data && detail.goal
          ? { ...goalState, data: detail.goal }
          : goalState,
        goalHistory: monitorGoals,
        ...(relayThreadCanControl
          ? {
              onOpenGoal: handleOpenGoal,
              onPrepareGoalSubmit: ensureThreadConnectedForGoal,
              onUpdateGoal: handleComposerGoalSubmit,
            }
          : {}),
        ...(mcpProviderConfigFileName
          ? {
              ...(relayThreadIsOwner
                ? {
                    onReadProviderConfig: () =>
                      fetchProviderHostFile(
                        detail.thread.provider,
                        mcpProviderConfigFileName,
                      ),
                    onWriteProviderConfig: (content: string) =>
                      updateProviderHostFile(
                        detail.thread.provider,
                        mcpProviderConfigFileName,
                        { content },
                      ),
                  }
                : {}),
            }
          : {}),
        onToggleFollow: () => setScrollRequestKey((current) => current + 1),
        // A phone reaches the asides from the thread tools instead (the dock stays clear).
        ...(quickAskOffered && !phoneWidth && !quickAsk.open && quickAsk.summary.count > 0
          ? { navSlot: <QuickAskChip summary={quickAsk.summary} onOpen={() => quickAsk.begin()} /> }
          : {}),
        canJumpToPreviousTurn,
        onJumpToPreviousTurn: () =>
          setPreviousTurnScrollRequestKey((current) => current + 1),
        canJumpToNextTurn,
        onJumpToNextTurn: () =>
          setNextTurnScrollRequestKey((current) => current + 1),
        ...(relayThreadCanControl
          ? { onUpdateSettings: handleUpdateThreadSettings }
          : {}),
        onModelMenuOpen: refreshModelOptions,
        onToggleView: handleToggleView,
        onShellCopy: handleShellCopy,
        ...(relayThreadCanControl ? { onShellControl: handleShellControl } : {}),
        compactBusy,
        uploadProgress: attachmentUploads.progress,
        onCancelUpload: attachmentUploads.cancel,
        skillsState,
        mcpState,
        hooksState,
        forkTurnOptionsState,
      } satisfies Omit<ThreadComposerProps, 'activeView' | 'onSubmit'>)
    : null;
  const shellComposerProps = detail
    ? ({
        busy,
        settingsBusy: false,
        error: detail.thread.isLoaded ? shellControlState?.error ?? null : null,
        followTail: false,
        capabilities: hostScope && backendCapabilities ? { ...backendCapabilities, branching: { ...backendCapabilities.branching, fork: false, forkAt: false, resumeAt: false }, management: { ...backendCapabilities.management, hooks: false, hostConfigFiles: false } } : backendCapabilities,
        negotiatedImageCapable,
        toolboxItems: hostScope ? [] : backendManagementSchema?.toolboxItems ?? [],
        onOpenHarness: (composerFocusOwner?: string) => setHarnessSettingsTarget({ pane: 'primary', deviceId: relayRouteDeviceId ?? 'local', threadId: id, ...(composerFocusOwner ? {composerFocusOwner} : {}) }),
        hookCommandTemplates:
          backendManagementSchema?.hookCommandTemplates ?? [],
        mcpConfigFormat: backendManagementSchema?.mcpConfigFormat ?? 'none',
        threadConnected: detail.thread.isLoaded,
        shellAvailable: terminalAvailable,
        shellControlState,
        canInterrupt: Boolean(
          detail.thread.isLoaded &&
            shellControlState?.isCommandRunning &&
            relayThreadCanControl,
        ),
        ...(relayThreadCanControl ? { onInterrupt: handleInterrupt } : {}),
        onToggleView: handleToggleView,
        onShellCopy: handleShellCopy,
        ...(relayThreadCanControl ? { onShellControl: handleShellControl } : {}),
      } satisfies Omit<ThreadComposerProps, 'activeView' | 'onSubmit'>)
    : null;
  const getCurrentThreadImageAssetUrl = useCallback(
    (path: string, variant?: 'thumbnail') =>
      detail
        ? getThreadImageAssetUrl({ threadId: detail.thread.id, path, ...(variant ? { variant } : {}) })
        : '',
    [detail?.thread.id, getThreadImageAssetUrl],
  );
  const workspaceAdapter = useThreadWorkspaceAdapter({
    setError,
    threadId: toolsDetail?.thread.id,
    workspaceId: toolsDetail?.workspace.id ?? null,
    deviceId: toolsDevice,
    access: hostScope ? 'read' : toolsWorkspaceAccess,
    allowLinkedFiles: !hostScope && (!toolsRelay || toolsAccess?.kind === 'owner'),
    confined: filesConfinedToWorkspace(toolsAccess, toolsRelay),
  });
  const handleOpenWorkspaceFile = useCallback(
    (input: { path: string; line?: number }) => {
      const currentDetail = detailRef.current;
      if (!currentDetail) return;
      if (toolsUseReference && !confirmWorkspaceDocumentLeave()) return;
      setFocusedPane('primary');

      const relativePath = relativeWorkspaceLinkPath(
        input.path,
        currentDetail.workspace.absPath,
      );
      setActiveView('chat');
      setWorkspaceFocusPathRequest((current) => ({
        path: relativePath ?? input.path,
        ...(input.line !== undefined ? { line: input.line } : {}),
        requestId: (current?.requestId ?? 0) + 1,
      }));
    },
    [toolsUseReference, setFocusedPane, setWorkspaceFocusPathRequest],
  );
  gitOpenFileRef.current = (path: string) => handleOpenWorkspaceFile({ path });
  const openReferenceFile = useCallback((input: {path: string; line?: number}) => {
    if (!referenceController.detail) return;
    if (!toolsUseReference && !confirmWorkspaceDocumentLeave()) return;
    setFocusedPane('reference');
    const path = relativeWorkspaceLinkPath(input.path, referenceController.detail.workspace.absPath) ?? input.path;
    setWorkspaceFocusPathRequest(current => ({ path, ...(input.line !== undefined ? {line:input.line} : {}), requestId: (current?.requestId ?? 0)+1 }));
  }, [referenceController.detail, toolsUseReference, setFocusedPane, setWorkspaceFocusPathRequest]);
  // A quote from older history: its turn is loaded into the conversation, as a
  // search hit's is, so the quote can be shown where it was.
  const revealQuoteTurn = useCallback(async (turnId: string) => {
    if (!id) return;
    const turn = await fetchThreadTurnDetail(id, turnId, relayRouteDeviceId);
    setDetail(current => current?.thread.id === id ? {
      ...current,
      turns: insertThreadTurns(current.turns.map(existing => existing.id === turnId ? turn : existing), [turn]),
    } : current);
  }, [id, relayRouteDeviceId]);
  // A finished turn's files that are still uncommitted open in this thread's Git panel.
  const openInGitRef = useRef<(path?: string) => void>(() => {});
  openInGitRef.current = path => {
    const root = gitChanges?.get()?.root;
    threadInspector.openDock('git', root && path?.startsWith(`${root}/`) ? path.slice(root.length + 1) : '');
  };
  const fileChanges = useMemo(() => gitChanges ? { source: gitChanges, open: (path?: string) => openInGitRef.current(path) } : null, [gitChanges]);
  // A comment on a line goes back to it: in the Git panel while the file is still
  // uncommitted, else in the file itself (a removed line is in neither).
  const revealFileQuoteRef = useRef<(quote: PromptQuote) => boolean>(() => false);
  revealFileQuoteRef.current = quote => {
    if (!quote.path || !detail) return false;
    const line = quote.endLine ?? quote.startLine ?? 1;
    const changes = gitChanges?.get();
    const changed = changes && [changes.root, detail.workspace.absPath].map(root => changePath(quote.path!, root)).find(path => changes.files.has(path));
    if (changes && changed) { threadInspector.openDock('git', changed.slice(changes.root.length + 1), { line, side: quote.side ?? 'new' }); return true; }
    if (quote.side === 'old' || effectiveWorkspaceAccess === 'none') return false;
    handleOpenWorkspaceFile({ path: changePath(quote.path, changes?.root ?? detail.workspace.absPath), line: quote.startLine ?? line });
    return true;
  };
  const loadTurnOutline = useCallback(() => fetchThreadTurnOutline(id, relayRouteDeviceId), [id, relayRouteDeviceId]);
  // A page from anywhere in the history: where the outline jumps to, or a gap.
  const loadTurnPage = useCallback(async (page: { beforeTurnId?: string; limit: number }) => {
    const requestRouteKey = routeKey;
    const loaded = await fetchThreadDetail(id, page, relayRouteDeviceId);
    if (!caches.isCurrent() || activeRouteRef.current !== requestRouteKey) return;
    const withPage = (base: ThreadDetailDto) => ({ ...base, turns: insertThreadTurns(base.turns, loaded.turns) });
    if (detailRef.current?.thread.id === id) {
      detailRef.current = withPage(detailRef.current);
      rememberThreadDetail(caches, requestRouteKey, detailRef.current);
    }
    setDetail(current => current?.thread.id === id ? withPage(current) : current);
  }, [caches, id, relayRouteDeviceId, routeKey]);
  const surfaceAdapter = useMemo(
    () => ({
      openThread,
      ...(fileChanges ? { fileChanges } : {}),
      onQuoteScope: setQuoteScope,
      revealFileQuote: (quote: PromptQuote) => revealFileQuoteRef.current(quote),
      ...(relayThreadIsOwner && !hostScope ? { quoteMenu: sendQuotes.menu } : {}),
      // The selection's second segment is the quick ask; side chats stay in the thread tools.
      ...(quickAskOffered ? { quickAsk: quickAsk.begin } : {}),
      revealTurn: revealQuoteTurn,
      loadTurnOutline, loadTurnPage,
      ...(relayThreadIsOwner && !['running', 'recovering'].includes(detail?.thread.status ?? '') ? { editTurn: setRewindTurnId } : {}),
      getThreadHref,
      describeThread,
      // Only people who may start threads see the way to (a share's own workspace).
      ...(newThreadsAllowed ? { openNewThread } : {}),
      ...(relayThreadIsOwner || hostScope ? { renameThread: handleRenameThread } : {}),
      ...(relayThreadIsOwner || hostScope ? { deleteThread: setDeletingThread } : {}),
      ...(relayThreadCanControl ? { cancelPendingSteer: handleCancelPendingSteer } : {}),
      ...(relayThreadCanControl
        ? { steerPendingPrompt: handleSteerPendingPrompt, resumePendingPrompt: handleResumePendingPrompt, setUsageLimitResume: handleUsageLimitResume }
        : {}),
      ...(canForkAtTurn ? { forkTurn: onForkTurn } : {}),
      sendPrompt: handlePrompt,
      ...(relayThreadCanControl ? { interrupt: handleInterrupt } : {}),
      ...(relayThreadCanControl ? { compact: handleCompactThread } : {}),
      ...(relayThreadCanControl
        ? { updateSettings: handleUpdateThreadSettings }
        : {}),
      loadHistoryItemDetail: handleLoadHistoryItemDetail,
      loadTurnDetail: handleLoadTurnDetail,
      getImageAssetUrl: getCurrentThreadImageAssetUrl,
      openWorkspaceFile: handleOpenWorkspaceFile,
      workspace: primaryWorkspaceAdapter,
      workspacePending: relayAccessPending,
      ...(terminalAvailable ? { shell: localShellAdapter } : {}),
    }),
    [
      fileChanges,
      sendQuotes.menu, revealQuoteTurn, loadTurnOutline, loadTurnPage, detail, hostScope, relayRouteDeviceId, relayThreadReadsLinkedFiles,
      canForkAtTurn,
      onForkTurn,
      getCurrentThreadImageAssetUrl,
      openNewThread,
      getThreadHref,
      describeThread,
      handleCompactThread,
      handleCancelPendingSteer,
      handleSteerPendingPrompt,
      handleResumePendingPrompt,
      handleUsageLimitResume,
      handleInterrupt,
      handleLoadHistoryItemDetail,
      handleLoadTurnDetail,
      handleOpenWorkspaceFile,
      handlePrompt,
      handleRenameThread,
      handleUpdateThreadSettings,
      localShellAdapter,
      openThread,
      relayThreadCanControl,
      relayThreadIsOwner,
      hostScope,
      primaryWorkspaceAdapter,
      relayAccessPending,
      newThreadsAllowed,
      terminalAvailable,
      quickAskOffered,
      quickAsk.begin,
    ],
  );
  const loadingComposerProps = useMemo<Omit<ThreadComposerProps, 'activeView' | 'onSubmit'>>(
    () => ({
      sendShortcut: shellNav?.sendShortcut ?? 'ctrlEnter',
      busy: false,
      settingsBusy: false,
      error: null,
      model: openingMeta.modelLabel ?? null,
      ...(openingMeta.agentName ? { agentLabel: openingMeta.agentName } : {}),
      followTail: true,
      threadConnected: false,
      shellAvailable: false,
      disabled: true,
      disabledPlaceholder: translate('workbench.openingThread'),
      draftPrompt: chatDraft.prompt,
      draftAttachments: chatDraft.attachments,
      onDraftChange: setChatDraft,
    }),
    [shellNav?.sendShortcut, openingMeta.modelLabel, openingMeta.agentName, chatDraft.prompt, chatDraft.attachments, setChatDraft, i18nLocale],
  );
  const openingThread = useOpeningThread();
  const navigateFromWorkbench = useCallback(
    (href: string) => {
      const targetKey = threadKeyFromHref(href);
      if (targetKey && isOpeningThread(targetKey)) return;
      if (targetKey && targetKey !== routeKey) {
        const nextThread = threadIdFromPath(href);
        const nextDevice = relayDeviceIdFromPath(href);
        if (nextThread && !hasPreparedThread(nextThread, nextDevice)) {
          beginOpeningThread(href);
        }
      }
      navigate(href);
    },
    [navigate, routeKey],
  );
  const workspaceReturnHref = appUrl(relayModeActive() ? devicesHref() : '/workspaces');
  // A failed turn's error sits behind a mark on its prompt, not again above the thread.
  const pageError = loading ? null : error ?? detail?.thread.lastError ?? null;
  const errorOnPrompt = pageError !== null && (
    (optimisticTurn?.status === 'failed' && optimisticTurn.error === pageError)
    || Boolean(detail?.turns.some(turn => turn.status === 'failed' && turn.error === pageError)));
  const dialogs = useMemo(
    () => (
      <>
        <ThreadActionsDialog
          appearance="matter"
          initialMode={actionMode}
          linkContent={relayThreadCanShare && relayRouteDeviceId && id
            ? <ThreadPublicLinks deviceId={relayRouteDeviceId} threadId={id} />
            : <p className="matter-sharing-unavailable" role="status"><Link2 size={20} />{relayDeviceRouteActive ? translate("workbench.onlyTheOwnerCanCreateAPublic") : translate("workbench.openThisDeviceThroughYourRelayAccount")}</p>}
          open={exportDialogOpen}
          busy={exportBusy || shareBusy}
          turnsState={exportTurnsState}
          shareAvailable={relayThreadCanShare}
          shareUnavailableMessage={relayDeviceRouteActive ? translate("workbench.onlyTheOwnerCanShareThisSession") : translate("workbench.openThisDeviceThroughYourRelayAccount_7bd037")}
          shareState={threadShareState}
          onCancel={() => {
            if (!exportBusy && !shareBusy) {
              setExportDialogOpen(false);
            }
          }}
          onLoadTurns={loadExportTurns}
          onExport={handleExportTranscript}
          {...(relayThreadCanShare
            ? {
                onCreateShare: handleCreateThreadShare,
                onUpdateShare: handleUpdateThreadShare,
                deviceShareAvailable: true,
                ownProfileOffer: threadShareOwnProfileOffer,
                workspaceShareAvailable: Boolean(detail?.workspace.id ?? detail?.thread.workspaceId),
                workspaceLabel: detail?.workspace.label ?? null,
                onRevokeShare: handleRevokeThreadShare,
              }
            : {})}
        />
        <ConfirmDialog
          open={deletingThread !== null}
          title={translate("workbench.deleteThread_114337")}
          description={
            deletingThread
              ? translate("workbench.deleteFromSupervisorTheBackendSessionId", { value1: truncateAutoThreadTitle(deletingThread.title) })
              : ''
          }
          confirmLabel={translate("workbench.deleteThread_114337")}
          busy={deletingThreadBusy}
          onCancel={() => {
            if (!deletingThreadBusy) {
              setDeletingThread(null);
            }
          }}
          onConfirm={() => void handleDeleteThread()}
        />
      </>
    ),
    [
      actionMode,
      deletingThread,
      deletingThreadBusy,
      exportBusy,
      exportDialogOpen,
      exportTurnsState,
      handleCreateThreadShare,
      handleDeleteThread,
      handleExportTranscript,
      handleRevokeThreadShare,
      loadExportTurns,
      relayDeviceRouteActive,
      shareBusy,
      handleUpdateThreadShare, relayRouteDeviceId, id,
      threadShareState, relayThreadCanShare, threadShareOwnProfileOffer,
      detail?.workspace.id, detail?.thread.workspaceId, detail?.workspace.label,
      i18nLocale],
  );

  return (
    <SubagentDirectoryContext.Provider value={subagentDirectory}>
    <ImageRecoveryProvider value={refreshChatImageUrl}>
    <ImageFallbackProvider value={recoverChatImage}>
    <ImageDiagnosisProvider value={diagnoseChatImage}>
    {nativeResult && <LongTextDialog open title={nativeResult.title} text={nativeResult.text} onClose={() => setNativeResult(null)} />}
    {relayThreadIsOwner && relayRouteDeviceId && <HostFeatureGate feature="previews"><PortMappingsControl key={relayRouteDeviceId} deviceId={relayRouteDeviceId} /></HostFeatureGate>}
    <ThreadDetailSurface
      restrictedNavigation={Boolean(hostScope)}
      scopedSettings={Boolean(hostScope)}
      deviceMonitor={hostScope ? <OpenFullPageButton /> : desktopSurface || !phoneWidth ? <TourLauncherButton /> : <><DeviceMonitor key={relayRouteDeviceId ?? 'local'} deviceId={relayRouteDeviceId ?? undefined} /><TourLauncherButton /></>}
      workbench={workbenchUrls({ ...workbenchNavigation, ...desktopWorkbench, openTabs: fileTabs.openTabs, currentFile: fileTabs.currentFile, onCloseFile: fileTabs.onCloseFile, ...(relayModeActive() && !hostScope ? { inboxSlot: <SiteInboxTrigger mode="dynamic" /> } : {}), openingKey: openingThread?.key ?? null, openingActive: Boolean(openingThread), ...(sidebarDevice ? { sidebarFooter: sidebarDevice } : {}), ...(sidebarSwitcher ? { sidebarHeader: sidebarSwitcher } : {}), panels: {
        deviceLabel,
        workspaceLabel: detail?.workspace.label ?? openingMeta.workspaceLabel ?? workbenchNavigation.workspacePath,
        primaryTitle: detail?.thread.title ?? openingMeta.title ?? translate('workbench.openingThread'),
        primaryHarness: detail?.thread.agentId ?? detail?.thread.provider ?? openingMeta.agent ?? '',
        primaryStatus: detail ? threadStatusLabel(detail.thread.status) : openingMeta.status ? navigationStatusLabel(openingMeta.status) : '',
        openingActive: Boolean(openingThread),
        // Status marks for the phone's two pinned conversations, as the sidebar shows them.
        marks: {
          primary: [...workbenchNavigation.openTabs, ...workbenchNavigation.workspaceThreads, ...workbenchNavigation.threads].find(thread => thread.key === workbenchNavigation.currentKey)?.status ?? openingMeta.status ?? undefined,
          reference: referenceId ? [...workbenchNavigation.workspaceThreads, ...workbenchNavigation.threads].find(thread => thread.key === `${referenceDevice ?? 'local'}:${referenceId}`)?.status : undefined,
        },
        presentation: sideChat.opening ? { ...workbenchPresentation.value, referenceId: 'side-chat-opening', referenceDeviceId: null, mode: 'thread' } : !referenceAllowed || referenceOtherSide ? { ...workbenchPresentation.value, mode: 'focus' } : workbenchPresentation.value.referenceId === id && referenceDevice === (relayRouteDeviceId ?? 'local') ? { ...workbenchPresentation.value, mode: workbenchPresentation.value.mode === 'thread' ? 'focus' : workbenchPresentation.value.mode } : workbenchPresentation.value,
        onPresentationChange: patch => {
          if (sideChat.opening) { if (patch.mode === 'focus' || patch.mode === 'collaboration') sideChat.cancel(); return patch.mode === 'focus' || patch.mode === 'collaboration' ? changePresentation(patch) : false; }
          return changePresentation(patch);
        },
        candidates: threads.filter(thread => thread.id !== id).map(thread => ({ id: thread.id, title: thread.title })),
        referenceTitle: sideChat.opening || referenceIsSide ? translate('workbench.sideChat') : referenceController.detail?.thread.title ?? threads.find(thread => thread.id === referenceId)?.title ?? translate('workbench.loadingThreadDetail'),
        referenceContent: sideChat.opening ? <SideChatOpeningPane error={sideChat.opening.error} onRetry={sideChat.retry} /> : referenceId ? <ThreadPluginScope key={`${referenceDevice}:${referenceId}`} threadId={referenceId} adapter={referencePluginAdapter}><WorkbenchReferencePane key={`${referenceDevice}:${referenceId}`} controller={referenceController} onOpenThread={openReferenceThread} onOpenWorkspaceFile={openReferenceFile} onOpenHarness={composerFocusOwner => setHarnessSettingsTarget({pane:'reference',deviceId:referenceDevice,threadId:referenceId,...(composerFocusOwner ? {composerFocusOwner} : {})})} draft={referenceDraft} onDraftChange={setReferenceDraft} sendShortcut={shellNav?.sendShortcut ?? 'ctrlEnter'} {...(referenceModelPicker ? { modelPicker: referenceModelPicker } : {})} onQuoteScope={registerReferenceQuoteScope} {...(referenceIsSide ? { note: sideChat.handoff ? translate('workbench.sideChatHandoff') : null } : {})} /></ThreadPluginScope> : null,
        collaborationContent: <WorkbenchCollaboration detail={detail} threads={threads} onCompare={onCompareThread} onOpen={openThread} sourceKey={routeKey} visible={workbenchPresentation.value.mode === 'collaboration'} liveItems={liveItems} onNativeResult={target => {
          const source = routeKey;
          void fetchThreadTurnDetail(id, target.turnId, relayRouteDeviceId).then(async turn => {
            if (activeRouteRef.current !== source) return;
            setDetail(current => current ? { ...current, turns: insertThreadTurns(current.turns.map(existing => existing.id === turn.id ? turn : existing), [turn]) } : current);
            const item = turn.items.find(item => item.id === target.itemId);
            // Compact turn details defer tool output to the item-detail endpoint.
            const text = item?.hasDeferredDetail ? (await fetchThreadHistoryItemDetail(id, item.id)).text : item?.detailText;
            if (activeRouteRef.current !== source) return;
            if (item) setNativeResult({ title: item.text, text: text ?? item.text });
            workbenchPresentation.update({ mode: 'focus' });
            showConversation.current();
            setSearchTarget({ ...target, key: Date.now() });
          }).catch(caught => { if (activeRouteRef.current === source) setError(actionErrorMessage(caught, translate('workbench.statusUnavailable'))); });
        }} />,
        onMakePrimary: sideChat.opening || referenceIsSide ? undefined : makeReferencePrimary,
        revealReference: sideChat.reveal,
        ...(hostScope ? {} : { onSplitThread: splitFromTab }),
        focusedPane: toolsUseReference ? 'reference' : 'primary',
        onFocusPane: focusPane,
        toolsOpen: toolsTerminalOpen || dshPanelOpen,
        toolsTargetLabel,
        inlineFilesHeader: true,
        filesHeaderActions: threadInspector.filesHeaderActions,
        toolTitle: `${translate(dshPanelOpen ? 'workbench.deepseekHarness' : 'workbench.terminal')} · ${toolsDetail?.workspace.label ?? ''} · ${toolsDetail?.thread.title ?? ''}`,
        toolContent: controls => <>
          <div className={toolsTerminalOpen ? 'contents' : 'hidden'}>
            <WorkbenchTerminal deviceId={toolsDevice} detail={toolsDetail} canControl={toolsCanControl} open={toolsTerminalOpen} controls={controls} onClose={closeTerminal} effectiveTheme={shellNav?.effectiveTheme ?? 'dark'} targetLabel={toolsTargetLabel} openRequest={terminalOpenRequest} onOpenFile={hostScope || toolsWorkspaceAccess === 'none' ? undefined : toolsUseReference ? openReferenceFile : handleOpenWorkspaceFile} />
          </div>
          {dshPanelOpen && dshPanelProps ? <DshPluginPanel key={`${toolsDevice}:${toolsDetail?.thread.id ?? ''}`} loadCapabilities={loadToolsCapabilities} readOnly={!toolsHarnessOwner} {...dshPanelProps} /> : null}
        </>,
        onCloseTools: closeTerminal,
        inspector: threadInspector.inspector,
        fileView: fileTabs.fileView,
        storageFailed: workbenchPresentation.storageFailed,
      }, subscriptionUsage, subscriptionUsageModel, statusActions: detail ? <><ThreadSubagentsControl key={`subagents-${detail.thread.id}`} detail={detail} directory={subagentDirectory} /><UnscopedOnly><ThreadWatchesControl key={`watches-${detail.thread.id}`} thread={detail.thread} />{relayThreadIsOwner && <ThreadSourceLinksControl key={`source-links-${relayRouteDeviceId}:${detail.thread.id}`} threadId={detail.thread.id} deviceId={relayRouteDeviceId} refreshKey={detail.thread.updatedAt} />}</UnscopedOnly><ThreadPluginsControl key={`plugins-${detail.thread.id}`} readOnly={!relayThreadCanControl} {...(relayThreadIsOwner ? {} : { hiddenPluginIds: [TERMINAL_PLUGIN_ID] })} />{relayThreadIsOwner && !hostScope && !detail.thread.sideOfThreadId && <SideChatsControl key={`side-chats-${relayRouteDeviceId ?? 'local'}:${detail.thread.id}`} count={detail.thread.sideChatCount ?? 0} activeId={referenceShown && referenceIsSide ? referenceId : null} load={sideChat.load} onAsk={() => sideChat.ask()} onOpen={thread => { selectSplitThread({ deviceId: null, workspaceId: thread.workspaceId, threadId: thread.id, title: thread.title }); sideChat.bringForward(); }} onDelete={async thread => { await sideChat.remove(thread); setDetail(current => current && current.thread.id === id ? { ...current, thread: { ...current.thread, sideChatCount: Math.max(0, (current.thread.sideChatCount ?? 1) - 1) } } : current); }} />}<WorkbenchThreadPicker deviceId={relayRouteDeviceId} workspaceId={detail.workspace.id} threadId={detail.thread.id} threads={threads} navigationThreads={[...workbenchNavigation.workspaceThreads, ...workbenchNavigation.threads]} reference={referenceId ? {deviceId: referenceDevice === 'local' ? null : referenceDevice, threadId:referenceId} : null} splitActive={referenceShown} onSelect={selectSplitThread} onRestore={() => changePresentation({mode:'thread'})} onClose={() => changePresentation({mode:'focus'})} onCollaboration={() => changePresentation({mode:'collaboration'})} /></> : null, renderThreadMenu: (thread, context, row) => <RecentThreadMenu thread={thread} context={context} row={row} currentKey={workbenchNavigation.currentKey} onFavorite={workbenchNavigation.onToggleThreadFavorite} onRenamed={workbenchNavigation.onThreadRenamed} onRemoved={workbenchNavigation.onThreadRemoved} hrefAfterRemoving={workbenchNavigation.hrefAfterRemoving} onNavigate={navigate} />, harnessSessionId: detail?.thread.providerSessionId ?? null, harnessSessionUrl: detail?.thread.providerSessionId && (detail.thread.provider === 'codex' || detail.thread.agentId === 'codex') ? `codex://threads/${encodeURIComponent(detail.thread.providerSessionId)}` : null, activeView: toolsTerminalOpen ? 'shell' : 'chat', terminalEnabled: toolsTerminalAvailable, onViewChange: view => { if (view === 'shell') toggleTerminal(); },
        ...(fileChanges ? { changes: fileChanges } : {}), toolPanels: [...threadInspector.toolPanels, ...(quickAskOffered && phoneWidth ? [{ id: 'quick-ask', label: translate('workbench.quickAsk'), tooltip: quickAskMark?.label ?? translate('workbench.quickAskOpen'), icon: <MessageCircleQuestion data-icon="quick-ask" />, active: quickAsk.open, onToggle: () => { if (quickAsk.open) quickAsk.close(); else quickAsk.begin(); }, ...(quickAskMark ? { attention: quickAskMark.status } : {}) }] : []), ...(dshPanelAvailable ? [{ id: 'deepseek-harness', label: translate('workbench.deepseekHarness'), icon: <Puzzle data-icon="harness-panel" />, active: dshPanelOpen, onToggle: toggleDshPanel }] : [])], onNavigate: navigateFromWorkbench, onPrefetchThread: prefetchThread, ...(newThreadsAllowed ? { onNewThread: () => openNewThread({ workspaceId: detail?.thread.workspaceId ?? null }) } : {}), ...(hostScope ? {} : { onOpenSettings: shellNav?.openSettings }), onSearch: (mode = 'palette') => setSearchMode(mode), searchOpen: searchMode !== null, search: id && detail ? <ConversationSearch key={id} threadId={id} workspaceId={detail.thread.workspaceId}
        deviceLabel={deviceLabel}
        allowGlobal={!hostScope && (relayThreadIsOwner || searchesDevice(relayAccess, relayDeviceRouteActive))}
        onNavigate={(match, query) => navigateFromWorkbench(searchHitHref(match, query, relayRouteDeviceId))} turns={detail.turns} open={searchMode !== null} mode={searchMode ?? 'palette'}
        onOpen={setSearchMode} onClose={() => setSearchMode(null)}
        onSelect={(turns, turnId, itemId, query) => {
          setDetail(current => current ? { ...current, turns: insertThreadTurns(current.turns.map(turn => {
            const full = turns.find(t => t.id === turn.id);
            return full && full.status === turn.status && turn.status !== 'inProgress' ? full : turn;
          }), turns) } : current);
          showConversation.current();
          setSearchTarget({ turnId, itemId, key: Date.now(), ...(query ? { query } : {}) });
        }} /> : undefined, })}
      threads={threads}
      detail={detail}
      status={status}
      loading={loading}
      error={errorOnPrompt ? null : pageError}
      plugins={plugins}
      adapter={surfaceAdapter}
      settingsContent={settingsContent}
      {...(relayModeActive() && !hostScope ? { renderRailSettings: (open: () => void) => <RelayUserMenu rail onSettings={open} /> } : {})}
      settingsSections={appSettingsSections({ scoped: Boolean(hostScope) })}
      settingsTitle={settingsChrome.title}
      settingsDescription={settingsChrome.description}
      settingsExtraContent={settingsChrome.extraContent}
      mobileHeaderAction={mobileSessionConnectionButton}
      workspaceReturnHref={workspaceReturnHref}
      onCloseAppNavigation={shellNav?.closeNav ?? (() => {})}
      threadActionsButton={threadActionsButton}
      surfaceActions={surfaceActions}
      workspaceFeatures={SUPERVISOR_WORKSPACE_FEATURES}
      workspaceContent={<FileChangesContext.Provider value={toolsUseReference ? referenceChanges : gitChanges}><div className="workbench-tool-target flex min-h-0 flex-1 flex-col" data-testid="workbench-tool-target" data-device={toolsDevice} data-workspace={toolsDetail?.workspace.id ?? ''} data-thread={toolsDetail?.thread.id ?? ''}>{toolsDetail ? <ThreadFiles key={JSON.stringify([toolsDevice,toolsDetail.thread.id,workspaceAdapter?.resourceScopeKey])} device={toolsDevice} owner={!hostScope && (!toolsRelay || toolsAccess?.kind === 'owner')} detail={toolsDetail} status={toolsUseReference ? null : status} plugins={plugins} workspaceAdapter={workspaceAdapter} activeView="chat" features={SUPERVISOR_WORKSPACE_FEATURES} focusPathRequest={workspaceFocusPathRequest} onActiveFileChange={setToolsFile}
        {...(filesAreThisWorkspace ? { onFileMoved: fileTabs.onFileMoved, ...(phoneWidth ? {} : { onOpenInTab: fileTabs.openInTab }) } : {})}
        file={toolsFile} publication={toolsUseReference ? undefined : deliveries.items[0]?.revision}
        quote={toolsCanControl ? text => {
          setToolsDraft(draft => ({...draft,prompt:[draft.prompt,text].filter(Boolean).join('\n\n')}));
          if (phoneWidth) changePresentation(closeFilesPatch(workbenchPresentation.value));
        } : undefined}
        renderPreview={fileView === 'files' || hostScope || !workspaceAdapter ? undefined : (content, path, html) => (
          <ArtifactView key={`${fileView}:${path}`} canvas={fileView === 'canvas'} path={path} html={html} chooseFile={() => setFileView('files')}
            canAttach={!toolsUseReference && toolsDraft.attachments.length < 10 && resolveModelSupportsImages(modelOptions.find(option => option.model === detail?.thread.model), negotiatedImageCapable)}
            addToDraft={toolsCanControl ? (text, image) => {
              const attachmentId = image ? crypto.randomUUID() : '';
              setToolsDraft(draft => {
                const added = image && draft.attachments.length < 10 ? buildComposerAttachmentDrafts({files:[image], kindForFile:() => 'photo',
                  usedPlaceholders:new Set(draft.attachments.map(attachment => attachment.placeholder)), buildClientId:() => attachmentId}) : [];
                return {...draft, prompt:[draft.prompt,text,added[0]?.placeholder].filter(Boolean).join('\n\n'),attachments:[...draft.attachments,...added]};
              });
              if (phoneWidth) changePresentation(closeFilesPatch(workbenchPresentation.value));
            } : undefined}>{content}</ArtifactView>
        )} /> : <p className="workbench-reference-status">{translate('workbench.loadingThreadDetail')}</p>}
        {toolsDetail && toolsCanControl ? <FileAskBar
          disabledReason={toolsUseReference ? null : promptDisabledReason}
          value={toolsDraft.prompt} attachmentCount={toolsDraft.attachments.length}
          onChange={prompt => setToolsDraft(draft => ({ ...draft, prompt }))}
          file={toolsFile}
          onSend={sendFromFiles} /> : null}</div></FileChangesContext.Provider>}
      workspaceFocusPathRequest={workspaceFocusPathRequest}
      activeView={activeView}
      liveOutput={liveOutput}
      timelineProps={timelineProps}
      timelineComponent={ThreadTimeline}
      useFloatingMobileComposer={false}
      floatingMobileComposerBottomOffset={floatingMobileComposerBottomOffset}
      composerHostRef={composerHostRef}
      shellContent={<></>}
      shellPanelRef={shellPanelRef}
      shellPanelComponent={ThreadShellPanel}
      shellEffectiveTheme={shellNav?.effectiveTheme ?? 'dark'}
      shellThemeMode={shellNav?.themeMode ?? 'system'}
      {...(shellNav?.setThemeMode
        ? { onShellThemeModeChange: shellNav.setThemeMode }
        : {})}
      onShellStateChange={setShellControlState}
      openingMeta={openingMeta}
      emptyContent={error !== null ? (
        // Any detail load error (connection or HTTP) reaches the error view with retry.
        <div className="host-muted flex flex-1 flex-col items-center justify-center gap-3 px-6 py-12 text-center">
          <p className="flex items-center gap-1.5">
            {connectionErrorRef.current === error ? translate("workbench.deviceUnreachable") : translate("workbench.unableToLoadThreadDetail")}
            <ErrorMark message={error} />
          </p>
          <button type="button" className="relay-button-secondary rounded-lg px-4 py-2" onClick={() => void loadThreadDetail({ fromRetry: true })}>{translate("workbench.retry")}</button>
        </div>
      ) : (
        <div className="host-muted flex flex-1 items-center justify-center px-6 py-12 text-center">
          {translate("workbench.unableToResolveThisThread")}</div>
      )}
      dialogs={<>{dialogs}{detail && <WorkbenchThreadPicker anchor={sendQuotes.choosing?.anchor ?? null} title={translate('chat.quoteSendToThread').replace('…', '')} onDismiss={sendQuotes.dismiss} deviceId={relayRouteDeviceId} workspaceId={detail.workspace.id} threadId={detail.thread.id} threads={threads} navigationThreads={[...workbenchNavigation.workspaceThreads, ...workbenchNavigation.threads]} onSelect={sendQuotes.choose} />}{quickAsk.open && detail && <QuickAskPanel state={quickAsk} conversation={quickAskColumn} sendShortcut={shellNav?.sendShortcut ?? 'ctrlEnter'} onToSideChat={conversationId => { const exchanges = quickAsk.exchanges(conversationId); sideChat.ask(undefined, exchanges, quickAsk.handOff(conversationId)); }} />}{rewindTurnId && detail && <RewindDialog hasDraft={!!chatDraft.prompt || !!chatDraft.attachments.length} hasQueuedPrompts={!!detail.pendingSteers?.length} threadId={detail.thread.id} turnId={rewindTurnId} deviceId={relayRouteDeviceId} onClose={() => setRewindTurnId(null)} onRestored={prompt => {
        setChatDraft({ prompt: prompt.text, attachments: prompt.attachments });
        void fetchThreadDetail(detail.thread.id, { limit: INITIAL_DETAIL_TURN_PAGE_SIZE }, relayRouteDeviceId).then(setDetail);
      }} />}{settingsDialogVisible && dialogDetail && <HarnessSettingsDialog
        key={`${dialogDevice}:${dialogDetail.thread.id}`} thread={dialogDetail.thread}
        models={dialogUseReference ? referenceController.models : modelOptions}
        busy={dialogUseReference ? referenceController.busy : settingsBusy}
        readOnly={dialogUseReference ? !referenceController.canControl : !relayThreadCanControl}
        {...(harnessSettingsTarget?.composerFocusOwner ? {composerFocusOwner:harnessSettingsTarget.composerFocusOwner} : {})}
        loadCapabilities={loadDialogCapabilities}
        {...(dialogUseReference ? {} : { onOpen: refreshModelOptions })}
        liveModelSwitch={Boolean((dialogUseReference ? referenceController.capabilities : backendCapabilities)?.controls.liveModelSwitch)}
        {...harnessPanel(dialogDetail.thread.id, harnessSettingsTarget?.deviceId, !dialogUseReference && relayThreadIsOwner)}
        harnessReadOnly={dialogUseReference ? !referenceHarnessOwner : !relayThreadIsOwner}
        onChange={async input => { if (dialogUseReference) await referenceController.updateSettings(input); else await handleUpdateThreadSettings(input); }}
        onClose={() => setHarnessSettingsTarget(null)}
      />}</>}
      {...(chatComposerProps ? { composerProps: chatComposerProps } : loading ? { composerProps: loadingComposerProps } : {})}
      {...(shellComposerProps ? { shellComposerProps } : {})}
    />
    </ImageDiagnosisProvider>
    </ImageFallbackProvider>
    </ImageRecoveryProvider>
    </SubagentDirectoryContext.Provider>
  );
}
