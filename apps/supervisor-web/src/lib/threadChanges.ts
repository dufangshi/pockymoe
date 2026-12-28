import { useEffect, useMemo } from 'react';
import { buildFileChanges, type FileChanges, type FileChangesSource } from '@pockymoe/thread-ui';
import { ApiError, deviceRequest } from './api';
import type { GitStatus } from './gitApi';
import { fileChange } from '../components/git/patch';

/** While a turn runs its files change all the time: read at most this often. */
const RUNNING_GAP_MS = 5_000;
const IDLE_GAP_MS = 1_000;
/** Back on the page, an answer older than this is read again (edits made elsewhere). */
const STALE_MS = 20_000;
/** A folder that is no repository is asked about again only after a while. */
const NO_REPOSITORY_GAP_MS = 60_000;

export interface ThreadChanges extends FileChanges {
  /** Changed files; a file both staged and edited counts once. */
  count: number;
}

const samePaths = (left: ThreadChanges, right: ThreadChanges) => left.additions === right.additions && left.deletions === right.deletions
  && left.files.size === right.files.size && [...left.files].every(([path, change]) => right.files.get(path) === change);

function changesOf(status: GitStatus): ThreadChanges | null {
  // A device from before 0.15 does not say where its checkout is.
  if (!status.path) return null;
  const conflicted = new Set(status.conflicted);
  const changes = buildFileChanges(status.path, status.files.map(file => ({
    path: file.path,
    change: conflicted.has(file.path) ? 'conflicted' as const
      // As the Git panel's list names it: the working tree's change, else the staged one.
      : fileChange(file.worktreeStatus !== ' ' ? file.worktreeStatus : file.indexStatus, file.worktreeStatus !== ' ' ? file.indexStatus : ' '),
  })), status.additions ?? 0, status.deletions ?? 0);
  return { ...changes, count: status.files.length };
}

/**
 * One thread's uncommitted changes, read once for everything that shows them:
 * the file tree's letters, the tab bar's figure and a finished turn's files.
 * The Git panel reads the same status for itself; while it is open it hands its
 * answers over and nothing is asked twice.
 */
export class ThreadChangesStore implements FileChangesSource {
  private value: ThreadChanges | null = null;
  private listeners = new Set<() => void>();
  private users = 0;
  private holds = 0;
  private running = false;
  private wanted = false;
  private readAt = -Infinity;
  private gap = IDLE_GAP_MS;
  private timer = 0;
  private request: AbortController | null = null;
  private primary: string | null = null;

  constructor(readonly threadId: string, readonly deviceId: string | null, private fetchStatus = (signal: AbortSignal) =>
    deviceRequest<GitStatus>(deviceId, `api/threads/${encodeURIComponent(threadId)}/git/status`, { cache: 'no-store', signal }, threadId)) {}

  get idle() { return !this.users && !this.holds && !this.listeners.size; }

  subscribe = (listener: () => void) => { this.listeners.add(listener); return () => { this.listeners.delete(listener); }; };
  get = () => this.value;

  private set(next: ThreadChanges | null) {
    if (next === this.value || (next && this.value && samePaths(next, this.value))) return;
    this.value = next;
    for (const listener of this.listeners) listener();
  }

  /** Something may have changed: read soon, or once the running gap is over. */
  refresh = () => {
    this.wanted = true;
    this.schedule();
  };

  private schedule() {
    if (!this.wanted || !this.users || this.holds || this.request || this.timer || document.hidden) return;
    const wait = Math.max(0, this.readAt + Math.max(this.gap, this.running ? RUNNING_GAP_MS : 0) - Date.now());
    this.timer = window.setTimeout(() => { this.timer = 0; void this.read(); }, wait);
  }

  private async read() {
    if (!this.users || this.holds || document.hidden) return;
    this.wanted = false;
    const request = this.request = new AbortController();
    try {
      const status = await this.fetchStatus(request.signal);
      if (request.signal.aborted) return;
      this.primary = status.workingCopyId;
      this.gap = IDLE_GAP_MS;
      this.set(changesOf(status));
    } catch (error) {
      if (request.signal.aborted) return;
      // The device answered that there is nothing to read: no repository, or not
      // for this reader. Out of reach, the last answer stays.
      const answered = error instanceof ApiError && error.statusCode >= 400 && error.statusCode < 500;
      if (answered) this.set(null);
      this.gap = answered ? NO_REPOSITORY_GAP_MS : RUNNING_GAP_MS;
    } finally {
      this.readAt = Date.now();
      if (this.request === request) this.request = null;
      this.schedule();
    }
  }

  use(running: boolean) {
    this.users++;
    this.setRunning(running);
    const back = () => { if (!document.hidden && (this.wanted || Date.now() - this.readAt > STALE_MS)) this.refresh(); };
    document.addEventListener('visibilitychange', back);
    window.addEventListener('focus', back);
    return () => {
      this.users--;
      document.removeEventListener('visibilitychange', back);
      window.removeEventListener('focus', back);
      if (this.users) return;
      window.clearTimeout(this.timer);
      this.timer = 0;
      this.request?.abort();
      this.request = null;
    };
  }

  setRunning(running: boolean) {
    const finished = this.running && !running;
    this.running = running;
    if (!finished) return;
    // The turn is over: what it left behind is shown now, not at the end of the gap.
    window.clearTimeout(this.timer);
    this.timer = 0;
    this.refresh();
  }

  /** The Git panel shows this thread's own checkout and reads its status itself. */
  hold() {
    this.holds++;
    window.clearTimeout(this.timer);
    this.timer = 0;
    return () => { this.holds--; this.schedule(); };
  }

  /** A status the Git panel read, or a Git action returned. */
  publish(status: GitStatus, primary: string | null) {
    if (primary) this.primary = primary;
    if (this.primary && status.workingCopyId !== this.primary) return;
    this.readAt = Date.now();
    this.wanted = false;
    this.set(changesOf(status));
  }
}

const stores = new Map<string, ThreadChangesStore>();
export function threadChangesStore(threadId: string, deviceId: string | null | undefined) {
  const device = deviceId === 'local' ? null : deviceId ?? null;
  const key = `${device ?? ''}:${threadId}`;
  let store = stores.get(key);
  if (!store) {
    // Only the last few threads are remembered.
    if (stores.size >= 12) for (const [old, kept] of stores) if (kept.idle) { stores.delete(old); break; }
    stores.set(key, store = new ThreadChangesStore(threadId, device));
  }
  return store;
}

/**
 * Follows a thread's uncommitted changes while `enabled`: read when `revision`
 * (the thread's last update) moves, never on a timer of its own.
 */
export function useThreadChangesStore({ threadId, deviceId, enabled, revision, running }: {
  threadId: string | null | undefined;
  deviceId: string | null | undefined;
  enabled: boolean;
  revision: string | number | null | undefined;
  running: boolean;
}): ThreadChangesStore | null {
  const store = useMemo(() => enabled && threadId ? threadChangesStore(threadId, deviceId) : null, [enabled, threadId, deviceId]);
  // eslint-disable-next-line react-hooks/exhaustive-deps
  useEffect(() => store?.use(running), [store]);
  useEffect(() => { store?.setRunning(running); }, [store, running]);
  useEffect(() => { store?.refresh(); }, [store, revision]);
  return store;
}
