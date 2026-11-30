// Org and project trust records: signing inputs, hashes, signature checks,
// the roster chain with pins and forks, admin-signed record rules, revocation
// state and the clamp of a role to a ceiling. They match crates/protocol/src/org.rs
// byte for byte and rule for rule (docs/orgs-and-projects.md); the shared
// interop vectors check both. The browser verifies everything the relay
// returns before it shows or signs anything that depends on it.
import { decode64, encode64, hash, hash64, utf8, verify } from './accountCrypto';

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
export type ProjectRole = 'viewer' | 'contributor';
export interface MembershipCertificate {
  version: 1; orgId: string; projectId: string; member: OrgAccount; role: ProjectRole;
  issuedAt: number; rosterRevision: number; signerAccountKeyId: string; signature: string;
}
export interface OwnerApproval {
  version: 1; attachmentId: string; orgId: string; projectId: string; memberAccountKeyId: string;
  certificateHash: string; approvedAt: number; ownerAccountKeyId: string; signature: string;
}
export type RevocationKind = 'membership' | 'attachment' | 'project' | 'channel';
export interface OrgRevocation {
  version: 1; orgId: string; kind: RevocationKind; subjectId: string;
  revokedAt: number; rosterRevision: number; signerAccountKeyId: string; signature: string;
}
export interface ProjectChannel {
  version: 1; channelId: string; orgId: string; projectA: string; projectB: string; direction: 'both' | 'aToB';
  createdAt: number; rosterRevision: number; signerAccountKeyId: string; signature: string;
}

/** The protocol's stable codes, as `OrgError::code` in org.rs. */
export type OrgErrorCode =
  | 'org_record_too_large' | 'org_record_version' | 'org_record_invalid' | 'org_bad_signature' | 'org_signer_not_admin'
  | 'roster_gap' | 'roster_broken' | 'org_fork' | 'roster_pin_mismatch' | 'roster_below_pin' | 'org_closed'
  | 'org_frozen' | 'org_mismatch' | 'roster_revision_unknown' | 'roster_too_long' | 'org_revoked';
export class OrgError extends Error {
  constructor(readonly code: OrgErrorCode, readonly revision?: number) { super(revision === undefined ? code : `${code} at revision ${revision}`); }
}

export const MAX_ADMINS = 64;
export const MAX_ROSTER_REVISIONS = 1024;
const MAX_ROSTER_BYTES = 64 * 1024;
const MAX_TOKEN_BYTES = 256;

const opt = (v: string | number | null) => (v === null ? '-' : String(v));
const lines = (...parts: (string | number | boolean)[]) => parts.map(String).join('\n');
export type Unsigned<T> = Omit<T, 'version' | 'signature'>;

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
export const membershipSubject = (projectId: string, accountKeyId: string) => `${projectId}/${accountKeyId}`;

// ---------------------------------------------------------------------------
// Field shapes (org.rs `valid_*`)

const UUID_V4 = /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/;
export const validUuid = (id: string) => typeof id === 'string' && UUID_V4.test(id);
// eslint-disable-next-line no-control-regex
const CONTROL = /[\u0000-\u001f\u007f-\u009f]/;
const validToken = (v: string) => typeof v === 'string' && v !== '' && v !== '-' && utf8(v).length <= MAX_TOKEN_BYTES && !CONTROL.test(v);
function validB64(v: string, length: number) {
  try { return typeof v === 'string' && decode64(v).length === length; } catch { return false; }
}
const validTime = (t: number) => Number.isSafeInteger(t) && t >= 0;
const validRevision = (r: number) => Number.isSafeInteger(r) && r >= 1 && r <= MAX_ROSTER_REVISIONS;
const field = (ok: boolean) => { if (!ok) throw new OrgError('org_record_invalid'); };

/** `accountKeyId = B64(SHA256(SPKI DER))`; the key must be canonical B64. */
export async function accountKeyIdOf(publicKey: string) {
  const der = decode64(publicKey);
  return encode64(await hash(der));
}
async function checkAccount(a: OrgAccount) {
  field(validToken(a.userId) && validToken(a.label));
  let id: string;
  try { id = await accountKeyIdOf(a.accountPublicKey); } catch { throw new OrgError('org_record_invalid'); }
  field(id === a.accountKeyId);
}
async function signatureOk(publicKey: string, input: string, signature: string) {
  field(validB64(signature, 64));
  if (!await verify(publicKey, signature, input)) throw new OrgError('org_bad_signature');
}

// ---------------------------------------------------------------------------
// Roster chain

async function checkRosterShape(r: Roster) {
  if (r.version !== 1) throw new OrgError('org_record_version');
  if (utf8(JSON.stringify(r)).length > MAX_ROSTER_BYTES) throw new OrgError('org_record_too_large');
  field(validUuid(r.orgId) && validRevision(r.revision));
  field(r.revision === 1 ? r.prevHash === null : r.prevHash !== null && validB64(r.prevHash, 32));
  field(validTime(r.createdAt) && validB64(r.signerAccountKeyId, 32) && Array.isArray(r.admins) && r.admins.length <= MAX_ADMINS);
  // Only the final, closing revision may leave the org without admins.
  field(r.closed || r.admins.length > 0);
  for (const a of r.admins) await checkAccount(a);
  for (let i = 1; i < r.admins.length; i++) field(r.admins[i - 1]!.accountKeyId < r.admins[i]!.accountKeyId);
  field(new Set(r.admins.map((a) => a.userId)).size === r.admins.length);
}
export const rosterAdmin = (r: Roster, accountKeyId: string) => r.admins.find((a) => a.accountKeyId === accountKeyId);

async function verifyGenesis(r: Roster) {
  await checkRosterShape(r);
  field(r.revision === 1);
  if (r.closed) throw new OrgError('org_record_invalid');
  const signer = rosterAdmin(r, r.signerAccountKeyId);
  if (!signer) throw new OrgError('org_signer_not_admin');
  await signatureOk(signer.accountPublicKey, orgInputs.roster(r), r.signature);
}
async function verifyExtension(prev: Roster, prevHash: string, r: Roster) {
  await checkRosterShape(r);
  if (r.orgId !== prev.orgId) throw new OrgError('org_mismatch');
  if (prev.closed) throw new OrgError('org_closed');
  if (r.revision !== prev.revision + 1) throw new OrgError('roster_gap');
  if (r.prevHash !== prevHash) throw new OrgError('roster_broken');
  field(r.createdAt >= prev.createdAt);
  const signer = rosterAdmin(prev, r.signerAccountKeyId);
  if (!signer) throw new OrgError('org_signer_not_admin');
  await signatureOk(signer.accountPublicKey, orgInputs.roster(r), r.signature);
}

/** A roster chain verified from its genesis (`VerifiedChain` in org.rs). */
export class VerifiedChain {
  private revisions: Roster[] = [];
  private hashes: string[] = [];
  /** Validly signed alternatives at a held revision: the evidence of a fork. */
  readonly forks: Roster[] = [];
  private forked: number | null = null;
  private constructor() {}

  /** Verify revisions 1..n in order; with `pin`, the chain must contain it. */
  static async verify(records: Roster[], pin?: RosterPin | null) {
    const first = records[0];
    if (!first) throw new OrgError('roster_gap');
    if (records.length > MAX_ROSTER_REVISIONS) throw new OrgError('roster_too_long');
    await verifyGenesis(first);
    const chain = new VerifiedChain();
    chain.revisions.push(first); chain.hashes.push(await rosterHash(first));
    for (const r of records.slice(1)) {
      if (r.revision <= chain.head.revision) { await chain.accept(r); continue; }
      await chain.extend(r);
    }
    if (pin) chain.checkPin(pin);
    return chain;
  }
  private async extend(r: Roster) {
    if (r.revision > MAX_ROSTER_REVISIONS) throw new OrgError('roster_too_long');
    await verifyExtension(this.head, this.headHash, r);
    this.hashes.push(await rosterHash(r)); this.revisions.push(r);
  }
  /** Extends the head, repeats a held revision, or proves a fork (which freezes the chain and throws `org_fork`). */
  async accept(r: Roster): Promise<'extended' | 'unchanged'> {
    await checkRosterShape(r);
    if (r.orgId !== this.orgId) throw new OrgError('org_mismatch');
    if (r.revision <= this.head.revision) {
      const index = r.revision - 1, h = await rosterHash(r);
      if (h === this.hashes[index]) return 'unchanged';
      if (r.revision === 1) await verifyGenesis(r);
      else await verifyExtension(this.revisions[index - 1]!, this.hashes[index - 1]!, r);
      this.forked = this.forked === null ? r.revision : Math.min(this.forked, r.revision);
      if (!this.forks.some((f) => f.signature === r.signature)) this.forks.push(r);
      throw new OrgError('org_fork', r.revision);
    }
    if (this.forked !== null) throw new OrgError('org_frozen');
    await this.extend(r);
    return 'extended';
  }
  /** Offer fork evidence: returns whether it is a validly signed alternative (it then freezes the chain). */
  async offerFork(r: Roster) {
    try { await this.accept(r); return false; } catch (e) { if (e instanceof OrgError && e.code === 'org_fork') return true; return false; }
  }
  checkPin(pin: RosterPin) {
    if (pin.revision > this.head.revision) throw new OrgError('roster_below_pin');
    if (this.hashAt(pin.revision) !== pin.rosterHash) throw new OrgError('roster_pin_mismatch');
  }
  get orgId() { return this.revisions[0]!.orgId; }
  get head() { return this.revisions.at(-1)!; }
  get headHash() { return this.hashes.at(-1)!; }
  get headPin(): RosterPin { return { revision: this.head.revision, rosterHash: this.headHash }; }
  get all() { return [...this.revisions]; }
  rosterAt(revision: number) { return revision >= 1 ? this.revisions[revision - 1] : undefined; }
  hashAt(revision: number) { return revision >= 1 ? this.hashes[revision - 1] : undefined; }
  get forkedAt() { return this.forked; }
  get frozen() { return this.forked !== null; }
  get closed() { return this.head.closed; }
  /** An admin of the head revision. */
  isAdmin(accountKeyId: string) { return !!rosterAdmin(this.head, accountKeyId); }
}

/** One revision against the one before it (or as genesis): a single-step check. */
export async function verifyRosterRevision(r: Roster, prev?: Roster) {
  try {
    if (prev) await verifyExtension(prev, await rosterHash(prev), r); else await verifyGenesis(r);
    return true;
  } catch { return false; }
}

// ---------------------------------------------------------------------------
// Admin-signed records

/**
 * The signer must be an admin of `rosterRevision`, which the chain must hold;
 * with `current`, also of the head, so a removed admin cannot keep granting.
 */
async function verifyAdminSigned(chain: VerifiedChain, rosterRevision: number, signer: string, input: string, signature: string, current: boolean) {
  field(validB64(signer, 32));
  const roster = chain.rosterAt(rosterRevision);
  if (!roster) throw new OrgError('roster_revision_unknown');
  const account = rosterAdmin(roster, signer);
  if (!account) throw new OrgError('org_signer_not_admin');
  if (current && !chain.isAdmin(signer)) throw new OrgError('org_signer_not_admin');
  await signatureOk(account.accountPublicKey, input, signature);
}
function grantGate(chain: VerifiedChain, orgId: string, admission: 'new' | 'stored') {
  if (orgId !== chain.orgId) throw new OrgError('org_mismatch');
  if (chain.closed) throw new OrgError('org_closed');
  if (admission === 'new' && chain.frozen) throw new OrgError('org_frozen');
}

export async function verifyMembershipIn(chain: VerifiedChain, c: MembershipCertificate, admission: 'new' | 'stored' = 'new') {
  if (c.version !== 1) throw new OrgError('org_record_version');
  field(validUuid(c.orgId) && validUuid(c.projectId) && validTime(c.issuedAt) && validRevision(c.rosterRevision) && (c.role === 'viewer' || c.role === 'contributor'));
  await checkAccount(c.member);
  grantGate(chain, c.orgId, admission);
  await verifyAdminSigned(chain, c.rosterRevision, c.signerAccountKeyId, orgInputs.membership(c), c.signature, true);
}

/** Revocations only narrow: they stay valid after their signer leaves, and a frozen or closed org takes them. */
export async function verifyRevocationIn(chain: VerifiedChain, r: OrgRevocation) {
  if (r.version !== 1) throw new OrgError('org_record_version');
  field(validUuid(r.orgId) && validTime(r.revokedAt) && validRevision(r.rosterRevision));
  const subject = r.kind === 'membership' ? (() => { const [p, k, ...rest] = r.subjectId.split('/'); return !rest.length && validUuid(p ?? '') && validB64(k ?? '', 32); })()
    : r.kind === 'attachment' ? validB64(r.subjectId, 16)
      : r.kind === 'project' || r.kind === 'channel' ? validUuid(r.subjectId) : false;
  field(subject);
  if (r.orgId !== chain.orgId) throw new OrgError('org_mismatch');
  await verifyAdminSigned(chain, r.rosterRevision, r.signerAccountKeyId, orgInputs.revocation(r), r.signature, false);
}

export async function verifyChannelIn(chain: VerifiedChain, c: ProjectChannel, admission: 'new' | 'stored' = 'new') {
  if (c.version !== 1) throw new OrgError('org_record_version');
  field(validUuid(c.channelId) && validUuid(c.orgId) && validUuid(c.projectA) && validUuid(c.projectB) && c.projectA !== c.projectB);
  field(c.direction !== 'both' || c.projectA < c.projectB);
  field(validTime(c.createdAt) && validRevision(c.rosterRevision));
  grantGate(chain, c.orgId, admission);
  await verifyAdminSigned(chain, c.rosterRevision, c.signerAccountKeyId, orgInputs.channel(c), c.signature, true);
}

/** A certificate's signer still counts (the relay's and the device's rule): an admin of the revision it names and of the head; while frozen, also of the revision before the fork and of every revision at it. */
export function certificateSignerCurrent(chain: VerifiedChain, c: MembershipCertificate) {
  const key = c.signerAccountKeyId;
  const at = (n: number) => { const r = chain.rosterAt(n); return !!r && !!rosterAdmin(r, key); };
  if (!at(c.rosterRevision) || !chain.isAdmin(key)) return false;
  const fork = chain.forkedAt;
  if (fork === null) return true;
  return fork > 1 && at(fork - 1) && at(fork) && chain.forks.length > 0 && chain.forks.every((f) => !!rosterAdmin(f, key));
}

/** Verified revocations of one org (`Revocations` in org.rs). */
export class Revocations {
  private constructor(readonly entries: OrgRevocation[]) {}
  static async verified(chain: VerifiedChain, all: OrgRevocation[]) {
    const kept: OrgRevocation[] = [];
    for (const r of all) { try { await verifyRevocationIn(chain, r); kept.push(r); } catch { /* dropped, as on the relay and devices */ } }
    return new Revocations(kept);
  }
  private has(kind: RevocationKind, subject: string) { return this.entries.some((r) => r.kind === kind && r.subjectId === subject); }
  projectClosed(projectId: string) { return this.has('project', projectId); }
  attachmentRevoked(a: Attachment) { return this.projectClosed(a.projectId) || this.has('attachment', a.attachmentId); }
  /** Ends every certificate for that member and project issued before `revokedAt`. */
  membershipRevoked(c: MembershipCertificate) {
    const subject = membershipSubject(c.projectId, c.member.accountKeyId);
    return this.projectClosed(c.projectId) || this.entries.some((r) => r.kind === 'membership' && r.subjectId === subject && c.issuedAt < r.revokedAt);
  }
  channelRevoked(c: ProjectChannel) { return this.projectClosed(c.projectA) || this.projectClosed(c.projectB) || this.has('channel', c.channelId); }
}

// ---------------------------------------------------------------------------
// Effective access

const ROLE: Record<ProjectRole, Ceiling> = {
  viewer: { threadAccess: 'read', workspaceAccess: 'read', canCreateThreads: false },
  contributor: { threadAccess: 'control', workspaceAccess: 'write', canCreateThreads: true },
};
const THREAD = ['read', 'control'] as const;
const FILES = ['none', 'read', 'write'] as const;
export const roleAccess = (role: ProjectRole): Ceiling => ({ ...ROLE[role] });
/** Field-wise minimum of the member's role and the owner's ceiling. */
export function clamp(role: ProjectRole, ceiling: Ceiling): Ceiling {
  const r = ROLE[role];
  const threadAccess = THREAD[Math.min(THREAD.indexOf(r.threadAccess), THREAD.indexOf(ceiling.threadAccess))]!;
  return {
    threadAccess,
    workspaceAccess: FILES[Math.min(FILES.indexOf(r.workspaceAccess), FILES.indexOf(ceiling.workspaceAccess))]!,
    canCreateThreads: r.canCreateThreads && ceiling.canCreateThreads && threadAccess === 'control',
  };
}
/** The grant-shaped row one attachment gives a member (`attachment_access`). */
export function attachmentAccess(a: Attachment, role: ProjectRole) {
  return { scope: a.scope, workspaceId: a.scope === 'workspace' ? a.workspaceId : null, ...clamp(role, a.ceiling) };
}

// ---------------------------------------------------------------------------
// Single-record signature checks under a known key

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

// ---------------------------------------------------------------------------
// Signing (the browser builds each record only from the reader's choices)

/** What signs: the account key during its unlock window (`UnlockedAccount`). */
export interface OrgSigner { accountKeyId: string; sign(input: string): Promise<string> }

export const sortAdmins = (admins: OrgAccount[]) =>
  [...admins].sort((a, b) => (a.accountKeyId < b.accountKeyId ? -1 : a.accountKeyId > b.accountKeyId ? 1 : 0));

export async function signRoster(signer: OrgSigner, fields: Omit<Unsigned<Roster>, 'signerAccountKeyId'>): Promise<Roster> {
  const r: Unsigned<Roster> = { ...fields, admins: sortAdmins(fields.admins), signerAccountKeyId: signer.accountKeyId };
  return { version: 1, ...r, signature: await signer.sign(orgInputs.roster(r)) };
}
export async function signMembership(signer: OrgSigner, fields: Omit<Unsigned<MembershipCertificate>, 'signerAccountKeyId'>): Promise<MembershipCertificate> {
  const c: Unsigned<MembershipCertificate> = { ...fields, signerAccountKeyId: signer.accountKeyId };
  return { version: 1, ...c, signature: await signer.sign(orgInputs.membership(c)) };
}
export async function signRevocation(signer: OrgSigner, fields: Omit<Unsigned<OrgRevocation>, 'signerAccountKeyId'>): Promise<OrgRevocation> {
  const r: Unsigned<OrgRevocation> = { ...fields, signerAccountKeyId: signer.accountKeyId };
  return { version: 1, ...r, signature: await signer.sign(orgInputs.revocation(r)) };
}

/**
 * A channel between two projects. `both` names them in ascending order (the
 * record's canonical form); `aToB` keeps the order: only `projectA` sends.
 */
export async function signChannel(signer: OrgSigner, fields: Omit<Unsigned<ProjectChannel>, 'signerAccountKeyId'>): Promise<ProjectChannel> {
  const c: Unsigned<ProjectChannel> = { ...fields, signerAccountKeyId: signer.accountKeyId };
  return { version: 1, ...c, signature: await signer.sign(orgInputs.channel(c)) };
}

/** The next revision of `chain`'s head with these admins, signed by `signer` (an admin of the head). */
export async function nextRoster(chain: VerifiedChain, signer: OrgSigner, admins: OrgAccount[], now = Date.now(), closed = false) {
  return signRoster(signer, { orgId: chain.orgId, revision: chain.head.revision + 1, prevHash: chain.headHash, admins, closed,
    createdAt: Math.max(now, chain.head.createdAt) });
}

/** The device owner's records: an attachment and an approval, signed with the owner's account key. */
export async function signAttachment(signer: OrgSigner, fields: Omit<Unsigned<Attachment>, 'ownerAccountKeyId'>): Promise<Attachment> {
  const a: Unsigned<Attachment> = { ...fields, ownerAccountKeyId: signer.accountKeyId };
  return { version: 1, ...a, signature: await signer.sign(orgInputs.attachment(a)) };
}
export async function signApproval(signer: OrgSigner, fields: Omit<Unsigned<OwnerApproval>, 'ownerAccountKeyId'>): Promise<OwnerApproval> {
  const a: Unsigned<OwnerApproval> = { ...fields, ownerAccountKeyId: signer.accountKeyId };
  return { version: 1, ...a, signature: await signer.sign(orgInputs.approval(a)) };
}
/** A new attachment ID: B64 of 16 random bytes (a detached ID is never reused). */
export const newAttachmentId = () => encode64(crypto.getRandomValues(new Uint8Array(16)));

/**
 * Whether `next` gives no member more than `old` (the relay's and the device's
 * rule): same org, project, scope and workspace and no ceiling field higher.
 * A record that widens drops the attachment's owner approvals.
 */
export function narrows(old: Pick<Attachment, 'orgId' | 'projectId' | 'scope' | 'workspaceId' | 'ceiling'>, next: Pick<Attachment, 'orgId' | 'projectId' | 'scope' | 'workspaceId' | 'ceiling'>) {
  return old.orgId === next.orgId && old.projectId === next.projectId && old.scope === next.scope && old.workspaceId === next.workspaceId
    && THREAD.indexOf(next.ceiling.threadAccess) <= THREAD.indexOf(old.ceiling.threadAccess)
    && FILES.indexOf(next.ceiling.workspaceAccess) <= FILES.indexOf(old.ceiling.workspaceAccess)
    && (old.ceiling.canCreateThreads || !next.ceiling.canCreateThreads);
}
