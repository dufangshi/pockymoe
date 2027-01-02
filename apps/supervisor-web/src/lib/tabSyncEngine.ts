/**
 * Keeps `AccountTabs` and the relay together. One window of the browser talks at a
 * time (a Web Lock where the page has one; the relay's revision check covers the
 * rest). A write names the revision it was made from: when another browser wrote
 * first, the account's tabs are read again and the waiting changes are made on
 * those. A write whose answer never came is repeated under its own name.
 */
import type { AccountTabs, CloudDocument, SentWrite } from './accountTabs';
import { randomUuid } from './randomUuid';
import type { CloudState } from './tabIntents';
import { isFull, isRefused, TabRelay, TabSyncError } from './tabRelay';

export type TabSyncStatus = 'loading' | 'synced' | 'pending' | 'offline' | 'unavailable';

export const TAB_POLL_MS = 15_000;
const TAB_SEND_DELAY_MS = 300;
/** A name or place that changed by itself waits for more of the same. */
const TAB_REFRESH_DELAY_MS = 4000;
const TAB_RETRY_MAX_MS = 5 * 60_000;
const WRITE_TRIES = 6;

const same = (a: unknown, b: unknown) => JSON.stringify(a) === JSON.stringify(b);

/** One write from the account's tabs as known to what they should be. */
export function writeBody(tabs: AccountTabs, before: CloudState, after: CloudState): SentWrite['body'] {
  return {
    userId: tabs.userId, expectedRevision: tabs.revision() ?? 0, operationId: randomUuid(), items: after.items,
    deleted: after.deleted.filter(key => !before.deleted.includes(key)),
    ...(after.own && !same(before.own, after.own) ? { browserId: tabs.browserId, browserTabs: after.own } : {}),
  };
}

interface Shown { status: TabSyncStatus; full: boolean }

export class TabSyncEngine {
  private shown: Shown = { status: 'loading', full: false };
  private running: Promise<void> | null = null;
  private again = false;
  private timer: ReturnType<typeof setTimeout> | undefined;
  private timerAt = Infinity;
  private failures = 0;
  private problem: 'offline' | 'unavailable' | null = null;
  /** The write the relay refused, by what it was made of. Only another one is sent. */
  private refused: { write: string; full: boolean } | null = null;
  private readOnce = false;
  private users = 0;
  private unsubscribe: (() => void) | undefined;
  private readonly listeners = new Set<() => void>();
  readonly relay: TabRelay;

  constructor(readonly tabs: AccountTabs) { this.relay = new TabRelay(tabs.userId); }

  subscribe = (listener: () => void) => { this.listeners.add(listener); return () => { this.listeners.delete(listener); }; };
  state = () => this.shown;
  private settle() {
    const status: TabSyncStatus = this.problem ?? (!this.readOnce ? 'loading' : this.tabs.waiting().length || this.tabs.sent() ? 'pending' : 'synced');
    const full = status === 'pending' && this.refused?.full === true;
    if (status === this.shown.status && full === this.shown.full) return;
    this.shown = { status, full };
    for (const listener of [...this.listeners]) listener();
  }

  /** Runs while something on the page shows the tabs. */
  start() {
    if (this.users++ === 0) {
      this.tabs.load();
      this.unsubscribe = this.tabs.subscribe(() => { this.settle(); this.schedule(); });
      window.addEventListener('storage', this.onStorage);
      for (const event of ['focus', 'online', 'pageshow']) window.addEventListener(event, this.onReturn);
      document.addEventListener('visibilitychange', this.onVisibility);
      void this.sync();
    }
    let stopped = false;
    return () => {
      if (stopped) return;
      stopped = true;
      if (--this.users > 0) return;
      this.unsubscribe?.();
      window.removeEventListener('storage', this.onStorage);
      for (const event of ['focus', 'online', 'pageshow']) window.removeEventListener(event, this.onReturn);
      document.removeEventListener('visibilitychange', this.onVisibility);
      clearTimeout(this.timer); this.timerAt = Infinity;
      // The last change before leaving the page's tabs is not left to the next visit.
      if (this.tabs.waiting().length) void this.sync();
    };
  }
  private onStorage = (event: StorageEvent) => {
    if (event.storageArea && event.storageArea !== localStorage) return;
    if (!this.tabs.ownsStorageKey(event.key) || event.key?.endsWith(':checked')) return;
    this.tabs.load();
  };
  /** Back in front, or online again: the account's tabs now, not at the next interval. */
  private onReturn = () => { if (document.visibilityState === 'visible') { this.failures = 0; void this.sync(); } };
  private onVisibility = () => {
    if (document.visibilityState === 'visible') this.onReturn();
    else if (this.tabs.waiting().length) void this.sync();
  };

  private signature() { return `${this.tabs.revision()} ${this.tabs.waiting().map(change => change.id).join(' ')}`; }
  private schedule() {
    if (!this.users || this.running) return;
    const waiting = this.tabs.waiting();
    const delay = this.failures ? Math.min(TAB_RETRY_MAX_MS, TAB_POLL_MS * 2 ** (this.failures - 1))
      : this.problem ? TAB_RETRY_MAX_MS
        : !waiting.length || this.refused?.write === this.signature() ? TAB_POLL_MS
          : waiting.every(change => change.intent.type === 'refresh') ? TAB_REFRESH_DELAY_MS : TAB_SEND_DELAY_MS;
    const at = Date.now() + delay;
    if (this.timerAt <= at) return;
    clearTimeout(this.timer);
    this.timerAt = at;
    this.timer = setTimeout(() => {
      this.timerAt = Infinity;
      const idle = !this.tabs.waiting().length && !this.tabs.sent();
      // A hidden page only sends; one window's read is every window's.
      if (idle && (document.visibilityState === 'hidden' || (this.readOnce && !this.problem && Date.now() - this.tabs.checkedAt() < TAB_POLL_MS * 0.6))) { this.schedule(); return; }
      void this.sync();
    }, delay);
  }

  /** Sends what waits, or reads what is new. Calls made meanwhile are answered by one more pass. */
  sync(): Promise<void> {
    if (this.running) { this.again = true; return this.running; }
    const run = async () => {
      do {
        this.again = false;
        try {
          await this.exclusive(() => this.pass());
          this.problem = null; this.failures = 0; this.readOnce = true;
        } catch (error) {
          if (isRefused(error)) { this.refused = { write: this.signature(), full: isFull(error) }; this.problem = null; this.failures = 0; this.readOnce = true; }
          else if (error instanceof TabSyncError && error.reason === 'unavailable') { this.problem = 'unavailable'; this.failures = 0; }
          else { this.problem = 'offline'; this.failures += 1; }
        }
      } while (this.again && !this.problem);
      this.tabs.compact();
    };
    this.running = run().finally(() => {
      this.running = null;
      this.settle();
      clearTimeout(this.timer); this.timerAt = Infinity;
      this.schedule();
    });
    return this.running;
  }
  private turn: Promise<unknown> = Promise.resolve();
  /** One conversation with the relay at a time: on this page always, in this browser where it has Web Locks. Not reentrant. */
  exclusive<T>(work: () => Promise<T>): Promise<T> {
    const next = this.turn.then(() => navigator.locks ? navigator.locks.request(`pockymoe-tabs:${this.tabs.userId}`, work) as Promise<T> : work());
    this.turn = next.catch(() => undefined);
    return next;
  }

  async read() {
    this.tabs.load();
    const askedAt = this.tabs.revision();
    this.tabs.adopt(await this.relay.read(), askedAt);
    this.tabs.setChecked(Date.now());
  }
  /** Sends one write and takes in its answer. False when another change came first. */
  private async send(write: SentWrite) {
    const askedAt = this.tabs.revision();
    let document: CloudDocument | null;
    try { document = await this.relay.write(write.body); }
    catch (error) { if (isRefused(error)) this.tabs.setSent(null); throw error; }
    if (document) this.tabs.adopt(document, askedAt, write.changes);
    this.tabs.setSent(null);
    return document !== null;
  }
  private async pass() {
    const { tabs } = this;
    tabs.load();
    const sent = tabs.sent();
    const stuck = this.refused?.write === this.signature();
    if (sent ? !(await this.send(sent)) || !tabs.waiting().length : !tabs.known() || !tabs.waiting().length || stuck) await this.read();
    // Refused before, and nothing is different: only what others do is followed.
    if (this.refused?.write === this.signature()) return;
    for (let tries = 0; tabs.waiting().length; tries++) {
      if (tries >= WRITE_TRIES) throw new TabSyncError('changed');
      const waiting = [...tabs.waiting()], changes = waiting.map(change => change.id);
      const before = tabs.baseState(), after = tabs.fold(before, waiting);
      // Made elsewhere already, or undone since: nothing to send.
      if (after === before || (same(after.items, before.items) && same(after.own, before.own) && after.deleted.length === before.deleted.length)) { tabs.drop(changes); continue; }
      const write: SentWrite = { changes, body: writeBody(tabs, before, after) };
      tabs.setSent(write);
      if (!(await this.send(write))) await this.read();
    }
    this.refused = null;
  }
}
