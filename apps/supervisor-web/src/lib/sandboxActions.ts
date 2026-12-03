// What an admin's or an assignee's browser does with org sandboxes
// (docs/sandboxes.md#web): verify what the relay serves against the pinned
// roster chain, build and sign every record only from the reader's choices,
// send it to the relay and to the provisioner (P) over the encrypted device
// channel, and finish an assignee's setup with P's escrowed enrolment secret.
// A device token never passes through here: the relay hands it to P only.
import { currentAccount, requireUnlock } from './accountVault';
import { deviceRequest, fetchRelayPortal, isConnectionError } from './api';
import { completeDeviceEnrollment, EnrollmentIdentityChangeError, type EnrollmentIdentityReplacement } from './deviceEnrollment';
import { fetchEnvironments, saveEnvironmentConnection, type EnvironmentConnectionDto } from './environmentApi';
import { listPendingEnrollments, savePending, type PendingEnrollment } from './pendingEnrollmentStore';
import { loadOrgTrust, memberAccount } from './orgActions';
import { type OrgMember, type OrgStateRecord } from './orgApi';
import {
  newAttachmentId, provisionerHash, provisionerRevoked, rosterAdmin, sandboxRecordHash, verifyProvisionerRevocationIn, verifySandboxSignature, sandboxSubject, signProvisioner, signRevocation, signSandboxRecord,
  handOffSandbox as signHandOff, verifyMembershipIn, verifyProvisionerIn, verifySandboxHistory, VerifiedChain,
  type Ceiling, type MembershipCertificate, type OrgRevocation, type OrgAccount, type OrgSigner, type ProvisionerDelegation, type SandboxPreset, type SandboxPrivilegeProfile, type SandboxProject, type SandboxRecord, type SandboxSpec,
} from './orgProtocol';
import { signableChain } from './projectActions';
import { relayOrigin } from './relayOrigin';
import { announceSandboxesChanged, provisionerApi, sandboxApi, type OrgProvisioner, type ProvisionedSandbox, type SandboxView } from './sandboxApi';
import { pinInviteOwner } from './sharedDeviceTrust';
import { unlockCause } from './unlockCause';

const fail = (code: string) => Object.assign(new Error(code), { code });
const signer = (): Promise<OrgSigner> => requireUnlock('org-sign', unlockCause('action', { action: 'org-sign' }));
const done = <T>(value: T) => { announceSandboxesChanged(); return value; };

// ---------------------------------------------------------------------------
// Sizes (docs/sandboxes.md#dokploy-provider). The connection's caps may lower them on P.

const GIB = 2 ** 30;
export const SANDBOX_PRESETS: Record<SandboxPreset, Omit<SandboxSpec, 'preset' | 'image' | 'profile' | 'allowTun'>> = {
  small: { cpuMillis: 2000, memoryBytes: 4 * GIB, pids: 4096, nofile: 65536 },
  medium: { cpuMillis: 4000, memoryBytes: 8 * GIB, pids: 4096, nofile: 65536 },
  large: { cpuMillis: 8000, memoryBytes: 16 * GIB, pids: 4096, nofile: 65536 },
};
/** The connection's caps, when the provisioner's owner can read them: P would lower the limits to them anyway. */
export interface SandboxCaps { cpuMillis: number; memoryBytes: number }
export const sandboxSpec = (
  preset: SandboxPreset,
  image: string,
  caps?: SandboxCaps | null,
  profile?: SandboxPrivilegeProfile,
  allowTun?: boolean,
): SandboxSpec => {
  const size = SANDBOX_PRESETS[preset];
  const resolvedProfile = profile ?? 'standard';
  const resolvedTun = resolvedProfile === 'standard' ? Boolean(allowTun) : false;
  return {
    preset,
    ...size,
    ...(caps ? { cpuMillis: Math.max(100, Math.min(size.cpuMillis, caps.cpuMillis)), memoryBytes: Math.max(64 * 2 ** 20, Math.min(size.memoryBytes, caps.memoryBytes)) } : {}),
    image: image.trim(),
    ...(profile !== undefined || allowTun !== undefined ? { profile: resolvedProfile, allowTun: resolvedTun } : {}),
  };
};
/** The image a provisioner of this runtime version deploys by default. */
export const defaultSandboxImage = (version: string) => `ghcr.io/dufangshi/pockymoe-sandbox:${version}`;
/** An explicit tag other than `latest`, or a digest, as the provider requires. */
export const validSandboxImage = (image: string) => {
  const v = image.trim();
  if (!v || v.length > 256 || /\s|[\u0000-\u001f]/.test(v)) return false;
  if (v.includes('@sha256:')) return true;
  const tag = v.slice(v.lastIndexOf('/') + 1).split(':')[1];
  return !!tag && tag !== 'latest';
};

// ---------------------------------------------------------------------------
// Trust

/** The verified chain to sign over, or why not. */
async function context(orgId: string) {
  const { state, trust } = await loadOrgTrust(orgId);
  return { state, trust, chain: signableChain(trust) };
}
async function adminContext(orgId: string) {
  const me = await signer();
  const ctx = await context(orgId);
  if (!ctx.chain.isAdmin(me.accountKeyId)) throw fail('not_admin_here');
  return { ...ctx, me };
}

/**
 * Before this browser talks to P: the delegation must verify against the
 * verified chain (its owner an admin of the pin and the head), and P's
 * device certificate must then verify under that owner's key. The owner's
 * key is pinned for P, so the transport's certificate check
 * (`verifySharedDevice`) accepts nothing else (design §4.3 step 3).
 */
export async function trustProvisioner(chain: VerifiedChain, provisioner: Pick<OrgProvisioner, 'deviceId' | 'delegation'> | null, revocations: OrgRevocation[] = []) {
  if (!provisioner) throw fail('no_provisioner');
  const d = provisioner.delegation;
  if (d.deviceId !== provisioner.deviceId) throw fail('provisioner_untrusted');
  let owner: OrgAccount;
  try { owner = await verifyProvisionerIn(chain, d, 'stored'); } catch { throw fail('provisioner_untrusted'); }
  if (!chain.isAdmin(owner.accountKeyId)) throw fail('provisioner_untrusted');
  // A verified `provisioner` revocation of this delegation ends it, whatever the relay still lists.
  const hash = await provisionerHash(d);
  for (const r of revocations) {
    if (r.kind !== 'provisioner' || r.subjectId !== hash) continue;
    try { await verifyProvisionerRevocationIn(chain, r, 'stored'); } catch { continue; }
    if (provisionerRevoked([r], d.orgId, hash)) throw fail('provisioner_inactive');
  }
  const me = await currentAccount();
  if (me?.accountKeyId !== owner.accountKeyId) await pinInviteOwner(d.deviceId, owner.accountKeyId);
  return d.deviceId;
}

/** The sandbox's held head, verified against the chain; `null` when the history no longer verifies (its admin was removed). */
export async function verifiedHead(chain: VerifiedChain, view: Pick<SandboxView, 'history'>) {
  if (!view.history.length) return null;
  try { return await verifySandboxHistory(chain, view.history, [], 'stored'); } catch { return null; }
}

/**
 * The provisioner for one sandbox: trusted as above, and the one its verified
 * head names (`provisionerDeviceId`). Without a verified head (its admin was
 * removed) only the delegation counts, so an admin can still stop or delete it.
 */
async function provisionerFor(chain: VerifiedChain, state: OrgStateRecord, view: SandboxView, provisioner: OrgProvisioner | null) {
  const p = await trustProvisioner(chain, provisioner, state.provisionerRevocations ?? []);
  const head = await verifiedHead(chain, view);
  if (head && head.provisionerDeviceId !== p) throw fail('provisioner_mismatch');
  return p;
}

/**
 * A provisioner request that may wait: only an unreachable provisioner (offline,
 * no answer) means "it acts later" (it also takes records and revocations from
 * org state). A refusal or a trust failure is the reader's to see.
 */
async function laterIfOffline(work: () => Promise<unknown>) {
  try { await work(); return true; }
  catch (error) { if (isConnectionError(error)) return false; throw error; }
}

/**
 * Every record of a history whose signatures verify at their pins, without the
 * head-admin rule: the last resort when the signing admin was removed. The
 * admin then signs over a base that someone in the org did sign, with a warning.
 */
async function signedHistoryHead(chain: VerifiedChain, history: SandboxRecord[]) {
  let previous: SandboxRecord | null = null;
  for (const r of history) {
    const pinned = chain.rosterAt(r.rosterPin.revision);
    const admin = pinned && rosterAdmin(pinned, r.signerAccountKeyId);
    const key = admin ? admin.accountPublicKey : previous && r.signerAccountKeyId === previous.assignee.accountKeyId ? previous.assignee.accountPublicKey : null;
    let valid = false;
    try { valid = !!key && await verifySandboxSignature(r, key); } catch { valid = false; }
    if (!valid) return null;
    if (previous && (r.revision !== previous.revision + 1 || r.prevHash !== await sandboxRecordHash(previous))) return null;
    previous = r;
  }
  return previous;
}

/** What a reassignment signs over, and where it came from (`signatures`: only the signatures verify; warn). */
export interface ReassignBase { head: SandboxRecord; source: 'provisioner' | 'relay' | 'signatures' }

/**
 * The base of an admin's next revision: the provisioner's own held history when
 * it can be asked and verifies, else the relay's verified history, else a
 * history whose signatures verify at their pins. Never the relay's copy unchecked.
 */
export async function reassignBase(view: SandboxView, provisioner: OrgProvisioner | null): Promise<ReassignBase> {
  const { trust } = await loadOrgTrust(view.orgId);
  const chain = trust.chain;
  if (!chain) throw fail('chain_invalid');
  const held = await provisionedSandbox(chain, provisioner, view.id).catch(() => null);
  const fromP = held?.history?.length ? await verifiedHead(chain, { history: held.history }) : null;
  if (fromP && fromP.sandboxId === view.id) return { head: fromP, source: 'provisioner' };
  const fromRelay = await verifiedHead(chain, view);
  if (fromRelay) return { head: fromRelay, source: 'relay' };
  const signed = await signedHistoryHead(chain, view.history);
  if (signed && signed.sandboxId === view.id) return { head: signed, source: 'signatures' };
  throw fail('chain_invalid');
}

// ---------------------------------------------------------------------------
// The provisioner

/**
 * The owner of a device with a Dokploy connection designates it for an org
 * (design §6): the connection gets the `sandboxes` purpose if it lacks it,
 * the device takes the delegation first, then the relay. If the relay
 * refuses, the device drops it again so the two agree.
 */
export async function designateProvisioner(orgId: string, deviceId: string, connection: EnvironmentConnectionDto) {
  const { state, chain, me } = await adminContext(orgId);
  const account = await currentAccount();
  if (!account || account.accountKeyId !== me.accountKeyId) throw fail('account_key_changed');
  const purposes = connection.purposes ?? ['environments'];
  if (!purposes.includes('sandboxes')) {
    const { id, configured: _configured, ...fields } = connection;
    await saveEnvironmentConnection(id, { ...fields, purposes: [...purposes, 'sandboxes'] }, deviceId);
  }
  const delegation = await signProvisioner(me, { orgId, deviceId, rosterPin: chain.headPin, connectionLabel: connection.name.trim() || connection.id, createdAt: Date.now() });
  await provisionerApi.designate(deviceId, { delegation, rosters: state.rosters, connectionId: connection.id });
  try { return done(await sandboxApi.designate(orgId, delegation)); }
  catch (error) { await provisionerApi.undesignate(deviceId).catch(() => {}); throw error; }
}

/** An admin ends the org's provisioner; its owner's browser also drops it on the device. */
export async function removeProvisioner(orgId: string, provisioner: OrgProvisioner) {
  const { chain, me } = await adminContext(orgId);
  // Revoke only a delegation that verifies and names the device the reader was shown.
  if (provisioner.delegation.deviceId !== provisioner.deviceId) throw fail('provisioner_untrusted');
  try { await verifyProvisionerIn(chain, provisioner.delegation, 'stored'); } catch { throw fail('provisioner_untrusted'); }
  const revocation = await signRevocation(me, { orgId, kind: 'provisioner', subjectId: await provisionerHash(provisioner.delegation), revokedAt: Math.max(Date.now(), provisioner.delegation.createdAt + 1), rosterRevision: chain.head.revision });
  await sandboxApi.undesignate(orgId, revocation);
  if (provisioner.delegation.ownerAccountKeyId === me.accountKeyId) await provisionerApi.undesignate(provisioner.deviceId).catch(() => {});
  return done(true);
}

/** The version a provisioner I own runs, to name its default image; `null` when I cannot ask. */
export async function provisionerVersion(provisioner: OrgProvisioner | null) {
  const me = await currentAccount().catch(() => null);
  if (!provisioner || !provisioner.online || provisioner.delegation.ownerAccountKeyId !== me?.accountKeyId) return null;
  try { return (await deviceRequest<{ runningVersion?: string }>(provisioner.deviceId, 'api/management/supervisor', { cache: 'no-store' })).runningVersion ?? null; }
  catch { return null; }
}

/**
 * The caps of the Dokploy connection P deploys through, when I own P (only the
 * owner reads its connections); `null` otherwise. The window shows the limits
 * a preset gets under them, and the record is signed with those.
 */
export async function provisionerCaps(provisioner: OrgProvisioner | null): Promise<SandboxCaps | null> {
  const me = await currentAccount().catch(() => null);
  if (!provisioner || !provisioner.online || provisioner.delegation.ownerAccountKeyId !== me?.accountKeyId) return null;
  try {
    const [{ connections }, held] = await Promise.all([fetchEnvironments(provisioner.deviceId), provisionerApi.list(provisioner.deviceId)]);
    const connection = connections.find((c) => c.id === held.provisioner?.connectionId);
    return connection ? { cpuMillis: Math.round(connection.cpuLimit * 1000), memoryBytes: connection.memoryLimitBytes } : null;
  } catch { return null; }
}

/** What P holds for one sandbox, or `null` (P offline, not trusted, or it does not hold it). */
export async function provisionedSandbox(chain: VerifiedChain, provisioner: OrgProvisioner | null, sandboxId: string): Promise<ProvisionedSandbox | null> {
  if (!provisioner?.online) return null;
  const deviceId = await trustProvisioner(chain, provisioner);
  return (await provisionerApi.list(deviceId)).sandboxes.find((s) => s.sandboxId === sandboxId) ?? null;
}

// ---------------------------------------------------------------------------
// Creating

export interface NewSandbox {
  name: string;
  /** The provisioner's connection caps, where known (`provisionerCaps`). */
  caps?: SandboxCaps | null;
  member: OrgMember;
  projects: { projectId: string; ceiling: Ceiling; requireApproval: boolean }[];
  preset: SandboxPreset;
  image: string;
  profile?: SandboxPrivilegeProfile;
  allowTun?: boolean;
}
export type CreateStep = 'relay' | 'sign' | 'provisioner';

const normalCeiling = (c: Ceiling): Ceiling => ({ ...c, canCreateThreads: c.canCreateThreads && c.threadAccess === 'control' });
const webOrigin = () => globalThis.location?.origin;

/** The record P is sent with a new sandbox; it carries no token (the relay delivers that to P). */
const createBody = (record: SandboxRecord, state: OrgStateRecord, name: string) => {
  const origin = webOrigin();
  return { record, rosters: state.rosters, relayUrl: relayOrigin(), ...(origin && /^https?:/.test(origin) ? { webOrigin: origin } : {}), name };
};

/**
 * An admin creates a sandbox (design §6): the relay allocates its device
 * (owner = the assignee), the admin signs revision 1 over the verified head,
 * the relay stores it, and P gets it over the encrypted channel. If P is not
 * reachable, the sandbox waits there ("Send to provisioner").
 */
export async function createSandbox(orgId: string, input: NewSandbox, provisioner: OrgProvisioner | null, onStep: (step: CreateStep) => void = () => {}) {
  const { state, chain, me } = await adminContext(orgId);
  const p = await trustProvisioner(chain, provisioner, state.provisionerRevocations ?? []);
  const assignee = await memberAccount(input.member);
  const image = input.image.trim();
  const caps = input.caps ?? null;
  if (!validSandboxImage(image)) throw fail('org_record_invalid');
  onStep('relay');
  const id = newAttachmentId();
  const created = await sandboxApi.create(orgId, { id, name: input.name.trim(), assigneeUserId: assignee.userId, provider: 'dokploy' });
  // The relay picks the device ID: never sign one that names a device I own or another sandbox's.
  const [portal, listed] = await Promise.all([fetchRelayPortal().catch(() => null), sandboxApi.list(orgId).catch(() => null)]);
  if (portal?.devices?.some((d) => d.id === created.deviceId) || listed?.sandboxes.some((s) => s.id !== id && s.deviceId === created.deviceId)) throw fail('sandbox_device_mismatch');
  onStep('sign');
  const projects: SandboxProject[] = input.projects.map((x) => ({ attachmentId: newAttachmentId(), projectId: x.projectId, ceiling: normalCeiling(x.ceiling), requireApproval: x.requireApproval }));
  const profile: SandboxPrivilegeProfile = input.profile ?? 'standard';
  const allowTun = profile === 'standard' ? Boolean(input.allowTun) : false;
  const record = await signSandboxRecord(me, {
    orgId, sandboxId: id, deviceId: created.deviceId, provisionerDeviceId: p, revision: 1, prevHash: null, rosterPin: chain.headPin,
    assignee, projects, spec: sandboxSpec(input.preset, image, caps, profile, allowTun), keepWorkspace: false, issuedAt: Date.now(),
  });
  const stored = await sandboxApi.putRecord(id, record);
  onStep('provisioner');
  let sentToProvisioner = true;
  try { await provisionerApi.create(p, createBody(record, state, input.name.trim())); }
  catch { sentToProvisioner = false; }
  return done({ sandbox: stored.sandbox, sentToProvisioner });
}

/** P does not hold a sandbox the relay has (it was offline at creation, or it is a new provisioner): send its history. */
export async function sendToProvisioner(view: SandboxView, provisioner: OrgProvisioner | null) {
  const { state, chain } = await context(view.orgId);
  // Only a history that verifies goes to P (it checks it too).
  const head = await verifiedHead(chain, view);
  if (!head) throw fail('chain_invalid');
  const p = await provisionerFor(chain, state, view, provisioner);
  // The whole history, so a head that is a hand-off is taken too (a new provisioner adopting it).
  await provisionerApi.create(p, { ...createBody(head, state, view.name), ...(view.history.length > 1 ? { history: view.history } : {}) });
  return done(true);
}

// ---------------------------------------------------------------------------
// Lifecycle

export async function sandboxLifecycle(view: SandboxView, provisioner: OrgProvisioner | null, action: 'start' | 'stop' | 'rebuild') {
  const { state, trust } = await loadOrgTrust(view.orgId);
  if (!trust.chain) throw fail('chain_invalid');
  const p = await provisionerFor(trust.chain, state, view, provisioner);
  return done(await provisionerApi.lifecycle(p, view.id, action));
}

// ---------------------------------------------------------------------------
// Reassigning

/**
 * An admin's next revision over a verified base (`reassignBase`): another
 * assignee and the signed repository choice, the head pin moved to the
 * verified head. Signed once; `submitRecord` may then be retried.
 */
export async function signReassign(view: SandboxView, base: ReassignBase, member: OrgMember, keepWorkspace: boolean) {
  const { chain, me } = await adminContext(view.orgId);
  const assignee = await memberAccount(member);
  const head = base.head;
  if (head.sandboxId !== view.id) throw fail('sandbox_record_mismatch');
  if (assignee.accountKeyId === head.assignee.accountKeyId) throw fail('sandbox_handoff_invalid');
  const { orgId, sandboxId, deviceId, provisionerDeviceId, projects, spec } = head;
  return signSandboxRecord(me, { orgId, sandboxId, deviceId, provisionerDeviceId, revision: head.revision + 1, prevHash: await sandboxRecordHash(head),
    rosterPin: chain.headPin, assignee, projects, spec, keepWorkspace, issuedAt: Math.max(Date.now(), head.issuedAt) });
}

/**
 * Store a signed revision (an admin's reassignment or the assignee's hand-off)
 * on the relay and send it to P. The relay swaps the device's owner and rotates
 * its token (to P only); P starts a fresh state volume for the new key and
 * keeps the repositories only as the signed `keepWorkspace` says. Safe to call
 * again with the same record after a failure or a re-sign-in.
 */
export async function submitRecord(view: SandboxView, record: SandboxRecord, provisioner: OrgProvisioner | null, memberships: MembershipCertificate[] = []) {
  const { state, trust } = await loadOrgTrust(view.orgId);
  if (!trust.chain) throw fail('chain_invalid');
  const chain = trust.chain;
  const stored = await sandboxApi.putRecord(view.id, record);
  const sentToProvisioner = await laterIfOffline(async () => provisionerApi.putRecord(
    await provisionerFor(chain, state, { ...view, history: stored.sandbox?.history ?? view.history }, provisioner), view.id,
    { record, rosters: state.rosters, ...(memberships.length ? { memberships } : {}) }));
  return done({ sandbox: stored.sandbox, sentToProvisioner });
}

/** Sign and send an admin reassignment (tests and one-shot callers). */
export async function reassignSandbox(view: SandboxView, member: OrgMember, keepWorkspace: boolean, provisioner: OrgProvisioner | null) {
  const record = await signReassign(view, await reassignBase(view, provisioner), member, keepWorkspace);
  return submitRecord(view, record, provisioner);
}

/** Someone the assignee may hand the sandbox to: an org member whose key an admin signed into a membership certificate. */
export interface HandOffTarget { account: OrgAccount; certificate: MembershipCertificate | null }

/**
 * Members the assignee can name: the relay gives members' keys only to admins,
 * so the keys come from membership certificates that verify against the chain
 * (signed by an admin). The relay and P still check the target is a current member.
 */
export async function handOffTargets(orgId: string): Promise<HandOffTarget[]> {
  const [{ state, trust }, me] = await Promise.all([loadOrgTrust(orgId), currentAccount()]);
  if (!trust.chain) return [];
  const byUser = new Map<string, HandOffTarget>();
  for (const c of state.memberships ?? []) {
    try { await verifyMembershipIn(trust.chain, c, 'stored'); } catch { continue; }
    if (c.member.userId === me?.userId || c.member.accountKeyId === me?.accountKeyId) continue;
    const held = byUser.get(c.member.userId);
    if (!held || !held.certificate || held.certificate.issuedAt < c.issuedAt) byUser.set(c.member.userId, { account: c.member, certificate: c });
  }
  // Admins are members too, with keys from the verified roster itself.
  for (const a of trust.chain.head.admins) if (a.userId !== me?.userId && !byUser.has(a.userId)) byUser.set(a.userId, { account: a, certificate: null });
  return [...byUser.values()].sort((a, b) => a.account.label.localeCompare(b.account.label));
}

/**
 * The assignee's hand-off: the next revision of the verified head, only the
 * assignee and the signed choice to keep the repositories (or start fresh)
 * changed, signed by them. Signed once; `submitRecord` may be retried.
 */
export async function signHandOffRecord(view: SandboxView, target: HandOffTarget, keepWorkspace: boolean) {
  const me = await signer();
  const { trust } = await loadOrgTrust(view.orgId);
  if (!trust.chain) throw fail('chain_invalid');
  const head = await verifiedHead(trust.chain, view);
  if (!head) throw fail('chain_invalid');
  if (head.assignee.accountKeyId !== me.accountKeyId) throw fail('not_assignee');
  if (view.handOffsFrozen) throw fail('sandbox_handoffs_frozen');
  return signHandOff(me, head, target.account, Date.now(), keepWorkspace);
}

/** Sign and send a hand-off (tests and one-shot callers). */
export async function handOffSandbox(view: SandboxView, target: HandOffTarget, keepWorkspace: boolean, provisioner: OrgProvisioner | null) {
  const record = await signHandOffRecord(view, target, keepWorkspace);
  return submitRecord(view, record, provisioner, target.certificate ? [target.certificate] : []);
}

// ---------------------------------------------------------------------------
// Closing and deleting

/**
 * Delete (admin) or close (assignee): a `sandbox` revocation of the verified
 * head's revision. An admin's also deletes both volumes on P; the assignee's
 * stops the container and keeps them, until an admin deletes the data.
 * P gets it first, while the relay still forwards the assignee's requests
 * to P (it stops once the sandbox is deleted there); an unreachable P takes
 * it from org state later. A refusal stops here, before the relay.
 */
export async function revokeSandbox(view: SandboxView, provisioner: OrgProvisioner | null) {
  const me = await signer();
  const { state, trust } = await loadOrgTrust(view.orgId);
  if (!trust.chain) throw fail('chain_invalid');
  const chain = trust.chain;
  const admin = chain.isAdmin(me.accountKeyId);
  // The assignee revokes the verified head only; an admin may end one whose signing admin left.
  const head = await verifiedHead(chain, view) ?? (admin ? await signedHistoryHead(chain, view.history) : null);
  if (!admin && head?.assignee.accountKeyId !== me.accountKeyId) throw fail('not_assignee');
  const revocation = await signRevocation(me, { orgId: view.orgId, kind: 'sandbox', subjectId: sandboxSubject(view.id, Math.max(head?.revision ?? 1, 1)),
    revokedAt: Math.max(Date.now(), (head?.issuedAt ?? 0) + 1), rosterRevision: chain.head.revision });
  const sentToProvisioner = await laterIfOffline(async () => provisionerApi.remove(await provisionerFor(chain, state, view, provisioner), view.id, { revocation }));
  await sandboxApi.remove(view.id, revocation);
  return done({ admin, sentToProvisioner });
}

/**
 * An admin deletes the volumes of a sandbox its assignee closed. Nothing is
 * signed (P checks the caller is an admin of its org), so no password is asked.
 */
export async function deleteSandboxData(view: SandboxView, provisioner: OrgProvisioner | null) {
  const [{ state, trust }, me] = await Promise.all([loadOrgTrust(view.orgId), currentAccount()]);
  if (!trust.chain) throw fail('chain_invalid');
  if (!me || !trust.chain.isAdmin(me.accountKeyId)) throw fail('not_admin_here');
  return done(await provisionerApi.remove(await provisionerFor(trust.chain, state, view, provisioner), view.id, { deleteVolumes: true }));
}

// ---------------------------------------------------------------------------
// Finish setup (design §4.3)

/** The assignee has not enrolled the sandbox yet: their browser must sign its device certificate. */
export const needsSetup = (view: SandboxView, me: { userId: string; accountKeyId: string | null }) =>
  !view.deletedAt && !view.enrolled && !!view.record && view.assignee?.userId === me.userId
  && (!me.accountKeyId || view.assigneeAccountKeyId === me.accountKeyId) && !['closed', 'deleted'].includes(view.providerState);

/**
 * The assignee finishes setup: P releases the escrowed enrolment secret only
 * to the head's assignee key; with it the existing enrolment runs against the
 * sandbox (MAC check, then the device certificate, one password prompt if the
 * unlock window is closed), and P drops the secret. `replacement` confirms a
 * new identity for a sandbox this account enrolled before (it came back).
 */
export async function finishSandboxSetup(view: SandboxView, provisioner: OrgProvisioner | null, replacement?: EnrollmentIdentityReplacement) {
  const { state, trust } = await loadOrgTrust(view.orgId);
  if (!trust.chain) throw fail('chain_invalid');
  const account = await currentAccount();
  if (!account) throw fail('account_missing');
  const head = await verifiedHead(trust.chain, view);
  if (!head || head.assignee.accountKeyId !== account.accountKeyId) throw fail('not_assignee');
  if (head.deviceId !== view.deviceId) throw fail('sandbox_device_mismatch');
  const p = await provisionerFor(trust.chain, state, view, provisioner);
  const escrow = await provisionerApi.enrollment(p, view.id);
  if (escrow.deviceId !== view.deviceId) throw fail('sandbox_device_mismatch');
  const existing = (await listPendingEnrollments(account)).find((x) => x.deviceId === view.deviceId) ?? null;
  const pending: PendingEnrollment = existing && existing.enrollSecret === escrow.enrollSecret ? existing
    : { deviceId: view.deviceId, userId: account.userId, accountKeyId: account.accountKeyId, createdAt: Date.now(), enrollSecret: escrow.enrollSecret };
  if (pending !== existing && !(await savePending(pending, existing))) throw fail('enrollment_failed');
  const completed = await completeDeviceEnrollment(pending, view.online, replacement);
  if (!completed) throw fail(view.online ? 'enrollment_failed' : 'sandbox_offline');
  await provisionerApi.enrolled(p, view.id).catch(() => {});
  return done(true);
}
export { EnrollmentIdentityChangeError };
