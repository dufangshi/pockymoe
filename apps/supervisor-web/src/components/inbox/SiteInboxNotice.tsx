import { useEffect, useId, useLayoutEffect, useMemo, useRef, useState } from 'react';
import { useLocation } from 'react-router-dom';
import { Mail, X } from 'lucide-react';
import { translate, useI18n } from '@pockymoe/thread-ui/i18n';
import { relayModeActive } from '../../lib/api';
import { popoverPosition } from '../../lib/popoverPosition';
import { SHARE_PENDING_PATH } from '../../lib/sharePending';
import { onTourRoute } from '../../lib/tourSandbox/tourDevice';
import { SiteInboxCard, SiteInboxPanel } from './SiteInboxPanel';
import { useInboxPanelOpen, useSiteInbox } from './useSiteInbox';
import './site-inbox.css';

const PHONE = '(max-width: 639px)';
const WIDTH = 340;

// Put off until the app is opened again; what arrives later still shows.
const later = new Set<string>();

/** The avatar on screen: a page may keep another one in a hidden drawer. */
function visibleAvatar() {
  return Array.from(document.querySelectorAll<HTMLElement>('[data-account-avatar]')).find((avatar) => {
    const box = avatar.getBoundingClientRect();
    return box.width > 0 && box.height > 0 && box.right > 0 && box.left < window.innerWidth
      && box.bottom > 0 && box.top < window.innerHeight;
  });
}

/**
 * Invitations and approvals that wait for me, beside the account avatar as
 * soon as the app opens or one arrives, with the same answers as in the inbox
 * (docs/ui-principles.md §1). It takes no focus and blocks nothing; × puts it
 * off until the app is opened again.
 */
export function SiteInboxNotice() {
  useI18n();
  const { data } = useSiteInbox(relayModeActive());
  const { pathname } = useLocation();
  const panelOpen = useInboxPanelOpen();
  const titleId = useId();
  const noticeRef = useRef<HTMLElement>(null);
  const avatarRef = useRef<HTMLElement | null>(null);
  const [allOpen, setAllOpen] = useState(false);
  const [, setClosed] = useState(0);
  const [shownId, setShownId] = useState<string | null>(null);
  const [phone, setPhone] = useState(() => window.matchMedia?.(PHONE).matches ?? false);
  // Not shown before the avatar's place is known, so it never jumps there.
  const [position, setPosition] = useState<{ left: number; top?: number; bottom?: number } | null>(null);

  const waiting = useMemo(() => (data?.items ?? []).filter((item) => item.actionable), [data]);
  const fresh = waiting.filter((item) => !later.has(item.id));
  const kept = data?.items.find((item) => item.id === shownId);
  // An invitation I accepted here stays, with where to open it, until I leave
  // or close it; anything else answered gives way to the next one.
  const accepted = kept && !kept.actionable && kept.status !== 'declined' && !later.has(kept.id) ? kept : undefined;
  const item = accepted ?? (kept?.actionable && !later.has(kept.id) ? kept : fresh[0]);
  const others = waiting.filter((entry) => entry.id !== item?.id).length;
  // The invitation's own page asks the same question already.
  const visible = Boolean(item) && !panelOpen && !allOpen && pathname !== SHARE_PENDING_PATH && !onTourRoute();

  useEffect(() => { if (item && item.id !== shownId) setShownId(item.id); }, [item, shownId]);
  // Leaving the page ends the "accepted" note.
  useEffect(() => { setShownId(null); }, [pathname]);
  useEffect(() => {
    const media = window.matchMedia?.(PHONE);
    if (!media) return;
    const update = () => setPhone(media.matches);
    update();
    media.addEventListener('change', update);
    return () => media.removeEventListener('change', update);
  }, []);

  useLayoutEffect(() => {
    if (!visible || phone) return;
    function place() {
      const avatar = visibleAvatar();
      avatarRef.current = avatar ?? null;
      if (!avatar) return false;
      const box = avatar.getBoundingClientRect();
      const view = { width: window.innerWidth, height: window.innerHeight };
      if (avatar.dataset.accountRail !== undefined) {
        setPosition({ left: box.right + 10, bottom: Math.max(12, view.height - box.bottom) });
      } else {
        const next = popoverPosition(box, { width: WIDTH, height: noticeRef.current?.offsetHeight ?? 160 }, view, 12, 8, 'end');
        setPosition({ left: next.left, top: next.top });
      }
      return true;
    }
    // The avatar appears once the session is read, a moment after the page.
    let timer = 0;
    let tries = 0;
    const settle = () => {
      if (place()) return;
      if ((tries += 1) < 20) timer = window.setTimeout(settle, 250);
      // A page without an avatar: the corner it would be in.
      else setPosition((current) => current ?? { left: 12, bottom: 12 });
    };
    settle();
    window.addEventListener('resize', place);
    return () => { window.clearTimeout(timer); window.removeEventListener('resize', place); };
  }, [visible, phone, pathname, item?.id]);

  function close() {
    // Closing the "accepted" note leaves the other invitations; × on one that
    // waits puts them all off.
    if (accepted) later.add(accepted.id);
    else for (const entry of waiting) later.add(entry.id);
    setShownId(null);
    setClosed((count) => count + 1);
  }

  return (
    <>
      {visible && item ? (
        <section
          ref={noticeRef}
          className={`site-inbox-notice ${phone ? 'is-phone' : ''}`.trim()}
          style={phone ? undefined : position ?? { visibility: 'hidden' }}
          role="region"
          aria-labelledby={titleId}
          aria-live="polite"
          data-testid="site-inbox-notice"
          onKeyDown={(event) => { if (event.key === 'Escape') { event.stopPropagation(); close(); } }}
        >
          <header className="site-inbox-notice-head">
            <Mail size={14} aria-hidden="true" />
            <h2 id={titleId}>{translate('inbox.title')}</h2>
            <button
              type="button"
              className="site-inbox-icon-btn"
              aria-label={translate(accepted ? 'inbox.closeNotice' : 'inbox.later')}
              title={translate(accepted ? 'inbox.closeNotice' : 'inbox.later')}
              onClick={close}
            >
              <X size={16} aria-hidden="true" />
            </button>
          </header>
          <SiteInboxCard key={item.id} item={item} onClosePanel={close} />
          {others > 0 ? (
            <button type="button" className="site-inbox-notice-more" onClick={() => { avatarRef.current = visibleAvatar() ?? null; setAllOpen(true); }}>
              {translate('inbox.moreWaiting', { count: others })}
            </button>
          ) : null}
        </section>
      ) : null}
      <SiteInboxPanel
        open={allOpen}
        anchorRef={avatarRef}
        align="start"
        onClose={(restoreFocus = true) => {
          setAllOpen(false);
          if (restoreFocus) avatarRef.current?.focus({ preventScroll: true });
        }}
      />
    </>
  );
}

/** For unit tests. */
export function resetInboxNotice() {
  later.clear();
}
