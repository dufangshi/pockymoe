import type { AgentBackendIdDto } from './agent-providers';

export {
  agentBackendIds,
  agentBackendMetadata,
  defaultAgentBackendId,
  isAgentBackendId,
  normalizeAgentBackendId,
} from './agent-providers';
export type {
  AgentBackendIdDto,
  AgentBackendMetadata,
} from './agent-providers';

export type ApiErrorCode =
  | 'fileAlreadyExists'
  | 'permissionDenied'
  | 'reauthentication_required'
  | 'rate_limited'
  | 'bad_request'
  | 'unauthorized'
  | 'not_found'
  | 'conflict'
  | 'confirmation_required'
  | 'provider_goal_error'
  | 'forbidden'
  | 'unsupported_auto_approval'
  | 'thread_scope_forbidden'
  | 'unauthorized'
  | 'invalid_route_token'
  | 'gateway_unavailable'
  | 'account_inactive'
  | 'quota_exceeded'
  | 'harness_unavailable'
  | 'goal_feature_disabled'
  | 'internal_error'
  | 'invalid_invite_code'
  | 'invalid_registration_link'
  | 'registration_link_not_stored'
  | 'service_unavailable'
  | 'share_invitation_pending';

export interface ApiErrorShape {
  code: ApiErrorCode;
  message: string;
  details?: Record<string, unknown>;
}

const AUTO_THREAD_TITLE_MAX_CHARS = 15;

function normalizeAutoThreadTitleWhitespace(value: string) {
  return value.replace(/\s+/g, ' ').trim();
}

export function truncateAutoThreadTitle(value: string) {
  const normalized = normalizeAutoThreadTitleWhitespace(value);
  if (!normalized) {
    return '';
  }

  const characters = Array.from(normalized);
  if (characters.length <= AUTO_THREAD_TITLE_MAX_CHARS) {
    return normalized;
  }

  return `${characters.slice(0, AUTO_THREAD_TITLE_MAX_CHARS).join('')}...`;
}

export interface HostCapabilitiesDto {
  relay: boolean;
  accountBinding: boolean;
  devicePeer: boolean;
  previews: boolean;
}

export interface HostScopeDto {
  kind: 'treerAgent';
  boundThreadId: string;
  hubId: string;
  allowed: {
    boundThreads: boolean;
    childThreads: boolean;
    topLevelThreads: boolean;
    workspaceCreation: boolean;
    management: boolean;
    workspaceFiles: 'read';
  };
}

export interface RuntimeConfigDto {
  hostScope?: HostScopeDto;
  hostMode?: 'standalone' | 'hosted';
  hostCapabilities?: HostCapabilitiesDto;
  appName: string;
  appVersion: string;
  mode: 'local' | 'server' | 'relay';
  host: string;
  port: number;
  workspaceRoot: string;
  environment: string;
  platform?: string;
  architecture?: string;
  nodeVersion?: string;
  capabilities?: {
    terminal: boolean;
    tmux: boolean;
    managedSignals: boolean;
    windowsTaskScheduler: boolean;
  };
}

export interface AuthSessionDto {
  authenticated: boolean;
  username: string | null;
  expiresAt: string | null;
  mode: 'local' | 'server' | 'relay';
  authRequired: boolean;
  /** Local mode with a passcode: sign in with the passcode alone. */
  passcode?: boolean;
}

export interface AuthLoginResultDto {
  token: string | null;
  session: AuthSessionDto;
}

export interface RelayHealthDto {
  status: 'ok';
  supervisorConnected: boolean;
  supervisorConnectedAt: string | null;
  lastSupervisorSeenAt: string | null;
  supervisorCount?: number;
}

export type RelayUserRoleDto = 'admin' | 'user';

export interface RelayUserDto {
  avatarUrl?: string | null;
  id: string;
  email: string;
  username: string;
  role: RelayUserRoleDto;
  enabled: boolean;
  createdAt: string;
}

export interface RelayDeviceDto {
  id: string;
  ownerUserId: string;
  name: string;
  token: string | null;
  tokenPreview: string;
  connected: boolean;
  connectedAt: string | null;
  /** When the relay last received a frame of any kind from it while connected. */
  lastSeenAt: string | null;
  /** How far its clock is ahead of the relay's (negative: behind), in ms, when more than a minute; null or absent otherwise. */
  clockSkewMs?: number | null;
  createdAt: string;
  /** Someone else can control its agents, so it cannot reach the owner's other devices. Absent from older relays. */
  sharedControl?: boolean;
  /** An org sandbox assigned to the owner (docs/sandboxes.md#peers-and-the-device-list). */
  sandbox?: { sandboxId: string; orgId: string; orgName: string } | null;
}

export interface RelayAdminUserDto extends RelayUserDto {
  lastSeenAt: string | null;
  deviceCount: number;
  /** Always 0: the relay records no conversations. */
  conversationCount: number;
}

export interface RelayAdminWorkspaceDto {
  id: string;
  label: string;
  absPath?: string | null;
}

export interface RelayAdminThreadDto {
  id: string;
  title: string;
  workspaceId: string | null;
  workspaceLabel: string | null;
  status: string | null;
  updatedAt: string | null;
}

export interface RelayAdminDeviceDto extends RelayDeviceDto {
  ownerUsername: string;
  ownerEmail: string;
  /** Never recorded; kept for older relays. */
  ipAddress: string | null;
  /** Always empty: admin views carry no thread titles or workspace names. */
  workspaces: RelayAdminWorkspaceDto[];
  threads: RelayAdminThreadDto[];
  /** Counted from the thread IDs the device's heartbeats report. Absent on older relays. */
  threadCount?: number;
  agentThreadCount?: number;
  workspaceCount?: number;
}

export interface RelayRegistrationSettingsDto {
  enabled: boolean;
  registrationPasswordConfigured?: boolean;
  registrationPassword?: string | null;
  approvalRequired: boolean;
  googleAuthEnabled: boolean;
  githubAuthEnabled: boolean;
  emailVerificationEnabled: boolean;
  googleAuthAvailable: boolean;
  githubAuthAvailable: boolean;
  emailVerificationAvailable: boolean;
}

export interface RelayPendingRegistrationDto {
  id: string;
  email: string;
  username: string;
  createdAt: string;
  provider?: 'password' | 'google' | 'github';
}

export type RelayThreadAccessDto = 'read' | 'control';
export type RelayWorkspaceAccessDto = 'none' | 'read' | 'write';
export type RelayShareScopeDto = 'thread' | 'workspace' | 'device';
export type RelayWorkspaceScopeDto = 'all' | 'selected';

export interface CreateRelaySessionShareInput {
  targetIdentifier: string;
  deviceId: string;
  threadId: string;
  threadTitle?: string | null;
  workspaceId?: string | null;
  workspaceLabel?: string | null;
  label?: string | null;
  threadAccess: RelayThreadAccessDto;
  workspaceAccess: RelayWorkspaceAccessDto;
  expiresAt?: string | null;
}

export interface UpdateRelaySessionShareInput {
  threadTitle?: string | null | undefined;
  workspaceId?: string | null | undefined;
  workspaceLabel?: string | null | undefined;
  label?: string | null | undefined;
  threadAccess?: RelayThreadAccessDto | undefined;
  workspaceAccess?: RelayWorkspaceAccessDto | undefined;
  expiresAt?: string | null | undefined;
}

export interface RelaySessionShareDto {
  /** Live supervisor connection; absent on older relays. */
  deviceConnected?: boolean;
  id: string;
  ownerUserId: string;
  ownerUsername: string;
  targetUsername: string;
  targetUserId: string;
  deviceId: string;
  deviceName: string;
  threadId: string;
  threadTitle: string | null;
  workspaceId: string | null;
  workspaceLabel: string | null;
  label: string | null;
  threadAccess: RelayThreadAccessDto;
  workspaceAccess: RelayWorkspaceAccessDto;
  createdAt: string;
  revokedAt: string | null;
  expiresAt: string | null;
  lastAccessedAt: string | null;
  lastAccessedByUsername: string | null;
  accessEvents: RelaySessionShareAccessDto[];
  /** Recipient invitation acceptance state: pending until recipient explicitly accepts. */
  acceptanceState?: 'pending' | 'accepted' | 'declined';
  acceptedAt?: string | null;
  declinedAt?: string | null;
}

export interface RelaySessionShareAccessDto {
  id: string;
  shareId: string;
  userId: string;
  username: string;
  kind: RelayAccessEventKindDto;
  accessedAt: string;
}

export type RelayAccessEventKindDto =
  | 'access'
  | 'open_device'
  | 'open_thread'
  | 'create_thread'
  | 'send_prompt'
  | 'read_workspace_file'
  | 'write_workspace_file';

export interface RelayAccessGrantEventDto {
  id: string;
  grantId: string;
  userId: string;
  username: string;
  kind: RelayAccessEventKindDto;
  accessedAt: string;
}

export interface CreateRelayAccessGrantInput {
  targetIdentifier: string;
  deviceId: string;
  scope: RelayShareScopeDto;
  threadId?: string | null;
  workspaceId?: string | null;
  /** A workspace grant's name for both sides; never signed or enforced. */
  workspaceLabel?: string | null;
  workspaceScope?: RelayWorkspaceScopeDto;
  workspaceIds?: string[];
  label?: string | null;
  threadAccess: RelayThreadAccessDto;
  workspaceAccess: RelayWorkspaceAccessDto;
  canCreateThreads?: boolean;
  /** The recipient's own profile on the device: a workspace or device grant with control and canCreateThreads, on a protected device. */
  ownProfile?: boolean;
  expiresAt?: string | null;
}

export interface UpdateRelayAccessGrantInput {
  workspaceId?: string | null | undefined;
  workspaceScope?: RelayWorkspaceScopeDto | undefined;
  workspaceIds?: string[] | undefined;
  label?: string | null | undefined;
  threadAccess?: RelayThreadAccessDto | undefined;
  workspaceAccess?: RelayWorkspaceAccessDto | undefined;
  canCreateThreads?: boolean | undefined;
  ownProfile?: boolean | undefined;
  expiresAt?: string | null | undefined;
}

export interface RelayAccessGrantDto {
  deviceConnected?: boolean;
  id: string;
  ownerUserId: string;
  ownerUsername: string;
  targetUserId: string;
  targetUsername: string;
  deviceId: string;
  deviceName: string;
  scope: RelayShareScopeDto;
  threadId: string | null;
  threadTitle: string | null;
  workspaceId: string | null;
  workspaceLabel: string | null;
  workspaceScope: RelayWorkspaceScopeDto;
  workspaceIds: string[];
  label: string | null;
  threadAccess: RelayThreadAccessDto;
  workspaceAccess: RelayWorkspaceAccessDto;
  canCreateThreads: boolean;
  /** The recipient keeps their own profile on the device. Absent from older relays. */
  ownProfile?: boolean;
  createdAt: string;
  revokedAt: string | null;
  expiresAt: string | null;
  lastAccessedAt: string | null;
  lastAccessedByUsername: string | null;
  accessEvents: RelayAccessGrantEventDto[];
  /** Recipient invitation acceptance state: pending until recipient explicitly accepts. */
  acceptanceState?: 'pending' | 'accepted' | 'declined';
  acceptedAt?: string | null;
  declinedAt?: string | null;
}

export interface RelayEffectiveAccessDto {
  kind: 'owner' | 'shared';
  grantId?: string | null;
  shareId: string | null;
  scope?: 'owner' | RelayShareScopeDto;
  threadAccess: RelayThreadAccessDto;
  workspaceAccess: RelayWorkspaceAccessDto;
  workspaceId: string | null;
  workspaceScope?: RelayWorkspaceScopeDto | null;
  canCreateThreads?: boolean;
  /** True only when an org device record and policy both explicitly permit terminal routes. */
  allowTerminal?: boolean;
  /** A grant here gives this account its own profile on the device. Absent from older relays. */
  ownProfile?: boolean;
  /** Where the access comes from; `project` or `orgDevice` names the origin in `via`. Absent from older relays. */
  source?: 'owner' | 'share' | 'grant' | 'project' | 'orgDevice';
  projectId?: string | null;
  via?: RelayProjectViaDto | RelayOrgDeviceViaDto | null;
}

/** The organization an org-level device row comes from. */
export interface RelayOrgDeviceViaDto {
  orgId: string;
  orgName: string;
  kind: 'orgDevice';
  orgDeviceId: string;
}

/** A regular device reached directly through an organization (`orgDevices`). */
export interface RelayOrgDeviceDto {
  orgDeviceId: string;
  deviceId: string;
  deviceName: string;
  ownerUserId: string;
  ownerUsername: string;
  scope: 'device' | 'workspace';
  workspaceId?: string | null;
  workspaceLabel?: string | null;
  visibility: 'allMembers' | 'projects' | 'members';
  threadAccess: RelayThreadAccessDto;
  workspaceAccess: RelayWorkspaceAccessDto;
  canCreateThreads: boolean;
  allowTerminal: boolean;
  deviceConnected?: boolean;
  via: RelayOrgDeviceViaDto;
}

/** The project a device row comes from (docs/orgs-and-projects.md#project-access). */
export interface RelayProjectViaDto {
  orgId: string;
  orgName: string;
  projectId: string;
  projectName: string;
  attachmentId: string;
}

/**
 * A device the account reaches through a project (`projectDevices`). While the
 * owner's approval is pending, only the project and the role are named.
 */
export interface RelayProjectDeviceDto {
  attachmentId: string;
  role: 'viewer' | 'contributor';
  approvalPending: boolean;
  via: RelayProjectViaDto;
  deviceId?: string;
  deviceName?: string;
  ownerUserId?: string;
  ownerUsername?: string;
  scope?: 'device' | 'workspace';
  workspaceId?: string | null;
  workspaceLabel?: string | null;
  threadAccess?: RelayThreadAccessDto;
  workspaceAccess?: RelayWorkspaceAccessDto;
  canCreateThreads?: boolean;
  deviceConnected?: boolean;
}

export interface RelaySessionDto {
  authenticated: boolean;
  sessionExpiresAt?: number;
  renewAfter?: number;
  user: RelayUserDto | null;
  registrationEnabled: boolean;
  registrationSettings?: RelayRegistrationSettingsDto;
}

export interface RelayLoginResultDto {
  token?: string;
  challengeRequired?: boolean;
  authenticator?: boolean;
  passkey?: boolean;
  session: RelaySessionDto;
}

export interface RelayRegisterResultDto {
  token?: string;
  session?: RelaySessionDto;
  pendingApproval?: boolean;
  request?: RelayPendingRegistrationDto;
}

export interface RelayCreateDeviceResultDto {
  device: RelayDeviceDto;
  token: string;
}

export interface RelayPortalSummaryDto {
  user: RelayUserDto;
  devices: RelayDeviceDto[];
  sharedWithMe: RelaySessionShareDto[];
  sharedByMe: RelaySessionShareDto[];
  sharedDevicesWithMe?: RelayAccessGrantDto[];
  sharedThreadsWithMe?: RelayAccessGrantDto[];
  grantsByMe?: RelayAccessGrantDto[];
  /** Devices reached through projects; listed there, not as shared. Absent from older relays. */
  projectDevices?: RelayProjectDeviceDto[];
  /** Regular devices reached directly through organizations; absent from older relays. */
  orgDevices?: RelayOrgDeviceDto[];
}

export interface RelayAdminSummaryDto {
  users: RelayAdminUserDto[];
  devices: RelayAdminDeviceDto[];
  shares: RelaySessionShareDto[];
  grants?: RelayAccessGrantDto[];
  pendingRegistrations: RelayPendingRegistrationDto[];
  settings: RelayRegistrationSettingsDto;
  conversationWindowDays: number;
  registrationEnabled: boolean;
}

export type SiteInboxItemKind =
  | 'share_invite'
  | 'grant_invite'
  | 'share_confirm'
  | 'org_invite'
  | 'org_invite_approve'
  | 'org_genesis'
  | 'org_admin_invite'
  | 'sandbox_invite'
  | 'sandbox_offer'
  | 'project_approval';

export interface SiteInboxItemDto {
  id: string;
  kind: SiteInboxItemKind;
  status: string;
  actionable: boolean;
  unread: boolean;
  createdAt: string;
  updatedAt: string;
  title: string;
  summary: string;
  actorUsername: string | null;
  orgId?: string | null;
  orgName?: string | null;
  deviceId?: string | null;
  deviceName?: string | null;
  resourceLabel?: string | null;
  scope?: string | null;
  accessSummary?: string | null;
  payload: Record<string, unknown>;
}

export interface SiteInboxResponseDto {
  unreadCount: number;
  actionableCount: number;
  items: SiteInboxItemDto[];
}

export type RelaySupervisorEnvelope =
  | {
      type: 'relay.connected';
      timestamp: string;
      deviceId?: string;
    }
  | {
      type: 'relay.heartbeat';
      timestamp: string;
      deviceId?: string;
    }
  | {
      type: 'relay.request';
      timestamp: string;
      requestId: string;
      deviceId?: string;
      payload: RelayHttpRequestPayload;
    }
  | {
      type: 'relay.response';
      timestamp: string;
      requestId: string;
      deviceId?: string;
      payload: RelayHttpResponsePayload;
    }
  | {
      type: 'relay.client.connected';
      timestamp: string;
      clientId: string;
    }
  | {
      type: 'relay.client.disconnected';
      timestamp: string;
      clientId: string;
    }
  | {
      type: 'relay.client.message';
      timestamp: string;
      clientId: string;
      payload: SupervisorSocketClientEnvelope;
    }
  | {
      type: 'relay.server.message';
      timestamp: string;
      clientId: string;
      payload: SupervisorSocketServerEnvelope;
    };

export interface RelayHttpRequestPayload {
  method: string;
  path: string;
  headers: Record<string, string>;
  body: string | null;
  bodyEncoding?: 'utf8' | 'base64';
}

export interface RelayHttpResponsePayload {
  statusCode: number;
  headers: Record<string, string>;
  body: string;
  bodyEncoding?: 'utf8' | 'base64';
}

export interface AgentRuntimeStatusDto {
  state: 'starting' | 'ready' | 'degraded' | 'stopped' | 'failed';
  transport: 'stdio' | 'sdk' | 'none';
  lastStartedAt: string | null;
  lastError: string | null;
  restartCount: number;
  operationalMetrics?: {
    sessionStartFailures: number;
    resumeFailures: number;
    capabilityProbeFailures: number;
  };
}

export interface AgentSubscriptionUsageWindowDto {
  id: string;
  durationMinutes: number | null;
  label: string;
  usedPercent: number;
  resetsAt: string | null;
  group?: string;
  groupLabel?: string;
}

export interface AgentSubscriptionUsageGroupDto {
  id: string;
  label: string;
  models: string[];
}

export interface AgentSubscriptionUsageDto {
  provider: 'codex' | 'claude' | 'grok' | 'antigravity';
  authKind: 'subscription' | 'apiKey' | 'unknown';
  observedAt: string;
  stale: boolean;
  windows: AgentSubscriptionUsageWindowDto[];
  groups?: AgentSubscriptionUsageGroupDto[];
}

export interface AgentProviderCapabilitiesDto {
  sessions: {
    list: boolean;
    read: boolean;
    resume: boolean;
    importLocal: boolean;
    load?: boolean;
    close?: boolean;
    delete?: boolean;
  };
  turns: {
    start: boolean;
    streamInput: boolean;
    steer: boolean;
    interrupt: boolean;
    compact: boolean;
  };
  branching: {
    fork: boolean;
    forkAt?: boolean;
    hardRollback: boolean;
    resumeAt: boolean;
    rewindFiles: boolean;
  };
  controls: {
    planMode: boolean;
    permissionRequests: boolean;
    sandboxMode: boolean;
    performanceMode: boolean;
    goals: boolean;
    /** A model or effort changed during a turn applies from its next model call; otherwise from the next turn. */
    liveModelSwitch?: boolean;
    /** The agent can review approvals itself, unless its model says otherwise. */
    autoApproval?: boolean;
    /** A side question is answered once from the thread's context, outside it (`POST /api/threads/:id/quick-ask`, docs/quick-ask.md). */
    quickAsk?: boolean;
    /** Quick asks are kept per thread in conversations and stream (`/api/threads/:id/quick-asks`); older Supervisors lack it. */
    quickAskConversations?: boolean;
  };
  management: {
    models: boolean;
    mcpStatus: boolean;
    skills: boolean;
    hooks: boolean;
    hookTrust: boolean;
    hostConfigFiles: boolean;
    providerSettings: boolean;
  };
  usage: {
    contextWindow: boolean;
    tokenUsage: boolean;
    costUsd: boolean;
  };
}

export interface AgentBackendDto {
  provider: AgentBackendIdDto;
  displayName: string;
  description: string;
  enabled: boolean;
  isDefault: boolean;
  status: AgentRuntimeStatusDto;
  capabilities: AgentProviderCapabilitiesDto;
  managementSchema: AgentBackendManagementSchemaDto;
  installation: AgentBackendInstallationDto;
}

export interface AgentCapabilitySnapshotDto {
  provider: AgentBackendIdDto;
  agentId: string;
  availability: AcpAgentOptionMetadataDto['availability'];
  negotiated: unknown | null;
  effectiveCapabilities: AgentProviderCapabilitiesDto | null;
  toolboxItems: AgentBackendToolboxItemSchemaDto[];
}

export interface AgentBackendInstallationDto {
  packageName: string | null;
  installed: boolean;
  installedVersion: string | null;
  latestVersion: string | null;
  installCommand: string | null;
  updateCommand: string | null;
  busy: boolean;
  lastError: string | null;
}

export interface AgentBackendConfigFileSchemaDto {
  name: string;
  label: string;
  description: string;
  roles?: Array<'runtime' | 'auth' | 'mcp' | 'hooks' | 'providerSettings'>;
}

export type AgentBackendToolboxActionDto =
  | 'fast'
  | 'compact'
  | 'goal'
  | 'fork'
  | 'skills'
  | 'mcp'
  | 'hooks'
  | 'prompt'
  | 'harness'
  | 'unsupported';

export interface AgentBackendToolboxItemSchemaDto {
  action: AgentBackendToolboxActionDto;
  command: string;
  label: string;
  description?: string | null;
  panel?: 'fork' | 'skills' | 'mcp' | 'hooks' | null;
}

export interface AgentBackendHookCommandTemplateDto {
  eventName: AgentHookEventNameDto;
  command: string;
}

export interface AgentBackendManagementSchemaDto {
  hostConfigFiles: AgentBackendConfigFileSchemaDto[];
  toolboxItems: AgentBackendToolboxItemSchemaDto[];
  hookCommandTemplates: AgentBackendHookCommandTemplateDto[];
  providerConfigFormat: 'toml' | 'json' | 'none';
  mcpConfigFormat: 'codex-toml' | 'claude-json' | 'none';
  configArchives: boolean;
  buildRestart: boolean;
}

export interface ModelOptionDto {
  upstream?: { id: string; kind: 'oauth' | 'device' | 'connection' | 'group'; name?: string | null };
  id: string;
  model: string;
  displayName: string;
  description: string;
  isDefault: boolean;
  hidden: boolean;
  supportsPerformanceMode?: boolean;
  supportedReasoningEfforts: ReasoningEffortOptionDto[];
  defaultReasoningEffort: ReasoningEffortDto | null;
  /** Input modalities accepted by the model (`text`, `image`, `audio`, `pdf`); absent means unknown. */
  input?: string[];
  /** Whether the agent reviews approvals itself with this model; absent means it does not depend on the model. */
  autoApproval?: boolean;
  selectionKind?: 'model' | 'agent';
  acpAgent?: AcpAgentOptionMetadataDto | null;
}

export type AcpAgentAvailabilityDto =
  | 'ready'
  | 'base_missing'
  | 'adapter_missing'
  | 'server_unavailable';

/** How a Codex or Claude thread talks to its harness: the native protocol or the ACP adapter. */
export type HarnessProtocolDto = 'native' | 'acp';

export interface AcpAgentOptionMetadataDto {
  transport: 'native' | 'adapter' | 'custom';
  availability: AcpAgentAvailabilityDto;
  baseCommand: string;
  baseProbeCommand: string;
  serverCommand: string;
  serverProbeCommand: string;
  baseVersion: string | null;
  serverVersion: string | null;
  installCommand: string | null;
  /** Command that signs the agent in from a terminal on its device, when known. */
  signInCommand?: string | null;
  /** Last ACP check; `sign_in_required` when the agent answered ACP's auth_required. */
  connectionStatus?: 'unavailable' | 'verified' | 'sign_in_required' | 'failed' | 'unverified';
  busy: boolean;
  statusMessage: string;
  /** `native` for the native Codex/Claude entries, `acp` for every ACP agent;
      absent on runtimes from before native became the default. */
  harnessProtocol?: HarnessProtocolDto;
  /** The agent an ACP variant runs (`codex` for `acp:codex`). */
  baseAgentId?: string;
}

export interface VersionDto {
  name: string;
  version: string;
}

export interface HealthDto {
  status: 'ok';
  timestamp: string;
  activeTurnCount: number;
}

export type ProviderHostFileNameDto = string;

export interface ProviderHostFileDto {
  name: ProviderHostFileNameDto;
  path: string;
  exists: boolean;
  content: string;
}

export interface UpdateProviderHostFileInput {
  content: string;
}

export interface ProviderHostConfigArchiveFileDto {
  name: ProviderHostFileNameDto;
  exists: boolean;
}

export interface ProviderHostConfigArchiveDto {
  id: string;
  label: string;
  createdAt: string;
  updatedAt: string;
  files: Record<string, ProviderHostConfigArchiveFileDto>;
}

export interface CreateProviderHostConfigArchiveInput {
  label?: string;
}

export interface RenameProviderHostConfigArchiveInput {
  label: string;
}

export interface ApplyProviderHostConfigArchiveResultDto {
  archive: ProviderHostConfigArchiveDto;
  status: AgentRuntimeStatusDto;
}

export interface WorkspaceDto {
  id: string;
  hostId: string;
  label: string;
  absPath: string;
  isFavorite: boolean;
  createdAt: string;
  lastOpenedAt: string | null;
  /** Agents outside this workspace cannot reach its threads or files. */
  agentIsolated?: boolean;
}

export interface CreateWorkspaceFromPathInput {
  absPath: string;
  label?: string;
}

export interface CreateWorkspaceFromGitInput {
  gitUrl: string;
  label?: string;
}

export type CreateWorkspaceInput =
  | CreateWorkspaceFromPathInput
  | CreateWorkspaceFromGitInput;

export interface WorkspaceSettingsDto {
  workspaceRoot: string;
  devHome: string;
  defaultBackend: AgentBackendIdDto;
}

export interface UpdateWorkspaceSettingsInput {
  devHome: string;
  defaultBackend?: AgentBackendIdDto;
}

export interface UpdateWorkspaceInput {
  label: string;
}

export type ThreadSourceDto =
  | 'supervisor'
  | 'local_codex_import'
  | 'local_provider_import';

export interface UpdateWorkspaceFavoriteInput {
  isFavorite: boolean;
}

export interface WorkspaceTreeNodeDto {
  name: string;
  absPath: string;
  kind: 'file' | 'directory';
  hasChildren: boolean;
  isHidden: boolean;
}

export interface WorkspaceTreeDto {
  rootPath: string;
  currentPath: string;
  nodes: WorkspaceTreeNodeDto[];
}

export interface WorkspaceFileDto {
  path: string;
  absPath: string;
  kind: 'file' | 'directory';
  size: number;
  updatedAt: string;
}

export interface WriteWorkspaceFileInput {
  path: string;
  content: string;
}

export interface MoveWorkspaceFileInput {
  fromPath: string;
  toPath: string;
  overwrite?: boolean;
}

export interface DeleteWorkspaceFileInput {
  path: string;
  recursive?: boolean;
}

export interface ThreadWorkspaceTreeNodeDto {
  name: string;
  path: string;
  kind: 'file' | 'directory';
  size?: number;
  /** RFC 3339 times and permissions, for the explorer's Properties (newer devices). */
  modifiedAt?: string;
  createdAt?: string;
  accessedAt?: string;
  /** Unix permission bits such as "rw-r--r--". */
  mode?: string;
  readonly?: boolean;
  symlink?: boolean;
  hasChildren?: boolean;
  childrenLoaded?: boolean;
  truncated?: boolean;
  children?: ThreadWorkspaceTreeNodeDto[];
}

export interface ThreadWorkspaceFilePreviewDto {
  path: string;
  name: string;
  content: string;
  language: string;
  size: number;
  truncated: boolean;
  nextOffset: number;
}

export type ThreadWorkspaceUploadResultDto =
  | {
      kind: 'file';
      file: {
        path: string;
        name: string;
        size: number;
      };
    }
  | {
      kind: 'archive';
      archiveName: string;
      extractedCount: number;
      paths: string[];
    };

/** `auto`: the agent's own reviewer answers approvals (docs/auto-approval.md). */
export type ApprovalMode = 'yolo' | 'guarded' | 'auto';
export type ReasoningEffortDto =
  | 'none'
  | 'minimal'
  | 'low'
  | 'medium'
  | 'high'
  | 'xhigh'
  | 'max'
  | 'ultra'
  | (string & {}); // ACP values are opaque, including the provider-default empty value.
export type CollaborationModeDto = 'default' | 'plan';
export type SandboxModeDto =
  | 'read-only'
  | 'workspace-write'
  | 'danger-full-access';

export interface ReasoningEffortOptionDto {
  reasoningEffort: ReasoningEffortDto;
  description: string;
}

export type ThreadStatusDto =
  | 'recovering'
  | 'idle'
  | 'running'
  | 'interrupted'
  | 'failed'
  | 'not_loaded'
  | 'system_error';

export type ContextInspectionKindDto = 'used' | 'free' | 'buffer' | 'deferred';
export type ContextInspectionPrecisionDto = 'reported' | 'estimated';

export interface ContextInspectionCategoryDto {
  id: string;
  label?: string | null;
  kind: ContextInspectionKindDto;
  tokens: number;
  precision?: ContextInspectionPrecisionDto | null;
  /** How many request items the category holds, where the collector counts them. */
  count?: number | null;
}

export interface ContextInspectionGroupItemDto {
  name: string;
  tokens: number;
  path?: string | null;
  source?: string | null;
  loaded?: boolean | null;
}

export interface ContextInspectionGroupDto {
  id: string;
  label?: string | null;
  items: ContextInspectionGroupItemDto[];
}

/** What a thread's context window holds, by category. Deferred categories are
    outside the window and never part of `usedTokens`. */
export interface ContextInspectionSnapshotDto {
  provider: 'codex' | 'claude' | 'deepseek';
  model?: string | null;
  source: 'claudeSummary' | 'claudeFull' | 'codexTrace' | 'dshProjection';
  precision: ContextInspectionPrecisionDto;
  usedTokens: number;
  windowTokens: number;
  updatedAt: string;
  stale?: boolean | null;
  /** Local category estimates can differ from native occupancy. */
  compositionTokens?: number | null;
  attributionDeltaTokens?: number | null;
  asOfSeq?: number | null;
  route?: { provider: string; model: string } | null;
  autoCompactThreshold?: number | null;
  autoCompactEnabled?: boolean | null;
  categories: ContextInspectionCategoryDto[];
  groups?: ContextInspectionGroupDto[] | null;
  turnId?: string | null;
  requestId?: string | null;
}

/** One model request of a thread: what it read and wrote, how long the model
    and the tools before it took, and what the context consisted of when context
    inspection described it. */
export interface ThreadContextStepDto {
  seq: number;
  turnId: string;
  /** The turn's place in the thread, from 1; null once the turn is gone. */
  turn: number | null;
  /** The request's place in its turn, from 1. */
  step: number;
  at: string;
  model?: string | null;
  /** Everything the request read, cached part included. */
  inputTokens: number;
  cachedInputTokens: number;
  cacheWriteInputTokens: number;
  outputTokens: number;
  reasoningOutputTokens: number;
  /** Since the step before (or the turn's start): the model's time, and the
      tools and waits that came first. */
  modelMs: number;
  toolMs: number;
  usedTokens?: number | null;
  windowTokens?: number | null;
  source?: ContextInspectionSnapshotDto['source'] | null;
  /** Category id to tokens; absent when nothing described this request. */
  categories?: Record<string, number> | null;
  counts?: Record<string, number> | null;
}

/** The thread's own totals over the turns that ran in it. */
export interface ThreadContextTotalsDto {
  usageTurns: number;
  inputTokens: number;
  cachedInputTokens: number;
  cacheWriteInputTokens: number;
  outputTokens: number;
  reasoningOutputTokens: number;
  modelTimeMs: number;
  wallTimeMs: number;
  outputTimeMs: number;
  timedOutputTokens: number;
}

export interface ThreadContextStepsDto {
  steps: ThreadContextStepDto[];
  turnCount: number;
  totals: ThreadContextTotalsDto;
}

export type ContextInspectionDetailDto = 'summary' | 'full';

export interface ThreadContextInspectionDto {
  enabled: boolean;
  supported: boolean;
  availability: 'available' | 'disabled' | 'unavailable';
  snapshot: ContextInspectionSnapshotDto | null;
  reason?: string | null;
}

export interface ContextInspectionSettingsDto {
  enabled: boolean;
}

export interface ThreadContextUsageDto {
  availability: 'available' | 'unavailable';
  remainingPercent: number | null;
  tokensInContextWindow: number | null;
  modelContextWindow: number | null;
  updatedAt: string | null;
  /** Present while detailed context analysis is on and a request was analyzed. */
  details?: ContextInspectionSnapshotDto | null;
}

export interface ThreadDto {
  id: string;
  workspaceId: string;
  provider: AgentBackendIdDto;
  agentId?: string | null;
  /** `native` or `acp` for an agent with a native runtime (Codex, Claude), pinned at
      creation; absent for ACP-only agents and on older runtimes. */
  harnessProtocol?: HarnessProtocolDto;
  providerSessionId: string | null;
  source: ThreadSourceDto;
  title: string;
  model: string | null;
  reasoningEffort: ReasoningEffortDto | null;
  fastMode?: boolean;
  collaborationMode: CollaborationModeDto;
  approvalMode: ApprovalMode;
  sandboxMode?: SandboxModeDto | null;
  status: ThreadStatusDto;
  summaryText: string | null;
  lastError: string | null;
  activeTurnId: string | null;
  isLoaded: boolean;
  isPinned: boolean;
  createdAt: string;
  updatedAt: string;
  lastTurnStartedAt: string | null;
  lastTurnCompletedAt: string | null;
  contextUsage?: ThreadContextUsageDto;
  /** Immediate creator. Absent when a person started this thread. */
  parentThreadId?: string | null;
  /** Top-level ancestor; every thread in one delegation chain shares it. */
  rootThreadId?: string | null;
  /** 0 for a root, parent + 1 otherwise. */
  lineageDepth?: number;
  /** Agent threads beneath this root. Only present on roots in list responses. */
  descendantCount?: number | null;
  /** Address unique among the open threads of one lineage, e.g. `reviewer`. */
  agentName?: string | null;
  /** Role template the thread started from. */
  agentRole?: string | null;
  /** Isolated git worktree the thread runs in instead of the workspace root. */
  worktreePath?: string | null;
  /** Set once the delegate was closed; it then holds no slot and no name. */
  closedAt?: string | null;
  /** Thread that started this one with `thread create --detach`; audit only, not a parent. */
  createdByThreadId?: string | null;
  /** The person whose own profile (sign-ins, git identity, keys) the thread runs with; absent for the owner's. */
  profileUserId?: string | null;
  /** On a side chat: the thread it was forked beside. Listed under that thread, never on its own. */
  sideOfThreadId?: string | null;
  /** How many side chats this thread has; absent when none. */
  sideChatCount?: number | null;
  /** Set in lists while the thread waits for an approval or an answer. */
  pendingRequest?: ThreadPendingRequestDto | null;
}

/** A thread's turns (all time), the time they ran in all and since `since`, and its latest prompt. */
export interface ThreadActivityDto {
  threadId: string;
  turns: number;
  activeMs: number;
  totalMs: number;
  /** The window's running time hour by hour, oldest first; absent when none. */
  hourlyMs?: number[];
  /** Whitespace collapsed, at most 240 characters. */
  lastPrompt?: string;
  /** Tokens of every turn, summed. */
  tokenUsage?: ThreadTurnTokenBreakdownDto;
  /** The API price of those tokens in USD, by kind. */
  priceEstimate?: Pick<ThreadTurnPriceEstimateDto, 'currency' | 'inputUsd' | 'cachedInputUsd' | 'cacheWriteInputUsd' | 'outputUsd' | 'totalUsd'>;
  /** Some turns used a model without a known price; the price leaves them out. */
  pricePartial?: boolean;
}

/** `GET /api/thread-activity?hours=N`, owner only; threads without turns are absent. */
export interface ThreadActivityResponseDto {
  since: string;
  hours: number;
  threads: ThreadActivityDto[];
}

export interface ThreadPeerWorkDto {
  taskTurnId: string;
  messages: Array<{
    id: string;
    fromThreadId?: string | null;
    fromDeviceId?: string | null;
    name?: string | null;
    kind: 'question' | 'result';
    subject?: string | null;
    text?: string | null;
    createdAt?: string | null;
  }>;
}

export type ThreadItemKindDto =
  | 'harnessSwitch'
  | 'userMessage'
  | 'agentMessage'
  | 'artifact'
  | 'image'
  | 'plan'
  | 'contextCompaction'
  | 'reasoning'
  | 'commandExecution'
  | 'webSearch'
  | 'fileRead'
  | 'fileChange'
  | 'hook'
  | 'agentToolCall'
  | 'skillToolCall'
  | 'toolCall'
  | 'generic'
  | 'imageView'
  | 'other';

/** Who sent a prompt when it was not the device owner, as the device recorded it. */
export interface MessageSenderDto {
  /** The sender's relay account ID. */
  userId: string;
  /** The account name the owner shared with, when the device knows it. */
  name?: string | null;
}

export interface ThreadHistoryItemDto {
  /** An answer the timeline places among a turn's items (`kind: 'answeredRequest'`); never sent by a device. */
  answeredRequest?: ThreadAnsweredRequestDto;
  afterTurnId?: string | null;
  autoReview?: AutoReviewDto | null;
  harnessSwitch?: { fromAgentId?: string; fromModel?: string; fromHarnessProtocol?: HarnessProtocolDto; agentId?: string; model?: string; harnessProtocol?: HarnessProtocolDto; turns: number };
  /** Set when storage cleanup removed this command's output or this edit's diff. */
  outputPrunedAt?: string | null;
  outputPrunedBytes?: number | null;
  /** Set when storage cleanup shortened or removed this command's text. */
  textPruned?: 'truncated' | 'removed' | null;
  polishedReply?: PolishedReplyDto | null;
  peerWork?: ThreadPeerWorkDto | null;
  /** Set on prompts that someone other than the device owner sent. */
  sender?: MessageSenderDto | null;
  id: string;
  createdAt?: string | null;
  kind: ThreadItemKindDto;
  text: string;
  previewText?: string;
  detailText?: string | null;
  hasDeferredDetail?: boolean | null;
  sequence?: number | null;
  transcriptOrder?: number | null;
  sourceTurnId?: string | null;
  origin?: string | null;
  /** Set on what a native sub-agent did: the tool call that started it. */
  parentToolCallId?: string | null;
  /** A harness notice's level (`origin: 'sessionNotice'`). */
  severity?: 'info' | 'warning' | 'error' | null;
  taskStatus?: string | null;
  taskId?: string | null;
  waitingStartedAt?: string | null;
  awakenedAt?: string | null;
  backgroundTaskCount?: number | null;
  responsePhase?: 'commentary' | 'final' | null;
  status?: string | null;
  assetPath?: string | null;
  changedFiles?: number | null;
  addedLines?: number | null;
  removedLines?: number | null;
  hookEventName?: string | null;
  hookEventLabel?: string | null;
  hookHandlerType?: string | null;
  hookScope?: string | null;
  hookSource?: string | null;
  hookSourcePath?: string | null;
  hookStatusMessage?: string | null;
  hookOutputEntries?: Array<{
    kind: string;
    text: string;
  }> | null;
  artifact?: ThreadArtifactDto | null;
}

export interface PolishedReplyDto {
  text: string;
  preset: string;
  language: string;
  model: string;
  sourceHash: string;
  createdAt: string;
}

export interface ThreadHistoryItemDetailDto {
  id: string;
  kind: ThreadHistoryItemDto['kind'];
  title: string;
  text: string;
}

export interface ThreadArtifactDto {
  id: string;
  pluginId: string;
  type: string;
  title: string;
  summaryText?: string | null;
  payload: unknown;
  assets?: Array<{
    id: string;
    mediaType: string;
    url: string;
    name?: string | null;
  }> | null;
  sourceTurnId?: string | null;
  sourceItemId?: string | null;
  createdAt: string;
}

export interface PluginArtifactTypeDto {
  type: string;
  title: string;
  fileExtensions?: string[];
}

export interface PluginThreadPanelDto {
  id: string;
  label: string;
  kind?: 'artifact' | 'terminal' | string;
  artifactTypes: string[];
}

export interface PluginModelHintDto {
  id: string;
  text: string;
}

export interface PluginMcpServerDto {
  id: string;
  name: string;
  command: string;
  args?: string[];
  env?: Record<string, string>;
}

export interface PluginInstallDto {
  source: string;
  ref?: string | null;
  commit?: string;
  installedAt?: string;
  updatedAt?: string;
}

/** `status` output of an installed plugin, rendered read-only in its settings. */
export interface PluginStatusItemDto {
  label: string;
  status: 'ok' | 'needs_reauth' | 'transient' | 'notConfigured' | string;
  statusText?: string;
  detail?: string;
}
export interface PluginStatusDto {
  summary?: string;
  sections?: { title: string; items: PluginStatusItemDto[] }[];
}
export interface PluginRunDto {
  id: string;
  action: string;
  trigger: string;
  state: 'completed' | 'failed' | string;
  startedAt: string;
  completedAt?: string;
  error?: string | null;
}

export interface PluginWebPanelDto {
  id: string;
  label: string;
  /** One of the Web's panel icons (`code`); others show a generic one. */
  icon: string;
}

export type PluginServiceState = 'notInstalled' | 'installing' | 'stopped' | 'running' | 'error';

export interface PluginServiceDto {
  state: PluginServiceState;
  error?: string | null;
  version?: string;
  installed?: boolean;
}

export interface PluginCapabilitiesDto {
  actions?: string[];
  artifactTypes: PluginArtifactTypeDto[];
  timelineRenderers: string[];
  threadPanels: PluginThreadPanelDto[];
  modelHints?: PluginModelHintDto[];
  mcpServers?: PluginMcpServerDto[];
  /** Installed plugins: what Pockymoe hands the process (see docs/external-plugins.md). */
  permissions?: string[];
  /** Installed plugins: where the code came from. */
  install?: PluginInstallDto | null;
  actionDetails?: { name: string; description?: string; timeoutSeconds?: number }[];
  /** A plugin's local web pages, shown in a thread's dock (docs/builtin-plugins.md#web-panels). */
  webPanels?: PluginWebPanelDto[];
  /** Built-in plugins: device-scope actions (owner only). */
  deviceActions?: string[];
  /** A plugin that runs a local service: its install and run state. */
  service?: PluginServiceDto;
  schedules?: { action: string; everySeconds: number }[];
  frontend?: {
    entry?: string;
    style?: string;
  };
  backend?: {
    entry?: string;
  };
}

export interface PluginManifestDto {
  id: string;
  name: string;
  version: string;
  description: string;
  remoteCodex: string;
  capabilities: PluginCapabilitiesDto;
}

export interface PluginDto extends PluginManifestDto {
  enabled: boolean;
  source?: 'builtin' | 'imported' | 'external' | null;
  available?: boolean;
  unavailableReasonCode?: 'unsupported_platform' | string | null;
  unavailableReason?: string | null;
  /** Whether a conversation that follows the device has it on (absent from older Supervisors). */
  defaultEnabled?: boolean;
}

export interface UpdatePluginInput {
  enabled?: boolean;
  /** Whether conversations that follow the device have the plugin on. */
  defaultEnabled?: boolean;
}

export interface ImportPluginInput {
  manifest?: unknown;
  manifestJson?: string;
  manifestUrl?: string;
  enabled?: boolean;
}

export interface ThreadTurnTokenBreakdownDto {
  totalTokens: number;
  inputTokens: number;
  cachedInputTokens: number;
  cacheWriteInputTokens?: number;
  /** One-hour subset of cacheWriteInputTokens. */
  cacheWriteOneHourInputTokens?: number;
  outputTokens: number;
  reasoningOutputTokens: number;
}

export interface ThreadTurnTokenUsageDto {
  total: ThreadTurnTokenBreakdownDto;
  last: ThreadTurnTokenBreakdownDto;
  modelContextWindow: number | null;
  /** The models the turn's own agent called, in order; consecutive calls to
      one model form a run, so a switch mid-turn shows as a second run. */
  models?: { model: string; calls: number }[];
  generationSpeed?: {
    outputTokens: number;
    /** Output tokens generated by sub-agents billed to this turn, excluded from parent speed. */
    subagentOutputTokens?: number;
    llmTimeMs: number;
    averageTokensPerSecond: number | null;
    recentTokensPerSecond: number | null;
    windowSeconds: number;
    active: boolean;
    state: 'llm' | 'tool';
    measurement: 'usageIntervals';
    outputTimeMs?: number;
    averageOutputTokensPerSecond?: number | null;
    latestOutputTokensPerSecond?: number | null;
    latestOutputTimeMs?: number;
    latestOutputMeasuredAt?: string | null;
    /** How the split below was measured. Snapshots older than
        `parentStreamedRequests` are shown as combined speed only. */
    splitMethod?: 'streamedRequests' | 'parentStreamedRequests';
    /** Whether the harness reported per-request usage or only a whole-turn total. */
    usageScope?: 'request' | 'turn' | null;
    /** Model requests that produced output in the turn, streamed or not. */
    llmRequests?: number;
    /** Per model request that visibly streamed: the average wait for its first
        output, including queueing, prefill and thinking that does not stream. */
    firstTokenMs?: number | null;
    firstTokenRequests?: number;
    /** Requests whose reply arrived in one piece, left out of the split. */
    burstRequests?: number;
    /** Uncached input prefilled before the first output, and the cached rest. */
    prefillTokens?: number;
    prefillCachedTokens?: number;
    prefillTokensPerSecond?: number | null;
    /** Each request's own answer tokens (reasoning left out), over the time its
        answer streamed. */
    decodeTokens?: number;
    decodeMs?: number;
    decodeTokensPerSecond?: number | null;
    updatedAt: string;
  } | null;
}

export type ThreadTurnPricingTierDto = 'standard' | 'fast';

export interface ThreadTurnPriceEstimateDto {
  pricingModelKey: string;
  pricingTierKey: ThreadTurnPricingTierDto;
  currency: 'USD';
  inputUsd: number;
  cachedInputUsd: number;
  cacheWriteInputUsd?: number;
  outputUsd: number;
  totalUsd: number;
}

export type TurnStatusDto = 'completed' | 'interrupted' | 'failed' | 'inProgress' | 'recovering';

export interface ThreadTurnDto {
  /** What people answered to the agent's requests in this turn, oldest first. */
  answeredRequests?: ThreadAnsweredRequestDto[];
  provider?: string | null;
  agentId?: string | null;
  id: string;
  startedAt: string | null;
  completedAt?: string | null;
  status: TurnStatusDto;
  error: string | null;
  model?: string | null;
  reasoningEffort?: ReasoningEffortDto | null;
  reasoningEffortAvailable?: boolean | null;
  tokenUsage?: ThreadTurnTokenUsageDto | null;
  priceEstimate?: ThreadTurnPriceEstimateDto | null;
  hasDeferredItems?: boolean | null;
  deferredItemCount?: number | null;
  /** Earlier non-user items omitted when loaded with `?tail=N`; loadable on demand. */
  earlierItemCount?: number | null;
  items: ThreadHistoryItemDto[];
}

export interface ThreadActionQuestionOptionDto {
  label: string;
  description: string;
}

export interface ThreadActionQuestionDto {
  id: string;
  header: string;
  question: string;
  multiSelect?: boolean;
  isOther: boolean;
  isSecret: boolean;
  /** A tool's form can leave this one open. */
  optional?: boolean;
  options: ThreadActionQuestionOptionDto[] | null;
}

export interface ThreadActionRequestDto {
  id: string;
  kind: 'requestUserInput' | 'permissionRequest' | 'planDecision';
  title: string;
  description: string | null;
  turnId: string | null;
  itemId: string | null;
  createdAt: string;
  questions: ThreadActionQuestionDto[];
  /** A refusal can carry words for the agent. Absent on older devices. */
  acceptsMessage?: boolean;
  operation?: ThreadRequestOperationDto | null;
}

/** What a running thread waits for a person about, in one line for lists: the
    first request of `count`. Older devices send no `id` or `subject`. */
export interface ThreadPendingRequestDto {
  count: number;
  kind: ThreadActionRequestDto['kind'];
  createdAt: string;
  id?: string | null;
  operation?: ThreadRequestOperationDto | null;
  subject?: string | null;
  /** `subject` is not all of it: decide in the thread. */
  truncated?: boolean;
}

/** What a request asks to do, where its source says so. */
export type ThreadRequestOperationDto = 'command' | 'edit' | 'read' | 'network' | 'plan' | 'tool';

export interface ThreadRequestAnswerDto {
  question: string;
  answers: string[];
  /** The answer was a secret: only that there was one is kept. */
  secret?: boolean;
}

/** What a person answered to an approval or a question, kept with its turn. */
export interface ThreadAnsweredRequestDto {
  id: string;
  /** The timeline item the request was about. */
  itemId?: string | null;
  kind: ThreadActionRequestDto['kind'];
  operation?: ThreadRequestOperationDto | null;
  /** `dismissed`: questions left unanswered. */
  outcome: 'allowed' | 'denied' | 'answered' | 'dismissed';
  /** The command, file, tool or question that was decided on. */
  subject: string;
  /** The option that was chosen, in the harness's words. */
  option?: string | null;
  /** The words that went with a refusal. */
  message?: string | null;
  answers?: ThreadRequestAnswerDto[];
  createdAt: string;
  /** Set when someone other than the device owner answered. */
  sender?: MessageSenderDto | null;
}

export interface ThreadActivityNoteDto {
  id: string;
  kind: 'fastMode' | 'goal' | 'forkCreated' | 'forkSource';
  createdAt: string;
  text?: string;
  anchorTurnId?: string | null;
  linkedThreadId?: string;
  linkedThreadTitle?: string | null;
  turnIndex?: number | null;
}

export type AgentSkillScopeDto = 'user' | 'repo' | 'system' | 'admin';

export interface AgentSkillInterfaceDto {
  displayName?: string;
  shortDescription?: string;
  brandColor?: string;
  defaultPrompt?: string;
}

export interface AgentSkillDto {
  name: string;
  description: string;
  shortDescription?: string;
  interface?: AgentSkillInterfaceDto;
  path: string;
  scope: AgentSkillScopeDto;
  enabled: boolean;
}

export interface AgentSkillErrorDto {
  path: string;
  message: string;
}

export interface ThreadSkillsDto {
  cwd: string;
  skills: AgentSkillDto[];
  errors: AgentSkillErrorDto[];
}

export type AgentMcpAuthStatusDto =
  | 'unsupported'
  | 'notLoggedIn'
  | 'bearerToken'
  | 'oAuth';

export interface AgentMcpToolDto {
  name: string;
  title: string | null;
  description: string | null;
}

/** A server's live state, when the harness reports it (native Claude). */
export type AgentMcpServerStatusDto =
  | 'connected'
  | 'failed'
  | 'needsAuth'
  | 'pending'
  | 'disabled';

export interface AgentMcpServerDto {
  name: string;
  authStatus: AgentMcpAuthStatusDto;
  status?: AgentMcpServerStatusDto;
  error?: string | null;
  tools: AgentMcpToolDto[];
  /** Null when the harness does not count them. */
  resourceCount: number | null;
  resourceTemplateCount: number | null;
}

export interface ThreadMcpServersDto {
  servers: AgentMcpServerDto[];
}

export type AgentHookEventNameDto =
  | 'preToolUse'
  | 'permissionRequest'
  | 'postToolUse'
  | 'preCompact'
  | 'postCompact'
  | 'sessionStart'
  | 'userPromptSubmit'
  | 'stop';

export type AgentHookHandlerTypeDto = 'command' | 'prompt' | 'agent';
export type AgentHookSourceDto =
  | 'system'
  | 'user'
  | 'project'
  | 'mdm'
  | 'sessionFlags'
  | 'plugin'
  | 'cloudRequirements'
  | 'legacyManagedConfigFile'
  | 'legacyManagedConfigMdm'
  | 'unknown';
export type AgentHookTrustStatusDto =
  | 'managed'
  | 'untrusted'
  | 'trusted'
  | 'modified';

export interface AgentHookDto {
  key: string;
  eventName: AgentHookEventNameDto;
  handlerType: AgentHookHandlerTypeDto;
  matcher: string | null;
  command: string | null;
  timeoutSec: number;
  statusMessage: string | null;
  sourcePath: string;
  source: AgentHookSourceDto;
  pluginId: string | null;
  displayOrder: number;
  enabled: boolean;
  isManaged: boolean;
  currentHash: string;
  trustStatus: AgentHookTrustStatusDto;
}

export interface AgentHookErrorDto {
  path: string;
  message: string;
}

export interface ThreadHooksDto {
  cwd: string;
  hooks: AgentHookDto[];
  warnings: string[];
  errors: AgentHookErrorDto[];
  globalHooksPath: string;
  projectHooksPath: string;
}

export interface CreateThreadHookInput {
  scope: 'global' | 'project';
  eventName: AgentHookEventNameDto;
  matcher?: string | null;
  command: string;
  timeoutSec?: number | null;
  statusMessage?: string | null;
}

export interface ThreadHookTargetInput {
  scope: 'global' | 'project';
  eventName: AgentHookEventNameDto;
  matcher?: string | null;
  command: string;
  timeoutSec?: number | null;
  statusMessage?: string | null;
}

export interface UpdateThreadHookInput extends CreateThreadHookInput {
  target: ThreadHookTargetInput;
}

export interface TrustThreadHookInput {
  key: string;
  currentHash: string;
}

export interface UntrustThreadHookInput {
  key: string;
}

export type ThreadGoalStatusDto =
  | 'active'
  | 'paused'
  | 'budgetLimited'
  | 'complete'
  | 'terminated';

export interface ThreadGoalDto {
  threadId: string;
  localGoalId?: string | null;
  objective: string;
  status: ThreadGoalStatusDto;
  tokenBudget: number | null;
  tokensUsed: number;
  timeUsedSeconds: number;
  createdAt: string;
  updatedAt: string;
  completedAt?: string | null;
}

export interface UpdateThreadGoalInput {
  objective?: string | null;
  status?: ThreadGoalStatusDto | null;
  tokenBudget?: number | null;
}

export interface ThreadLivePlanDto {
  turnId: string;
  explanation: string | null;
  plan: Array<{ step: string; status: string }>;
  updatedAt: string;
}

export interface ThreadPendingSteerDto {
  id: string;
  clientRequestId: string | null;
  turnId: string;
  prompt: string;
  /** `paused` waits for the person: the task before it did not finish. */
  delivery: 'steer' | 'continuation' | 'paused';
  createdAt: string;
  /** Set when someone other than the device owner sent it. */
  sender?: MessageSenderDto | null;
  /** Why a paused message waits. */
  pausedReason?: 'stopped' | 'failed' | 'limit' | 'interrupted' | null;
}

/** The latest turn ended because the account's allowance ran out. */
export interface ThreadUsageLimitDto {
  turnId: string;
  at: string;
  /** When it comes back, if the harness or the account says. */
  resetsAt: string | null;
  /** Continue the task once it is back. */
  resume: boolean;
}

/** A `thread wait --wake` (`kind: "threads"`) or `inbox wait --wake` (`kind: "mail"`)
    registration that has not fired yet. Older Supervisors omit `kind`; a mail wake
    repeats its local senders in `members` for clients that predate it. */
export interface ThreadPendingWakeDto {
  id: string;
  createdAt: string | null;
  members: Array<{ threadId: string; name: string | null; status: string | null }>;
  kind?: string;
  mail?: {
    /** Empty: mail from anyone. */
    from: Array<{ threadId: string; name: string | null; status: string | null }>;
    kinds: string[];
    inReplyTo?: string | null;
  } | null;
}

export interface ThreadSubagentDto {
  id: string;
  name: string | null;
  status: string;
  startedAt: string | null;
  completedAt: string | null;
  parentToolCallId: string | null;
  isBackground?: boolean;
}

export interface NativeSubagentDto extends ThreadSubagentDto {
  provider: 'codex' | 'claude' | string;
  nativeSessionId: string | null;
  model: string | null;
  prompt: string | null;
  updatedAt: string | null;
  latestActivity: string | null;
  tokenUsage: ThreadTurnTokenUsageDto | null;
  priceEstimate: ThreadTurnPriceEstimateDto | null;
  activityCount: number;
  detailsAvailable: boolean;
}

export interface NativeSubagentDetailDto {
  historyMode?: 'lazy-v1';
  agent: NativeSubagentDto;
  items: ThreadHistoryItemDto[];
  hasEarlierItems: boolean;
}

export interface ThreadLiveItemsDto {
  turnId: string;
  items: ThreadHistoryItemDto[];
  updatedAt: string;
}

export interface ThreadDetailDto {
  harnessSwitches?: ThreadHistoryItemDto[];
  thread: ThreadDto;
  workspace: WorkspaceDto;
  workspacePathStatus: 'present' | 'missing';
  turns: ThreadTurnDto[];
  totalTurnCount?: number;
  pendingRequests: ThreadActionRequestDto[];
  pendingSteers: ThreadPendingSteerDto[];
  activeSubagents?: ThreadSubagentDto[];
  /** Delegate wakes this thread registered; absent from older devices. */
  pendingWakes?: ThreadPendingWakeDto[];
  usageLimit?: ThreadUsageLimitDto | null;
  activityNotes?: ThreadActivityNoteDto[];
  goal?: ThreadGoalDto | null;
  goalHistory?: ThreadGoalDto[];
  livePlan?: ThreadLivePlanDto | null;
  liveItems?: ThreadLiveItemsDto | null;
}

export function prependEarlierThreadTurns(
  existing: ThreadDetailDto['turns'],
  earlier: ThreadDetailDto['turns'],
) {
  const existingIds = new Set(existing.map((turn) => turn.id));
  return [...earlier.filter((turn) => !existingIds.has(turn.id)), ...existing];
}

/**
 * Puts turns loaded from anywhere in a conversation (a jump, a search hit, a
 * gap) where they belong among the loaded ones. `added` is in order; a turn
 * goes before the one that follows it there, else by its start time. Loaded
 * turns are kept as they are.
 */
export function insertThreadTurns(
  existing: ThreadDetailDto['turns'],
  added: ThreadDetailDto['turns'],
) {
  const known = new Set(existing.map((turn) => turn.id));
  if (added.every((turn) => known.has(turn.id))) return existing;
  const result = [...existing];
  let following: string | null = null;
  for (const turn of [...added].reverse()) {
    if (!known.has(turn.id)) {
      known.add(turn.id);
      const at = Date.parse(turn.startedAt ?? '');
      const next = following;
      const index = next !== null
        ? result.findIndex((candidate) => candidate.id === next)
        : Number.isFinite(at)
          ? result.findIndex((candidate) => Date.parse(candidate.startedAt ?? '') > at)
          : 0;
      if (index < 0) result.push(turn);
      else result.splice(index, 0, turn);
    }
    following = turn.id;
  }
  return result;
}

export function mergeLatestThreadTurns(
  existing: ThreadDetailDto['turns'],
  latest: ThreadDetailDto['turns'],
  activeTurnId: string | null = null,
) {
  const seenLatestIds = new Set<string>();
  const uniqueLatest = latest.reduceRight<ThreadDetailDto['turns']>(
    (turns, turn) => {
      if (!seenLatestIds.has(turn.id)) {
        seenLatestIds.add(turn.id);
        turns.unshift(turn);
      }
      return turns;
    },
    [],
  );
  const latestById = new Map(uniqueLatest.map((turn) => [turn.id, turn]));
  const latestReplacements = uniqueLatest.filter((turn) =>
    turn.items.some((item) => item.kind === 'userMessage'),
  );
  const replacedExistingIds = new Set<string>();
  const seenExistingIds = new Set<string>();
  const uniqueExisting = existing.reduceRight<ThreadDetailDto['turns']>(
    (turns, turn) => {
      if (!seenExistingIds.has(turn.id)) {
        seenExistingIds.add(turn.id);
        turns.unshift(turn);
      }
      return turns;
    },
    [],
  );

  for (const turn of uniqueExisting) {
    if (latestById.has(turn.id)) {
      replacedExistingIds.add(turn.id);
      continue;
    }
    if (turn.status !== 'inProgress') {
      continue;
    }
    const existingPrompt = turn.items
      .find((item) => item.kind === 'userMessage')
      ?.text.trim();
    const existingStartedAt = turn.startedAt
      ? Date.parse(turn.startedAt)
      : Number.NaN;
    if (!existingPrompt || !Number.isFinite(existingStartedAt)) {
      continue;
    }
    const materializedReplacement = latestReplacements.find((replacement) => {
      const replacementPrompt = replacement.items
        .find((item) => item.kind === 'userMessage')
        ?.text.trim();
      const replacementStartedAt = replacement.startedAt
        ? Date.parse(replacement.startedAt)
        : Number.NaN;
      return (
        replacementPrompt === existingPrompt &&
        Number.isFinite(replacementStartedAt) &&
        Math.abs(replacementStartedAt - existingStartedAt) <= 15_000
      );
    });
    if (materializedReplacement) {
      replacedExistingIds.add(turn.id);
    }
  }

  const olderTurns = uniqueExisting.filter(
    (turn) => !latestById.has(turn.id) && !replacedExistingIds.has(turn.id),
  );
  const ordered = [...olderTurns, ...uniqueLatest];
  if (!activeTurnId) {
    return ordered;
  }

  const activeTurn = ordered.find((turn) => turn.id === activeTurnId);
  return activeTurn
    ? [...ordered.filter((turn) => turn.id !== activeTurnId), activeTurn]
    : ordered;
}

export interface ThreadExportTurnOptionDto {
  turnId: string;
  turnNumber: number;
  startedAt: string | null;
  status: ThreadTurnDto['status'];
  userPromptPreview: string;
}

export interface ThreadExportTurnOptionsDto {
  turns: ThreadExportTurnOptionDto[];
  totalTurnCount: number;
}

/** `GET /api/threads/{id}/summary?view=glance`: what a thread list says beyond the row. */
export interface ThreadGlanceDto {
  model: string | null;
  reasoningEffort: string | null;
  /** The branch checked out where the thread works. */
  branch?: string;
  /** The end of the newest answer. */
  answer?: string;
  /** The file changes of the newest turn that has any. */
  changes?: { changedFiles: number; addedLines: number; removedLines: number };
}

/** One user message of a turn, by its first words (`export-turns?view=outline`). */
export interface ThreadOutlinePromptDto {
  /** Null from a device that names only the turn. */
  itemId: string | null;
  text: string;
  createdAt: string | null;
  origin?: string | null;
}

/** A turn of a conversation's outline: what was asked in it, loaded or not. */
export interface ThreadOutlineTurnDto {
  turnId: string;
  turnNumber: number;
  startedAt: string | null;
  status: ThreadTurnDto['status'];
  prompts: ThreadOutlinePromptDto[];
}

export interface ThreadTurnOutlineDto {
  turns: ThreadOutlineTurnDto[];
  totalTurnCount: number;
}

export type ThreadExportPdfModeDto = 'latest' | 'selected';
export type ThreadExportPdfProfileDto = 'review' | 'technical';
export type ThreadExportFormatDto = 'html';

export interface ExportThreadTranscriptInput {
  format?: ThreadExportFormatDto;
  mode: ThreadExportPdfModeDto;
  limit?: number;
  turnIds?: string[];
  profile?: ThreadExportPdfProfileDto;
  options?: {
    includeTokenAndPrice?: boolean;
    includeCommandOutput?: boolean;
    includeAbsolutePaths?: boolean;
  };
}

export interface ThreadForkTurnOptionDto {
  turnId: string;
  turnIndex: number;
  startedAt: string | null;
  status: ThreadTurnDto['status'];
}

export interface ForkThreadInput {
  mode: 'latest' | 'turn';
  turnId?: string;
}

/** `POST /api/threads/:id/side-chats`; every field defaults to the parent's harness and model. */
export interface SideChatInput {
  agentId?: string;
  model?: string;
  reasoningEffort?: string;
  /** A quick ask turned into the side chat: its exchanges, oldest first, become its first turns. */
  quickAsks?: QuickExchange[];
}

/** One side question and its answer (docs/quick-ask.md). */
export interface QuickExchange {
  question: string;
  answer: string;
}

/** `POST /api/threads/:id/quick-ask`: earlier exchanges of the aside are replayed after the thread's context. */
export interface QuickAskInput {
  question: string;
  history?: QuickExchange[];
}

/** What answered a quick ask and what it cost (docs/quick-ask.md), shown in each answer's footer. */
export interface QuickAskMetaDto {
  /** The harness: `claude`, `codex`, `deepseek`, `acp:claude`, ... */
  harness?: string | null;
  model?: string | null;
  effort?: string | null;
  /** The saved upstream connection that served the model; none is the harness's own account. */
  upstream?: string | null;
  method?: string | null;
  usage?: { requests: number; inputTokens: number; cachedInputTokens: number; cacheWriteInputTokens: number; outputTokens: number } | null;
  refusedTools: number;
  parentRunning: boolean;
  seconds?: number | null;
  readySeconds?: number | null;
  firstTextSeconds?: number | null;
}

export type QuickAskStatusDto = 'answering' | 'answered' | 'failed' | 'stopped';
export type QuickAskPhaseDto = 'starting' | 'thinking' | 'writing';

/** One question and its answer in a quick ask conversation. */
export interface QuickAskExchangeDto {
  id: string;
  conversationId: string;
  seq: number;
  /** What the person typed. */
  text: string;
  /** The passage asked about (a `PromptQuote`), for display. */
  quote?: unknown;
  /** The question as sent: the quote and the text. */
  question: string;
  /** The answer so far while answering, then the whole answer. */
  answer: string;
  status: QuickAskStatusDto;
  /** While answering. */
  phase?: QuickAskPhaseDto;
  /** While answering: the last `thread.quickAsk.delta` sequence included in `answer`. */
  streamSeq?: number;
  error?: string;
  /** `model`, `timeout`, `stopped`, `interrupted`, `unsupported`, `start`, `harness_exited`, `no_request`, `other`. */
  errorClass?: string;
  meta: QuickAskMetaDto;
  createdAt: string;
  finishedAt?: string;
}

export interface QuickAskConversationDto {
  id: string;
  title: string | null;
  createdAt: string;
  updatedAt: string;
  exchanges: QuickAskExchangeDto[];
}

/** `GET /api/threads/:id/quick-asks`: the owner's quick ask conversations beside the thread, oldest first. */
export interface QuickAskListDto {
  conversations: QuickAskConversationDto[];
}

/** A question for `POST /api/threads/:id/quick-asks/:conversation/ask`. */
export interface QuickAskQuestionInput {
  text: string;
  question?: string;
  quote?: unknown;
}

export interface QuickAskResultDto {
  answer: string;
  /** How the harness was asked: `claude-fork-no-persistence`, `codex-thread-sample`, `dsh-fork`. */
  method: string;
  agentId?: string | null;
  model?: string | null;
  parentRunning: boolean;
  /** Tool calls the model tried and was refused. */
  refusedTools: number;
  seconds: number;
  usage: { requests: number; inputTokens: number; cachedInputTokens: number; cacheWriteInputTokens: number; outputTokens: number };
}

export interface SideChatCreatedDto {
  thread: ThreadDto;
  /** `fork`: the harness forked its own session; `handoff`: the saved conversation, as text. */
  context: 'fork' | 'handoff';
  /** The parent's turns it knows: those finished when it was asked. */
  turns: number;
}

export interface ThreadForkResultDto {
  thread: ThreadDetailDto;
  sourceThreadId: string;
  sourceTurnId: string | null;
  sourceTurnIndex: number | null;
}

export type ShellStatusDto =
  | 'not_created'
  | 'creating'
  | 'running'
  | 'attached'
  | 'detached'
  | 'exited'
  | 'not_found'
  | 'workspace_missing';

export interface ShellDiagnosticsDto {
  /** Total raw bytes read by the Supervisor from the PTY master since spawn. */
  ptyBytesRead: number;
  /** Total non-empty UTF-8 output chunks published by the Supervisor. */
  ptyChunksRead: number;
  /** Current replay buffer size in bytes (capped at 256 KiB). */
  replayBytes: number;
  /** Whether older output has been trimmed from the replay buffer. */
  replayTrimmed: boolean;
  /** Total output chunks skipped across lagged WebSocket viewers before resync. */
  laggedChunks: number;
}

export interface ShellSessionDto {
  id: string;
  threadId: string;
  workspaceId: string;
  label: string | null;
  tmuxSessionName: string;
  backend: 'pty' | 'tmux' | string;
  cwd: string;
  status: Exclude<ShellStatusDto, 'not_created' | 'workspace_missing'>;
  attachedViewerId: string | null;
  createdAt: string;
  updatedAt: string;
  lastActivityAt: string | null;
  cols?: number;
  rows?: number;
  /** A command, not the prompt, owns the terminal; null when the device cannot tell. */
  commandRunning?: boolean | null;
  /** The harness a sign-in terminal signs in; its `threadId` is then empty. */
  signIn?: string | null;
  /** Per-terminal PTY vs replay byte/chunk counters reported by the Supervisor. */
  diagnostics?: ShellDiagnosticsDto;
}

export interface ThreadShellStateDto {
  threadId: string;
  workspaceId: string;
  workspacePathStatus: 'present' | 'missing';
  state: ShellStatusDto;
  shell: ShellSessionDto | null;
  shells: ShellSessionDto[];
  activeShellId: string | null;
}

export interface ShellCreateInput {
  cols?: number;
  rows?: number;
  label?: string;
}

export interface UpdateShellInput {
  label?: string | null;
}

export interface ShellAttachInput {
  cols: number;
  rows: number;
}

export interface ShellDetachInput {
  viewerId: string;
}

export interface ShellInputInput {
  viewerId: string;
  data: string;
}

export interface ShellResizeInput {
  viewerId: string;
  cols: number;
  rows: number;
}

export interface CreateThreadInput {
  workspaceId: string;
  title?: string;
  provider?: AgentBackendIdDto;
  agentId?: string;
  model: string;
  reasoningEffort?: ReasoningEffortDto | null;
  approvalMode: ApprovalMode;
}

export interface UpdateThreadSettingsInput {
  model?: string;
  reasoningEffort?: ReasoningEffortDto | null;
  fastMode?: boolean;
  collaborationMode?: CollaborationModeDto;
  sandboxMode?: SandboxModeDto | null;
  /** Without it the Supervisor derives the approval mode from `sandboxMode`. */
  approvalMode?: ApprovalMode;
}

/** What an agent's automatic review said about one operation. */
export interface AutoReviewDto {
  /** `unchecked`: the review ended without a verdict. */
  status: 'approved' | 'denied' | 'unchecked';
  reason?: string;
  /** The agent's own word for it. */
  risk?: string;
  /** The request to answer to allow it after all; only with `allow`. */
  requestId?: string;
  /** For the Supervisor. */
  allow?: unknown;
}

export interface UpdateThreadInput {
  title: string;
}

export interface ImportThreadInput {
  sessionId: string;
  provider?: AgentBackendIdDto;
  agentId?: string | null;
}

export interface ImportThreadCandidateDto {
  provider: AgentBackendIdDto;
  agentId: string | null;
  sessionId: string;
  cwd: string;
  title: string;
  preview: string | null;
  createdAt: string | null;
  updatedAt: string | null;
  historyStatus: 'unknown';
}

export interface SendThreadPromptInput {
  prompt: string;
  clientRequestId?: string;
  model?: string;
  reasoningEffort?: ReasoningEffortDto | null;
  collaborationMode?: CollaborationModeDto;
  sandboxMode?: SandboxModeDto | null;
}

export type PromptAttachmentKindDto = 'photo' | 'file';

export interface PromptAttachmentManifestEntryDto {
  clientId: string;
  kind: PromptAttachmentKindDto;
  originalName: string;
  placeholder: string;
}

export interface InterruptTurnInput {
  turnId?: string;
}

export interface ResumeThreadInput {
  model?: string;
  sandboxMode?: SandboxModeDto | null;
}

export interface ThreadActionRequestAnswerDto {
  answers: string[];
}

/**
 * The reply to a pending request: the chosen answers, or a bare allow/deny for
 * a request that offers no choices (the Supervisor then picks the source's own
 * first allow or reject option, or declines a question).
 */
export type RespondThreadActionRequestInput =
  | { answers: Record<string, ThreadActionRequestAnswerDto>; allow?: undefined }
  /** `message` goes with a refusal: the agent reads it as the person's next message. */
  | { allow: boolean; answers?: undefined; message?: string };

export interface ThreadEventPayloadMap {
  'thread.harness.ready': { turnId: string; instanceId: string };
  'thread.collaboration.updated': { turnId: string; collaborationMode: CollaborationModeDto };
  'thread.context.delivered': { providerSessionId: string };
  'runtime.usage.updated': { turnId: string; usage: unknown };
  'runtime.timing.updated': { turnId: string }; // device-internal model-time signals for the turn speed tracker; never persisted or sent to clients
  'runtime.subscription.updated': { provider: string }; // a harness reported fresher allowance; re-read subscription usage
  'device.ports.changed': { reason: string };
  'thread.updated': {
    deliveryId?: string;
    pendingSteers?: ThreadDetailDto['pendingSteers'];
    status?: ThreadStatusDto | string | null;
    title?: string | null;
    reason?: string;
    /** The agent no longer reviews approvals itself, so the thread asks first. */
    autoApprovalUnavailable?: boolean;
    turnId?: string;
    model?: string | null;
    reasoningEffort?: ReasoningEffortDto | string | null;
    fastMode?: boolean;
    collaborationMode?: CollaborationModeDto | string | null;
    sandboxMode?: SandboxModeDto | string | null;
  };
  'thread.context.updated': {
    contextUsage: ThreadContextUsageDto;
  };
  'thread.subagents.updated': {
    turnId: string;
    activeSubagents: ThreadSubagentDto[];
  };
  'thread.goal.updated': {
    turnId?: string | null;
    goal: ThreadGoalDto | null;
    goalHistory: ThreadGoalDto[];
  };
  'thread.goal.cleared': {
    goalHistory: ThreadGoalDto[];
  };
  'thread.turn.token.updated': {
    turnId: string;
    tokenUsage: ThreadTurnTokenUsageDto;
    priceEstimate: ThreadTurnPriceEstimateDto | null;
    model?: string | null;
    reasoningEffort?: ReasoningEffortDto | null;
    reasoningEffortAvailable?: boolean | null;
  };
  'thread.turn.started': {
    turnId: string;
  };
  'thread.item.started': {
    turnId: string;
    item: ThreadHistoryItemDto;
  };
  'thread.item.completed': {
    turnId: string;
    item: ThreadHistoryItemDto;
  };
  'thread.plan.updated': {
    turnId: string;
    explanation: string | null;
    plan: ThreadLivePlanDto['plan'];
  };
  'thread.request.created': {
    request: ThreadActionRequestDto;
  };
  'thread.request.resolved': {
    requestId: string;
  };
  'thread.output.delta': {
    turnId: string;
    itemId: string;
    sequence: number;
    delta: string;
    text?: string;
    createdAt?: string | null;
  };
  'thread.turn.completed': {
    turnId: string;
    status: ThreadTurnDto['status'];
    error: string | null;
  };
  'thread.persistence.failed': { message: string };
  'thread.quickAsk.updated': {
    /** The owner's quick asks beside the thread changed (docs/quick-ask.md). `exchange` carries one exchange; other reasons mean read the list again. */
    reason: 'exchange' | 'conversation' | 'removed' | 'cleared';
    conversationId?: string | null;
    exchange?: QuickAskExchangeDto;
  };
  'thread.quickAsk.delta': {
    /** A piece of an answer being written, in `seq` order per exchange. */
    conversationId: string;
    exchangeId: string;
    seq: number;
    delta: string;
  };
  'thread.turn.failed': {
    turnId: string;
    error: string | null;
    willRetry?: boolean;
  };
}

export type ThreadEventEnvelope = {
  [Type in keyof ThreadEventPayloadMap]: {
    type: Type;
    threadId: string;
    timestamp: string;
    payload: ThreadEventPayloadMap[Type];
  };
}[keyof ThreadEventPayloadMap];

export interface ShellEventPayloadMap {
  'shell.connected': {
    viewerId: string;
    /** The folder the terminal is in; null or missing where the device cannot tell. */
    cwd?: string | null;
    diagnostics?: ShellDiagnosticsDto;
  };
  'shell.status': {
    threadId: string;
    state: ShellStatusDto;
    viewerId?: string;
  };
  'shell.output': {
    data: string;
    replace?: boolean;
    /** Recorded output a viewer gets on attaching, written after a reset. */
    replay?: boolean;
    cursorX?: number;
    cursorY?: number;
    paneHeight?: number;
    cwdBaseName?: string;
    envPrefix?: string;
    isCommandRunning?: boolean;
    /** The terminal's folder, sent when it changed. */
    cwd?: string;
    ptyBytesRead?: number;
    ptyChunksRead?: number;
    replayBytes?: number;
    replayTrimmed?: boolean;
    laggedChunks?: number;
  };
  'shell.detached': {
    threadId: string;
    state: Extract<ShellStatusDto, 'detached'>;
    viewerId: string;
    reason?: string;
  };
  'shell.exited': {
    threadId: string;
    state: Extract<ShellStatusDto, 'exited' | 'not_found'>;
  };
  'shell.error': {
    code: string;
    message: string;
  };
}

export type ShellEventEnvelope = {
  [Type in keyof ShellEventPayloadMap]: {
    type: Type;
    shellId: string;
    timestamp: string;
    payload: ShellEventPayloadMap[Type];
  };
}[keyof ShellEventPayloadMap];

export interface SupervisorConnectedEnvelope {
  type: 'supervisor.connected';
  timestamp: string;
}

export interface SupervisorPongEnvelope {
  type: 'supervisor.pong';
  timestamp: string;
  payload: {
    requestTimestamp: string | null;
  };
}

export type SupervisorSocketServerEnvelope =
  | SupervisorConnectedEnvelope
  | SupervisorPongEnvelope
  | ThreadEventEnvelope
  | ShellEventEnvelope;

export type SupervisorSocketClientEnvelope =
  | {
      type: 'supervisor.ping';
      timestamp: string;
    }
  | {
      type: 'shell.attach';
      shellId: string;
      cols: number;
      rows: number;
    }
  | {
      type: 'shell.detach';
      shellId: string;
      viewerId: string;
    }
  | {
      type: 'shell.input';
      shellId: string;
      viewerId: string;
      data: string;
    }
  | {
      type: 'shell.resize';
      shellId: string;
      viewerId: string;
      cols: number;
      rows: number;
    }
  | {
      type: 'shell.clear';
      shellId: string;
      viewerId: string;
    };


/** Text can arrive as a shorter summary; operation lifecycle must still advance. */
export function mergeThreadHistoryItem(
  current: ThreadHistoryItemDto | undefined,
  incoming: ThreadHistoryItemDto,
): ThreadHistoryItemDto {
  if (!current || current.kind !== incoming.kind) return incoming;
  const terminal = (status: string | null | undefined) =>
    ['completed', 'failed', 'interrupted', 'cancelled', 'canceled'].includes(status?.toLowerCase() ?? '');
  const richer = (previous: string | null | undefined, next: string | null | undefined) =>
    (previous?.length ?? 0) > (next?.length ?? 0) ? previous : next ?? previous;
  return {
    ...current,
    ...incoming,
    text: richer(current.text, incoming.text) ?? '',
    ...(current.detailText != null || incoming.detailText != null
      ? { detailText: richer(current.detailText, incoming.detailText) ?? '' } : {}),
    ...(current.previewText != null || incoming.previewText != null
      ? { previewText: richer(current.previewText, incoming.previewText) ?? '' } : {}),
    ...(current.status != null || incoming.status != null
      ? { status: terminal(current.status) && !terminal(incoming.status)
        ? current.status : incoming.status ?? current.status } : {}),
    ...(current.sequence != null || incoming.sequence != null
      ? { sequence: incoming.sequence ?? current.sequence } : {}),
  };
}
export type { DeviceMetricsDto, MemoryMetricsDto, GpuMetricsDto, PowerReadingDto, TemperatureReadingDto } from './deviceMetrics';
export type {
  HarnessBusyReason,
  HarnessLoadReason,
  HarnessProcessDto,
  HarnessProcessesDto,
  HarnessProcessRole,
  HarnessResourceSettingsDto,
  LoadedThreadDto,
  ProcessMemoryMetric,
  ReleaseThreadInput,
  ReleaseThreadResultDto,
  ThreadViewMessage,
} from './harnessResources';

export type {
  CommandTextCleanup,
  StorageCleanupDto,
  StorageJobDto,
  StorageOverviewDto,
  StorageScanDto,
  StorageSettingsDto,
  StorageThreadDto,
} from './storage';

export type { AutomationTrigger, AutomationCondition, AutomationCommandSpec, AutomationAction, AutomationDefinition, AutomationDto, AutomationRunDto, DeviceAutomationDto, DeviceAutomationListDto, AutomationBatchItemStatus, AutomationBatchItemResultDto, AutomationBatchResultDto, AutomationRunNowDto, AutomationPreviewDto } from "./automation";

/** The relay's `share_invitation_pending` refusal: shared access its recipient
    has not accepted yet
    (docs/account-key-trust.md#invitation-acceptance--site-inbox). */
export interface RelayPendingShareDto {
  kind: 'share' | 'grant';
  id: string;
  scope: 'thread' | 'workspace' | 'device';
  ownerUsername: string | null;
  deviceId: string;
  deviceName: string | null;
  threadId: string | null;
  threadTitle: string | null;
  workspaceId: string | null;
  workspaceLabel: string | null;
  label: string | null;
  threadAccess: RelayThreadAccessDto;
  workspaceAccess: RelayWorkspaceAccessDto;
}
