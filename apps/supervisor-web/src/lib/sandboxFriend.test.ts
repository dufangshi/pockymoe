import { beforeEach, expect, it, vi } from 'vitest';

const m = vi.hoisted(() => ({
  requireUnlock: vi.fn(async () => ({})),
  createRelayDevice: vi.fn(async () => ({ device: { id: 'dev-new' }, token: 'rcd_0123456789abcdef0123' })),
  deleteRelayDevice: vi.fn(async () => ({ id: 'dev-new' })),
  encryptedDeviceRequest: vi.fn(async () => ({ id: 'sbx-1' })),
  deviceRequest: vi.fn(async () => ({ friend: { state: 'cancelled' } })),
  request: vi.fn(async () => ({ offer: { id: 'o1' } })),
  prepareDeviceEnrollment: vi.fn(async () => ({ accountPublicKey: 'pk-me', enrollSecret: 'secret-1' })),
  deletePendingEnrollment: vi.fn(async () => true),
  createStandaloneSandbox: vi.fn(async () => ({ id: 'sbx-1', name: 'dev-box', limits: { cpu: 2, memoryBytes: 4 }, profile: 'standard', extraMounts: [], signInMounts: [] })),
  deleteStandaloneSandbox: vi.fn(async () => ({})),
  pinInviteOwner: vi.fn(async () => {}),
}));
vi.mock('./accountVault', () => ({ requireUnlock: m.requireUnlock }));
vi.mock('./api', () => ({
  createRelayDevice: m.createRelayDevice, deleteRelayDevice: m.deleteRelayDevice, encryptedDeviceRequest: m.encryptedDeviceRequest,
  deviceRequest: m.deviceRequest, request: m.request,
}));
vi.mock('./deviceEnrollment', () => ({ prepareDeviceEnrollment: m.prepareDeviceEnrollment, deletePendingEnrollment: m.deletePendingEnrollment }));
vi.mock('./environmentApi', () => ({ createStandaloneSandbox: m.createStandaloneSandbox, deleteStandaloneSandbox: m.deleteStandaloneSandbox }));
vi.mock('./sharedDeviceTrust', () => ({ pinInviteOwner: m.pinInviteOwner }));
vi.mock('./relayOrigin', () => ({ relayOrigin: () => 'https://relay.example' }));

import { acceptOffer, cancelOffer, createSandboxForMe, offerSandbox } from './sandboxFriend';

beforeEach(() => { vi.clearAllMocks(); });

it('my account: a new device and enrolment go to the host only over the encrypted channel', async () => {
  await createSandboxForMe('host-1', { name: 'dev-box', start: true });
  expect(m.requireUnlock).toHaveBeenCalledWith('bind-device');
  expect(m.createRelayDevice).toHaveBeenCalledWith({ name: 'dev-box' });
  expect(m.encryptedDeviceRequest).toHaveBeenCalledWith('host-1', 'api/sandboxes', expect.objectContaining({ method: 'POST' }));
  const init = (m.encryptedDeviceRequest.mock.calls[0] as unknown[])[2] as RequestInit;
  const body = JSON.parse(String(init.body));
  expect(body).toEqual(expect.objectContaining({
    name: 'dev-box', start: true, relayServerUrl: 'https://relay.example', relayAgentToken: 'rcd_0123456789abcdef0123',
    accountKey: 'pk-me', enrollSecret: 'secret-1', webOrigin: globalThis.location.origin,
  }));
  expect(m.request).not.toHaveBeenCalled();
});

it('my account: a host that refuses leaves no device or pending enrolment behind', async () => {
  m.encryptedDeviceRequest.mockRejectedValueOnce(new Error('refused'));
  await expect(createSandboxForMe('host-1', {})).rejects.toThrow('refused');
  expect(m.deleteRelayDevice).toHaveBeenCalledWith('dev-new');
  expect(m.deletePendingEnrollment).toHaveBeenCalledWith('dev-new');
});

it('a friend\'s: the sandbox waits stopped with no Relay fields, and is deleted if the relay refuses the offer', async () => {
  const friend = { userId: 'u-bob', username: 'bob', accountKeyId: 'k-bob', accountPublicKey: 'pk-bob' };
  await offerSandbox('host-1', { name: 'dev-box', start: true, relayAgentToken: 'x', enrollSecret: 'y' }, friend);
  expect(m.createStandaloneSandbox).toHaveBeenCalledWith({ name: 'dev-box', start: false, friend }, 'host-1');
  expect(m.request).toHaveBeenCalledWith('relay/sandbox-offers', expect.objectContaining({ method: 'POST' }));
  m.request.mockRejectedValueOnce(new Error('relay refused'));
  await expect(offerSandbox('host-1', {}, friend)).rejects.toThrow('relay refused');
  expect(m.deleteStandaloneSandbox).toHaveBeenCalledWith('sbx-1', 'host-1');
});

it('the friend accepts only after pinning the owner\'s key, and undoes the device when the host refuses', async () => {
  const offer = { offerId: 'o1', sandboxId: 'sbx-1', name: 'dev-box', hostDeviceId: 'host-1', creatorAccountKeyId: 'k-alice' };
  await acceptOffer(offer);
  expect(m.pinInviteOwner).toHaveBeenCalledWith('host-1', 'k-alice');
  expect(m.pinInviteOwner.mock.invocationCallOrder[0]!).toBeLessThan(m.createRelayDevice.mock.invocationCallOrder[0]!);
  expect(m.encryptedDeviceRequest).toHaveBeenCalledWith('host-1', 'api/transport/sandbox-offers/sbx-1/accept', expect.anything());
  expect(m.request).toHaveBeenCalledWith('relay/sandbox-offers/o1/accept', expect.objectContaining({ body: JSON.stringify({ deviceId: 'dev-new' }) }));

  vi.clearAllMocks();
  m.encryptedDeviceRequest.mockRejectedValueOnce(new Error('host refused'));
  await expect(acceptOffer(offer)).rejects.toThrow('host refused');
  expect(m.deleteRelayDevice).toHaveBeenCalledWith('dev-new');
  expect(m.request).not.toHaveBeenCalled();

  // A host whose certificate does not verify under the owner's key gets nothing.
  vi.clearAllMocks();
  m.pinInviteOwner.mockRejectedValueOnce(new Error('account_mismatch'));
  await expect(acceptOffer(offer)).rejects.toThrow('account_mismatch');
  expect(m.createRelayDevice).not.toHaveBeenCalled();
});

it('withdrawing tells the relay first, then the host', async () => {
  await cancelOffer('host-1', 'sbx-1', 'o1');
  expect(m.request).toHaveBeenCalledWith('relay/sandbox-offers/o1/cancel', expect.anything());
  expect(m.deviceRequest).toHaveBeenCalledWith('host-1', 'api/sandboxes/sbx-1/friend', expect.objectContaining({ method: 'DELETE' }));
  expect(m.request.mock.invocationCallOrder[0]!).toBeLessThan(m.deviceRequest.mock.invocationCallOrder[0]!);
});
