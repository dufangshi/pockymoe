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
  expect(await org.provisionerHash(o.provisioner.record as org.ProvisionerDelegation)).toBe(o.provisioner.provisionerHash);
  expect(org.orgInputs.revocation(o.provisionerRevocation.record as org.OrgRevocation)).toBe(o.provisionerRevocation.signingInput);
  for (const r of [...o.sandbox.records, o.sandbox.competing]) {
    expect(org.orgInputs.sandbox(r.record as org.SandboxRecord)).toBe(r.signingInput);
    expect(await org.sandboxRecordHash(r.record as org.SandboxRecord)).toBe(r.recordHash);
  }
  for (const r of [o.sandbox.assigneeRevocation, o.sandbox.adminRevocation]) expect(org.orgInputs.revocation(r.record as org.OrgRevocation)).toBe(r.signingInput);
  expect(org.orgInputs.orgDevice(o.orgDevice.record as org.OrgDeviceRecord)).toBe(o.orgDevice.signingInput);
  expect(org.orgInputs.orgDevicePolicy(o.orgDevicePolicy.record as org.OrgDevicePolicyRecord)).toBe(o.orgDevicePolicy.signingInput);
  expect(await org.orgDevicePolicyHash(o.orgDevicePolicy.record as org.OrgDevicePolicyRecord)).toBe(o.orgDevicePolicy.policyHash);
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
  expect(await org.verifyOrgDevice(o.orgDevice.record as org.OrgDeviceRecord, owner)).toBe(true);
  expect(await org.verifyOrgDevice(o.orgDevice.record as org.OrgDeviceRecord, admin2)).toBe(false);
  expect(await org.verifyOrgDevicePolicy(o.orgDevicePolicy.record as org.OrgDevicePolicyRecord, admin2)).toBe(true);
  expect(await org.verifyOrgDevicePolicy(o.orgDevicePolicy.record as org.OrgDevicePolicyRecord, owner)).toBe(false);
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
  const now = o.sandbox.now;
  const skew = org.MAX_CLOCK_SKEW_MS;
  const sb = o.sandbox.records.map((r) => r.record as org.SandboxRecord) as [org.SandboxRecord, org.SandboxRecord, org.SandboxRecord];
  const competing = o.sandbox.competing.record as org.SandboxRecord;
  const delegation = o.provisioner.record as org.ProvisionerDelegation;
  const ended = o.provisionerRevocation.record as org.OrgRevocation;
  const byAssignee = o.sandbox.assigneeRevocation.record as org.OrgRevocation;
  const byAdmin = o.sandbox.adminRevocation.record as org.OrgRevocation;
  const sandboxId = sb[0].sandboxId;
  const chain = () => org.VerifiedChain.verify([r1, r2, r3]);
  const update = async (history: org.SandboxRecord[], next: org.SandboxRecord, tombstones: org.OrgRevocation[] = []) =>
    code(org.verifySandboxUpdate(await chain(), history, next, tombstones, false, 'new', now));
  const revoke = async (history: org.SandboxRecord[], r: org.OrgRevocation, admission: 'new' | 'stored' = 'new') =>
    code(org.verifySandboxRevocationIn(await chain(), sandboxId, history, r, admission, now));

  it('verifies the delegation, its revocation and the current provisioner', async () => {
    const c = await chain();
    expect((await org.verifyProvisionerIn(c, delegation, 'new', now)).accountKeyId).toBe(o.keys.admin2.accountKeyId);
    expect(await code(org.verifyProvisionerIn(c, { ...delegation, connectionLabel: 'other' }, 'new', now))).toBe('org_bad_signature');
    expect(await code(org.verifyProvisionerIn(c, { ...delegation, extra: 1 } as org.ProvisionerDelegation, 'new', now))).toBe('org_record_invalid');
    const byMember = await org.signProvisioner(await signerOf('member'), { orgId: r1.orgId, deviceId: 'device-m', rosterPin: c.headPin, connectionLabel: 'x', createdAt: 1 });
    expect(await code(org.verifyProvisionerIn(c, byMember, 'new', now))).toBe('org_signer_not_admin');
    const sign = async (deviceId: string, createdAt: number) => org.signProvisioner(await signerOf('admin2'), { orgId: r1.orgId, deviceId, rosterPin: c.headPin, connectionLabel: 'd', createdAt });
    const newer = await sign('device-2', delegation.createdAt + 1);
    const future = await sign('device-3', now + skew + 1);
    expect(await code(org.verifyProvisionerIn(c, future, 'new', now))).toBe('org_record_future');
    expect(await org.currentProvisioner(c, [delegation, newer, byMember], [], now)).toEqual(newer);
    // Relay-supplied delegations get the clock bound by default; stored ones are not checked against the clock.
    expect(await org.currentProvisioner(c, [delegation, future], [], now)).toEqual(delegation);
    expect(await org.currentProvisioner(c, [delegation, future], [], now, () => true, 'stored')).toEqual(future);
    expect(await org.currentProvisioner(c, [delegation, newer], [], now, (d) => d.deviceId !== 'device-2')).toEqual(delegation);
    expect(await code(org.verifyProvisionerRevocationIn(c, ended, 'new', now))).toBe('ok');
    expect(await org.currentProvisioner(c, [delegation], [ended], now)).toBeNull();
    // Tombstones are admitted ones, keyed by org and delegation hash.
    expect(await org.currentProvisioner(c, [delegation], [{ ...ended, orgId: o.channel.record.projectA }], now)).toEqual(delegation);
    expect(org.provisionerRevoked([ended], r1.orgId, o.provisioner.provisionerHash)).toBe(true);
    const byRemoved = await org.signRevocation(await signerOf('founder'), { orgId: r1.orgId, kind: 'provisioner', subjectId: o.provisioner.provisionerHash, revokedAt: 1, rosterRevision: 2 });
    expect(await code(org.verifyProvisionerRevocationIn(c, byRemoved, 'new', now))).toBe('org_signer_not_admin');
    expect(await code(org.verifyRevocationIn(c, ended))).toBe('org_record_invalid');
  });

  it('walks the vector history and lets an admin record beat a hand-off in any order', async () => {
    const c = await chain();
    expect(await code(org.verifySandboxRecordIn(c, sb[0], 'new', now))).toBe('ok');
    expect(await code(org.verifySandboxRecordIn(c, sb[1], 'new', now))).toBe('org_signer_not_admin');
    expect(await org.verifySandboxHistory(c, sb, [], 'new', now)).toEqual(sb[2]);
    expect(await code(org.verifySandboxHistory(c, sb.slice(1), [], 'new', now))).toBe('org_signer_not_admin');
    expect(await org.verifySandboxUpdate(c, [sb[0]], sb[1], [], false, 'new', now)).toEqual({ kind: 'advanced', history: [sb[0], sb[1]], handOffsFrozen: false });
    expect(await org.verifySandboxUpdate(c, [sb[0], sb[1]], competing, [], false, 'new', now)).toEqual({ kind: 'advanced', history: [competing], handOffsFrozen: false });
    expect(await update([competing], sb[1])).toBe('sandbox_record_conflict');
    // A higher admin revision starts a new history whatever branch it names.
    expect(await org.verifySandboxUpdate(c, [sb[0], competing], sb[2], [], false, 'new', now)).toEqual({ kind: 'advanced', history: [sb[2]], handOffsFrozen: false });
    expect(await update([sb[0]], o.negative.sandboxHandOffChangingProjects as org.SandboxRecord)).toBe('sandbox_handoff_invalid');
    expect(await org.verifySandboxUpdate(c, sb, { ...sb[2] }, [], false, 'new', now)).toEqual({ kind: 'unchanged' });
    expect(await update([sb[2]], sb[1])).toBe('sandbox_record_stale');
    expect(await update([sb[0]], { ...sb[1], deviceId: 'device-other' })).toBe('sandbox_record_mismatch');
    // Tombstones end the sandbox.
    expect(await update([sb[0]], sb[1], [byAssignee])).toBe('org_revoked');
    expect(org.sandboxRevoked([byAssignee], r1.orgId, sandboxId)).toBe(true);
    expect(org.sandboxRevoked([byAssignee], r1.orgId, 'CAgICAgICAgICAgICAgICA')).toBe(false);
    expect(org.sandboxRevoked([{ ...byAssignee, orgId: o.channel.record.projectA }], r1.orgId, sandboxId)).toBe(false);
  });

  it('signs the privilege profile and TUN flag after the image, both or neither, never TUN when locked', async () => {
    const c = await chain();
    const admin = await signerOf('admin2');
    const withSpec = (extra: Partial<org.SandboxSpec>) => org.signSandboxRecord(admin, { ...sb[0], spec: { ...sb[0].spec!, ...extra } });
    const tun = await withSpec({ profile: 'standard', allowTun: true });
    // The same signing input as sandbox_signing_input in org.rs: the two lines follow the image.
    expect(org.orgInputs.sandbox(tun)).toContain(`\n${sb[0].spec!.image}\nstandard\ntrue\n`);
    expect(org.orgInputs.sandbox(sb[0])).not.toMatch(/\n(standard|locked)\n(true|false)\n/);
    expect(await code(org.verifySandboxRecordIn(c, tun, 'new', now))).toBe('ok');
    expect(await code(org.verifySandboxRecordIn(c, await withSpec({ profile: 'locked', allowTun: false }), 'new', now))).toBe('ok');
    expect(await code(org.verifySandboxRecordIn(c, await withSpec({ profile: 'locked', allowTun: true }), 'new', now))).toBe('org_record_invalid');
    expect(await code(org.verifySandboxRecordIn(c, await withSpec({ profile: 'standard' }), 'new', now))).toBe('org_record_invalid');
    expect(await code(org.verifySandboxRecordIn(c, await withSpec({ allowTun: false }), 'new', now))).toBe('org_record_invalid');
  });

  it('hand-offs follow their predecessor and are capped', async () => {
    const c = await chain();
    const back = await org.handOffSandbox(await signerOf('outsider'), sb[1], keyOf('member'), 1);
    expect(back.issuedAt).toBe(sb[1].issuedAt);
    expect(back.prevHash).toBe(o.sandbox.records[1]!.recordHash);
    expect(await org.verifySandboxUpdate(c, [sb[0], sb[1]], back, [], false, 'new', now)).toEqual({ kind: 'advanced', history: [sb[0], sb[1], back], handOffsFrozen: false });
    expect(await update([sb[0], sb[1]], await org.handOffSandbox(await signerOf('member'), sb[1], keyOf('member'), 1))).toBe('org_signer_not_admin');
    expect(await update([sb[0]], await org.handOffSandbox(await signerOf('member'), sb[0], keyOf('member'), 1))).toBe('sandbox_handoff_invalid');
    expect(await update([sb[0]], await org.handOffSandbox(await signerOf('member'), sb[0], keyOf('outsider'), now + skew + 1))).toBe('org_record_future');
    const wrongPrev = await org.signSandboxRecord(await signerOf('member'), { ...sb[1], prevHash: o.sandbox.records[2]!.recordHash });
    expect(await update([sb[0]], wrongPrev)).toBe('sandbox_handoff_invalid');
    let history = [sb[0]];
    while (history.length < org.MAX_SANDBOX_HISTORY) {
      const prev = history.at(-1)!;
      const [to, by] = prev.assignee.label === 'member' ? ['outsider', 'member'] as const : ['member', 'outsider'] as const;
      const result = await org.verifySandboxUpdate(c, history, await org.handOffSandbox(await signerOf(by), prev, keyOf(to), prev.issuedAt), [], false, 'new', now);
      if (result.kind !== 'advanced') throw new Error('unchanged');
      history = result.history;
    }
    const last = history.at(-1)!;
    const by = last.assignee.label as 'member' | 'outsider';
    expect(await update(history, await org.handOffSandbox(await signerOf(by), last, keyOf(by === 'member' ? 'outsider' : 'member'), last.issuedAt))).toBe('sandbox_history_full');
    // A WebCrypto-signed admin revision starts a new history.
    const reset = await org.signSandboxRecord(await signerOf('admin2'), { ...last, revision: last.revision + 1, prevHash: await org.sandboxRecordHash(last) });
    expect(await org.verifySandboxUpdate(c, history, reset, [], false, 'new', now)).toEqual({ kind: 'advanced', history: [reset], handOffsFrozen: false });
  });

  it('refuses malformed sandbox records like org.rs', async () => {
    const c = await chain();
    const spec = sb[0].spec!;
    const missing: Partial<org.SandboxRecord> = { ...sb[0] };
    delete missing.prevHash;
    const noKeep: Partial<org.SandboxRecord> = { ...sb[0] };
    delete noKeep.keepWorkspace;
    for (const bad of [
      noKeep,
      { ...sb[0], keepWorkspace: 'yes' },
      { ...sb[0], spec: null },
      { ...sb[0], provisionerDeviceId: null },
      { ...sb[0], spec: { ...spec, cpuMillis: 99 } },
      { ...sb[0], spec: { ...spec, cpuMillis: 1.5 } },
      { ...sb[0], spec: { ...spec, memoryBytes: 1 } },
      { ...sb[0], spec: { ...spec, gpu: 1 } },
      { ...sb[0], prevHash: o.sandbox.records[1]!.recordHash },
      { ...sb[0], revision: 2 },
      { ...sb[0], sandboxId: o.channel.record.projectA },
      { ...sb[0], extra: true },
      missing,
      { ...sb[0], projects: [...sb[0].projects, { ...sb[0].projects[0]!, attachmentId: sb[0].sandboxId }] },
      { ...sb[0], projects: [{ ...sb[0].projects[0]!, ceiling: { threadAccess: 'read' as const, workspaceAccess: 'read' as const, canCreateThreads: true } }] },
      { ...sb[0], assignee: { ...sb[0].assignee, label: 'a\nb' } },
      { ...sb[0], assignee: { ...sb[0].assignee, label: 'a\ud800b' } },
      { ...sb[0], assignee: { ...sb[0].assignee, label: '\udc00' } },
    ]) expect(await code(org.verifySandboxRecordIn(c, bad as org.SandboxRecord, 'new', now))).toBe('org_record_invalid');
    // keepWorkspace is signed: flipping it breaks the signature.
    expect(await code(org.verifySandboxRecordIn(c, { ...sb[0], keepWorkspace: !sb[0].keepWorkspace }, 'new', now))).toBe('org_bad_signature');
    // A well-formed pair is fine (and Rust parses it too).
    expect(await code(org.verifySandboxRecordIn(c, { ...sb[0], assignee: { ...sb[0].assignee, label: '😀' } }, 'new', now))).toBe('org_bad_signature');
    expect(await code(org.verifySandboxRecordIn(c, { ...sb[0], issuedAt: now + skew + 1 }, 'new', now))).toBe('org_record_future');
    expect(await code(org.verifySandboxRecordIn(c, { ...sb[0], assignee: { ...sb[0].assignee, label: 'x'.repeat(9000) } }, 'new', now))).toBe('org_record_too_large');
  });

  it('takes an assignee revocation only for the held head', async () => {
    expect(await revoke(sb, byAssignee)).toBe('ok');
    expect(await revoke(sb, byAdmin)).toBe('ok');
    expect(await revoke([], byAdmin)).toBe('ok');
    const sign = async (name: 'member' | 'outsider' | 'founder' | 'admin2', revision: number, rosterRevision = 3) =>
      org.signRevocation(await signerOf(name), { orgId: r1.orgId, kind: 'sandbox', subjectId: org.sandboxSubject(sandboxId, revision), revokedAt: 1760000012000, rosterRevision });
    // Only the held head's assignee, naming the head's revision.
    expect(await revoke(sb, await sign('outsider', 2))).toBe('org_signer_not_admin');
    expect(await revoke(sb, await sign('member', 1))).toBe('org_signer_not_admin');
    expect(await revoke(sb.slice(0, 1), await sign('member', 1))).toBe('ok');
    const former = o.negative.sandboxRevocationByFormerAssignee as org.OrgRevocation;
    expect(await revoke(sb, former)).toBe('org_signer_not_admin');
    expect(await revoke(sb.slice(0, 1), former)).toBe('ok');
    expect(await revoke(sb, await sign('member', 3))).toBe('org_signer_not_admin');
    // Reassigned away by an admin: the former assignee can no longer revoke.
    const reassigned = await org.signSandboxRecord(await signerOf('admin2'), { ...sb[2], revision: 4, prevHash: o.sandbox.records[2]!.recordHash,
      assignee: keyOf('member') });
    expect(await revoke([sb[2], reassigned], byAssignee)).toBe('org_signer_not_admin');
    expect(await revoke([sb[2], reassigned], await sign('outsider', 4))).toBe('org_signer_not_admin');
    expect(await revoke([sb[2], reassigned], await sign('member', 4))).toBe('ok');
    const byRemoved = await sign('founder', 1, 2);
    expect(await revoke(sb, byRemoved)).toBe('org_signer_not_admin');
    expect(await revoke(sb, byRemoved, 'stored')).toBe('ok');
    expect(await revoke(sb, { ...byAssignee, revokedAt: byAssignee.revokedAt + 1 })).toBe('org_bad_signature');
    for (const subjectId of [sandboxId, `${sandboxId}/0`, `${sandboxId}/03`, `${sandboxId}/x`, 'CAgICAgICAgICAgICAgICA/3']) {
      expect(await revoke(sb, { ...byAdmin, subjectId })).toBe('org_record_invalid');
    }
    expect(await revoke(sb, { ...byAdmin, kind: 'attachment' })).toBe('org_record_invalid');
    expect(await code(org.verifyRevocationIn(await chain(), byAdmin))).toBe('org_record_invalid');
  });

  it('verifies the keepWorkspace: true vector like org.rs', async () => {
    const v = o.sandbox.keepingHandOff;
    const keeping = v.record as org.SandboxRecord;
    expect(keeping.keepWorkspace).toBe(true);
    expect(org.orgInputs.sandbox(keeping)).toBe(v.signingInput);
    expect(await org.sandboxRecordHash(keeping)).toBe(v.recordHash);
    const result = await org.verifySandboxUpdate(await chain(), [sb[0]], keeping, [], false, 'new', now);
    expect(result).toEqual({ kind: 'advanced', history: [sb[0], keeping], handOffsFrozen: false });
  });

  it('checks a hand-off target against the members', () => {
    expect(() => org.checkHandOffTarget(sb[1], [keyOf('member'), keyOf('outsider')])).not.toThrow();
    expect(() => org.checkHandOffTarget(sb[1], [keyOf('member')])).toThrow('sandbox_assignee_not_member');
  });

  it('only an admin record replaces a held one; a second hand-off freezes hand-offs', async () => {
    const c = await chain();
    const rival = o.sandbox.rivalHandOff.record as org.SandboxRecord;
    const fork = async (work: Promise<unknown>) => { try { await work; return 'ok'; } catch (e) { return e instanceof org.SandboxConflict ? `fork:${e.handOffFork}` : e instanceof org.OrgError ? e.code : String(e); } };
    expect(await fork(org.verifySandboxUpdate(c, [sb[0], sb[1]], rival, [], false, 'new', now))).toBe('fork:true');
    expect(await fork(org.verifySandboxUpdate(c, [sb[0], rival], sb[1], [], false, 'new', now))).toBe('fork:true');
    expect(await fork(org.verifySandboxUpdate(c, [competing], sb[1], [], false, 'new', now))).toBe('fork:false');
    expect(await update([sb[0], sb[1]], { ...rival, signature: sb[1].signature })).toBe('org_bad_signature');
    // A former assignee grinding labels for a low hash still cannot replace anything.
    const back = await org.handOffSandbox(await signerOf('outsider'), sb[1], keyOf('member'), 1);
    for (let i = 0; i < 8; i++) {
      const ground = await org.handOffSandbox(await signerOf('member'), sb[0], { ...keyOf('admin2'), label: `grind-${i}` }, 1);
      expect(await fork(org.verifySandboxUpdate(c, [sb[0], sb[1], back], ground, [], false, 'new', now))).toBe('fork:true');
    }
    // While frozen, hand-offs wait; the head's assignee can still revoke; an admin revision lifts the freeze.
    const next = await org.handOffSandbox(await signerOf('member'), back, keyOf('outsider'), 1);
    expect(await code(org.verifySandboxUpdate(c, [sb[0], sb[1], back], next, [], true, 'new', now))).toBe('sandbox_handoffs_frozen');
    const revokeHead = await org.signRevocation(await signerOf('member'), { orgId: r1.orgId, kind: 'sandbox', subjectId: org.sandboxSubject(sandboxId, 3), revokedAt: 1, rosterRevision: 3 });
    expect(await revoke([sb[0], sb[1], back], revokeHead)).toBe('ok');
    const admin4 = await org.signSandboxRecord(await signerOf('admin2'), { ...back, revision: 4, prevHash: await org.sandboxRecordHash(back) });
    expect(await org.verifySandboxUpdate(c, [sb[0], sb[1], back], admin4, [], true, 'new', now)).toEqual({ kind: 'advanced', history: [admin4], handOffsFrozen: false });
    // A hand-off must change the account key, not only the label.
    const relabel = await org.handOffSandbox(await signerOf('member'), back, { ...keyOf('member'), label: 'renamed' }, 1);
    expect(await update([sb[0], sb[1], back], relabel)).toBe('sandbox_handoff_invalid');
  });

  it('checks the clock only for new records and lets an assignee revoke in a frozen org', async () => {
    const c = await chain();
    const ahead = { ...sb[0], issuedAt: now + skew + 1 };
    const signed = await org.signSandboxRecord(await signerOf('admin2'), ahead);
    expect(await code(org.verifySandboxRecordIn(c, signed, 'new', now))).toBe('org_record_future');
    expect(await code(org.verifySandboxRecordIn(c, signed, 'stored', now))).toBe('ok');
    const future = await org.signRevocation(await signerOf('admin2'), { orgId: r1.orgId, kind: 'sandbox', subjectId: org.sandboxSubject(sandboxId, 1), revokedAt: now + skew + 1, rosterRevision: 3 });
    expect(await revoke([], future)).toBe('org_record_future');
    expect(await revoke([], future, 'stored')).toBe('ok');
    const frozen = await org.VerifiedChain.verify([r1, r2, r3]);
    expect(await frozen.offerFork(fork)).toBe(true);
    const former = o.negative.sandboxRevocationByFormerAssignee as org.OrgRevocation;
    expect(await code(org.verifySandboxRevocationIn(frozen, sandboxId, [sb[0]], former, 'new', now))).toBe('ok');
    expect(await code(org.verifySandboxHistory(frozen, [sb[0]], [], 'new', now))).toBe('org_frozen');
  });
});

describe('org-level devices and policies', () => {
  it('verifies vector org device policy, clamping, overrides, and terminal gating', async () => {
    const chain = await org.VerifiedChain.verify([r1, r2, r3]);
    const od = o.orgDevice.record as org.OrgDeviceRecord;
    const odp = o.orgDevicePolicy.record as org.OrgDevicePolicyRecord;
    expect(await code(org.verifyOrgDevicePolicyIn(chain, odp, 'new'))).toBe('ok');
    expect(org.policySignerCurrent(chain, odp)).toBe(true);

    // Revocation kind `orgDevice` verifies and revokes the org device.
    const rev = o.revocations.orgDevice.record as org.OrgRevocation;
    expect(await code(org.verifyRevocationIn(chain, rev))).toBe('ok');
    const revs = await org.Revocations.verified(chain, [rev]);
    expect(revs.orgDeviceRevoked(od)).toBe(true);

    // Override with allowTerminal=true under ceiling allowTerminal=true grants terminal.
    expect(org.orgDeviceMemberEffectiveAccess(od, odp, 'user-member', true, [odp.projectIds[0]!])).toEqual({
      threadAccess: 'control', workspaceAccess: 'write', canCreateThreads: true, allowTerminal: true,
    });
    // Default access has allowTerminal=false even when ceiling allows it.
    expect(org.orgDeviceMemberEffectiveAccess(od, odp, 'user-admin2', true, [odp.projectIds[0]!])).toEqual({
      threadAccess: 'control', workspaceAccess: 'read', canCreateThreads: true, allowTerminal: false,
    });
    // Ceiling allowTerminal=false clamps override allowTerminal=true to false.
    const noTerm = { ...od, ceiling: { ...od.ceiling, allowTerminal: false } };
    expect(org.orgDeviceMemberEffectiveAccess(noTerm, odp, 'user-member', true, [odp.projectIds[0]!])?.allowTerminal).toBe(false);
    // Deny override blocks access.
    expect(org.orgDeviceMemberEffectiveAccess(od, odp, 'user-outsider', true, [odp.projectIds[0]!])).toBeNull();
    // Without policy, fallback is allMembers read-only and never terminal.
    expect(org.orgDeviceMemberEffectiveAccess(od, null, 'user-member', true, [])).toEqual({
      threadAccess: 'read', workspaceAccess: 'read', canCreateThreads: false, allowTerminal: false,
    });

    // Sign round-trip with canonical sorting.
    const adminSigner = await signerOf('admin2');
    const signedPolicy = await org.signOrgDevicePolicy(adminSigner, {
      orgId: od.orgId, orgDeviceId: od.orgDeviceId, visibility: 'members',
      projectIds: [odp.projectIds[0]!], // cleared when visibility !== 'projects'
      memberUserIds: ['user-z', 'user-a', 'user-z'],
      defaultAccess: { threadAccess: 'control', workspaceAccess: 'read', canCreateThreads: true, allowTerminal: false },
      overrides: [{ userId: 'user-z', deny: false, allowTerminal: true }, { userId: 'user-a', deny: true }],
      issuedAt: 1760000008000, rosterRevision: 3,
    });
    expect(signedPolicy.projectIds).toEqual([]);
    expect(signedPolicy.memberUserIds).toEqual(['user-a', 'user-z']);
    expect(signedPolicy.overrides.map((x) => x.userId)).toEqual(['user-a', 'user-z']);
    expect(await code(org.verifyOrgDevicePolicyIn(chain, signedPolicy, 'new'))).toBe('ok');
  });
});
