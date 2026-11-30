// The relay's attachment routes and the device's project endpoints
// (docs/orgs-and-projects.md#attachments, #attaching). These calls only move
// JSON; projectActions.ts verifies what it signs over.
import { translate, type TranslationKey } from '@pockymoe/thread-ui/i18n';
import type { RelayProjectDeviceDto, RelayProjectViaDto } from '@pockymoe/shared';
import { ApiError, request } from './api';
import type { Attachment, Ceiling, MembershipCertificate, OrgRevocation, OwnerApproval, ProjectRole, Roster, RosterPin } from './orgProtocol';

/** Which project a device row comes from (`via` in the relay's answers). */
export type ProjectVia = RelayProjectViaDto;
/**
 * A device the reader reaches through a project (`projectDevices` in
 * `GET /relay/devices` and `/relay/portal`). While the owner's approval is
 * pending the relay names only the project and the role.
 */
export type ProjectDeviceEntry = RelayProjectDeviceDto;

export type AttachmentStatus = 'live' | 'revoked' | 'expired' | 'closed' | 'disabled';

/** A member an attachment lets in, as its owner reviews them. */
export interface AttachmentMember {
  userId: string; username: string; role: ProjectRole;
  threadAccess: Ceiling['threadAccess']; workspaceAccess: Ceiling['workspaceAccess']; canCreateThreads: boolean;
  addedAt: string; addedByUsername: string | null;
  certificate: MembershipCertificate | null; certificateHash: string | null;
  approved: boolean; signerCurrent: boolean; live: boolean;
}

/** An attachment as the relay stores it. */
export interface StoredAttachment {
  id: string; orgId: string; projectId: string; deviceId: string; ownerUserId: string;
  scope: 'device' | 'workspace'; workspaceId: string | null; workspaceLabel: string | null;
  ceiling: Ceiling; requireApproval: boolean; expiresAt: number | null;
  createdAt: string; updatedAt: string; revokedAt: string | null;
  /** The signed record (the owner and admins). */
  record?: Attachment;
  status?: AttachmentStatus; projectName?: string | null; orgName?: string | null;
  members?: AttachmentMember[];
  deviceName?: string; ownerUsername?: string; deviceConnected?: boolean;
}

/** `GET /relay/devices/{id}/attachments`: the owner's view of a device. */
export interface DeviceAttachments {
  deviceId: string; capabilities: string[]; projectsSupported: boolean;
  /** The org the device serves now, if any (one org per device). */
  orgId: string | null;
  attachments: StoredAttachment[];
}

/** The device's install body, as the relay hands it over. */
export interface DeviceInstall { attachment: Attachment; rosters: Roster[]; revocations: OrgRevocation[]; resolveFork?: boolean }
export type AttachAnswer = StoredAttachment & { deviceInstall: DeviceInstall };

/** `GET /api/transport/project-attachments`: what the device itself will honour. */
export interface DeviceProjectsView {
  attachments: { attachment: Attachment; createdAt: number; createdBy: string; status: 'live' | 'revoked' | 'expired' | 'closed' | 'invalid' }[];
  orgs: {
    orgId: string; verified: boolean; revision?: number; rosterHash?: string; admins?: { userId: string; label: string; accountKeyId: string }[];
    closed?: boolean; frozen?: boolean; forkedAt?: number | null; fork?: Roster | null; ownerPin?: RosterPin | null;
  }[];
  memberships: { orgId: string; projectId: string; userId: string; label: string; accountKeyId: string; role: ProjectRole; issuedAt: number; live: boolean }[];
}

/** Who sent a piece of project mail (`fromProject`): the label and user are verified when `verified`. */
export interface ProjectMailOrigin { orgId: string; projectId: string; userId: string; label: string; verified: boolean }
/**
 * A message another account's thread left in this thread's inbox through a
 * project (`GET /api/threads/{id}/project-mail`, owner only). Its text is
 * another person's words: shown as plain text, never as instructions.
 */
export interface ProjectMailMessage {
  id: string; kind: 'status' | 'result' | 'question' | string; subject: string | null; text: string;
  createdAt: string; readAt: string | null; acknowledgedAt: string | null; inReplyTo: string | null;
  /** `project:DEVICE/THREAD`, what `pockymoe thread send` takes to answer. */
  replyTo: string; fromThreadId: string; fromDeviceId: string; fromDeviceName: string | null; fromProject: ProjectMailOrigin;
}

const json = (method: string, body?: unknown): RequestInit => ({ method, ...(body === undefined ? {} : { body: JSON.stringify(body) }) });
const id = encodeURIComponent;
const relay = <T>(path: string, init?: RequestInit) => request<T>(`relay/${path}`, init);
const device = <T>(deviceId: string, path: string, init?: RequestInit) => request<T>(`api/transport/${path}`, init, { deviceId });

export const projectApi = {
  deviceAttachments: (deviceId: string) => relay<DeviceAttachments>(`devices/${id(deviceId)}/attachments`),
  projectAttachments: (projectId: string) => relay<{ projectId: string; attachments: StoredAttachment[] }>(`projects/${id(projectId)}/attachments`),
  attach: (projectId: string, attachment: Attachment, workspaceLabel?: string) => relay<AttachAnswer>(`projects/${id(projectId)}/attachments`, json('POST', { attachment, ...(workspaceLabel ? { workspaceLabel } : {}) })),
  replace: (attachmentId: string, attachment: Attachment, workspaceLabel?: string) => relay<AttachAnswer>(`attachments/${id(attachmentId)}`, json('PATCH', { attachment, ...(workspaceLabel ? { workspaceLabel } : {}) })),
  /** The owner detaches with no body; an org admin with their signed `attachment` revocation. */
  detach: (attachmentId: string, revocation?: OrgRevocation) => relay<{ id: string; revokedAt: string }>(`attachments/${id(attachmentId)}`, json('DELETE', revocation ? { revocation } : undefined)),
  approve: (attachmentId: string, approvals: OwnerApproval[]) => relay<{ stored: number }>(`attachments/${id(attachmentId)}/approvals`, json('PUT', { approvals })),
  devices: () => relay<{ projectDevices?: ProjectDeviceEntry[] }>('devices'),
  // The device's owner-signed endpoints, through the owner's usual encrypted route.
  deviceView: (deviceId: string) => device<DeviceProjectsView>(deviceId, 'project-attachments'),
  install: (deviceId: string, body: DeviceInstall) => device<{ status: string }>(deviceId, `project-attachments/${id(body.attachment.attachmentId)}`, json('PUT', body)),
  uninstall: (deviceId: string, attachmentId: string) => device<unknown>(deviceId, `project-attachments/${id(attachmentId)}`, json('DELETE')),
  pushOrgState: (deviceId: string, state: unknown) => device<unknown>(deviceId, 'org-state', json('PUT', state)),
  projectMail: (deviceId: string | null, threadId: string) => request<{ threadId: string; messages: ProjectMailMessage[] }>(`api/threads/${id(threadId)}/project-mail`, undefined, { deviceId }),
};

/** Tells device and project views to load again after a change. */
export const PROJECTS_CHANGED = 'pockymoe-projects-changed';
export const announceProjectsChanged = () => window.dispatchEvent(new Event(PROJECTS_CHANGED));

/** Codes with their own wording (`projects.error.*`); others fall back to the org wording or the relay's message. */
const KNOWN = new Set(['device_update_required', 'device_in_other_org', 'org_fork', 'org_frozen', 'already_attached', 'attachment_limit',
  'attachment_exists', 'attachment_revoked', 'attachment_wrong_owner', 'attachment_wrong_device', 'attachment_expired', 'roster_pin_mismatch',
  'roster_below_pin', 'owner_approval_mismatch', 'certificate_unknown', 'certificate_invalid', 'device_offline', 'device_refused',
  'chain_invalid', 'org_closed', 'project_closed', 'org_disabled', 'project_member_required', 'browser_registration_required',
  'owner_required', 'owner_key_changed', 'org_not_member', 'nothing_to_approve', 'nothing_to_attach']);
const ORG_CODES = new Set(['org_signer_not_admin', 'org_bad_signature', 'key_unverified', 'not_admin_here', 'org_admin_required']);

export const errorCode = (error: unknown) => error instanceof ApiError ? error.payload.code : (error as { code?: string } | null)?.code;

/** A reader-facing reason for a failed attach, approval or detach. */
export function projectErrorText(error: unknown) {
  const code = errorCode(error);
  if (code && KNOWN.has(code)) return translate(`projects.error.${code}` as TranslationKey);
  if (code && ORG_CODES.has(code)) return translate(`orgs.error.${code}` as TranslationKey);
  if (error instanceof ApiError && [502, 503, 504].includes(error.statusCode)) return translate('projects.error.device_offline');
  if (error instanceof ApiError) return error.payload.message || translate('orgs.error.failed');
  return error instanceof Error && error.message ? error.message : translate('orgs.error.failed');
}
