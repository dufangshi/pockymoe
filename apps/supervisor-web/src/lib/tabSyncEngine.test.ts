import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { AccountTabs, type CloudDocument } from './accountTabs';
import { ApiError, request } from './api';
import { isFolder, LEGACY_OPEN_TABS_KEY, OPEN_TABS_KEY, type OpenTabItem } from './openTabs';
import { observeSessionActor } from './sessionActor';
import { noteOwnDevices } from './tabAccess';
import type { CloudTab } from './tabIntents';
import { TabLayouts } from './tabLayouts';
import { TabSyncEngine } from './tabSyncEngine';

vi.mock('./api', async original => ({ ...await original<typeof import('./api')>(), request: vi.fn() }));

const key = (name: string, device = 'mac') => `${device}:${name.charCodeAt(0).toString(16).padStart(8, '0')}-0000-4000-8000-000000000000`;
const tab = (name: string, device?: string): CloudTab => ({ key: key(name, device), title: name, subtitle: '' });
const shape = (items: readonly (CloudTab | { folder: string; name: string; tabs: CloudTab[] })[]) => items.map(item => isFolder(item) ? `${item.name}(${item.tabs.map(entry => entry.title).join('')})` : item.title).join(' ');
const error = (status: number, message = 'no') => new ApiError(status, { code: 'bad_request', message });

/** The relay's rules for the account's tabs (`crates/relay/src/workbench_tabs.rs`). */
class Relay {
  docs = new Map<string, CloudDocument>();
  history: (CloudDocument & { savedAt: string })[] = [];
  applied = new Set<string>();
  user = 'ann';
  calls: string[] = [];
  writes: Record<string, unknown>[] = [];
  /** Takes the place of one answer: thrown before the relay sees the request, or after it did. */
  before: (() => void | Promise<void>)[] = [];
  after: (() => void | Promise<void>)[] = [];
  device: (path: string) => unknown = () => { throw error(503); };
  doc(user = this.user) { return this.docs.get(user) ?? { userId: user, revision: 0, items: [], deleted: [], browsers: {} }; }
  set(change: Partial<CloudDocument>) {
    const next = { ...this.doc(), ...change, revision: change.revision ?? this.doc().revision + 1 };
    this.docs.set(this.user, next); this.history.push({ ...next, savedAt: `2027-01-01T00:00:${String(next.revision).padStart(2, '0')}Z` });
  }
  request = async (path: string, init?: RequestInit) => {
    const method = init?.method ?? 'GET';
    if (path.startsWith('relay/devices/')) return this.device(path);
    this.calls.push(`${method}${path.endsWith('/history') ? ' history' : ''}`);
    await this.before.shift()?.();
    const answer = JSON.stringify(path.endsWith('/history') ? { userId: this.user, history: this.history } : method === 'PUT' ? this.put(JSON.parse(String(init!.body))) : this.doc());
    await this.after.shift()?.();
    return JSON.parse(answer);
  };
  private put(body: Record<string, any>) {
    this.writes.push(body);
    if (body.userId !== this.user) throw error(403);
    if (this.applied.has(body.operationId)) return this.doc();
    const now = this.doc();
    if (body.expectedRevision !== now.revision) throw error(409);
    const deleted = [...new Set([...now.deleted, ...body.deleted])], keep = (tabs: CloudTab[]) => tabs.filter(entry => !deleted.includes(entry.key));
    this.applied.add(body.operationId);
    this.set({ deleted, items: body.items.flatMap((item: any) => item.folder ? [{ ...item, tabs: keep(item.tabs) }] : keep([item])), browsers: { ...now.browsers, ...(body.browserId ? { [body.browserId]: keep(body.browserTabs) } : {}) } });
    return this.doc();
  }
}
class MemoryStorage implements Storage {
  private map = new Map<string, string>();
  get length() { return this.map.size; }
  clear() { this.map.clear(); }
  getItem(name: string) { return this.map.get(name) ?? null; }
  key(at: number) { return [...this.map.keys()][at] ?? null; }
  removeItem(name: string) { this.map.delete(name); }
  setItem(name: string, value: string) { this.map.set(name, value); }
}

let relay: Relay;
/** A page over its own storage: another browser, or with `storage` another window or a reload of the same one. */
function page(storage: Storage = new MemoryStorage(), user = 'ann') {
  const inPage = <T,>(work: () => T) => { vi.stubGlobal('localStorage', storage); return work(); };
  const made = inPage(() => { const tabs = new AccountTabs(user), engine = new TabSyncEngine(tabs); return { tabs, engine, layouts: new TabLayouts(tabs, engine) }; });
  return {
    ...made, storage, inPage,
    sync: () => inPage(() => made.engine.sync()),
    change: (...intents: Parameters<AccountTabs['change']>[0][]) => inPage(() => intents.forEach(intent => made.tabs.change(intent))),
    open: (...names: string[]) => inPage(() => names.forEach(name => made.tabs.change({ type: 'open', tab: tab(name), after: null }))),
    shown: () => shape(made.tabs.items() as OpenTabItem[]),
    status: () => made.engine.state().status,
  };
}
beforeEach(() => {
  relay = new Relay();
  vi.mocked(request).mockImplementation(relay.request as typeof request);
  observeSessionActor('relay:ann');
});
afterEach(() => { vi.unstubAllGlobals(); vi.useRealTimers(); });

describe('two browsers of one account', () => {
  it('merge what each did apart, by what it meant', async () => {
    const a = page(), b = page();
    a.open('a', 'b', 'c'); await a.sync(); await b.sync();
    expect([b.shown(), b.status()]).toEqual(['a b c', 'synced']);
    b.change({ type: 'createFolder', folder: 'f', name: 'F', tabs: [key('a'), key('b')] }, { type: 'close', keys: [key('c')] });
    a.change({ type: 'open', tab: tab('d'), after: key('a') }, { type: 'refresh', tab: { ...tab('b'), title: 'B' } });
    await a.sync(); await b.sync(); await a.sync();
    expect([a.shown(), b.shown(), shape(relay.doc().items)]).toEqual(Array(3).fill('F(aB) d'));
    expect(relay.writes.every(write => !JSON.stringify(write).includes('href'))).toBe(true);
  });
  it('a deletion for good wins over an offline browser, and one closed elsewhere is not reopened by new facts', async () => {
    const a = page(), b = page();
    a.open('a', 'b'); await a.sync(); await b.sync();
    b.change({ type: 'createFolder', folder: 'f', name: 'F', tabs: [key('a')] }, { type: 'refresh', tab: { ...tab('b'), title: 'B' } });
    a.change({ type: 'delete', keys: [key('a')] }, { type: 'close', keys: [key('b')] });
    await a.sync(); await b.sync();
    expect(shape(relay.doc().items)).toBe('F()');
    expect(relay.doc().deleted).toEqual([key('a')]);
    b.open('a');
    expect([b.shown(), b.tabs.isDeleted(key('a')), b.tabs.waiting().length]).toEqual(['F()', true, 0]);
  });
});

describe('a broken connection', () => {
  it('keeps changes through a reload and sends them once it is back', async () => {
    relay.before = Array(3).fill(() => { throw new TypeError('Failed to fetch'); });
    const a = page();
    a.open('a'); await a.sync();
    expect([a.shown(), a.status()]).toEqual(['a', 'offline']);
    const reloaded = page(a.storage);
    expect([reloaded.shown(), reloaded.status(), reloaded.tabs.browserId === a.tabs.browserId]).toEqual(['a', 'loading', true]);
    relay.before = [];
    await reloaded.sync();
    expect([shape(relay.doc().items), reloaded.status()]).toEqual(['a', 'synced']);
  });
  it('repeats a write whose answer was lost under its own name, so what others did since stays', async () => {
    const a = page(), b = page();
    await a.sync();
    relay.after = [() => { throw new TypeError('Failed to fetch'); }];
    a.open('a'); await a.sync();
    expect([a.status(), shape(relay.doc().items)]).toEqual(['offline', 'a']);
    await b.sync(); b.change({ type: 'close', keys: [key('a')] }); await b.sync();
    const again = page(a.storage); await again.sync();
    expect([again.shown(), shape(relay.doc().items), again.tabs.waiting().length, again.tabs.sent()]).toEqual(['', '', 0, null]);
    expect(relay.writes.filter(write => write.operationId === relay.writes[0]!.operationId)).toHaveLength(2);
  });
  it('keeps what storage has no room for, for the visit', async () => {
    const a = page(); await a.sync();
    a.storage.setItem = () => { throw new DOMException('full', 'QuotaExceededError'); };
    a.open('a'); expect(a.shown()).toBe('a');
    await a.sync();
    expect([shape(relay.doc().items), a.shown(), a.status()]).toEqual(['a', 'a', 'synced']);
  });
  it('keeps the tabs of a relay without tab sync, as few changes however long it takes', async () => {
    relay.before = Array(2).fill(() => { throw error(404); });
    const a = page();
    for (let at = 0; at < 120; at++) a.change({ type: 'open', tab: tab('a'), after: null }, { type: 'close', keys: [key('a')] });
    a.open('b'); await a.sync();
    expect([a.status(), a.shown(), a.tabs.waiting().length]).toEqual(['unavailable', 'b', 1]);
    relay.before = []; await a.sync();
    expect([a.status(), shape(relay.doc().items)]).toEqual(['synced', 'b']);
  });
});

describe('two windows of one browser', () => {
  it('both keep what they changed in the same instant', async () => {
    const a = page(), b = page(a.storage);
    a.open('a'); b.open('b');
    a.inPage(() => a.tabs.load());
    expect(a.shown().split(' ').sort()).toEqual(['a', 'b']);
    await a.sync();
    b.inPage(() => b.tabs.load());
    expect([b.shown(), b.tabs.waiting().length]).toEqual([a.shown(), 0]);
  });
  it('drop an answer that comes late, but count its changes as arrived; a relay put back to an older state holds', async () => {
    relay.set({ items: [tab('a')] });
    const a = page(), b = page(a.storage);
    await a.sync(); a.open('b');
    // No Web Lock: while A's answer is under way, another browser writes and B reads it.
    relay.after = [async () => { relay.after = []; relay.set({ items: [...relay.doc().items, tab('c')] }); await b.engine.read(); }];
    await a.sync();
    expect([a.shown(), a.tabs.revision(), a.tabs.waiting().length]).toEqual(['a b c', 3, 0]);
    relay.set({ items: [tab('z')], revision: 1 }); await a.sync();
    expect([a.shown(), a.tabs.revision()]).toEqual(['z', 1]);
  });
});

describe('another account', () => {
  it('neither sees nor sends these tabs, and no request is made with its session', async () => {
    const a = page(); a.open('a');
    observeSessionActor('relay:bob'); relay.user = 'bob';
    await a.sync();
    expect([relay.calls, a.status(), page(a.storage, 'bob').shown()]).toEqual([[], 'offline', '']);
    // The session changed on its way: the relay answers for somebody else.
    observeSessionActor('relay:ann'); await a.sync();
    expect([relay.docs.size, a.shown(), a.tabs.waiting().length]).toEqual([0, 'a', 1]);
    await a.inPage(() => expect(a.layouts.history()).rejects.toMatchObject({ reason: 'account' }));
  });
});

it('pauses a write over the limit, still follows the others, and goes on once it differs', async () => {
  const a = page(); await a.sync();
  relay.before = [() => { throw error(422); }];
  a.open('a'); await a.sync();
  expect(a.engine.state()).toEqual({ status: 'pending', full: true });
  relay.calls = []; await a.sync();
  expect([relay.calls, a.shown()]).toEqual([['GET'], 'a']);
  a.open('b'); await a.sync();
  expect([a.engine.state(), shape(relay.doc().items)]).toEqual([{ status: 'synced', full: false }, 'a b']);
});

describe('a browser that keeps its loose tabs to itself', () => {
  it('starts from what it shows once, keeps its backup when it follows the account again, and stays empty when emptied', async () => {
    const a = page(), b = page();
    a.open('a', 'b'); a.change({ type: 'createFolder', folder: 'f', name: 'F', tabs: [key('b')] }); await a.sync(); await b.sync();
    b.inPage(() => b.tabs.setMode('independent')); b.open('c'); b.change({ type: 'close', keys: [key('a')] }); await b.sync();
    expect([b.shown(), shape(relay.doc().items), shape(relay.doc().browsers[b.tabs.browserId]!)]).toEqual(['F(b) c', 'a F(b)', 'c']);
    b.inPage(() => b.tabs.setMode('shared')); expect(b.shown()).toBe('a F(b)');
    b.inPage(() => b.tabs.setMode('independent')); expect(b.shown()).toBe('F(b) c');
    b.change({ type: 'close', keys: [key('c')] });
    b.inPage(() => { b.tabs.setMode('shared'); b.tabs.setMode('independent'); });
    expect(b.shown()).toBe('F(b)');
  });
  it('keeps threads of a folder ungrouped elsewhere, and its own when the relay made room', async () => {
    const a = page(), b = page();
    a.open('a', 'b'); a.change({ type: 'createFolder', folder: 'f', name: 'F', tabs: [key('b')] }); await a.sync(); await b.sync();
    b.inPage(() => b.tabs.setMode('independent')); await b.sync();
    a.change({ type: 'dissolve', folder: 'f' }); await a.sync(); await b.sync();
    expect(b.shown()).toBe('a b');
    relay.set({ browsers: {} }); await b.sync();
    expect([b.shown(), shape(relay.doc().browsers[b.tabs.browserId]!)]).toEqual(['a b', 'a b']);
  });
  it('finds another browser\'s backup again: only what it can open and does not show', async () => {
    relay.set({ items: [{ folder: 'f', name: 'F', tabs: [tab('f')] }], deleted: [key('d')], browsers: { old: ['a', 'd', 'f', 'x'].map(name => tab(name)).concat(tab('s', 'theirs')), none: [tab('f')] } });
    noteOwnDevices([], 'relay:ann');
    relay.device = path => {
      if (path.includes('theirs')) throw error(403, 'Forbidden');
      if (path.includes('/threads?')) return [{ id: key('a').slice(4) }];
      throw error(404, 'thread not found');
    };
    const b = page(); b.inPage(() => b.tabs.setMode('independent')); await b.sync();
    expect(await b.layouts.otherBackups()).toEqual([{ id: 'old', count: 1, preview: 'a' }]);
    expect(await b.layouts.importBackup('old')).toBe(1);
    expect(b.shown()).toBe('F(f) a');
    expect(await b.layouts.importBackup('old')).toBe(0);
  });
});

describe('an earlier layout', () => {
  it('comes back as a change of its own, without threads deleted since', async () => {
    const a = page(); a.open('a', 'b'); await a.sync();
    a.change({ type: 'delete', keys: [key('b')] }, { type: 'createFolder', folder: 'f', name: 'F', tabs: [key('a')] }); await a.sync();
    const list = await a.layouts.history();
    expect(list.map(({ revision, count }) => [revision, count])).toEqual([[1, 1]]);
    await a.layouts.restore(1);
    expect([a.shown(), shape(relay.doc().items), relay.doc().revision]).toEqual(['a', 'a', 3]);
  });
  it.each(['seen here', 'not seen yet'])('is refused when the tabs changed since the list was read (%s)', async seen => {
    const a = page(); a.open('a'); await a.sync(); a.open('b'); await a.sync();
    await a.layouts.history();
    relay.set({ items: [tab('z')] });
    if (seen === 'seen here') await a.sync();
    await expect(a.layouts.restore(1)).rejects.toMatchObject({ reason: 'changed' });
    await a.sync();
    expect([shape(relay.doc().items), a.shown()]).toEqual(['z', 'z']);
  });
  it('of an independent browser leaves the shared loose tabs and the other browsers alone', async () => {
    const a = page(); a.inPage(() => a.tabs.setMode('independent'));
    relay.set({ items: [tab('s'), { folder: 'f', name: 'F', tabs: [tab('a')] }], browsers: { other: [tab('o')], [a.tabs.browserId]: [tab('x')] } });
    relay.set({ items: [tab('t'), { folder: 'g', name: 'G', tabs: [tab('b')] }], browsers: { other: [tab('p')], [a.tabs.browserId]: [tab('y')] } });
    await a.sync(); await a.layouts.history(); await a.layouts.restore(1);
    const doc = relay.doc();
    expect([shape(doc.items), shape(doc.browsers[a.tabs.browserId]!), shape(doc.browsers.other!)]).toEqual(['t b F(a)', 'x', 'p']);
  });
});

describe('tabs kept before they belonged to an account', () => {
  it('join only when they are this account\'s; the old list stays, and what was closed since does not come back', async () => {
    const a = page(), href = '/x', kept = (name: string, device?: string) => ({ ...tab(name, device), href });
    const old = JSON.stringify({ items: [kept('a'), { folder: 'f', name: 'F', tabs: [kept('b'), kept('t', 'theirs')] }, { folder: 'e', name: 'Empty', tabs: [] }] });
    a.storage.setItem(OPEN_TABS_KEY, old);
    a.storage.setItem(LEGACY_OPEN_TABS_KEY, JSON.stringify([{ ...kept('c'), files: [{ thread: '/t', path: 'p' }] }]));
    await a.sync(); expect([a.shown(), a.inPage(() => a.tabs.legacyCount())]).toEqual(['', 5]);
    a.inPage(() => a.tabs.takeLegacy(name => name.startsWith('mac:')));
    await a.sync();
    expect([a.shown(), a.inPage(() => a.tabs.legacyCount()), a.tabs.filesOf(key('c'))]).toEqual(['a F(b) c', 2, [{ thread: '/t', path: 'p' }]]);
    expect(JSON.stringify(relay.writes)).not.toContain('theirs');
    a.change({ type: 'close', keys: [key('a')] }, { type: 'dissolve', folder: 'f' });
    relay.device = () => { throw error(403); };
    expect(await a.inPage(() => a.layouts.importLegacy())).toEqual({ imported: 0, left: 1 });
    relay.device = () => [{ id: key('t').slice(4) }];
    expect(await a.inPage(() => a.layouts.importLegacy())).toEqual({ imported: 1, left: 0 });
    expect(a.shown()).toBe('b c Empty() t');
    expect(a.storage.getItem(OPEN_TABS_KEY)).toBe(old);
  });
});

it('reads the account\'s tabs on coming back and at intervals, and sends a change soon after it', async () => {
  vi.useFakeTimers();
  const a = page(), stop = a.engine.start();
  await vi.advanceTimersByTimeAsync(50); expect(relay.calls).toEqual(['GET']);
  relay.set({ items: [tab('a')] });
  await vi.advanceTimersByTimeAsync(16_000); expect(a.shown()).toBe('a');
  relay.set({ items: [tab('b')] }); window.dispatchEvent(new Event('focus'));
  await vi.advanceTimersByTimeAsync(20); expect(a.shown()).toBe('b');
  a.open('c'); await vi.advanceTimersByTimeAsync(500); expect(shape(relay.doc().items)).toBe('b c');
  stop(); relay.calls = []; await vi.advanceTimersByTimeAsync(60_000); expect(relay.calls).toEqual([]);
});
