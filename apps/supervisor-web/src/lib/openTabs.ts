/**
 * The open tabs of this browser and the folders they are kept in.
 *
 * The strip is a list of items: a conversation, or a folder holding
 * conversations (one level). A conversation is named by its root thread's key
 * (`device:thread`), so it stays in its folder whatever its title, workspace or
 * agent threads become, and a folder may hold conversations of any device.
 */
export const OPEN_TABS_KEY = 'pockymoe.open-tabs.v2';
/** What earlier versions saved (an array of tabs, no folders). Read, never written. */
export const LEGACY_OPEN_TABS_KEY = 'pockymoe.open-tabs.v1';
export const OPEN_FILES_LIMIT = 20;
export const FOLDER_KEY_PREFIX = 'folder:';

/** A file open as a tab: `thread` is the conversation it was opened from (the tab's own or one of its agents'). */
export interface OpenFileTab { thread: string; path: string }
/** A conversation open as a tab, as last seen (it may be on another device). */
export interface OpenTab { key: string; title: string; subtitle: string; href: string; agent?: string;
  /** Files opened from it as tabs of their own, in order. */
  files?: OpenFileTab[] }
/** The strip's shape, for the tabs of this browser and for the account's (`tabIntents.ts`). */
export interface TabFolder<T> { folder: string; name: string; tabs: T[] }
export type TabItem<T> = T | TabFolder<T>;
export type OpenTabFolder = TabFolder<OpenTab>;
export type OpenTabItem = TabItem<OpenTab>;
interface Keyed { key: string }
export interface OpenTabsState {
  items: OpenTabItem[];
  /** The legacy list's keys already taken over: closing one here never brings it back. */
  legacy: string[];
}

export const isFolder = <T extends Keyed>(item: TabItem<T>): item is TabFolder<T> => 'folder' in item;
/** An item's key in the strip's order; a folder's cannot be mistaken for a thread's. */
export const itemKey = <T extends Keyed>(item: TabItem<T>) => isFolder(item) ? FOLDER_KEY_PREFIX + item.folder : item.key;
export const allTabs = <T extends Keyed>(items: readonly TabItem<T>[]): T[] => items.flatMap(item => isFolder(item) ? item.tabs : [item]);

// Changes. Each returns the list it was given when there is nothing to change,
// and may run twice on the way to storage, so running it again changes nothing.

/** Changes or, with null, drops every tab, wherever it is. */
export function mapTabs<T extends Keyed>(items: TabItem<T>[], change: (tab: T) => T | null): TabItem<T>[] {
  let changed = false;
  const apply = (tab: T) => {
    const next = change(tab);
    if (next !== tab) changed = true;
    return next ? [next] : [];
  };
  const next = items.flatMap((item): TabItem<T>[] => {
    if (!isFolder(item)) return apply(item);
    const tabs = item.tabs.flatMap(apply);
    return [tabs.length === item.tabs.length && tabs.every((tab, at) => tab === item.tabs[at]) ? item : { ...item, tabs }];
  });
  return changed ? next : items;
}
export const closeTabs = <T extends Keyed>(items: TabItem<T>[], keys: readonly string[]) => mapTabs(items, tab => keys.includes(tab.key) ? null : tab);

/** Adds a conversation after the one that was active: beside that one's folder when it is in one, never inside. */
export function addTab<T extends Keyed>(items: TabItem<T>[], tab: T, afterKey: string | null): TabItem<T>[] {
  if (allTabs(items).some(other => other.key === tab.key)) return items;
  const at = items.findIndex(item => isFolder(item) ? item.tabs.some(other => other.key === afterKey) : item.key === afterKey);
  return at < 0 ? [...items, tab] : [...items.slice(0, at + 1), tab, ...items.slice(at + 1)];
}
/** Puts the items it names (folder and thread keys) in this order, in the places they
    hold now; one it does not name (opened elsewhere meanwhile) stays where it is. */
export function reorderItems<T extends Keyed>(items: TabItem<T>[], keys: readonly string[]): TabItem<T>[] {
  const rank = new Map(keys.map((key, at) => [key, at]));
  const named = items.filter(item => rank.has(itemKey(item))).sort((a, b) => rank.get(itemKey(a))! - rank.get(itemKey(b))!);
  const next = items.map(item => rank.has(itemKey(item)) ? named.shift()! : item);
  return next.every((item, at) => item === items[at]) ? items : next;
}
/** Makes a folder; with conversations, it takes the place of the first still open and holds them all, in order. */
export function createFolder<T extends Keyed>(items: TabItem<T>[], folder: string, name: string, ...tabKeys: (string | undefined)[]): TabItem<T>[] {
  if (items.some(item => isFolder(item) && item.folder === folder)) return items;
  const [tabKey, ...others] = tabKeys.filter((key): key is string => allTabs(items).some(tab => tab.key === key));
  return others.reduce((next, key) => moveTab(next, key, folder), folderAround(items, folder, name, tabKey));
}
function folderAround<T extends Keyed>(items: TabItem<T>[], folder: string, name: string, tabKey: string | undefined): TabItem<T>[] {
  const at = items.findIndex(item => isFolder(item) ? item.tabs.some(tab => tab.key === tabKey) : item.key === tabKey);
  const holder = items[at];
  if (!holder) return [...items, { folder, name, tabs: [] }];
  if (!isFolder(holder)) return items.map(item => item === holder ? { folder, name, tabs: [holder] } : item);
  return [...items.slice(0, at), { ...holder, tabs: holder.tabs.filter(tab => tab.key !== tabKey) },
    { folder, name, tabs: holder.tabs.filter(tab => tab.key === tabKey) }, ...items.slice(at + 1)];
}
/** Moves a conversation to the end of a folder, or (null) out, right after the folder it was in. */
export function moveTab<T extends Keyed>(items: TabItem<T>[], tabKey: string, folder: string | null): TabItem<T>[] {
  const from = items.find(item => isFolder(item) ? item.tabs.some(tab => tab.key === tabKey) : item.key === tabKey);
  const tab = allTabs(items).find(other => other.key === tabKey);
  if (!from || !tab || (isFolder(from) ? from.folder === folder : folder === null)) return items;
  if (folder !== null && !items.some(item => isFolder(item) && item.folder === folder)) return items;
  return items.flatMap((item): TabItem<T>[] => {
    if (item === tab) return [];
    if (!isFolder(item)) return [item];
    if (item === from) {
      const rest = { ...item, tabs: item.tabs.filter(other => other !== tab) };
      return folder === null ? [rest, tab] : [rest];
    }
    return [item.folder === folder ? { ...item, tabs: [...item.tabs, tab] } : item];
  });
}
export function renameFolder<T extends Keyed>(items: TabItem<T>[], folder: string, name: string): TabItem<T>[] {
  return items.some(item => isFolder(item) && item.folder === folder && item.name !== name)
    ? items.map(item => isFolder(item) && item.folder === folder ? { ...item, name } : item) : items;
}
/** Takes a folder away and leaves its conversations open in its place. */
export function dissolveFolder<T extends Keyed>(items: TabItem<T>[], folder: string): TabItem<T>[] {
  return items.some(item => isFolder(item) && item.folder === folder)
    ? items.flatMap(item => isFolder(item) && item.folder === folder ? item.tabs : [item]) : items;
}

// Storage.
type Items = OpenTabItem[];
interface Stored extends OpenTabsState {
  /** The latest changes this list includes, whichever window made them. */
  ops: string[];
}
const OPS_KEPT = 30;
/** A change another window could still overwrite: it is made again once if a save without it arrives. */
interface Change { id: string; at: number; update: (items: Items) => Items }
const CHANGE_AT_RISK_MS = 5000;
interface TabList { value: Stored; raw: string | null; legacyRaw: string | null; pending: Change[]; unsaved: boolean; listeners: Set<() => void> }

const isObject = (value: unknown): value is Record<string, unknown> => !!value && typeof value === 'object';
const isOpenFile = (file: unknown): file is OpenFileTab => isObject(file) && typeof file.thread === 'string' && typeof file.path === 'string';
/** Rebuilt from the fields a tab has, so nothing else in storage (a damaged
    `files`, a stray `folder`) reaches the strip. Null without a usable identity. */
function readTab(value: unknown): OpenTab | null {
  if (!isObject(value) || typeof value.key !== 'string' || !value.key || typeof value.href !== 'string' || typeof value.title !== 'string') return null;
  const files = Array.isArray(value.files) ? value.files.filter(isOpenFile).slice(0, OPEN_FILES_LIMIT).map(({ thread, path }) => ({ thread, path })) : [];
  return {
    key: value.key, title: value.title, subtitle: typeof value.subtitle === 'string' ? value.subtitle : '', href: value.href,
    ...(typeof value.agent === 'string' && value.agent ? { agent: value.agent } : {}),
    ...(files.length ? { files } : {}),
  };
}
const strings = (value: unknown) => Array.isArray(value) ? value.filter((entry): entry is string => typeof entry === 'string') : [];
function parse(raw: string | null, legacyRaw: string | null): Stored {
  const json = (text: string | null): unknown => { try { return JSON.parse(text ?? 'null'); } catch { return null; } };
  const saved = json(raw);
  const seen = new Set<string>(), folders = new Set<string>();
  const unique = (values: unknown[]) => values.flatMap(value => {
    const tab = readTab(value);
    if (!tab || seen.has(tab.key)) return [];
    seen.add(tab.key);
    return [tab];
  });
  const items = (isObject(saved) && Array.isArray(saved.items) ? saved.items : []).flatMap((item: unknown): OpenTabItem[] => {
    if (!isObject(item) || typeof item.folder !== 'string' || !item.folder) return unique([item]);
    const tabs = unique(Array.isArray(item.tabs) ? item.tabs : []);
    // Two folders under one id would be one drag and one menu: keep the first's identity.
    if (folders.has(item.folder)) return tabs;
    folders.add(item.folder);
    return [{ folder: item.folder, name: typeof item.name === 'string' ? item.name : '', tabs }];
  });
  // A page of the version before still open keeps adding to its own list: what it
  // opened since joins here. What was already taken over is not added again.
  const taken = isObject(saved) ? strings(saved.legacy) : [];
  const old = json(legacyRaw);
  const before = (Array.isArray(old) ? old : []).flatMap(value => readTab(value) ?? []);
  return {
    items: [...items, ...unique(before.filter(tab => !taken.includes(tab.key)))],
    legacy: [...new Set([...taken, ...before.map(tab => tab.key)])],
    ops: isObject(saved) ? strings(saved.ops) : [],
  };
}

const lists = new Map<string, TabList>();
const legacyKeyOf = (key: string) => key.replace(OPEN_TABS_KEY, LEGACY_OPEN_TABS_KEY);
const read = (key: string) => { try { return localStorage.getItem(key); } catch { return null; } };
const randomId = () => Array.from(crypto.getRandomValues(new Uint8Array(6)), byte => byte.toString(16).padStart(2, '0')).join('');

/**
 * The list of one browser scope, shared by every navigation on the page (the
 * thread page, the workspace list, the map) and saved the moment it changes: a
 * page that unmounts right after a deletion, or a list that is not on screen,
 * cannot keep or bring back a tab another one removed.
 */
function tabList(key: string): TabList {
  let list = lists.get(key);
  if (!list) {
    const raw = read(key), legacyRaw = read(legacyKeyOf(key));
    list = { value: parse(raw, legacyRaw), raw, legacyRaw, pending: [], unsaved: false, listeners: new Set() };
    lists.set(key, list);
  }
  return list;
}
function save(key: string, list: TabList) {
  const raw = JSON.stringify({ version: 2, ...list.value });
  try { localStorage.setItem(key, raw); list.raw = raw; list.unsaved = false; }
  catch { list.unsaved = true; /* Tabs still hold for this visit. */ }
}
function make(list: TabList, change: Change) {
  const items = change.update(list.value.items);
  if (items === list.value.items) return false;
  list.value = { ...list.value, items, ops: [...list.value.ops.filter(id => id !== change.id), change.id].slice(-OPS_KEPT) };
  return true;
}
/**
 * Takes in what is stored now; the list kept here stays when storage did not
 * take the last save. True when it has to be saved again.
 *
 * Two windows that save in the same instant: the later save does not know the
 * earlier change. Its list says so, and the window that lost a change makes it
 * again. The change keeps its name, so both end with the same list.
 */
function refresh(key: string, list: TabList) {
  if (list.unsaved) return false;
  const raw = read(key), legacyRaw = read(legacyKeyOf(key));
  if (raw === list.raw && legacyRaw === list.legacyRaw) return false;
  list.raw = raw; list.legacyRaw = legacyRaw;
  list.value = parse(raw, legacyRaw);
  // A list no window saved (site data cleared) lost nothing: it was replaced on purpose.
  const lost = list.value.ops.length === 0 ? [] : list.pending.filter(change => !list.value.ops.includes(change.id) && Date.now() - change.at < CHANGE_AT_RISK_MS);
  list.pending = [];
  return lost.map(change => make(list, change)).some(Boolean);
}
const tell = (list: TabList) => list.listeners.forEach(listener => listener());

/** What this browser kept before its tabs belonged to an account. Read only: it says nothing of whose they are. */
export function readBrowserTabs(key = OPEN_TABS_KEY) {
  const raw = read(key), legacyRaw = read(legacyKeyOf(key));
  return { source: `${raw}\n${legacyRaw}`, items: () => parse(raw, legacyRaw).items };
}

/** The items open now. The same array until something changes. */
export const openTabItems = (key: string): OpenTabItem[] => tabList(key).value.items;

/**
 * Changes the list as every window of this browser last left it, not as this
 * page last saw it, so a window left open for days never puts its old list back.
 */
export function updateOpenTabs(key: string, update: (items: Items) => Items) {
  const list = tabList(key), before = list.value;
  const remade = refresh(key, list);
  const change: Change = { id: randomId(), at: Date.now(), update };
  const made = make(list, change);
  if (made) list.pending = [...list.pending, change].slice(-8);
  if (made || remade) save(key, list);
  if (list.value !== before) tell(list);
}
/** Picks up what another window saved. */
export function reloadOpenTabs(key: string) {
  const list = tabList(key), before = list.value;
  if (refresh(key, list)) save(key, list);
  if (list.value !== before) tell(list);
}
function onStorage(event: StorageEvent) {
  if (event.storageArea && event.storageArea !== localStorage) return;
  for (const key of lists.keys()) {
    if (event.key !== null && event.key !== key && event.key !== legacyKeyOf(key)) continue;
    reloadOpenTabs(key);
  }
}
let listening = false;
export function subscribeOpenTabs(key: string, listener: () => void) {
  if (!listening) { listening = true; window.addEventListener('storage', onStorage); }
  const list = tabList(key);
  list.listeners.add(listener);
  return () => { list.listeners.delete(listener); };
}
export const newFolderId = randomId;
