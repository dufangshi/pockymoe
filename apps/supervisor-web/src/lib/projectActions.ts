// What a device owner's browser does with projects (docs/orgs-and-projects.md#the-web):
// sign attachments and approvals with the account key, pinned to the roster
// head this browser verified, send them to the relay and install them on the
// device, and undo the relay's half when the device refuses.
import { currentAccount, pinOrgRoster, requireUnlock } from './accountVault';
import { unlockCause } from './unlockCause';
import { isProtectedSharingDevice } from './sharedDeviceTrust';
import { loadOrgTrust, trusted, type OrgTrust } from './orgActions';
import { orgApi, type OrgStateRecord } from './orgApi';
import {
  certificateSignerCurrent, membershipHash, narrows, newAttachmentId, OrgError, rosterHash, signApproval, signAttachment, VerifiedChain, verifyMembershipIn,
  type Attachment, type Ceiling, type OrgSigner, type Roster, type RosterPin,
} from './orgProtocol';
import { announceProjectsChanged, errorCode, projectApi, type AttachmentMember, type DeviceInstall, type StoredAttachment } from './projectApi';

const fail = (code: string) => Object.assign(new Error(code), { code });
const signer = (): Promise<OrgSigner> => requireUnlock('project-attach', unlockCause('action', { action: 'project-attach' }));

/** What the owner chose: where, how much and for how long. */
export interface AttachChoice {
  orgId: string; projectId: string;
  /** `device`, or one attachment per listed workspace. */
  scope: 'device' | 'workspace';
  workspaces: { id: string; label: string }[];
  ceiling: Ceiling; requireApproval: boolean; expiresAt: number | null;
}

/** The ceiling as the record allows it: starting threads needs control. */
export const normalCeiling = (c: Ceiling): Ceiling => ({ ...c, canCreateThreads: c.canCreateThreads && c.threadAccess === 'control' });

/**
 * The verified chain the owner signs over. Nothing is signed on a chain that
 * does not verify, ends below or beside the vault's pin, is frozen by a fork
 * (except to resolve it) or is closed.
 */
export function signableChain(trust: OrgTrust, allowFrozen = false): VerifiedChain {
  if (!trusted(trust)) throw fail(trust.pinStatus === 'invalid' ? 'chain_invalid' : trust.pinStatus === 'rollback' ? 'roster_below_pin' : 'roster_pin_mismatch');
  const chain = trust.chain!;
  if (chain.closed) throw fail('org_closed');
  if (!allowFrozen && (chain.frozen || trust.forkedAt !== null)) throw fail('org_fork');
  return chain;
}

/** The pin only moves forward: after signing over a newer head, the vault holds it. */
async function pinHead(orgId: string, trust: OrgTrust) {
  if (trust.pinStatus !== 'ahead' && trust.pinStatus !== 'unpinned') return;
  try { await pinOrgRoster(orgId, trust.chain!.headPin, 'project-attach'); } catch { /* the record is signed and sent; the pin catches up next time */ }
}

/** The account key that signs is the one the relay and the device know as the owner's. */
async function ownerSigner() {
  const me = await signer();
  const account = await currentAccount();
  if (!account || account.accountKeyId !== me.accountKeyId) throw fail('owner_key_changed');
  return me;
}

/**
 * Install the record on a bound device. An unbound device holds no records
 * (the relay alone decides there), so nothing is installed on it.
 * Answers whether the device holds it now.
 */
export async function installOnDevice(deviceId: string, body: DeviceInstall): Promise<'installed' | 'unbound'> {
  if (!await isProtectedSharingDevice(deviceId).catch(() => false)) return 'unbound';
  try { await projectApi.install(deviceId, body); }
  catch (error) { if (errorCode(error) === 'device_not_bound') return 'unbound'; throw error; }
  // The device asks the relay for the org's state itself; this delivers the
  // certificates at once as well (docs: "and the owner's browser after attaching").
  void orgApi.state(body.attachment.orgId).then((state) => projectApi.pushOrgState(deviceId, state)).catch(() => {});
  return 'installed';
}

const record = (me: OrgSigner, deviceId: string, choice: Omit<AttachChoice, 'workspaces'>, pin: RosterPin, workspaceId: string | null, attachmentId = newAttachmentId(), now = Date.now()) =>
  signAttachment(me, {
    attachmentId, deviceId, orgId: choice.orgId, projectId: choice.projectId, rosterPin: pin,
    scope: workspaceId ? 'workspace' : 'device', workspaceId, ceiling: normalCeiling(choice.ceiling),
    requireApproval: choice.requireApproval, createdAt: now, expiresAt: choice.expiresAt,
  });

/**
 * Attach a device (or each chosen workspace) to a project: sign over the
 * verified head, send it to the relay, install the relay's `deviceInstall`
 * (with the record this browser signed) on a bound device, and detach on the
 * relay again if the device refuses, so the two never disagree.
 */
export async function attachDevice(deviceId: string, choice: AttachChoice) {
  const me = await ownerSigner();
  const { trust } = await loadOrgTrust(choice.orgId);
  const chain = signableChain(trust);
  const targets = choice.scope === 'device' ? [null] : choice.workspaces;
  if (!targets.length) throw fail('nothing_to_attach');
  const attached: StoredAttachment[] = [];
  for (const target of targets) {
    const attachment = await record(me, deviceId, choice, chain.headPin, target?.id ?? null);
    const answer = await projectApi.attach(choice.projectId, attachment, target?.label);
    try { await installOnDevice(deviceId, { ...answer.deviceInstall, attachment }); }
    catch (error) {
      await projectApi.detach(attachment.attachmentId).catch(() => {});
      for (const done of attached) await detachAttachment(done).catch(() => {});
      throw Object.assign(error instanceof Error ? error : new Error(String(error)), { code: errorCode(error) ?? 'device_refused', deviceRefused: true });
    }
    attached.push(answer);
  }
  await pinHead(choice.orgId, trust);
  announceProjectsChanged();
  return attached;
}

/** What a change does to approvals: a record that widens anything needs every member approved again. */
export const changeWidens = (old: Pick<Attachment, 'orgId' | 'projectId' | 'scope' | 'workspaceId' | 'ceiling'>, next: Pick<Attachment, 'orgId' | 'projectId' | 'scope' | 'workspaceId' | 'ceiling'>) => !narrows(old, next);

/**
 * Replace an attachment's record under the same ID: another ceiling, scope,
 * approval setting or expiry. Relay first, then the device; a device that
 * refuses leaves the two different, which the Access tab shows with Install.
 */
export async function changeAttachment(stored: StoredAttachment, next: { scope: 'device' | 'workspace'; workspace: { id: string; label: string } | null; ceiling: Ceiling; requireApproval: boolean; expiresAt: number | null }) {
  const me = await ownerSigner();
  const { trust } = await loadOrgTrust(stored.orgId);
  const chain = signableChain(trust);
  const workspaceId = next.scope === 'workspace' ? next.workspace?.id ?? null : null;
  if (next.scope === 'workspace' && !workspaceId) throw fail('nothing_to_attach');
  const attachment = await record(me, stored.deviceId, { orgId: stored.orgId, projectId: stored.projectId, scope: next.scope, ceiling: next.ceiling, requireApproval: next.requireApproval, expiresAt: next.expiresAt }, chain.headPin, workspaceId, stored.id);
  const answer = await projectApi.replace(stored.id, attachment, next.workspace?.label);
  await pinHead(stored.orgId, trust);
  announceProjectsChanged();
  await installOnDevice(stored.deviceId, { ...answer.deviceInstall, attachment });
  return answer;
}

/** The relay's record again on the device (it was missing or different there). */
export async function reinstall(stored: StoredAttachment) {
  if (!stored.record) throw fail('device_refused');
  const state = await orgApi.state(stored.orgId);
  await installOnDevice(stored.deviceId, { attachment: stored.record, rosters: state.rosters, revocations: state.revocations });
  announceProjectsChanged();
}

/** Remove a record the relay no longer serves from the device. */
export async function removeFromDevice(deviceId: string, attachmentId: string) {
  await projectApi.uninstall(deviceId, attachmentId);
  announceProjectsChanged();
}

/**
 * Detach: the relay stops forwarding at once, then the device drops the
 * record. Answers whether the device removed it too (it may be offline).
 */
export async function detachAttachment(stored: Pick<StoredAttachment, 'id' | 'deviceId' | 'revokedAt'>) {
  if (!stored.revokedAt) await projectApi.detach(stored.id);
  let deviceRemoved = true;
  if (await isProtectedSharingDevice(stored.deviceId).catch(() => false)) {
    try { await projectApi.uninstall(stored.deviceId, stored.id); }
    catch { deviceRemoved = false; }
  }
  announceProjectsChanged();
  return { deviceRemoved };
}

/**
 * The members of an attachment the owner can approve now: their certificate
 * verifies against the chain, its signer still counts, it names this project
 * and member, and its hash is the one the relay lists.
 */
export async function approvable(chain: VerifiedChain, stored: StoredAttachment, members: AttachmentMember[]) {
  const ok: AttachmentMember[] = [];
  for (const m of members) {
    const c = m.certificate;
    if (!c || m.approved || c.projectId !== stored.projectId || c.orgId !== stored.orgId || c.member.userId !== m.userId || c.role !== m.role) continue;
    try { await verifyMembershipIn(chain, c, 'stored'); } catch { continue; }
    if (!certificateSignerCurrent(chain, c)) continue;
    if (await membershipHash(c) !== m.certificateHash) continue;
    ok.push(m);
  }
  return ok;
}

/** Approve members for an attachment with `requireApproval`: one owner approval per exact certificate. */
export async function approveMembers(stored: StoredAttachment, members: AttachmentMember[]) {
  const me = await ownerSigner();
  const { trust } = await loadOrgTrust(stored.orgId);
  const chain = signableChain(trust, true);
  const checked = await approvable(chain, stored, members);
  if (!checked.length) throw fail('nothing_to_approve');
  const approvals = [];
  for (const m of checked) {
    approvals.push(await signApproval(me, { attachmentId: stored.id, orgId: stored.orgId, projectId: stored.projectId, memberAccountKeyId: m.certificate!.member.accountKeyId, certificateHash: m.certificateHash!, approvedAt: Date.now() }));
  }
  for (let i = 0; i < approvals.length; i += 64) await projectApi.approve(stored.id, approvals.slice(i, i + 64));
  announceProjectsChanged();
  return checked;
}

// ---------------------------------------------------------------------------
// Forks

/** One of the admin lists signed for the fork's revision, with the chain that leads to it. */
export interface ForkBranch {
  revision: number; roster: Roster; rosterHash: string;
  /** Revisions 1..n of this branch, as the device's `rosters`. */
  rosters: Roster[]; pin: RosterPin;
  /** The relay's stored branch (it extends past the fork; the relay accepts a pin on it). */
  onRelay: boolean;
}

/**
 * The branches an owner chooses between: the relay's chain and each validly
 * signed alternative at the fork revision (the relay's fork evidence and the
 * one the device holds). Each is verified from revision 1 in this browser.
 */
export async function forkBranches(state: Pick<OrgStateRecord, 'rosters' | 'forks'>, deviceFork?: Roster | null): Promise<ForkBranch[]> {
  let chain: VerifiedChain;
  try { chain = await VerifiedChain.verify(state.rosters); } catch { return []; }
  const evidence = [...(state.forks ?? []), ...(deviceFork ? [deviceFork] : [])];
  for (const fork of evidence) await chain.offerFork(fork);
  const at = chain.forkedAt;
  if (at === null) return [];
  const main = chain.rosterAt(at)!;
  const branches: ForkBranch[] = [{ revision: at, roster: main, rosterHash: chain.hashAt(at)!, rosters: chain.all, pin: chain.headPin, onRelay: true }];
  for (const fork of chain.forks) {
    if (fork.revision !== at) continue;
    const hash = await rosterHash(fork);
    if (branches.some((b) => b.rosterHash === hash)) continue;
    const rosters = [...chain.all.slice(0, at - 1), fork];
    try { await VerifiedChain.verify(rosters); } catch { continue; }
    branches.push({ revision: at, roster: fork, rosterHash: hash, rosters, pin: { revision: at, rosterHash: hash }, onRelay: false });
  }
  return branches;
}

/**
 * End a fork on this device: attach again pinned on the branch the owner
 * chose, with `resolveFork` (docs/orgs-and-projects.md#forks). Every live
 * attachment of the org on the device is signed again on that branch, since
 * those pinned on the other one give nothing afterwards.
 */
export async function resolveFork(deviceId: string, attachments: StoredAttachment[], branch: ForkBranch) {
  const me = await ownerSigner();
  const live = attachments.filter((a) => !a.revokedAt && a.record);
  if (!live.length) throw fail('nothing_to_attach');
  const orgId = live[0]!.orgId;
  if (live.some((a) => a.orgId !== orgId)) throw new OrgError('org_mismatch');
  const state = await orgApi.state(orgId);
  let first = true;
  for (const stored of live) {
    const { attachmentId, deviceId: recordDevice, orgId: recordOrg, projectId, scope, workspaceId, ceiling, requireApproval, expiresAt } = stored.record!;
    const attachment = await signAttachment(me, { attachmentId, deviceId: recordDevice, orgId: recordOrg, projectId, rosterPin: branch.pin, scope, workspaceId, ceiling, requireApproval, createdAt: Date.now(), expiresAt });
    // The relay holds one branch; a pin on the other is the device's alone.
    if (branch.onRelay) await projectApi.replace(stored.id, attachment).catch(() => {});
    await installOnDevice(deviceId, { attachment, rosters: branch.rosters, revocations: state.revocations, resolveFork: first });
    first = false;
  }
  announceProjectsChanged();
}
