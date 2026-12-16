import type { RelaySessionDto } from '@pockymoe/shared';
import { currentSessionActor, sessionRevision } from './sessionActor';

const lastExpiry = 'pockymoe-session-expiry';
const day = 86_400_000;
let due = Infinity;
let revision = -1;
let owner = '';

function remember(expiry?: number) {
  try {
    if (expiry) localStorage.setItem(lastExpiry, String(expiry));
    else localStorage.removeItem(lastExpiry);
  } catch {}
}

export function clearSessionLifetime() {
  due = Infinity;
  remember();
}

export function signInReason() {
  try {
    const expiry = Number(localStorage.getItem(lastExpiry));
    if (expiry > 0) return Date.now() >= expiry ? 'auth.sessionExpired' : 'auth.sessionUnavailable';
  } catch {}
  return null;
}

export function trackSession(session: RelaySessionDto) {
  revision = sessionRevision();
  owner = `relay:${session.user?.id}`;
  due = session.authenticated && session.user ? session.renewAfter ?? Infinity : Infinity;
  if (session.authenticated) remember(session.sessionExpiresAt);
}

export function watchSessionActivity(renew: () => Promise<{ sessionExpiresAt?: number }>) {
  const active = () => {
    if (document.hidden || Date.now() < due || revision !== sessionRevision() || owner !== currentSessionActor()) return;
    const started = revision;
    due = Date.now() + 60_000;
    void renew().then(({ sessionExpiresAt }) => {
      if (started !== sessionRevision()) return;
      if (sessionExpiresAt) remember(sessionExpiresAt);
      due = sessionExpiresAt ? sessionExpiresAt - 7 * day : Date.now() + day;
    }).catch(() => {});
  };
  const events = ['visibilitychange', 'keydown', 'pointerdown', 'wheel'];
  for (const event of events) document.addEventListener(event, active, { passive: true });
  window.addEventListener('online', active);
  active();
  return () => {
    for (const event of events) document.removeEventListener(event, active);
    window.removeEventListener('online', active);
  };
}
