import { useCallback, useEffect, useRef, useState } from 'react';
import { translate as t } from '@pockymoe/thread-ui/i18n';
import { relayModeActive, request } from './api';
import { useDeviceResource } from './useDeviceResource';

export type NotificationScope = 'subscribed' | 'all' | 'selected';
export interface NotificationDevice { deviceId: string; name: string }
export interface NotificationWorkspace { deviceId: string; workspaceId: string; name: string; deviceName: string }
export interface NotificationSettings { scope: NotificationScope; devices: NotificationDevice[]; workspaces: NotificationWorkspace[] }
export const NOTIFICATION_CHANGE = 'pockymoe:notification-settings';
export const notificationRoot = () => relayModeActive() ? 'relay/account/notifications' : 'api/account/notifications';
export function notifyNotificationChange() {
  window.dispatchEvent(new Event(NOTIFICATION_CHANGE));
  // Invalidation only; account preferences and subscriptions remain on the server.
  try { localStorage.setItem('pockymoe.notification-revision', `${Date.now()}:${Math.random()}`); } catch { /* Other tabs refresh on focus. */ }
}
export async function fetchNotificationSettings(signal?: AbortSignal) {
  const value = await request<NotificationSettings>(`${notificationRoot()}/preferences`, { cache: 'no-store', ...(signal ? { signal } : {}) });
  if (!['subscribed', 'all', 'selected'].includes(value.scope) || !Array.isArray(value.devices) || !Array.isArray(value.workspaces)) throw new Error(t('settings.notificationsLoadFailed'));
  return value;
}
export function turnSubscriptionPath(device: string | null, thread: string, turn: string) {
  const ids = [thread, turn].map(encodeURIComponent).join('/');
  return `${notificationRoot()}/turns/${relayModeActive() ? `${encodeURIComponent(device!)}/` : ''}${ids}`;
}

export function useNotificationSettings() {
  const scopeKey = relayModeActive() ? 'account' : 'local';
  const resource = useDeviceResource<NotificationSettings>(
    scopeKey,
    'notifications/preferences',
    () => fetchNotificationSettings(AbortSignal.timeout(15000)),
  );
  const { set: setResource } = resource;
  const value = resource.data ?? null;
  const [saving, setSaving] = useState(false);
  const [saveError, setSaveError] = useState<string | null>(null);
  const [saved, setSaved] = useState(false);
  const mutation = useRef(false);
  const failedSave = useRef<NotificationSettings | null>(null);
  const quietRefresh = useCallback(async () => {
    if (mutation.current) return;
    try {
      const next = await fetchNotificationSettings(AbortSignal.timeout(15000));
      if (!mutation.current) {
        setResource(next);
        failedSave.current = null;
      }
    } catch {
      // Background refreshes on focus or cross-tab notice keep the shown choices quietly (§11).
    }
  }, [setResource]);
  useEffect(() => {
    const visible = () => { if (document.visibilityState !== 'hidden') void quietRefresh(); };
    const storage = (event: StorageEvent) => { if (event.key === 'pockymoe.notification-revision') visible(); };
    window.addEventListener('focus', visible);
    window.addEventListener(NOTIFICATION_CHANGE, visible);
    window.addEventListener('storage', storage);
    document.addEventListener('visibilitychange', visible);
    return () => {
      window.removeEventListener('focus', visible);
      window.removeEventListener(NOTIFICATION_CHANGE, visible);
      window.removeEventListener('storage', storage);
      document.removeEventListener('visibilitychange', visible);
    };
  }, [quietRefresh]);
  const save = useCallback(async (next: NotificationSettings) => {
    if (mutation.current || !value) return false;
    const previous = value;
    mutation.current = true;
    setResource(next); setSaving(true); setSaveError(null); setSaved(false);
    try {
      const result = await request<NotificationSettings>(`${notificationRoot()}/preferences`, { method: 'PUT', body: JSON.stringify(next), signal: AbortSignal.timeout(15000) });
      setResource(result); setSaved(true); failedSave.current = null;
      notifyNotificationChange();
      return true;
    } catch {
      setResource(previous); setSaveError(t('settings.notificationsSaveFailed')); failedSave.current = next;
      return false;
    } finally {
      mutation.current = false;
      setSaving(false);
    }
  }, [value, setResource]);
  const retry = () => { if (failedSave.current) void save(failedSave.current); else void resource.reload(); };
  const error = saveError ?? (resource.error ? t('settings.notificationsLoadFailed') : null);
  return { value, loading: resource.loading, saving, saved, error, save, retry };
}
