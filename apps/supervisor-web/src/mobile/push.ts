import { request } from '../lib/api';
import { relayUrl } from '../lib/relayOrigin';
import { mobileHost } from '../desktop/surface';
import type { PushSettings } from '../lib/relayPush';

let accountId: string | null = null;
let registration: string | null = null;
const key = () => `pockymoe.mobile-push:${new URL(relayUrl('relay/auth/session'), location.origin).origin}:${accountId}`;
export function restoreMobilePush(userId: string, settings: PushSettings) {
  accountId = userId;
  const saved = localStorage.getItem(key());
  registration = saved && settings.subscriptionIds.includes(saved) ? saved : null;
  return !!registration;
}
export function clearMobilePush() { accountId = null; registration = null; }
export async function registerMobilePush() {
  const user = accountId; if (!user) return null;
  const result = await mobileHost()?.push?.register();
  if (!result || accountId !== user) return null;
  const saved = await request<{ id: string }>('relay/account/notifications/native', {
    method: 'POST', body: JSON.stringify({ nativePlatform: 'apns', appKind: result.kind, deviceToken: result.token, sandbox: result.sandbox, relayOrigin: new URL(relayUrl('relay/auth/session'), location.origin).origin }),
  });
  if (accountId !== user) return null;
  registration = saved.id; localStorage.setItem(key(), saved.id);
  return saved.id;
}
export function mobilePushEnabled(settings: PushSettings) { return !!registration && settings.subscriptionIds.includes(registration); }
export async function disableMobilePush() {
  if (registration) await request('relay/account/notifications/native', { method: 'DELETE', body: JSON.stringify({ id: registration }) });
  localStorage.removeItem(key()); registration = null;
}
