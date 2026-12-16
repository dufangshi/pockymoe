import { ProductHeader } from '../components/ProductHeader';
import { SessionReconnect } from '../components/auth/SessionReconnect';
import { translate } from '@pockymoe/thread-ui/i18n';
import { useContext, useEffect, useState } from 'react';
import { Navigate, useLocation, useNavigate } from 'react-router-dom';
import { fetchRelaySession } from '../lib/api';
import { useAppShellNav } from '../components/AppShellNavContext';
import { beginOpeningThread, isOpeningThread } from '../lib/openingThread';
import { threadHref } from '../lib/relayRoutes';
import { hasPreparedThread } from '../pages/threadCaches';
import { DesktopIndexStore, DesktopStoreContext } from './data';
import { MobileIndexContext } from './data/context';
import { useHostSurface } from './surface';
import DevicesPage from './devices';
import { DesktopMapPage } from './MapPage';

/** Wide browsers consume the persistent shell's index and the client's frame. */
export default function WebDevicesRoute() {
  const store = useContext(DesktopStoreContext);
  const navigate = useNavigate();
  return store ? <DesktopMapPage visible mapVisible={false} revealKey={null} onOpen={target => {
    const thread = store.getSnapshot().threads.find(thread => thread.key === target);
    if (!thread) return;
    const path = threadHref(thread.id, thread.deviceId);
    if (isOpeningThread(target) || isOpeningThread(path)) return;
    if (!hasPreparedThread(thread.id, thread.deviceId)) beginOpeningThread(path);
    navigate(path);
  }} /> : <StandaloneWebDevicesRoute />;
}
function StandaloneWebDevicesRoute() {
  const shell = useAppShellNav();
  const location = useLocation();
  // The mobile host already keeps the account's index; the page uses it.
  const mobileIndex = useContext(MobileIndexContext);
  const mobile = useHostSurface() === 'mobile';
  const [ownStore, setStore] = useState<DesktopIndexStore | null>(null);
  const store = mobile ? mobileIndex : ownStore;
  const [signedOut, setSignedOut] = useState(false);
  const [failure, setFailure] = useState<string | null>(null);
  const [attempt, setAttempt] = useState(0);
  useEffect(() => {
    let cancelled = false, created: DesktopIndexStore | undefined;
    void (async () => {
      const session = await fetchRelaySession();
      if (cancelled) return;
      if (!session.authenticated || !session.user || session.user.role === 'admin') { setSignedOut(true); return; }
      if (mobile) return;
      created = new DesktopIndexStore(session.user.id, undefined, { liveDevices: 'focused' }); await created.hydrate();
      if (cancelled) return;
      setStore(created); created.start();
    })().catch(error => { if (!cancelled) setFailure(String(error)); });
    return () => { cancelled = true; created?.stop(); };
  }, [mobile, attempt]);
  if (failure && !store) return <SessionReconnect error={failure} retry={() => { setFailure(null); setAttempt(value => value + 1); }} />;
  if (signedOut) return <Navigate to={'/relay-portal?returnTo=' + encodeURIComponent(location.pathname + location.search)} replace />;
  if (!store) return null;
  return <DesktopStoreContext.Provider value={store}>
    <div className="pd-web-page" data-theme-effective={shell?.effectiveTheme} data-theme-mode={shell?.themeMode}>
      <ProductHeader title={translate('devices.devices')} />
      <DevicesPage {...(shell?.openThreadMap ? { onRevealDevice: shell.openThreadMap } : {})} />
    </div>
  </DesktopStoreContext.Provider>;
}
