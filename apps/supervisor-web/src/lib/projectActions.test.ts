// @vitest-environment node
import { webcrypto } from 'node:crypto';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import vectors from './fixtures/accountKeyVectors.json';
import * as org from './orgProtocol';
import type { OrgTrust } from './orgActions';

vi.stubGlobal('crypto', webcrypto);
vi.stubGlobal('window', { dispatchEvent: vi.fn(), addEventListener: vi.fn() });
const h = vi.hoisted(() => ({
  trust: null as unknown as OrgTrust,
  signer: null as unknown as org.OrgSigner,
  bound: true,
  calls: [] as string[],
  install: vi.fn(),
  attach: vi.fn(),
  detach: vi.fn(),
  replace: vi.fn(),
  approve: vi.fn(),
  pin: vi.fn(),
}));
vi.mock('./accountVault', () => ({
  requireUnlock: vi.fn(async () => h.signer),
  currentAccount: vi.fn(async () => ({ accountKeyId: h.signer.accountKeyId })),
  pinOrgRoster: h.pin,
}));
vi.mock('./sharedDeviceTrust', () => ({ isProtectedSharingDevice: vi.fn(async () => h.bound) }));
vi.mock('./orgActions', () => ({
  loadOrgTrust: vi.fn(async () => ({ state: {}, trust: h.trust })),
  trusted: (t: OrgTrust) => !!t.chain && ['pinned', 'ahead', 'unpinned'].includes(t.pinStatus),
}));
vi.mock('./orgApi', () => ({ orgApi: { state: vi.fn(async () => ({ rosters: [], revocations: [] })) } }));
vi.mock('./projectApi', async (original) => ({
  ...(await original<typeof import('./projectApi')>()),
  announceProjectsChanged: vi.fn(),
  projectApi: { install: h.install, attach: h.attach, detach: h.detach, replace: h.replace, approve: h.approve, pushOrgState: vi.fn(async () => ({})), uninstall: vi.fn(async () => ({})) },
}));
const actions = await import('./projectActions');
const { importPrivate, sign } = await import('./accountCrypto');

const o = vectors.org;
const [r1, r2, r3] = o.rosters.map((r) => r.record as org.Roster) as [org.Roster, org.Roster, org.Roster];
const owner = o.keys.outsider;
const signerFor = async (key: typeof owner): Promise<org.OrgSigner> => {
  const k = await importPrivate(key.privateKeyPkcs8);
  return { accountKeyId: key.accountKeyId, sign: (input: string) => sign(k, input) };
};
const P = '3c9d2e14-8a7b-4c6d-a5e4-f30112233445';
const trustOf = async (extra: Partial<OrgTrust> = {}): Promise<OrgTrust> => ({
  chain: await org.VerifiedChain.verify([r1, r2, r3]), pin: null, pinStatus: 'pinned', forkedAt: null, revocations: [], pendingRevocations: [], admin: false, channels: [], ...extra,
});
const choice = (extra: Partial<Parameters<typeof actions.attachDevice>[1]> = {}) => ({
  orgId: r1.orgId, projectId: P, scope: 'device' as const, workspaces: [],
  ceiling: { threadAccess: 'control' as const, workspaceAccess: 'read' as const, canCreateThreads: true }, requireApproval: true, expiresAt: null, ...extra,
});
const { ApiError } = await import('./api');
const fail = (code: string) => new ApiError(409, { code, message: code } as never);

beforeEach(async () => {
  h.signer = await signerFor(owner);
  h.trust = await trustOf();
  h.bound = true;
  h.calls = [];
  for (const fn of [h.install, h.attach, h.detach, h.replace, h.approve, h.pin]) fn.mockReset();
  h.attach.mockImplementation(async (_p: string, attachment: org.Attachment) => { h.calls.push('relay'); return { id: attachment.attachmentId, deviceInstall: { attachment: { ...attachment, signature: 'swapped' }, rosters: [r1, r2, r3], revocations: [] } }; });
  h.install.mockImplementation(async () => { h.calls.push('device'); return { status: 'live' }; });
  h.detach.mockImplementation(async () => { h.calls.push('detach'); return {}; });
});

describe('attaching', () => {
  it('signs over the verified head with the owner key, sends it to the relay, then installs this record on the device', async () => {
    const [stored] = await actions.attachDevice('device-1', choice());
    expect(h.calls).toEqual(['relay', 'device']);
    const sent = h.attach.mock.calls[0]![1] as org.Attachment;
    expect(sent).toMatchObject({ deviceId: 'device-1', orgId: r1.orgId, projectId: P, ownerAccountKeyId: owner.accountKeyId, scope: 'device', workspaceId: null, requireApproval: true,
      rosterPin: { revision: 3, rosterHash: o.rosters[2]!.rosterHash } });
    expect(await org.verifyAttachment(sent, owner.accountPublicKey)).toBe(true);
    // What the device gets is the record this browser signed, not what the relay echoed.
    expect(h.install.mock.calls[0]![1].attachment.signature).toBe(sent.signature);
    expect(h.install.mock.calls[0]![1].rosters).toHaveLength(3);
    expect(stored!.id).toBe(sent.attachmentId);
  });

  it('attaches each chosen workspace on its own, and never lets members start threads without control', async () => {
    await actions.attachDevice('device-1', choice({ scope: 'workspace', workspaces: [{ id: 'w1', label: 'api' }, { id: 'w2', label: 'web' }], ceiling: { threadAccess: 'read', workspaceAccess: 'none', canCreateThreads: true } }));
    const sent = h.attach.mock.calls.map((c) => c[1] as org.Attachment);
    expect(sent.map((a) => [a.scope, a.workspaceId])).toEqual([['workspace', 'w1'], ['workspace', 'w2']]);
    expect(h.attach.mock.calls.map((c) => c[2])).toEqual(['api', 'web']);
    expect(sent.every((a) => !a.ceiling.canCreateThreads)).toBe(true);
    expect(new Set(sent.map((a) => a.attachmentId)).size).toBe(2);
  });

  it('detaches on the relay again when the device refuses, and says so', async () => {
    h.install.mockRejectedValueOnce(fail('device_in_other_org'));
    const error = await actions.attachDevice('device-1', choice()).catch((e: unknown) => e) as { code: string; deviceRefused: boolean };
    expect(h.calls).toEqual(['relay', 'detach']);
    expect(error).toMatchObject({ code: 'device_in_other_org', deviceRefused: true });
  });

  it('installs nothing on an unbound device: the relay alone decides there', async () => {
    h.bound = false;
    await actions.attachDevice('device-1', choice());
    expect(h.calls).toEqual(['relay']);
  });

  it('passes the relay refusals on unchanged (an older Supervisor, another org)', async () => {
    h.attach.mockRejectedValueOnce(fail('device_update_required'));
    await expect(actions.attachDevice('device-1', choice())).rejects.toMatchObject({ payload: { code: 'device_update_required' } });
    expect(h.install).not.toHaveBeenCalled();
    expect(h.detach).not.toHaveBeenCalled();
  });

  it('signs nothing on a chain that does not verify, rolls back, sits beside the pin or is frozen', async () => {
    for (const [extra, code] of [
      [{ chain: null, pinStatus: 'invalid' }, 'chain_invalid'],
      [{ pinStatus: 'rollback' }, 'roster_below_pin'],
      [{ pinStatus: 'mismatch' }, 'roster_pin_mismatch'],
      [{ forkedAt: 3 }, 'org_fork'],
    ] as const) {
      h.trust = await trustOf(extra as Partial<OrgTrust>);
      await expect(actions.attachDevice('device-1', choice())).rejects.toMatchObject({ code });
    }
    expect(h.attach).not.toHaveBeenCalled();
  });

  it('moves the vault pin forward to the head it signed over', async () => {
    h.trust = await trustOf({ pinStatus: 'ahead' });
    await actions.attachDevice('device-1', choice());
    expect(h.pin).toHaveBeenCalledWith(r1.orgId, { revision: 3, rosterHash: o.rosters[2]!.rosterHash }, 'project-attach');
  });
});

describe('changing an attachment', () => {
  const base = o.attachment.record as org.Attachment;
  it('counts a higher ceiling, another scope or workspace as widening; a lower one and expiry do not', () => {
    expect(actions.changeWidens(base, { ...base, ceiling: { ...base.ceiling, workspaceAccess: 'write' } })).toBe(true);
    expect(actions.changeWidens(base, { ...base, scope: 'device', workspaceId: null })).toBe(true);
    expect(actions.changeWidens(base, { ...base, workspaceId: 'other' })).toBe(true);
    expect(actions.changeWidens({ ...base, ceiling: { ...base.ceiling, canCreateThreads: false } }, base)).toBe(true);
    expect(actions.changeWidens(base, { ...base, ceiling: { threadAccess: 'read', workspaceAccess: 'none', canCreateThreads: false } })).toBe(false);
    expect(actions.changeWidens(base, { ...base, expiresAt: Date.now() + 1000 } as org.Attachment)).toBe(false);
  });

  it('keeps the attachment ID and sends the new record to the relay, then the device', async () => {
    h.replace.mockImplementation(async (_id: string, attachment: org.Attachment) => { h.calls.push('relay'); return { deviceInstall: { attachment, rosters: [r1, r2, r3], revocations: [] } }; });
    const stored = { id: base.attachmentId, orgId: base.orgId, projectId: base.projectId, deviceId: 'device-1', scope: 'device', workspaceId: null } as never;
    await actions.changeAttachment(stored, { scope: 'device', workspace: null, ceiling: { threadAccess: 'read', workspaceAccess: 'none', canCreateThreads: false }, requireApproval: false, expiresAt: null });
    expect(h.calls).toEqual(['relay', 'device']);
    expect((h.replace.mock.calls[0]![1] as org.Attachment).attachmentId).toBe(base.attachmentId);
  });
});

describe('approving members', () => {
  const certificate = o.membership.record as org.MembershipCertificate;
  const stored = { id: 'BwcHBwcHBwcHBwcHBwcHBw', orgId: r1.orgId, projectId: P, deviceId: 'device-1', requireApproval: true } as never;
  const member = (extra: Record<string, unknown> = {}) => ({ userId: certificate.member.userId, username: 'member', role: certificate.role, certificate, certificateHash: o.membership.certificateHash, approved: false, signerCurrent: true, live: false, ...extra }) as never;

  it('signs one approval for the exact certificate the relay lists', async () => {
    const approved = await actions.approveMembers(stored, [member()]);
    expect(approved).toHaveLength(1);
    const [approval] = h.approve.mock.calls[0]![1] as org.OwnerApproval[];
    expect(approval).toMatchObject({ attachmentId: 'BwcHBwcHBwcHBwcHBwcHBw', memberAccountKeyId: certificate.member.accountKeyId, certificateHash: o.membership.certificateHash, ownerAccountKeyId: owner.accountKeyId });
    expect(await org.verifyApproval(approval!, owner.accountPublicKey)).toBe(true);
  });

  it('refuses a hash that is not the certificate\'s, a certificate for someone else, or one whose signer no longer counts', async () => {
    const chain = (await trustOf()).chain!;
    expect(await actions.approvable(chain, stored, [member({ certificateHash: o.rosters[0]!.rosterHash })])).toEqual([]);
    expect(await actions.approvable(chain, stored, [member({ userId: 'someone-else' })])).toEqual([]);
    expect(await actions.approvable(chain, stored, [member({ certificate: { ...certificate, issuedAt: certificate.issuedAt + 1 } })])).toEqual([]);
    // Against revision 2 as head, admin2 is still an admin; against a chain where they are not, nothing counts.
    expect(await actions.approvable(await org.VerifiedChain.verify([r1]), stored, [member()])).toEqual([]);
    await expect(actions.approveMembers(stored, [member({ certificateHash: 'x' })])).rejects.toMatchObject({ code: 'nothing_to_approve' });
    expect(h.approve).not.toHaveBeenCalled();
  });
});

describe('forks', () => {
  it('offers both admin lists signed at the fork, each verified from revision 1', async () => {
    const branches = await actions.forkBranches({ rosters: [r1, r2, r3], forks: [o.fork.record as org.Roster] });
    expect(branches.map((b) => [b.revision, b.onRelay, b.roster.admins.map((a) => a.userId)])).toEqual([
      [3, true, ['user-admin2']],
      [3, false, ['user-founder', 'user-outsider']],
    ]);
    expect(branches[1]!.pin).toEqual({ revision: 3, rosterHash: o.fork.rosterHash });
    expect(branches[1]!.rosters.map((r) => r.revision)).toEqual([1, 2, 3]);
    // The device's own evidence counts the same; a forgery proves nothing.
    expect(await actions.forkBranches({ rosters: [r1, r2, r3], forks: [] }, o.fork.record as org.Roster)).toHaveLength(2);
    expect(await actions.forkBranches({ rosters: [r1, r2, r3], forks: [{ ...(o.fork.record as org.Roster), signature: r3.signature }] })).toEqual([]);
  });

  it('resolves by signing every live attachment of the org again on the chosen list, the first with resolveFork', async () => {
    const [, other] = await actions.forkBranches({ rosters: [r1, r2, r3], forks: [o.fork.record as org.Roster] });
    const record = o.attachment.record as org.Attachment;
    const live = [record, { ...record, attachmentId: 'CAgICAgICAgICAgICAgICA' }].map((r) => ({ id: r.attachmentId, orgId: r.orgId, projectId: r.projectId, deviceId: 'device-1', revokedAt: null, record: r })) as never;
    await actions.resolveFork('device-1', live, other!);
    const bodies = h.install.mock.calls.map((c) => c[1]);
    expect(bodies.map((b) => [b.attachment.rosterPin.rosterHash, b.resolveFork])).toEqual([[o.fork.rosterHash, true], [o.fork.rosterHash, false]]);
    expect(bodies[0].rosters).toHaveLength(3);
    // The relay holds the other branch: only the device gets this pin.
    expect(h.replace).not.toHaveBeenCalled();
    expect(await org.verifyAttachment(bodies[0].attachment, owner.accountPublicKey)).toBe(true);
  });
});
