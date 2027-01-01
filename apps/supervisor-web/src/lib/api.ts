import { playHaptic } from '../desktop/surface';
import { currentSessionActor, observeSessionActor, sessionRevision } from './sessionActor';
import { clearSessionLifetime, trackSession, watchSessionActivity } from './sessionLifetime';
import { shareSessionRead, waitForThread } from './relayStartup';
import { appPathname, appUrl } from './webBase';
import { readAutoCollapseCompletedTurns } from './transcriptPreferences';
import { deviceRoute, exchange, requireEncryption, TransportError } from './relayTransportCrypto';
import { markOwnedDevices } from './accountTransport';
import { sharingMutation, type SharingInput } from './signedSharing';
import { reportSharePendingBody } from './sharePending';
import { configuredRelayOrigin, relayOrigin, relayUrl, relaySocketUrl, relayFetchInit } from './relayOrigin';
import { accountRequest, currentBrowser, logoutAccount } from './accountVaultState';
import { startAccountLogin, setAccountSession, cancelAccountLogin, rememberAccountLogin, type AccountSessionState } from './accountAuth';
import { confirmWorkspaceDocumentLeave, type WorkspaceDocumentSnapshot, type WorkspaceDocumentSaveInput, type WorkspaceSaveReceipt } from "@pockymoe/thread-ui";
import { translate, useI18n, type TranslationKey } from '@pockymoe/thread-ui/i18n';
import { encryptedBrowserFetch, encryptedRelaySocket, ensureRelayWorker } from './relayTransport';
import { isTourDevice, isTourRequest, onTourRoute, tourFetch, TourSocket, TOUR_DEVICE_ID } from './tourSandbox/tourDevice';
import type {
  AgentBackendDto,
  AgentBackendIdDto,
  AgentCapabilitySnapshotDto,
  HarnessProcessesDto,
  HarnessResourceSettingsDto,
  StorageCleanupDto,
  StorageJobDto,
  StorageOverviewDto,
  StorageScanDto,
  StorageSettingsDto,
  ReleaseThreadInput,
  ReleaseThreadResultDto,
  AgentSubscriptionUsageDto,
  ApiErrorShape,
  AuthLoginResultDto,
  AuthSessionDto,
  CreateRelayAccessGrantInput,
  RelayAdminSummaryDto,
  RelayAccessGrantDto,
  RelayCreateDeviceResultDto,
  RelayLoginResultDto,
  RelayPortalSummaryDto,
  RelayRegisterResultDto,
  RelayRegistrationSettingsDto,
  RelaySessionDto,
  RelaySessionShareDto,
  SiteInboxResponseDto,
  UpdateRelayAccessGrantInput,
  UpdateRelaySessionShareInput,
  RelayUserDto,
  ProviderHostFileDto,
  CreateRelaySessionShareInput,
  CreateThreadInput,
  CreateThreadHookInput,
  TrustThreadHookInput,
  ForkThreadInput,
  RelayEffectiveAccessDto,
  CreateWorkspaceInput,
  HealthDto,
  ImportThreadCandidateDto,
  ImportThreadInput,
  ImportPluginInput,
  InterruptTurnInput,
  ModelOptionDto,
  PluginDto,
  PluginRunDto,
  RespondThreadActionRequestInput,
  ResumeThreadInput,
  RuntimeConfigDto,
  SendThreadPromptInput,
  ShellEventEnvelope,
  ShellSessionDto,
  SupervisorConnectedEnvelope,
  SupervisorSocketClientEnvelope,
  SupervisorSocketServerEnvelope,
  ThreadDetailDto,
  ThreadHistoryItemDto,
  ThreadTurnDto,
  ThreadExportTurnOptionsDto,
  ThreadOutlineTurnDto,
  ThreadTurnOutlineDto,
  ThreadHistoryItemDetailDto,
  ThreadWorkspaceFilePreviewDto,
  ThreadWorkspaceTreeNodeDto,
  ThreadWorkspaceUploadResultDto,
  ThreadGoalDto,
  ThreadHooksDto,
  UntrustThreadHookInput,
  UpdateThreadGoalInput,
  UpdateThreadHookInput,
  ThreadMcpServersDto,
  ThreadSkillsDto,
  ThreadDto,
  ThreadEventEnvelope,
  ThreadForkResultDto,
  SideChatCreatedDto,
  SideChatInput,
  QuickAskConversationDto,
  QuickAskExchangeDto,
  QuickAskListDto,
  QuickAskQuestionInput,
  ThreadForkTurnOptionDto,
  WorkspaceFileDto,
  ThreadShellStateDto,
  UpdateShellInput,
  UpdateThreadSettingsInput,
  UpdateThreadInput,
  UpdateProviderHostFileInput,
  UpdatePluginInput,
  UpdateWorkspaceSettingsInput,
  UpdateWorkspaceInput,
  UpdateWorkspaceFavoriteInput,
  WorkspaceDto,
  WorkspaceSettingsDto,
  ContextInspectionDetailDto,
  ContextInspectionSettingsDto,
  ThreadContextInspectionDto,
  ThreadContextStepsDto,
} from '@pockymoe/shared';
export type { PromptAttachmentUpload } from '@pockymoe/thread-ui';
import type { PromptAttachmentUpload } from '@pockymoe/thread-ui';
import {
  currentRelayDeviceIdFromPath,
  currentThreadIdFromPath,
} from './relayRoutes';

export class ApiError extends Error {
  constructor(
    public readonly statusCode: number,
    public readonly payload: ApiErrorShape,
  ) {
    super(payload.message);
  }
}

/** A request that may have arrived although no answer came back: the connection
    broke, or a gateway between gave up waiting. */
export function sendWasNotAnswered(error: unknown) {
  return error instanceof TypeError || (error instanceof ApiError && [408, 502, 503, 504].includes(error.statusCode));
}

/** A definitive response removes stale shortcuts; offline/transient errors do not. */
export function isInvisibleThreadError(error: unknown) {
  return error instanceof ApiError && (error.statusCode === 404 ||
    (error.statusCode === 403 && error.payload.code === 'thread_scope_forbidden'));
}

const AUTH_TOKEN_STORAGE_KEY = 'remote-codex-auth-token';
const RELAY_TOKEN_STORAGE_KEY = 'remote-codex-relay-token';
const RELAY_ADMIN_TOKEN_STORAGE_KEY = 'remote-codex-relay-admin-token';
const RELAY_MODE_STORAGE_KEY = 'remote-codex-relay-mode';
const RELAY_DEVICE_STORAGE_KEY = 'remote-codex-relay-device-id';
const RELAY_THREAD_STORAGE_KEY = 'remote-codex-relay-thread-id';
type RequestAuthMode = 'default' | 'relay-admin' | 'none';

declare global {
  interface Window {
    __POCKYMOE_BOOTSTRAP__?: {
      mode?: 'local' | 'server' | 'relay';
    };
  }
}

function readStoredAuthToken() {
  if (typeof window === 'undefined') {
    return null;
  }

  return window.localStorage.getItem(AUTH_TOKEN_STORAGE_KEY);
}

export function setStoredAuthToken(token: string | null) {
  if (typeof window === 'undefined') {
    return;
  }

  if (token) {
    window.localStorage.setItem(AUTH_TOKEN_STORAGE_KEY, token);
    return;
  }

  window.localStorage.removeItem(AUTH_TOKEN_STORAGE_KEY);
}

// Relay credentials live only in HttpOnly cookies. Clear legacy bearer copies
// during migration; never place long-lived credentials in storage or asset URLs.
function readStoredRelayToken(): null {
  if (typeof window !== 'undefined') window.localStorage.removeItem(RELAY_TOKEN_STORAGE_KEY);
  return null;
}

function readStoredRelayAdminToken(): null {
  if (typeof window !== 'undefined') window.localStorage.removeItem(RELAY_ADMIN_TOKEN_STORAGE_KEY);
  return null;
}

export function setStoredRelayToken(_token: string | null) { readStoredRelayToken(); }
export function setStoredRelayAdminToken(_token: string | null) { readStoredRelayAdminToken(); }

function relayModeEnabled() {
  if (typeof window === 'undefined') {
    return false;
  }
  return (
    window.__POCKYMOE_BOOTSTRAP__?.mode === 'relay' ||
    import.meta.env.VITE_POCKYMOE_STATIC_WEB === 'true' ||
    !!configuredRelayOrigin() ||
    appPathname(window.location.pathname).startsWith('/relay-portal') ||
    appPathname(window.location.pathname).startsWith('/relay-admin') ||
    appPathname(window.location.pathname).startsWith('/relay-account') ||
    appPathname(window.location.pathname).startsWith('/relay-devices') ||
    appPathname(window.location.pathname).startsWith('/desktop/devices') ||
    appPathname(window.location.pathname).startsWith('/relay-guide') ||
    window.location.search.includes('relay=1') ||
    window.localStorage.getItem(RELAY_MODE_STORAGE_KEY) === 'true'
  );
}

export function enableRelayMode() {
  if (typeof window === 'undefined') {
    return;
  }
  window.localStorage.setItem(RELAY_MODE_STORAGE_KEY, 'true');
}

export function relayModeActive() {
  return relayModeEnabled();
}

/** Sharing goes through the relay; the tour's sample device shares in memory, in either mode. */
export function relaySharingActive() {
  return relayModeEnabled() || onTourRoute();
}

export function readSelectedRelayDeviceId() {
  if (typeof window === 'undefined') {
    return null;
  }
  return (
    currentRelayDeviceIdFromPath() ??
    window.localStorage.getItem(RELAY_DEVICE_STORAGE_KEY)
  );
}

export function setSelectedRelayDeviceId(deviceId: string | null) {
  if (typeof window === 'undefined') {
    return;
  }
  if (deviceId !== readSelectedRelayDeviceId() && !confirmWorkspaceDocumentLeave()) throw new Error(translate('files.keepEditing'));
  if (deviceId && !isTourDevice(deviceId)) {
    window.localStorage.setItem(RELAY_DEVICE_STORAGE_KEY, deviceId);
    return;
  }
  window.localStorage.removeItem(RELAY_DEVICE_STORAGE_KEY);
}

export function readSelectedRelayThreadId() {
  if (typeof window === 'undefined') {
    return null;
  }
  return (
    currentThreadIdFromPath() ??
    window.localStorage.getItem(RELAY_THREAD_STORAGE_KEY)
  );
}

export function setSelectedRelayThreadId(threadId: string | null) {
  if (typeof window === 'undefined') {
    return;
  }
  if (threadId) {
    window.localStorage.setItem(RELAY_THREAD_STORAGE_KEY, threadId);
    return;
  }
  window.localStorage.removeItem(RELAY_THREAD_STORAGE_KEY);
}

function apiPath(path: string, deviceId?: string | null) {
  if (/^(?:[a-z][a-z\d+.-]*:|\/\/)/i.test(path)) return path;
  // Normalize logical inputs before selecting a device. Keep the result relative
  // so a mount named /api/ or /relay/ cannot be mistaken for part of this path.
  const logical = new URL(path, globalThis.location?.origin ?? 'http://localhost');
  path = `${logical.pathname}${logical.search}${logical.hash}`;
  // Explicit targets are captured by each pane; never mutate global navigation.
  if (deviceId !== undefined) {
    return deviceId && deviceId !== 'local' && path.startsWith('/api/')
      ? `relay/devices/${encodeURIComponent(deviceId)}${path}` : path.slice(1);
  }
  // The tour's sample device answers its own pages in either mode; signing in stays real.
  if (onTourRoute() && path.startsWith('/api/') && !path.startsWith('auth/', 5)) {
    return `relay/devices/${TOUR_DEVICE_ID}${path}`;
  }
  if (relayModeEnabled() && path.startsWith('/api/')) {
    const selectedDevice = readSelectedRelayDeviceId();
    return selectedDevice
      ? `relay/devices/${encodeURIComponent(selectedDevice)}${path}`
      : `relay${path}`;
  }
  return path.slice(1);
}

export function buildApiUrl(path: string) {
  return relayUrl(apiPath(path));
}

function buildBrowserMediaUrl(path: string, deviceId?: string | null) {
  const resolvedPath = apiPath(path, deviceId);
  if (typeof window === 'undefined') {
    return resolvedPath;
  }
  // The sample device's files are text the tour shows through the API.
  if (isTourRequest(resolvedPath)) return 'data:,';

  const url = new URL(relayUrl(resolvedPath), window.location.origin);
  const relayToken = readStoredRelayToken();
  const authToken = readStoredAuthToken();
  if (relayModeEnabled() && relayToken) {
    url.searchParams.set('relaySession', relayToken);
  } else if (authToken) {
    url.searchParams.set('token', authToken);
  }
  return url.origin === window.location.origin ? `${url.pathname}${url.search}${url.hash}` : url.toString();
}

// These wrappers keep every operation (including retries/downloads) on the pane's device.
export function deviceRequest<T>(deviceId: string | null | undefined, input: RequestInfo, init?: RequestInit, threadScope?: string) {
  return request<T>(input, init, { deviceId, threadScope });
}
/**
 * A device request that carries a secret (a pasted GitHub token): it is sent
 * only inside the encrypted device channel, never as a plain relay or network
 * request. A device without the encrypted transport, local mode or any
 * other route fails with `encryption_required` before anything is sent.
 */
export async function encryptedDeviceRequest<T>(deviceId: string, path: string, init: RequestInit): Promise<T> {
  const target = relayUrl(apiPath(path, deviceId));
  const endpoint = new URL(target, window.location.href);
  if (!deviceId || deviceId === 'local' || endpoint.origin !== relayOrigin() || !deviceRoute(endpoint))
    throw new TransportError('encryption_required', translate('sandboxes.error.encryption_required'));
  const headers = new Headers(init.headers);
  if (init.body !== undefined && !headers.has('Content-Type')) headers.set('Content-Type', 'application/json');
  const sealedRequest = requireEncryption(new Request(endpoint, relayFetchInit(target, withAuthInit({ ...init, headers }))));
  const { response } = await exchange(sealedRequest, undefined, async () => { await ensureRelayWorker(); });
  if (!response.ok) throw new ApiError(response.status, await readApiErrorPayload(response));
  const text = await response.text();
  return (text ? JSON.parse(text) : {}) as T;
}
function deviceDownload(deviceId: string | null | undefined, input: RequestInfo | URL, init?: RequestInit, onProgress?: DownloadProgress) {
  return downloadFile(input, init, deviceId, onProgress);
}
function buildDeviceApiUrl(deviceId: string | null | undefined, path: string) {
  return relayUrl(apiPath(path, deviceId));
}
function buildDeviceMediaUrl(deviceId: string | null | undefined, path: string) {
  return buildBrowserMediaUrl(path, deviceId);
}

export interface FileDownloadResult {
  blob: Blob;
  filename: string;
}

function apiErrorCodeForStatus(status: number): ApiErrorShape['code'] {
  if (status === 400) {
    return 'bad_request';
  }

  if (status === 401) {
    return 'unauthorized';
  }

  if (status === 403) {
    return 'forbidden';
  }

  if (status === 404) {
    return 'not_found';
  }

  if (status === 409) {
    return 'conflict';
  }

  if (status === 429 || status === 503) {
    return 'service_unavailable';
  }

  return 'internal_error';
}

function fallbackErrorMessage(status: number, statusText?: string) {
  const label = statusText?.trim();
  const suffix = label ? `${status} ${label}` : `${status}`;

  if (status === 429) {
    return translate("workbench.tooManyRequests", { value1: suffix });
  }

  if (status === 504) return translate("workbench.theRequestTimedOutBeforeDeliveryCould");

  if (status === 503) {
    return translate("workbench.upstreamServiceUnavailable", { value1: suffix });
  }

  return translate("workbench.requestFailed", { value1: suffix });
}

/** Personal setups (docs/device-profiles.md): the device's codes in the reader's words. */
const PROFILE_ERRORS = new Set([
  'profile_mismatch', 'profile_disabled', 'profile_launch_unavailable', 'profile_harness_unsupported',
  'profile_key_mismatch', 'profile_unavailable', 'profile_busy', 'profile_enabled', 'profile_not_found',
  'profile_required', 'profile_host_unsupported', 'profile_connection_refused', 'profile_sign_in_unsupported',
  'device_unprotected',
]);
export function profileErrorText(code: unknown) {
  return typeof code === 'string' && PROFILE_ERRORS.has(code) ? translate(`profiles.error.${code}` as TranslationKey) : null;
}

function normalizedApiErrorPayload(
  response: Response,
  payload: Partial<ApiErrorShape> | null | undefined,
  fallbackMessage: string,
): ApiErrorShape {
  // Shared access I have not accepted yet: the app shows the invitation (lib/sharePending.ts).
  const pending = reportSharePendingBody(payload);
  if (pending) {
    const name = pending.ownerUsername ?? translate('sharing.pendingSomeone');
    return { code: 'share_invitation_pending', message: translate('sharing.invitationPendingText', { name }), details: { share: pending } };
  }
  const profileText = profileErrorText(payload?.code);
  const message =
    profileText ? profileText :
    String(payload?.code) === 'thread_scope_forbidden' ? translate('workbench.treerScopeForbidden') :
    String(payload?.code) === 'grant_denied' ? translate('sharing.grantDenied') :
    String(payload?.code) === 'owner_required' ? translate('sharing.ownerRequired') :
    typeof payload?.message === 'string' && payload.message.trim()
      ? payload.message.trim()
      : fallbackMessage;
  const details =
    payload?.details && typeof payload.details === 'object'
      ? payload.details
      : undefined;

  return {
    code: payload?.code ?? apiErrorCodeForStatus(response.status),
    message,
    ...(details ? { details } : {}),
  };
}

async function readApiErrorPayload(response: Response): Promise<ApiErrorShape> {
  const fallbackMessage = fallbackErrorMessage(
    response.status,
    response.statusText,
  );
  const contentType = response.headers?.get?.('content-type') ?? '';
  const readJsonPayload = async () =>
    normalizedApiErrorPayload(
      response,
      (await response.json()) as Partial<ApiErrorShape>,
      fallbackMessage,
    );

  if (contentType.includes('application/json')) {
    try {
      return await readJsonPayload();
    } catch {
      return normalizedApiErrorPayload(response, null, fallbackMessage);
    }
  }

  try {
    if (typeof response.text !== 'function') {
      try {
        return await readJsonPayload();
      } catch {
        return normalizedApiErrorPayload(response, null, fallbackMessage);
      }
    }

    const text = (await response.text()).trim();
    if (text.startsWith('{')) {
      try {
        return normalizedApiErrorPayload(
          response,
          JSON.parse(text) as Partial<ApiErrorShape>,
          fallbackMessage,
        );
      } catch {
        // Keep the raw response text visible below when it is not valid JSON.
      }
    }

    return normalizedApiErrorPayload(
      response,
      text && !contentType.includes('text/html') && !/<(?:!doctype|html|head|body)\b/i.test(text)
        ? { message: `${fallbackMessage}\n${text.slice(0, 500)}` } : null,
      fallbackMessage,
    );
  } catch {
    try {
      return await readJsonPayload();
    } catch {
      return normalizedApiErrorPayload(response, null, fallbackMessage);
    }
  }
}

function fetchApi(path: string, init: RequestInit, deviceId?: string | null, threadScope?: string) {
  const url = apiPath(path, deviceId);
  if (isTourRequest(url)) return tourFetch(url, init);
  const target = relayUrl(url);
  const endpoint = new URL(target, window.location.origin);
  const requestInit = relayFetchInit(target, init);
  return endpoint.origin === relayOrigin() && deviceRoute(endpoint) ? encryptedBrowserFetch(target, requestInit, threadScope) : fetch(target, requestInit);
}

// A device that is reconnecting or briefly busy answers 503/429 for a moment. A
// read asks once more before the page shows "offline"; a write never repeats.
const READ_RETRY_DELAY_MS = 800;

function transientStatus(status: number) {
  return status === 429 || status === 503;
}

async function fetchRetryingRead(send: () => Promise<Response>, init: RequestInit) {
  const read = !init.method || init.method.toUpperCase() === 'GET' || init.method.toUpperCase() === 'HEAD';
  const again = () => !init.signal?.aborted && new Promise(resolve => setTimeout(resolve, READ_RETRY_DELAY_MS)).then(() => !init.signal?.aborted);
  let response: Response;
  try {
    response = await send();
  } catch (error) {
    if (!read || !(error instanceof TransportError && (error.code === 'device_offline' || (error.status && transientStatus(error.status)))) || !(await again())) throw error;
    return send();
  }
  if (read && transientStatus(response.status) && (await again())) return send();
  return response;
}

/** A failure of the way to the device (offline, busy, no answer), not of the request. */
export function isConnectionError(error: unknown) {
  if (error instanceof TransportError) return error.code === 'device_offline' || error.code === 'device_unresponsive';
  if (error instanceof ApiError) return [429, 502, 503, 504].includes(error.statusCode);
  return error instanceof TypeError;
}

export async function request<T>(
  input: RequestInfo,
  init?: RequestInit,
  options: { auth?: RequestAuthMode; deviceId?: string | null | undefined; threadScope?: string | undefined } = {},
): Promise<T> {
  const waiting = waitForThread(input, init);
  if (waiting) await waiting;
  const headers = new Headers(init?.headers);
  if (
    init?.body !== undefined &&
    !(init.body instanceof FormData) &&
    !headers.has('Content-Type')
  ) {
    headers.set('Content-Type', 'application/json');
  }

  const requestInit = withAuthInit(
    {
      ...init,
      headers,
    },
    options.auth,
  );
  const targetPath = apiPath(String(input), options.deviceId);
  const response = await fetchRetryingRead(() => fetchApi(targetPath, requestInit, null, options.threadScope), requestInit);
  if (!response.ok) {
    throw new ApiError(response.status, await readApiErrorPayload(response));
  }
  const text = await response.text();
  return (text ? JSON.parse(text) : {}) as T;
}

function fallbackDownloadFilename(input: RequestInfo | URL) {
  return String(input).includes('/exports/html') ? 'pockymoe-transcript.html' : 'download';
}

function parseContentDispositionFilename(value: string | null) {
  if (!value) {
    return null;
  }

  const utf8Match = value.match(/filename\*=UTF-8''([^;]+)/i);
  if (utf8Match?.[1]) {
    try {
      return decodeURIComponent(utf8Match[1].trim());
    } catch {
      return utf8Match[1].trim();
    }
  }

  const quotedMatch = value.match(/filename="([^"]+)"/i);
  if (quotedMatch?.[1]) {
    return quotedMatch[1].trim();
  }

  const plainMatch = value.match(/filename=([^;]+)/i);
  return plainMatch?.[1]?.trim() ?? null;
}

/** Bytes received so far, and the total when the device reports one. */
export type DownloadProgress = (loaded: number, total: number | null) => void;

/** The body as a Blob; with a progress callback it is read piece by piece. */
async function readDownload(response: Response, onProgress?: DownloadProgress) {
  if (!onProgress || !response.body) return response.blob();
  const length = Number(response.headers.get('content-length'));
  const total = Number.isFinite(length) && length > 0 ? length : null;
  const parts: BlobPart[] = [];
  let loaded = 0;
  onProgress(0, total);
  const reader = response.body.getReader();
  for (;;) {
    const { done, value } = await reader.read();
    if (done) break;
    parts.push(value);
    loaded += value.byteLength;
    onProgress(loaded, total);
  }
  return new Blob(parts, { type: response.headers.get('content-type') ?? '' });
}

async function downloadFile(
  input: RequestInfo | URL,
  init?: RequestInit,
  deviceId?: string | null,
  onProgress?: DownloadProgress,
): Promise<FileDownloadResult> {
  const response = await fetchApi(String(input), withAuthInit(init), deviceId);

  if (!response.ok) {
    const payload = await readApiErrorPayload(response);
    throw new ApiError(response.status, payload);
  }

  const filename =
    parseContentDispositionFilename(
      response.headers.get('content-disposition'),
    ) ?? fallbackDownloadFilename(input);

  return {
    blob: await readDownload(response, onProgress),
    filename,
  };
}

function withAuthInit(
  init: RequestInit = {},
  authMode: RequestAuthMode = 'default',
): RequestInit {
  const headers = new Headers(init.headers);
  const relayMode = relayModeEnabled();
  if (authMode !== 'none' && !headers.has('Authorization')) {
    if (authMode === 'relay-admin') {
      headers.set('X-Remote-Codex-Auth-Realm', 'admin');
      const relayAdminToken = readStoredRelayAdminToken();
      if (relayAdminToken) {
        headers.set('Authorization', `Bearer ${relayAdminToken}`);
      }
    } else {
      const relayToken = readStoredRelayToken();
      const token = readStoredAuthToken();
      if (relayMode && relayToken) {
        headers.set('Authorization', `Bearer ${relayToken}`);
      } else if (!relayMode && token) {
        headers.set('Authorization', `Bearer ${token}`);
      }
    }
  }

  return {
    ...init,
    credentials: init.credentials ?? 'same-origin',
    headers,
  };
}

export interface SendThreadPromptRequestInput extends SendThreadPromptInput {
  attachments?: PromptAttachmentUpload[];
  delivery?: 'steer';
}

function normalizedUploadFileName(
  attachment: PromptAttachmentUpload,
  index: number,
) {
  const explicitName = attachment.originalName.trim();
  if (explicitName) {
    return explicitName;
  }

  const fileName = attachment.file.name.trim();
  if (fileName) {
    return fileName;
  }

  return attachment.kind === 'photo'
    ? `photo-${index + 1}.jpg`
    : `file-${index + 1}`;
}

export function fetchRuntimeConfig(deviceId?: string) {
  return request<RuntimeConfigDto>('api/config/runtime', undefined, { deviceId });
}

let workspaceActorScope = "local:owner";
export function setLocalPasscode(passcode: string) {
  return request<AuthLoginResultDto>('api/auth/passcode', {
    method: 'PUT',
    body: JSON.stringify({ passcode }),
  });
}

export function removeLocalPasscode() {
  return request<AuthSessionDto>('api/auth/passcode', { method: 'DELETE' });
}

export async function fetchAuthSession() {
  const result = await request<AuthSessionDto>('api/auth/session', {
    cache: 'no-store',
  });
  if (result.mode !== 'relay') { workspaceActorScope = `local:${result.username??'owner'}`; if (!relayModeEnabled()) observeSessionActor(result.authenticated ? workspaceActorScope : null); }
  return result;
}

export async function login(input: { username: string; password: string }) {
  const result = await request<AuthLoginResultDto>('api/auth/login', {
    method: 'POST',
    body: JSON.stringify(input),
  });
  setStoredAuthToken(result.token ?? null);
  observeSessionActor(`local:${input.username}`);
  return result;
}

export async function logout() {
  if (!confirmWorkspaceDocumentLeave()) throw new Error(translate('files.keepEditing'));
  const result = await request<AuthSessionDto>('api/auth/logout', {
    method: 'POST',
  });
  setStoredAuthToken(null); observeSessionActor(null);
  return result;
}

export const fetchRelaySession = shareSessionRead(async () => {
  const revision = sessionRevision();
  const result = await request<RelaySessionDto>('relay/auth/session', {
    cache: 'no-store',
    signal: AbortSignal.timeout(15_000),
  });
  if (typeof result?.authenticated !== 'boolean' || (result.authenticated && !result.user?.id)) throw new Error(translate('auth.unableToLoadTheRelayPortal'));
  const actor = result.authenticated && result.user ? `relay:${result.user.id}` : null;
  // A response begun under A must not reinstall A after another window signed in as B.
  if (revision !== sessionRevision() && currentSessionActor() !== actor) throw new Error(translate('auth.yourRelaySessionHasEndedSignIn'));
  workspaceActorScope = `relay:${result.user?.id??'anonymous'}`;
  observeSessionActor(result.authenticated && result.user ? workspaceActorScope : null);
  await setAccountSession(result.authenticated ? result.user?.id ?? null : null, (result as RelaySessionDto & { account?: AccountSessionState }).account ?? false);
  if (result.authenticated && result.user) await rememberAccountLogin(result.user);
  if (currentSessionActor() === actor) trackSession(result);
  return result;
});

export function watchRelaySession() {
  return watchSessionActivity(() => request('relay/auth/session/renew', { method: 'POST', signal: AbortSignal.timeout(15_000) }));
}

export async function relayLogin(input: {
  identifier: string;
  password: string;
}) {
  enableRelayMode();
  const result = await startAccountLogin(input.identifier, input.password);
  setStoredRelayToken(result.token ?? null);
  return result;
}

export function fetchRelayAdminSession() {
  enableRelayMode();
  return request<RelaySessionDto>(
    'relay/auth/session',
    {
      cache: 'no-store',
    },
    { auth: 'relay-admin' },
  );
}

export async function relayAdminLogin(input: {
  username: string;
  password: string;
}) {
  enableRelayMode();
  const result = await request<RelayLoginResultDto>(
    'relay/auth/login',
    {
      method: 'POST',
      body: JSON.stringify({
        identifier: input.username,
        password: input.password,
      }),
    },
    { auth: 'none' },
  );
  setStoredRelayAdminToken(result.token ?? null);
  return result;
}

/**
 * Starts Google or GitHub sign-up with the relay's invite code. The relay keeps
 * the code with the pending sign-in and checks it when the provider returns;
 * the browser then goes to the provider's page.
 */
export async function startOAuthSignUp(provider: 'google' | 'github', inviteCode?: string, registrationLink?: string) {
  enableRelayMode();
  const result = await request<{ url: string }>(
    `relay/auth/oauth/${provider}/start`,
    { method: 'POST', body: JSON.stringify({ inviteCode, registrationLink }) },
    { auth: 'none' },
  );
  return result.url;
}

export async function relayAdminLogout() {
  const result = await request<RelaySessionDto>('relay/auth/logout', { method: 'POST' }, { auth: 'relay-admin' });
  setStoredRelayAdminToken(null);
  return result;
}

export async function relayLogout() {
  if (!confirmWorkspaceDocumentLeave()) throw new Error(translate('files.keepEditing'));
  // Signing out discards this browser's key, so its registry row would only use up the
  // account's browser limit. Remove it while the session can still say so.
  const browser = await currentBrowser().catch(() => null);
  if (browser) await accountRequest(`relay/account/browsers/${encodeURIComponent(browser.browserId)}`, 'DELETE').catch(() => undefined);
  try {
    return await request<RelaySessionDto>('relay/auth/logout', { method: 'POST' });
  } finally {
    observeSessionActor(null);
    clearSessionLifetime();
    cancelAccountLogin(); await logoutAccount(); setStoredRelayToken(null);
    setSelectedRelayDeviceId(null); setSelectedRelayThreadId(null);
  }
}

export const fetchRelayPortal = shareSessionRead(async () => {
  const revision = sessionRevision();
  // A relay that hangs must not leave the device list "refreshing" for good.
  const summary = await request<RelayPortalSummaryDto>('relay/portal', { signal: AbortSignal.timeout(15_000) });
  if (revision !== sessionRevision()) throw new DOMException('Account changed', 'AbortError');
  // On the tour's pages the list is the sample device's: the account's own record stays.
  if (!onTourRoute()) await markOwnedDevices(summary.devices.filter(d => d.ownerUserId === summary.user.id).map(d => d.id));
  return summary;
});

export function fetchRelayAccess(input: {
  deviceId: string;
  threadId?: string | null;
  workspaceId?: string | null;
}) {
  const params = new URLSearchParams({
    deviceId: input.deviceId,
  });
  if (input.threadId) {
    params.set('threadId', input.threadId);
  }
  if (input.workspaceId) {
    params.set('workspaceId', input.workspaceId);
  }
  return request<RelayEffectiveAccessDto>(`relay/access?${params.toString()}`);
}

export function createRelayDevice(input: { name: string }) {
  return request<RelayCreateDeviceResultDto>('relay/devices', {
    method: 'POST',
    body: JSON.stringify(input),
  });
}

export function deleteRelayDevice(deviceId: string) {
  return request<{ id: string }>(
    `relay/devices/${encodeURIComponent(deviceId)}`,
    {
      method: 'DELETE',
    },
  );
}

export function updateRelayAccount(input: { username?: string; avatarUrl?: string | null }) {
  return request<RelayUserDto>('relay/account', {
    method: 'PATCH',
    body: JSON.stringify(input),
  });
}

export function createRelayShare(input: CreateRelaySessionShareInput) {
  return sharingMutation('share', 'create', undefined, () => request<RelaySessionShareDto>('relay/shares', {
    method: 'POST',
    body: JSON.stringify(input),
  }), input);
}

export function updateRelayShare(
  shareId: string,
  input: UpdateRelaySessionShareInput,
  dialogContext?: SharingInput,
) {
  return sharingMutation('share', 'edit', shareId, () => request<RelaySessionShareDto>(
    `relay/shares/${encodeURIComponent(shareId)}`,
    {
      method: 'PATCH',
      body: JSON.stringify(input),
    },
  ), { ...dialogContext, ...input });
}

export function revokeRelayShare(shareId: string) {
  return sharingMutation('share', 'revoke', shareId, () => request<RelaySessionShareDto>(
    `relay/shares/${encodeURIComponent(shareId)}`,
    {
      method: 'DELETE',
    },
  ));
}

/** The recipient gives up a thread shared with them; the owner's revoke is `revokeRelayShare`. */
export function leaveRelayShare(shareId: string) {
  return request<{ id: string; revokedAt: string }>(`relay/shares/${encodeURIComponent(shareId)}/leave`, { method: 'POST' });
}

/** The recipient gives up a workspace or device shared with them. */
export function leaveRelayGrant(grantId: string) {
  return request<{ id: string; revokedAt: string }>(`relay/grants/${encodeURIComponent(grantId)}/leave`, { method: 'POST' });
}

export interface ShareAcceptanceResponse {
  id: string;
  acceptanceState: 'accepted' | 'declined';
  acceptedAt?: string;
  declinedAt?: string;
}

export function acceptRelayShare(shareId: string) {
  return request<ShareAcceptanceResponse>(`relay/shares/${encodeURIComponent(shareId)}/accept`, { method: 'POST' });
}

export function declineRelayShare(shareId: string) {
  return request<ShareAcceptanceResponse>(`relay/shares/${encodeURIComponent(shareId)}/decline`, { method: 'POST' });
}

export function acceptRelayGrant(grantId: string) {
  return request<ShareAcceptanceResponse>(`relay/grants/${encodeURIComponent(grantId)}/accept`, { method: 'POST' });
}

export function declineRelayGrant(grantId: string) {
  return request<ShareAcceptanceResponse>(`relay/grants/${encodeURIComponent(grantId)}/decline`, { method: 'POST' });
}

export function fetchSiteInbox() {
  return request<SiteInboxResponseDto>('relay/inbox');
}

export function markSiteInboxRead(itemIds?: string[]) {
  return request<{ ok: true; marked: number }>('relay/inbox/read', {
    method: 'POST',
    body: JSON.stringify(itemIds ? { itemIds } : {}),
  });
}

export function declineProjectApproval(attachmentId: string, certificateHash: string) {
  return request<{ ok: true; status: 'declined' }>(
    `relay/inbox/project-approvals/${encodeURIComponent(attachmentId)}/${encodeURIComponent(certificateHash)}/decline`,
    { method: 'POST' },
  );
}

export function createRelayGrant(input: CreateRelayAccessGrantInput) {
  return sharingMutation('grant', 'create', undefined, () => request<RelayAccessGrantDto>('relay/grants', {
    method: 'POST',
    body: JSON.stringify(input),
  }), input);
}

export function updateRelayGrant(
  grantId: string,
  input: UpdateRelayAccessGrantInput,
  dialogContext?: SharingInput,
) {
  return sharingMutation('grant', 'edit', grantId, () => request<RelayAccessGrantDto>(
    `relay/grants/${encodeURIComponent(grantId)}`,
    {
      method: 'PATCH',
      body: JSON.stringify(input),
    },
  ), { ...dialogContext, ...input });
}

export function revokeRelayGrant(grantId: string) {
  return sharingMutation('grant', 'revoke', grantId, () => request<RelayAccessGrantDto>(
    `relay/grants/${encodeURIComponent(grantId)}`,
    {
      method: 'DELETE',
    },
  ));
}

export function fetchRelayAdmin(days?: number) {
  const query = days ? `?days=${encodeURIComponent(String(days))}` : '';
  return request<RelayAdminSummaryDto>(`relay/admin${query}`, undefined, {
    auth: 'relay-admin',
  });
}

export function updateRelayRegistrationSettings(
  input: Partial<RelayRegistrationSettingsDto>,
) {
  return request<{
    registrationEnabled: boolean;
    settings: RelayRegistrationSettingsDto;
  }>(
    'relay/admin/settings/registration',
    {
      method: 'PATCH',
      body: JSON.stringify(input),
    },
    { auth: 'relay-admin' },
  );
}

export function setRelayUserEnabled(userId: string, enabled: boolean) {
  return request<RelayUserDto>(
    `relay/admin/users/${encodeURIComponent(userId)}`,
    {
      method: 'PATCH',
      body: JSON.stringify({ enabled }),
    },
    { auth: 'relay-admin' },
  );
}

export function deleteRelayAdminUser(userId: string) {
  return request<{ id: string }>(
    `relay/admin/users/${encodeURIComponent(userId)}`,
    {
      method: 'DELETE',
    },
    { auth: 'relay-admin' },
  );
}

export function resetRelayAdminUserPassword(userId: string, password: string) {
  return request<RelayUserDto>(
    `relay/admin/users/${encodeURIComponent(userId)}/reset-password`,
    {
      method: 'POST',
      body: JSON.stringify({ password }),
    },
    { auth: 'relay-admin' },
  );
}

export function approveRelayRegistration(requestId: string) {
  return request<RelayUserDto>(
    `relay/admin/registrations/${encodeURIComponent(requestId)}/approve`,
    {
      method: 'POST',
    },
    { auth: 'relay-admin' },
  );
}

export function rejectRelayRegistration(requestId: string) {
  return request<{ id: string }>(
    `relay/admin/registrations/${encodeURIComponent(requestId)}/reject`,
    {
      method: 'POST',
    },
    { auth: 'relay-admin' },
  );
}

/** `deviceId` names the device explicitly (null: this Supervisor); without it the
 *  request follows the page, as every unscoped request does. */
export function fetchWorkspaceSettings(deviceId?: string | null) {
  return request<WorkspaceSettingsDto>('api/config/workspace-settings', {
    cache: 'no-store',
  }, { deviceId });
}

export function updateWorkspaceSettings(input: UpdateWorkspaceSettingsInput, deviceId?: string | null) {
  return request<WorkspaceSettingsDto>('api/config/workspace-settings', {
    method: 'PATCH',
    body: JSON.stringify(input),
  }, { deviceId });
}

export function fetchAgentBackends(deviceId?: string | null) {
  return request<AgentBackendDto[]>('api/agent-runtimes', {
    cache: 'no-store',
  }, { deviceId });
}

export function fetchAgentBackendStatus(provider: AgentBackendIdDto) {
  return request<AgentBackendDto>(
    `api/agent-runtimes/${encodeURIComponent(provider)}/status`,
    {
      cache: 'no-store',
    },
  );
}

export function fetchAgentSubscriptionUsage(provider: AgentBackendIdDto, agentId?: string | null) {
  return request<{ usage: AgentSubscriptionUsageDto | null; unavailable?: boolean }>(
    `api/agent-runtimes/${encodeURIComponent(provider)}/subscription-usage${agentId ? `?agentId=${encodeURIComponent(agentId)}` : ""}`,
    { cache: 'no-store' },
  );
}

export function installOrUpdateAgentBackend(
  provider: AgentBackendIdDto,
  action: 'install' | 'update',
  modelId?: string,
  deviceId?: string | null,
) {
  return request<AgentBackendDto>(
    `api/agent-runtimes/${encodeURIComponent(provider)}/install${modelId ? `?agentId=${encodeURIComponent(modelId)}` : ''}`,
    {
      method: 'POST',
      body: JSON.stringify({
        action,
        ...(modelId ? { modelId } : {}),
      }),
    },
    { deviceId },
  );
}

export function fetchAgentBackendModels(provider: AgentBackendIdDto, deviceId?: string | null) {
  return fetchAgentBackendModelsFor(provider, deviceId === undefined ? {} : { deviceId });
}

export function fetchAgentBackendModelsFor(
  provider: AgentBackendIdDto,
  options: { agentId?: string | null; cwd?: string | null; signal?: AbortSignal; deviceId?: string | null } = {},
) {
  const query = new URLSearchParams();
  if (options.agentId) {
    query.set('agentId', options.agentId);
  }
  if (options.cwd) {
    query.set('cwd', options.cwd);
  }
  const suffix = query.size > 0 ? `?${query.toString()}` : '';
  return request<ModelOptionDto[]>(
    `api/agent-runtimes/${encodeURIComponent(provider)}/models${suffix}`,
    {
      cache: 'no-store',
      ...(options.signal ? { signal: options.signal } : {}),
    },
    { deviceId: options.deviceId },
  );
}

export function fetchAgentBackendAgents(provider: AgentBackendIdDto, signal?: AbortSignal, deviceId?: string | null) {
  return request<ModelOptionDto[]>(
    `api/agent-runtimes/${encodeURIComponent(provider)}/agents`,
    { cache: 'no-store', ...(signal ? { signal } : {}) },
    { deviceId },
  );
}

/** `load: false` reads a thread's capabilities without starting its harness. */
export function fetchThreadCapabilitySnapshot(threadId: string,
  deviceId?: string | null,
  options: { load?: boolean } = {},
) {
  const query = options.load === false ? '?load=false' : '';
  return deviceRequest<AgentCapabilitySnapshotDto>(deviceId, `api/threads/${encodeURIComponent(threadId)}/capabilities${query}`, { cache: 'no-store' });
}

/** Ends a thread's harness processes; `interrupt` first stops a running turn. */
export function releaseThread(threadId: string, input: ReleaseThreadInput = {},
  deviceId?: string | null,
) {
  return deviceRequest<ReleaseThreadResultDto>(deviceId, `api/threads/${encodeURIComponent(threadId)}/release`, {
    method: 'POST',
    body: JSON.stringify(input),
  });
}

export function fetchHarnessProcesses(signal?: AbortSignal) {
  return request<HarnessProcessesDto>('api/device/processes', { cache: 'no-store', ...(signal ? { signal } : {}) });
}

export function fetchHarnessResourceSettings(deviceId?: string | null) {
  return deviceRequest<HarnessResourceSettingsDto>(deviceId, 'api/harness-resources/settings', { cache: 'no-store' });
}

/** The device name and the last scan's page (null before the first scan). */
export function fetchStorageOverview(offset = 0, deviceId?: string | null) {
  return deviceRequest<StorageOverviewDto>(deviceId, `api/storage?offset=${offset}`, { cache: 'no-store' });
}

export function scanStorage(deviceId?: string | null) {
  return deviceRequest<StorageScanDto>(deviceId, 'api/storage/scan', { method: 'POST', body: '{}' });
}

/** Supervisors before 0.13.30 store only `commandOutputRetentionDays`. */
type StoredStorageSettings = Partial<StorageSettingsDto> & { commandOutputRetentionDays?: number | null };

function storageSettings(value: StoredStorageSettings): StorageSettingsDto {
  return {
    retentionDays: value.retentionDays !== undefined ? value.retentionDays : value.commandOutputRetentionDays ?? null,
    commandOutput: value.commandOutput ?? true,
    commandText: value.commandText ?? 'keep',
    commandTextChars: value.commandTextChars ?? 512,
    fileDiffs: value.fileDiffs ?? false,
  };
}

export async function fetchStorageSettings(deviceId?: string | null) {
  return storageSettings(await deviceRequest<StoredStorageSettings>(deviceId, 'api/storage/settings', { cache: 'no-store' }));
}

export async function updateStorageSettings({ retentionDays, ...options }: StorageSettingsDto, deviceId?: string | null) {
  // The old key name: newer Supervisors accept it, older ones know only it and
  // ignore the options.
  const body = { commandOutputRetentionDays: retentionDays, ...options };
  return storageSettings(await deviceRequest<StoredStorageSettings>(deviceId, 'api/storage/settings', { method: 'PUT', body: JSON.stringify(body) }));
}

export function pruneStorage(deviceId?: string | null) {
  return deviceRequest<StorageJobDto>(deviceId, 'api/storage/prune', { method: 'POST', body: '{}' });
}

/** Clean up one conversation (the scan row's thread and its agent threads) now. */
export function cleanStorageThread(threadId: string, options: StorageCleanupDto, deviceId?: string | null) {
  return deviceRequest<StorageJobDto>(deviceId, `api/storage/threads/${encodeURIComponent(threadId)}/clean`, { method: 'POST', body: JSON.stringify(options) });
}

export function compactStorage(deviceId?: string | null) {
  return deviceRequest<StorageJobDto>(deviceId, 'api/storage/compact', { method: 'POST', body: '{}' });
}

export function updateHarnessResourceSettings(input: HarnessResourceSettingsDto,
  deviceId?: string | null,
) {
  return deviceRequest<HarnessResourceSettingsDto>(deviceId, 'api/harness-resources/settings', {
    method: 'PUT',
    body: JSON.stringify(input),
  });
}

export function postThreadHarnessAction<T>(threadId: string,
  action: unknown,
  deviceId?: string | null,
) {
  return deviceRequest<T>(deviceId, `api/threads/${encodeURIComponent(threadId)}/harness`, {
    method: 'POST',
    body: JSON.stringify(action),
  });
}

/** Start (or reuse) the device-level DeepSeek Harness console for Settings (owner only). */
export function openManagementDshConsole(deviceId?: string | null) {
  return deviceRequest<{
    console: {
      port: number;
      path: string;
      mappingId?: string;
      leaseId?: string;
      expiresAt?: number;
    };
  }>(deviceId, 'api/management/harnesses/deepseek/console', {
    method: 'POST',
    body: '{}',
  });
}

/** What the device answers when a thread opens a plugin's web panel. */
export interface WebPanelOpening {
  mappingId: string;
  /** Application path with query, such as the thread's folder. */
  path: string;
  leaseId?: string;
  expiresAt?: number;
}

/** Start a plugin's web panel service for a thread and map it (owner only). */
export function openThreadWebPanel(threadId: string, pluginId: string, panelId: string, deviceId?: string | null, signal?: AbortSignal) {
  return deviceRequest<WebPanelOpening>(deviceId,
    `api/threads/${encodeURIComponent(threadId)}/plugins/${encodeURIComponent(pluginId)}/panels/${encodeURIComponent(panelId)}/open`,
    { method: 'POST', body: '{}', ...(signal ? { signal } : {}) });
}

/** Harness-specific creation options (DSH run modes); null for other harnesses. */
export function fetchAgentHarnessCatalog<T>(
  provider: AgentBackendIdDto,
  options: { agentId?: string | null; cwd?: string | null; signal?: AbortSignal; deviceId?: string | null } = {},
) {
  const query = new URLSearchParams();
  if (options.agentId) query.set('agentId', options.agentId);
  if (options.cwd) query.set('cwd', options.cwd);
  const suffix = query.size > 0 ? `?${query.toString()}` : '';
  return request<T | null>(
    `api/agent-runtimes/${encodeURIComponent(provider)}/harness${suffix}`,
    { cache: 'no-store', ...(options.signal ? { signal: options.signal } : {}) },
    { deviceId: options.deviceId },
  );
}

/**
 * Browser address of a thread's native DSH console (a loopback port on the
 * device). Relay pages open it through an owner-only port preview; local pages
 * reach it only from the device itself.
 */
export async function dshConsoleUrl(
  threadId: string,
  target: { port: number; path: string; mappingId?: string; leaseId?: string; expiresAt?: number },
  deviceId?: string | null,
) {
  if (!deviceId || deviceId === 'local') {
    const host = window.location.hostname;
    if (!['localhost', '127.0.0.1', '[::1]'].includes(host)) {
      throw new Error(translate('settings.dshConsoleLoopbackOnly'));
    }
    // The device-side console proxy listens on IPv4 loopback and injects DSH's
    // login cookie internally so it never leaves the device.
    return `http://${host === '[::1]' ? '127.0.0.1' : host}:${target.port}${target.path}`;
  }
  const device = `relay/devices/${encodeURIComponent(deviceId)}`;
  // The device maps its console port (and drops stopped consoles). Older
  // devices leave it to the browser: one mapping per thread.
  let mappingId = target.mappingId;
  if (!mappingId) {
    const label = `DSH console ${threadId.slice(0, 8)}`;
    type Mapping = { id: string; port: number; label: string };
    const { mappings } = await request<{ mappings: Mapping[] }>(`${device}/api/port-mappings`);
    await Promise.all(mappings
      .filter((mapping) => mapping.label === label && mapping.port !== target.port)
      .map((mapping) => request(`${device}/api/port-mappings/${mapping.id}`, { method: 'DELETE' })));
    mappingId = (mappings.find((entry) => entry.port === target.port)
      ?? await request<Mapping>(`${device}/api/port-mappings`, {
        method: 'POST',
        body: JSON.stringify({ port: target.port, label }),
      })).id;
  }
  const { openDevicePortPreview } = await import('./portPreview');
  const { url } = await openDevicePortPreview(deviceId, mappingId, target.path, undefined, target.leaseId ? { leaseId: target.leaseId, expiresAt: target.expiresAt } : undefined);
  return url;
}

export function fetchThreadModels(threadId: string,
  deviceId?: string | null,
) {
  return deviceRequest<ModelOptionDto[]>(deviceId, `api/threads/${encodeURIComponent(threadId)}/models`, {cache:'no-store'});
}
export function fetchThreadGroup(threadId: string) {
  return request<ThreadDto[]>(`api/threads/${encodeURIComponent(threadId)}/group`, {cache:'no-store'});
}

export function fetchProviderHostFile(
  provider: AgentBackendIdDto,
  name: string,
) {
  return request<ProviderHostFileDto>(
    `api/config/providers/${encodeURIComponent(provider)}/files/${encodeURIComponent(name)}`,
    {
      cache: 'no-store',
    },
  );
}

export function updateProviderHostFile(
  provider: AgentBackendIdDto,
  name: string,
  input: UpdateProviderHostFileInput,
) {
  return request<ProviderHostFileDto>(
    `api/config/providers/${encodeURIComponent(provider)}/files/${encodeURIComponent(name)}`,
    {
      method: 'PATCH',
      body: JSON.stringify(input),
    },
  );
}

export function fetchSupervisorHealth(deviceId?: string | null) {
  return request<HealthDto>(deviceId ? `relay/devices/${encodeURIComponent(deviceId)}/healthz` : '/healthz', {
    cache: 'no-store',
  });
}

/** `deviceId`: a device other than the page's (the new-thread window's device picker). */
export function fetchWorkspaces(deviceId?: string | null) {
  return request<WorkspaceDto[]>('api/workspaces', undefined, { deviceId });
}

/** Mirrors `access::linked_files_allowed`: the owner, or a whole device shared with workspace write access. */
export function canReadLinkedFiles(access: RelayEffectiveAccessDto | null | undefined) {
  return access?.kind === 'owner'
    || (access?.kind === 'shared' && access.scope === 'device' && access.workspaceAccess === 'write');
}

export function fetchLinkedFile(threadId: string, path: string,
  deviceId?: string | null,
) {
  return deviceRequest<ThreadWorkspaceTreeNodeDto>(deviceId, `api/threads/${encodeURIComponent(threadId)}/linked-files/stat?${new URLSearchParams({path})}`, {cache: 'no-store'});
}
export function fetchLinkedFilePreview(threadId: string, input: {path: string; offset?: number; limit?: number},
  deviceId?: string | null,
) {
  const params = new URLSearchParams({path: input.path, offset: String(input.offset ?? 0), limit: String(input.limit ?? 24000)});
  return deviceRequest<ThreadWorkspaceFilePreviewDto>(deviceId, `api/threads/${encodeURIComponent(threadId)}/linked-files/preview?${params}`, {cache: 'no-store'});
}
export function downloadThreadFolder(threadId: string, root: string, deviceId?: string | null, onProgress?: DownloadProgress) {
  return deviceDownload(deviceId, `api/threads/${encodeURIComponent(threadId)}/file-locations/archive?${new URLSearchParams({root})}`, undefined, onProgress);
}

export async function downloadLinkedFile(threadId: string, path: string,
  deviceId?: string | null,
  signal?: AbortSignal,
  onProgress?: DownloadProgress,
) {
  const result = await deviceDownload(deviceId, `api/threads/${encodeURIComponent(threadId)}/linked-files/raw?${new URLSearchParams({path})}`, signal ? { signal } : undefined, onProgress);
  return { ...result, filename: path.replace(/\\/g, '/').split('/').pop() || 'download' };
}

export function buildLinkedFileUrl(threadId: string, path: string,
  deviceId?: string | null,
) {
  return buildDeviceMediaUrl(deviceId, `api/threads/${encodeURIComponent(threadId)}/linked-files/raw?${new URLSearchParams({path})}`);
}

export function fetchWorkspaceFileTree(
  workspaceId: string,
  input: { path?: string | null } = {},
  deviceId?: string | null,
  threadId?: string,
) {
  const params = new URLSearchParams();
  if (threadId) params.set('threadId', threadId);
  if (input.path) {
    params.set('path', input.path);
  }
  const suffix = params.size > 0 ? `?${params.toString()}` : '';
  return deviceRequest<ThreadWorkspaceTreeNodeDto>(deviceId,
    `api/workspaces/${encodeURIComponent(workspaceId)}/files/tree${suffix}`,
    {
      cache: 'no-store',
    },
    threadId,
  );
}

export function fetchWorkspaceFilePreview(
  workspaceId: string,
  input: { path: string; offset?: number; limit?: number },
  deviceId?: string | null,
  threadId?: string,
) {
  const params = new URLSearchParams({ path: input.path });
  if (threadId) params.set('threadId', threadId);
  if (input.offset !== undefined) {
    params.set('offset', String(input.offset));
  }
  if (input.limit !== undefined) {
    params.set('limit', String(input.limit));
  }

  return deviceRequest<ThreadWorkspaceFilePreviewDto>(deviceId,
    `api/workspaces/${encodeURIComponent(workspaceId)}/files/preview?${params.toString()}`,
    {
      cache: 'no-store',
    },
    threadId,
  );
}

export function buildWorkspaceRawFileUrl(
  workspaceId: string,
  input: { path: string },
  deviceId?: string | null,
  threadId?: string,
) {
  const params = new URLSearchParams({ path: input.path });
  if (threadId) params.set('threadId', threadId);
  return buildDeviceApiUrl(deviceId,
    `api/workspaces/${encodeURIComponent(workspaceId)}/files/raw?${params.toString()}`,
  );
}

/** Re-resolve only our own media URLs; external images never receive credentials. */
export async function refreshChatImageUrl(src: string): Promise<string> {
  const url = new URL(src, window.location.href);
  if (![window.location.origin, relayOrigin()].includes(url.origin)) return src;
  const route = deviceRoute(url);
  if (route) await ensureRelayWorker();
  if (!/\/api\/(?:threads|workspaces)\//.test(url.pathname)) return src;
  url.searchParams.delete('token');
  url.searchParams.delete('relaySession');
  // Relay sessions are HttpOnly cookies, not expiring tickets in image URLs.
  const token = readStoredAuthToken();
  if (!relayModeEnabled() && token) url.searchParams.set('token', token);
  return url.href;
}

/** Read only our image/file endpoints through the page transport, independent
 * of worker control. The mounted shared image owns the returned bytes/URL. */
export async function recoverChatImage(src: string, signal: AbortSignal): Promise<Blob | null> {
  const url = new URL(src, window.location.href);
  if (!['http:', 'https:'].includes(url.protocol) ||
      ![window.location.origin, relayOrigin()].includes(url.origin) ||
      !/\/api\/(?:threads\/[^/]+\/(?:assets\/image|linked-files\/raw)|workspaces\/[^/]+\/files\/raw)$/.test(url.pathname)) return null;
  url.searchParams.delete('_imageRetry');
  url.searchParams.delete('token');
  url.searchParams.delete('relaySession');
  const init = withAuthInit({ cache: 'no-store', credentials: 'include', signal: AbortSignal.any([signal, AbortSignal.timeout(30_000)]) });
  const response = deviceRoute(url)
    ? await encryptedBrowserFetch(url.href, init, undefined, { registerWorker: false })
    : await fetch(url.href, init);
  if (!response.ok) throw new ApiError(response.status, await readApiErrorPayload(response));
  return response.blob();
}

export function buildThreadImageAssetUrl(
  threadId: string,
  input: { path: string; variant?: 'thumbnail' | undefined },
  deviceId?: string | null,
) {
  const params = new URLSearchParams({ path: input.path });
  // Older Supervisors ignore the variant and send the original.
  if (input.variant) params.set('variant', input.variant);
  return buildDeviceMediaUrl(deviceId,
    `api/threads/${encodeURIComponent(threadId)}/assets/image?${params.toString()}`,
  );
}

export async function downloadThreadImage(threadId: string, path: string) {
  const result = await downloadFile(`api/threads/${encodeURIComponent(threadId)}/assets/image?${new URLSearchParams({ path })}`);
  return result.blob;
}

export function downloadWorkspaceFile(
  workspaceId: string,
  input: { path: string },
  deviceId?: string | null,
  signal?: AbortSignal,
  threadId?: string,
  onProgress?: DownloadProgress,
) {
  const params = new URLSearchParams({ path: input.path });
  if (threadId) params.set('threadId', threadId);
  return deviceDownload(deviceId,
    `api/workspaces/${encodeURIComponent(workspaceId)}/files/download?${params.toString()}`,
    {
      cache: 'no-store',
      ...(signal ? { signal } : {}),
    },
    onProgress,
  );
}

export function uploadWorkspaceFile(
  workspaceId: string,
  input: { file: File },
  deviceId?: string | null,
  threadId?: string,
) {
  const formData = new FormData();
  formData.append('file', input.file, input.file.name);
  return deviceRequest<ThreadWorkspaceUploadResultDto>(deviceId,
    withWorkspaceThread(`api/workspaces/${encodeURIComponent(workspaceId)}/files/upload`, threadId),
    {
      method: 'POST',
      body: formData,
    },
    threadId,
  );
}

export function writeWorkspaceFile(
  workspaceId: string,
  input: { path: string; content: string },
) {
  return request<WorkspaceFileDto>(
    `api/workspaces/${encodeURIComponent(workspaceId)}/files`,
    {
      method: 'PUT',
      body: JSON.stringify(input),
    },
  );
}

export function fetchThreads(includeAgentThreads = false) {
  return request<ThreadDto[]>(`api/threads${includeAgentThreads ? '?includeAgentThreads=true' : ''}`);
}

/**
 * One workspace's threads, its record and new threads there. A workspace share
 * reaches only these routes; the device's own collections stay whole-device
 * (docs/account-key-trust.md#sharing).
 */
export function fetchWorkspaceThreads(workspaceId: string, includeAgentThreads = false) {
  return request<ThreadDto[]>(`api/workspaces/${encodeURIComponent(workspaceId)}/threads${includeAgentThreads ? '?includeAgentThreads=true' : ''}`);
}

export function fetchWorkspace(workspaceId: string, deviceId?: string | null) {
  return request<WorkspaceDto>(`api/workspaces/${encodeURIComponent(workspaceId)}`, undefined, { deviceId });
}

export function createWorkspaceThread(workspaceId: string, input: CreateThreadInput, deviceId?: string | null) {
  return request<ThreadDto>(`api/workspaces/${encodeURIComponent(workspaceId)}/threads`, {
    method: 'POST',
    body: JSON.stringify({ ...input, workspaceId }),
  }, { deviceId });
}

export function renameWorkspaceNode(workspaceId: string, input: {fromPath: string; toPath: string},
  deviceId?: string | null,
  threadId?: string,
) {
  return deviceRequest(deviceId, withWorkspaceThread(`api/workspaces/${encodeURIComponent(workspaceId)}/files/move`, threadId), {method:'PATCH',body:JSON.stringify(input)}, threadId);
}
export function createWorkspaceFile(workspaceId: string, path: string,
  deviceId?: string | null,
  threadId?: string,
) {
  return deviceRequest<{ path: string }>(deviceId, withWorkspaceThread(`api/workspaces/${encodeURIComponent(workspaceId)}/files`, threadId), {
    method: 'POST', body: JSON.stringify({ path }),
  }, threadId);
}
export function deleteWorkspaceNode(workspaceId: string, path: string,
  deviceId?: string | null,
  threadId?: string,
) {
  return deviceRequest(deviceId, withWorkspaceThread(`api/workspaces/${encodeURIComponent(workspaceId)}/files?${new URLSearchParams({path})}`, threadId), {method:'DELETE'}, threadId);
}

export function fetchThreadDetail(
  id: string,
  options: { limit?: number; beforeTurnId?: string } = {},
  deviceId?: string | null,
) {
  const params = new URLSearchParams();
  params.set('view', 'summary');
  params.set('limit', String(options.limit ?? 3));
  // Compact items: tool detail loads on expand; older Supervisors ignore it.
  params.set('compact', '1');
  if (!readAutoCollapseCompletedTurns()) params.set('narration', '1');
  if (options.beforeTurnId) {
    params.set('beforeTurnId', options.beforeTurnId);
  }

  return deviceRequest<ThreadDetailDto>(deviceId,
    `api/threads/${id}?${params.toString()}`,
  );
}

export interface ConversationSearchMatch {
  turnId: string;
  itemId: string;
  role: string;
  text: string;
  createdAt?: string;
}
export interface ConversationSearchResult {
  matches: ConversationSearchMatch[];
  hasMore: boolean;
}
export interface GlobalConversationSearchMatch {
  threadId: string;
  threadTitle: string;
  workspaceId: string;
  workspaceLabel: string;
  workspacePath: string;
  turnId: string | null;
  itemId: string | null;
  kind: 'title' | 'message';
  role: string;
  text: string;
  createdAt: string;
}
export interface GlobalConversationSearchResult {
  matches: GlobalConversationSearchMatch[];
  hasMore: boolean;
  nextOffset: number | null;
  scope: 'device';
}
export function searchConversations(query: string, workspaceId: string | undefined, offset: number, signal?: AbortSignal, deviceId?: string | null) {
  const path = workspaceId ? `api/workspaces/${encodeURIComponent(workspaceId)}/search` : 'api/search';
  return deviceRequest<GlobalConversationSearchResult>(deviceId,
    `${path}?${new URLSearchParams({ q: query, limit: '50', offset: String(offset) })}`,
    { ...(signal ? { signal } : {}), cache: 'no-store' },
  );
}
export function searchThreadMessages(id: string, query: string, signal?: AbortSignal, deviceId?: string | null) {
  return deviceRequest<ConversationSearchResult>(deviceId,
    `api/threads/${encodeURIComponent(id)}/search?${new URLSearchParams({ q: query, limit: '100' })}`,
    { signal: signal ?? null },
  );
}
/** File names below the thread's working directory (`crates/runtime/src/file_search.rs`). */
export function searchThreadFiles(id: string, query: string, signal?: AbortSignal, deviceId?: string | null) {
  return deviceRequest<{ files: Array<{ path: string }>; truncated: boolean }>(deviceId,
    `api/threads/${encodeURIComponent(id)}/files/search?${new URLSearchParams({ q: query, limit: '20' })}`,
    { signal: signal ?? null, cache: 'no-store' }, id,
  );
}
// Older Supervisors have no search endpoint. A full conversation page avoids
// the old summary + one detail request per turn; fetch only after a query.
export function fetchThreadConversationPage(id: string, beforeTurnId?: string, signal?: AbortSignal, deviceId?: string | null) {
  const params = new URLSearchParams({ view: 'full', limit: '100', compact: '1' });
  if (beforeTurnId) params.set('beforeTurnId', beforeTurnId);
  return deviceRequest<ThreadDetailDto>(deviceId, `api/threads/${encodeURIComponent(id)}?${params}`, { signal: signal ?? null });
}

export function fetchThreadHistoryItemDetail(id: string, itemId: string,
  deviceId?: string | null,
) {
  return deviceRequest<ThreadHistoryItemDetailDto>(deviceId,
    `api/threads/${id}/items/${encodeURIComponent(itemId)}/detail`,
  );
}

export function fetchThreadTurnDetail(
  id: string,
  turnId: string,
  deviceId?: string | null,
  options?: { tail?: number },
) {
  const params = new URLSearchParams({ compact: '1' });
  if (options?.tail && options.tail > 0) {
    params.set('tail', String(options.tail));
  }
  return deviceRequest<ThreadTurnDto>(deviceId,
    `api/threads/${id}/turns/${encodeURIComponent(turnId)}/detail?${params.toString()}`,
  );
}

export function loadPluginSettings(pluginId: string, deviceId?: string | null) {
  return request<import('@pockymoe/thread-ui').PluginSettingsSnapshot>(
    `api/plugins/${encodeURIComponent(pluginId)}/settings`, { cache: 'no-store' }, { deviceId },
  );
}

export function savePluginSettings(pluginId: string, settings: import('@pockymoe/thread-ui').PluginSettingsSnapshot, deviceId?: string | null) {
  return request<import('@pockymoe/thread-ui').PluginSettingsSnapshot>(
    `api/plugins/${encodeURIComponent(pluginId)}/settings`, { method: 'PUT', body: JSON.stringify(settings) }, { deviceId },
  );
}

/** One conversation's plugins: `enabled` is the effective switch there. */
export function fetchThreadPlugins(threadId: string, deviceId?: string | null) {
  return request<import('@pockymoe/thread-ui').ThreadPluginDto[]>(
    `api/threads/${encodeURIComponent(threadId)}/plugins`, { cache: 'no-store' }, { deviceId },
  );
}

export function loadThreadPluginSettings(threadId: string, pluginId: string, deviceId?: string | null) {
  return request<import('@pockymoe/thread-ui').ThreadPluginSettingsSnapshot>(
    `api/threads/${encodeURIComponent(threadId)}/plugins/${encodeURIComponent(pluginId)}/settings`, { cache: 'no-store' }, { deviceId },
  );
}

export function saveThreadPluginSettings(threadId: string, pluginId: string, input: import('@pockymoe/thread-ui').ThreadPluginSettingsInput, deviceId?: string | null) {
  return request<import('@pockymoe/thread-ui').ThreadPluginSettingsSnapshot>(
    `api/threads/${encodeURIComponent(threadId)}/plugins/${encodeURIComponent(pluginId)}/settings`, { method: 'PUT', body: JSON.stringify(input) }, { deviceId },
  );
}

/** One device route's conversation plugin scope; hosts key scopes by device and thread. */
export function threadPluginAdapter(deviceId?: string | null): import('@pockymoe/thread-ui').ThreadPluginAdapter {
  return {
    fetchPlugins: threadId => fetchThreadPlugins(threadId, deviceId),
    loadSettings: (threadId, pluginId) => loadThreadPluginSettings(threadId, pluginId, deviceId),
    saveSettings: (threadId, pluginId, input) => saveThreadPluginSettings(threadId, pluginId, input, deviceId),
  };
}

export function fetchPlugins(deviceId?: string | null) {
  return request<PluginDto[]>('api/plugins', {
    cache: 'no-store',
  }, { deviceId });
}

export function importPlugin(input: ImportPluginInput, deviceId?: string | null) {
  return request<PluginDto>('api/plugins/import', {
    method: 'POST',
    body: JSON.stringify(input),
  }, { deviceId });
}

export function updatePlugin(pluginId: string, input: UpdatePluginInput, deviceId?: string | null) {
  return request<PluginDto>(`api/plugins/${encodeURIComponent(pluginId)}`, {
    method: 'PATCH',
    body: JSON.stringify(input),
  }, { deviceId });
}

/** Installed plugins: run a device-scope action and return its output. */
export function runPluginAction(pluginId: string, action: string, input: unknown = {}, deviceId?: string | null) {
  return request<{ output: unknown }>(`api/plugins/${encodeURIComponent(pluginId)}/actions/${encodeURIComponent(action)}`, {
    method: 'POST',
    body: JSON.stringify({ input }),
  }, { deviceId });
}

export function fetchPluginRuns(pluginId: string, deviceId?: string | null) {
  return request<PluginRunDto[]>(`api/plugins/${encodeURIComponent(pluginId)}/runs`, {
    cache: 'no-store',
  }, { deviceId });
}

export function deletePlugin(pluginId: string, deviceId?: string | null) {
  return request<PluginDto>(`api/plugins/${encodeURIComponent(pluginId)}`, {
    method: 'DELETE',
  }, { deviceId });
}

export function fetchThreadExportTurns(id: string) {
  return request<ThreadExportTurnOptionsDto>(
    `api/threads/${id}/export-turns`,
    {
      cache: 'no-store',
    },
  );
}

/** Every turn of a thread by its prompts. An older device names each turn by its first prompt only. */
export async function fetchThreadTurnOutline(id: string, deviceId?: string | null): Promise<ThreadTurnOutlineDto> {
  const outline = await deviceRequest<{
    totalTurnCount: number;
    turns: Array<Omit<ThreadOutlineTurnDto, 'prompts'> & { prompts?: ThreadOutlineTurnDto['prompts']; userPromptPreview?: string }>;
  }>(deviceId, `api/threads/${id}/export-turns?view=outline`, { cache: 'no-store' });
  return {
    totalTurnCount: outline.totalTurnCount,
    turns: outline.turns.map(({ userPromptPreview, prompts, ...turn }) => ({
      ...turn,
      prompts: prompts ?? (userPromptPreview ? [{ itemId: null, text: userPromptPreview, createdAt: turn.startedAt }] : []),
    })),
  };
}

export function fetchThreadShellState(id: string,
  deviceId?: string | null,
) {
  return deviceRequest<ThreadShellStateDto>(deviceId, `api/threads/${id}/shell`);
}

export function createThread(input: CreateThreadInput, deviceId?: string | null) {
  return request<ThreadDto>('api/threads/start', {
    method: 'POST',
    body: JSON.stringify(input),
  }, { deviceId });
}

/** A new thread's own worktree (`POST /api/threads/start-worktree`, docs/worktrees.md). */
export interface ThreadWorktreeOptions {
  /** Directory and default branch name; the device derives it from the title when left out. */
  name?: string;
  /** An existing branch is checked out as is; a new one is created from `base`. */
  branch?: string;
  /** Where a new branch starts (default HEAD). */
  base?: string;
  /** The same id returns the first outcome instead of a second worktree. */
  clientRequestId?: string;
}
/** `.pockymoe/worktree.json`'s outcome; null when the repository has none. */
export interface ThreadWorktreeSetupDto {
  completed: boolean;
  output?: string[];
  error?: string;
}
export interface StartedWorktreeThreadDto {
  thread: ThreadDto;
  worktree: { path: string; branch: string | null };
  setup: ThreadWorktreeSetupDto | null;
  /** False when a retried request id returned the first outcome. */
  created: boolean;
}
export function createThreadInWorktree(input: CreateThreadInput, worktree: ThreadWorktreeOptions, deviceId?: string | null) {
  return request<StartedWorktreeThreadDto>('api/threads/start-worktree', {
    method: 'POST',
    body: JSON.stringify({ ...input, worktree }),
  }, { deviceId });
}

export function importThread(
  input: ImportThreadInput | ImportThreadInput['sessionId'],
) {
  const body = typeof input === 'string' ? { sessionId: input } : input;
  return request<ThreadDetailDto>('api/threads/import', {
    method: 'POST',
    body: JSON.stringify(body),
  });
}

export function fetchImportThreadCandidates(
  provider: AgentBackendIdDto,
  agentId?: string | null,
) {
  const query = new URLSearchParams({ provider });
  if (agentId) {
    query.set('agentId', agentId);
  }
  return request<ImportThreadCandidateDto[]>(
    `api/threads/import-candidates?${query.toString()}`,
  );
}

export function createThreadShell(
  id: string,
  input: { cols?: number; rows?: number; label?: string } = {},
  deviceId?: string | null,
) {
  return deviceRequest<ThreadShellStateDto>(deviceId, `api/threads/${id}/shell`, {
    method: 'POST',
    ...(Object.keys(input).length > 0 ? { body: JSON.stringify(input) } : {}),
  });
}

export function terminateShell(id: string,
  deviceId?: string | null,
  threadScope?: string,
) {
  return deviceRequest<ShellSessionDto>(deviceId, `api/shells/${id}/terminate`, {
    method: 'POST',
  }, threadScope);
}

export function updateShell(id: string, input: UpdateShellInput,
  deviceId?: string | null,
  threadScope?: string,
) {
  return deviceRequest<ShellSessionDto>(deviceId, `api/shells/${id}`, {
    method: 'PATCH',
    body: JSON.stringify(input),
  }, threadScope);
}

export function resumeThread(id: string, input: ResumeThreadInput = {},
  deviceId?: string | null,
) {
  return deviceRequest<ThreadDetailDto>(deviceId, `api/threads/${id}/resume`, {
    method: 'POST',
    ...(Object.keys(input).length > 0 ? { body: JSON.stringify(input) } : {}),
  });
}

export function disconnectThread(id: string) {
  return request<ThreadDetailDto>(`api/threads/${id}/disconnect`, {
    method: 'POST',
  });
}

export function sendThreadPrompt(
  id: string,
  input: SendThreadPromptRequestInput,
  deviceId?: string | null,
) {
  const attachments = input.attachments ?? [];

  if (attachments.length === 0) {
    return deviceRequest<ThreadDto>(deviceId, `api/threads/${id}/prompt`, {
      method: 'POST',
      body: JSON.stringify(input),
    }).then(thread => { playHaptic('sent'); return thread; });
  }

  const formData = new FormData();
  formData.append('prompt', input.prompt);
  if (input.clientRequestId !== undefined) {
    formData.append('clientRequestId', input.clientRequestId);
  }
  if (input.model !== undefined) {
    formData.append('model', input.model);
  }
  if (input.reasoningEffort !== undefined && input.reasoningEffort !== null) {
    formData.append('reasoningEffort', input.reasoningEffort);
  }
  if (input.collaborationMode !== undefined) {
    formData.append('collaborationMode', input.collaborationMode);
  }

  const manifest: Array<
    Pick<
      PromptAttachmentUpload,
      'clientId' | 'kind' | 'originalName' | 'placeholder'
    >
  > = attachments.map((attachment, index) => ({
    clientId: attachment.clientId,
    kind: attachment.kind,
    originalName: normalizedUploadFileName(attachment, index),
    placeholder: attachment.placeholder,
  }));
  formData.append('attachmentManifest', JSON.stringify(manifest));
  for (const [index, attachment] of attachments.entries()) {
    formData.append(
      'attachments',
      attachment.file,
      normalizedUploadFileName(attachment, index),
    );
  }

  return deviceRequest<ThreadDto>(deviceId, `api/threads/${id}/prompt`, {
    method: 'POST',
    body: formData,
  }).then(thread => { playHaptic('sent'); return thread; });
}

export function interruptThread(id: string, input: InterruptTurnInput = {},
  deviceId?: string | null,
) {
  return deviceRequest<ThreadDto>(deviceId, `api/threads/${id}/interrupt`, {
    method: 'POST',
    body: JSON.stringify(input),
  });
}

export function updateThread(id: string, input: UpdateThreadInput) {
  return request<ThreadDto>(`api/threads/${id}`, {
    method: 'PATCH',
    body: JSON.stringify(input),
  });
}

export function deleteThread(id: string) {
  return request<{ id: string }>(`api/threads/${id}`, {
    method: 'DELETE',
  });
}

export function cancelPendingSteer(id: string, pendingSteerId: string,
  deviceId?: string | null,
) {
  return deviceRequest<ThreadDetailDto>(deviceId,
    `api/threads/${id}/pending-steers/${encodeURIComponent(pendingSteerId)}`,
    {
      method: 'DELETE',
    },
  );
}

/** Sends a paused message on; `paused` names all of them. */
export function resumePendingPrompt(id: string, pendingSteerId: string,
  deviceId?: string | null,
) {
  return deviceRequest<ThreadDetailDto>(deviceId,
    `api/threads/${id}/pending-steers/${encodeURIComponent(pendingSteerId)}/resume`, { method: 'POST' },
  );
}

/** Continue the thread by itself once its used-up allowance is back. */
export function setUsageLimitResume(id: string, resume: boolean,
  deviceId?: string | null,
) {
  return deviceRequest<ThreadDetailDto>(deviceId, `api/threads/${id}/usage-limit`, {
    method: 'PUT', body: JSON.stringify({ resume }),
  });
}

export async function fetchThreadDelivery(id: string,
  deviceId?: string | null,
) {
  try {
    return await deviceRequest<ThreadDetailDto & {acceptedSteerIds?: string[]}>(deviceId, `api/threads/${id}?view=delivery`);
  } catch (error) {
    // Compatible with devices that have not installed the lightweight endpoint yet.
    if (error instanceof ApiError && error.statusCode === 400) return fetchThreadDetail(id, {limit:1}, deviceId);
    throw error;
  }
}

export async function steerPendingPrompt(id: string, pendingSteerId: string,
  deviceId?: string | null,
) {
  try {
    return await deviceRequest<ThreadDetailDto>(deviceId,
      `api/threads/${id}/pending-steers/${encodeURIComponent(pendingSteerId)}/steer`, {method:'POST'},
    );
  } catch (error) {
    if (!sendWasNotAnswered(error)) throw error;
    // A gateway timeout says nothing about delivery. Check the same durable ID;
    // never repeat the POST or treat a missing queue entry as proof of delivery.
    for (let attempt=0; attempt<4; attempt++) {
      if (attempt) await new Promise(resolve=>setTimeout(resolve, attempt*500));
      try {
        const delivery = await fetchThreadDelivery(id, deviceId);
        if ((delivery as ThreadDetailDto & {acceptedSteerIds?:string[]}).acceptedSteerIds?.includes(pendingSteerId)
          || delivery.pendingSteers.some(item=>item.id===pendingSteerId && item.delivery==='steer')
          || delivery.turns.some(turn=>turn.items.some(item=>item.id===`steer:${pendingSteerId}`))) return delivery;
      } catch { /* The connection can recover between confirmation reads. */ }
    }
    throw new Error(translate("workbench.steerDeliveryIsNotYetConfirmedCheck"));
  }
}

export async function steerSubmittedPrompt(
  id: string,
  clientRequestId: string,
  targetTurnId: string,
  deviceId?: string | null,
) {
  const delivery = await fetchThreadDelivery(id, deviceId);
  // If the original turn finished, the saved continuation starts normally.
  // Skip if it has already progressed to a new turn, and only use our receipt.
  if (delivery.thread.status !== 'running' || delivery.thread.activeTurnId !== targetTurnId) {
    return delivery;
  }
  const pending = delivery.pendingSteers.find(item => item.clientRequestId === clientRequestId);
  if (!pending) throw new Error(translate("workbench.theSavedMessageIsNotAvailableTo"));
  if (pending.delivery === 'steer') return delivery;
  return steerPendingPrompt(id, pending.id, deviceId);
}

export function updateThreadSettings(
  id: string,
  input: UpdateThreadSettingsInput,
  deviceId?: string | null,
) {
  return deviceRequest<ThreadDto>(deviceId, `api/threads/${id}/settings`, {
    method: 'PATCH',
    body: JSON.stringify(input),
  });
}

export function compactThread(id: string) {
  return request<ThreadDto & { compactionItem?: ThreadHistoryItemDto | null }>(`api/threads/${id}/compact`, {
    method: 'POST',
  });
}

/** A device whose Supervisor predates the analysis answers 404: only the total exists there. */
export const CONTEXT_INSPECTION_UNSUPPORTED: ThreadContextInspectionDto = { enabled: false, supported: false, availability: 'unavailable', snapshot: null };

export async function fetchThreadContext(id: string, options: { detail?: ContextInspectionDetailDto; refresh?: boolean } = {}, deviceId?: string | null) {
  const params = new URLSearchParams({ detail: options.detail ?? 'summary' });
  if (options.refresh) params.set('refresh', 'true');
  try {
    return await deviceRequest<ThreadContextInspectionDto>(deviceId, `api/threads/${encodeURIComponent(id)}/context?${params}`, { cache: 'no-store' });
  } catch (cause) {
    if (cause instanceof ApiError && cause.statusCode === 404) return CONTEXT_INSPECTION_UNSUPPORTED;
    throw cause;
  }
}

/** The thread's record of model requests, for the context trend and statistics;
    null when the device's Supervisor does not keep one. */
export async function fetchThreadContextSteps(id: string, deviceId?: string | null) {
  try {
    return await deviceRequest<ThreadContextStepsDto>(deviceId, `api/threads/${encodeURIComponent(id)}/context/steps`, { cache: 'no-store' });
  } catch (cause) {
    // A Supervisor from before steps were recorded has no such route.
    if (cause instanceof ApiError && cause.statusCode === 404) return null;
    throw cause;
  }
}

export function fetchContextInspectionSettings(deviceId?: string | null) {
  return deviceRequest<ContextInspectionSettingsDto>(deviceId, 'api/context-inspection/settings', { cache: 'no-store' });
}

export function updateContextInspectionSettings(input: ContextInspectionSettingsDto, deviceId?: string | null) {
  return deviceRequest<ContextInspectionSettingsDto>(deviceId, 'api/context-inspection/settings', { method: 'PUT', body: JSON.stringify(input) });
}

export function fetchThreadGoal(id: string) {
  return request<{ goal: ThreadGoalDto | null }>(`api/threads/${id}/goal`, {
    cache: 'no-store',
  });
}

export function updateThreadGoal(id: string, input: UpdateThreadGoalInput) {
  return request<{ goal: ThreadGoalDto | null }>(`api/threads/${id}/goal`, {
    method: 'PATCH',
    body: JSON.stringify(input),
  });
}

export function clearThreadGoal(id: string) {
  return request<{ cleared: boolean; goalHistory?: ThreadGoalDto[] }>(
    `api/threads/${id}/goal`,
    {
      method: 'DELETE',
    },
  );
}

export function fetchThreadForkTurns(id: string) {
  return request<ThreadForkTurnOptionDto[]>(`api/threads/${id}/fork-turns`, {
    cache: 'no-store',
  });
}

export function forkThread(id: string, input: ForkThreadInput) {
  return request<ThreadForkResultDto>(`api/threads/${id}/fork`, {
    method: 'POST',
    body: JSON.stringify(input),
  });
}

/** A thread's side chats, newest first (docs/side-chats.md). */
export function fetchSideChats(id: string, deviceId?: string | null) {
  return deviceRequest<ThreadDto[]>(deviceId, `api/threads/${id}/side-chats`, { cache: 'no-store' });
}

export function createSideChat(id: string, input: SideChatInput = {}, deviceId?: string | null) {
  return deviceRequest<SideChatCreatedDto>(deviceId, `api/threads/${id}/side-chats`, {
    method: 'POST',
    body: JSON.stringify(input),
  });
}

/** The owner's Ask aside conversations beside a thread (docs/quick-ask.md). */
export function fetchQuickAsks(id: string, deviceId?: string | null) {
  return deviceRequest<QuickAskListDto>(deviceId, `api/threads/${id}/quick-asks`, { cache: 'no-store' });
}

/** A new conversation, asking its first question when given; the answer streams as `thread.quickAsk.*` events. */
export function createQuickAskConversation(id: string, input: { title?: string; ask?: QuickAskQuestionInput }, deviceId?: string | null) {
  return deviceRequest<QuickAskConversationDto>(deviceId, `api/threads/${id}/quick-asks`, {
    method: 'POST',
    body: JSON.stringify(input),
  });
}

export function askQuick(id: string, conversationId: string, input: QuickAskQuestionInput, deviceId?: string | null) {
  return deviceRequest<QuickAskExchangeDto>(deviceId, `api/threads/${id}/quick-asks/${conversationId}/ask`, {
    method: 'POST',
    body: JSON.stringify(input),
  });
}

export function renameQuickAskConversation(id: string, conversationId: string, title: string | null, deviceId?: string | null) {
  return deviceRequest<QuickAskConversationDto>(deviceId, `api/threads/${id}/quick-asks/${conversationId}`, {
    method: 'PATCH',
    body: JSON.stringify({ title }),
  });
}

export function deleteQuickAskConversation(id: string, conversationId: string, deviceId?: string | null) {
  return deviceRequest<void>(deviceId, `api/threads/${id}/quick-asks/${conversationId}`, { method: 'DELETE' });
}

export function clearQuickAsks(id: string, deviceId?: string | null) {
  return deviceRequest<void>(deviceId, `api/threads/${id}/quick-asks`, { method: 'DELETE' });
}

export function stopQuickAsk(id: string, conversationId: string, exchangeId: string, deviceId?: string | null) {
  return deviceRequest<void>(deviceId, `api/threads/${id}/quick-asks/${conversationId}/exchanges/${exchangeId}/stop`, { method: 'POST' });
}

export function retryQuickAsk(id: string, conversationId: string, exchangeId: string, deviceId?: string | null) {
  return deviceRequest<QuickAskExchangeDto>(deviceId, `api/threads/${id}/quick-asks/${conversationId}/exchanges/${exchangeId}/retry`, { method: 'POST' });
}

export function fetchThreadSkills(id: string) {
  return request<ThreadSkillsDto>(`api/threads/${id}/skills`, {
    cache: 'no-store',
  });
}

export function fetchThreadMcpServers(id: string) {
  return request<ThreadMcpServersDto>(`api/threads/${id}/mcp-servers`, {
    cache: 'no-store',
  });
}

export function fetchThreadHooks(id: string) {
  return request<ThreadHooksDto>(`api/threads/${id}/hooks`, {
    cache: 'no-store',
  });
}

export function createThreadHook(id: string, input: CreateThreadHookInput) {
  return request<ThreadHooksDto>(`api/threads/${id}/hooks`, {
    method: 'POST',
    body: JSON.stringify(input),
  });
}

export function updateThreadHook(id: string, input: UpdateThreadHookInput) {
  return request<ThreadHooksDto>(`api/threads/${id}/hooks`, {
    method: 'PUT',
    body: JSON.stringify(input),
  });
}

export function trustThreadHook(id: string, input: TrustThreadHookInput) {
  return request<ThreadHooksDto>(`api/threads/${id}/hooks/trust`, {
    method: 'POST',
    body: JSON.stringify(input),
  });
}

export function untrustThreadHook(id: string, input: UntrustThreadHookInput) {
  return request<ThreadHooksDto>(`api/threads/${id}/hooks/untrust`, {
    method: 'POST',
    body: JSON.stringify(input),
  });
}

export function respondToThreadRequest(
  id: string,
  requestId: string,
  input: RespondThreadActionRequestInput,
  deviceId?: string | null,
) {
  return deviceRequest<ThreadDetailDto>(deviceId,
    `api/threads/${id}/requests/${encodeURIComponent(requestId)}/respond`,
    {
      method: 'POST',
      body: JSON.stringify(input),
    },
  );
}

export function createWorkspace(input: CreateWorkspaceInput, deviceId?: string | null) {
  return request<WorkspaceDto>('api/workspaces', {
    method: 'POST',
    body: JSON.stringify(input),
  }, { deviceId });
}

export function updateWorkspace(id: string, input: UpdateWorkspaceInput) {
  return request<WorkspaceDto>(`api/workspaces/${id}`, {
    method: 'PATCH',
    body: JSON.stringify(input),
  });
}

export type DeleteWorkspaceConfirmationInput = {
  confirmWorkspaceId: string;
  confirmLabel: string;
};

export function deleteWorkspace(
  id: string,
  input: DeleteWorkspaceConfirmationInput,
) {
  return request<{ id: string }>(`api/workspaces/${id}`, {
    method: 'DELETE',
    body: JSON.stringify(input),
  });
}

export interface AgentIsolationDto {
  /** Agents on other devices cannot reach this device. */
  device: boolean;
  workspaces: string[];
}

export function fetchAgentIsolation(deviceId?: string | null) {
  return request<AgentIsolationDto>('api/config/agent-isolation', { cache: 'no-store' }, { deviceId });
}

export function setDeviceIsolation(isolated: boolean, deviceId?: string | null) {
  return request<AgentIsolationDto>('api/config/agent-isolation', {
    method: 'PATCH',
    body: JSON.stringify({ device: isolated }),
  }, { deviceId });
}

export function setWorkspaceIsolation(id: string, isolated: boolean) {
  return request<WorkspaceDto>(`api/config/agent-isolation/workspaces/${encodeURIComponent(id)}`, {
    method: 'PUT',
    body: JSON.stringify({ isolated }),
  });
}

export function updateWorkspaceFavorite(
  id: string,
  input: UpdateWorkspaceFavoriteInput,
) {
  return request<WorkspaceDto>(`api/workspaces/${id}/favorite`, {
    method: 'POST',
    body: JSON.stringify(input),
  });
}

/** The owner opened the workspace's thread list (docs/workspaces.md); the Supervisor throttles the write. */
export function markWorkspaceOpened(id: string) {
  return request<WorkspaceDto>(`api/workspaces/${encodeURIComponent(id)}/open`, { method: 'POST' });
}

export function connectSupervisorEvents(
  onEvent: (event: ThreadEventEnvelope) => void,
  target?: { deviceId: string | null; threadId: string | null },
) {
  const socket = openSocket(target);

  // All panes (including a reference device) recover on a fresh live connection.
  // Emit only on socket open, never on successful image requests.
  socket.addEventListener('open', () => window.dispatchEvent(new Event('pockymoe-images-reconnected')));

  socket.addEventListener('message', (message) => {
    try {
      const parsed = JSON.parse(
        message.data as string,
      ) as SupervisorSocketServerEnvelope;
      if (isThreadEventEnvelope(parsed)) {
        onEvent(parsed);
      }
    } catch {
      // Ignore malformed socket payloads.
    }
  });

  return socket;
}

export function connectShellSocket(
  handlers: {
    onConnected?: (event: SupervisorConnectedEnvelope) => void;
    onShellEvent?: (event: ShellEventEnvelope) => void;
  } = {},
  target?: { deviceId: string | null; threadId: string | null },
) {
  const socket = openSocket(target);

  socket.addEventListener('message', (message) => {
    try {
      const parsed = JSON.parse(
        message.data as string,
      ) as SupervisorSocketServerEnvelope;
      if (parsed.type === 'supervisor.connected') {
        handlers.onConnected?.(parsed);
        return;
      }
      if (isShellEventEnvelope(parsed)) {
        handlers.onShellEvent?.(parsed);
      }
    } catch {
      // Ignore malformed socket payloads.
    }
  });

  return {
    socket,
    send(message: SupervisorSocketClientEnvelope) {
      socket.send(JSON.stringify(message));
    },
  };
}

function openSocket(target?: { deviceId: string | null; threadId: string | null }): WebSocket {
  if (target ? isTourDevice(target.deviceId) : onTourRoute()) return new TourSocket() as unknown as WebSocket;
  const protocol = window.location.protocol === 'https:' ? 'wss:' : 'ws:';
  return relayModeEnabled() ? encryptedRelaySocket(buildSocketUrl(protocol, target)) : new WebSocket(buildSocketUrl(protocol, target));
}

function buildSocketUrl(protocol: 'ws:' | 'wss:', target?: { deviceId: string | null; threadId: string | null }) {
  const url = new URL(appUrl('ws'), window.location.origin);
  url.protocol = protocol;
  if (relayModeEnabled()) {
    const deviceId = target ? target.deviceId : readSelectedRelayDeviceId();
    const relay = new URL(relaySocketUrl(deviceId
      ? `relay/devices/${encodeURIComponent(deviceId)}/ws`
      : 'relay/ws'));
    url.protocol = relay.protocol;
    url.hostname = relay.hostname;
    url.port = relay.port;
    url.pathname = relay.pathname;
  }
  const token = readStoredAuthToken();
  const relayToken = readStoredRelayToken();
  const relayThreadId = target ? target.threadId : readSelectedRelayThreadId();
  if (relayModeEnabled() && relayToken) {
    url.searchParams.set('relaySession', relayToken);
  }
  if (relayModeEnabled() && relayThreadId) {
    url.searchParams.set('threadId', relayThreadId);
  }
  if (token) {
    url.searchParams.set('token', token);
  }
  return url.toString();
}

function isThreadEventEnvelope(
  event: SupervisorSocketServerEnvelope,
): event is ThreadEventEnvelope {
  return (
    'threadId' in event &&
    // The device's own notice that its ports changed has an empty thread.
    (event.type.startsWith('thread.') || event.type === 'device.ports.changed') &&
    typeof event.payload === 'object' &&
    event.payload !== null
  );
}

function isShellEventEnvelope(
  event: SupervisorSocketServerEnvelope,
): event is ShellEventEnvelope {
  return (
    'shellId' in event &&
    event.type.startsWith('shell.') &&
    typeof event.payload === 'object' &&
    event.payload !== null
  );
}

export function workspaceResourceScope(deviceId?: string | null) {
  return JSON.stringify([window.location.origin, deviceId === undefined ? readSelectedRelayDeviceId() : deviceId, workspaceActorScope]);
}
function withWorkspaceThread(path: string, threadId?: string) {
  return threadId ? `${path}${path.includes('?') ? '&' : '?'}${new URLSearchParams({ threadId })}` : path;
}
export function fetchWorkspaceDocument(workspaceId: string, path: string, signal?: AbortSignal,
  deviceId?: string | null,
  threadId?: string,
) {
  return deviceRequest<WorkspaceDocumentSnapshot>(deviceId, withWorkspaceThread(`api/workspaces/${encodeURIComponent(workspaceId)}/files/document?${new URLSearchParams({path})}`, threadId), { cache: 'no-store', ...(signal ? {signal} : {}) }, threadId);
}
export async function saveWorkspaceDocument(workspaceId: string, input: WorkspaceDocumentSaveInput,
  deviceId?: string | null,
  threadId?: string,
): Promise<WorkspaceSaveReceipt> {
  try { return await deviceRequest<WorkspaceSaveReceipt>(deviceId, withWorkspaceThread(`api/workspaces/${encodeURIComponent(workspaceId)}/files/save`, threadId), {method:'POST', body: JSON.stringify(input)}, threadId); }
  catch (error) {
    if (error instanceof ApiError && error.payload.details && ['conflict','failedBeforeWrite'].includes(String(error.payload.details.status))) return error.payload.details as unknown as WorkspaceSaveReceipt;
    if (error instanceof ApiError && [400,401,403,404,409,410,413,415,422,501,507].includes(error.statusCode)) return {status:'failedBeforeWrite',operationId:input.operationId,draftRevision:input.draftRevision,path:input.path,code:error.statusCode===401||error.statusCode===403?'forbidden':error.payload.code,message:error.payload.message};
    throw error;
  }
}
export function fetchWorkspaceSaveOperation(workspaceId: string, operationId: string,
  deviceId?: string | null,
  threadId?: string,
) {
  return deviceRequest<WorkspaceSaveReceipt>(deviceId, withWorkspaceThread(`api/workspaces/${encodeURIComponent(workspaceId)}/files/operations/${encodeURIComponent(operationId)}`, threadId), { cache:'no-store' }, threadId);
}
