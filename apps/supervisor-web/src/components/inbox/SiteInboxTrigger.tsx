import { useEffect, useRef, useState } from 'react';
import { useLocation } from 'react-router-dom';
import { Mail } from 'lucide-react';
import { translate, useI18n } from '@pockymoe/thread-ui/i18n';
import { relayModeActive } from '../../lib/api';
import { useSiteInbox } from './useSiteInbox';
import { SiteInboxPanel } from './SiteInboxPanel';
import './site-inbox.css';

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

  useEffect(() => {
    setOpen(false);
  }, [location.pathname]);

  if (!enabled) {
    return null;
  }

  const unreadCount = data?.unreadCount ?? 0;

  if (mode === 'dynamic' && unreadCount === 0 && !open) {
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
