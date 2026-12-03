// What an org member's or admin's browser does: verify the relay's org state
// against the roster pin in the vault, and build, sign and send every org
// record only from the reader's choices (docs/orgs-and-projects.md#the-web).
import { confirmRecipient } from './signedSharing';
import { currentAccount, orgRosterPins, pinOrgRoster, requireUnlock } from './accountVault';
import { unlockCause } from './unlockCause';
import {
  accountKeyIdOf, certificateSignerCurrent, membershipSubject, nextRoster, OrgError, Revocations, rosterAdmin, rosterHash,
  signChannel, signMembership, signOrgDevice, signOrgDevicePolicy, signRevocation, signRoster, verifyChannel, verifyChannelIn, VerifiedChain,
  type AttachmentScope, type MembershipCertificate, type OrgAccount, type OrgDeviceAccess, type OrgDeviceMemberOverride, type OrgDeviceVisibility,
  type OrgRevocation, type OrgSigner, type ProjectChannel, type ProjectRole, type RevocationKind, type Roster, type RosterPin,
} from './orgProtocol';
import { announceOrgsChanged, orgApi, type MyInvitation, type OrgDeviceItem, type OrgMember, type OrgProject, type OrgStateRecord, type OrgSummary, type ProjectMember } from './orgApi';

const announceProjectsChanged = () => {
  if (typeof window !== 'undefined') window.dispatchEvent(new Event('pockymoe-projects-changed'));
};

/** How the chain the relay served relates to the pin in my vault. */
export type PinStatus = 'pinned' | 'ahead' | 'unpinned' | 'rollback' | 'mismatch' | 'invalid';

export interface OrgTrust {
  chain: VerifiedChain | null;
  pin: RosterPin | null;
  pinStatus: PinStatus;
  /** The lowest revision two validly signed revisions share (the relay's word when the browser holds no proof). */
  forkedAt: number | null;
  /** Revocations that verify against the chain. */
  revocations: OrgRevocation[];
  /** Of those, the ones signed by someone who is no longer an admin: devices that do not hold them yet refuse them. */
  pendingRevocations: OrgRevocation[];
  /** I am an admin of the verified head. */
  admin: boolean;
  /** Channels whose signature verifies against the chain (`OrgStateRecord.channels`). */
  channels: TrustedChannel[];
}

/** A channel this browser verified: whether it is revoked, and whether its signer still counts. */
export interface TrustedChannel {
  record: ProjectChannel;
  revoked: boolean;
  /** Signed by an admin of the head (the relay's and the devices' rule); otherwise it opens nothing. */
  signerCurrent: boolean;
}

/**
 * A channel signed by an admin of the revision it names. One whose signer has
 * since left the admins still verifies (shown as no longer counting); anything
 * else is dropped, as the relay and devices drop it.
 */
async function trustedChannel(chain: VerifiedChain, revocations: Revocations, c: ProjectChannel): Promise<TrustedChannel | null> {
  const revoked = revocations.channelRevoked(c);
  try {
    await verifyChannelIn(chain, c, 'stored');
    return { record: c, revoked, signerCurrent: true };
  } catch (e) {
    if (!(e instanceof OrgError) || e.code !== 'org_signer_not_admin') return null;
    const roster = chain.rosterAt(c.rosterRevision);
    const signer = roster && rosterAdmin(roster, c.signerAccountKeyId);
    if (!signer) return null;
    try { return await verifyChannel(c, signer.accountPublicKey) ? { record: c, revoked, signerCurrent: false } : null; } catch { return null; }
  }
}

export async function verifyOrgState(state: OrgStateRecord, pin: RosterPin | null, myKeyId: string | null): Promise<OrgTrust> {
  const empty: OrgTrust = { chain: null, pin, pinStatus: 'invalid', forkedAt: state.frozenAtRevision, revocations: [], pendingRevocations: [], admin: false, channels: [] };
  if (!state.rosters.length) return { ...empty, pinStatus: pin ? 'rollback' : 'unpinned' };
  let chain: VerifiedChain;
  try { chain = await VerifiedChain.verify(state.rosters); } catch { return empty; }
  for (const fork of state.forks ?? []) await chain.offerFork(fork);
  let pinStatus: PinStatus = 'unpinned';
  if (pin) {
    try { chain.checkPin(pin); pinStatus = pin.revision === chain.head.revision ? 'pinned' : 'ahead'; }
    catch (e) { pinStatus = e instanceof OrgError && e.code === 'roster_below_pin' ? 'rollback' : 'mismatch'; }
  }
  const verified = await Revocations.verified(chain, state.revocations ?? []);
  const revocations = verified.entries;
  const channels = (await Promise.all((state.channels ?? []).map((c) => trustedChannel(chain, verified, c)))).filter((c): c is TrustedChannel => !!c);
  return {
    chain, pin, pinStatus, forkedAt: chain.forkedAt ?? state.frozenAtRevision,
    revocations, pendingRevocations: revocations.filter((r) => !chain.isAdmin(r.signerAccountKeyId)),
    admin: !!myKeyId && chain.isAdmin(myKeyId), channels,
  };
}

export async function loadOrgTrust(orgId: string) {
  const [state, pins, me] = await Promise.all([orgApi.state(orgId), orgRosterPins(), currentAccount()]);
  return { state, trust: await verifyOrgState(state, pins[orgId] ?? null, me?.accountKeyId ?? null) };
}

/** A pin I may sign over: the chain the relay served extends what my vault holds. */
export const trusted = (trust: OrgTrust) => !!trust.chain && (trust.pinStatus === 'pinned' || trust.pinStatus === 'ahead' || trust.pinStatus === 'unpinned');
const fail = (code: string) => Object.assign(new Error(code), { code });
/** The relay's error code (`ApiError.payload.code`), read loosely so this module does not load the API client. */
const errorCode = (e: unknown) => (e as { payload?: { code?: unknown } } | null)?.payload?.code;

/** The account named in a record, from what the relay says about a member, after checking it. */
export async function memberAccount(member: OrgMember): Promise<OrgAccount> {
  const key = member.accountPublicKey, confirmed = member.accountKeyId;
  if (!key || !confirmed) throw fail('member_unconfirmed');
  if (member.currentAccountKeyId !== confirmed) throw fail('account_key_changed');
  let id: string;
  try { id = await accountKeyIdOf(key); } catch { throw fail('key_unverified'); }
  if (id !== confirmed) throw fail('key_unverified');
  return { userId: member.userId, label: member.username, accountKeyId: confirmed, accountPublicKey: key };
}

const signer = () => requireUnlock('org-sign', unlockCause('action', { action: 'org-sign' }));

interface AdminContext { orgId: string; chain: VerifiedChain; trust: OrgTrust; me: OrgSigner; state: OrgStateRecord }
async function adminContext(orgId: string): Promise<AdminContext> {
  const me = await signer();
  const { state, trust } = await loadOrgTrust(orgId);
  if (!trusted(trust)) throw fail(trust.pinStatus === 'invalid' ? 'chain_invalid' : 'roster_pin_mismatch');
  if (!trust.chain!.isAdmin(me.accountKeyId)) throw fail('not_admin_here');
  return { orgId, chain: trust.chain!, trust, me, state };
}
/** After a roster change: pin the new head the relay confirmed, if it is the one I signed. */
async function pinSigned(orgId: string, roster: Roster, answer: RosterPin) {
  const hash = await rosterHash(roster);
  if (answer.revision !== roster.revision || answer.rosterHash !== hash) throw fail('chain_invalid');
  await pinOrgRoster(orgId, answer);
}
/** Signed times must be later than every record they follow (`stale_certificate`, revocation order). */
const after = (...times: (number | undefined | null)[]) => Math.max(Date.now(), ...times.filter((t): t is number => typeof t === 'number').map((t) => t + 1));
const done = <T>(value: T) => { announceOrgsChanged(); return value; };

// ---------------------------------------------------------------------------
// Genesis and invitations

/** The named first admin signs revision 1 listing only themselves, and pins it. */
export async function signGenesis(org: OrgSummary, username: string) {
  const me = await signer();
  const account = await currentAccount();
  if (!account || account.accountKeyId !== me.accountKeyId) throw fail('account_key_changed');
  const roster = await signRoster(me, { orgId: org.id, revision: 1, prevHash: null, closed: false, createdAt: Date.now(),
    admins: [{ userId: account.userId, label: username, accountKeyId: account.accountKeyId, accountPublicKey: account.accountPublicKey }] });
  const answer = await orgApi.submitRoster(org.id, roster);
  await pinSigned(org.id, roster, answer.rosterPin);
  return done(answer.org);
}

/** The named first admin declines to initialize this organization. */
export async function declineGenesis(orgId: string) {
  return done(await orgApi.declineGenesis(orgId));
}

/**
 * The invitee accepts an org invitation (confirming an admin's safety code when
 * required). The relay's answer carries the roster chain: it must verify from
 * revision 1, extend any pin I hold, end at the pin I accepted and (when
 * checked) list the admin I checked.
 */
export async function acceptInvitation(invitation: MyInvitation, adminAccountKeyId?: string | null, code?: string | null) {
  let verifiedAdminKeyId: string | undefined;
  if (adminAccountKeyId) {
    const admin = invitation.admins.find((a) => a.accountKeyId === adminAccountKeyId);
    if (!admin || await accountKeyIdOf(admin.accountPublicKey) !== admin.accountKeyId) throw fail('key_unverified');
    verifiedAdminKeyId = admin.accountKeyId;
  } else if (invitation.requireSafetyCode) {
    throw fail('safety_code_required');
  }
  await requireUnlock('org-join', unlockCause('action', { action: 'org-join' }));
  const held = (await orgRosterPins())[invitation.orgId] ?? null;
  const answer = await orgApi.accept(invitation.id, {
    ...(verifiedAdminKeyId ? { adminAccountKeyId: verifiedAdminKeyId } : {}),
    ...(code ? { safetyCode: code } : {}),
    rosterPin: invitation.rosterPin,
  });
  let chain: VerifiedChain;
  try { chain = await VerifiedChain.verify(answer.rosters, held); } catch { throw fail('chain_invalid'); }
  const head = chain.headPin;
  if (head.revision !== invitation.rosterPin.revision || head.rosterHash !== invitation.rosterPin.rosterHash
    || (verifiedAdminKeyId && !chain.isAdmin(verifiedAdminKeyId))) throw fail('chain_invalid');
  await pinOrgRoster(invitation.orgId, head, 'org-join');
  return done(head);
}
export const declineInvitation = async (invitation: MyInvitation) => done(await orgApi.decline(invitation.id));

/**
 * An admin confirmed the invitee's code: remember their key here and approve.
 * The invitee accepted an invitation that said "join as admin", which is their
 * consent, so approving it also signs revision n+1 adding them to the admins;
 * the relay commits it in the same step and there is no second invitation
 * (docs/orgs-and-projects.md#members-and-invitations). If the head moved
 * meanwhile (`roster_changed`), the chain is read again and signed once more.
 */
export async function approveInvitation(
  orgId: string,
  invitationId: string,
  account: { accountKeyId: string; accountPublicKey: string; userId: string; label: string },
  code: string | null,
  invitedRole: 'admin' | 'member',
) {
  if (await accountKeyIdOf(account.accountPublicKey) !== account.accountKeyId) throw fail('key_unverified');
  if (code) await confirmRecipient({ accountKeyId: account.accountKeyId, accountPublicKey: account.accountPublicKey }, account.userId);
  if (invitedRole !== 'admin') {
    const approved = await orgApi.approveInvitation(orgId, invitationId, code);
    if (approved.accountKeyId !== account.accountKeyId) throw fail('account_key_changed');
    return done(approved);
  }
  const admin: OrgAccount = { userId: account.userId, label: account.label, accountKeyId: account.accountKeyId, accountPublicKey: account.accountPublicKey };
  for (let attempt = 0; ; attempt += 1) {
    const ctx = await adminContext(orgId);
    if (ctx.chain.frozen) throw fail('org_frozen');
    const roster = await nextRoster(ctx.chain, ctx.me, [...ctx.chain.head.admins.filter((a) => a.userId !== admin.userId), admin]);
    let approved: Awaited<ReturnType<typeof orgApi.approveInvitation>>;
    try {
      approved = await orgApi.approveInvitation(orgId, invitationId, code, roster);
    } catch (e) {
      if (attempt === 0 && errorCode(e) === 'roster_changed') continue;
      throw e;
    }
    if (approved.accountKeyId !== account.accountKeyId) throw fail('account_key_changed');
    if (!approved.rosterPin) throw fail('chain_invalid');
    await pinSigned(orgId, roster, approved.rosterPin);
    return done(approved);
  }
}

// ---------------------------------------------------------------------------
// Roster revisions

/**
 * Invite an existing member to become an admin: pre-sign revision n+1 adding
 * them and submit it as a pending admin invitation. The roster does not advance
 * until the member accepts it in their Site Inbox.
 */
export async function promote(orgId: string, member: OrgMember) {
  const ctx = await adminContext(orgId);
  if (ctx.chain.frozen) throw fail('org_frozen');
  const account = await memberAccount(member);
  if (ctx.chain.isAdmin(account.accountKeyId)) return;
  const roster = await nextRoster(ctx.chain, ctx.me, [...ctx.chain.head.admins.filter((a) => a.userId !== account.userId), account]);
  const invitation = await orgApi.createAdminInvitation(orgId, account.userId, roster);
  return done(invitation);
}

/** The invited member accepts an admin promotion invitation and pins the committed roster head. */
export async function acceptAdminInvitation(orgId: string, invitationId: string) {
  await requireUnlock('org-join', unlockCause('action', { action: 'org-join' }));
  const held = (await orgRosterPins())[orgId] ?? null;
  const answer = await orgApi.acceptAdminInvitation(orgId, invitationId);
  let chain: VerifiedChain;
  try { chain = await VerifiedChain.verify(answer.rosters, held); } catch { throw fail('chain_invalid'); }
  const head = chain.headPin;
  if (head.revision !== answer.rosterPin.revision || head.rosterHash !== answer.rosterPin.rosterHash) {
    throw fail('chain_invalid');
  }
  await pinOrgRoster(orgId, head, 'org-join');
  return done(answer);
}

export async function declineAdminInvitation(orgId: string, invitationId: string) {
  return done(await orgApi.declineAdminInvitation(orgId, invitationId));
}

export async function cancelAdminInvitation(orgId: string, invitationId: string) {
  return done(await orgApi.cancelAdminInvitation(orgId, invitationId));
}

/** Every project's member rows, as admins see them (certificates and their state). */
async function projectRows(orgId: string) {
  const projects = (await orgApi.projects(orgId)).projects.filter((p) => !p.closedAt);
  const rows = await Promise.all(projects.map(async (p) => ({ project: p, members: (await orgApi.projectMembers(p.id)).members })));
  return rows.flatMap(({ project, members }) => members.map((m) => ({ project, member: m })));
}

export interface CertifiedRow { projectId: string; userId: string; certificate: MembershipCertificate; live: boolean; signerCurrent: boolean }
export interface RemovalPlan {
  /** One time for every record of the step, later than each record it follows. */
  at: number;
  /** Certificates the removing admin signs again (same member, project and role). */
  resign: CertifiedRow[];
  /** Membership subjects ended now (the removed admin's grants with "also revoke", their own memberships when they leave the org). */
  revoke: string[];
  /** Of `revoke`, those that go with the member removal itself. */
  removalRevocations: string[];
  /** Stored revocations whose signer will not be an admin: signed again so devices that lack them still accept them. */
  resignRevocations: OrgRevocation[];
  /** The next revision's admins. */
  admins: OrgAccount[];
  /** Live channels the removed admin signed, opened again under my key (a revocation of the old one, then a new channel). */
  resignChannels: ProjectChannel[];
  /** Live channels the removed admin signed, revoked ("also revoke"). */
  revokeChannels: string[];
}

/**
 * What removing an admin signs (docs/orgs-and-projects.md#removing-an-admin):
 * with `keep`, the removing admin re-signs the memberships the removed admin
 * certified (they would stop counting on the next revision); with `revoke` it
 * signs their revocations instead. Either way it re-signs, with a later
 * `revokedAt`, every stored revocation whose signer will no longer be an
 * admin, and re-signs any live certificate such a revocation would end.
 */
export function planAdminRemoval(input: {
  chain: VerifiedChain; removed: { userId: string; accountKeyId: string | null }; mode: 'keep' | 'revoke'; leaveOrg: boolean;
  rows: CertifiedRow[]; revocations: OrgRevocation[]; channels?: TrustedChannel[]; now?: number;
}): RemovalPlan {
  const { chain, removed, mode, leaveOrg, rows } = input;
  // A channel stops counting once its signer is not an admin of the head, like a certificate.
  const theirChannels = (input.channels ?? []).filter((c) => !c.revoked && c.signerCurrent && !!removed.accountKeyId && c.record.signerAccountKeyId === removed.accountKeyId).map((c) => c.record);
  const admins = chain.head.admins.filter((a) => a.userId !== removed.userId);
  const adminKeys = new Set(admins.map((a) => a.accountKeyId));
  const subject = (r: CertifiedRow) => membershipSubject(r.projectId, r.certificate.member.accountKeyId);
  const own = (r: CertifiedRow) => r.userId === removed.userId;
  const removalRevocations = leaveOrg ? rows.filter((r) => own(r) && r.live).map(subject) : [];
  const theirs = rows.filter((r) => removed.accountKeyId && r.certificate.signerAccountKeyId === removed.accountKeyId && r.signerCurrent && !(leaveOrg && own(r)));
  const revoke = new Set(removalRevocations);
  const resign = new Map<string, CertifiedRow>();
  if (mode === 'revoke') for (const r of theirs) revoke.add(subject(r));
  else for (const r of theirs) if (r.live) resign.set(subject(r), r);
  const resignRevocations = input.revocations.filter((r) => !adminKeys.has(r.signerAccountKeyId) && !(r.kind === 'membership' && revoke.has(r.subjectId)));
  // A re-signed membership revocation is dated now and ends every certificate
  // issued before it: the live ones of that subject are signed again at the same time.
  for (const r of resignRevocations) {
    if (r.kind !== 'membership') continue;
    for (const row of rows) if (row.live && subject(row) === r.subjectId && !revoke.has(r.subjectId)) resign.set(r.subjectId, row);
  }
  const at = Math.max(input.now ?? Date.now(), ...rows.map((r) => r.certificate.issuedAt + 1), ...input.revocations.map((r) => r.revokedAt + 1),
    ...theirChannels.map((c) => c.createdAt + 1));
  return { at, resign: [...resign.values()], revoke: [...revoke], removalRevocations, resignRevocations, admins,
    resignChannels: mode === 'keep' ? theirChannels : [], revokeChannels: mode === 'revoke' ? theirChannels.map((c) => c.channelId) : [] };
}

async function certifiedRows(orgId: string, chain: VerifiedChain): Promise<CertifiedRow[]> {
  return (await projectRows(orgId)).filter(({ member }) => member.certificate).map(({ project, member }) => ({
    projectId: project.id, userId: member.userId, certificate: member.certificate!, live: !member.removedAt,
    // The relay says whether the signer still counts; the browser checks it against the verified chain too.
    signerCurrent: member.signerCurrent !== false && certificateSignerCurrent(chain, member.certificate!),
  }));
}

async function signPlan(ctx: AdminContext, plan: RemovalPlan) {
  const revision = ctx.chain.head.revision;
  for (const row of plan.resign) {
    const c = row.certificate;
    const certificate = await signMembership(ctx.me, { orgId: ctx.orgId, projectId: row.projectId, member: c.member, role: c.role, issuedAt: plan.at, rosterRevision: revision });
    await orgApi.putProjectMember(row.projectId, row.userId, { role: c.role, certificate });
  }
  const revocation = (kind: RevocationKind, subjectId: string) => signRevocation(ctx.me, { orgId: ctx.orgId, kind, subjectId, revokedAt: plan.at, rosterRevision: revision });
  // A channel cannot be signed again under its own ID, and the relay refuses a
  // second live channel with the same projects and direction: the old one is
  // revoked, then the same channel opened under a new ID.
  for (const c of plan.resignChannels) await reopenChannel(ctx, c, plan.at, await revocation('channel', c.channelId));
  for (const channelId of plan.revokeChannels) await orgApi.revokeChannel(ctx.orgId, channelId, await revocation('channel', channelId));
  const batch: OrgRevocation[] = [];
  for (const s of plan.revoke) if (!plan.removalRevocations.includes(s)) batch.push(await revocation('membership', s));
  for (const r of plan.resignRevocations) batch.push(await revocation(r.kind, r.subjectId));
  for (let i = 0; i < batch.length; i += 64) await orgApi.revocations(ctx.orgId, batch.slice(i, i + 64));
  return Promise.all(plan.removalRevocations.map((s) => revocation('membership', s)));
}

/**
 * Remove an admin's role (and with `leaveOrg`, the person from the org). The
 * certificates and revocations are signed and stored first, then the roster
 * revision without them, so nothing they kept is ever without a counting signer.
 */
export async function removeAdmin(orgId: string, member: OrgMember, mode: 'keep' | 'revoke', leaveOrg: boolean) {
  const ctx = await adminContext(orgId);
  const removed = ctx.chain.head.admins.find((a) => a.userId === member.userId);
  if (!removed) throw fail('not_an_admin');
  if (ctx.chain.frozen) throw fail('org_frozen');
  const plan = planAdminRemoval({ chain: ctx.chain, removed, mode, leaveOrg, rows: await certifiedRows(orgId, ctx.chain), revocations: ctx.trust.revocations, channels: ctx.trust.channels });
  if (!plan.admins.length) throw fail('last_admin');
  const removal = await signPlan(ctx, plan);
  const roster = await nextRoster(ctx.chain, ctx.me, plan.admins, plan.at);
  if (leaveOrg) {
    await orgApi.removeMember(orgId, member.userId, { roster, revocations: removal });
    await pinOrgRoster(orgId, { revision: roster.revision, rosterHash: await rosterHash(roster) });
  } else {
    const answer = await orgApi.submitRoster(orgId, roster);
    await pinSigned(orgId, roster, answer.rosterPin);
  }
  return done(plan);
}

/** Remove a member who is not an admin: a revocation for each certified membership, then the removal. */
export async function removeMember(orgId: string, member: OrgMember) {
  const ctx = await adminContext(orgId);
  if (ctx.chain.head.admins.some((a) => a.userId === member.userId)) return removeAdmin(orgId, member, 'keep', true);
  const rows = (await certifiedRows(orgId, ctx.chain)).filter((r) => r.userId === member.userId && r.live);
  const at = after(...rows.map((r) => r.certificate.issuedAt));
  const revocations = await Promise.all(rows.map((r) => signRevocation(ctx.me, { orgId, kind: 'membership', subjectId: membershipSubject(r.projectId, r.certificate.member.accountKeyId), revokedAt: at, rosterRevision: ctx.chain.head.revision })));
  await orgApi.removeMember(orgId, member.userId, { revocations });
  return done(true);
}

/**
 * Sign again the stored revocations whose signer is no longer an admin, and
 * the live certificates they would end (the "Known gaps" this closes).
 */
export async function resignPendingRevocations(orgId: string) {
  const ctx = await adminContext(orgId);
  const plan = planAdminRemoval({ chain: ctx.chain, removed: { userId: '', accountKeyId: null }, mode: 'keep', leaveOrg: false,
    rows: await certifiedRows(orgId, ctx.chain), revocations: ctx.trust.revocations });
  await signPlan(ctx, plan);
  return done(plan);
}

/** I leave. An admin signs the revision without themselves; the last admin cannot leave. */
export async function leaveOrg(orgId: string) {
  const account = await currentAccount();
  const { trust } = await loadOrgTrust(orgId);
  if (account && trust.chain?.isAdmin(account.accountKeyId)) {
    const ctx = await adminContext(orgId);
    const admins = ctx.chain.head.admins.filter((a) => a.accountKeyId !== ctx.me.accountKeyId);
    if (!admins.length) throw fail('last_admin');
    await orgApi.leave(orgId, await nextRoster(ctx.chain, ctx.me, admins));
  } else await orgApi.leave(orgId);
  return done(true);
}

// ---------------------------------------------------------------------------
// Projects and memberships

export const createProject = async (orgId: string, name: string) => done(await orgApi.createProject(orgId, name.trim()));
export const renameProject = async (project: OrgProject, name: string) => done(await orgApi.renameProject(project.id, name.trim()));

export async function closeProject(orgId: string, project: OrgProject) {
  const ctx = await adminContext(orgId);
  const revocation = await signRevocation(ctx.me, { orgId, kind: 'project', subjectId: project.id, revokedAt: Date.now(), rosterRevision: ctx.chain.head.revision });
  return done(await orgApi.closeProject(project.id, revocation));
}

/**
 * Add a member to a project or change their role. Lowering contributor to
 * viewer also signs a revocation dated at the new certificate, so the old one
 * cannot be replayed.
 */
export async function setProjectRole(orgId: string, projectId: string, member: OrgMember, role: ProjectRole, current?: ProjectMember) {
  const ctx = await adminContext(orgId);
  if (ctx.chain.frozen) throw fail('org_frozen');
  const account = await memberAccount(member);
  const old = current && !current.removedAt ? current.certificate ?? null : null;
  const at = after(old?.issuedAt);
  const certificate = await signMembership(ctx.me, { orgId, projectId, member: account, role, issuedAt: at, rosterRevision: ctx.chain.head.revision });
  const lowering = old?.role === 'contributor' && role === 'viewer';
  const revocation = lowering ? await signRevocation(ctx.me, { orgId, kind: 'membership', subjectId: membershipSubject(projectId, account.accountKeyId), revokedAt: at, rosterRevision: ctx.chain.head.revision }) : undefined;
  return done(await orgApi.putProjectMember(projectId, member.userId, { role, certificate, ...(revocation ? { revocation } : {}) }));
}

/** A member's certificate signed again by me (its signer no longer counts). */
export async function resignCertificate(orgId: string, projectId: string, row: ProjectMember) {
  const ctx = await adminContext(orgId);
  if (ctx.chain.frozen) throw fail('org_frozen');
  const old = row.certificate;
  if (!old) throw fail('member_unconfirmed');
  const certificate = await signMembership(ctx.me, { orgId, projectId, member: old.member, role: old.role, issuedAt: after(old.issuedAt), rosterRevision: ctx.chain.head.revision });
  return done(await orgApi.putProjectMember(projectId, row.userId, { role: old.role, certificate }));
}

/** End a member's certificates in a project: removal, or the pending revocation of someone who left. */
export async function revokeProjectMember(orgId: string, projectId: string, row: ProjectMember) {
  const ctx = await adminContext(orgId);
  const key = row.certificate?.member.accountKeyId ?? row.accountKeyId;
  if (!key) throw fail('member_unconfirmed');
  const revocation = await signRevocation(ctx.me, { orgId, kind: 'membership', subjectId: membershipSubject(projectId, key), revokedAt: after(row.certificate?.issuedAt), rosterRevision: ctx.chain.head.revision });
  if (row.removedAt) return done(await orgApi.revocations(orgId, [revocation]));
  return done(await orgApi.removeProjectMember(projectId, row.userId, revocation));
}

/**
 * An admin detaches a device from a project: their signed `attachment`
 * revocation, which the relay stores and every device applies.
 */
export async function revokeAttachment(orgId: string, attachmentId: string) {
  const ctx = await adminContext(orgId);
  const revocation = await signRevocation(ctx.me, { orgId, kind: 'attachment', subjectId: attachmentId, revokedAt: Date.now(), rosterRevision: ctx.chain.head.revision });
  return done(await orgApi.detachAttachment(attachmentId, revocation));
}

export const confirmMemberKey = async (orgId: string, member: OrgMember, code: string) => done(await orgApi.confirmMember(orgId, member.userId, code));

// ---------------------------------------------------------------------------
// Channels between projects (docs/orgs-and-projects.md#project-messaging)

export type ChannelDirection = ProjectChannel['direction'];

/**
 * The record's projects for what the admin chose: `both` names them in
 * ascending ID order (its canonical form), `aToB` keeps the order, since only
 * `projectA` sends over it.
 */
export function channelEnds(from: string, to: string, direction: ChannelDirection) {
  return direction === 'both' && to < from ? { projectA: to, projectB: from } : { projectA: from, projectB: to };
}

/** Whether a live channel lets `from` reach `to` (`channel_allows` in org.rs). */
export const channelAllows = (c: Pick<ProjectChannel, 'projectA' | 'projectB' | 'direction'>, from: string, to: string) =>
  (c.projectA === from && c.projectB === to) || (c.direction === 'both' && c.projectA === to && c.projectB === from);

/** A live channel with the same projects and direction (the relay's `channel_exists`). */
export const sameChannel = (channels: TrustedChannel[], ends: { projectA: string; projectB: string }, direction: ChannelDirection) =>
  channels.find((c) => !c.revoked && c.record.projectA === ends.projectA && c.record.projectB === ends.projectB && c.record.direction === direction);

async function reopenChannel(ctx: AdminContext, c: ProjectChannel, at: number, revocation: OrgRevocation) {
  await orgApi.revokeChannel(ctx.orgId, c.channelId, revocation);
  const next = await signChannel(ctx.me, { channelId: crypto.randomUUID(), orgId: ctx.orgId, projectA: c.projectA, projectB: c.projectB,
    direction: c.direction, createdAt: at, rosterRevision: ctx.chain.head.revision });
  return orgApi.openChannel(ctx.orgId, next);
}

/** An admin opens a channel between two open projects of the org, signed over the verified head. */
export async function openChannel(orgId: string, from: string, to: string, direction: ChannelDirection) {
  if (from === to) throw fail('channel_same_project');
  const ctx = await adminContext(orgId);
  if (ctx.chain.frozen) throw fail('org_frozen');
  const ends = channelEnds(from, to, direction);
  if (sameChannel(ctx.trust.channels, ends, direction)) throw fail('channel_exists');
  const channel = await signChannel(ctx.me, { channelId: crypto.randomUUID(), orgId, ...ends, direction, createdAt: Date.now(), rosterRevision: ctx.chain.head.revision });
  return done(await orgApi.openChannel(orgId, channel));
}

/** An admin closes a channel with their signed `channel` revocation; the relay stops routing at once. */
export async function revokeChannel(orgId: string, channelId: string) {
  const ctx = await adminContext(orgId);
  const old = ctx.trust.channels.find((c) => c.record.channelId === channelId)?.record;
  const revocation = await signRevocation(ctx.me, { orgId, kind: 'channel', subjectId: channelId, revokedAt: after(old?.createdAt), rosterRevision: ctx.chain.head.revision });
  return done(await orgApi.revokeChannel(orgId, channelId, revocation));
}

/** A channel whose signer no longer counts, opened again under my key. */
export async function resignChannel(orgId: string, channelId: string) {
  const ctx = await adminContext(orgId);
  if (ctx.chain.frozen) throw fail('org_frozen');
  const old = ctx.trust.channels.find((c) => c.record.channelId === channelId && !c.revoked)?.record;
  if (!old) throw fail('chain_invalid');
  const at = after(old.createdAt);
  const revocation = await signRevocation(ctx.me, { orgId, kind: 'channel', subjectId: channelId, revokedAt: at, rosterRevision: ctx.chain.head.revision });
  return done(await reopenChannel(ctx, old, at, revocation));
}

// ---------------------------------------------------------------------------
// Org settings & closure

export async function updateOrgSettings(orgId: string, body: { name?: string; requireSafetyCode?: boolean }) {
  return done(await orgApi.updateOrg(orgId, body));
}

/** An admin permanently closes an organization by signing a closing roster with no admins. */
export async function closeOrganization(orgId: string) {
  const ctx = await adminContext(orgId);
  if (ctx.chain.frozen) throw fail('org_frozen');
  const roster = await nextRoster(ctx.chain, ctx.me, [], Date.now(), true);
  const answer = await orgApi.submitRoster(orgId, roster);
  await pinSigned(orgId, roster, answer.rosterPin);
  return done(answer.org);
}

// ---------------------------------------------------------------------------
// Org-level devices (owner-signed ceiling + admin-signed visibility & policy)

function randomOrgDeviceId(): string {
  const bytes = crypto.getRandomValues(new Uint8Array(16));
  let binary = '';
  for (const byte of bytes) binary += String.fromCharCode(byte);
  return btoa(binary).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '');
}

function normalizeIds(ids: readonly string[]) {
  return [...new Set(ids.map((v) => v.trim()).filter(Boolean))].sort();
}

function normalizeOverrides(overrides: readonly OrgDeviceMemberOverride[]) {
  const seen = new Map<string, OrgDeviceMemberOverride>();
  for (const o of overrides) {
    const userId = o.userId.trim();
    if (!userId) continue;
    seen.set(userId, o.deny
      ? { userId, deny: true }
      : {
          userId,
          deny: false,
          ...(o.threadAccess ? { threadAccess: o.threadAccess } : {}),
          ...(o.workspaceAccess ? { workspaceAccess: o.workspaceAccess } : {}),
          ...(o.canCreateThreads !== undefined ? { canCreateThreads: o.canCreateThreads } : {}),
          ...(o.allowTerminal !== undefined ? { allowTerminal: o.allowTerminal } : {}),
        });
  }
  return [...seen.values()].sort((a, b) => a.userId.localeCompare(b.userId));
}

export interface AddOrgDeviceDraft {
  orgId: string;
  deviceId: string;
  deviceConnected?: boolean;
  scope: AttachmentScope;
  workspaceId: string | null;
  workspaceLabel?: string | null;
  ceiling: OrgDeviceAccess;
  expiresAt: number | null;
  /** Optional initial policy signed when the caller is also an org admin. */
  initialPolicy?: {
    visibility: OrgDeviceVisibility;
    projectIds: string[];
    memberUserIds: string[];
    defaultAccess: OrgDeviceAccess;
    overrides?: OrgDeviceMemberOverride[];
  };
}

export async function addDeviceToOrg(draft: AddOrgDeviceDraft) {
  const me = await signer();
  const { trust } = await loadOrgTrust(draft.orgId);
  if (!trusted(trust)) throw fail(trust.pinStatus === 'invalid' ? 'chain_invalid' : 'roster_pin_mismatch');
  const chain = trust.chain!;
  if (chain.frozen) throw fail('org_frozen');
  const now = Date.now();
  const orgDeviceId = randomOrgDeviceId();
  const orgDevice = await signOrgDevice(me, {
    orgDeviceId,
    orgId: draft.orgId,
    deviceId: draft.deviceId,
    scope: draft.scope,
    workspaceId: draft.scope === 'workspace' ? draft.workspaceId : null,
    ceiling: draft.ceiling,
    rosterPin: chain.headPin,
    createdAt: now,
    expiresAt: draft.expiresAt,
  });
  let policy = undefined;
  if (draft.initialPolicy && chain.isAdmin(me.accountKeyId)) {
    policy = await signOrgDevicePolicy(me, {
      orgId: draft.orgId,
      orgDeviceId,
      visibility: draft.initialPolicy.visibility,
      projectIds: draft.initialPolicy.visibility === 'projects' ? normalizeIds(draft.initialPolicy.projectIds) : [],
      memberUserIds: draft.initialPolicy.visibility === 'members' ? normalizeIds(draft.initialPolicy.memberUserIds) : [],
      defaultAccess: draft.initialPolicy.defaultAccess,
      overrides: normalizeOverrides(draft.initialPolicy.overrides ?? []),
      issuedAt: now + 1,
      rosterRevision: chain.head.revision,
    });
  }
  const answer = await orgApi.addOrgDevice(draft.orgId, {
    orgDevice,
    ...(policy ? { policy } : {}),
    ...(draft.workspaceLabel ? { workspaceLabel: draft.workspaceLabel } : {}),
  });
  if (draft.deviceConnected !== false) {
    await orgApi.installOrgDeviceOnDevice(draft.deviceId, answer.deviceInstall).catch(() => {});
  }
  announceProjectsChanged();
  return done(answer);
}

export async function updateOrgDeviceCeiling(
  orgId: string,
  item: OrgDeviceItem,
  next: { ceiling: OrgDeviceAccess; expiresAt: number | null; workspaceLabel?: string | null },
) {
  const me = await signer();
  const { trust } = await loadOrgTrust(orgId);
  if (!trusted(trust)) throw fail(trust.pinStatus === 'invalid' ? 'chain_invalid' : 'roster_pin_mismatch');
  const chain = trust.chain!;
  if (chain.frozen) throw fail('org_frozen');
  const orgDevice = await signOrgDevice(me, {
    orgDeviceId: item.id,
    orgId,
    deviceId: item.deviceId,
    scope: item.scope,
    workspaceId: item.scope === 'workspace' ? item.workspaceId : null,
    ceiling: next.ceiling,
    rosterPin: chain.headPin,
    createdAt: after(item.record?.createdAt),
    expiresAt: next.expiresAt,
  });
  const answer = await orgApi.updateOrgDevice(orgId, item.id, {
    orgDevice,
    ...(next.workspaceLabel !== undefined && next.workspaceLabel !== null ? { workspaceLabel: next.workspaceLabel } : {}),
  });
  if (item.deviceConnected) {
    await orgApi.installOrgDeviceOnDevice(item.deviceId, answer.deviceInstall).catch(() => {});
  }
  announceProjectsChanged();
  return done(answer);
}

export interface OrgDevicePolicyDraft {
  visibility: OrgDeviceVisibility;
  projectIds: string[];
  memberUserIds: string[];
  defaultAccess: OrgDeviceAccess;
  overrides: OrgDeviceMemberOverride[];
}

export async function saveOrgDevicePolicy(orgId: string, item: OrgDeviceItem, draft: OrgDevicePolicyDraft) {
  const ctx = await adminContext(orgId);
  if (ctx.chain.frozen) throw fail('org_frozen');
  const policy = await signOrgDevicePolicy(ctx.me, {
    orgId,
    orgDeviceId: item.id,
    visibility: draft.visibility,
    projectIds: draft.visibility === 'projects' ? normalizeIds(draft.projectIds) : [],
    memberUserIds: draft.visibility === 'members' ? normalizeIds(draft.memberUserIds) : [],
    defaultAccess: draft.defaultAccess,
    overrides: normalizeOverrides(draft.overrides),
    issuedAt: after(item.policy?.issuedAt),
    rosterRevision: ctx.chain.head.revision,
  });
  const updated = await orgApi.putOrgDevicePolicy(orgId, item.id, policy);
  announceProjectsChanged();
  return done(updated);
}

export async function removeOrgDevice(orgId: string, item: OrgDeviceItem, asOwner: boolean) {
  if (asOwner) {
    await orgApi.removeOrgDevice(orgId, item.id);
    if (item.deviceConnected) {
      await orgApi.uninstallOrgDeviceOnDevice(item.deviceId, item.id).catch(() => {});
    }
  } else {
    const ctx = await adminContext(orgId);
    const revocation = await signRevocation(ctx.me, {
      orgId,
      kind: 'orgDevice',
      subjectId: item.id,
      revokedAt: after(item.record?.createdAt),
      rosterRevision: ctx.chain.head.revision,
    });
    await orgApi.removeOrgDevice(orgId, item.id, revocation);
  }
  announceProjectsChanged();
  return done(true);
}
