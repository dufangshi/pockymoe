import type { ThreadDetailDto, ThreadDto, RelayEffectiveAccessDto } from '@pockymoe/shared';
import {
  clearThreadReadingState,
  setPinnedThreadReadingKeys,
} from '@pockymoe/thread-ui';
import { currentSessionActor, sessionRevision, subscribeSessionActor } from '../lib/sessionActor';
const MAX_UNPINNED_THREAD_DETAILS = 20;
const MAX_TOTAL_THREAD_DETAILS = 48;
const READING_STATE_ACTOR_KEY = 'pockymoe.threadReadingState.actor';
function cacheMap<T>(revision: number) {
  const map = new Map<string, T>();
  const set = map.set.bind(map);
  map.set = (key, value) => { if (revision === sessionRevision()) set(key, value); return map; };
  return map;
}
function createCaches() {
  const revision = sessionRevision();
  return {
    isCurrent: () => revision === sessionRevision(),
    recentThreadDetails: cacheMap<ThreadDetailDto>(revision),
    pendingThreadDetails: cacheMap<Promise<ThreadDetailDto>>(revision),
    navigationPreparedKeys: new Set<string>(),
    /** One-shot keys fetched fresh during bounded route commit (not prior-visit cache). */
    freshlyPreparedKeys: new Set<string>(),
    recentPrepareErrors: cacheMap<{ error: unknown; at: number }>(revision),
    recentRelayAccess: cacheMap<RelayEffectiveAccessDto>(revision),
    pendingRelayAccess: cacheMap<Promise<RelayEffectiveAccessDto>>(revision),
    lastThreadLists: cacheMap<ThreadDto[]>(revision),
  };
}
let caches = createCaches();
let observedReadingStateActor: string | null | undefined = currentSessionActor();
const pinnedThreadKeys = new Set<string>();
function readStoredReadingStateActor(): string | null {
  try {
    return typeof window !== 'undefined' ? window.sessionStorage.getItem(READING_STATE_ACTOR_KEY) : null;
  } catch {
    return null;
  }
}
function writeStoredReadingStateActor(actor: string | null) {
  try {
    if (typeof window === 'undefined') return;
    if (actor === null) window.sessionStorage.removeItem(READING_STATE_ACTOR_KEY);
    else window.sessionStorage.setItem(READING_STATE_ACTOR_KEY, actor);
  } catch {
    // Ignore unavailable storage.
  }
}
function reconcileReadingStateActor() {
  const nextActor = currentSessionActor();
  const prevActor = observedReadingStateActor;
  observedReadingStateActor = nextActor;
  const storedActor = readStoredReadingStateActor();
  const signedOut = nextActor === null;
  const switchedInMemory = prevActor !== undefined && prevActor !== nextActor;
  const switchedAcrossReload =
    typeof nextActor === 'string' && storedActor !== null && storedActor !== nextActor;
  if (signedOut || switchedInMemory || switchedAcrossReload) {
    pinnedThreadKeys.clear();
    clearThreadReadingState();
  }
  if (nextActor !== undefined) {
    writeStoredReadingStateActor(nextActor);
  }
}
function pruneRecentThreadDetails(cache: ReturnType<typeof createCaches>) {
  let unpinnedCount = 0;
  for (const key of cache.recentThreadDetails.keys()) {
    if (!pinnedThreadKeys.has(key)) unpinnedCount += 1;
  }
  if (unpinnedCount > MAX_UNPINNED_THREAD_DETAILS) {
    for (const key of [...cache.recentThreadDetails.keys()]) {
      if (unpinnedCount <= MAX_UNPINNED_THREAD_DETAILS) break;
      if (pinnedThreadKeys.has(key)) continue;
      cache.recentThreadDetails.delete(key);
      unpinnedCount -= 1;
    }
  }
  while (cache.recentThreadDetails.size > MAX_TOTAL_THREAD_DETAILS) {
    cache.recentThreadDetails.delete(cache.recentThreadDetails.keys().next().value!);
  }
}
function invalidateIfChanged() {
  if (caches.isCurrent()) return;
  caches.recentThreadDetails.clear(); caches.pendingThreadDetails.clear();
  caches.navigationPreparedKeys.clear(); caches.freshlyPreparedKeys.clear(); caches.recentPrepareErrors.clear();
  caches.recentRelayAccess.clear(); caches.pendingRelayAccess.clear(); caches.lastThreadLists.clear();
  reconcileReadingStateActor();
  caches = createCaches();
}
subscribeSessionActor(invalidateIfChanged);
// Do not rely on subscriber ordering if a route starts rendering synchronously.
export const getThreadCaches = () => { invalidateIfChanged(); return caches; };
export function setPinnedThreadCacheKeys(keys: Iterable<string>) {
  invalidateIfChanged();
  pinnedThreadKeys.clear();
  for (const key of keys) {
    if (key) pinnedThreadKeys.add(key);
  }
  setPinnedThreadReadingKeys(pinnedThreadKeys);
  pruneRecentThreadDetails(caches);
}
export function rememberThreadDetail(cache: ReturnType<typeof getThreadCaches>, key: string, detail: ThreadDetailDto) {
  if (!cache.isCurrent()) return;
  cache.recentThreadDetails.delete(key); cache.recentThreadDetails.set(key, detail);
  pruneRecentThreadDetails(cache);
}
/** True when a thread's initial detail page is already warm in the bounded cache. */
export function hasPreparedThread(threadId: string, deviceId: string | null) {
  const caches = getThreadCaches();
  return caches.recentThreadDetails.has(`${deviceId ?? 'local'}:${threadId}`);
}
