// @vitest-environment node
import { webcrypto } from 'node:crypto';
import { describe, expect, it, vi } from 'vitest';
import vectors from './fixtures/accountKeyVectors.json';
import * as org from './orgProtocol';

vi.stubGlobal('crypto', webcrypto);
vi.mock('./signedSharing', () => ({ confirmRecipient: vi.fn() }));
vi.mock('./orgApi', () => ({ orgApi: {}, announceOrgsChanged: vi.fn() }));
vi.mock('./accountVault', () => ({ currentAccount: vi.fn(), orgRosterPins: vi.fn(), pinOrgRoster: vi.fn(), requireUnlock: vi.fn() }));
const { planAdminRemoval, verifyOrgState, memberAccount } = await import('./orgActions');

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
