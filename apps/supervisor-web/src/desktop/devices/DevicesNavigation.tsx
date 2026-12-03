import { useContext, useEffect, useState, useSyncExternalStore } from 'react';
import { useLocation, useNavigate, useSearchParams } from 'react-router-dom';
import type { RelayDeviceDto } from '@pockymoe/shared';
import { useI18n } from '@pockymoe/thread-ui/i18n';
import { ProtectDevicesButton } from '../../components/RemoteProtectionControls';
import { sharedItems } from '../../components/sharedAccess/model';
import { useAccountShareAttention } from '../../components/sharedAccess/useAccountShareAttention';
import { devicesHref } from '../../lib/devicesRoute';
import { useDeviceProtection } from '../../lib/useDeviceProtection';
import { getTransportStatus } from '../../lib/relayTransport';
import { orgAttention, useOrgList } from '../../pages/orgs/useOrgs';
import { DesktopStoreContext, MobileIndexContext } from '../data/context';
import './devices.css';

const HUB_TABS = ['devices', 'shared', 'orgs'] as const;
type AccountHubTab = (typeof HUB_TABS)[number];

export function DevicesPageTabs({
  devices,
  shared,
  pending = 0,
  orgs,
  orgsWaiting = 0,
}: {
  devices?: number | undefined;
  shared?: number | undefined;
  pending?: number | undefined;
  orgs?: number | undefined;
  orgsWaiting?: number | undefined;
}) {
  const { t } = useI18n();
  const location = useLocation();
  const navigate = useNavigate();
  const [params, setParams] = useSearchParams();
  const onOrgs = location.pathname === '/desktop/orgs' || location.pathname.startsWith('/desktop/orgs/');
  const tab: AccountHubTab = onOrgs ? 'orgs' : params.get('tab') === 'shared' ? 'shared' : 'devices';
  const choose = (next: AccountHubTab) => {
    if (next === 'orgs') {
      if (!onOrgs) navigate('/desktop/orgs');
      return;
    }
    if (onOrgs) {
      navigate(next === 'shared' ? devicesHref('?tab=shared') : devicesHref());
      return;
    }
    setParams(previous => {
      const value = new URLSearchParams(previous);
      if (next === 'shared') value.set('tab', next);
      else value.delete('tab');
      return value;
    });
  };
  return (
    <div className="pd-segment devices-page-tabs" role="tablist" aria-label={t('sharing.pageTabs')}>
      {HUB_TABS.map(id => {
        const label = id === 'devices' ? t('devices.devices') : id === 'shared' ? t('sharing.tabSharing') : t('orgs.title');
        const count = id === 'devices' ? devices : id === 'shared' ? shared : orgs;
        const controls = !onOrgs && (id === 'devices' || id === 'shared') ? `devices-page-panel-${id}` : undefined;
        return (
          <button
            key={id}
            type="button"
            id={`devices-page-tab-${id}`}
            role="tab"
            aria-selected={tab === id}
            aria-controls={controls}
            tabIndex={tab === id ? 0 : -1}
            onClick={() => choose(id)}
            onKeyDown={event => {
              if (!['ArrowLeft', 'ArrowRight', 'Home', 'End'].includes(event.key)) return;
              event.preventDefault();
              const at = HUB_TABS.indexOf(tab);
              const next = event.key === 'Home'
                ? HUB_TABS[0]
                : event.key === 'End'
                  ? HUB_TABS[HUB_TABS.length - 1]!
                  : HUB_TABS[(at + (event.key === 'ArrowRight' ? 1 : HUB_TABS.length - 1)) % HUB_TABS.length]!;
              choose(next);
              requestAnimationFrame(() => document.getElementById(`devices-page-tab-${next}`)?.focus());
            }}
          >
            {label}
            {count !== undefined ? <span className="devices-page-tab-count">{count}</span> : null}
            {id === 'shared' && pending > 0 ? <span className="devices-page-tab-review">{t('sharing.toReview', { count: pending })}</span> : null}
            {id === 'orgs' && orgsWaiting > 0 ? <span className="devices-page-tab-review" aria-label={t('orgs.waitingCount', { count: orgsWaiting })}>{orgsWaiting}</span> : null}
          </button>
        );
      })}
    </div>
  );
}

/** Shared top-level Devices / Sharing / Organizations bar hydrated from account state for /desktop/orgs. */
export function AccountHubTabs() {
  const desktopStore = useContext(DesktopStoreContext);
  const mobileStore = useContext(MobileIndexContext);
  const store = desktopStore ?? mobileStore;
  const storeDevices = useSyncExternalStore(
    listener => store ? store.subscribe(listener) : () => {},
    () => store?.getSnapshot().devices.length,
    () => undefined,
  );
  const { portal, attention } = useAccountShareAttention();
  const { data: orgList } = useOrgList();
  const devices = storeDevices ?? portal?.devices.length;
  const shared = portal ? sharedItems(portal, 'in').length + sharedItems(portal, 'out').length : undefined;
  return (
    <DevicesPageTabs
      devices={devices}
      shared={shared}
      pending={attention.size}
      orgs={orgList?.orgs.length}
      orgsWaiting={orgAttention(orgList)}
    />
  );
}

function ProtectionProbe({ id, report }: { id: string; report: (id: string, unprotected: boolean) => void }) {
  const [transport, setTransport] = useState(() => getTransportStatus(id));
  useEffect(() => {
    const update = (event: Event) => { const next = (event as CustomEvent<NonNullable<typeof transport>>).detail; if (next.deviceId === id) setTransport(next); };
    window.addEventListener('remote-codex-transport', update);
    return () => window.removeEventListener('remote-codex-transport', update);
  }, [id]);
  const protection = useDeviceProtection(id, transport ?? undefined);
  useEffect(() => { report(id, protection === 'not-protected' || protection === 'certificate-missing' || protection === 'pending'); }, [id, protection, report]);
  return null;
}
export function UnprotectedDevicesButton({ devices }: { devices: RelayDeviceDto[] }) {
  const [unprotected, setUnprotected] = useState<Record<string, boolean>>({});
  const [report] = useState(() => (id: string, value: boolean) => setUnprotected(previous => previous[id] === value ? previous : { ...previous, [id]: value }));
  return <>{devices.map(device => <ProtectionProbe key={device.id} id={device.id} report={report} />)}{devices.some(device => unprotected[device.id]) ? <ProtectDevicesButton devices={devices} all /> : null}</>;
}
