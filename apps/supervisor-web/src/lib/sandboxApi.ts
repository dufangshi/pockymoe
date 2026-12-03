// Org sandboxes (docs/sandboxes.md): the relay's routes, and the provisioner's
// routes reached through the ordinary encrypted device API. Every record these
// return is verified by the browser (sandboxActions.ts) before it is signed
// over; these calls only move JSON. No route here carries a device token.
import { translate, type TranslationKey } from '@pockymoe/thread-ui/i18n';
import { ApiError, deviceRequest, request } from './api';
import { orgErrorText } from './orgApi';
import type { OrgRevocation, ProvisionerDelegation, Roster, SandboxRecord, MembershipCertificate } from './orgProtocol';

/** `providerState` on the relay: `creating` until the provisioner reports, then its last `relay.sandbox-state`. */
export type SandboxProviderState = 'creating' | 'stopped' | 'starting' | 'running' | 'stopping' | 'error' | 'closed' | 'deleted';
export type SandboxSignIn = 'signedIn' | 'needed' | 'unknown';
export type GitCredentialKind = 'githubCli' | 'ssh' | 'credentialHelper' | 'savedToken';
/** The sandbox heartbeat's coarse summary: kinds and counts, no names (docs/sandboxes.md#device-tokens). */
export interface SandboxStatus {
  enrolled: boolean;
  harnesses: { id: string; signIn: SandboxSignIn }[];
  git: { identity: boolean; credentials: GitCredentialKind[]; repositories: number };
}
export interface SandboxView {
  id: string; orgId: string; name: string; provider: 'dokploy' | 'manual';
  deviceId: string; deviceName: string | null; online: boolean;
  provisionerDeviceId: string | null; provisionerOnline: boolean;
  assignee: { userId: string; username: string } | null;
  assigneeAccountKeyId: string | null;
  recordRevision: number;
  record: SandboxRecord | null;
  history: SandboxRecord[];
  handOffsFrozen: boolean;
  revocation: OrgRevocation | null;
  providerState: SandboxProviderState | string;
  providerError: string | null;
  operation: string | null;
  status: SandboxStatus | null;
  enrolled: boolean;
  tokenPending: boolean;
  createdByUserId: string | null; createdAt: string; updatedAt: string; deletedAt: string | null;
}
export interface OrgProvisioner {
  deviceId: string; deviceName: string | null; ownerUserId: string; ownerUsername: string | null;
  connectionLabel: string; createdAt: number; online: boolean; delegation: ProvisionerDelegation;
}
export interface SandboxAuditItem { id: number; event: string; actorUserId: string | null; actorUsername: string | null; subject: string | null; detail: Record<string, unknown> | null; at: string }

/** What the provisioner says about one of its sandboxes (`SandboxResourceDto` inside `resource`). */
export interface ProvisionedSandbox {
  sandboxId: string; orgId: string; resourceId: string;
  record: SandboxRecord | null; verified: boolean; history: SandboxRecord[]; handOffsFrozen: boolean;
  closed: boolean; closedAt: number | null; pendingAction: string | null; volumesDeleted: boolean;
  /** Whose repositories the last reassignment kept (`userId` null if no held revision names them); null after a fresh start. */
  workspaceInheritedFrom?: { userId: string | null; accountKeyId: string } | null;
  resource: {
    state: string; image: string; size?: string; limits: { cpu: number; memoryBytes: number; pids: number; nofile: number };
    volumes?: { state?: string; work?: string }; enrollmentPending: boolean; lastError?: string | null;
  } | null;
}
export interface ProvisionerState {
  provisioner: { orgId: string; deviceId: string; connectionId: string; connectionLabel: string; provisionerHash: string; active: boolean } | null;
  sandboxes: ProvisionedSandbox[];
}

const json = (method: string, body?: unknown): RequestInit => ({ method, ...(body === undefined ? {} : { body: JSON.stringify(body) }) });
const id = encodeURIComponent;
const relay = <T>(path: string, init?: RequestInit) => request<T>(`relay/${path}`, init);

export const sandboxApi = {
  list: (orgId: string) => relay<{ sandboxes: SandboxView[]; provisioner: OrgProvisioner | null }>(`orgs/${id(orgId)}/sandboxes`),
  get: (sandboxId: string) => relay<{ sandbox: SandboxView; audit: SandboxAuditItem[] }>(`sandboxes/${id(sandboxId)}`),
  create: (orgId: string, body: { id: string; name: string; assigneeUserId: string; provider: 'dokploy' }) =>
    relay<{ sandbox: SandboxView; deviceId: string }>(`orgs/${id(orgId)}/sandboxes`, json('POST', body)),
  putRecord: (sandboxId: string, record: SandboxRecord) =>
    relay<{ sandbox: SandboxView; update: 'advanced' | 'unchanged'; reassigned: boolean }>(`sandboxes/${id(sandboxId)}/record`, json('PUT', { record })),
  redeliverToken: (sandboxId: string) => relay<{ deliveryId: string; provisionerDeviceId: string }>(`sandboxes/${id(sandboxId)}/device-token`, json('POST', {})),
  remove: (sandboxId: string, revocation: OrgRevocation) => relay<{ id: string; deletedAt: string }>(`sandboxes/${id(sandboxId)}`, json('DELETE', { revocation })),
  designate: (orgId: string, delegation: ProvisionerDelegation) => relay<{ provisioner: OrgProvisioner }>(`orgs/${id(orgId)}/provisioner`, json('PUT', { delegation })),
  undesignate: (orgId: string, revocation: OrgRevocation) => relay<{ ok: true }>(`orgs/${id(orgId)}/provisioner`, json('DELETE', { revocation })),
};

/**
 * The provisioner's routes. They go through `deviceRequest`, the encrypted and
 * signed device channel; the relay sees only method and path.
 */
const p = (sandboxId: string, rest = '') => `api/transport/sandboxes/${id(sandboxId)}${rest}`;
export const provisionerApi = {
  list: (deviceId: string) => deviceRequest<ProvisionerState>(deviceId, 'api/transport/sandboxes', { cache: 'no-store' }),
  create: (deviceId: string, body: { record: SandboxRecord; history?: SandboxRecord[]; rosters: Roster[]; relayUrl: string; webOrigin?: string; name?: string }) =>
    deviceRequest<{ sandbox: unknown; awaitingToken: boolean }>(deviceId, 'api/transport/sandboxes', json('POST', body)),
  lifecycle: (deviceId: string, sandboxId: string, action: 'start' | 'stop' | 'rebuild') =>
    deviceRequest<{ sandbox: unknown }>(deviceId, p(sandboxId, `/${action}`), json('POST', {})),
  putRecord: (deviceId: string, sandboxId: string, body: { record: SandboxRecord; rosters?: Roster[]; memberships?: MembershipCertificate[] }) =>
    deviceRequest<{ sandbox: unknown; update: 'advanced' | 'unchanged'; reassigning: boolean }>(deviceId, p(sandboxId, '/record'), json('PUT', body)),
  remove: (deviceId: string, sandboxId: string, body: { revocation?: OrgRevocation; deleteVolumes?: boolean }) =>
    deviceRequest<unknown>(deviceId, p(sandboxId), json('DELETE', body)),
  enrollment: (deviceId: string, sandboxId: string) => deviceRequest<{ deviceId: string; enrollSecret: string }>(deviceId, p(sandboxId, '/enrollment'), { cache: 'no-store' }),
  enrolled: (deviceId: string, sandboxId: string) => deviceRequest<{ sandbox: unknown }>(deviceId, p(sandboxId, '/enrolled'), json('POST', {})),
  /** Owner only: this device provisions for the org, through one of its Dokploy connections. */
  designate: (deviceId: string, body: { delegation: ProvisionerDelegation; rosters: Roster[]; connectionId: string }) =>
    deviceRequest<{ provisioner: unknown }>(deviceId, 'api/transport/sandbox-provisioner', json('PUT', body)),
  undesignate: (deviceId: string) => deviceRequest<unknown>(deviceId, 'api/transport/sandbox-provisioner', json('DELETE')),
};

/** Tells sandbox views (org page, device page, setup notices) to load again. */
export const SANDBOXES_CHANGED = 'pockymoe-sandboxes-changed';
export const announceSandboxesChanged = () => { if (typeof window !== 'undefined') window.dispatchEvent(new Event(SANDBOXES_CHANGED)); };

const KNOWN = new Set(['name_taken', 'assignee_unconfirmed', 'provisioner_required', 'reauthentication_required', 'signer_not_caller',
  'sandbox_device_mismatch', 'provisioner_mismatch', 'attachment_exists', 'sandbox_assignee_not_member', 'sandbox_record_stale',
  'sandbox_record_conflict', 'sandbox_handoffs_frozen', 'sandbox_handoff_invalid', 'sandbox_history_full', 'org_revoked',
  'sandbox_unassigned', 'device_update_required', 'device_in_other_org', 'provisioner_stale', 'revocation_mismatch',
  'sandbox_not_found', 'provisioner_inactive', 'sandbox_awaiting_token', 'sandbox_provider_error', 'sandbox_forbidden',
  'enrollment_missing', 'connection_not_found', 'connection_not_for_sandboxes', 'provisioner_in_use', 'sandbox_device',
  'sandbox_exists', 'sandbox_revocation_required', 'no_provisioner', 'provisioner_untrusted', 'provisioner_offline',
  'not_assignee', 'handoff_target_unknown', 'encryption_required', 'ssh_key_exists', 'ssh_key_passphrase', 'enrollment_failed', 'sandbox_offline', 'account_missing', 'sandbox_image_not_allowed', 'rate_limited', 'sandbox_image_not_in_record', 'sandbox_container']);

export const errorCodeOf = (error: unknown) => error instanceof ApiError ? error.payload.code : (error as { code?: string } | null)?.code;

/** A reader-facing reason for a failed sandbox request; org codes fall back to the org wording. */
export function sandboxErrorText(error: unknown) {
  const code = errorCodeOf(error);
  if (code && KNOWN.has(code)) {
    // The provider's own (redacted) message says what Dokploy refused.
    if (code === 'sandbox_provider_error' && error instanceof ApiError && error.payload.message) return translate('sandboxes.error.sandbox_provider_error_detail', { message: error.payload.message });
    return translate(`sandboxes.error.${code}` as TranslationKey);
  }
  return orgErrorText(error);
}
