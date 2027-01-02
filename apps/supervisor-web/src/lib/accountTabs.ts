/**
 * The open tabs of one relay account in this browser: the account's tabs as last
 * read, the changes made here that it has not confirmed, and what only this
 * browser knows (addresses, open files, tabs of local threads, where things stand).
 *
 * Everything is kept under the account's own keys, so signing in as somebody else
 * neither shows nor sends these tabs. Each change is an entry of its own in
 * localStorage: two windows that change something in the same instant write two
 * entries, and a page closed right after a change has already saved it. What the
 * strip shows is always the account's tabs with the waiting changes made on them.
 * `tabSyncEngine.ts` talks to the relay.
 */
import { randomUuid } from './randomUuid';
import { allTabs, isFolder, itemKey, OPEN_FILES_LIMIT, readBrowserTabs, FOLDER_KEY_PREFIX, type OpenFileTab, type OpenTab, type OpenTabItem } from './openTabs';
import { threadHref } from './relayRoutes';
import { applyIntent, cloudIntent, cloudItems, deletedSet, foldIntent, intentsBetween, isCloudKey, type CloudItem, type CloudState, type CloudTab, type TabIntent } from './tabIntents';

export type TabSyncMode = 'shared' | 'independent';
export interface CloudDocument { userId: string; revision: number; items: CloudItem[]; deleted: string[]; browsers: Record<string, CloudTab[]> }
/** The account's tabs as last read, with the changes they are known to include:
    an entry still in storage after that (a page closed in between) is not made again. */
interface Base { document: CloudDocument; applied: string[] }
/** A change of this browser the account has not confirmed. `own`: made while the browser kept its loose tabs to itself. */
export interface Waiting { id: string; own: boolean; intent: TabIntent }
/** What only this browser knows. */
interface Layer {
  /** The strip's order here: where local tabs, and an independent browser's own, stand among the rest. */
  order: string[];
  local: { tab: OpenTab; folder: string | null }[];
  files: Record<string, OpenFileTab[]>;
}
/** A write on its way: repeated under the same name until its answer arrives. */
export interface SentWrite { changes: string[]; body: Record<string, unknown> & { operationId: string } }

const PREFIX = 'pockymoe.account-tabs.v1';
const DELETED_KEPT = 3000;
/** More waiting changes than this (a relay without tab sync, weeks offline) are kept as their sum. */
const WAITING_LIMIT = 200;
/** What the relay takes of deletions in one write (`MAX_DELETED` in `workbench_tabs.rs`). */
export const DELETIONS_PER_WRITE = 1000;
/** Conversations not in the strip whose open files are kept: an independent browser's while
    it follows the account, and one read on after its tab was closed elsewhere. */
const UNLISTED_FILES_LIMIT = 200;

const isObject = (value: unknown): value is Record<string, unknown> => !!value && typeof value === 'object' && !Array.isArray(value);
const strings = (value: unknown) => Array.isArray(value) ? value.filter((entry): entry is string => typeof entry === 'string') : [];
function readTabs(value: unknown, seen: Set<string>): CloudTab[] {
  return (Array.isArray(value) ? value : []).flatMap(tab => {
    if (!isObject(tab) || typeof tab.key !== 'string' || typeof tab.title !== 'string' || !isCloudKey(tab.key) || seen.has(tab.key)) return [];
    seen.add(tab.key);
    return [{ key: tab.key, title: tab.title, subtitle: typeof tab.subtitle === 'string' ? tab.subtitle : '', ...(typeof tab.agent === 'string' && tab.agent ? { agent: tab.agent } : {}) }];
  });
}
/** The tabs of an answer or of storage, rebuilt from the fields they have. */
export function readCloudItems(value: unknown): CloudItem[] {
  const seen = new Set<string>(), folders = new Set<string>();
  return (Array.isArray(value) ? value : []).flatMap((item): CloudItem[] => {
    if (!isObject(item) || typeof item.folder !== 'string' || !item.folder) return readTabs([item], seen);
    const tabs = readTabs(item.tabs, seen);
    if (folders.has(item.folder)) return tabs;
    folders.add(item.folder);
    return [{ folder: item.folder, name: typeof item.name === 'string' ? item.name : '', tabs }];
  });
}
export const readBrowsers = (value: unknown): Record<string, CloudTab[]> =>
  isObject(value) ? Object.fromEntries(Object.entries(value).map(([id, tabs]) => [id, readTabs(tabs, new Set())])) : {};
/** Null for anything but the account's tabs: a relay from before them may answer something else. */
export function readDocument(value: unknown): CloudDocument | null {
  if (!isObject(value) || typeof value.userId !== 'string' || !Number.isSafeInteger(value.revision) || !Array.isArray(value.items)) return null;
  return { userId: value.userId, revision: value.revision as number, items: readCloudItems(value.items), deleted: strings(value.deleted), browsers: readBrowsers(value.browsers) };
}

const json = (raw: string | null): unknown => { try { return JSON.parse(raw ?? 'null'); } catch { return null; } };
const deviceOf = (key: string) => key.slice(0, key.indexOf(':'));
const idOf = (key: string) => key.slice(key.indexOf(':') + 1);
const isOpenFile = (file: unknown): file is OpenFileTab => isObject(file) && typeof file.thread === 'string' && typeof file.path === 'string';
function readLayer(raw: string | null): Layer {
  const value = json(raw);
  if (!isObject(value)) return { order: [], local: [], files: {} };
  const seen = new Set<string>();
  return {
    order: strings(value.order),
    local: (Array.isArray(value.local) ? value.local : []).flatMap(entry => {
      const tab = isObject(entry) ? entry.tab : null;
      if (!isObject(tab) || typeof tab.key !== 'string' || typeof tab.href !== 'string' || typeof tab.title !== 'string' || isCloudKey(tab.key) || seen.has(tab.key)) return [];
      seen.add(tab.key);
      return [{ folder: isObject(entry) && typeof entry.folder === 'string' ? entry.folder : null,
        tab: { key: tab.key, title: tab.title, subtitle: typeof tab.subtitle === 'string' ? tab.subtitle : '', href: tab.href, ...(typeof tab.agent === 'string' && tab.agent ? { agent: tab.agent } : {}) } }];
    }),
    files: isObject(value.files) ? Object.fromEntries(Object.entries(value.files).flatMap(([key, files]) => {
      const kept = (Array.isArray(files) ? files : []).filter(isOpenFile).slice(-OPEN_FILES_LIMIT).map(({ thread, path }) => ({ thread, path }));
      return kept.length ? [[key, kept]] : [];
    })) : {},
  };
}

/** The strip: the account's items in their order, and this browser's own among them where they stood here. */
function compose(state: CloudState, layer: Layer, mode: TabSyncMode): OpenTabItem[] {
  const filesOf = (key: string) => layer.files[key]?.length ? { files: layer.files[key] } : {};
  const shown = (tab: CloudTab): OpenTab => ({ ...tab, href: threadHref(idOf(tab.key), deviceOf(tab.key)), ...filesOf(tab.key) });
  const local = layer.local.map(({ tab, folder }) => ({ folder, tab: { ...tab, ...filesOf(tab.key) } }));
  const folders = new Set(state.items.flatMap(item => isFolder(item) ? [item.folder] : []));
  const filed = new Set(state.items.flatMap(item => isFolder(item) ? item.tabs.map(tab => tab.key) : []));
  const items = (mode === 'shared' ? state.items : state.items.filter(item => isFolder(item))).map((item): OpenTabItem => isFolder(item)
    ? { ...item, tabs: [...item.tabs.map(shown), ...local.filter(entry => entry.folder === item.folder).map(entry => entry.tab)] } : shown(item));
  const rank = new Map(layer.order.map((key, at) => [key, at]));
  const mine = [
    ...(mode === 'shared' ? [] : (state.own ?? []).filter(tab => !filed.has(tab.key)).map(shown)),
    ...local.filter(entry => !entry.folder || !folders.has(entry.folder)).map(entry => entry.tab),
  ].map((tab, at) => ({ tab, at, rank: rank.get(tab.key) ?? Number.MAX_SAFE_INTEGER })).sort((a, b) => a.rank - b.rank || a.at - b.at);
  for (const { tab, rank: place } of mine) {
    if (place === Number.MAX_SAFE_INTEGER) { items.push(tab); continue; }
    // After the nearest item that stood before it here; first when none did.
    let before = -1, best = -1;
    items.forEach((item, at) => { const other = rank.get(itemKey(item)) ?? -1; if (other < place && other > best) { best = other; before = at; } });
    items.splice(before + 1, 0, tab);
  }
  return items;
}

const keysOf = (items: readonly OpenTabItem[]) => new Set(allTabs(items).map(tab => tab.key));

/** One account's tabs in this page; every window of the browser has its own over the same storage. */
export class AccountTabs {
  private readonly prefix: string;
  private base: Base | null = null;
  private layer: Layer = readLayer(null);
  private changes: Waiting[] = [];
  private state: CloudState = { items: [], own: null, deleted: [] };
  private view: OpenTabItem[] = [];
  private viewText = '[]';
  private modeNow: TabSyncMode = 'shared';
  /** What is read from storage now; each part is only parsed again when it differs. */
  private raw: { base?: string | null; layer?: string | null; mode?: string | null; changes?: string } = {};
  private sentRead: { raw: string | null; write: SentWrite | null } = { raw: null, write: null };
  /** What storage did not take (full, or turned off): it holds for this visit. */
  private readonly unsaved = new Map<string, string | null>();
  private lastChangeAt = 0;
  private readonly listeners = new Set<() => void>();
  readonly browserId: string;

  constructor(readonly userId: string) {
    this.prefix = `${PREFIX}:${encodeURIComponent(userId)}:`;
    const id = this.get('browser');
    if (!id) this.set('browser', randomUuid());
    this.browserId = this.get('browser')!;
    this.load();
  }

  private get(name: string): string | null {
    const unsaved = this.unsaved.get(name);
    if (unsaved !== undefined) return unsaved;
    try { return localStorage.getItem(this.prefix + name); } catch { return null; }
  }
  private set(name: string, value: string | null) {
    try {
      if (value === null) localStorage.removeItem(this.prefix + name); else localStorage.setItem(this.prefix + name, value);
      this.unsaved.delete(name);
    } catch {
      this.unsaved.set(name, value);
      // Storage that never held it has nothing to take away.
      if (value === null) try { if (localStorage.getItem(this.prefix + name) === null) this.unsaved.delete(name); } catch { this.unsaved.delete(name); }
    }
  }
  private changeNames() {
    const names = new Set<string>();
    try {
      for (let at = 0; at < localStorage.length; at++) {
        const key = localStorage.key(at);
        if (key?.startsWith(`${this.prefix}change:`)) names.add(key.slice(this.prefix.length));
      }
    } catch { /* Storage is off: what this visit holds. */ }
    for (const [name, value] of this.unsaved) if (name.startsWith('change:')) { if (value === null) names.delete(name); else names.add(name); }
    return [...names].sort();
  }

  /** Reads what the windows of this browser last saved. */
  load() {
    const names = this.changeNames();
    const entries = names.map(name => [name, this.get(name)] as const);
    const base = this.get('base'), layer = this.get('layer'), mode = this.get('mode');
    const changes = JSON.stringify(entries), raw = this.raw;
    if (base === raw.base && layer === raw.layer && mode === raw.mode && changes === raw.changes) return;
    this.raw = { base, layer, mode, changes };
    if (base !== raw.base) {
      const saved = json(base);
      const document = isObject(saved) ? readDocument(saved.document) : null;
      this.base = document && document.userId === this.userId ? { document, applied: strings((saved as Record<string, unknown>).applied) } : null;
    }
    if (layer !== raw.layer) this.layer = readLayer(layer);
    this.modeNow = mode === 'independent' ? 'independent' : 'shared';
    const applied = new Set(this.base?.applied);
    this.changes = entries.flatMap(([name, value]) => {
      const change = json(value), id = name.slice('change:'.length);
      if (!isObject(change) || !isObject(change.intent) || applied.has(id)) return [];
      this.lastChangeAt = Math.max(this.lastChangeAt, parseInt(id, 36) || 0);
      return [{ id, own: change.own === true, intent: change.intent as unknown as TabIntent }];
    });
    this.state = this.fold(this.baseState(), this.changes);
    const view = compose(this.state, this.layer, this.modeNow), text = JSON.stringify(view);
    const changed = text !== this.viewText;
    if (changed) { this.view = view; this.viewText = text; }
    this.tell();
  }
  private tell() { for (const listener of [...this.listeners]) listener(); }
  subscribe = (listener: () => void) => { this.listeners.add(listener); return () => { this.listeners.delete(listener); }; };

  /** The account's tabs without this browser's waiting changes. */
  baseState(): CloudState {
    const document = this.base?.document;
    return document ? { items: document.items, own: document.browsers[this.browserId] ?? null, deleted: document.deleted } : { items: [], own: null, deleted: [] };
  }
  fold(state: CloudState, changes: readonly Waiting[]) { return changes.reduce((next, change) => foldIntent(next, change.intent, change.own), state); }

  /** The strip now. The same array until something changes. */
  items = () => this.view;
  current() { return this.state; }
  mode = () => this.modeNow;
  revision() { return this.base?.document.revision ?? null; }
  known() { return this.base !== null; }
  browsers() { return this.base?.document.browsers ?? {}; }
  waiting(): readonly Waiting[] { return this.changes; }
  isDeleted(key: string) { return deletedSet(this.state.deleted).has(key); }
  filesOf(key: string): OpenFileTab[] { return this.layer.files[key] ?? []; }
  ownsStorageKey(key: string | null) { return key === null || key.startsWith(this.prefix); }

  private keep(intent: TabIntent) {
    // In order even when the clock steps back, also after the other windows' changes.
    this.lastChangeAt = Math.max(Date.now(), this.lastChangeAt + 1);
    const id = `${this.lastChangeAt.toString(36).padStart(9, '0')}-${randomUuid().slice(0, 8)}`;
    this.set(`change:${id}`, JSON.stringify({ own: this.modeNow === 'independent', intent }));
  }
  /** Makes a change here at once and keeps what of it concerns the account until the relay has it. */
  change(intent: TabIntent) {
    this.load();
    const make = (tab: CloudTab): OpenTab => ({ ...tab, href: threadHref(idOf(tab.key), deviceOf(tab.key) === 'local' ? null : deviceOf(tab.key)) });
    const before = this.view, after = applyIntent(before, intent, make);
    const shared = cloudIntent(intent);
    if (shared && foldIntent(this.state, shared, this.modeNow === 'independent') !== this.state) {
      // What this one makes pointless need not wait any longer.
      const replaced = (old: TabIntent) => shared.type === 'refresh' ? old.type === 'refresh' && old.tab.key === shared.tab.key
        : (shared.type === 'close' || shared.type === 'delete') && old.type === 'refresh' && shared.keys.includes(old.tab.key);
      const sent = this.sent()?.changes ?? [];
      const last = this.changes.at(-1);
      for (const old of this.changes) {
        if (sent.includes(old.id)) continue;
        if (replaced(old.intent) || (old === last && shared.type === 'reorder' && old.intent.type === 'reorder'
          && old.own === (this.modeNow === 'independent') && old.intent.keys.every(key => shared.keys.includes(key)))) this.set(`change:${old.id}`, null);
      }
      this.keep(shared);
    }
    if (after !== before) {
      const files = { ...this.layer.files };
      if (intent.type === 'close' || intent.type === 'delete') for (const key of intent.keys) delete files[key];
      this.saveLayer({
        order: after.map(itemKey), files,
        local: after.flatMap(item => isFolder(item) ? item.tabs.map(tab => ({ tab, folder: item.folder as string | null })) : [{ tab: item, folder: null }])
          .filter(({ tab }) => !isCloudKey(tab.key)).map(({ tab: { key, title, subtitle, href, agent }, folder }) => ({ tab: { key, title, subtitle, href, ...(agent ? { agent } : {}) }, folder })),
      });
    }
    this.load();
  }
  private saveLayer(layer: Layer) {
    const listed = new Set([...layer.local.map(({ tab }) => tab.key), ...allTabs(this.state.items).map(tab => tab.key), ...(this.state.own ?? []).map(tab => tab.key)]);
    const kept = Object.entries(layer.files).filter(([key]) => !this.isDeleted(key));
    let over = kept.filter(([key]) => !listed.has(key)).length - UNLISTED_FILES_LIMIT;
    // The ones used longest ago come first.
    const text = JSON.stringify({ ...layer, files: Object.fromEntries(kept.filter(([key]) => listed.has(key) || over-- <= 0)) } satisfies Layer);
    if (text !== this.get('layer')) this.set('layer', text);
  }
  setFiles(key: string, update: (files: OpenFileTab[]) => OpenFileTab[]) {
    this.load();
    const before = this.filesOf(key), next = update(before);
    if (next === before) return;
    const files = { ...this.layer.files };
    delete files[key];
    if (next.length) files[key] = next.slice(-OPEN_FILES_LIMIT);
    this.saveLayer({ ...this.layer, files });
    this.load();
  }

  /**
   * Keeping the loose tabs to itself goes back to the ones backed up when this
   * browser did so before, even if it had closed them all; the first time it
   * starts from the ones it shows. Following the account
   * again shows the account's; its own stay backed up.
   */
  setMode(mode: TabSyncMode) {
    this.load();
    if (mode === this.modeNow) return;
    this.set('mode', mode);
    if (mode === 'independent' && this.state.own === null) this.keepOwn(this.state.items.filter((item): item is CloudTab => !isFolder(item)));
    this.load();
  }
  private keepOwn(tabs: CloudTab[]) { this.modeNow = 'independent'; this.keep({ type: 'own', tabs }); }

  // The engine's side.
  sent(): SentWrite | null {
    const raw = this.get('sent');
    if (raw !== this.sentRead.raw) {
      const value = json(raw);
      this.sentRead = { raw, write: isObject(value) && isObject(value.body) && typeof value.body.operationId === 'string' ? { changes: strings(value.changes), body: value.body as SentWrite['body'] } : null };
    }
    return this.sentRead.write;
  }
  setSent(write: SentWrite | null) { this.set('sent', write && JSON.stringify(write)); }
  /** When a window of this browser last began to read the account's tabs; 0 when a clock set back makes that the future. */
  checkedAt() { const at = Number(this.get('checked')) || 0; return at <= Date.now() ? at : 0; }
  /** One window's read is every window's, unless storage had no room for what it read. */
  setChecked(at: number) { if (!this.unsaved.has('base')) this.set('checked', String(at)); }
  drop(ids: readonly string[]) { for (const id of ids) this.set(`change:${id}`, null); this.load(); }

  /**
   * Takes in an answer of the relay, with the changes it includes. `askedAt`: the
   * revision known when it was asked for. Without a Web Lock another window may
   * have taken in a newer answer since; this one is then late, and only says that
   * its changes arrived. One older than what was known already when asking is the
   * relay's own state (restored from a backup) and holds.
   */
  adopt(document: CloudDocument, askedAt: number | null, applied: readonly string[] = []) {
    this.load();
    const old = this.base, before = keysOf(this.view);
    if (old && document.revision < old.document.revision && document.revision >= (askedAt ?? 0)) { if (applied.length) this.drop(applied); return; }
    if (old && old.document.revision === document.revision && !applied.length) return;
    if (this.modeNow === 'independent') this.keepOwnTabs(old, document);
    // An entry left over from the last time goes before its name is forgotten.
    for (const id of old?.applied ?? []) this.set(`change:${id}`, null);
    const deleted = [...new Set([...document.deleted, ...(old?.document.deleted ?? [])])].slice(0, DELETED_KEPT);
    this.set('base', JSON.stringify({ document: { ...document, deleted }, applied: [...applied] } satisfies Base));
    for (const id of applied) this.set(`change:${id}`, null);
    this.load();
    // A conversation another browser closed takes its files here with it.
    const after = keysOf(this.view), gone = Object.keys(this.layer.files).filter(key => before.has(key) && !after.has(key));
    if (gone.length) { this.saveLayer({ ...this.layer, files: Object.fromEntries(Object.entries(this.layer.files).filter(([key]) => !gone.includes(key))) }); this.load(); }
  }
  /** What another browser's change must not take from one that keeps its loose tabs to itself. */
  private keepOwnTabs(old: Base | null, document: CloudDocument) {
    if (!old) return;
    const had = old.document.browsers[this.browserId];
    // The relay keeps the lists of the browsers used last: this one is in use again.
    if (had && !document.browsers[this.browserId]) this.keep({ type: 'own', tabs: this.state.own ?? had });
    // A folder ungrouped elsewhere leaves its threads open here too.
    const filed = new Set(old.document.items.flatMap(item => isFolder(item) ? item.tabs.map(tab => tab.key) : []));
    const own = new Set(this.state.own?.map(tab => tab.key));
    const open = new Set(allTabs(this.state.items).map(tab => tab.key));
    const freed = document.items.filter((item): item is CloudTab => !isFolder(item) && filed.has(item.key) && open.has(item.key) && !own.has(item.key));
    if (freed.length) this.keep({ type: 'import', items: freed });
  }
  /**
   * Many waiting changes become their sum. Those of a write whose answer never
   * came stay as they are, for as long as it takes: the write names them.
   */
  compact(splitOversizedWrite = false) {
    this.load();
    if (!splitOversizedWrite && this.changes.length <= WAITING_LIMIT) return;
    const sent = new Set(this.sent()?.changes), changes = this.changes.filter(change => !sent.has(change.id));
    if (!changes.length || (!splitOversizedWrite && changes.length <= WAITING_LIMIT)) return;
    const intents = intentsBetween(this.fold(this.baseState(), this.changes.filter(change => sent.has(change.id))), this.state);
    const last = changes.at(-1)!, deleted = intents.flatMap(intent => intent.type === 'delete' ? intent.keys : []);
    const sums: TabIntent[] = [{ type: 'batch', intents: intents.filter(intent => intent.type !== 'delete') }];
    // Apart from the rest, each as much as one write may hold.
    for (let at = 0; at < deleted.length; at += DELETIONS_PER_WRITE) sums.push({ type: 'delete', keys: deleted.slice(at, at + DELETIONS_PER_WRITE) });
    // Shared and own changes are both spelled out, so the sum is made the plain way; it sorts right after the last one.
    const names = sums.map((intent, at) => { const name = `change:${last.id}~${at || ''}`; this.set(name, JSON.stringify({ own: false, intent })); return name; });
    // No room for the sum: the changes themselves, which are saved, stay.
    if (names.some(name => this.unsaved.has(name)) && changes.some(change => !this.unsaved.has(`change:${change.id}`))) { for (const name of names) this.set(name, null); this.load(); return; }
    this.drop(changes.map(change => change.id));
  }

  // The tabs this browser kept before they belonged to an account.
  private legacySource = '';
  private legacyItems: OpenTabItem[] = [];
  /** Tabs of the old list not taken over yet. It names no account, so they may be somebody else's. */
  legacy(): OpenTabItem[] {
    const { source, items } = readBrowserTabs(), taken = this.get('legacy');
    const key = `${source}\n${taken}`;
    if (key !== this.legacySource) {
      const done = new Set(strings(json(taken)));
      this.legacySource = key;
      this.legacyItems = items().flatMap((item): OpenTabItem[] => {
        if (!isFolder(item)) return isCloudKey(item.key) && !done.has(item.key) ? [item] : [];
        const tabs = item.tabs.filter(tab => isCloudKey(tab.key) && !done.has(tab.key));
        return tabs.length || (!item.tabs.length && !done.has(itemKey(item))) ? [{ ...item, tabs }] : [];
      });
    }
    return this.legacyItems;
  }
  legacyCount = () => this.legacy().reduce((count, item) => count + (isFolder(item) ? Math.max(1, item.tabs.length) : 1), 0);
  /** Takes over the old tabs `mine` confirms, in their folders; `gone` ones are only marked as seen. The old list stays as it is. */
  takeLegacy(mine: (key: string) => boolean, gone: (key: string) => boolean = () => false, emptyFolders = false) {
    this.load();
    const taken = strings(json(this.get('legacy'))), done = new Set(taken);
    const present = new Set(this.state.items.flatMap(item => isFolder(item) ? [item.folder] : []));
    const items = this.legacy().flatMap((item): OpenTabItem[] => {
      if (!isFolder(item)) return mine(item.key) ? [item] : [];
      const tabs = item.tabs.filter(tab => mine(tab.key));
      if (!tabs.length && !(emptyFolders && !item.tabs.length)) return [];
      // Taken over before and ungrouped since: it does not come back.
      return done.has(FOLDER_KEY_PREFIX + item.folder) && !present.has(item.folder) ? tabs : [{ ...item, tabs }];
    });
    const seen = [...items.flatMap(item => isFolder(item) ? [itemKey(item), ...item.tabs.map(tab => tab.key)] : [item.key]), ...allTabs(this.legacy()).map(tab => tab.key).filter(gone)];
    if (!seen.length) return 0;
    this.change({ type: 'import', items: cloudItems(items) });
    const files = { ...this.layer.files };
    for (const tab of allTabs(items)) if (tab.files?.length && !files[tab.key]) files[tab.key] = tab.files;
    this.saveLayer({ ...this.layer, files });
    this.set('legacy', JSON.stringify([...new Set([...taken, ...seen])]));
    this.load();
    this.tell();
    return allTabs(items).length;
  }
}
