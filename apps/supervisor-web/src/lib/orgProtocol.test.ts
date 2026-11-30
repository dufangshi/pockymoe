// @vitest-environment node
import { webcrypto } from 'node:crypto';
import { describe, expect, it, vi } from 'vitest';
import vectors from './fixtures/accountKeyVectors.json';
import * as c from './accountCrypto';
import * as org from './orgProtocol';

vi.stubGlobal('crypto', webcrypto);
const o = vectors.org;
const owner = vectors.account.accountPublicKey;
const admin2 = o.keys.admin2.accountPublicKey;
const [r1, r2, r3] = o.rosters.map((r) => r.record as org.Roster) as [org.Roster, org.Roster, org.Roster];
const fork = o.fork.record as org.Roster;
const cert = o.membership.record as org.MembershipCertificate;
const keyOf = (name: keyof typeof o.keys) => ({ userId: o.keys[name].userId, label: o.keys[name].label, accountKeyId: o.keys[name].accountKeyId, accountPublicKey: o.keys[name].accountPublicKey });
async function signerOf(name: keyof typeof o.keys): Promise<org.OrgSigner> {
  const key = await c.importPrivate(o.keys[name].privateKeyPkcs8);
  return { accountKeyId: o.keys[name].accountKeyId, sign: (input) => c.sign(key, input) };
}
const code = async (work: Promise<unknown>) => { try { await work; return 'ok'; } catch (e) { return e instanceof org.OrgError ? e.code : String(e); } };

it('reproduces every org signing input and hash', async () => {
  for (const r of o.rosters) {
    expect(org.orgInputs.roster(r.record as org.Roster)).toBe(r.signingInput);
    expect(await org.rosterHash(r.record as org.Roster)).toBe(r.rosterHash);
  }
  expect(org.orgInputs.roster(fork)).toBe(o.fork.signingInput);
  expect(await org.rosterHash(fork)).toBe(o.fork.rosterHash);
  expect(org.orgInputs.membership(cert)).toBe(o.membership.signingInput);
  expect(await org.membershipHash(cert)).toBe(o.membership.certificateHash);
  expect(org.orgInputs.attachment(o.attachment.record as org.Attachment)).toBe(o.attachment.signingInput);
  expect(org.orgInputs.approval(o.approval.record as org.OwnerApproval)).toBe(o.approval.signingInput);
  for (const r of Object.values(o.revocations)) expect(org.orgInputs.revocation(r.record as org.OrgRevocation)).toBe(r.signingInput);
  expect(org.orgInputs.channel(o.channel.record as org.ProjectChannel)).toBe(o.channel.signingInput);
  expect(org.orgInputs.provisioner(o.provisioner.record as org.ProvisionerDelegation)).toBe(o.provisioner.signingInput);
  for (const r of o.sandbox.records) {
    expect(org.orgInputs.sandbox(r.record as org.SandboxRecord)).toBe(r.signingInput);
    expect(await org.sandboxRecordHash(r.record as org.SandboxRecord)).toBe(r.recordHash);
  }
  expect(org.orgInputs.revocation(o.sandbox.assigneeRevocation.record as org.OrgRevocation)).toBe(o.sandbox.assigneeRevocation.signingInput);
});

it('verifies the vector records and refuses the negative ones', async () => {
  expect(await org.verifyRosterRevision(r1)).toBe(true);
  expect(await org.verifyRosterRevision(r2, r1)).toBe(true);
  expect(await org.verifyRosterRevision(r3, r2)).toBe(true);
  // The fork is validly signed from r2, which is what makes it a fork.
  expect(await org.verifyRosterRevision(fork, r2)).toBe(true);
  expect(await org.verifyRosterRevision(r3, r1)).toBe(false);
  expect(await org.verifyRosterRevision(o.negative.rosterSignedByRemovedAdmin as org.Roster, r3)).toBe(false);
  expect(await org.verifyAttachment(o.attachment.record as org.Attachment, owner)).toBe(true);
  expect(await org.verifyAttachment(o.attachment.record as org.Attachment, admin2)).toBe(false);
  expect(await org.verifyMembership(cert, admin2)).toBe(true);
  expect(await org.verifyMembership(o.negative.membershipSignedByNonAdmin as org.MembershipCertificate, admin2)).toBe(false);
  expect(await org.verifyApproval(o.approval.record as org.OwnerApproval, owner)).toBe(true);
  for (const r of Object.values(o.revocations)) expect(await org.verifyOrgRevocation(r.record as org.OrgRevocation, admin2)).toBe(true);
  expect(await org.verifyChannel(o.channel.record as org.ProjectChannel, admin2)).toBe(true);
  expect(await org.verifyMembership({ ...cert, role: 'viewer' }, admin2)).toBe(false);
});

describe('roster chain', () => {
  it('verifies the chain from genesis and checks pins', async () => {
    const chain = await org.VerifiedChain.verify([r1, r2, r3]);
    expect(chain.headPin).toEqual({ revision: 3, rosterHash: o.rosters[2]!.rosterHash });
    expect(chain.isAdmin(o.keys.admin2.accountKeyId)).toBe(true);
    expect(chain.isAdmin(o.keys.founder.accountKeyId)).toBe(false);
    expect(await code(org.VerifiedChain.verify([r1, r2, r3], { revision: 2, rosterHash: o.rosters[1]!.rosterHash }))).toBe('ok');
    expect(await code(org.VerifiedChain.verify([r1, r2, r3], { revision: 2, rosterHash: o.rosters[0]!.rosterHash }))).toBe('roster_pin_mismatch');
    expect(await code(org.VerifiedChain.verify([r1, r2], { revision: 3, rosterHash: o.rosters[2]!.rosterHash }))).toBe('roster_below_pin');
    expect(await code(org.VerifiedChain.verify([r1, r3]))).toBe('roster_gap');
    expect(await code(org.VerifiedChain.verify([r1, { ...r2, prevHash: o.rosters[2]!.rosterHash }]))).toBe('roster_broken');
    expect(await code(org.VerifiedChain.verify([r2]))).toBe('org_record_invalid');
    expect(await code(org.VerifiedChain.verify([]))).toBe('roster_gap');
  });

  it('freezes on a validly signed fork and refuses forgeries without freezing', async () => {
    const chain = await org.VerifiedChain.verify([r1, r2, r3]);
    expect(await chain.accept(r3)).toBe('unchanged');
    expect(await code(chain.accept({ ...fork, signature: r3.signature }))).toBe('org_bad_signature');
    expect(chain.frozen).toBe(false);
    expect(await code(chain.accept(o.negative.rosterSignedByRemovedAdmin as org.Roster))).toBe('org_signer_not_admin');
    expect(await chain.offerFork(fork)).toBe(true);
    expect(chain.frozen).toBe(true);
    expect(chain.forkedAt).toBe(3);
    const next = await org.nextRoster(chain, await signerOf('admin2'), [keyOf('admin2'), keyOf('member')], 1760000009000);
    expect(await code(chain.accept(next))).toBe('org_frozen');
    // A frozen chain keeps stored certificates but takes no new ones.
    expect(await code(org.verifyMembershipIn(chain, cert, 'new'))).toBe('org_frozen');
    expect(await code(org.verifyMembershipIn(chain, cert, 'stored'))).toBe('ok');
  });

  it('signs a next revision that extends the chain and sorts admins', async () => {
    const chain = await org.VerifiedChain.verify([r1, r2, r3]);
    const next = await org.nextRoster(chain, await signerOf('admin2'), [keyOf('member'), keyOf('admin2')], 1);
    expect(next.createdAt).toBe(r3.createdAt);
    expect(next.admins.map((a) => a.accountKeyId)).toEqual([keyOf('member'), keyOf('admin2')].map((a) => a.accountKeyId).sort());
    expect(await chain.accept(next)).toBe('extended');
    expect(chain.headPin.revision).toBe(4);
    expect(chain.headPin.rosterHash).toBe(await org.rosterHash(next));
    // Signed by someone who is not an admin of the head: refused.
    const other = await org.nextRoster(chain, await signerOf('outsider'), [keyOf('outsider')], 1760000009000);
    expect(await code(chain.accept(other))).toBe('org_signer_not_admin');
  });
});

describe('admin-signed records', () => {
  it('certificates need an admin of their revision and of the head', async () => {
    const chain = await org.VerifiedChain.verify([r1, r2, r3]);
    expect(await code(org.verifyMembershipIn(chain, cert))).toBe('ok');
    expect(org.certificateSignerCurrent(chain, cert)).toBe(true);
    expect(await code(org.verifyMembershipIn(chain, o.negative.membershipSignedByNonAdmin as org.MembershipCertificate))).toBe('org_signer_not_admin');
    expect(await code(org.verifyMembershipIn(chain, { ...cert, rosterRevision: 9 }))).toBe('roster_revision_unknown');
    expect(await code(org.verifyMembershipIn(chain, { ...cert, orgId: o.channel.record.projectA }))).toBe('org_mismatch');
    // admin2 hands the org to the member: admin2's certificate stops counting, revocations stay valid.
    await chain.accept(await org.nextRoster(chain, await signerOf('admin2'), [keyOf('member')], 1760000009000));
    expect(org.certificateSignerCurrent(chain, cert)).toBe(false);
    expect(await code(org.verifyMembershipIn(chain, cert))).toBe('org_signer_not_admin');
    for (const r of Object.values(o.revocations)) expect(await code(org.verifyRevocationIn(chain, r.record as org.OrgRevocation))).toBe('ok');
    // The member re-signs it as an admin of the head: it counts again.
    const resigned = await org.signMembership(await signerOf('member'), { ...cert, issuedAt: 1760000010000, rosterRevision: 4 });
    expect(await code(org.verifyMembershipIn(chain, resigned))).toBe('ok');
    expect(org.certificateSignerCurrent(chain, resigned)).toBe(true);
  });

  it('revocations end older certificates and close projects', async () => {
    const chain = await org.VerifiedChain.verify([r1, r2, r3]);
    const all = Object.values(o.revocations).map((r) => r.record as org.OrgRevocation);
    const forged = { ...all[0]!, revokedAt: 1 };
    const revocations = await org.Revocations.verified(chain, [...all, forged]);
    expect(revocations.entries).toHaveLength(all.length);
    expect(revocations.membershipRevoked(cert)).toBe(true);
    expect(revocations.membershipRevoked({ ...cert, issuedAt: o.revocations.membership.record.revokedAt })).toBe(false);
    expect(revocations.projectClosed(o.revocations.project.record.subjectId)).toBe(true);
    expect(revocations.attachmentRevoked(o.attachment.record as org.Attachment)).toBe(true);
    expect(revocations.channelRevoked(o.channel.record as org.ProjectChannel)).toBe(true);
    expect(await code(org.verifyRevocationIn(chain, { ...all[0]!, subjectId: 'not-a-subject' }))).toBe('org_record_invalid');
    const signed = await org.signRevocation(await signerOf('admin2'), { orgId: r1.orgId, kind: 'membership', subjectId: org.membershipSubject(cert.projectId, cert.member.accountKeyId), revokedAt: 1760000011000, rosterRevision: 3 });
    expect(await code(org.verifyRevocationIn(chain, signed))).toBe('ok');
  });

  it('channels follow the grant rules', async () => {
    const chain = await org.VerifiedChain.verify([r1, r2, r3]);
    const channel = o.channel.record as org.ProjectChannel;
    expect(await code(org.verifyChannelIn(chain, channel))).toBe('ok');
    expect(await code(org.verifyChannelIn(chain, { ...channel, projectA: channel.projectB, projectB: channel.projectA }))).toBe('org_record_invalid');
  });
});

it('clamps a role to the owner ceiling like the vector', () => {
  const attachment = o.attachment.record as org.Attachment;
  expect(org.attachmentAccess(attachment, cert.role)).toEqual(o.effectiveAccess);
  expect(org.clamp('viewer', { threadAccess: 'control', workspaceAccess: 'write', canCreateThreads: true })).toEqual({ threadAccess: 'read', workspaceAccess: 'read', canCreateThreads: false });
  expect(org.clamp('contributor', { threadAccess: 'read', workspaceAccess: 'none', canCreateThreads: false })).toEqual({ threadAccess: 'read', workspaceAccess: 'none', canCreateThreads: false });
});

it('signs records that verify with WebCrypto keys from the vectors', async () => {
  const key = await c.importPrivate(o.keys.admin2.privateKeyPkcs8);
  const channel = { ...(o.channel.record as org.ProjectChannel), createdAt: 1760000009000 };
  channel.signature = await c.sign(key, org.orgInputs.channel(channel));
  expect(await org.verifyChannel(channel, admin2)).toBe(true);
  const genesis = await org.signRoster(await signerOf('member'), { orgId: r1.orgId, revision: 1, prevHash: null, admins: [keyOf('member')], closed: false, createdAt: 5 });
  expect(await code(org.VerifiedChain.verify([genesis]))).toBe('ok');
});

describe('provisioners and sandboxes', () => {
  const sb = o.sandbox.records.map((r) => r.record as org.SandboxRecord) as [org.SandboxRecord, org.SandboxRecord, org.SandboxRecord];
  const delegation = o.provisioner.record as org.ProvisionerDelegation;
  const chain = () => org.VerifiedChain.verify([r1, r2, r3]);

  it('verifies the delegation and picks the newest one', async () => {
    const c = await chain();
    expect((await org.verifyProvisionerIn(c, delegation)).accountKeyId).toBe(o.keys.admin2.accountKeyId);
    expect(await code(org.verifyProvisionerIn(c, { ...delegation, connectionLabel: 'other' }))).toBe('org_bad_signature');
    const byMember = await org.signProvisioner(await signerOf('member'), { orgId: r1.orgId, deviceId: 'device-m', rosterPin: c.headPin, connectionLabel: 'x', createdAt: 1 });
    expect(await code(org.verifyProvisionerIn(c, byMember))).toBe('org_signer_not_admin');
    const newer = await org.signProvisioner(await signerOf('admin2'), { orgId: r1.orgId, deviceId: 'device-2', rosterPin: c.headPin, connectionLabel: 'dokploy-2', createdAt: delegation.createdAt + 1 });
    expect(await org.currentProvisioner(c, [delegation, newer, byMember])).toEqual(newer);
    expect(await org.currentProvisioner(c, [byMember])).toBeNull();
    expect(await code(org.verifyProvisionerIn(c, { ...delegation, rosterPin: { ...delegation.rosterPin, rosterHash: o.rosters[1]!.rosterHash } }))).toBe('roster_pin_mismatch');
  });

  it('walks admin revisions and the assignee hand-off like org.rs', async () => {
    const c = await chain();
    expect(await code(org.verifySandboxRecordIn(c, sb[0]))).toBe('ok');
    expect(await code(org.verifySandboxRecordIn(c, sb[1]))).toBe('org_signer_not_admin');
    expect(await org.verifySandboxUpdate(c, sb[0], sb[1])).toBe('advanced');
    expect(await org.verifySandboxUpdate(c, sb[1], sb[2])).toBe('advanced');
    expect(await org.verifySandboxHistory(c, sb)).toEqual(sb[2]);
    expect(await code(org.verifySandboxHistory(c, sb.slice(1)))).toBe('org_signer_not_admin');
    expect(await code(org.verifySandboxUpdate(c, sb[0], o.negative.sandboxHandOffChangingProjects as org.SandboxRecord))).toBe('sandbox_handoff_invalid');
    expect(await org.verifySandboxUpdate(c, sb[0], { ...sb[0] })).toBe('unchanged');
    expect(await code(org.verifySandboxUpdate(c, sb[1], sb[0]))).toBe('sandbox_record_stale');
    expect(await code(org.verifySandboxUpdate(c, sb[0], { ...sb[1], revision: 1 }))).toBe('sandbox_record_conflict');
    expect(await code(org.verifySandboxUpdate(c, sb[0], { ...sb[1], deviceId: 'device-other' }))).toBe('sandbox_record_mismatch');
    // The new assignee hands it back; the earlier one cannot hand it off again.
    const back = await org.handOffSandbox(await signerOf('outsider'), sb[1], keyOf('member'), 1);
    expect(back.issuedAt).toBe(sb[1].issuedAt);
    expect(await org.verifySandboxUpdate(c, sb[1], back)).toBe('advanced');
    const stolen = await org.handOffSandbox(await signerOf('member'), sb[1], keyOf('member'));
    expect(await code(org.verifySandboxUpdate(c, sb[1], stolen))).toBe('org_signer_not_admin');
    const toSelf = await org.handOffSandbox(await signerOf('member'), sb[0], keyOf('member'));
    expect(await code(org.verifySandboxUpdate(c, sb[0], toSelf))).toBe('sandbox_handoff_invalid');
    // A Rust-made record with a spec and a WebCrypto-signed one verify alike.
    const resigned = await org.signSandboxRecord(await signerOf('admin2'), { ...sb[0], revision: 9, issuedAt: sb[2].issuedAt });
    expect(await org.verifySandboxUpdate(c, sb[2], resigned)).toBe('advanced');
  });

  it('refuses malformed sandbox records', async () => {
    const c = await chain();
    const spec = sb[0].spec!;
    for (const bad of [
      { ...sb[0], spec: null },
      { ...sb[0], provisionerDeviceId: null },
      { ...sb[0], spec: { ...spec, cpu: 0 } },
      { ...sb[0], spec: { ...spec, memoryBytes: 1 } },
      { ...sb[0], sandboxId: o.channel.record.projectA },
      { ...sb[0], projects: [...sb[0].projects, { ...sb[0].projects[0]!, attachmentId: sb[0].sandboxId }] },
      { ...sb[0], projects: [{ ...sb[0].projects[0]!, ceiling: { threadAccess: 'read' as const, workspaceAccess: 'read' as const, canCreateThreads: true } }] },
      { ...sb[0], assignee: { ...sb[0].assignee, label: 'a\nb' } },
    ]) expect(await code(org.verifySandboxRecordIn(c, bad))).toBe('org_record_invalid');
    expect(await code(org.verifySandboxRecordIn(c, { ...sb[0], assignee: { ...sb[0].assignee, label: 'x'.repeat(9000) } }))).toBe('org_record_too_large');
  });

  it('ends a sandbox by an admin or the current assignee', async () => {
    const c = await chain();
    const byAdmin = o.revocations.sandbox.record as org.OrgRevocation;
    const byAssignee = o.sandbox.assigneeRevocation.record as org.OrgRevocation;
    expect((await org.Revocations.verified(c, [byAdmin, byAssignee])).sandboxClosed(sb[0].sandboxId)).toBe(true);
    expect((await org.Revocations.verified(c, [byAssignee])).sandboxClosed(sb[0].sandboxId)).toBe(false);
    expect(await code(org.verifySandboxRevocationIn(c, sb[2], byAssignee))).toBe('ok');
    expect(await code(org.verifySandboxRevocationIn(c, sb[0], byAssignee))).toBe('org_signer_not_admin');
    expect(await org.sandboxRevoked(c, sb[2], [byAssignee])).toBe(true);
    expect(await org.sandboxRevoked(c, sb[2], [{ ...byAssignee, revokedAt: 1 }])).toBe(false);
    expect(await code(org.verifySandboxRevocationIn(c, sb[2], { ...byAssignee, kind: 'attachment' }))).toBe('org_record_invalid');
  });
});
