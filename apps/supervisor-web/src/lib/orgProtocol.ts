// Org and project trust records: signing inputs, hashes and signature checks
// that match crates/protocol/src/org.rs byte for byte (docs/orgs-and-projects.md).
// Chain, revocation and access rules are verified by the device and the relay;
// the Web adds them when it signs and shows these records.
import { hash64, utf8, verify } from './accountCrypto';

export interface OrgAccount { userId: string; label: string; accountKeyId: string; accountPublicKey: string }
export interface Roster {
  version: 1; orgId: string; revision: number; prevHash: string | null; admins: OrgAccount[];
  closed: boolean; createdAt: number; signerAccountKeyId: string; signature: string;
}
export interface RosterPin { revision: number; rosterHash: string }
export interface Ceiling { threadAccess: 'read' | 'control'; workspaceAccess: 'none' | 'read' | 'write'; canCreateThreads: boolean }
export interface Attachment {
  version: 1; attachmentId: string; deviceId: string; ownerAccountKeyId: string; orgId: string; projectId: string;
  rosterPin: RosterPin; scope: 'device' | 'workspace'; workspaceId: string | null; ceiling: Ceiling;
  requireApproval: boolean; createdAt: number; expiresAt: number | null; signature: string;
}
export interface MembershipCertificate {
  version: 1; orgId: string; projectId: string; member: OrgAccount; role: 'viewer' | 'contributor';
  issuedAt: number; rosterRevision: number; signerAccountKeyId: string; signature: string;
}
export interface OwnerApproval {
  version: 1; attachmentId: string; orgId: string; projectId: string; memberAccountKeyId: string;
  certificateHash: string; approvedAt: number; ownerAccountKeyId: string; signature: string;
}
export interface OrgRevocation {
  version: 1; orgId: string; kind: 'membership' | 'attachment' | 'project' | 'channel'; subjectId: string;
  revokedAt: number; rosterRevision: number; signerAccountKeyId: string; signature: string;
}
export interface ProjectChannel {
  version: 1; channelId: string; orgId: string; projectA: string; projectB: string; direction: 'both' | 'aToB';
  createdAt: number; rosterRevision: number; signerAccountKeyId: string; signature: string;
}

const opt = (v: string | number | null) => (v === null ? '-' : String(v));
const lines = (...parts: (string | number | boolean)[]) => parts.map(String).join('\n');
type Unsigned<T> = Omit<T, 'version' | 'signature'>;

export const orgInputs = {
  /** Admins must already be sorted by accountKeyId (the record's canonical order). */
  roster: (r: Unsigned<Roster>) => lines('pockymoe-org-roster-v1', r.orgId, r.revision, opt(r.prevHash), r.closed, r.createdAt,
    r.signerAccountKeyId, r.admins.length, ...r.admins.flatMap((a) => [a.accountKeyId, a.accountPublicKey, a.userId, a.label])),
  attachment: (a: Unsigned<Attachment>) => lines('pockymoe-project-attach-v1', a.attachmentId, a.deviceId, a.ownerAccountKeyId,
    a.orgId, a.projectId, a.rosterPin.revision, a.rosterPin.rosterHash, a.scope, opt(a.workspaceId), a.ceiling.threadAccess,
    a.ceiling.workspaceAccess, a.ceiling.canCreateThreads, a.requireApproval, a.createdAt, opt(a.expiresAt)),
  membership: (c: Unsigned<MembershipCertificate>) => lines('pockymoe-project-member-v1', c.orgId, c.projectId, c.member.userId,
    c.member.label, c.member.accountKeyId, c.member.accountPublicKey, c.role, c.issuedAt, c.rosterRevision, c.signerAccountKeyId),
  approval: (a: Unsigned<OwnerApproval>) => lines('pockymoe-project-approve-v1', a.ownerAccountKeyId, a.attachmentId, a.orgId,
    a.projectId, a.memberAccountKeyId, a.certificateHash, a.approvedAt),
  revocation: (r: Unsigned<OrgRevocation>) => lines('pockymoe-org-revoke-v1', r.orgId, r.kind, r.subjectId, r.revokedAt,
    r.rosterRevision, r.signerAccountKeyId),
  channel: (c: Unsigned<ProjectChannel>) => lines('pockymoe-org-channel-v1', c.channelId, c.orgId, c.projectA, c.projectB,
    c.direction, c.createdAt, c.rosterRevision, c.signerAccountKeyId),
};

export const rosterHash = (r: Unsigned<Roster>) => hash64(utf8(orgInputs.roster(r)));
export const membershipHash = (c: Unsigned<MembershipCertificate>) => hash64(utf8(orgInputs.membership(c)));

const signer = (r: Roster, keyId: string) => r.admins.find((a) => a.accountKeyId === keyId);

/** One revision: genesis is signed by an admin it lists; revision n+1 by an admin of `prev`, chained by prevHash. */
export async function verifyRosterRevision(r: Roster, prev?: Roster) {
  try {
    if (r.version !== 1 || !Number.isSafeInteger(r.revision) || !Number.isSafeInteger(r.createdAt)) return false;
    if (prev) {
      if (prev.closed || r.orgId !== prev.orgId || r.revision !== prev.revision + 1 || r.prevHash !== await rosterHash(prev)) return false;
    } else if (r.revision !== 1 || r.prevHash !== null || r.closed) return false;
    const key = signer(prev ?? r, r.signerAccountKeyId);
    return !!key && await verify(key.accountPublicKey, r.signature, orgInputs.roster(r));
  } catch { return false; }
}

/** Signature checks under the signer's (admin's or owner's) B64 SPKI public key. */
export const verifyAttachment = (a: Attachment, ownerPublicKey: string) =>
  a.version === 1 && verify(ownerPublicKey, a.signature, orgInputs.attachment(a));
export const verifyMembership = (c: MembershipCertificate, adminPublicKey: string) =>
  c.version === 1 && verify(adminPublicKey, c.signature, orgInputs.membership(c));
export const verifyApproval = (a: OwnerApproval, ownerPublicKey: string) =>
  a.version === 1 && verify(ownerPublicKey, a.signature, orgInputs.approval(a));
export const verifyOrgRevocation = (r: OrgRevocation, adminPublicKey: string) =>
  r.version === 1 && verify(adminPublicKey, r.signature, orgInputs.revocation(r));
export const verifyChannel = (c: ProjectChannel, adminPublicKey: string) =>
  c.version === 1 && verify(adminPublicKey, c.signature, orgInputs.channel(c));
