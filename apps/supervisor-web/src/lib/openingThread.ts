import { useSyncExternalStore } from 'react';
import { relayDeviceIdFromPath, threadIdFromPath } from './relayRoutes';
import { appPathname } from './webBase';

/**
 * Maximum time we hold the previous page before committing a slow thread route
 * into its loading skeleton state. Fast loads and cached threads still commit
 * with zero skeleton flash.
 */
export const THREAD_OPEN_COMMIT_BOUND_MS = 200;

export interface OpeningThreadState {
  key: string;
  path: string;
  /** False during the <=200ms pre-commit wait, true once the loading thread page has mounted. */
  committed: boolean;
}

let current: OpeningThreadState | null = null;
const listeners = new Set<() => void>();

function emit() {
  for (const listener of listeners) listener();
}

function normalizePath(pathOrHref: string) {
  return appPathname(pathOrHref).split(/[?#]/)[0] || '/';
}

/** Extract the canonical `<deviceId|local>:<threadId>` key for a thread route path. */
export function threadKeyFromPath(pathname: string): string | null {
  const threadId = threadIdFromPath(pathname);
  if (!threadId || threadId === 'new' || threadId === 'import') return null;
  const scope = relayDeviceIdFromPath(pathname) ?? 'local';
  return `${scope}:${threadId}`;
}

export function threadKeyFromHref(href: string): string | null {
  return threadKeyFromPath(normalizePath(href));
}

export function getOpeningThread(): OpeningThreadState | null {
  return current;
}

/**
 * Synchronously mark a thread as opening so the clicked tile/row/tab and the
 * shell progress bar update within one frame.
 */
export function beginOpeningThread(pathOrHref: string): OpeningThreadState | null {
  const path = normalizePath(pathOrHref);
  const key = threadKeyFromPath(path);
  if (!key) return null;
  if (current && current.key === key && current.path === path) return current;
  current = { key, path, committed: false };
  emit();
  return current;
}

/** Mark the active opening thread as having committed its route into the loading page. */
export function markOpeningThreadCommitted(key: string) {
  if (!current || current.key !== key || current.committed) return;
  current = { ...current, committed: true };
  emit();
}

/** Clear opening state when detail settles, errors, or navigation leaves the thread. */
export function finishOpeningThread(key?: string) {
  if (!current) return;
  if (key && current.key !== key) return;
  current = null;
  emit();
}

export function isOpeningThread(keyOrHref: string): boolean {
  if (!current) return false;
  if (current.key === keyOrHref) return true;
  const key = threadKeyFromHref(keyOrHref);
  return Boolean(key && current.key === key);
}

function subscribe(listener: () => void) {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

export function useOpeningThread(): OpeningThreadState | null {
  return useSyncExternalStore(subscribe, getOpeningThread, getOpeningThread);
}

export function useOpeningThreadKey(): string | null {
  return useOpeningThread()?.key ?? null;
}

export function resetOpeningThreadForTests() {
  current = null;
  emit();
}
