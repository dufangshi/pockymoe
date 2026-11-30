import './navigation.css';
import { CalendarClock, LayoutDashboard, Monitor } from 'lucide-react';
import { translate, useI18n } from '@pockymoe/thread-ui/i18n';
import { useLocation, useNavigate } from 'react-router-dom';
import { hasThreadDockContext } from './context';
import { useDesktopSelector } from './data';
import { buildActivityItems } from './data/activity';

/** Global entries have one order and selected state in the client and browser.
    On thread pages the right dock owns Schedules alongside Git and environments,
    so the rail keeps its Schedules page shortcut only on pages without a thread dock. */
export function ShellRail({ openMap, mapVisible = false, mapShortcut }: { openMap(): void; mapVisible?: boolean; mapShortcut?: string }) {
  useI18n();
  const navigate = useNavigate(), location = useLocation();
  const waiting = useDesktopSelector(index => new Set(buildActivityItems(index).filter(item => item.state === 'needsInput').map(item => item.rootThreadKey ?? item.key)).size);
  const devices = location.pathname.startsWith('/desktop/devices');
  const schedules = location.pathname === '/schedules';
  const showSchedulesEntry = !hasThreadDockContext(location.pathname, mapVisible);
  return <><button data-desktop-map-link aria-label={waiting ? translate('desktopShell.mapWaiting', { count: waiting }) : translate('desktopShell.map')} aria-pressed={mapVisible} title={mapShortcut ? translate('desktopShell.mapShortcut', { shortcut: mapShortcut }) : translate('desktopShell.map')} onClick={openMap}><LayoutDashboard data-icon="thread-map" />{waiting ? <span className="desktop-map-badge">{waiting}</span> : null}</button><button aria-label={translate('desktopShell.devices')} title={translate('desktopShell.devices')} aria-pressed={devices} onClick={() => navigate('/desktop/devices')}><Monitor data-icon="devices" /></button>{showSchedulesEntry ? <button aria-label={translate('schedules.title')} title={translate('schedules.title')} aria-pressed={schedules} onClick={() => navigate('/schedules')}><CalendarClock data-icon="schedules" /></button> : null}</>;
}
