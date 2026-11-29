// @vitest-environment node
import { webcrypto } from 'node:crypto';
import { expect, it, vi } from 'vitest';
import vectors from './fixtures/accountKeyVectors.json';
import * as c from './accountCrypto';
import * as org from './orgProtocol';

vi.stubGlobal('crypto', webcrypto);
const o = vectors.org;
const owner = vectors.account.accountPublicKey;
const admin2 = o.keys.admin2.accountPublicKey;
const [r1, r2, r3] = o.rosters.map((r) => r.record as org.Roster) as [org.Roster, org.Roster, org.Roster];

it('reproduces every org signing input and hash', async () => {
  for (const r of o.rosters) {
    expect(org.orgInputs.roster(r.record as org.Roster)).toBe(r.signingInput);
    expect(await org.rosterHash(r.record as org.Roster)).toBe(r.rosterHash);
  }
  expect(org.orgInputs.roster(o.fork.record as org.Roster)).toBe(o.fork.signingInput);
  const cert = o.membership.record as org.MembershipCertificate;
  expect(org.orgInputs.membership(cert)).toBe(o.membership.signingInput);
  expect(await org.membershipHash(cert)).toBe(o.membership.certificateHash);
  expect(org.orgInputs.attachment(o.attachment.record as org.Attachment)).toBe(o.attachment.signingInput);
  expect(org.orgInputs.approval(o.approval.record as org.OwnerApproval)).toBe(o.approval.signingInput);
  for (const r of Object.values(o.revocations)) expect(org.orgInputs.revocation(r.record as org.OrgRevocation)).toBe(r.signingInput);
  expect(org.orgInputs.channel(o.channel.record as org.ProjectChannel)).toBe(o.channel.signingInput);
});

it('verifies the vector records and refuses the negative ones', async () => {
  expect(await org.verifyRosterRevision(r1)).toBe(true);
  expect(await org.verifyRosterRevision(r2, r1)).toBe(true);
  expect(await org.verifyRosterRevision(r3, r2)).toBe(true);
  // The fork is validly signed from r2, which is what makes it a fork.
  expect(await org.verifyRosterRevision(o.fork.record as org.Roster, r2)).toBe(true);
  expect(await org.verifyRosterRevision(r3, r1)).toBe(false);
  expect(await org.verifyRosterRevision(o.negative.rosterSignedByRemovedAdmin as org.Roster, r3)).toBe(false);
  expect(await org.verifyAttachment(o.attachment.record as org.Attachment, owner)).toBe(true);
  expect(await org.verifyAttachment(o.attachment.record as org.Attachment, admin2)).toBe(false);
  expect(await org.verifyMembership(o.membership.record as org.MembershipCertificate, admin2)).toBe(true);
  expect(await org.verifyMembership(o.negative.membershipSignedByNonAdmin as org.MembershipCertificate, admin2)).toBe(false);
  expect(await org.verifyApproval(o.approval.record as org.OwnerApproval, owner)).toBe(true);
  for (const r of Object.values(o.revocations)) expect(await org.verifyOrgRevocation(r.record as org.OrgRevocation, admin2)).toBe(true);
  expect(await org.verifyChannel(o.channel.record as org.ProjectChannel, admin2)).toBe(true);
  const tampered = { ...(o.membership.record as org.MembershipCertificate), role: 'viewer' as const };
  expect(await org.verifyMembership(tampered, admin2)).toBe(false);
});

it('signs records that verify with WebCrypto keys from the vectors', async () => {
  const key = await c.importPrivate(o.keys.admin2.privateKeyPkcs8);
  const channel = { ...(o.channel.record as org.ProjectChannel), createdAt: 1760000009000 };
  channel.signature = await c.sign(key, org.orgInputs.channel(channel));
  expect(await org.verifyChannel(channel, admin2)).toBe(true);
});
