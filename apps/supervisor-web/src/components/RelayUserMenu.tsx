import { ClientVersion } from '../desktop/ClientVersion';
import { devicesHref } from '../lib/devicesRoute';
import { useAccountShareAttention } from './sharedAccess/useAccountShareAttention';
import { translate, useI18n } from '@pockymoe/thread-ui/i18n';
import { ErrorMark, useMenuKeyboard } from '@pockymoe/thread-ui';
import { Building2, CalendarClock, CircleHelp, LogOut, Mail, Settings, UserRound, MonitorSmartphone } from 'lucide-react';
import { orgAttention, useOrgList } from '../pages/orgs/useOrgs';
import { SiteInboxPanel } from './inbox/SiteInboxPanel';
import { useSiteInbox } from './inbox/useSiteInbox';
import {
  useEffect,
  useId,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from 'react';
import { createPortal } from 'react-dom';
import { Link, useLocation, useNavigate } from 'react-router-dom';

import { useAppShellNav } from './AppShellNavContext';
import { useTour } from './onboarding/TourProvider';
import type { RelaySessionDto } from '@pockymoe/shared';
import { popoverPosition } from '../lib/popoverPosition';
import {
  ApiError,
  fetchRelaySession,
  relayLogout,
  relayModeActive,
} from '../lib/api';

function initials(username: string | null | undefined) {
  const normalized = username?.trim() ?? '';
  if (!normalized) {
    return '??';
  }
  return Array.from(normalized).slice(0, 2).join('').toUpperCase();
}

function menuErrorMessage(caught: unknown) {
  return caught instanceof ApiError
    ? caught.payload.message
    : caught instanceof Error
      ? caught.message
      : translate("auth.unableToLogOutTryAgain");
}

export function RelayUserMenu({
  className = '',
  menuAlign = 'left',
  rail = false,
  onSettings,
}: {
  className?: string;
  rail?: boolean;
  onSettings?: (() => void) | undefined;
  menuAlign?: 'left' | 'right';
}) {
  useI18n();
  const shellNav = useAppShellNav();
  const { attention } = useAccountShareAttention();
  // Organizations appear only for accounts in one or invited to one, and only
  // here, not on the rail: most accounts are in no org (ui-principles §1 exception).
  const { data: orgList, reload: reloadOrgs } = useOrgList();
  const showOrgs = Boolean(orgList && (orgList.orgs.length || orgList.invitations.length));
  const orgsWaiting = orgAttention(orgList);
  const { data: inboxData, reload: reloadInbox } = useSiteInbox(relayModeActive());
  const inboxUnread = inboxData?.unreadCount ?? 0;
  const [inboxOpen, setInboxOpen] = useState(false);
  const tour = useTour();
  const navigate = useNavigate();
  const location = useLocation();
  const menuId = useId();
  const triggerRef = useRef<HTMLButtonElement>(null);
  const openingAnchor = useRef<DOMRect | undefined>(undefined);
  const menuRef = useRef<HTMLDivElement>(null);
  const initialFocusRef = useRef<'first' | 'last'>('first');
  const [session, setSession] = useState<RelaySessionDto | null>(null);
  const [open, setOpen] = useState(false);
  const [position, setPosition] = useState({ left: 8, top: 8, maxWidth: 256, maxHeight: 600 });
  const [loggingOut, setLoggingOut] = useState(false);
  const [logoutError, setLogoutError] = useState<string | null>(null);

  useEffect(() => {
    if (!relayModeActive()) {
      return;
    }
    let cancelled = false;
    const refresh = () => { fetchRelaySession()
      .then((nextSession) => {
        if (!cancelled) {
          setSession(nextSession.authenticated ? nextSession : null);
        }
      })
      .catch(() => {
        if (!cancelled) {
          setSession(null);
        }
      }); };
    refresh();
    window.addEventListener('remote-codex-account-updated', refresh);
    return () => {
      cancelled = true;
      window.removeEventListener('remote-codex-account-updated', refresh);
    };
  }, [location.pathname]);

  useEffect(() => {
    setOpen(false);
    setInboxOpen(false);
    setLogoutError(null);
  }, [location.pathname]);

  useLayoutEffect(() => {
    if (!open) return;
    function placeMenu() {
      // A phone sheet closes when this portal menu opens; retain its last anchor.
      const anchor = triggerRef.current?.closest('.matter-phone-sheet[aria-hidden="true"]')
        ? openingAnchor.current : triggerRef.current?.getBoundingClientRect();
      const menu = menuRef.current;
      const viewport = window.visualViewport;
      const view = {
        width: viewport?.width ?? window.innerWidth,
        height: viewport?.height ?? window.innerHeight,
        left: viewport?.offsetLeft ?? 0,
        top: viewport?.offsetTop ?? 0,
      };
      if (!anchor || !menu
        || anchor.bottom <= view.top || anchor.top >= view.top + view.height
        || anchor.right <= view.left || anchor.left >= view.left + view.width) {
        setOpen(false);
        return;
      }
      // Browser chrome can resize/offset the visual viewport without moving the
      // document. Share the same viewport coordinates as other anchored panels.
      const nextPosition = popoverPosition(anchor, {
        width: 256,
        height: menu.scrollHeight + menu.offsetHeight - menu.clientHeight,
      }, view, 8, 8, (window.matchMedia('(max-width: 639px)').matches && rail) || menuAlign === 'right' ? 'end' : 'start');
      // Desktop rail avatars live at the bottom-left and keep their upward
      // menu. Phone anchors can be in the top bar or the bottom dock, so use
      // the available side of the actual anchor instead of assuming rail
      // always means "above".
      if (rail && !window.matchMedia('(max-width: 639px)').matches) {
        const available = Math.max(0, anchor.top - view.top - 16);
        nextPosition.maxHeight = available;
        nextPosition.top = Math.max(view.top + 8, anchor.top - 8 - Math.min(menu.scrollHeight + menu.offsetHeight - menu.clientHeight, available));
      }
      setPosition(nextPosition);
    }
    const scroll = (event: Event) => {
      if (!menuRef.current?.contains(event.target as Node)) placeMenu();
    };
    placeMenu();
    window.addEventListener('resize', placeMenu);
    window.addEventListener('scroll', scroll, true);
    window.visualViewport?.addEventListener('resize', placeMenu);
    window.visualViewport?.addEventListener('scroll', placeMenu);
    const observer = typeof ResizeObserver === 'undefined' ? undefined : new ResizeObserver(placeMenu);
    if (menuRef.current) observer?.observe(menuRef.current);
    return () => {
      window.removeEventListener('resize', placeMenu);
      window.removeEventListener('scroll', scroll, true);
      window.visualViewport?.removeEventListener('resize', placeMenu);
      window.visualViewport?.removeEventListener('scroll', placeMenu);
      observer?.disconnect();
    };
  }, [open, menuAlign, rail]);

  function closeMenu(restoreFocus = true) {
    setOpen(false);
    if (restoreFocus) {
      const trigger = triggerRef.current;
      const target = trigger?.closest('[inert]') ? trigger.closest('.matter-workbench')?.querySelector<HTMLElement>('.matter-phone-more') : trigger;
      target?.focus({ preventScroll: true });
    }
  }

  useMenuKeyboard(menuRef, open, closeMenu, undefined, true);

  useEffect(() => {
    if (!open) {
      return;
    }

    const last = initialFocusRef.current === 'last';
    if (last) menuItems(menuRef.current).at(-1)?.focus();
    // Closing the replaced sheet restores its focus during effect cleanup.
    const focusFrame = requestAnimationFrame(() => {
      const items = menuItems(menuRef.current);
      (last ? items.at(-1) : items[0])?.focus({ preventScroll: true });
    });
    initialFocusRef.current = 'first';

    function handlePointerDown(event: PointerEvent) {
      // The bubble of the log-out failure mark belongs to the menu.
      if (event.target instanceof Node
        && !triggerRef.current?.contains(event.target)
        && !menuRef.current?.contains(event.target)
        && !(event.target instanceof Element && event.target.closest('.error-mark-bubble'))) {
        setOpen(false);
      }
    }

    document.addEventListener('pointerdown', handlePointerDown);
    return () => {
      cancelAnimationFrame(focusFrame);
      document.removeEventListener('pointerdown', handlePointerDown);
    };
  }, [open]);

  const user = session?.user ?? null;
  const label = useMemo(() => initials(user?.username), [user?.username]);

  if (!relayModeActive() || !user) {
    return null;
  }

  async function logout() {
    if (loggingOut) {
      return;
    }
    setLoggingOut(true);
    setLogoutError(null);
    try {
      await relayLogout();
      setSession(null);
      navigate('/relay-portal');
    } catch (caught) {
      setLogoutError(menuErrorMessage(caught));
      setLoggingOut(false);
    }
  }

  return (
    <div
      className={`inline-flex shrink-0 ${className}`.trim()}
    >
      <button
        aria-controls={open ? menuId : undefined}
        aria-expanded={open}
        aria-haspopup="menu"
        aria-label={[translate("auth.relayAccountMenuFor", { value1: user.username }), inboxUnread ? translate('inbox.openWithUnread', { count: inboxUnread }) : null, attention.size ? `${translate("sharing.tabSharing")}: ${translate("sharing.toReview", { count: attention.size })}` : null, orgsWaiting ? `${translate('orgs.title')}: ${translate('orgs.waitingCount', { count: orgsWaiting })}` : null].filter(Boolean).join(" · ")}
        data-account-rail={rail || undefined}
        className={`${rail ? "relay-rail-avatar" : ""} relative inline-flex h-11 w-11 items-center justify-center rounded-full border border-[var(--theme-border)] bg-[var(--theme-surface-strong)] text-sm font-semibold text-[var(--theme-fg)] transition hover:bg-[var(--theme-hover)] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--theme-accent-ring)]`}
        onClick={() => {
          initialFocusRef.current = 'first';
          setLogoutError(null);
          openingAnchor.current = triggerRef.current?.getBoundingClientRect();
          if (!open) {
            reloadOrgs();
            reloadInbox();
          }
          setOpen((current) => !current);
        }}
        onKeyDown={(event) => {
          if (event.key !== 'ArrowDown' && event.key !== 'ArrowUp') {
            return;
          }
          event.preventDefault();
          initialFocusRef.current = event.key === 'ArrowUp' ? 'last' : 'first';
          openingAnchor.current = triggerRef.current?.getBoundingClientRect();
          setOpen(true);
        }}
        ref={triggerRef}
        type="button"
      >
        <span className={rail ? "relay-rail-avatar-image" : "contents"}>{user.avatarUrl ? <img src={user.avatarUrl} alt="" className="h-full w-full rounded-full object-cover" /> : label}</span>
        {attention.size || orgsWaiting || inboxUnread ? <span className="relay-account-attention" aria-hidden="true" /> : null}
      </button>
      {/* Keep the whole menu's hit area outside the fixed, backdrop-filtered topbar. */}
      {open ? createPortal(
        <div
          className="fixed z-[100] w-64 max-w-[calc(100vw-1rem)] overflow-y-auto rounded-lg border border-[var(--theme-border)] bg-[var(--theme-panel)] p-1 shadow-[var(--theme-shadow)]"
          style={position}
          id={menuId}
          ref={menuRef}
          role="menu"
        >
          <div className="border-b border-[var(--theme-border)] px-3 py-2" role="presentation">
            <p className="truncate text-sm font-medium text-[var(--theme-fg)]">
              {user.username}
            </p>
            <p className="truncate text-xs text-[var(--theme-fg-muted)]">{user.email}</p>
            <ClientVersion />
          </div>
          <Link
            className="flex h-11 items-center gap-2 rounded-md px-3 text-sm text-[var(--theme-fg)] transition hover:bg-[var(--theme-hover)] focus-visible:outline-none focus-visible:bg-[var(--theme-hover)] focus-visible:ring-2 focus-visible:ring-[var(--theme-accent-ring)]"
            onClick={() => closeMenu()}
            role="menuitem"
            to="/relay-account"
          >
            <UserRound aria-hidden="true" className="h-4 w-4" />
            {translate("auth.accountSettings")}</Link>

          {(onSettings || shellNav) && <button type="button" role="menuitem"
            className="flex h-11 w-full items-center gap-2 rounded-md px-3 text-left text-sm text-[var(--theme-fg)] hover:bg-[var(--theme-hover)] focus-visible:bg-[var(--theme-hover)]"
            onClick={() => { closeMenu(); (onSettings ?? shellNav?.openSettings)?.(); }}>
            <Settings aria-hidden="true" className="h-4 w-4" />{translate('files.settings')}
          </button>}
          <button type="button" role="menuitem"
            className="flex h-11 w-full items-center gap-2 rounded-md px-3 text-left text-sm text-[var(--theme-fg)] hover:bg-[var(--theme-hover)] focus-visible:bg-[var(--theme-hover)]"
            onClick={() => { closeMenu(false); setInboxOpen(true); }}>
            <Mail aria-hidden="true" className="h-4 w-4" />{translate('inbox.title')}{inboxUnread ? <span className="ml-auto devices-page-tab-review" aria-label={translate('inbox.openWithUnread', { count: inboxUnread })}>{inboxUnread}</span> : null}
          </button>
          <Link to={devicesHref()} role="menuitem" onClick={() => closeMenu()}
            className="flex h-11 items-center gap-2 rounded-md px-3 text-sm text-[var(--theme-fg)] hover:bg-[var(--theme-hover)] focus-visible:bg-[var(--theme-hover)]">
            <MonitorSmartphone aria-hidden="true" className="h-4 w-4" />{translate('files.deviceManagement')}{attention.size ? <span className="ml-auto devices-page-tab-review">{attention.size}</span> : null}
          </Link>
          {showOrgs ? <Link to="/desktop/orgs" role="menuitem" onClick={() => closeMenu()}
            className="flex h-11 items-center gap-2 rounded-md px-3 text-sm text-[var(--theme-fg)] hover:bg-[var(--theme-hover)] focus-visible:bg-[var(--theme-hover)]">
            <Building2 aria-hidden="true" className="h-4 w-4" />{translate('orgs.title')}{orgsWaiting ? <span className="ml-auto devices-page-tab-review" aria-label={translate('orgs.waitingCount', { count: orgsWaiting })}>{orgsWaiting}</span> : null}
          </Link> : null}
          <Link to="/schedules" role="menuitem" onClick={() => closeMenu()}
            className="flex h-11 items-center gap-2 rounded-md px-3 text-sm text-[var(--theme-fg)] hover:bg-[var(--theme-hover)] focus-visible:bg-[var(--theme-hover)]">
            <CalendarClock aria-hidden="true" className="h-4 w-4" />{translate('schedules.title')}
          </Link>
          {tour && <button type="button" role="menuitem"
            className="flex h-11 w-full items-center gap-2 rounded-md px-3 text-left text-sm text-[var(--theme-fg)] hover:bg-[var(--theme-hover)] focus-visible:bg-[var(--theme-hover)]"
            onClick={() => { closeMenu(); tour.openHub(); }}>
            <CircleHelp aria-hidden="true" className="h-4 w-4" />{translate('tour.entry')}
          </button>}

          <div className="mt-1 flex items-center gap-1 border-t border-[var(--theme-border)] pt-1" role="none">
            <button
              aria-busy={loggingOut}
              aria-disabled={loggingOut}
              className="flex h-11 min-w-0 flex-1 items-center gap-2 rounded-md px-3 text-left text-sm text-[var(--status-danger-fg)] transition hover:bg-[var(--status-danger-bg)] focus-visible:outline-none focus-visible:bg-[var(--status-danger-bg)] focus-visible:ring-2 focus-visible:ring-[var(--theme-accent-ring)] aria-disabled:cursor-wait aria-disabled:opacity-60"
              onClick={() => void logout()}
              role="menuitem"
              type="button"
            >
              <LogOut aria-hidden="true" className="h-4 w-4" />
              {loggingOut ? translate("auth.loggingOut") : translate("auth.logOut")}
            </button>
            {logoutError ? <ErrorMark className="mr-2" message={logoutError} /> : null}
          </div>
        </div>, document.body,
      ) : null}
      <SiteInboxPanel
        open={inboxOpen}
        anchorRef={triggerRef}
        align={rail || menuAlign === 'left' ? 'start' : 'end'}
        onClose={(restoreFocus = true) => {
          setInboxOpen(false);
          if (restoreFocus) {
            triggerRef.current?.focus({ preventScroll: true });
          }
        }}
      />
    </div>
  );
}

function menuItems(menu: HTMLDivElement | null) {
  return Array.from(
    menu?.querySelectorAll<HTMLElement>('[role="menuitem"]:not(:disabled)') ?? [],
  );
}
