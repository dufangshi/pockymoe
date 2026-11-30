import { beforeEach, expect, it, vi } from 'vitest';
import type { SandboxRecord } from './orgProtocol';
import type { OrgProvisioner, SandboxView } from './sandboxApi';

const h = vi.hoisted(() => ({
  me: { userId: 'admin', accountKeyId: 'KEY-ADMIN', accountPublicKey: 'PUB-ADMIN' },
  admins: new Set(['KEY-ADMIN', 'KEY-OWNER']),
  verifyProvisioner: vi.fn(async () => ({ userId: 'owner', label: 'owner', accountKeyId: 'KEY-OWNER', accountPublicKey: 'PUB-OWNER' })),
  head: null as SandboxRecord | null,
  relay: {
    create: vi.fn(async () => ({ sandbox: { id: 'x' }, deviceId: 'dev-sbx' })),
    putRecord: vi.fn(async () => ({ sandbox: { id: 'x' }, update: 'advanced', reassigned: true })),
    remove: vi.fn(async () => ({ id: 'x', deletedAt: 'now' })),
  },
  p: {
    create: vi.fn(async () => ({ sandbox: null, awaitingToken: true })),
    putRecord: vi.fn(async () => ({})),
    remove: vi.fn(async () => ({})),
    lifecycle: vi.fn(async () => ({})),
    enrollment: vi.fn(async () => ({ deviceId: 'dev-sbx', enrollSecret: 'ESCROWED-SECRET' })),
    enrolled: vi.fn(async () => ({})),
    list: vi.fn(async () => ({ provisioner: null, sandboxes: [] })),
  },
  pin: vi.fn(async () => {}),
  mark: vi.fn(),
  savePending: vi.fn(async () => true),
  complete: vi.fn(async () => true),
}));

const chain = {
  orgId: '11111111-1111-4111-8111-111111111111',
  headPin: { revision: 3, rosterHash: 'ROSTER-HASH' },
  head: { revision: 3, admins: [] },
  isAdmin: (key: string) => h.admins.has(key),
};
vi.mock('./accountVault', () => ({
  currentAccount: async () => h.me,
  requireUnlock: async () => ({ accountKeyId: h.me.accountKeyId, sign: async (input: string) => `SIG(${input.split('\n')[0]})` }),
}));
vi.mock('./sharedDeviceTrust', () => ({ pinInviteOwner: h.pin }));
vi.mock('./api', () => ({ deviceRequest: vi.fn(), request: vi.fn(), ApiError: class extends Error {} }));
vi.mock('./environmentApi', () => ({ saveEnvironmentConnection: vi.fn() }));
vi.mock('./deviceEnrollment', () => ({ completeDeviceEnrollment: h.complete, EnrollmentIdentityChangeError: class extends Error {} }));
vi.mock('./pendingEnrollmentStore', () => ({ listPendingEnrollments: async () => [], savePending: h.savePending }));
vi.mock('./projectActions', () => ({ signableChain: (trust: { chain: unknown }) => trust.chain }));
vi.mock('./orgActions', () => ({
  loadOrgTrust: async () => ({ state: { rosters: [{ revision: 1 }], memberships: [] }, trust: { chain } }),
  memberAccount: async (m: { userId: string; username: string }) => ({ userId: m.userId, label: m.username, accountKeyId: `KEY-${m.userId}`, accountPublicKey: `PUB-${m.userId}` }),
}));
vi.mock('./orgProtocol', async (original) => ({
  ...(await original<typeof import('./orgProtocol')>()),
  verifyProvisionerIn: h.verifyProvisioner,
  verifySandboxHistory: async () => { if (!h.head) throw new Error('no'); return h.head; },
  sandboxRecordHash: async () => 'PREV-HASH',
}));
vi.mock('./sandboxApi', async (original) => ({
  ...(await original<typeof import('./sandboxApi')>()),
  sandboxApi: h.relay,
  provisionerApi: h.p,
}));

const { createSandbox, reassignSandbox, handOffSandbox, revokeSandbox, finishSandboxSetup, trustProvisioner, sandboxLifecycle, sandboxSpec, validSandboxImage } = await import('./sandboxActions');

const provisioner: OrgProvisioner = {
  deviceId: 'dev-p', deviceName: 'build-server', ownerUserId: 'owner', ownerUsername: 'owner', connectionLabel: 'dokploy', createdAt: 1, online: true,
  delegation: { version: 1, orgId: chain.orgId, deviceId: 'dev-p', ownerAccountKeyId: 'KEY-OWNER', rosterPin: chain.headPin, connectionLabel: 'dokploy', createdAt: 1, signature: 's' },
};
const record = (extra: Partial<SandboxRecord> = {}): SandboxRecord => ({
  version: 1, orgId: chain.orgId, sandboxId: 'AAAAAAAAAAAAAAAAAAAAAA', deviceId: 'dev-sbx', provisionerDeviceId: 'dev-p', revision: 2, prevHash: 'P',
  rosterPin: chain.headPin, assignee: { userId: 'bob', label: 'bob', accountKeyId: 'KEY-BOB', accountPublicKey: 'PUB-BOB' }, projects: [],
  spec: sandboxSpec('small', 'ghcr.io/dufangshi/pockymoe-sandbox:1.0.0'), keepWorkspace: false, issuedAt: 5, signerAccountKeyId: 'KEY-ADMIN', signature: 's', ...extra,
});
const view = (extra: Partial<SandboxView> = {}): SandboxView => ({
  id: 'AAAAAAAAAAAAAAAAAAAAAA', orgId: chain.orgId, name: 'api-bob', provider: 'dokploy', deviceId: 'dev-sbx', deviceName: 'api-bob', online: true,
  provisionerDeviceId: 'dev-p', provisionerOnline: true, assignee: { userId: 'bob', username: 'bob' }, assigneeAccountKeyId: 'KEY-BOB', recordRevision: 2,
  record: record(), history: [record()], handOffsFrozen: false, revocation: null, providerState: 'running', providerError: null, operation: null, status: null,
  enrolled: false, tokenPending: false, createdByUserId: 'admin', createdAt: 'c', updatedAt: 'u', deletedAt: null, ...extra,
});

beforeEach(() => {
  h.me = { userId: 'admin', accountKeyId: 'KEY-ADMIN', accountPublicKey: 'PUB-ADMIN' };
  h.head = record();
  for (const fn of [...Object.values(h.relay), ...Object.values(h.p), h.pin, h.mark, h.savePending, h.complete, h.verifyProvisioner]) fn.mockClear();
});

it('creates: relay first, then the admin-signed revision 1, then P over the encrypted channel, never with a token', async () => {
  const steps: string[] = [];
  const result = await createSandbox(chain.orgId, {
    name: ' api-bob ', member: { userId: 'bob', username: 'bob', role: 'member' }, preset: 'medium', image: 'ghcr.io/dufangshi/pockymoe-sandbox:1.0.0',
    projects: [{ projectId: '22222222-2222-4222-8222-222222222222', ceiling: { threadAccess: 'read', workspaceAccess: 'read', canCreateThreads: true }, requireApproval: true }],
  }, provisioner, (s) => steps.push(s));
  expect(steps).toEqual(['relay', 'sign', 'provisioner']);
  const created = (h.relay.create.mock.calls[0] as unknown[])[1] as Record<string, unknown>;
  expect(created).toMatchObject({ name: 'api-bob', assigneeUserId: 'bob', provider: 'dokploy' });
  expect(created.id).toMatch(/^[A-Za-z0-9_-]{22}$/);
  const signed = (h.relay.putRecord.mock.calls[0] as unknown[])[1] as SandboxRecord;
  expect(signed).toMatchObject({ sandboxId: created.id, deviceId: 'dev-sbx', provisionerDeviceId: 'dev-p', revision: 1, prevHash: null, rosterPin: chain.headPin,
    signerAccountKeyId: 'KEY-ADMIN', signature: 'SIG(pockymoe-org-sandbox-v1)', assignee: { userId: 'bob', accountKeyId: 'KEY-bob' },
    spec: { preset: 'medium', cpuMillis: 4000, memoryBytes: 8 * 2 ** 30, pids: 4096, nofile: 65536 }, keepWorkspace: false });
  // Starting conversations needs control: the signed ceiling drops it.
  expect(signed.projects[0]!.ceiling.canCreateThreads).toBe(false);
  expect(signed.projects[0]!.requireApproval).toBe(true);
  const [p, body] = h.p.create.mock.calls[0] as unknown as [string, Record<string, unknown>];
  expect(p).toBe('dev-p');
  expect(body.record).toEqual(signed);
  expect(JSON.stringify(body)).not.toMatch(/token/i);
  // P is checked under its owner's key from the verified roster.
  expect(h.pin).toHaveBeenCalledWith('dev-p', 'KEY-OWNER');
  expect(result.sentToProvisioner).toBe(true);
});

it('does not sign when the provisioner delegation does not verify against the chain', async () => {
  h.verifyProvisioner.mockRejectedValueOnce(new Error('bad'));
  await expect(trustProvisioner(chain as never, provisioner)).rejects.toMatchObject({ code: 'provisioner_untrusted' });
  await expect(trustProvisioner(chain as never, null)).rejects.toMatchObject({ code: 'no_provisioner' });
  expect(h.pin).not.toHaveBeenCalled();
});

it('a non-admin cannot create', async () => {
  h.me = { userId: 'bob', accountKeyId: 'KEY-BOB', accountPublicKey: 'PUB-BOB' };
  await expect(createSandbox(chain.orgId, { name: 'x', member: { userId: 'bob', username: 'bob', role: 'member' }, preset: 'small', image: 'img:1', projects: [] }, provisioner))
    .rejects.toMatchObject({ code: 'not_admin_here' });
  expect(h.relay.create).not.toHaveBeenCalled();
});

it('an admin reassigns with the next admin revision, the repository choice signed in it', async () => {
  for (const keep of [false, true]) {
    h.relay.putRecord.mockClear(); h.p.putRecord.mockClear();
    await reassignSandbox(view(), { userId: 'carol', username: 'carol', role: 'member' }, keep, provisioner);
    const next = (h.relay.putRecord.mock.calls[0] as unknown[])[1] as SandboxRecord;
    expect(next).toMatchObject({ revision: 3, prevHash: 'PREV-HASH', signerAccountKeyId: 'KEY-ADMIN', assignee: { userId: 'carol' }, rosterPin: chain.headPin, keepWorkspace: keep });
    const body = (h.p.putRecord.mock.calls[0] as unknown[])[2] as Record<string, unknown>;
    expect(body.record).toEqual(next);
    expect(body).not.toHaveProperty('keepWorkspace');
  }
});

it('the assignee hands off: signed by them, only the assignee changes, with their repository choice', async () => {
  h.me = { userId: 'bob', accountKeyId: 'KEY-BOB', accountPublicKey: 'PUB-BOB' };
  const target = { account: { userId: 'carol', label: 'carol', accountKeyId: 'KEY-CAROL', accountPublicKey: 'PUB-CAROL' }, certificate: null };
  await handOffSandbox(view(), target, true, provisioner);
  const next = (h.relay.putRecord.mock.calls[0] as unknown[])[1] as SandboxRecord;
  expect(next).toMatchObject({ revision: 3, signerAccountKeyId: 'KEY-BOB', assignee: target.account, projects: [], spec: record().spec, rosterPin: record().rosterPin, keepWorkspace: true });
  expect((h.p.putRecord.mock.calls[0] as unknown[])[2]).not.toHaveProperty('keepWorkspace');
});

it('someone else cannot hand it off', async () => {
  h.me = { userId: 'eve', accountKeyId: 'KEY-EVE', accountPublicKey: 'PUB-EVE' };
  await expect(handOffSandbox(view(), { account: { userId: 'carol', label: 'carol', accountKeyId: 'K', accountPublicKey: 'P' }, certificate: null }, false, provisioner)).rejects.toMatchObject({ code: 'not_assignee' });
  expect(h.relay.putRecord).not.toHaveBeenCalled();
});

it("the assignee's close revokes the head's revision and goes to the relay and to P", async () => {
  h.me = { userId: 'bob', accountKeyId: 'KEY-BOB', accountPublicKey: 'PUB-BOB' };
  const result = await revokeSandbox(view(), provisioner);
  expect(result.admin).toBe(false);
  const revocation = (h.relay.remove.mock.calls[0] as unknown[])[1] as Record<string, unknown>;
  expect(revocation).toMatchObject({ kind: 'sandbox', subjectId: 'AAAAAAAAAAAAAAAAAAAAAA/2', signerAccountKeyId: 'KEY-BOB', rosterRevision: 3 });
  expect((h.p.remove.mock.calls[0] as unknown[])[2]).toEqual({ revocation });
});

it('an offline provisioner does not stop a close; it takes the revocation from org state later', async () => {
  h.p.remove.mockRejectedValueOnce(new Error('offline'));
  const result = await revokeSandbox(view(), provisioner);
  expect(result).toMatchObject({ admin: true, sentToProvisioner: false });
});

it('lifecycle requests go to P only after its delegation verifies', async () => {
  await sandboxLifecycle(view(), provisioner, 'stop');
  expect(h.p.lifecycle).toHaveBeenCalledWith('dev-p', 'AAAAAAAAAAAAAAAAAAAAAA', 'stop');
  expect(h.pin).toHaveBeenCalledWith('dev-p', 'KEY-OWNER');
});

it("finish setup enrols with P's escrowed secret and tells P afterwards", async () => {
  h.me = { userId: 'bob', accountKeyId: 'KEY-BOB', accountPublicKey: 'PUB-BOB' };
  await finishSandboxSetup(view(), provisioner);
  expect(h.p.enrollment).toHaveBeenCalledWith('dev-p', 'AAAAAAAAAAAAAAAAAAAAAA');
  expect(h.savePending).toHaveBeenCalledWith(expect.objectContaining({ deviceId: 'dev-sbx', userId: 'bob', accountKeyId: 'KEY-BOB', enrollSecret: 'ESCROWED-SECRET' }), null);
  expect(h.complete).toHaveBeenCalled();
  expect(h.p.enrolled).toHaveBeenCalledWith('dev-p', 'AAAAAAAAAAAAAAAAAAAAAA');
});

it('finish setup is only for the verified head assignee', async () => {
  await expect(finishSandboxSetup(view(), provisioner)).rejects.toMatchObject({ code: 'not_assignee' });
  expect(h.p.enrollment).not.toHaveBeenCalled();
});

it('images need an explicit tag other than latest, or a digest', () => {
  expect(validSandboxImage('ghcr.io/dufangshi/pockymoe-sandbox:1.2.3')).toBe(true);
  expect(validSandboxImage('registry:5000/x@sha256:abc')).toBe(true);
  expect(validSandboxImage('ghcr.io/dufangshi/pockymoe-sandbox')).toBe(false);
  expect(validSandboxImage('ghcr.io/dufangshi/pockymoe-sandbox:latest')).toBe(false);
  expect(validSandboxImage('registry:5000/x')).toBe(false);
});

it('sizes stay within the connection caps where they are known', () => {
  expect(sandboxSpec('large', 'img:1', { cpuMillis: 3000, memoryBytes: 6 * 2 ** 30 })).toMatchObject({ preset: 'large', cpuMillis: 3000, memoryBytes: 6 * 2 ** 30 });
  expect(sandboxSpec('small', 'img:1', { cpuMillis: 64000, memoryBytes: 2 ** 40 })).toMatchObject({ cpuMillis: 2000, memoryBytes: 4 * 2 ** 30 });
  expect(sandboxSpec('small', 'img:1')).toMatchObject({ cpuMillis: 2000 });
});

it('creating signs the caps it was given', async () => {
  await createSandbox(chain.orgId, { name: 'x', member: { userId: 'bob', username: 'bob', role: 'member' }, preset: 'large', image: 'img:1', projects: [], caps: { cpuMillis: 3000, memoryBytes: 6 * 2 ** 30 } }, provisioner);
  expect(((h.relay.putRecord.mock.calls[0] as unknown[])[1] as SandboxRecord).spec).toMatchObject({ preset: 'large', cpuMillis: 3000, memoryBytes: 6 * 2 ** 30 });
});
