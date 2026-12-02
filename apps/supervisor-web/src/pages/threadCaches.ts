import type { ThreadDetailDto, ThreadDto, RelayEffectiveAccessDto } from '@pockymoe/shared';
import { sessionRevision, subscribeSessionActor } from '../lib/sessionActor';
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
function invalidateIfChanged() {
  if (caches.isCurrent()) return;
  caches.recentThreadDetails.clear(); caches.pendingThreadDetails.clear();
  caches.navigationPreparedKeys.clear(); caches.freshlyPreparedKeys.clear(); caches.recentPrepareErrors.clear();
  caches.recentRelayAccess.clear(); caches.pendingRelayAccess.clear(); caches.lastThreadLists.clear();
  caches = createCaches();
}
subscribeSessionActor(invalidateIfChanged);
// Do not rely on subscriber ordering if a route starts rendering synchronously.
export const getThreadCaches = () => { invalidateIfChanged(); return caches; };
export function rememberThreadDetail(cache: ReturnType<typeof getThreadCaches>, key: string, detail: ThreadDetailDto) {
  if (!cache.isCurrent()) return;
  cache.recentThreadDetails.delete(key); cache.recentThreadDetails.set(key, detail);
  while (cache.recentThreadDetails.size > 12) cache.recentThreadDetails.delete(cache.recentThreadDetails.keys().next().value!);
}
/** True when a thread's initial detail page is already warm in the bounded cache. */
export function hasPreparedThread(threadId: string, deviceId: string | null) {
  const caches = getThreadCaches();
  return caches.recentThreadDetails.has(`${deviceId ?? 'local'}:${threadId}`);
}
