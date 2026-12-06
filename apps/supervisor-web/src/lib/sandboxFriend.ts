// Whose account a standalone sandbox joins (docs/environments.md, "Joining an
// account"). "Mine": this browser makes the device token and the account-key
// enrolment exactly as Devices → Add device does and hands them to the host
// over the encrypted device channel. "A friend's": the host keeps the sandbox
// stopped, the relay puts an offer in the friend's Site Inbox, and on Accept
// the friend's browser does the same for their account and sends it to the
// host, verified as the offering owner's device, over that channel.
import { requireUnlock } from './accountVault';
import { createRelayDevice, deleteRelayDevice, deviceRequest, encryptedDeviceRequest, request } from './api';
import { prepareDeviceEnrollment, deletePendingEnrollment } from './deviceEnrollment';
import { validateDeviceSetupToken } from './deviceSetupCommands';
import {
  createStandaloneSandbox,
  deleteStandaloneSandbox,
  type CreateStandaloneSandboxInput,
  type SandboxFriendDto,
  type SandboxResourceDto,
} from './environmentApi';
import { relayOrigin } from './relayOrigin';
import type { SandboxRelaySetup } from './sandboxSetupCommand';
import { pinInviteOwner } from './sharedDeviceTrust';
import { errorCodeOf, sandboxErrorText } from './sandboxApi';
import { translate, type TranslationKey } from '@pockymoe/thread-ui/i18n';

export interface FriendAccount {
  userId: string;
  username: string;
  avatarUrl?: string | null;
  accountKeyId: string;
  accountPublicKey: string;
}

export type SandboxOfferStatus = 'pending' | 'accepted' | 'declined' | 'cancelled';
export interface SandboxOffer {
  id: string;
  hostDeviceId: string;
  hostDeviceName: string;
  creatorUsername: string;
  friendUserId: string;
  friendUsername: string;
  sandboxId: string;
  name: string;
  status: SandboxOfferStatus;
  deviceId?: string | null;
  updatedAt: string;
}

const json = (method: string, body?: unknown): RequestInit => ({
  method,
  ...(body === undefined ? {} : { body: JSON.stringify(body) }),
});

/** Who a username is, with the account key a sandbox would bind to. */
export function lookupAccount(username: string, signal?: AbortSignal) {
  return request<FriendAccount>(
    `relay/accounts/lookup?username=${encodeURIComponent(username.trim().replace(/^@/, ''))}`,
    { cache: 'no-store', ...(signal ? { signal } : {}) },
  );
}

export const offerApi = {
  list: (hostDeviceId: string) =>
    request<{ offers: SandboxOffer[] }>(`relay/sandbox-offers?deviceId=${encodeURIComponent(hostDeviceId)}`, { cache: 'no-store' }),
  create: (body: {
    hostDeviceId: string; sandboxId: string; name: string; friendUserId: string;
    cpu: number; memoryBytes: number; profile: string; hostMounts: boolean;
  }) => request<{ offer: SandboxOffer }>('relay/sandbox-offers', json('POST', body)),
  accept: (id: string, deviceId: string) =>
    request<{ offer: SandboxOffer }>(`relay/sandbox-offers/${encodeURIComponent(id)}/accept`, json('POST', { deviceId })),
  decline: (id: string) => request<{ offer: SandboxOffer }>(`relay/sandbox-offers/${encodeURIComponent(id)}/decline`, json('POST', {})),
  cancel: (id: string) => request<{ offer: SandboxOffer }>(`relay/sandbox-offers/${encodeURIComponent(id)}/cancel`, json('POST', {})),
};

/** A new device of the signed-in account and its pending enrolment, as Add device makes them. */
async function newAccountDevice(name: string, reverify: <T>(action: () => Promise<T>) => Promise<T>) {
  await requireUnlock('bind-device');
  const created = await reverify(() => createRelayDevice({ name }));
  try {
    validateDeviceSetupToken(created.token);
    const binding = await prepareDeviceEnrollment(created.device.id);
    const setup: Required<Omit<SandboxRelaySetup, 'webOrigin'>> & { webOrigin: string } = {
      relayServerUrl: relayOrigin(),
      relayAgentToken: created.token,
      webOrigin: globalThis.location.origin,
      accountKey: binding.accountPublicKey,
      enrollSecret: binding.enrollSecret,
    };
    return { deviceId: created.device.id, setup };
  } catch (error) {
    await discardDevice(created.device.id);
    throw error;
  }
}

/** Undo a device made for a sandbox that did not take it. */
async function discardDevice(deviceId: string) {
  await deleteRelayDevice(deviceId).catch(() => {});
  await deletePendingEnrollment(deviceId).catch(() => {});
}

const passthrough = <T>(action: () => Promise<T>) => action();

/**
 * "My account": the sandbox boots as a new device of this account. The token
 * and enrolment secret go to the host only inside the encrypted channel; if the
 * host refuses, the device made for it is removed again.
 */
export async function createSandboxForMe(
  hostDeviceId: string,
  input: CreateStandaloneSandboxInput,
  reverify: <T>(action: () => Promise<T>) => Promise<T> = passthrough,
) {
  const { deviceId, setup } = await newAccountDevice(input.name?.trim() || 'sandbox', reverify);
  try {
    return await encryptedDeviceRequest<SandboxResourceDto>(hostDeviceId, 'api/sandboxes', json('POST', { ...input, ...setup }));
  } catch (error) {
    await discardDevice(deviceId);
    throw error;
  }
}

/**
 * "A friend's account": a stopped sandbox that waits for them, and the offer
 * in their Site Inbox. If the relay refuses the offer, the sandbox is deleted
 * so none waits for an offer nobody received.
 */
export async function offerSandbox(hostDeviceId: string, input: CreateStandaloneSandboxInput, friend: FriendAccount) {
  const { relayServerUrl: _u, relayAgentToken: _t, webOrigin: _w, accountKey: _k, enrollSecret: _s, ...rest } = input;
  const created = await createStandaloneSandbox({
    ...rest,
    start: false,
    friend: { userId: friend.userId, username: friend.username, accountKeyId: friend.accountKeyId, accountPublicKey: friend.accountPublicKey },
  }, hostDeviceId);
  try {
    await offerApi.create({
      hostDeviceId,
      sandboxId: created.id,
      name: created.name,
      friendUserId: friend.userId,
      cpu: created.limits.cpu,
      memoryBytes: created.limits.memoryBytes,
      profile: created.profile,
      hostMounts: (created.extraMounts?.length ?? 0) + (created.signInMounts?.length ?? 0) > 0,
    });
  } catch (error) {
    await deleteStandaloneSandbox(created.id, hostDeviceId).catch(() => {});
    throw error;
  }
  return created;
}

/** The owner withdraws a waiting offer: the relay first (the friend can no longer accept), then the host. */
export async function cancelOffer(hostDeviceId: string, sandboxId: string, offerId: string | null) {
  if (offerId) await offerApi.cancel(offerId);
  return withdrawOnHost(hostDeviceId, sandboxId);
}

/** The host forgets an offer the relay says was answered with no, or withdrawn. */
export function withdrawOnHost(hostDeviceId: string, sandboxId: string) {
  return deviceRequest<{ friend: SandboxFriendDto }>(hostDeviceId, `api/sandboxes/${encodeURIComponent(sandboxId)}/friend`, json('DELETE'));
}

export interface IncomingOffer {
  offerId: string;
  sandboxId: string;
  name: string;
  hostDeviceId: string;
  creatorAccountKeyId: string;
}

/**
 * The friend accepts: a device of their account and its enrolment, sent to the
 * host only after the host's certificate verifies under the offering owner's
 * key, then recorded on the relay. The new device finishes its enrolment from
 * this browser when it first comes online (quiet enrolment, or Finish protection).
 */
export async function acceptOffer(offer: IncomingOffer, reverify: <T>(action: () => Promise<T>) => Promise<T> = passthrough) {
  await pinInviteOwner(offer.hostDeviceId, offer.creatorAccountKeyId);
  const { deviceId, setup } = await newAccountDevice(offer.name || 'sandbox', reverify);
  try {
    await encryptedDeviceRequest(
      offer.hostDeviceId,
      `api/transport/sandbox-offers/${encodeURIComponent(offer.sandboxId)}/accept`,
      json('POST', { deviceId, ...setup }),
    );
  } catch (error) {
    await discardDevice(deviceId);
    throw error;
  }
  await offerApi.accept(offer.offerId, deviceId);
  return deviceId;
}

const FRIEND_CODES = new Set([
  'account_not_found', 'account_key_missing', 'account_is_self', 'sandbox_offer_exists', 'sandbox_offer_limit',
  'sandbox_offer_closed', 'sandbox_offer_not_found', 'sandbox_offer_account_mismatch', 'sandbox_offer_unavailable',
  'sandbox_waiting_for_friend',
]);

/** The reader's words for a refusal of this flow; others read as `fallback`, or the sandbox wording. */
export function sandboxFriendErrorText(error: unknown, fallback?: string) {
  const code = errorCodeOf(error);
  if (code && FRIEND_CODES.has(code)) return translate(`environments.friend.error.${code}` as TranslationKey);
  return fallback ?? sandboxErrorText(error);
}
