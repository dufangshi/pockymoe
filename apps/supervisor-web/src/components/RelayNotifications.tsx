import { fetchRelaySession } from '../lib/api';
import { mobileHost, useHostSurface } from '../desktop/surface';
import { registerMobilePush, disableMobilePush, mobilePushEnabled, restoreMobilePush } from '../mobile/push';
import { ErrorMark } from '@pockymoe/thread-ui';
import { translate, useI18n } from '@pockymoe/thread-ui/i18n';
import { useEffect, useState } from 'react';
import { nativeAppBridge } from '../lib/nativeApp';
import {
  currentPushSubscription,
  disablePush,
  enablePush,
  loadPushSettings,
  pushSupported,
  subscriptionId,
  type PushSettings,
} from '../lib/relayPush';

export function RelayNotifications() {
  useI18n();
  const mobile = useHostSurface() === 'mobile';
  const [settings, setSettings] = useState<PushSettings | null>(null);
  const [enabled, setEnabled] = useState(false);
  const [busy, setBusy] = useState(true);
  const [error, setError] = useState('');
  // A failed read of the settings can be retried from its mark.
  const [loadFailed, setLoadFailed] = useState(false);
  const supported = pushSupported();
  const native = nativeAppBridge();
  async function refresh() {
    setLoadFailed(false);
    try {
      const next = await loadPushSettings();
      setSettings(next);
      if (mobile) { const session = await fetchRelaySession(); if (session.user) restoreMobilePush(session.user.id, next); }
      const sub = supported && !native && !mobile ? await currentPushSubscription() : null;
      setEnabled(
        mobile ? mobilePushEnabled(next) : !!sub &&
          Notification.permission === 'granted' &&
          next.subscriptionIds.includes(await subscriptionId(sub.endpoint)),
      );
    } catch (e) {
      setLoadFailed(true);
      setError(
        e instanceof Error
          ? e.message
          : translate("workbench.unableToLoadNotificationSettings"),
      );
    } finally {
      setBusy(false);
    }
  }
  useEffect(() => {
    void refresh();
  }, [mobile]);
  function toggle() {
    if (!settings) return;
    setBusy(true);
    setError('');
    // Request permission immediately in the click handler, before other awaits.
    const operation = mobile ? enabled ? disableMobilePush() : registerMobilePush() : enabled
      ? disablePush()
      : enablePush(settings.publicKey, Notification.requestPermission());
    void operation.then(refresh).catch((e) => {
      setError(
        e instanceof Error ? e.message : translate("workbench.unableToChangeNotifications"),
      );
      setBusy(false);
    });
  }
  const retry = () => {
    setBusy(true);
    setError('');
    void refresh();
  };
  const [nativePush, setNativePush] = useState(false);
  const [platform, setPlatform] = useState('');
  useEffect(() => { let current = true; void mobileHost()?.capabilities().then(caps => { if (current && caps.surface === 'mobile') { setNativePush(caps.nativePush); setPlatform(caps.platform); } }); return () => { current = false; }; }, [mobile]);
  const mark = error ? <ErrorMark message={error} onRetry={loadFailed ? retry : undefined} /> : null;
  if (mobile) return <section className="grid gap-4 py-6">
    <h2 className="text-base font-semibold">{translate('settings.notificationsTab')}</h2>
    <p className="text-sm text-[var(--theme-fg-muted)]">{translate('workbench.tapASystemNotificationToOpenIts')}</p>
    {platform === 'android' ? <p className="text-sm">{translate('workbench.allowNotificationsAndKeepTheMonitoringService')} {mark}</p> : <div className="flex items-center gap-2"><button type="button" className="relay-button-primary min-h-11" disabled={busy || !settings?.nativePushAvailable || !nativePush} onClick={toggle}>{translate(enabled ? 'workbench.disableNotifications' : 'workbench.enableNotifications')}</button>{mark}{!busy && (!settings?.nativePushAvailable || !nativePush) && <ErrorMark kind="unavailable" message={translate('workbench.thisRelayHasNotConfiguredApplePush')} />}</div>}
  </section>;
  if (native) return (
    <section className="grid gap-4 py-6">
      <h2 className="text-base font-semibold">{translate("settings.notificationsBrowser")}</h2>
      <p className="text-sm text-[var(--theme-fg-muted)]">{translate("workbench.tapASystemNotificationToOpenIts")}</p>
      <p className="text-sm">{native.platform === 'ios'
        ? settings?.nativePushAvailable ? translate("workbench.backgroundPushIsAvailableOnThisRelay") : translate("workbench.thisRelayHasNotConfiguredApplePush")
        : translate("workbench.allowNotificationsAndKeepTheMonitoringService")} {mark}</p>
      <div className="flex flex-wrap gap-3">
        <button className="relay-button-primary min-h-11" onClick={() => native.notificationSettings()}>{translate("workbench.openNotificationSettings")}</button>
        <button className="relay-button-secondary min-h-11" onClick={() => native.changeRelay()}>{translate("workbench.changeRelay")}</button>
      </div>
    </section>
  );
  // A browser that blocked notifications, or cannot use Web Push here, keeps the
  // button in place, disabled, with the reason behind an unavailable mark (§11).
  const blocked = supported && Notification.permission === 'denied' && !enabled;
  const unavailable = !supported
    ? translate("workbench.thisBrowserCannotEnableWebPushHere")
    : blocked ? translate("workbench.notificationsAreBlockedAllowThemInThis") : null;
  return (
    <div className="relay-browser-notifications grid gap-2">
      <div className="settings-row">
        <div className="settings-row-copy">
          <h3 className="settings-section-title">{translate("settings.notificationsBrowser")}</h3>
          <p className="settings-row-desc">{translate("workbench.notifyThisBrowserWhenAThreadTurn")}</p>
          <p className="settings-hint settings-row-desc">{translate("workbench.pagesCanBeClosedClickingANotification")}</p>
        </div>
        <div className="settings-row-control">
          {supported ? (
            <span role="status" className="text-xs text-[var(--theme-fg-muted)]">
              {busy
                ? translate("workbench.checkingNotifications")
                : enabled
                  ? translate("workbench.enabledInThisBrowser")
                  : translate("workbench.disabledInThisBrowser")}
            </span>
          ) : null}
          <button
            type="button"
            className={`${enabled ? 'relay-button-secondary' : 'relay-button-primary'} min-h-10`}
            disabled={busy || !settings || Boolean(unavailable)}
            onClick={toggle}
          >
            {enabled ? translate("workbench.disableNotifications") : translate("workbench.enableNotifications")}
          </button>
          {mark}
          {unavailable && !busy ? <ErrorMark kind="unavailable" message={unavailable} /> : null}
        </div>
      </div>
      {/* Where the subscription lives: a note, never hidden by a pack (§15). */}
      <p className="settings-note settings-section-desc">{translate("workbench.enableSeparatelyInEachBrowserSigningOut")}</p>
    </div>
  );
}
