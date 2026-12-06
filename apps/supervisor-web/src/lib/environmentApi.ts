import { deviceRequest } from './api';
import type { SandboxPreset, SandboxPrivilegeProfile } from './orgProtocol';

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
  purposes?: ConnectionPurpose[];
  dokployServerId?: string | null;
  /** Image repositories a sandbox provisioner may deploy besides the published sandbox image; owner only. */
  sandboxImageRepositories?: string[];
}

export const servesSandboxes = (connection: Pick<EnvironmentConnectionDto, 'purposes'>) =>
  !connection.purposes || connection.purposes.includes('sandboxes') || connection.purposes.includes('environments');

export type UpdateEnvironmentConnection = Omit<EnvironmentConnectionDto, 'id' | 'configured'> & { apiKey?: string };

export interface SandboxBudgetDto {
  maxRunning: number;
  maxCpu: number;
  maxMemoryBytes: number;
}

export interface EnvironmentLimits {
  cpu: number;
  memoryBytes: number;
  pids: number;
  nofile: number;
}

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

export type SandboxKind = 'org' | 'standalone';
export type SandboxResourceState = 'stopped' | 'starting' | 'running' | 'stopping' | 'error' | 'deleted';

export interface SandboxVolumesDto {
  state: string;
  work: string;
}

export interface SandboxResourceDto {
  id: string;
  name: string;
  connectionId: string;
  provider: string;
  kind: SandboxKind;
  state: SandboxResourceState;
  image: string;
  size?: SandboxPreset | null;
  limits: EnvironmentLimits;
  profile: SandboxPrivilegeProfile;
  allowTun: boolean;
  composeId?: string | null;
  serverId?: string | null;
  volumes: SandboxVolumesDto;
  extraMounts?: ExtraMountSpec[];
  signInMounts?: EnvironmentSignInMountDto[];
  accountKey: string;
  relayConfigured: boolean;
  enrollmentPending: boolean;
  lastError?: string | null;
  diskQuotaSupported: boolean;
  createdAt: string;
  updatedAt: string;
  /** The account this standalone sandbox was offered to (docs/environments.md, "Joining an account"). */
  friend?: SandboxFriendDto | null;
}

export type SandboxFriendState = 'waiting' | 'accepted' | 'cancelled';
export interface SandboxFriendDto {
  userId: string;
  username: string;
  accountKeyId: string;
  state: SandboxFriendState;
  deviceId?: string | null;
  updatedAt: number;
}

export interface EnvironmentsDto {
  connections: EnvironmentConnectionDto[];
  sandboxes: SandboxResourceDto[];
  budget: SandboxBudgetDto;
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

export interface CreateStandaloneSandboxInput {
  connectionId?: string;
  name?: string;
  size?: SandboxPreset;
  limits?: PartialEnvironmentLimits;
  image?: string;
  profile?: SandboxPrivilegeProfile;
  allowTun?: boolean;
  extraMounts?: ExtraMountSpec[];
  signInPicks?: SignInPickSpec[];
  relayServerUrl?: string;
  relayAgentToken?: string;
  webOrigin?: string;
  accountKey?: string;
  enrollSecret?: string;
  start?: boolean;
  /** Offer it to this account; it starts when they accept. */
  friend?: { userId: string; username: string; accountKeyId: string; accountPublicKey: string };
}

export type StandaloneSandboxAction = 'start' | 'stop' | 'rebuild';

const root = 'api/environments';
const sandboxRoot = 'api/sandboxes';
const json = (method: string, body?: unknown): RequestInit => ({
  method,
  ...(body === undefined ? {} : { body: JSON.stringify(body) }),
});

/** A device older than persistent sandboxes answers without `sandboxes`
    (it had thread environments instead): it simply has none yet. */
export async function fetchEnvironments(deviceId?: string | null, signal?: AbortSignal): Promise<EnvironmentsDto> {
  const snapshot = await deviceRequest<Partial<EnvironmentsDto>>(deviceId, root, { cache: 'no-store', ...(signal ? { signal } : {}) });
  return {
    ...snapshot,
    connections: snapshot.connections ?? [],
    sandboxes: snapshot.sandboxes ?? [],
  } as EnvironmentsDto;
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
  return deviceRequest<HarnessSignInOptionDto[]>(deviceId, `${sandboxRoot}/sign-ins`, { cache: 'no-store', ...(signal ? { signal } : {}) });
}
export function saveEnvironmentConnection(id: string, input: UpdateEnvironmentConnection, deviceId?: string | null) {
  // An empty write-only field means keep the stored key, never erase it.
  const { apiKey, ...fields } = input;
  return deviceRequest<EnvironmentConnectionDto>(deviceId, `${root}/connections/${encodeURIComponent(id)}`, json('PUT', { ...fields, ...(apiKey ? { apiKey } : {}) }));
}
export function testEnvironmentConnection(id: string, deviceId?: string | null) {
  return deviceRequest<{ ok: boolean; detail: string }>(deviceId, `${root}/connections/${encodeURIComponent(id)}/test`, json('POST'));
}
export function saveSandboxBudget(input: SandboxBudgetDto, deviceId?: string | null) {
  return deviceRequest<SandboxBudgetDto>(deviceId, `${sandboxRoot}/budget`, json('PUT', input));
}
export function createStandaloneSandbox(input: CreateStandaloneSandboxInput, deviceId?: string | null) {
  return deviceRequest<SandboxResourceDto>(deviceId, sandboxRoot, json('POST', input));
}
export function actOnStandaloneSandbox(id: string, action: StandaloneSandboxAction, deviceId?: string | null, image?: string) {
  return deviceRequest<SandboxResourceDto>(
    deviceId,
    `${sandboxRoot}/${encodeURIComponent(id)}/${action}`,
    json('POST', action === 'rebuild' && image ? { image } : {}),
  );
}
export function deleteStandaloneSandbox(id: string, deviceId?: string | null) {
  return deviceRequest<SandboxResourceDto>(deviceId, `${sandboxRoot}/${encodeURIComponent(id)}`, json('DELETE'));
}
