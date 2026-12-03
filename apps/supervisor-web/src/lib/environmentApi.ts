import { deviceRequest } from './api';

export type ConnectionPurpose = 'environments' | 'sandboxes';

// Kept in the Web until the Rust protocol DTOs are exported to @pockymoe/shared.
// The public connection deliberately has no credential field.
export interface EnvironmentConnectionDto {
  id: string;
  name: string;
  baseUrl: string;
  configured: boolean;
  dokployEnvironmentId: string;
  image: string;
  storageNode: 'local';
  dockerHost?: string | null;
  allowedRoots: string[];
  cpuLimit: number;
  memoryLimitBytes: number;
  pidsLimit: number;
  nofileLimit: number;
  /** What the connection serves (docs/environments.md); absent from older Supervisors, meaning environments. */
  purposes?: ConnectionPurpose[];
  dokployServerId?: string | null;
  /** Image repositories a sandbox provisioner may deploy besides the published sandbox image; owner only. */
  sandboxImageRepositories?: string[];
}
/** Older Supervisors omit `purposes`; missing means thread environments only. */
export const servesEnvironments = (connection: Pick<EnvironmentConnectionDto, 'purposes'>) =>
  !connection.purposes || connection.purposes.includes('environments');
export type UpdateEnvironmentConnection = Omit<EnvironmentConnectionDto, 'id' | 'configured'> & { apiKey?: string };
export interface EnvironmentBudgetDto {
  maxRunning: number;
  maxCpu: number;
  maxMemoryBytes: number;
  reservedCpu: number;
  reservedMemoryBytes: number;
}
export interface EnvironmentLimits { cpu: number; memoryBytes: number; pids: number; nofile: number }
export interface PartialEnvironmentLimits {
  cpu?: number | null;
  memoryBytes?: number | null;
  pids?: number | null;
  nofile?: number | null;
  diskBytes?: number | null;
}
export interface ExtraMountSpec {
  source: string;
  readOnly: boolean;
}
export interface SignInPickSpec {
  harness: string;
  readOnly?: boolean | null;
  /** Only for `harness: 'ssh'`: the private key in `~/.ssh` to mount. */
  keyPath?: string;
}
export interface EnvironmentSignInMountDto {
  harness: string;
  source: string;
  target: string;
  readOnly: boolean;
}
export type EnvironmentState = 'creating' | 'stopped' | 'starting' | 'running' | 'stopping' | 'error' | 'destroyed' | 'interrupted';
export interface EnvironmentDto {
  id: string;
  name: string;
  connectionId: string;
  provider: 'dokploy';
  threadId: string;
  workspaceId?: string | null;
  createdBy?: 'owner' | 'agent' | string;
  generation: number;
  state: EnvironmentState;
  containerId?: string | null;
  composeId?: string | null;
  workspacePath: string;
  worktreePath?: string | null;
  mounts: { source: string; target: string; readOnly: boolean }[];
  extraMounts?: ExtraMountSpec[];
  signInMounts?: EnvironmentSignInMountDto[];
  limits: EnvironmentLimits;
  observedLimits?: EnvironmentLimits | null;
  lastError?: string | null;
  diskQuotaSupported: false;
  createdAt: string;
  updatedAt: string;
}
export interface EnvironmentsDto {
  connections: EnvironmentConnectionDto[];
  environments: EnvironmentDto[];
  budget: EnvironmentBudgetDto;
}
export interface DokployJobDto {
  state: 'running' | 'succeeded' | 'failed';
  action: 'install' | 'update' | 'pullImage';
  command: string;
  logs: string;
  error?: string | null;
  startedAt: string;
  finishedAt?: string | null;
}
export type DokployStatusState = 'notInstalled' | 'stopped' | 'running' | 'unsupportedVersion';
export interface DokployStatusDto {
  state: DokployStatusState;
  dockerAvailable: boolean;
  dockerError?: string | null;
  storageDriver?: string | null;
  diskQuotaSupported: boolean;
  hostCpus?: number | null;
  hostMemoryBytes?: number | null;
  version?: string | null;
  supportedVersionRange: string;
  recommendedVersion: string;
  updateAvailable: boolean;
  detectedVia: string;
  localUrl?: string | null;
  serviceName?: string | null;
  connected: boolean;
  connectedConnectionId?: string | null;
  defaultImage: string;
  defaultImagePulled: boolean;
  defaultAllowedRoots: string[];
  defaultLimits: EnvironmentLimits;
  canInstall: boolean;
  installCommand: string;
  canUpdate: boolean;
  updateCommand?: string | null;
  pullImageCommand: string;
  job?: DokployJobDto | null;
}
export interface ConnectDokployInput {
  apiKey: string;
  baseUrl?: string;
  name?: string;
  allowedRoots?: string[];
  image?: string;
}
export type PathValidationStatus = 'exists' | 'notFound' | 'notDirectory' | 'outsideAllowedRoots' | 'forbidden' | 'invalid';
export interface ValidateEnvironmentPathResponse {
  status: PathValidationStatus;
  canonicalPath?: string | null;
  canAllowRoot: boolean;
  detail?: string | null;
}
export interface HarnessSignInOptionDto {
  id: string;
  name: string;
  installed: boolean;
  supported: boolean;
  available: boolean;
  sourcePath?: string | null;
  targetPath?: string | null;
  readOnlySufficient: boolean;
  readOnlyMode: boolean;
  readOnlyOptionAvailable: boolean;
  readOnlySourcePath?: string | null;
  readOnlyTargetPath?: string | null;
  environmentVariables: string[];
  egressHosts?: string[];
  inDefaultImage: boolean;
  noteKey: string;
  detail?: string | null;
  /** SSH options only: the private key this option mounts. */
  keyPath?: string | null;
  /** SSH options only: `SHA256:…` from the `.pub` beside the key. */
  fingerprint?: string | null;
}
export interface CreateEnvironmentInput {
  connectionId?: string;
  threadId?: string;
  workspaceId?: string;
  name?: string;
  limits?: PartialEnvironmentLimits;
  extraMounts?: ExtraMountSpec[];
  signInPicks?: SignInPickSpec[];
}
export interface ThreadEnvironmentDto {
  environment: EnvironmentDto | null;
  supportedHarnesses: string[];
  limitations: string[];
  /** Stable keys for `limitations`, so they can be shown in the reader's language; older Supervisors omit it. */
  limitationKeys?: string[];
  /** False when this browser cannot prove it is the owner, so every change would be refused; older Supervisors omit it. */
  ownerAuthorized?: boolean;
  /** A failed approved migration holds the thread until its owner retries or restores Host. */
  fenced?: boolean;
}
export type EnvironmentAction = 'start' | 'stop' | 'rebuild' | 'destroy';
export interface EnvironmentRequestDto {
  id: string; threadId: string; digest: string;
  state: 'pending' | 'waitingIdle' | 'provisioning' | 'ready' | 'failed' | 'rejected' | 'cancelled';
  environmentId: string | null; lastError: string | null; approvedAt: string | null;
  continuationQueued: boolean; createdAt: string; updatedAt: string;
  spec: {
    connection: EnvironmentConnectionDto; threadId: string; workspaceId: string;
    workspacePath: string; workingPath: string; harness: string; model: string | null; reasoningEffort: string | null;
    name: string; limits: EnvironmentLimits; egressHosts?: string[];
    authentication: { codex: 'apiBroker' | 'nativeFile'; claude: 'apiBroker' | 'nativeFile' };
    credentialMounts: { source: string; target: string; readOnly: boolean; purpose: 'generic' | 'codex' | 'claude' | 'antigravity' | 'github' | 'ssh'; environment: Record<string, string> }[];
    credentialMountKinds: ('directory' | 'file')[];
    handoff: string; migration: 'sameThreadFreshSession';
  };
}
export function fetchEnvironmentRequests(deviceId?: string | null, threadId?: string, signal?: AbortSignal) {
  return deviceRequest<EnvironmentRequestDto[]>(deviceId, `api/environment-requests${threadId ? `?threadId=${encodeURIComponent(threadId)}` : ''}`, { cache: 'no-store', ...(signal ? { signal } : {}) }, threadId);
}
export function decideEnvironmentRequest(request: Pick<EnvironmentRequestDto, 'id' | 'digest' | 'threadId'>, action: 'approve' | 'reject' | 'retry' | 'recoverHost', deviceId?: string | null) {
  return deviceRequest<EnvironmentRequestDto>(deviceId, `api/environment-requests/${encodeURIComponent(request.id)}/${action}`, { method: 'POST', body: JSON.stringify({ digest: request.digest }) }, request.threadId);
}
const resourceRevisions = new Map<string, number>();
const resourceKey = (id: string, deviceId?: string | null) => JSON.stringify([deviceId ?? 'local', id]);
export const environmentResourceRevision = (id: string, deviceId?: string | null) => resourceRevisions.get(resourceKey(id, deviceId)) ?? 0;
export function notifyEnvironmentChanged(threadId: string, deviceId?: string | null) {
  const revision = environmentResourceRevision(threadId, deviceId) + 1;
  resourceRevisions.set(resourceKey(threadId, deviceId), revision);
  window.dispatchEvent(new CustomEvent('pockymoe:environment-changed', { detail: { threadId, deviceId, revision } }));
}
const root = 'api/environments';
const threadPath = (id: string) => `api/threads/${encodeURIComponent(id)}/environment`;
const json = (method: string, body?: unknown): RequestInit => ({ method, ...(body === undefined ? {} : { body: JSON.stringify(body) }) });

export function fetchEnvironments(deviceId?: string | null, signal?: AbortSignal) {
  return deviceRequest<EnvironmentsDto>(deviceId, root, { cache: 'no-store', ...(signal ? { signal } : {}) });
}
export function fetchDokployStatus(deviceId?: string | null, signal?: AbortSignal) {
  return deviceRequest<DokployStatusDto>(deviceId, `${root}/dokploy/status`, { cache: 'no-store', ...(signal ? { signal } : {}) });
}
export function connectDokploy(input: ConnectDokployInput, deviceId?: string | null) {
  return deviceRequest<EnvironmentConnectionDto>(deviceId, `${root}/dokploy/connect`, json('POST', input));
}
export function installDokploy(deviceId?: string | null) {
  return deviceRequest<DokployJobDto>(deviceId, `${root}/dokploy/install`, json('POST', {}));
}
export function updateDokploy(targetVersion?: string, deviceId?: string | null) {
  return deviceRequest<DokployJobDto>(deviceId, `${root}/dokploy/update`, json('POST', targetVersion ? { targetVersion } : {}));
}
export function pullDokployImage(image?: string, deviceId?: string | null) {
  return deviceRequest<DokployJobDto>(deviceId, `${root}/dokploy/pull-image`, json('POST', image ? { image } : {}));
}
export function validateEnvironmentPath(path: string, connectionId?: string | null, deviceId?: string | null, signal?: AbortSignal) {
  return deviceRequest<ValidateEnvironmentPathResponse>(
    deviceId,
    `${root}/validate-path`,
    { ...json('POST', { path, ...(connectionId ? { connectionId } : {}) }), ...(signal ? { signal } : {}) },
  );
}
export function allowEnvironmentRoot(connectionId: string, path: string, deviceId?: string | null) {
  return deviceRequest<EnvironmentConnectionDto>(deviceId, `${root}/connections/${encodeURIComponent(connectionId)}/allow-root`, json('POST', { path }));
}
export function fetchSignInOptions(deviceId?: string | null, signal?: AbortSignal) {
  return deviceRequest<HarnessSignInOptionDto[]>(deviceId, `${root}/sign-in-options`, { cache: 'no-store', ...(signal ? { signal } : {}) });
}
export function saveEnvironmentConnection(id: string, input: UpdateEnvironmentConnection, deviceId?: string | null) {
  // An empty write-only field means keep the stored key, never erase it.
  const { apiKey, ...fields } = input;
  return deviceRequest<EnvironmentConnectionDto>(deviceId, `${root}/connections/${encodeURIComponent(id)}`, json('PUT', { ...fields, ...(apiKey ? { apiKey } : {}) }));
}
export function testEnvironmentConnection(id: string, deviceId?: string | null) {
  return deviceRequest<{ ok: boolean; detail: string }>(deviceId, `${root}/connections/${encodeURIComponent(id)}/test`, json('POST'));
}
export function saveEnvironmentBudget(input: EnvironmentBudgetDto, deviceId?: string | null) {
  return deviceRequest<EnvironmentBudgetDto>(deviceId, `${root}/budget`, json('PUT', input));
}
export function createEnvironment(input: CreateEnvironmentInput, deviceId?: string | null) {
  return deviceRequest<EnvironmentDto>(deviceId, root, json('POST', input), input.threadId || undefined);
}
export function actOnEnvironment(id: string, action: EnvironmentAction, deviceId?: string | null) {
  return deviceRequest<EnvironmentDto>(deviceId, `${root}/${encodeURIComponent(id)}/${action}`, json('POST'));
}
export function fetchThreadEnvironment(id: string, deviceId?: string | null, signal?: AbortSignal) {
  return deviceRequest<ThreadEnvironmentDto>(deviceId, threadPath(id), { cache: 'no-store', ...(signal ? { signal } : {}) }, id);
}
export function bindThreadEnvironment(id: string, environmentId: string | null, deviceId?: string | null, resetSession?: true) {
  return deviceRequest<ThreadEnvironmentDto>(deviceId, threadPath(id), json('PUT', { environmentId, ...(resetSession ? { resetSession } : {}) }), id);
}
