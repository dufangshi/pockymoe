import { useCallback, useEffect, useSyncExternalStore } from 'react';
import type { SiteInboxResponseDto } from '@pockymoe/shared';
import { ApiError, fetchSiteInbox, relayModeActive } from '../../lib/api';
import { SHARING_CHANGED_EVENT } from '../../lib/sharePending';
import { ORGS_CHANGED } from '../../lib/orgApi';
import { PROJECTS_CHANGED } from '../../lib/projectApi';
import { SANDBOXES_CHANGED } from '../../lib/sandboxApi';

export const SITE_INBOX_CHANGED = 'pockymoe-site-inbox-changed';

export function announceSiteInboxChanged() {
  if (typeof window !== 'undefined') {
    window.dispatchEvent(new Event(SITE_INBOX_CHANGED));
  }
}

interface SiteInboxSnapshot {
  data: SiteInboxResponseDto | null;
  loading: boolean;
  error: string | null;
}

const POLL_INTERVAL_MS = 30_000;
const STALE_MS = 5_000;

let snapshot: SiteInboxSnapshot = { data: null, loading: false, error: null };
let loadedAt = 0;
let inflight: Promise<SiteInboxResponseDto | null> | null = null;
let pollTimer: number | null = null;
const listeners = new Set<() => void>();

function publish(next: SiteInboxSnapshot) {
  snapshot = next;
  for (const listener of listeners) {
    listener();
  }
}

function errorMessage(caught: unknown): string {
  if (caught instanceof ApiError) {
    return caught.payload.message || caught.message;
  }
  if (caught instanceof Error && caught.message) {
    return caught.message;
  }
  return 'Could not load inbox.';
}

export function refreshSiteInbox(force = false): Promise<SiteInboxResponseDto | null> {
  if (!relayModeActive() || typeof fetchSiteInbox !== 'function') {
    return Promise.resolve(null);
  }
  if (inflight && !force) {
    return inflight;
  }
  if (!force && snapshot.data && Date.now() - loadedAt < STALE_MS) {
    return Promise.resolve(snapshot.data);
  }
  publish({ ...snapshot, loading: true, error: null });
  const run = fetchSiteInbox()
    .then((next) => {
      loadedAt = Date.now();
      publish({ data: next, loading: false, error: null });
      return next;
    })
    .catch((caught: unknown) => {
      // Unauthenticated or older relay without /relay/inbox: keep quiet without a noisy badge.
      if (caught instanceof ApiError && (caught.statusCode === 401 || caught.statusCode === 404)) {
        loadedAt = Date.now();
        publish({ data: null, loading: false, error: null });
        return null;
      }
      publish({ ...snapshot, loading: false, error: errorMessage(caught) });
      return snapshot.data;
    })
    .finally(() => {
      if (inflight === run) {
        inflight = null;
      }
    });
  inflight = run;
  return run;
}

const handleChanged = () => {
  void refreshSiteInbox(true);
};

const handleFocus = () => {
  void refreshSiteInbox(false);
};

const handleVisibility = () => {
  if (typeof document !== 'undefined' && document.visibilityState === 'visible') {
    void refreshSiteInbox(false);
  }
};

function attachGlobalListeners() {
  if (typeof window === 'undefined') return;
  window.addEventListener(SITE_INBOX_CHANGED, handleChanged);
  window.addEventListener(SHARING_CHANGED_EVENT, handleChanged);
  window.addEventListener(ORGS_CHANGED, handleChanged);
  window.addEventListener(PROJECTS_CHANGED, handleChanged);
  window.addEventListener(SANDBOXES_CHANGED, handleChanged);
  window.addEventListener('remote-codex-account-updated', handleChanged);
  window.addEventListener('focus', handleFocus);
  document.addEventListener('visibilitychange', handleVisibility);
  if (pollTimer === null) {
    pollTimer = window.setInterval(() => {
      if (document.visibilityState === 'visible' && relayModeActive()) {
        void refreshSiteInbox(false);
      }
    }, POLL_INTERVAL_MS);
  }
}

function detachGlobalListeners() {
  if (typeof window === 'undefined') return;
  window.removeEventListener(SITE_INBOX_CHANGED, handleChanged);
  window.removeEventListener(SHARING_CHANGED_EVENT, handleChanged);
  window.removeEventListener(ORGS_CHANGED, handleChanged);
  window.removeEventListener(PROJECTS_CHANGED, handleChanged);
  window.removeEventListener(SANDBOXES_CHANGED, handleChanged);
  window.removeEventListener('remote-codex-account-updated', handleChanged);
  window.removeEventListener('focus', handleFocus);
  document.removeEventListener('visibilitychange', handleVisibility);
  if (pollTimer !== null) {
    window.clearInterval(pollTimer);
    pollTimer = null;
  }
}

function subscribe(listener: () => void) {
  listeners.add(listener);
  if (listeners.size === 1) {
    attachGlobalListeners();
  }
  return () => {
    listeners.delete(listener);
    if (listeners.size === 0) {
      detachGlobalListeners();
    }
  };
}

export function useSiteInbox(enabled = true) {
  const current = useSyncExternalStore(subscribe, () => snapshot, () => snapshot);

  useEffect(() => {
    if (enabled && relayModeActive()) {
      void refreshSiteInbox(false);
    }
  }, [enabled]);

  const reload = useCallback(() => {
    void refreshSiteInbox(true);
  }, []);

  return {
    data: enabled && relayModeActive() ? current.data : null,
    loading: enabled && relayModeActive() ? current.loading : false,
    error: enabled && relayModeActive() ? current.error : null,
    reload,
  };
}

// Open inbox panels: the notice beside the avatar steps aside for them.
let panelsOpen = 0;
const panelListeners = new Set<() => void>();
export function trackInboxPanel() {
  panelsOpen += 1;
  for (const listener of panelListeners) listener();
  return () => {
    panelsOpen -= 1;
    for (const listener of panelListeners) listener();
  };
}
export function useInboxPanelOpen() {
  return useSyncExternalStore(
    (listener) => {
      panelListeners.add(listener);
      return () => panelListeners.delete(listener);
    },
    () => panelsOpen > 0,
    () => false,
  );
}

/** For unit tests. */
export function resetSiteInboxStore() {
  snapshot = { data: null, loading: false, error: null };
  loadedAt = 0;
  inflight = null;
  if (listeners.size === 0) {
    detachGlobalListeners();
  }
}
