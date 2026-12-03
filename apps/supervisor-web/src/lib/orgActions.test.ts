// @vitest-environment node
import { webcrypto } from 'node:crypto';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import vectors from './fixtures/accountKeyVectors.json';
import * as org from './orgProtocol';

vi.stubGlobal('crypto', webcrypto);
vi.mock('./signedSharing', () => ({ confirmRecipient: vi.fn() }));
const h = vi.hoisted(() => ({ api: {} as Record<string, (...args: any[]) => any>, signer: null as unknown, calls: [] as string[] }));
vi.mock('./orgApi', () => ({ orgApi: h.api, announceOrgsChanged: vi.fn() }));
vi.mock('./accountVault', () => ({ currentAccount: vi.fn(async () => null), orgRosterPins: vi.fn(async () => ({})), pinOrgRoster: vi.fn(), requireUnlock: vi.fn(async () => h.signer) }));
const { planAdminRemoval, verifyOrgState, memberAccount, channelEnds, channelAllows, openChannel, revokeChannel, removeAdmin, promote, approveInvitation, acceptAdminInvitation, declineAdminInvitation, declineGenesis } = await import('./orgActions');

const o = vectors.org;
const [r1, r2, r3] = o.rosters.map((r) => r.record as org.Roster) as [org.Roster, org.Roster, org.Roster];
const pinOf = (i: number) => ({ revision: i + 1, rosterHash: o.rosters[i]!.rosterHash });
const state = (rosters: org.Roster[], extra: Partial<Parameters<typeof verifyOrgState>[0]> = {}) =>
  ({ orgId: r1.orgId, state: 'active' as const, frozenAtRevision: null, rosters, forks: [], revocations: [], memberships: [], ...extra });
const founder = o.keys.founder.accountKeyId, admin2 = o.keys.admin2.accountKeyId;
const P = '3c9d2e14-8a7b-4c6d-a5e4-f30112233445', Q = '7e1f0a2b-3c4d-4e5f-8a9b-0c1d2e3f4a5b';
const account = (name: keyof typeof o.keys): org.OrgAccount => ({ userId: o.keys[name].userId, label: o.keys[name].label, accountKeyId: o.keys[name].accountKeyId, accountPublicKey: o.keys[name].accountPublicKey });
const row = (member: keyof typeof o.keys, projectId: string, signer: string, issuedAt: number, extra: { live?: boolean; signerCurrent?: boolean } = {}) => ({
  projectId, userId: o.keys[member].userId, live: extra.live ?? true, signerCurrent: extra.signerCurrent ?? true,
  certificate: { version: 1 as const, orgId: r1.orgId, projectId, member: account(member), role: 'contributor' as const, issuedAt, rosterRevision: 2, signerAccountKeyId: signer, signature: '' },
});
const revocation = (subjectId: string, signer: string, revokedAt: number, kind: org.RevocationKind = 'membership'): org.OrgRevocation =>
  ({ version: 1, orgId: r1.orgId, kind, subjectId, revokedAt, rosterRevision: 2, signerAccountKeyId: signer, signature: '' });

describe('verifying the org state against the vault pin', () => {
  it('reads pinned, ahead, unpinned, rollback and mismatch', async () => {
    expect((await verifyOrgState(state([r1, r2, r3]), pinOf(2), admin2)).pinStatus).toBe('pinned');
    expect((await verifyOrgState(state([r1, r2, r3]), pinOf(1), admin2)).pinStatus).toBe('ahead');
    expect((await verifyOrgState(state([r1, r2, r3]), null, admin2)).pinStatus).toBe('unpinned');
    expect((await verifyOrgState(state([r1, r2]), pinOf(2), admin2)).pinStatus).toBe('rollback');
    expect((await verifyOrgState(state([r1, r2, r3]), { revision: 2, rosterHash: o.rosters[0]!.rosterHash }, admin2)).pinStatus).toBe('mismatch');
    expect((await verifyOrgState(state([r1, r3]), null, admin2)).pinStatus).toBe('invalid');
  });

  it('is an admin only of the verified head, and freezes on fork evidence', async () => {
    const plain = await verifyOrgState(state([r1, r2, r3]), null, admin2);
    expect(plain.admin).toBe(true);
    expect((await verifyOrgState(state([r1, r2, r3]), null, founder)).admin).toBe(false);
    expect(plain.forkedAt).toBeNull();
    const frozen = await verifyOrgState(state([r1, r2, r3], { forks: [o.fork.record as org.Roster], frozenAtRevision: 3 }), null, admin2);
    expect(frozen.forkedAt).toBe(3);
    expect(frozen.chain?.frozen).toBe(true);
    // A forgery the relay calls a fork proves nothing, but the relay's freeze is still shown.
    const forged = await verifyOrgState(state([r1, r2, r3], { forks: [{ ...(o.fork.record as org.Roster), signature: r3.signature }], frozenAtRevision: 3 }), null, admin2);
    expect(forged.chain?.frozen).toBe(false);
    expect(forged.forkedAt).toBe(3);
  });

  it('lists the revocations of former admins as pending', async () => {
    const all = Object.values(o.revocations).map((r) => r.record as org.OrgRevocation);
    const forged = { ...all[0]!, revokedAt: 1 };
    const current = await verifyOrgState(state([r1, r2, r3], { revocations: [...all, forged] }), null, admin2);
    expect(current.revocations).toHaveLength(all.length);
    expect(current.pendingRevocations).toHaveLength(0);
    // admin2 hands the org to the member: what admin2 signed stays valid but is pending.
    const key = await (await import('./accountCrypto')).importPrivate(o.keys.admin2.privateKeyPkcs8);
    const sign = (input: string) => import('./accountCrypto').then((c) => c.sign(key, input));
    const r4 = await org.nextRoster(await org.VerifiedChain.verify([r1, r2, r3]), { accountKeyId: admin2, sign }, [account('member')], 1760000009000);
    const after = await verifyOrgState(state([r1, r2, r3, r4], { revocations: all }), null, o.keys.member.accountKeyId);
    expect(after.admin).toBe(true);
    expect(after.revocations).toHaveLength(all.length);
    expect(after.pendingRevocations).toHaveLength(all.length);
  });
});

describe('removing an admin', () => {
  const chain = () => org.VerifiedChain.verify([r1, r2]);
  const removed = { userId: o.keys.admin2.userId, accountKeyId: admin2 };

  it('keep: re-signs what they certified; revoke: ends it instead', async () => {
    const rows = [row('member', P, admin2, 100), row('outsider', P, founder, 200), row('member', Q, admin2, 300, { live: false })];
    const keep = planAdminRemoval({ chain: await chain(), removed, mode: 'keep', leaveOrg: false, rows, revocations: [], now: 50 });
    expect(keep.admins.map((a) => a.accountKeyId)).toEqual([founder]);
    expect(keep.resign.map((r) => `${r.projectId}/${r.userId}`)).toEqual([`${P}/${o.keys.member.userId}`]);
    expect(keep.revoke).toEqual([]);
    expect(keep.at).toBe(301);
    const revoke = planAdminRemoval({ chain: await chain(), removed, mode: 'revoke', leaveOrg: false, rows, revocations: [], now: 1000 });
    expect(revoke.resign).toEqual([]);
    // Also the membership of someone who left, which still counts on devices.
    expect(revoke.revoke.sort()).toEqual([org.membershipSubject(P, o.keys.member.accountKeyId), org.membershipSubject(Q, o.keys.member.accountKeyId)].sort());
    expect(revoke.at).toBe(1000);
  });

  it('leaving the org revokes their own memberships, not re-signs them', async () => {
    const rows = [row('admin2', P, admin2, 100), row('admin2', Q, founder, 100)];
    const plan = planAdminRemoval({ chain: await chain(), removed, mode: 'keep', leaveOrg: true, rows, revocations: [], now: 500 });
    expect(plan.resign).toEqual([]);
    expect(plan.removalRevocations.sort()).toEqual([org.membershipSubject(P, admin2), org.membershipSubject(Q, admin2)].sort());
  });

  it('re-signs their stored revocations later, and the live certificates those would end', async () => {
    const subject = org.membershipSubject(P, o.keys.outsider.accountKeyId);
    const rows = [row('outsider', P, founder, 2000)];
    const revocations = [revocation(subject, admin2, 2000), revocation(Q, admin2, 1500, 'project'), revocation(org.membershipSubject(Q, admin2), founder, 900)];
    const plan = planAdminRemoval({ chain: await chain(), removed, mode: 'keep', leaveOrg: false, rows, revocations, now: 10 });
    expect(plan.resignRevocations.map((r) => [r.kind, r.subjectId])).toEqual([['membership', subject], ['project', Q]]);
    // The re-signed revocation is dated `at`, after the stored one, and the live
    // certificate it would end is signed again at the same time (not ended).
    expect(plan.at).toBeGreaterThan(2000);
    expect(plan.resign.map((r) => r.userId)).toEqual([o.keys.outsider.userId]);
  });

  it('with "also revoke", a revocation already covered is not re-signed twice', async () => {
    const subject = org.membershipSubject(P, o.keys.member.accountKeyId);
    const plan = planAdminRemoval({ chain: await chain(), removed, mode: 'revoke', leaveOrg: false, rows: [row('member', P, admin2, 100)], revocations: [revocation(subject, admin2, 50)], now: 10 });
    expect(plan.revoke).toEqual([subject]);
    expect(plan.resignRevocations).toEqual([]);
  });
});

it('checks the public key the relay gives for a member', async () => {
  const member = { userId: 'u', username: 'member', role: 'member' as const, accountKeyId: o.keys.member.accountKeyId, currentAccountKeyId: o.keys.member.accountKeyId, accountPublicKey: o.keys.member.accountPublicKey };
  expect(await memberAccount(member)).toEqual({ userId: 'u', label: 'member', accountKeyId: o.keys.member.accountKeyId, accountPublicKey: o.keys.member.accountPublicKey });
  await expect(memberAccount({ ...member, accountPublicKey: o.keys.outsider.accountPublicKey })).rejects.toMatchObject({ code: 'key_unverified' });
  await expect(memberAccount({ ...member, currentAccountKeyId: o.keys.outsider.accountKeyId })).rejects.toMatchObject({ code: 'account_key_changed' });
  await expect(memberAccount({ ...member, accountKeyId: null })).rejects.toMatchObject({ code: 'member_unconfirmed' });
});

// ---------------------------------------------------------------------------
// Channels between projects

const accountCrypto = await import('./accountCrypto');
const signerOf = async (name: 'founder' | 'admin2') => {
  const key = await accountCrypto.importPrivate(o.keys[name].privateKeyPkcs8);
  return { accountKeyId: o.keys[name].accountKeyId, sign: (input: string) => accountCrypto.sign(key, input) };
};
const vectorChannel = o.channel.record as org.ProjectChannel;

describe('channel direction', () => {
  it('both names the projects in ascending order; one way keeps who sends', () => {
    expect(channelEnds(Q, P, 'both')).toEqual({ projectA: P, projectB: Q });
    expect(channelEnds(P, Q, 'both')).toEqual({ projectA: P, projectB: Q });
    expect(channelEnds(Q, P, 'aToB')).toEqual({ projectA: Q, projectB: P });
    const oneWay = { projectA: Q, projectB: P, direction: 'aToB' as const };
    expect(channelAllows(oneWay, Q, P)).toBe(true);
    // A one-way channel carries no replies.
    expect(channelAllows(oneWay, P, Q)).toBe(false);
    expect(channelAllows({ ...oneWay, ...channelEnds(Q, P, 'both'), direction: 'both' }, P, Q)).toBe(true);
  });
});

describe('verifying channels in the org state', () => {
  it('keeps channels that verify, drops forgeries, and marks revoked ones and those of former admins', async () => {
    const forged = { ...vectorChannel, channelId: '0f1e2d3c-4b5a-4968-8776-655443322110' };
    const trust = await verifyOrgState(state([r1, r2, r3], { channels: [vectorChannel, forged] }), null, admin2);
    expect(trust.channels).toEqual([{ record: vectorChannel, revoked: false, signerCurrent: true }]);
    const revoked = await verifyOrgState(state([r1, r2, r3], { channels: [vectorChannel], revocations: [o.revocations.channel.record as org.OrgRevocation] }), null, admin2);
    expect(revoked.channels[0]).toMatchObject({ revoked: true });
    // admin2 hands the org to the member: the channel still verifies but no longer counts.
    const r4 = await org.nextRoster(await org.VerifiedChain.verify([r1, r2, r3]), await signerOf('admin2'), [account('member')], 1760000009000);
    const after = await verifyOrgState(state([r1, r2, r3, r4], { channels: [vectorChannel] }), null, o.keys.member.accountKeyId);
    expect(after.channels).toEqual([{ record: vectorChannel, revoked: false, signerCurrent: false }]);
  });
});

describe('removing an admin who opened channels', () => {
  const chain = () => org.VerifiedChain.verify([r1, r2]);
  const removed = { userId: o.keys.admin2.userId, accountKeyId: admin2 };
  const channel = (signer: string, extra: Partial<org.ProjectChannel> = {}) => ({ record: { ...vectorChannel, rosterRevision: 2, signerAccountKeyId: signer, createdAt: 4000, ...extra }, revoked: false, signerCurrent: true });

  it('keep opens theirs again under my key; also revoke ends them; others and revoked ones are left alone', async () => {
    const theirs = channel(admin2), mine = channel(founder, { channelId: '11111111-2222-4333-8444-555555555555' });
    const gone = { ...channel(admin2, { channelId: '66666666-7777-4888-9999-000000000000' }), revoked: true };
    const keep = planAdminRemoval({ chain: await chain(), removed, mode: 'keep', leaveOrg: false, rows: [], revocations: [], channels: [theirs, mine, gone], now: 10 });
    expect(keep.resignChannels).toEqual([theirs.record]);
    expect(keep.revokeChannels).toEqual([]);
    expect(keep.at).toBe(4001);
    const revoke = planAdminRemoval({ chain: await chain(), removed, mode: 'revoke', leaveOrg: false, rows: [], revocations: [], channels: [theirs, mine, gone], now: 10 });
    expect(revoke.resignChannels).toEqual([]);
    expect(revoke.revokeChannels).toEqual([theirs.record.channelId]);
  });

  it('keep revokes the old channel, opens the same one again, and only then signs the admin list', async () => {
    const admin2Signer = await signerOf('admin2');
    const theirs = await org.signChannel(admin2Signer, { channelId: vectorChannel.channelId, orgId: r1.orgId, projectA: Q, projectB: P, direction: 'aToB', createdAt: 1760000003000, rosterRevision: 2 });
    h.signer = await signerOf('founder');
    h.calls = [];
    let opened: org.ProjectChannel | null = null, revoked: org.OrgRevocation | null = null;
    Object.assign(h.api, {
      state: async () => state([r1, r2], { channels: [theirs] }),
      projects: async () => ({ projects: [] }),
      revokeChannel: async (_org: string, id: string, revocation: org.OrgRevocation) => { h.calls.push(`revoke ${id}`); revoked = revocation; return { revoked: true }; },
      openChannel: async (_org: string, c: org.ProjectChannel) => { h.calls.push('open'); opened = c; return {}; },
      revocations: async () => { h.calls.push('revocations'); return {}; },
      submitRoster: async (_org: string, roster: org.Roster) => { h.calls.push('roster'); return { org: {}, unchanged: false, rosterPin: { revision: roster.revision, rosterHash: await org.rosterHash(roster) } }; },
    });
    await removeAdmin(r1.orgId, { userId: o.keys.admin2.userId, username: 'admin2', role: 'admin' }, 'keep', false);
    expect(h.calls).toEqual([`revoke ${theirs.channelId}`, 'open', 'roster']);
    expect(revoked).toMatchObject({ kind: 'channel', subjectId: theirs.channelId, signerAccountKeyId: founder });
    // The same projects and direction, a new ID, signed by me over the current head.
    expect(opened).toMatchObject({ projectA: Q, projectB: P, direction: 'aToB', signerAccountKeyId: founder, rosterRevision: 2 });
    expect(opened!.channelId).not.toBe(theirs.channelId);
    await expect(org.verifyChannelIn(await chain(), opened!)).resolves.toBeUndefined();
  });
});

describe('opening and revoking a channel', () => {
  beforeEach(async () => {
    h.signer = await signerOf('admin2');
    h.calls = [];
    Object.assign(h.api, {
      state: async () => state([r1, r2, r3], { channels: [vectorChannel] }),
      openChannel: async (_org: string, c: org.ProjectChannel) => { h.calls.push('open'); return c; },
      revokeChannel: async (_org: string, id: string, r: org.OrgRevocation) => { h.calls.push(`revoke ${id}`); return r; },
    });
  });

  it('signs a both-ways channel in ascending order over the verified head', async () => {
    const c = await openChannel(r1.orgId, Q, '1a8b7c6d-5e4f-4a3b-8c2d-1e0f9a8b7c6d', 'both') as unknown as org.ProjectChannel;
    expect(c).toMatchObject({ projectA: '1a8b7c6d-5e4f-4a3b-8c2d-1e0f9a8b7c6d', projectB: Q, direction: 'both', rosterRevision: 3, signerAccountKeyId: admin2 });
    await expect(org.verifyChannelIn(await org.VerifiedChain.verify([r1, r2, r3]), c)).resolves.toBeUndefined();
    const oneWay = await openChannel(r1.orgId, Q, P, 'aToB') as unknown as org.ProjectChannel;
    expect(oneWay).toMatchObject({ projectA: Q, projectB: P, direction: 'aToB' });
  });

  it('refuses the same project, and a channel that is already open, before signing anything', async () => {
    await expect(openChannel(r1.orgId, P, P, 'both')).rejects.toMatchObject({ code: 'channel_same_project' });
    // The vector channel is P ↔ Q both ways: asking for Q ↔ P is the same channel.
    await expect(openChannel(r1.orgId, Q, P, 'both')).rejects.toMatchObject({ code: 'channel_exists' });
    expect(h.calls).toEqual([]);
  });

  it('revokes with a signed channel revocation', async () => {
    const r = await revokeChannel(r1.orgId, vectorChannel.channelId) as unknown as org.OrgRevocation;
    expect(h.calls).toEqual([`revoke ${vectorChannel.channelId}`]);
    expect(r).toMatchObject({ kind: 'channel', subjectId: vectorChannel.channelId, rosterRevision: 3, signerAccountKeyId: admin2 });
    expect(r.revokedAt).toBeGreaterThan(vectorChannel.createdAt);
  });
});

describe('admin promotion invitations and genesis decline', () => {
  it('promote pre-signs revision n+1 and sends an admin invitation instead of directly posting to /rosters', async () => {
    h.signer = await signerOf('founder');
    const created: { orgId?: string; targetUserId?: string; roster?: org.Roster } = {};
    const submitRoster = vi.fn();
    Object.assign(h.api, {
      state: async () => state([r1]),
      submitRoster,
      createAdminInvitation: async (orgId: string, targetUserId: string, roster: org.Roster) => {
        created.orgId = orgId;
        created.targetUserId = targetUserId;
        created.roster = roster;
        return { id: 'ai-1', orgId, targetUserId, rosterRevision: roster.revision, rosterHash: await org.rosterHash(roster), status: 'pending' };
      },
    });
    const member = {
      userId: o.keys.admin2.userId,
      username: 'admin2',
      role: 'member' as const,
      accountKeyId: o.keys.admin2.accountKeyId,
      currentAccountKeyId: o.keys.admin2.accountKeyId,
      accountPublicKey: o.keys.admin2.accountPublicKey,
    };
    const res = await promote(r1.orgId, member);
    expect(submitRoster).not.toHaveBeenCalled();
    expect(created.targetUserId).toBe(o.keys.admin2.userId);
    expect(created.roster?.revision).toBe(2);
    expect(created.roster?.admins.map((a) => a.accountKeyId)).toContain(o.keys.admin2.accountKeyId);
    expect(res).toMatchObject({ id: 'ai-1', status: 'pending', rosterRevision: 2 });
  });

  it('approving an admin-role invitation signs revision n+1 adding the invitee and pins it, with no admin invitation', async () => {
    h.signer = await signerOf('founder');
    const { pinOrgRoster } = await import('./accountVault');
    vi.mocked(pinOrgRoster).mockClear();
    const sent: { code: string | null; roster?: org.Roster | undefined }[] = [];
    const createAdminInvitation = vi.fn();
    Object.assign(h.api, {
      state: async () => state([r1]),
      createAdminInvitation,
      approveInvitation: async (_org: string, _id: string, code: string | null, roster?: org.Roster) => {
        sent.push({ code, roster });
        return { userId: o.keys.admin2.userId, role: roster ? 'admin' : 'member', invitedRole: 'admin', accountKeyId: o.keys.admin2.accountKeyId,
          ...(roster ? { rosterPin: { revision: roster.revision, rosterHash: await org.rosterHash(roster) } } : {}) };
      },
    });
    const invitee = { userId: o.keys.admin2.userId, accountKeyId: o.keys.admin2.accountKeyId, accountPublicKey: o.keys.admin2.accountPublicKey, label: 'admin2' };
    const approved = await approveInvitation(r1.orgId, 'inv-1', invitee, 'CODE', 'admin');
    expect(approved.role).toBe('admin');
    expect(createAdminInvitation).not.toHaveBeenCalled();
    expect(sent).toHaveLength(1);
    const roster = sent[0]!.roster!;
    expect(roster).toMatchObject({ revision: 2, prevHash: o.rosters[0]!.rosterHash, signerAccountKeyId: founder, closed: false });
    expect(roster.admins.map((a) => a.accountKeyId).sort()).toEqual([founder, admin2].sort());
    expect(roster.admins.find((a) => a.accountKeyId === admin2)).toMatchObject({ userId: o.keys.admin2.userId, label: 'admin2' });
    await expect(org.VerifiedChain.verify([r1, roster])).resolves.toBeTruthy();
    expect(pinOrgRoster).toHaveBeenCalledWith(r1.orgId, { revision: 2, rosterHash: await org.rosterHash(roster) });

    // A member-role invitation sends no roster.
    sent.length = 0;
    await approveInvitation(r1.orgId, 'inv-2', invitee, null, 'member');
    expect(sent).toEqual([{ code: null, roster: undefined }]);
  });

  it('signs again on the new head once when the roster moved meanwhile', async () => {
    h.signer = await signerOf('admin2');
    const moved = () => Object.assign(new Error('moved'), { statusCode: 409, payload: { code: 'roster_changed', message: 'moved' } });
    let heads = [state([r1, r2]), state([r1, r2, r3])];
    const rosters: org.Roster[] = [];
    Object.assign(h.api, {
      state: async () => heads.shift() ?? state([r1, r2, r3]),
      approveInvitation: async (_org: string, _id: string, _code: string | null, roster: org.Roster) => {
        rosters.push(roster);
        if (rosters.length === 1) throw moved();
        return { userId: o.keys.member.userId, role: 'admin', invitedRole: 'admin', accountKeyId: o.keys.member.accountKeyId,
          rosterPin: { revision: roster.revision, rosterHash: await org.rosterHash(roster) } };
      },
    });
    const invitee = { userId: o.keys.member.userId, accountKeyId: o.keys.member.accountKeyId, accountPublicKey: o.keys.member.accountPublicKey, label: 'member' };
    await approveInvitation(r1.orgId, 'inv-3', invitee, null, 'admin');
    expect(rosters.map((r) => r.revision)).toEqual([3, 4]);
    // A second move is the caller's to see.
    heads = [state([r1, r2, r3])];
    rosters.length = 0;
    Object.assign(h.api, {
      approveInvitation: async () => { throw moved(); },
    });
    await expect(approveInvitation(r1.orgId, 'inv-3', invitee, null, 'admin')).rejects.toMatchObject({ payload: { code: 'roster_changed' } });
  });

  it('acceptAdminInvitation verifies the returned roster chain and pins the new head', async () => {
    const { pinOrgRoster } = await import('./accountVault');
    vi.mocked(pinOrgRoster).mockClear();
    Object.assign(h.api, {
      acceptAdminInvitation: async () => ({
        id: 'ai-1',
        status: 'accepted',
        org: { id: r1.orgId, rosterRevision: 2 },
        rosterPin: pinOf(1),
        rosters: [r1, r2],
      }),
      declineAdminInvitation: async () => ({ id: 'ai-1', status: 'declined' }),
      declineGenesis: async () => ({ ok: true, status: 'declined' }),
    });
    await acceptAdminInvitation(r1.orgId, 'ai-1');
    expect(pinOrgRoster).toHaveBeenCalledWith(r1.orgId, pinOf(1), 'org-join');
    await expect(declineAdminInvitation(r1.orgId, 'ai-1')).resolves.toMatchObject({ status: 'declined' });
    await expect(declineGenesis(r1.orgId)).resolves.toMatchObject({ ok: true, status: 'declined' });
  });
});
