import { useEffect, useRef, useState, useSyncExternalStore } from 'react';
import { useLocation } from 'react-router-dom';
import { Mail } from 'lucide-react';
import { translate, useI18n } from '@pockymoe/thread-ui/i18n';
import { relayModeActive } from '../../lib/api';
import { useSiteInbox } from './useSiteInbox';
import { SiteInboxPanel } from './SiteInboxPanel';
import './site-inbox.css';

// Permanent triggers on screen. A page that shows one (the Devices header)
// already shows the count, so the dynamic chip in the topbar steps aside.
let permanentMounted = 0;
const permanentListeners = new Set<() => void>();
function setPermanentMounted(delta: number) {
  permanentMounted += delta;
  for (const listener of permanentListeners) listener();
}
function subscribePermanent(listener: () => void) {
  permanentListeners.add(listener);
  return () => permanentListeners.delete(listener);
}

export interface SiteInboxTriggerProps {
  /**
   * `dynamic`: renders nothing (`null`) when `unreadCount === 0` (and closed),
   * keeping active work surfaces completely uncluttered until something needs attention.
   * `permanent`: always visible so users can inspect inbox history anytime.
   */
  mode: 'dynamic' | 'permanent';
  className?: string;
  align?: 'start' | 'end';
}

export function SiteInboxTrigger({
  mode,
  className = '',
  align = 'end',
}: SiteInboxTriggerProps) {
  useI18n();
  const enabled = relayModeActive();
  const { data } = useSiteInbox(enabled);
  const [open, setOpen] = useState(false);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const location = useLocation();

  const permanentOnScreen = useSyncExternalStore(subscribePermanent, () => permanentMounted > 0, () => false);

  useEffect(() => {
    setOpen(false);
  }, [location.pathname]);

  useEffect(() => {
    if (mode !== 'permanent' || !enabled) return;
    setPermanentMounted(1);
    return () => setPermanentMounted(-1);
  }, [mode, enabled]);

  if (!enabled) {
    return null;
  }

  const unreadCount = data?.unreadCount ?? 0;

  if (mode === 'dynamic' && (unreadCount === 0 || permanentOnScreen) && !open) {
    return null;
  }

  function closePanel(restoreFocus = true) {
    setOpen(false);
    if (restoreFocus) {
      triggerRef.current?.focus({ preventScroll: true });
    }
  }

  const label =
    unreadCount > 0
      ? translate('inbox.openWithUnread', { count: unreadCount })
      : translate('inbox.open');

  return (
    <>
      {mode === 'dynamic' ? (
        <button
          ref={triggerRef}
          type="button"
          className={`site-inbox-chip ${className}`.trim()}
          aria-haspopup="dialog"
          aria-expanded={open}
          aria-label={
            unreadCount > 0
              ? translate('inbox.chipLabel', { count: unreadCount })
              : translate('inbox.open')
          }
          title={label}
          data-testid="site-inbox-dynamic-trigger"
          onClick={() => setOpen((current) => !current)}
        >
          <Mail size={13} aria-hidden="true" />
          {unreadCount > 0 ? (
            <span className="site-inbox-chip-count">{unreadCount}</span>
          ) : null}
        </button>
      ) : (
        <button
          ref={triggerRef}
          type="button"
          className={`site-inbox-trigger ${className}`.trim()}
          aria-haspopup="dialog"
          aria-expanded={open}
          aria-label={label}
          title={label}
          data-testid="site-inbox-permanent-trigger"
          onClick={() => setOpen((current) => !current)}
        >
          <Mail size={14} aria-hidden="true" />
          <span>{translate('inbox.title')}</span>
          {unreadCount > 0 ? (
            <span className="site-inbox-badge">{unreadCount}</span>
          ) : null}
        </button>
      )}
      <SiteInboxPanel
        open={open}
        anchorRef={triggerRef}
        align={align}
        onClose={closePanel}
      />
    </>
  );
}
