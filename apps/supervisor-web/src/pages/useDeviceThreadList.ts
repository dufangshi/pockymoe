import { useCallback, useContext, useEffect, useRef, type Dispatch, type SetStateAction } from 'react';
import type { ThreadDto } from '@pockymoe/shared';
import { DesktopStoreContext } from '../desktop/data/context';
import type { DesktopIndex, DesktopThread } from '../desktop/data/types';
import { ApiError, fetchThreadGroup, fetchThreads, fetchWorkspaceThreads } from '../lib/api';
import { mergeThreadGroup, mergeThreadIntoList } from './threadDetailModel';
import { translate } from '@pockymoe/thread-ui/i18n';
import { getThreadCaches } from './threadCaches';
import { mergeThreadListSnapshot } from './useThreadListPolling';
import { useScopedState } from './useScopedState';

/** How far reading a device's thread list has come. */
export interface DeviceThreadListState {
  phase: 'loading' | 'ready' | 'failed';
  /** The rows are a list, now or from the last visit, and not just the open
   *  thread: their number means something. */
  known: boolean;
  /** The rows are every thread of the device: one missing from them is gone.
   *  Never so for a share, which lists only what it may open. */
  whole: boolean;
  error: unknown;
}
/** The account index is about to read this device anyway; with last visit's
 *  list on screen the page waits this long for it before asking itself. */
export const INDEX_LIST_WAIT_MS = 2_500;
/** No answer at all is a failure too: a list never keeps turning. */
export const THREAD_LIST_TIMEOUT_MS = 30_000;
/** A conversation opened this soon after the list uses it as it is; events and the poll keep it current. */
export const THREAD_LIST_REUSE_MS = 15_000;

/** Devices whose list this connection has read. The list arrives before the rest of a device's sync. */
export function indexListedDevices(index: DesktopIndex | null | undefined): readonly string[] {
  return index?.listedDeviceIds ?? index?.syncedDeviceIds ?? [];
}
/** An index row as the device listed it, without what the index adds. */
function plainThread(row: DesktopThread): ThreadDto {
  const thread: ThreadDto & Partial<DesktopThread> = { ...row };
  for (const added of ['key', 'deviceId', 'lastViewedAt', 'lastTurnId', 'requests', 'resultSummary', 'firstIndexedCompletedAt'] as const) delete thread[added];
  return thread;
}
function indexedThreads(index: DesktopIndex | null | undefined, deviceId: string | null) {
  return deviceId && index ? index.threads.filter(thread => thread.deviceId === deviceId).map(plainThread) : [];
}
/** A read ended because its page, device or share did, or a newer read took its place. */
class ReadStopped extends Error {}
/** The device answered that this reader may not list it: a share. */
const refused = (error: unknown) => error instanceof ApiError && [401, 403, 404].includes(error.statusCode);

/**
 * One device's thread list for a page. It starts from the list this page or the
 * account index kept, so a reload shows the sidebar before the device answers.
 * Another device's rows never appear in it.
 */
export function useDeviceThreadList(deviceId: string | null) {
  const store = useContext(DesktopStoreContext);
  const caches = getThreadCaches();
  const scope = deviceId ?? 'local';
  const seed = useRef<{ scope: string; rows: ThreadDto[]; whole: boolean } | null>(null);
  if (seed.current?.scope !== scope) {
    const last = caches.lastThreadLists.get(scope);
    const rows = last ?? indexedThreads(store?.getSnapshot(), deviceId);
    seed.current = { scope, rows, whole: last !== undefined || rows.length > 0 };
  }
  const [threads, setThreads] = useScopedState<ThreadDto[]>(scope, seed.current.rows);
  const [state, setState] = useScopedState<DeviceThreadListState>(scope, { phase: 'loading', known: seed.current.whole, whole: seed.current.whole, error: null });
  // Only the device's whole list is kept: what a share lists would pass for it later.
  const { whole } = state;
  useEffect(() => { if (whole) caches.lastThreadLists.set(scope, threads); else caches.lastThreadLists.delete(scope); }, [caches, whole, scope, threads]);
  return { store, scope, deviceId, threads, setThreads, state, setState };
}

/** Reads the list: at once, beside the page's own reads and not after them. */
export function useDeviceThreadListReads(
  list: { store: ReturnType<typeof useDeviceThreadList>['store']; scope: string; deviceId: string | null; state: DeviceThreadListState;
    setThreads: Dispatch<SetStateAction<ThreadDto[]>>; setState: Dispatch<SetStateAction<DeviceThreadListState>> },
  input: {
    enabled: boolean;
    /** A workspace share lists its workspace only. */
    sharedWorkspaceId: string | null;
    /** The open conversation, which may be newer than the list. */
    openThread?: () => ThreadDto | null;
    /** The whole list was read, so the next poll may wait its full time. */
    onRead?: () => void;
  },
) {
  const { scope, deviceId, store, setThreads, setState } = list;
  const { enabled, sharedWorkspaceId } = input;
  const key = `${scope}\n${sharedWorkspaceId ?? ''}`;
  const latest = useRef({ key, input, state: list.state });
  latest.current = { key, input, state: list.state };
  const mounted = useRef(true);
  useEffect(() => { mounted.current = true; return () => { mounted.current = false; }; }, []);
  /** The newest answer shown: when it arrived and when it was asked for. */
  const readAt = useRef<{ key: string; at: number; asked: number } | null>(null);
  const flight = useRef<{ key: string; asked: number; promise: Promise<void>; stop: (superseded: boolean) => void } | null>(null);
  // Leaving the device, the share or the page ends its read, timers and subscription.
  useEffect(() => () => { flight.current?.stop(false); flight.current = null; }, [key]);

  /** A list asked for at `asked` arrived (the poll's too). False: a newer one is
   *  shown already, or it belongs to another device; the caller drops it. */
  const settled = useCallback((asked: number): boolean => {
    if (!mounted.current || latest.current.key !== key) return false;
    if (readAt.current?.key === key && readAt.current.asked > asked) return false;
    readAt.current = { key, at: Date.now(), asked };
    // An older read still under way has nothing to add.
    if (flight.current?.key === key && flight.current.asked <= asked) { flight.current.stop(true); flight.current = null; }
    const whole = !sharedWorkspaceId;
    setState(current => current.phase === 'ready' && current.known && current.whole === whole ? current : { phase: 'ready', known: true, whole, error: null });
    return true;
  }, [key, setState, sharedWorkspaceId]);
  const accept = useCallback((rows: ThreadDto[], asked: number) => {
    if (!settled(asked)) return;
    const open = latest.current.input.openThread?.();
    setThreads(current => mergeThreadListSnapshot(current, open ? mergeThreadIntoList(rows, open) : rows));
    latest.current.input.onRead?.();
  }, [setThreads, settled]);

  const read = useCallback((again = false): Promise<void> => {
    if (flight.current?.key === key && !again) return flight.current.promise;
    flight.current?.stop(false);
    const asked = Date.now();
    let stop!: (superseded: boolean) => void;
    const promise = new Promise<void>((resolve, reject) => {
      let done = false, called = false;
      let unsubscribe = () => {};
      let wait: ReturnType<typeof setTimeout> | undefined;
      const finish = (end: () => void) => {
        if (done) return;
        done = true; unsubscribe(); clearTimeout(wait); clearTimeout(limit); end();
      };
      stop = superseded => finish(() => superseded ? resolve() : reject(new ReadStopped()));
      const limit = setTimeout(() => finish(() => reject(new Error(translate('workbench.threadListTimedOut')))), THREAD_LIST_TIMEOUT_MS);
      const ask = () => {
        if (done || called) return;
        called = true;
        (sharedWorkspaceId ? fetchWorkspaceThreads(sharedWorkspaceId, true) : fetchThreads(true)).then(
          rows => finish(() => { if (Array.isArray(rows)) { accept(rows, asked); resolve(); } else reject(new Error(translate('workbench.threadListUnreadable'))); }),
          (error: unknown) => finish(() => reject(error)),
        );
      };
      const fromIndex = () => {
        const index = store?.getSnapshot();
        if (done || !deviceId || !index || !indexListedDevices(index).includes(deviceId)) return;
        finish(() => { accept(indexedThreads(index, deviceId), asked); resolve(); });
      };
      // Only the first read may come from the index: a later one wants what changed since.
      const owned = !again && !sharedWorkspaceId && latest.current.state.phase === 'loading'
        ? store?.getSnapshot().devices.find(device => device.id === deviceId) : undefined;
      if (owned) {
        unsubscribe = store!.subscribe(fromIndex);
        fromIndex();
        if (done) unsubscribe();
        else if (latest.current.state.known && owned.connected) wait = setTimeout(ask, INDEX_LIST_WAIT_MS);
        else ask();
      } else ask();
    });
    const entry = { key, asked, promise, stop };
    flight.current = entry;
    const clear = () => { if (flight.current === entry) flight.current = null; };
    promise.then(clear, clear);
    return promise;
  }, [accept, deviceId, key, sharedWorkspaceId, store]);

  /** A lost read keeps what is shown; a refusal ends the reader's right to it. */
  const fail = useCallback((error: unknown) => {
    if (error instanceof ReadStopped || !mounted.current || latest.current.key !== key) return;
    if (refused(error)) {
      if (latest.current.state.whole) {
        const open = latest.current.input.openThread?.();
        setThreads(open ? [open] : []);
      }
      setState(current => current.phase === 'ready' && !current.whole ? current : { phase: 'ready', known: true, whole: false, error: null });
      return;
    }
    setState(current => current.phase === 'ready' ? current : { ...current, phase: 'failed', error });
  }, [key, setState, setThreads]);

  useEffect(() => {
    if (!enabled) return;
    if (readAt.current?.key === key) return;
    // The device's list was refused before the share named its workspace: that list is still to come.
    if (sharedWorkspaceId) setState(current => current.phase === 'ready' ? { phase: 'loading', known: false, whole: false, error: null } : current);
    read().catch(fail);
  }, [enabled, fail, key, read, setState, sharedWorkspaceId]);

  /**
   * The open conversation was read. Joins the list read under way, or reads the
   * list again unless it is fresh. Without the list (a share, a lost read) only
   * this conversation is read: that updates the rows and never replaces them.
   */
  const openConversation = useCallback(async (thread: ThreadDto | null, again = false) => {
    const fresh = readAt.current?.key === key && Date.now() - readAt.current.at < THREAD_LIST_REUSE_MS;
    if (thread) setThreads(current => mergeThreadIntoList(current, thread));
    if (fresh && !again) return;
    try { await read(again); } catch (error) {
      if (error instanceof ReadStopped) return;
      fail(error);
      if (thread && mounted.current && latest.current.key === key) {
        const group = async (id: string) => ({ id, rows: await fetchThreadGroup(id) });
        try {
          const { id, rows } = await group(thread.rootThreadId ?? thread.id).catch(() => group(thread.id));
          if (Array.isArray(rows) && mounted.current && latest.current.key === key) setThreads(current => mergeThreadIntoList(mergeThreadGroup(current, rows, id), thread));
        } catch { /* The open conversation stays listed. */ }
      }
    }
  }, [fail, key, read, setThreads]);
  const retry = useCallback(() => {
    setState(current => ({ ...current, phase: 'loading', error: null }));
    void openConversation(latest.current.input.openThread?.() ?? null, true);
  }, [openConversation, setState]);
  return { openConversation, settled, fail, retry };
}
