// The relay's org routes (docs/orgs-and-projects.md#the-relay). Every record
// they return is verified by the browser (orgActions.ts) before it is shown as
// trusted or signed over; these calls only move JSON.
import { translate, type TranslationKey } from '@pockymoe/thread-ui/i18n';
import { ApiError, request } from './api';
import type { MembershipCertificate, OrgDeviceAccess, OrgDeviceMemberOverride, OrgDevicePolicyRecord, OrgDeviceRecord, OrgDeviceVisibility, OrgRevocation, ProjectChannel, Roster, RosterPin } from './orgProtocol';

export type OrgStateName = 'awaitingGenesis' | 'active' | 'frozen' | 'closed' | 'disabled';
export interface OrgSummary {
  id: string; name: string; role: 'admin' | 'member' | null; state: OrgStateName; awaitingGenesis: boolean;
  rosterRevision: number; rosterHash: string | null; frozenAtRevision: number | null; closedAt: string | null;
  disabledAt: string | null; requireSafetyCode: boolean; createdAt: string;
  /** Before the genesis: the relay operator named me its first admin. */
  namedFirstAdmin?: boolean; memberCount?: number; projectCount?: number; deviceCount?: number;
}
export interface InvitationAdmin { userId: string; username: string | null; label: string; accountKeyId: string; accountPublicKey: string }
export interface MyInvitation {
  id: string; orgId: string; orgName: string; role: 'admin' | 'member'; status: 'sent' | 'accepted';
  invitedByUsername: string | null; expiresAt: string; requireSafetyCode: boolean; admins: InvitationAdmin[]; rosterPin: RosterPin;
}
export interface OrgMember {
  userId: string; username: string; role: 'admin' | 'member';
  /** Admins only: the key an admin confirmed, the vault's key now and its public key. */
  accountKeyId?: string | null; currentAccountKeyId?: string | null; accountPublicKey?: string | null; joinedAt?: string;
}
export interface OrgInvitation {
  id: string; login: string; role: 'admin' | 'member'; projects: { projectId: string; role: string }[];
  status: 'sent' | 'accepted' | 'approved' | 'declined' | 'cancelled' | 'expired';
  createdAt: string; acceptedAt: string | null; approvedAt: string | null; verifiedAt: string | null; inviteeVerifiedAt: string | null;
  expiresAt: string; invitedByUsername: string | null; userId: string | null; username: string | null;
}
export interface OrgAdminInvitation {
  id: string; orgId: string; targetUserId: string; targetUsername?: string | null;
  invitedByUserId?: string | null; invitedByUsername?: string | null;
  rosterRevision: number; rosterHash: string; status: 'pending' | 'accepted' | 'declined' | 'cancelled' | 'expired';
  createdAt: string; expiresAt: string; respondedAt?: string | null;
}
export interface OrgProject {
  id: string; name: string; myRole: 'viewer' | 'contributor' | null; createdAt?: string; closedAt?: string | null; memberCount?: number;
  /** Distinct devices with a live attachment, as the project's device list shows them to me (admins and the project's members; not for closed projects). */
  deviceCount?: number;
}
export interface ProjectMember {
  userId: string; username: string; role: 'viewer' | 'contributor';
  accountKeyId?: string | null; certificate?: MembershipCertificate | null; addedAt?: string; removedAt?: string | null;
  /** Left the org; the certificate still counts on devices until an admin revokes it. */
  revocationPending?: boolean;
  /** The certificate's signer still counts (an admin of its revision and of the head). */
  signerCurrent?: boolean;
}
export interface OrgStateRecord {
  orgId: string; state: OrgStateName; frozenAtRevision: number | null; rosters: Roster[]; forks: Roster[];
  revocations: OrgRevocation[]; memberships: MembershipCertificate[]; approvals?: unknown[];
  /** Admin-signed channels between projects: all of them for an admin, those of my projects for a member. */
  channels?: ProjectChannel[];
  /** Org sandboxes (docs/sandboxes.md#frames): tombstones of provisioner delegations. */
  provisionerRevocations?: OrgRevocation[];
}
export type ChannelStatus = 'live' | 'revoked' | 'closed';
/**
 * A channel as `GET /relay/orgs/{orgId}/channels` lists it: admins get every
 * channel with its record; a member gets the live ones of their projects,
 * without records (docs/orgs-and-projects.md#channels-on-the-relay).
 */
export interface OrgChannel {
  channelId: string; projectA: string; projectAName: string | null; projectB: string; projectBName: string | null;
  direction: ProjectChannel['direction']; createdAt: number; status: ChannelStatus; record?: ProjectChannel;
}
export interface AuditItem { id: number; event: string; actorUserId: string | null; actorUsername: string | null; subject: string | null; detail: Record<string, unknown> | null; at: string }

export interface OrgDevicePolicyView {
  visibility: OrgDeviceVisibility;
  projectIds: string[];
  memberUserIds: string[];
  defaultAccess: OrgDeviceAccess;
  overrides: OrgDeviceMemberOverride[];
  issuedAt: number;
  rosterRevision: number;
  signerAccountKeyId: string;
  signerCurrent: boolean;
  record?: OrgDevicePolicyRecord;
}

export interface OrgDeviceItem {
  id: string;
  orgId: string;
  deviceId: string;
  deviceName: string;
  deviceConnected: boolean;
  ownerUserId: string;
  ownerUsername: string;
  ownerAccountKeyId?: string;
  scope: 'device' | 'workspace';
  workspaceId: string | null;
  workspaceLabel: string | null;
  ceiling: OrgDeviceAccess;
  expiresAt: number | null;
  createdAt: string;
  updatedAt: string;
  revokedAt: string | null;
  status: 'live' | 'revoked' | 'expired' | 'closed' | 'disabled';
  policy: OrgDevicePolicyView | null;
  effectiveAccess: OrgDeviceAccess | null;
  record?: OrgDeviceRecord;
}

export interface OrgDeviceInstallBody {
  orgDevice: OrgDeviceRecord;
  policy?: OrgDevicePolicyRecord | null;
  rosters: Roster[];
  revocations: OrgRevocation[];
  resolveFork?: boolean;
}

export type OrgDeviceAnswer = OrgDeviceItem & { deviceInstall: OrgDeviceInstallBody };

const json = (method: string, body?: unknown): RequestInit => ({ method, ...(body === undefined ? {} : { body: JSON.stringify(body) }) });
const id = encodeURIComponent;
const relay = <T>(path: string, init?: RequestInit) => request<T>(`relay/${path}`, init);
const deviceTransport = <T>(deviceId: string, path: string, init?: RequestInit) => request<T>(`api/transport/${path}`, init, { deviceId });

export const orgApi = {
  list: () => relay<{ orgs: OrgSummary[]; invitations: MyInvitation[] }>('orgs'),
  org: (orgId: string) => relay<OrgSummary>(`orgs/${id(orgId)}`),
  updateOrg: (orgId: string, body: { name?: string; requireSafetyCode?: boolean }) => relay<OrgSummary>(`orgs/${id(orgId)}`, json('PATCH', body)),
  state: (orgId: string) => relay<OrgStateRecord>(`orgs/${id(orgId)}/state`),
  submitRoster: (orgId: string, roster: Roster) => relay<{ org: OrgSummary; unchanged: boolean; rosterPin: RosterPin }>(`orgs/${id(orgId)}/rosters`, json('POST', { roster })),
  declineGenesis: (orgId: string) => relay<{ ok: true; status: 'declined' }>(`orgs/${id(orgId)}/genesis/decline`, json('POST')),
  adminInvitations: (orgId: string) => relay<{ adminInvitations: OrgAdminInvitation[] }>(`orgs/${id(orgId)}/admin-invitations`),
  createAdminInvitation: (orgId: string, targetUserId: string, roster: Roster) => relay<OrgAdminInvitation>(`orgs/${id(orgId)}/admin-invitations`, json('POST', { targetUserId, roster })),
  acceptAdminInvitation: (orgId: string, invitationId: string) => relay<{ id: string; status: 'accepted'; org: OrgSummary; rosterPin: RosterPin; rosters: Roster[] }>(`orgs/${id(orgId)}/admin-invitations/${id(invitationId)}/accept`, json('POST')),
  declineAdminInvitation: (orgId: string, invitationId: string) => relay<{ id: string; status: 'declined' }>(`orgs/${id(orgId)}/admin-invitations/${id(invitationId)}/decline`, json('POST')),
  cancelAdminInvitation: (orgId: string, invitationId: string) => relay<{ ok: true }>(`orgs/${id(orgId)}/admin-invitations/${id(invitationId)}`, json('DELETE')),
  members: (orgId: string) => relay<{ members: OrgMember[] }>(`orgs/${id(orgId)}/members`),
  removeMember: (orgId: string, userId: string, body: { roster?: Roster; revocations: OrgRevocation[] }) => relay<{ ok: true }>(`orgs/${id(orgId)}/members/${id(userId)}`, json('DELETE', body)),
  confirmMember: (orgId: string, userId: string, safetyCode: string) => relay<{ userId: string; accountKeyId: string }>(`orgs/${id(orgId)}/members/${id(userId)}/confirm`, json('POST', { safetyCode })),
  leave: (orgId: string, roster?: Roster) => relay<{ ok: true }>(`orgs/${id(orgId)}/leave`, json('POST', roster ? { roster } : {})),
  invitations: (orgId: string) => relay<{ invitations: OrgInvitation[] }>(`orgs/${id(orgId)}/invitations`),
  invite: (orgId: string, login: string, role: 'admin' | 'member') => relay<{ ok: true }>(`orgs/${id(orgId)}/invitations`, json('POST', { login, role, projects: [] })),
  cancelInvitation: (orgId: string, invitationId: string) => relay<{ ok: true }>(`orgs/${id(orgId)}/invitations/${id(invitationId)}`, json('DELETE')),
  invitationAccount: (orgId: string, invitationId: string) => relay<{ accountKeyId: string; accountPublicKey: string }>(`orgs/${id(orgId)}/invitations/${id(invitationId)}/recipient-account`),
  /** `roster` (revision n+1 adding the invitee) only for an invitation whose role is admin; the relay commits it with the approval. */
  approveInvitation: (orgId: string, invitationId: string, safetyCode: string | null, roster?: Roster) => relay<{ userId: string; role: 'admin' | 'member'; invitedRole: 'admin' | 'member'; accountKeyId: string; rosterPin?: RosterPin }>(`orgs/${id(orgId)}/invitations/${id(invitationId)}/approve`, json('POST', { ...(safetyCode ? { safetyCode } : {}), ...(roster ? { roster } : {}) })),
  myInvitations: () => relay<{ invitations: MyInvitation[] }>('invitations'),
  accept: (invitationId: string, body: { adminAccountKeyId?: string; safetyCode?: string; rosterPin: RosterPin }) => relay<{ orgId: string; rosters: Roster[]; rosterPin: RosterPin }>(`invitations/${id(invitationId)}/accept`, json('POST', body)),
  decline: (invitationId: string) => relay<{ status: 'declined' }>(`invitations/${id(invitationId)}/decline`, json('POST')),
  projects: (orgId: string) => relay<{ projects: OrgProject[] }>(`orgs/${id(orgId)}/projects`),
  createProject: (orgId: string, name: string) => relay<OrgProject>(`orgs/${id(orgId)}/projects`, json('POST', { name })),
  renameProject: (projectId: string, name: string) => relay<OrgProject>(`projects/${id(projectId)}`, json('PATCH', { name })),
  closeProject: (projectId: string, revocation: OrgRevocation) => relay<{ closed: true }>(`projects/${id(projectId)}`, json('DELETE', { revocation })),
  projectMembers: (projectId: string) => relay<{ projectId: string; name: string; members: ProjectMember[] }>(`projects/${id(projectId)}/members`),
  putProjectMember: (projectId: string, userId: string, body: { role: 'viewer' | 'contributor'; certificate: MembershipCertificate; revocation?: OrgRevocation }) => relay<{ certificate: MembershipCertificate }>(`projects/${id(projectId)}/members/${id(userId)}`, json('PUT', body)),
  removeProjectMember: (projectId: string, userId: string, revocation: OrgRevocation) => relay<{ ok: true }>(`projects/${id(projectId)}/members/${id(userId)}`, json('DELETE', { revocation })),
  revocations: (orgId: string, revocations: OrgRevocation[]) => relay<{ stored: number }>(`orgs/${id(orgId)}/revocations`, json('POST', { revocations })),
  detachAttachment: (attachmentId: string, revocation: OrgRevocation) => relay<{ id: string; revokedAt: string }>(`attachments/${id(attachmentId)}`, json('DELETE', { revocation })),
  channels: (orgId: string) => relay<{ channels: OrgChannel[] }>(`orgs/${id(orgId)}/channels`),
  openChannel: (orgId: string, channel: ProjectChannel) => relay<OrgChannel>(`orgs/${id(orgId)}/channels`, json('POST', { channel })),
  revokeChannel: (orgId: string, channelId: string, revocation: OrgRevocation) => relay<{ revoked: true }>(`orgs/${id(orgId)}/channels/${id(channelId)}`, json('DELETE', { revocation })),
  orgDevices: (orgId: string) => relay<{ devices: OrgDeviceItem[] }>(`orgs/${id(orgId)}/devices`),
  addOrgDevice: (orgId: string, body: { orgDevice: OrgDeviceRecord; policy?: OrgDevicePolicyRecord; workspaceLabel?: string }) => relay<OrgDeviceAnswer>(`orgs/${id(orgId)}/devices`, json('POST', body)),
  updateOrgDevice: (orgId: string, orgDeviceId: string, body: { orgDevice: OrgDeviceRecord; workspaceLabel?: string }) => relay<OrgDeviceAnswer>(`orgs/${id(orgId)}/devices/${id(orgDeviceId)}`, json('PATCH', body)),
  putOrgDevicePolicy: (orgId: string, orgDeviceId: string, policy: OrgDevicePolicyRecord) => relay<OrgDeviceItem>(`orgs/${id(orgId)}/devices/${id(orgDeviceId)}/policy`, json('PUT', { policy })),
  removeOrgDevice: (orgId: string, orgDeviceId: string, revocation?: OrgRevocation) => relay<{ id: string; revokedAt: string }>(`orgs/${id(orgId)}/devices/${id(orgDeviceId)}`, json('DELETE', revocation ? { revocation } : undefined)),
  installOrgDeviceOnDevice: (deviceId: string, body: OrgDeviceInstallBody) => deviceTransport<{ status: string }>(deviceId, `org-devices/${id(body.orgDevice.orgDeviceId)}`, json('PUT', body)),
  uninstallOrgDeviceOnDevice: (deviceId: string, orgDeviceId: string) => deviceTransport<unknown>(deviceId, `org-devices/${id(orgDeviceId)}`, json('DELETE')),
  audit: (orgId: string, before?: number) => relay<{ items: AuditItem[] }>(`orgs/${id(orgId)}/audit${before ? `?before=${before}` : ''}`),
};

/** Tells org views (and the account menu) to load again after a change. */
export const ORGS_CHANGED = 'pockymoe-orgs-changed';
export const announceOrgsChanged = () => window.dispatchEvent(new Event(ORGS_CHANGED));

const KNOWN = new Set(['account_key_changed', 'admin_invitation_required', 'admin_not_member', 'already_admin', 'already_member', 'genesis_declined', 'genesis_signer_mismatch', 'invitation_limit',
  'last_admin', 'member_unconfirmed', 'not_an_admin', 'org_admin_required', 'org_awaiting_genesis', 'org_closed', 'org_disabled',
  'org_fork', 'org_frozen', 'project_closed', 'project_limit', 'project_name_taken', 'recipient_account_missing', 'revocation_limit',
  'roster_changed', 'roster_pin_mismatch', 'roster_below_pin', 'safety_code_mismatch', 'safety_code_required', 'stale_certificate',
  'org_signer_not_admin', 'org_bad_signature', 'key_unverified', 'chain_invalid', 'not_admin_here', 'channel_exists', 'channel_limit',
  'channel_same_project', 'device_in_other_org', 'already_attached', 'sandbox_device', 'stale_policy']);

/** A reader-facing reason for a failed org request or check. */
export function orgErrorText(error: unknown) {
  const code = error instanceof ApiError ? error.payload.code : (error as { code?: string } | null)?.code;
  if (code && KNOWN.has(code)) return translate(`orgs.error.${code}` as TranslationKey);
  if (error instanceof ApiError) return error.payload.message || translate('orgs.error.failed');
  return error instanceof Error && error.message ? error.message : translate('orgs.error.failed');
}
