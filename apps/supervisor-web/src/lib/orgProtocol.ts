// Org and project trust records: signing inputs, hashes, signature checks,
// the roster chain with pins and forks, admin-signed record rules, revocation
// state, the clamp of a role to a ceiling, and provisioner delegations and
// sandbox records. They match crates/protocol/src/org.rs byte for byte and rule
// for rule (docs/orgs-and-projects.md, docs/sandboxes.md); the shared
// interop vectors check both. The browser verifies everything the relay
// returns before it shows or signs anything that depends on it.
import { decode64, encode64, hash, hash64, utf8, verify } from './accountCrypto';

export interface OrgAccount { userId: string; label: string; accountKeyId: string; accountPublicKey: string }
export interface Roster {
  version: 1; orgId: string; revision: number; prevHash: string | null; admins: OrgAccount[];
  closed: boolean; createdAt: number; signerAccountKeyId: string; signature: string;
}
export interface RosterPin { revision: number; rosterHash: string }
export type AttachmentScope = 'device' | 'workspace';
export type WorkspaceAccess = 'none' | 'read' | 'write';
export interface Ceiling { threadAccess: 'read' | 'control'; workspaceAccess: WorkspaceAccess; canCreateThreads: boolean }
export interface Attachment {
  version: 1; attachmentId: string; deviceId: string; ownerAccountKeyId: string; orgId: string; projectId: string;
  rosterPin: RosterPin; scope: AttachmentScope; workspaceId: string | null; ceiling: Ceiling;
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
export type RevocationKind = 'membership' | 'attachment' | 'project' | 'channel' | 'sandbox' | 'provisioner' | 'orgDevice';
export type OrgDeviceVisibility = 'allMembers' | 'projects' | 'members';
export interface OrgDeviceAccess {
  threadAccess: 'read' | 'control';
  workspaceAccess: 'none' | 'read' | 'write';
  canCreateThreads: boolean;
  allowTerminal: boolean;
}
export interface OrgDeviceRecord {
  version: 1; orgDeviceId: string; deviceId: string; ownerAccountKeyId: string; orgId: string;
  rosterPin: RosterPin; scope: 'device' | 'workspace'; workspaceId: string | null;
  ceiling: OrgDeviceAccess; createdAt: number; expiresAt: number | null; signature: string;
}
export interface OrgDeviceMemberOverride {
  userId: string;
  deny: boolean;
  threadAccess?: 'read' | 'control' | null;
  workspaceAccess?: 'none' | 'read' | 'write' | null;
  canCreateThreads?: boolean | null;
  allowTerminal?: boolean | null;
}
export interface OrgDevicePolicyRecord {
  version: 1; orgId: string; orgDeviceId: string; visibility: OrgDeviceVisibility;
  projectIds: string[]; memberUserIds: string[]; defaultAccess: OrgDeviceAccess;
  overrides: OrgDeviceMemberOverride[]; issuedAt: number; rosterRevision: number;
  signerAccountKeyId: string; signature: string;
}
export interface OrgRevocation {
  version: 1; orgId: string; kind: RevocationKind; subjectId: string;
  revokedAt: number; rosterRevision: number; signerAccountKeyId: string; signature: string;
}
export interface ProjectChannel {
  version: 1; channelId: string; orgId: string; projectA: string; projectB: string; direction: 'both' | 'aToB';
  createdAt: number; rosterRevision: number; signerAccountKeyId: string; signature: string;
}
export interface ProvisionerDelegation {
  version: 1; orgId: string; deviceId: string; ownerAccountKeyId: string; rosterPin: RosterPin;
  connectionLabel: string; createdAt: number; signature: string;
}
/** An org-managed, whole-device attachment of a sandbox. */
export interface SandboxProject { attachmentId: string; projectId: string; ceiling: Ceiling; requireApproval: boolean }
export type SandboxPreset = 'small' | 'medium' | 'large';
export type SandboxPrivilegeProfile = 'standard' | 'locked';
export interface SandboxSpec {
  preset: SandboxPreset;
  cpuMillis: number;
  memoryBytes: number;
  pids: number;
  nofile: number;
  image: string;
  profile?: SandboxPrivilegeProfile;
  allowTun?: boolean;
}
export interface SandboxRecord {
  version: 1; orgId: string; sandboxId: string; deviceId: string; provisionerDeviceId: string | null; revision: number; prevHash: string | null;
  rosterPin: RosterPin; assignee: OrgAccount; projects: SandboxProject[]; spec: SandboxSpec | null;
  /** A reassignment to this assignee keeps the repositories volume; `false` starts it fresh. A hand-off may change it. */
  keepWorkspace: boolean;
  issuedAt: number; signerAccountKeyId: string; signature: string;
}

/** The protocol's stable codes, as `OrgError::code` in org.rs. */
export type OrgErrorCode =
  | 'org_record_too_large' | 'org_record_version' | 'org_record_invalid' | 'org_bad_signature' | 'org_signer_not_admin'
  | 'roster_gap' | 'roster_broken' | 'org_fork' | 'roster_pin_mismatch' | 'roster_below_pin' | 'org_closed'
  | 'org_frozen' | 'org_mismatch' | 'roster_revision_unknown' | 'roster_too_long' | 'org_revoked'
  | 'sandbox_record_mismatch' | 'sandbox_record_stale' | 'sandbox_record_conflict' | 'sandbox_handoff_invalid'
  | 'sandbox_history_full' | 'sandbox_assignee_not_member' | 'org_record_future' | 'sandbox_handoffs_frozen';
export class OrgError extends Error {
  constructor(readonly code: OrgErrorCode, readonly revision?: number) { super(revision === undefined ? code : `${code} at revision ${revision}`); }
}

export const MAX_ADMINS = 64;
export const MAX_ROSTER_REVISIONS = 1024;
const MAX_ROSTER_BYTES = 64 * 1024;
const MAX_TOKEN_BYTES = 256;
const MAX_RECORD_BYTES = 8 * 1024;
const MAX_POLICY_BYTES = 32 * 1024;
export const MAX_SANDBOX_PROJECTS = 16;
export const MAX_SANDBOX_HISTORY = 64;
export const MAX_POLICY_PROJECTS = 64;
export const MAX_POLICY_MEMBERS = 256;
export const MAX_POLICY_OVERRIDES = 128;
export const MAX_CLOCK_SKEW_MS = 5 * 60 * 1000;

const opt = (v: string | number | boolean | null | undefined) => (v === null || v === undefined ? '-' : String(v));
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
  provisioner: (d: Unsigned<ProvisionerDelegation>) => lines('pockymoe-org-provisioner-v1', d.orgId, d.deviceId, d.ownerAccountKeyId,
    d.rosterPin.revision, d.rosterPin.rosterHash, d.connectionLabel, d.createdAt),
  /** Projects in record order; the spec as six lines or `-`. */
  sandbox: (r: Unsigned<SandboxRecord>) => lines('pockymoe-org-sandbox-v1', r.orgId, r.sandboxId, r.deviceId, opt(r.provisionerDeviceId),
    r.revision, opt(r.prevHash), r.rosterPin.revision, r.rosterPin.rosterHash, r.assignee.userId, r.assignee.label, r.assignee.accountKeyId,
    r.assignee.accountPublicKey, r.projects.length,
    ...r.projects.flatMap((p) => [p.attachmentId, p.projectId, p.ceiling.threadAccess, p.ceiling.workspaceAccess, p.ceiling.canCreateThreads, p.requireApproval]),
    ...(r.spec ? [
      r.spec.preset, r.spec.cpuMillis, r.spec.memoryBytes, r.spec.pids, r.spec.nofile, r.spec.image,
      ...(r.spec.profile !== undefined && r.spec.allowTun !== undefined ? [r.spec.profile, r.spec.allowTun] : []),
    ] : ['-']),
    r.keepWorkspace, r.issuedAt, r.signerAccountKeyId),
  orgDevice: (d: Unsigned<OrgDeviceRecord>) => lines('pockymoe-org-device-v1', d.orgDeviceId, d.deviceId, d.ownerAccountKeyId,
    d.orgId, d.rosterPin.revision, d.rosterPin.rosterHash, d.scope, opt(d.workspaceId), d.ceiling.threadAccess,
    d.ceiling.workspaceAccess, d.ceiling.canCreateThreads, d.ceiling.allowTerminal, d.createdAt, opt(d.expiresAt)),
  orgDevicePolicy: (p: Unsigned<OrgDevicePolicyRecord>) => lines('pockymoe-org-device-policy-v1', p.orgId, p.orgDeviceId, p.visibility,
    p.projectIds.length, ...p.projectIds, p.memberUserIds.length, ...p.memberUserIds,
    p.defaultAccess.threadAccess, p.defaultAccess.workspaceAccess, p.defaultAccess.canCreateThreads, p.defaultAccess.allowTerminal,
    p.overrides.length, ...p.overrides.flatMap((o) => [o.userId, o.deny, opt(o.threadAccess), opt(o.workspaceAccess), opt(o.canCreateThreads), opt(o.allowTerminal)]),
    p.issuedAt, p.rosterRevision, p.signerAccountKeyId),
};

export const rosterHash = (r: Unsigned<Roster>) => hash64(utf8(orgInputs.roster(r)));
export const membershipHash = (c: Unsigned<MembershipCertificate>) => hash64(utf8(orgInputs.membership(c)));
export const membershipSubject = (projectId: string, accountKeyId: string) => `${projectId}/${accountKeyId}`;
export const sandboxRecordHash = (r: Unsigned<SandboxRecord>) => hash64(utf8(orgInputs.sandbox(r)));
export const provisionerHash = (d: Unsigned<ProvisionerDelegation>) => hash64(utf8(orgInputs.provisioner(d)));
export const sandboxSubject = (sandboxId: string, revision: number) => `${sandboxId}/${revision}`;
export const orgDevicePolicyHash = (p: Unsigned<OrgDevicePolicyRecord>) => hash64(utf8(orgInputs.orgDevicePolicy(p)));

// ---------------------------------------------------------------------------
// Field shapes (org.rs `valid_*`)

const UUID_V4 = /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/;
export const validUuid = (id: string) => typeof id === 'string' && UUID_V4.test(id);
// eslint-disable-next-line no-control-regex
const CONTROL = /[\u0000-\u001f\u007f-\u009f]/;
// A lone surrogate has no UTF-8 form: Rust's JSON parser refuses it, so the browser does too.
const LONE_SURROGATE = /[\ud800-\udbff](?![\udc00-\udfff])|(?<![\ud800-\udbff])[\udc00-\udfff]/;
const validToken = (v: string) => typeof v === 'string' && v !== '' && v !== '-' && !LONE_SURROGATE.test(v) && utf8(v).length <= MAX_TOKEN_BYTES && !CONTROL.test(v);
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

/** Revocations only narrow: they stay valid after their signer leaves, and a frozen or closed org takes them. `sandbox` and `provisioner` revocations are refused here (`verifySandboxRevocationIn`, `verifyProvisionerRevocationIn`). */
export async function verifyRevocationIn(chain: VerifiedChain, r: OrgRevocation) {
  if (r.version !== 1) throw new OrgError('org_record_version');
  field(validUuid(r.orgId) && validTime(r.revokedAt) && validRevision(r.rosterRevision));
  const subject = r.kind === 'membership' ? (() => { const [p, k, ...rest] = r.subjectId.split('/'); return !rest.length && validUuid(p ?? '') && validB64(k ?? '', 32); })()
    : r.kind === 'attachment' || r.kind === 'orgDevice' ? validB64(r.subjectId, 16)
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
  /** An admin ended the sandbox; the assignee's revocations need the record (`sandboxRevoked`). */
  sandboxClosed(sandboxId: string) { return this.has('sandbox', sandboxId); }
  orgDeviceRevoked(d: Pick<OrgDeviceRecord, 'orgDeviceId'>) { return this.has('orgDevice', d.orgDeviceId); }
}

// ---------------------------------------------------------------------------
// Provisioner delegations and sandbox records (docs/sandboxes.md)

const pinShape = (pin: RosterPin) => exactKeys(pin, ['revision', 'rosterHash']) && validRevision(pin.revision) && validB64(pin.rosterHash, 32);
const tooLarge = (record: unknown) => { if (utf8(JSON.stringify(record)).length > MAX_RECORD_BYTES) throw new OrgError('org_record_too_large'); };
/** Exactly these keys, as Rust's `deny_unknown_fields` with every field required. */
function exactKeys(o: unknown, names: string[]) {
  return !!o && typeof o === 'object' && !Array.isArray(o) && Object.keys(o).length === names.length
    && names.every((n) => Object.prototype.hasOwnProperty.call(o, n));
}
const RECORD_KEYS = {
  provisioner: ['version', 'orgId', 'deviceId', 'ownerAccountKeyId', 'rosterPin', 'connectionLabel', 'createdAt', 'signature'],
  sandbox: ['version', 'orgId', 'sandboxId', 'deviceId', 'provisionerDeviceId', 'revision', 'prevHash', 'rosterPin', 'assignee', 'projects',
    'spec', 'keepWorkspace', 'issuedAt', 'signerAccountKeyId', 'signature'],
  revocation: ['version', 'orgId', 'kind', 'subjectId', 'revokedAt', 'rosterRevision', 'signerAccountKeyId', 'signature'],
  account: ['userId', 'label', 'accountKeyId', 'accountPublicKey'],
  project: ['attachmentId', 'projectId', 'ceiling', 'requireApproval'],
  ceiling: ['threadAccess', 'workspaceAccess', 'canCreateThreads'],
  spec: ['preset', 'cpuMillis', 'memoryBytes', 'pids', 'nofile', 'image'],
};
/** For a record accepted now, no later than the verifier's clock plus the skew; stored records are not checked again. */
function notFuture(t: number, now: number, admission: 'new' | 'stored') {
  field(validTime(t));
  if (admission === 'new' && t > now + MAX_CLOCK_SKEW_MS) throw new OrgError('org_record_future');
}
/** `sandbox_record_conflict`; `handOffFork` when it is a validly signed second hand-off, which freezes hand-offs. */
export class SandboxConflict extends OrgError {
  constructor(readonly handOffFork: boolean) { super('sandbox_record_conflict'); }
}

/** P's owner must be an admin of the pinned revision and of the head; `createdAt` no later than `now` plus the skew. Answers the owner's roster entry, under whose key P's device certificate is checked. */
export async function verifyProvisionerIn(chain: VerifiedChain, d: ProvisionerDelegation, admission: 'new' | 'stored' = 'new', now = Date.now()) {
  if (d.version !== 1) throw new OrgError('org_record_version');
  field(exactKeys(d, RECORD_KEYS.provisioner));
  tooLarge(d);
  field(validUuid(d.orgId) && validToken(d.deviceId) && validB64(d.ownerAccountKeyId, 32) && pinShape(d.rosterPin) && validToken(d.connectionLabel));
  notFuture(d.createdAt, now, admission);
  grantGate(chain, d.orgId, admission);
  chain.checkPin(d.rosterPin);
  await verifyAdminSigned(chain, d.rosterPin.revision, d.ownerAccountKeyId, orgInputs.provisioner(d), d.signature, true);
  return rosterAdmin(chain.rosterAt(d.rosterPin.revision)!, d.ownerAccountKeyId)!;
}

/** A `sandbox` or `provisioner` revocation an admin signed: of the head when new; a stored one outlives its signer. */
async function verifyAdminRevocation(chain: VerifiedChain, r: OrgRevocation, admission: 'new' | 'stored', now: number) {
  if (r.version !== 1) throw new OrgError('org_record_version');
  field(exactKeys(r, RECORD_KEYS.revocation) && validUuid(r.orgId) && validRevision(r.rosterRevision));
  notFuture(r.revokedAt, now, admission);
  if (r.orgId !== chain.orgId) throw new OrgError('org_mismatch');
  await verifyAdminSigned(chain, r.rosterRevision, r.signerAccountKeyId, orgInputs.revocation(r), r.signature, admission === 'new');
}

/** A `provisioner` revocation: `subjectId` is the delegation's `provisionerHash`. Admit new ones with `'new'` (an admin of the head) and keep them as tombstones keyed by `(orgId, subjectId)`. */
export async function verifyProvisionerRevocationIn(chain: VerifiedChain, r: OrgRevocation, admission: 'new' | 'stored' = 'new', now = Date.now()) {
  field(r.kind === 'provisioner' && validB64(r.subjectId, 32));
  await verifyAdminRevocation(chain, r, admission, now);
}
/** Whether admitted `provisioner` tombstones end the delegation with `hash` in `orgId`. */
export const provisionerRevoked = (tombstones: OrgRevocation[], orgId: string, hash: string) =>
  tombstones.some((r) => r.kind === 'provisioner' && r.orgId === orgId && r.subjectId === hash);

/**
 * The org's one provisioner: the newest delegation that verifies with `admission` (`'new'`, the default, for
 * delegations from the relay, so the `createdAt` clock bound applies; `'stored'` for ones admitted before), that no
 * admitted tombstone ends and whose device `certified` accepts (its certificate under the owner's key); equal times
 * take the lower hash.
 */
export async function currentProvisioner(chain: VerifiedChain, delegations: ProvisionerDelegation[], tombstones: OrgRevocation[] = [],
  now = Date.now(), certified: (d: ProvisionerDelegation, owner: OrgAccount) => boolean | Promise<boolean> = () => true,
  admission: 'new' | 'stored' = 'new') {
  let best: { d: ProvisionerDelegation; hash: string } | null = null;
  for (const d of delegations) {
    let owner: OrgAccount;
    try { owner = await verifyProvisionerIn(chain, d, admission, now); } catch { continue; }
    const h = await provisionerHash(d);
    if (provisionerRevoked(tombstones, d.orgId, h) || !await certified(d, owner)) continue;
    if (!best || d.createdAt > best.d.createdAt || (d.createdAt === best.d.createdAt && h < best.hash)) best = { d, hash: h };
  }
  return best?.d ?? null;
}

const ceilingShape = (c: Ceiling) => exactKeys(c, RECORD_KEYS.ceiling) && (c.threadAccess === 'read' || c.threadAccess === 'control')
  && (c.workspaceAccess === 'none' || c.workspaceAccess === 'read' || c.workspaceAccess === 'write')
  && typeof c.canCreateThreads === 'boolean' && (!c.canCreateThreads || c.threadAccess === 'control');
// The environments limit validators' ranges, as in org.rs.
const specShape = (s: SandboxSpec) => {
  const keys = Object.keys(s);
  const baseKeys = RECORD_KEYS.spec;
  const extendedKeys = [...baseKeys, 'profile', 'allowTun'];
  const validShape = (keys.length === baseKeys.length && exactKeys(s, baseKeys))
    || (keys.length === extendedKeys.length && exactKeys(s, extendedKeys));
  if (!validShape) return false;
  if (s.profile !== undefined || s.allowTun !== undefined) {
    if (s.profile !== 'standard' && s.profile !== 'locked') return false;
    if (typeof s.allowTun !== 'boolean') return false;
    if (s.allowTun && s.profile !== 'standard') return false;
  }
  return (s.preset === 'small' || s.preset === 'medium' || s.preset === 'large')
    && Number.isInteger(s.cpuMillis) && s.cpuMillis >= 100 && s.cpuMillis <= 1024000
    && Number.isSafeInteger(s.memoryBytes) && s.memoryBytes >= 64 * 2 ** 20 && s.memoryBytes <= 2 ** 40
    && Number.isInteger(s.pids) && s.pids >= 16 && s.pids <= 65536
    && Number.isInteger(s.nofile) && s.nofile >= 64 && s.nofile <= 1048576 && validToken(s.image);
};

async function checkSandboxShape(r: SandboxRecord, admission: 'new' | 'stored', now: number) {
  if (r.version !== 1) throw new OrgError('org_record_version');
  field(exactKeys(r, RECORD_KEYS.sandbox) && exactKeys(r.assignee, RECORD_KEYS.account));
  tooLarge(r);
  field(validUuid(r.orgId) && validB64(r.sandboxId, 16) && validToken(r.deviceId));
  field(r.provisionerDeviceId === null ? r.spec === null : validToken(r.provisionerDeviceId) && r.spec !== null && specShape(r.spec));
  field(Number.isSafeInteger(r.revision) && r.revision >= 1);
  field(typeof r.keepWorkspace === 'boolean');
  field(r.revision === 1 ? r.prevHash === null : r.prevHash !== null && validB64(r.prevHash, 32));
  field(pinShape(r.rosterPin));
  await checkAccount(r.assignee);
  field(Array.isArray(r.projects) && r.projects.length <= MAX_SANDBOX_PROJECTS);
  r.projects.forEach((p, i) => {
    field(exactKeys(p, RECORD_KEYS.project) && validB64(p.attachmentId, 16) && validUuid(p.projectId) && ceilingShape(p.ceiling)
      && typeof p.requireApproval === 'boolean');
    field(r.projects.slice(0, i).every((q) => q.projectId !== p.projectId && q.attachmentId !== p.attachmentId));
  });
  notFuture(r.issuedAt, now, admission);
  field(validB64(r.signerAccountKeyId, 32));
}

/** The signer is an admin of the record's pinned revision and of the head. */
function adminSigner(chain: VerifiedChain, r: SandboxRecord) {
  const pinned = chain.rosterAt(r.rosterPin.revision);
  return !!pinned && !!rosterAdmin(pinned, r.signerAccountKeyId) && chain.isAdmin(r.signerAccountKeyId);
}

/** One admin-signed revision on its own (`verify_sandbox_record`). A hand-off verifies only after its predecessor. */
export async function verifySandboxRecordIn(chain: VerifiedChain, r: SandboxRecord, admission: 'new' | 'stored' = 'new', now = Date.now()) {
  await recordInner(chain, r, admission, now, true);
}
/** `gate: false` skips the org gate, for an assignee's revocation (it only narrows, so it counts in a frozen org). */
async function recordInner(chain: VerifiedChain, r: SandboxRecord, admission: 'new' | 'stored', now: number, gate: boolean) {
  await checkSandboxShape(r, admission, now);
  if (gate) grantGate(chain, r.orgId, admission);
  else if (r.orgId !== chain.orgId) throw new OrgError('org_mismatch');
  chain.checkPin(r.rosterPin);
  await verifyAdminSigned(chain, r.rosterPin.revision, r.signerAccountKeyId, orgInputs.sandbox(r), r.signature, true);
}

/** Gives the sandbox to another account key and changes nothing else (beyond the fields every revision changes and `keepWorkspace`). */
function onlyAssigneeDiffers(prev: SandboxRecord, next: SandboxRecord) {
  const rest = (r: SandboxRecord) => JSON.stringify([r.provisionerDeviceId, r.rosterPin.revision, r.rosterPin.rosterHash,
    r.projects.map((p) => [p.attachmentId, p.projectId, p.ceiling.threadAccess, p.ceiling.workspaceAccess, p.ceiling.canCreateThreads, p.requireApproval]),
    r.spec && [r.spec.preset, r.spec.cpuMillis, r.spec.memoryBytes, r.spec.pids, r.spec.nofile, r.spec.image]]);
  return prev.assignee.accountKeyId !== next.assignee.accountKeyId && rest(prev) === rest(next);
}
function sameSandbox(a: SandboxRecord, b: SandboxRecord) {
  if (a.orgId !== b.orgId || a.sandboxId !== b.sandboxId || a.deviceId !== b.deviceId) throw new OrgError('sandbox_record_mismatch');
}

/** `next` directly follows `prev`: next revision, `prevHash` naming it, admin-signed or a hand-off by `prev`'s assignee to another key. */
async function verifyNext(chain: VerifiedChain, prev: SandboxRecord, next: SandboxRecord, admission: 'new' | 'stored', now: number, gate: boolean) {
  await checkSandboxShape(next, admission, now);
  sameSandbox(prev, next);
  if (next.revision !== prev.revision + 1 || next.prevHash !== await sandboxRecordHash(prev)) throw new OrgError('sandbox_handoff_invalid');
  field(next.issuedAt >= prev.issuedAt);
  if (adminSigner(chain, next)) return recordInner(chain, next, admission, now, gate);
  if (next.signerAccountKeyId !== prev.assignee.accountKeyId) throw new OrgError('org_signer_not_admin');
  if (!onlyAssigneeDiffers(prev, next)) throw new OrgError('sandbox_handoff_invalid');
  if (gate) grantGate(chain, next.orgId, admission);
  chain.checkPin(next.rosterPin);
  await signatureOk(prev.assignee.accountPublicKey, orgInputs.sandbox(next), next.signature);
}

/** Whether `tombstones` (sandbox revocations accepted through `verifySandboxRevocationIn`, keyed by `(orgId, sandboxId)`) end the sandbox. */
export const sandboxRevoked = (tombstones: OrgRevocation[], orgId: string, sandboxId: string) =>
  tombstones.some((r) => r.kind === 'sandbox' && r.orgId === orgId && r.subjectId.includes('/') && r.subjectId.split('/')[0] === sandboxId);

/** Revisions oldest first from an admin-signed one, each directly following the one before; answers the newest (`verify_sandbox_history`). */
export async function verifySandboxHistory(chain: VerifiedChain, records: SandboxRecord[], tombstones: OrgRevocation[] = [], admission: 'new' | 'stored' = 'new', now = Date.now()) {
  return historyInner(chain, records, tombstones, admission, now, true);
}
async function historyInner(chain: VerifiedChain, records: SandboxRecord[], tombstones: OrgRevocation[], admission: 'new' | 'stored', now: number, gate: boolean) {
  const first = records[0];
  if (!first) throw new OrgError('org_record_invalid');
  if (records.length > MAX_SANDBOX_HISTORY) throw new OrgError('sandbox_history_full');
  if (sandboxRevoked(tombstones, first.orgId, first.sandboxId)) throw new OrgError('org_revoked');
  await recordInner(chain, first, admission, now, gate);
  for (let i = 1; i < records.length; i++) await verifyNext(chain, records[i - 1]!, records[i]!, admission, now, gate);
  return records.at(-1)!;
}

export type SandboxUpdate = { kind: 'unchanged' } | { kind: 'advanced'; history: SandboxRecord[]; handOffsFrozen: boolean };

/**
 * Offer `next` against the held `history`, verified again against the current chain (`verify_sandbox_update`).
 * Below the history is stale. At a held revision only an admin-signed record replaces the held one (against a held
 * admin record, only with a lower hash); a validly signed second hand-off throws `SandboxConflict(true)` and the holder
 * freezes hand-offs. A higher admin-signed revision starts a new history and lifts the freeze; otherwise a hand-off
 * must directly follow the head, while hand-offs are not frozen, within `MAX_SANDBOX_HISTORY`.
 */
export async function verifySandboxUpdate(chain: VerifiedChain, history: SandboxRecord[], next: SandboxRecord, tombstones: OrgRevocation[] = [],
  handOffsFrozen = false, admission: 'new' | 'stored' = 'new', now = Date.now()): Promise<SandboxUpdate> {
  const head = await verifySandboxHistory(chain, history, tombstones, admission, now);
  await checkSandboxShape(next, admission, now);
  sameSandbox(head, next);
  const first = history[0]!;
  if (next.revision < first.revision) throw new OrgError('sandbox_record_stale');
  const admin = adminSigner(chain, next);
  if (next.revision <= head.revision) {
    const k = next.revision - first.revision;
    const held = history[k]!;
    if (await sandboxRecordHash(next) === await sandboxRecordHash(held)) return { kind: 'unchanged' };
    const heldAdmin = adminSigner(chain, held);
    if (!admin) {
      if (!heldAdmin && k >= 1) {
        await verifyNext(chain, history[k - 1]!, next, admission, now, true);
        throw new SandboxConflict(true);
      }
      throw new SandboxConflict(false);
    }
    if (heldAdmin && await sandboxRecordHash(next) >= await sandboxRecordHash(held)) throw new SandboxConflict(false);
  }
  if (admin) {
    await verifySandboxRecordIn(chain, next, admission, now);
    return { kind: 'advanced', history: [next], handOffsFrozen: false };
  }
  if (next.revision !== head.revision + 1) throw new OrgError('sandbox_handoff_invalid');
  if (handOffsFrozen) throw new OrgError('sandbox_handoffs_frozen');
  await verifyNext(chain, head, next, admission, now, true);
  if (history.length + 1 > MAX_SANDBOX_HISTORY) throw new OrgError('sandbox_history_full');
  return { kind: 'advanced', history: [...history, next], handOffsFrozen: false };
}

/**
 * A `sandbox` revocation, subject `{sandboxId}/{revision}` (`verify_sandbox_revocation`): by an admin (of the head
 * when new), or by the assignee of the held head, naming its revision (no org gate, so it counts in a frozen org).
 * Once accepted it is a tombstone, even after a newer revision.
 */
export async function verifySandboxRevocationIn(chain: VerifiedChain, sandboxId: string, history: SandboxRecord[], r: OrgRevocation,
  admission: 'new' | 'stored' = 'new', now = Date.now()) {
  if (r.version !== 1) throw new OrgError('org_record_version');
  field(r.kind === 'sandbox');
  const match = /^([A-Za-z0-9_-]{22})\/([1-9][0-9]*)$/.exec(r.subjectId);
  const revision = match ? Number(match[2]) : NaN;
  field(!!match && validB64(match[1]!, 16) && Number.isSafeInteger(revision) && match[1] === sandboxId);
  const head = history.at(-1);
  const held = head && head.revision === revision && head.assignee.accountKeyId === r.signerAccountKeyId ? head : undefined;
  if (!held) return verifyAdminRevocation(chain, r, admission, now);
  field(exactKeys(r, RECORD_KEYS.revocation) && validUuid(r.orgId) && validRevision(r.rosterRevision));
  notFuture(r.revokedAt, now, admission);
  if (r.orgId !== chain.orgId) throw new OrgError('org_mismatch');
  if (!chain.rosterAt(r.rosterRevision)) throw new OrgError('roster_revision_unknown');
  await historyInner(chain, history, [], admission, now, false);
  if (history[0]!.sandboxId !== sandboxId) throw new OrgError('sandbox_record_mismatch');
  await signatureOk(held.assignee.accountPublicKey, orgInputs.revocation(r), r.signature);
}

/** What the provisioner and the relay check before they take a hand-off: the new assignee is one of `members` (current, confirmed keys). */
export function checkHandOffTarget(next: SandboxRecord, members: OrgAccount[]) {
  const a = next.assignee;
  if (!members.some((m) => m.userId === a.userId && m.accountKeyId === a.accountKeyId && m.accountPublicKey === a.accountPublicKey)) {
    throw new OrgError('sandbox_assignee_not_member');
  }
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

const orgDeviceAccessShape = (a: OrgDeviceAccess) => !!a && typeof a === 'object'
  && (a.threadAccess === 'read' || a.threadAccess === 'control')
  && (a.workspaceAccess === 'none' || a.workspaceAccess === 'read' || a.workspaceAccess === 'write')
  && typeof a.canCreateThreads === 'boolean' && typeof a.allowTerminal === 'boolean'
  && (!a.canCreateThreads || a.threadAccess === 'control')
  && (!a.allowTerminal || a.threadAccess === 'control');

/** Clamp a policy's requested org-device access to the owner's ceiling (`clamp_org_device_access`). */
export function clampOrgDeviceAccess(requested: OrgDeviceAccess, ceiling: OrgDeviceAccess): OrgDeviceAccess {
  const threadAccess = THREAD[Math.min(THREAD.indexOf(requested.threadAccess), THREAD.indexOf(ceiling.threadAccess))]!;
  return {
    threadAccess,
    workspaceAccess: FILES[Math.min(FILES.indexOf(requested.workspaceAccess), FILES.indexOf(ceiling.workspaceAccess))]!,
    canCreateThreads: requested.canCreateThreads && ceiling.canCreateThreads && threadAccess === 'control',
    allowTerminal: requested.allowTerminal && ceiling.allowTerminal && threadAccess === 'control',
  };
}

/** Fallback access when no admin policy is signed yet: allMembers read-only within ceiling, never terminal. */
export function defaultUnconfiguredOrgDeviceAccess(ceiling: OrgDeviceAccess): OrgDeviceAccess {
  return clampOrgDeviceAccess({ threadAccess: 'read', workspaceAccess: 'read', canCreateThreads: false, allowTerminal: false }, ceiling);
}

/** Compute a member's effective access on an org device (`org_device_member_effective_access`). */
export function orgDeviceMemberEffectiveAccess(
  device: Pick<OrgDeviceRecord, 'orgId' | 'orgDeviceId' | 'ceiling'>,
  policy: OrgDevicePolicyRecord | null | undefined,
  userId: string,
  isOrgMember: boolean,
  memberProjectIds: readonly string[] = [],
): OrgDeviceAccess | null {
  if (!isOrgMember) return null;
  if (!policy) return defaultUnconfiguredOrgDeviceAccess(device.ceiling);
  if (policy.orgId !== device.orgId || policy.orgDeviceId !== device.orgDeviceId) return null;
  const override = policy.overrides.find((o) => o.userId === userId);
  if (override?.deny) return null;
  const visible = policy.visibility === 'allMembers'
    || (policy.visibility === 'projects' && policy.projectIds.some((pid) => memberProjectIds.includes(pid)))
    || (policy.visibility === 'members' && policy.memberUserIds.includes(userId));
  if (!visible) return null;
  const requested: OrgDeviceAccess = {
    threadAccess: override?.threadAccess ?? policy.defaultAccess.threadAccess,
    workspaceAccess: override?.workspaceAccess ?? policy.defaultAccess.workspaceAccess,
    canCreateThreads: override?.canCreateThreads ?? policy.defaultAccess.canCreateThreads,
    allowTerminal: override?.allowTerminal ?? policy.defaultAccess.allowTerminal,
  };
  return clampOrgDeviceAccess(requested, device.ceiling);
}

export async function verifyOrgDevicePolicyIn(chain: VerifiedChain, p: OrgDevicePolicyRecord, admission: 'new' | 'stored' = 'new') {
  if (p.version !== 1) throw new OrgError('org_record_version');
  if (utf8(JSON.stringify(p)).length > MAX_POLICY_BYTES) throw new OrgError('org_record_too_large');
  field(validUuid(p.orgId) && validB64(p.orgDeviceId, 16));
  field(p.visibility === 'allMembers' || p.visibility === 'projects' || p.visibility === 'members');
  field(Array.isArray(p.projectIds) && p.projectIds.length <= MAX_POLICY_PROJECTS);
  field(p.visibility === 'projects' || p.projectIds.length === 0);
  p.projectIds.forEach((pid, i) => { field(validUuid(pid)); if (i > 0) field(p.projectIds[i - 1]! < pid); });
  field(Array.isArray(p.memberUserIds) && p.memberUserIds.length <= MAX_POLICY_MEMBERS);
  field(p.visibility === 'members' || p.memberUserIds.length === 0);
  p.memberUserIds.forEach((uid, i) => { field(validToken(uid)); if (i > 0) field(p.memberUserIds[i - 1]! < uid); });
  field(orgDeviceAccessShape(p.defaultAccess));
  field(Array.isArray(p.overrides) && p.overrides.length <= MAX_POLICY_OVERRIDES);
  p.overrides.forEach((o, i) => {
    field(validToken(o.userId) && typeof o.deny === 'boolean');
    if (o.deny) field(!o.threadAccess && !o.workspaceAccess && o.canCreateThreads == null && o.allowTerminal == null);
    if (i > 0) field(p.overrides[i - 1]!.userId < o.userId);
  });
  field(validTime(p.issuedAt) && validRevision(p.rosterRevision));
  grantGate(chain, p.orgId, admission);
  await verifyAdminSigned(chain, p.rosterRevision, p.signerAccountKeyId, orgInputs.orgDevicePolicy(p), p.signature, true);
}

/** Whether a policy's signer still counts (same rule as `certificateSignerCurrent`). */
export function policySignerCurrent(chain: VerifiedChain, p: OrgDevicePolicyRecord) {
  const key = p.signerAccountKeyId;
  const at = (n: number) => { const r = chain.rosterAt(n); return !!r && !!rosterAdmin(r, key); };
  if (!at(p.rosterRevision) || !chain.isAdmin(key)) return false;
  const fork = chain.forkedAt;
  if (fork === null) return true;
  return fork > 1 && at(fork - 1) && at(fork) && chain.forks.length > 0 && chain.forks.every((f) => !!rosterAdmin(f, key));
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
export const verifySandboxSignature = (r: SandboxRecord, signerPublicKey: string) =>
  r.version === 1 && verify(signerPublicKey, r.signature, orgInputs.sandbox(r));
export const verifyOrgDevice = (d: OrgDeviceRecord, ownerPublicKey: string) =>
  d.version === 1 && verify(ownerPublicKey, d.signature, orgInputs.orgDevice(d));
export const verifyOrgDevicePolicy = (p: OrgDevicePolicyRecord, adminPublicKey: string) =>
  p.version === 1 && verify(adminPublicKey, p.signature, orgInputs.orgDevicePolicy(p));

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
/** P's owner designates P as the org's provisioner. */
export async function signProvisioner(signer: OrgSigner, fields: Omit<Unsigned<ProvisionerDelegation>, 'ownerAccountKeyId'>): Promise<ProvisionerDelegation> {
  const d: Unsigned<ProvisionerDelegation> = { ...fields, ownerAccountKeyId: signer.accountKeyId };
  return { version: 1, ...d, signature: await signer.sign(orgInputs.provisioner(d)) };
}
/** A sandbox revision, signed by an admin, or by the previous revision's assignee for a hand-off. */
export async function signSandboxRecord(signer: OrgSigner, fields: Omit<Unsigned<SandboxRecord>, 'signerAccountKeyId'>): Promise<SandboxRecord> {
  const r: Unsigned<SandboxRecord> = { ...fields, signerAccountKeyId: signer.accountKeyId };
  return { version: 1, ...r, signature: await signer.sign(orgInputs.sandbox(r)) };
}
/** The assignee's hand-off: the next revision of `held` (named in `prevHash`) with only another assignee. */
export async function handOffSandbox(signer: OrgSigner, held: SandboxRecord, assignee: OrgAccount, now = Date.now(), keepWorkspace = false) {
  const { orgId, sandboxId, deviceId, provisionerDeviceId, rosterPin, projects, spec } = held;
  return signSandboxRecord(signer, { orgId, sandboxId, deviceId, provisionerDeviceId, revision: held.revision + 1, prevHash: await sandboxRecordHash(held),
    rosterPin, assignee, projects, spec, keepWorkspace, issuedAt: Math.max(now, held.issuedAt) });
}
/** An org-level device record, signed by the device owner's account key. */
export async function signOrgDevice(signer: OrgSigner, fields: Omit<Unsigned<OrgDeviceRecord>, 'ownerAccountKeyId'>): Promise<OrgDeviceRecord> {
  const d: Unsigned<OrgDeviceRecord> = { ...fields, ownerAccountKeyId: signer.accountKeyId };
  return { version: 1, ...d, signature: await signer.sign(orgInputs.orgDevice(d)) };
}
/** An org-level device policy record, signed by an org admin (sorts lists into canonical order). */
export async function signOrgDevicePolicy(signer: OrgSigner, fields: Omit<Unsigned<OrgDevicePolicyRecord>, 'signerAccountKeyId'>): Promise<OrgDevicePolicyRecord> {
  const sortUnique = (xs: string[]) => [...new Set(xs)].sort();
  const overrides = [...fields.overrides]
    .sort((a, b) => (a.userId < b.userId ? -1 : a.userId > b.userId ? 1 : 0))
    .map((o) => o.deny
      ? { userId: o.userId, deny: true, threadAccess: null, workspaceAccess: null, canCreateThreads: null, allowTerminal: null }
      : {
          userId: o.userId,
          deny: false,
          threadAccess: o.threadAccess ?? null,
          workspaceAccess: o.workspaceAccess ?? null,
          canCreateThreads: o.canCreateThreads ?? null,
          allowTerminal: o.allowTerminal ?? null,
        });
  const p: Unsigned<OrgDevicePolicyRecord> = {
    ...fields,
    projectIds: fields.visibility === 'projects' ? sortUnique(fields.projectIds) : [],
    memberUserIds: fields.visibility === 'members' ? sortUnique(fields.memberUserIds) : [],
    overrides,
    signerAccountKeyId: signer.accountKeyId,
  };
  return { version: 1, ...p, signature: await signer.sign(orgInputs.orgDevicePolicy(p)) };
}
/** A new sandbox, org device, or attachment ID: B64 of 16 random bytes (a detached ID is never reused). */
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
