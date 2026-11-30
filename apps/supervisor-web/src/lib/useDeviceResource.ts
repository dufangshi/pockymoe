import { useCallback, useEffect, useRef, useState, useSyncExternalStore } from 'react';
import { sessionRevision, subscribeSessionActor } from './sessionActor';

const MAX_CACHE_ENTRIES = 128;

/**
 * How long a cached settings reading stays fresh before a subsequent mount or
 * prefetch triggers a background refresh. Keeps tab switches and post-prefetch
 * entries at one request per endpoint instead of firing a duplicate round trip.
 */
export const DEFAULT_STALE_TIME_MS = 30_000;

interface CacheEntry<T = unknown> {
  value: T;
  updatedAt: number;
}

interface InFlight<T = unknown> {
  promise: Promise<T>;
  generation: number;
  revision: number;
}

interface KeySnapshot<T = unknown> {
  hasValue: boolean;
  value: T | undefined;
  inFlight: boolean;
}

const cache = new Map<string, CacheEntry>();
const inFlight = new Map<string, InFlight>();
const generations = new Map<string, number>();
const snapshots = new Map<string, KeySnapshot>();
const keyListeners = new Map<string, Set<() => void>>();
const clearListeners = new Set<() => void>();

const EMPTY_SNAPSHOT: KeySnapshot<undefined> = Object.freeze({
  hasValue: false,
  value: undefined,
  inFlight: false,
});

function keyOf(deviceId: string | null | undefined, resource: string) {
  return `${deviceId ?? 'local'}\0${resource}`;
}

function updateSnapshot(key: string) {
  const entry = cache.get(key);
  const active = inFlight.has(key);
  if (!entry && !active) {
    snapshots.delete(key);
  } else {
    snapshots.set(key, {
      hasValue: entry !== undefined,
      value: entry?.value,
      inFlight: active,
    });
  }
  const listeners = keyListeners.get(key);
  if (listeners) {
    for (const listener of listeners) listener();
  }
}

function writeCache<T>(key: string, value: T) {
  // Refresh insertion order for simple LRU eviction.
  if (cache.has(key)) cache.delete(key);
  cache.set(key, { value, updatedAt: Date.now() });
  while (cache.size > MAX_CACHE_ENTRIES) {
    const oldest = cache.keys().next().value;
    if (oldest === undefined) break;
    cache.delete(oldest);
    updateSnapshot(oldest);
  }
  updateSnapshot(key);
}

function isFresh(key: string, staleTimeMs: number): boolean {
  if (staleTimeMs <= 0) return false;
  const entry = cache.get(key);
  return entry !== undefined && Date.now() - entry.updatedAt < staleTimeMs;
}

function subscribeKey(key: string, listener: () => void) {
  let set = keyListeners.get(key);
  if (!set) {
    set = new Set();
    keyListeners.set(key, set);
  }
  set.add(listener);
  return () => {
    set?.delete(listener);
    if (set?.size === 0) keyListeners.delete(key);
  };
}

function getKeySnapshot<T>(key: string): KeySnapshot<T> {
  return (snapshots.get(key) as KeySnapshot<T> | undefined) ?? (EMPTY_SNAPSHOT as KeySnapshot<T>);
}

/**
 * Registers a cleanup callback invoked when the device resource cache is cleared
 * (on account sign-out / switch or test teardown).
 */
export function onDeviceResourceCacheClear(listener: () => void) {
  clearListeners.add(listener);
  return () => { clearListeners.delete(listener); };
}

/** Drops every cached device resource and detaches any in-flight request. */
export function clearDeviceResourceCache() {
  const affected = new Set<string>([...cache.keys(), ...inFlight.keys(), ...snapshots.keys(), ...keyListeners.keys()]);
  cache.clear();
  inFlight.clear();
  generations.clear();
  snapshots.clear();
  for (const key of affected) {
    const listeners = keyListeners.get(key);
    if (listeners) {
      for (const listener of listeners) listener();
    }
  }
  for (const listener of clearListeners) listener();
}

/** Reads the cached value for a device resource synchronously, if present. */
export function readDeviceResourceCache<T>(deviceId: string | null | undefined, resource: string): T | undefined {
  return cache.get(keyOf(deviceId, resource))?.value as T | undefined;
}

/** Updates the cached value for a device resource and notifies mounted consumers. */
export function setDeviceResourceCache<T>(
  deviceId: string | null | undefined,
  resource: string,
  next: T | ((previous: T | undefined) => T),
) {
  const key = keyOf(deviceId, resource);
  const current = cache.get(key)?.value as T | undefined;
  const value = typeof next === 'function' ? (next as (previous: T | undefined) => T)(current) : next;
  writeCache(key, value);
}

/** Removes a single cached device resource entry. */
export function invalidateDeviceResource(deviceId: string | null | undefined, resource: string) {
  const key = keyOf(deviceId, resource);
  cache.delete(key);
  updateSnapshot(key);
}

/**
 * Marks cached entries stale while keeping their values so the next mount
 * displays cached data immediately and refreshes in the background.
 */
export function markDeviceResourceCacheStale(deviceId?: string | null, resource?: string) {
  if (resource !== undefined) {
    const entry = cache.get(keyOf(deviceId, resource));
    if (entry) entry.updatedAt = 0;
    return;
  }
  for (const entry of cache.values()) {
    entry.updatedAt = 0;
  }
}

// Account sign-out or switch must drop every cached reading immediately.
subscribeSessionActor(() => {
  clearDeviceResourceCache();
});

export interface DeviceResourceOptions {
  /** When false, no request is issued and cached data is withheld. Defaults to true. */
  enabled?: boolean;
  /** Freshness window (ms) within which a cached entry skips re-fetching on mount. */
  staleTimeMs?: number;
}

export interface DeviceResourceResult<T> {
  data: T | undefined;
  /** True only while no cached/loaded value is available yet. */
  loading: boolean;
  /** True whenever an initial read, background refresh or reload is in flight. */
  refreshing: boolean;
  /** First-load error, or error from a reader-initiated reload(). Background failures stay silent. */
  error: unknown;
  /** Reader-initiated refresh: starts a fresh fetch and surfaces any failure in `error`. */
  reload: () => Promise<T | undefined>;
  /** Updates component state and the shared device cache together. */
  set: (next: T | ((previous: T | undefined) => T)) => void;
}

function startFetch<T>(key: string, fetcher: () => Promise<T>, force: boolean): Promise<T> {
  const rev = sessionRevision();
  const existing = inFlight.get(key);
  if (!force && existing && existing.revision === rev) {
    return existing.promise as Promise<T>;
  }
  const generation = (generations.get(key) ?? 0) + 1;
  generations.set(key, generation);
  let raw: Promise<T>;
  try {
    raw = Promise.resolve(fetcher());
  } catch (caught) {
    raw = Promise.reject(caught);
  }
  const promise = raw.then(
    (value) => {
      if (inFlight.get(key)?.generation === generation) {
        inFlight.delete(key);
      }
      if (sessionRevision() === rev && generations.get(key) === generation) {
        writeCache(key, value);
      } else {
        updateSnapshot(key);
      }
      return value;
    },
    (caught) => {
      if (inFlight.get(key)?.generation === generation) {
        inFlight.delete(key);
        updateSnapshot(key);
      }
      throw caught;
    },
  );
  inFlight.set(key, { promise, generation, revision: rev });
  updateSnapshot(key);
  return promise;
}

/**
 * Reads a device resource through the shared cache and in-flight deduplication.
 * Returns the cached entry immediately while fresh; otherwise joins any in-flight
 * read or starts one fetch.
 */
export function fetchDeviceResource<T>(
  deviceId: string | null | undefined,
  resource: string,
  fetcher: () => Promise<T>,
  options: { staleTimeMs?: number; force?: boolean } = {},
): Promise<T> {
  const key = keyOf(deviceId, resource);
  const staleTimeMs = options.staleTimeMs ?? DEFAULT_STALE_TIME_MS;
  if (!options.force && isFresh(key, staleTimeMs)) {
    return Promise.resolve(cache.get(key)!.value as T);
  }
  return startFetch<T>(key, fetcher, Boolean(options.force));
}

/**
 * Warms the cache for a device resource in the background. Skips if the entry
 * is already fresh, joins if already in flight, and swallows background failures.
 */
export function prefetchDeviceResource<T>(
  deviceId: string | null | undefined,
  resource: string,
  fetcher: () => Promise<T>,
  options: { staleTimeMs?: number } = {},
): void {
  const key = keyOf(deviceId, resource);
  const staleTimeMs = options.staleTimeMs ?? DEFAULT_STALE_TIME_MS;
  if (isFresh(key, staleTimeMs)) return;
  void startFetch<T>(key, fetcher, false).catch(() => undefined);
}

/**
 * Stale-while-revalidate reader for a settings resource on one device.
 * Cached entries render immediately on tab switches and reopenings; fresh
 * entries skip redundant round trips, while stale entries refresh once in the
 * background. Background failures keep the last reading undisturbed (§11).
 */
export function useDeviceResource<T>(
  deviceId: string | null | undefined,
  resource: string,
  fetcher: () => Promise<T>,
  options: DeviceResourceOptions = {},
): DeviceResourceResult<T> {
  const enabled = options.enabled ?? true;
  const staleTimeMs = options.staleTimeMs ?? DEFAULT_STALE_TIME_MS;
  const key = keyOf(deviceId, resource);
  const fetcherRef = useRef(fetcher);
  fetcherRef.current = fetcher;
  const keyRef = useRef(key);
  keyRef.current = key;
  const aliveRef = useRef(true);
  useEffect(() => {
    aliveRef.current = true;
    return () => { aliveRef.current = false; };
  }, []);

  const snapshot = useSyncExternalStore(
    useCallback((listener) => (enabled ? subscribeKey(key, listener) : () => {}), [enabled, key]),
    () => (enabled ? getKeySnapshot<T>(key) : (EMPTY_SNAPSHOT as KeySnapshot<T>)),
    () => (EMPTY_SNAPSHOT as KeySnapshot<T>),
  );

  // Scoped by key so switching devices immediately clears the previous device's error.
  const [errorState, setErrorState] = useState<{ key: string; error: unknown } | null>(null);
  const [settledKey, setSettledKey] = useState<string | null>(null);
  const error = enabled && errorState?.key === key ? errorState.error : null;

  useEffect(() => {
    if (!enabled) return;
    let cancelled = false;
    const targetKey = key;
    const rev = sessionRevision();
    if (isFresh(targetKey, staleTimeMs)) {
      setErrorState((current) => (current?.key === targetKey ? null : current));
      setSettledKey(targetKey);
      return;
    }
    const hadData = cache.has(targetKey);
    void startFetch<T>(targetKey, () => fetcherRef.current(), false)
      .then(() => {
        if (cancelled || keyRef.current !== targetKey || sessionRevision() !== rev) return;
        setErrorState((current) => (current?.key === targetKey ? null : current));
        setSettledKey(targetKey);
      })
      .catch((caught: unknown) => {
        if (cancelled || keyRef.current !== targetKey || sessionRevision() !== rev) return;
        setSettledKey(targetKey);
        // Background refresh failures keep the cached data without disturbing the reader (§11).
        if (!hadData && !cache.has(targetKey)) {
          setErrorState({ key: targetKey, error: caught });
        }
      });
    return () => { cancelled = true; };
  }, [enabled, key, staleTimeMs]);

  const reload = useCallback(async (): Promise<T | undefined> => {
    if (!enabled) return undefined;
    const targetKey = key;
    const rev = sessionRevision();
    setErrorState((current) => (current?.key === targetKey ? null : current));
    try {
      const value = await startFetch<T>(targetKey, () => fetcherRef.current(), true);
      if (aliveRef.current && keyRef.current === targetKey && sessionRevision() === rev) {
        setErrorState((current) => (current?.key === targetKey ? null : current));
        setSettledKey(targetKey);
      }
      return value;
    } catch (caught: unknown) {
      if (aliveRef.current && keyRef.current === targetKey && sessionRevision() === rev) {
        setErrorState({ key: targetKey, error: caught });
        setSettledKey(targetKey);
      }
      return undefined;
    }
  }, [enabled, key]);

  const set = useCallback(
    (next: T | ((previous: T | undefined) => T)) => {
      const current = cache.get(key)?.value as T | undefined;
      const value = typeof next === 'function' ? (next as (previous: T | undefined) => T)(current) : next;
      writeCache(key, value);
      setErrorState((prev) => (prev?.key === key ? null : prev));
    },
    [key],
  );

  const refreshing = enabled && (snapshot.inFlight || (!snapshot.hasValue && settledKey !== key && error === null));
  const loading = enabled && !snapshot.hasValue && refreshing;

  return {
    data: enabled ? snapshot.value : undefined,
    loading,
    refreshing,
    error,
    reload,
    set,
  };
}
