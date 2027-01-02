/**
 * What a reader did to the open tabs, as data. The account's tabs are changed by
 * several browsers at once, some of them offline, so a change is kept as what was
 * meant ("file this there"), never as the list it led to, and is made again on
 * whatever the account holds by then.
 */
import {
  addTab, allTabs, closeTabs, createFolder, dissolveFolder, FOLDER_KEY_PREFIX, isFolder, itemKey, mapTabs, moveTab, renameFolder, reorderItems,
  type TabFolder, type TabItem,
} from './openTabs';
import { isTourDevice } from './tourSandbox/tourDevice';

/** A tab as the account keeps it: no address and no files. `key` is `device:rootThread`. */
export interface CloudTab { key: string; title: string; subtitle: string; agent?: string }
export type CloudItem = TabItem<CloudTab>;

export type TabIntent =
  | { type: 'open'; tab: CloudTab; after: string | null }
  /** The conversation's name, place and agent as known now. Never opens it. */
  | { type: 'refresh'; tab: CloudTab }
  | { type: 'close'; keys: string[] }
  /** Its device confirmed the thread is gone for good. */
  | { type: 'delete'; keys: string[] }
  | { type: 'reorder'; keys: string[] }
  | { type: 'createFolder'; folder: string; name: string; tabs: string[] }
  | { type: 'move'; key: string; folder: string | null }
  | { type: 'rename'; folder: string; name: string }
  | { type: 'dissolve'; folder: string }
  /** Tabs kept elsewhere join these. What is filed here already stays where it is. */
  | { type: 'import'; items: CloudItem[] }
  /** The loose tabs an independent browser starts from. */
  | { type: 'own'; tabs: CloudTab[] }
  | { type: 'batch'; intents: TabIntent[] };

// What the relay accepts (`crates/relay/src/workbench_tabs.rs`). One value it refuses
// would hold back every change waiting with it, so none is ever put in the queue.
const CLOUD_KEY = /^([A-Za-z0-9_.-]{1,128}):[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/;
const CLOUD_ID = /^[A-Za-z0-9_.:-]{1,128}$/;
const TEXT_LIMIT = 1000;
/** Only a relay device's thread is the account's: not this machine's own, not the tour's. */
export const isCloudKey = (key: string) => {
  const device = CLOUD_KEY.exec(key)?.[1];
  return !!device && device !== 'local' && !isTourDevice(device);
};
/** Only the fields that may leave this browser. */
export const cloudTab = ({ key, title, subtitle, agent }: CloudTab): CloudTab =>
  ({ key, title: title.slice(0, TEXT_LIMIT), subtitle: subtitle.slice(0, TEXT_LIMIT), ...(agent && CLOUD_ID.test(agent) ? { agent } : {}) });
const cloudTabs = (tabs: readonly CloudTab[]) => tabs.filter(tab => isCloudKey(tab.key)).map(cloudTab);
const isCloudFolder = (folder: string) => CLOUD_ID.test(folder);
export const cloudItems = (items: readonly CloudItem[]): CloudItem[] => items.flatMap((item): CloudItem[] => {
  if (!isFolder(item)) return cloudTabs([item]);
  const tabs = cloudTabs(item.tabs);
  return isCloudFolder(item.folder) ? [{ folder: item.folder, name: item.name.slice(0, TEXT_LIMIT), tabs }] : tabs;
});

/** What of a change concerns the account; null when it is all this browser's. */
export function cloudIntent(intent: TabIntent): TabIntent | null {
  switch (intent.type) {
    case 'open': case 'refresh': return isCloudKey(intent.tab.key) ? { ...intent, tab: cloudTab(intent.tab) } : null;
    case 'close': case 'delete': { const keys = intent.keys.filter(isCloudKey); return keys.length ? { ...intent, keys } : null; }
    case 'reorder': return { ...intent, keys: intent.keys.filter(key => key.startsWith(FOLDER_KEY_PREFIX) || isCloudKey(key)) };
    case 'createFolder': return isCloudFolder(intent.folder) ? { ...intent, name: intent.name.slice(0, TEXT_LIMIT), tabs: intent.tabs.filter(isCloudKey) } : null;
    case 'rename': return { ...intent, name: intent.name.slice(0, TEXT_LIMIT) };
    case 'move': return isCloudKey(intent.key) ? intent : null;
    case 'import': return { ...intent, items: cloudItems(intent.items) };
    case 'own': return { ...intent, tabs: cloudTabs(intent.tabs) };
    case 'batch': return { ...intent, intents: intent.intents.flatMap(each => cloudIntent(each) ?? []) };
    default: return intent;
  }
}

function refreshed<T extends CloudTab>(tab: T, known: CloudTab): T {
  if (tab.key !== known.key) return tab;
  const agent = known.agent ?? tab.agent;
  return tab.title === known.title && tab.subtitle === known.subtitle && tab.agent === agent ? tab
    : { ...tab, title: known.title, subtitle: known.subtitle, ...(agent ? { agent } : {}) };
}

/** Joins other tabs to a list. A folder is the same one by its id, never by its name:
    two projects may share a name. It takes in its tabs that stand loose here. */
function importItems<T extends CloudTab>(items: TabItem<T>[], added: readonly CloudItem[], make: (tab: CloudTab) => T): TabItem<T>[] {
  let next = items;
  for (const item of added) {
    if (!isFolder(item)) { next = addTab(next, make(item), null); continue; }
    const filed = new Set(next.flatMap(other => isFolder(other) ? other.tabs.map(tab => tab.key) : []));
    const joining = item.tabs.filter(tab => !filed.has(tab.key));
    for (const tab of joining) next = addTab(next, make(tab), null);
    next = createFolder(next, item.folder, item.name, ...joining.map(tab => tab.key));
    for (const tab of joining) next = moveTab(next, tab.key, item.folder);
  }
  return next;
}

/** One change to one list of tabs, as the reader sees it. The same list when nothing changes. */
export function applyIntent<T extends CloudTab>(items: TabItem<T>[], intent: TabIntent, make: (tab: CloudTab) => T): TabItem<T>[] {
  switch (intent.type) {
    case 'open': return addTab(items, make(intent.tab), intent.after);
    case 'refresh': return mapTabs(items, tab => refreshed(tab, intent.tab));
    case 'close': case 'delete': return closeTabs(items, intent.keys);
    case 'reorder': return reorderItems(items, intent.keys);
    case 'createFolder': return createFolder(items, intent.folder, intent.name, ...intent.tabs);
    case 'move': return moveTab(items, intent.key, intent.folder);
    case 'rename': return renameFolder(items, intent.folder, intent.name);
    case 'dissolve': return dissolveFolder(items, intent.folder);
    case 'import': return importItems(items, intent.items, make);
    case 'own': return items;
    case 'batch': return intent.intents.reduce((next, each) => applyIntent(next, each, make), items);
  }
}

/** The account's tabs as one browser changes them. `own`: its loose tabs, null while it never kept any. */
export interface CloudState { items: CloudItem[]; own: CloudTab[] | null; deleted: string[] }

/** Every change is checked against all deletions, which may be thousands: one set for each list of them. */
const deletedSets = new WeakMap<readonly string[], ReadonlySet<string>>();
export function deletedSet(deleted: readonly string[]): ReadonlySet<string> {
  let set = deletedSets.get(deleted);
  if (!set) { set = new Set(deleted); deletedSets.set(deleted, set); }
  return set;
}
const withoutDeleted = (items: CloudItem[], deleted: readonly string[]) => {
  const gone = deletedSet(deleted);
  return gone.size ? mapTabs(items, tab => gone.has(tab.key) ? null : tab) : items;
};

const loose = (items: CloudItem[]) => items as CloudTab[];
const find = (tabs: readonly CloudTab[], key: string) => tabs.find(tab => tab.key === key);
const folderHolding = (items: CloudItem[], key: string) => items.find((item): item is TabFolder<CloudTab> => isFolder(item) && item.tabs.some(tab => tab.key === key));

/** A change made by a browser that keeps its loose tabs to itself: folders are
    everyone's, and the shared loose tabs, which it does not show, stay as they are. */
function applyOwn({ items, own, deleted }: CloudState, intent: TabIntent): CloudState {
  const mine = own ?? [];
  const file = (into: CloudItem[], key: string, folder: string): CloudItem[] => {
    const tab = find(mine, key);
    const present = allTabs(into).some(other => other.key === key) || !tab ? into : [...into, tab];
    const moved = moveTab(present, key, folder);
    return folderHolding(moved, key)?.folder === folder ? moved : into;
  };
  /** Out of the folder for everyone, and among this browser's own. */
  const keep = (tabs: CloudTab[]) => tabs.reduce<CloudTab[]>((next, tab) => loose(addTab<CloudTab>(next, tab, null)), mine);
  const unfiled = (next: CloudItem[], tabs = mine) => {
    const filed = tabs.filter(tab => folderHolding(next, tab.key));
    return filed.length ? tabs.filter(tab => !filed.includes(tab)) : tabs;
  };
  switch (intent.type) {
    case 'open': return folderHolding(items, intent.tab.key) ? { items, own, deleted } : { items, own: loose(addTab<CloudTab>(mine, intent.tab, intent.after)), deleted };
    case 'close': return {
      items: mapTabs(items, tab => intent.keys.includes(tab.key) && folderHolding(items, tab.key) ? null : tab),
      own: own && loose(closeTabs<CloudTab>(own, intent.keys)), deleted,
    };
    case 'reorder': return { items: reorderItems(items, intent.keys.filter(key => key.startsWith(FOLDER_KEY_PREFIX))), own: own && loose(reorderItems<CloudTab>(own, intent.keys)), deleted };
    case 'createFolder': {
      if (items.some(item => isFolder(item) && item.folder === intent.folder)) return { items, own, deleted };
      const next = intent.tabs.reduce((into, key) => file(into, key, intent.folder), createFolder(items, intent.folder, intent.name));
      return { items: next, own: own && unfiled(next), deleted };
    }
    case 'move': {
      if (intent.folder !== null) { const next = file(items, intent.key, intent.folder); return { items: next, own: own && unfiled(next), deleted }; }
      const tab = folderHolding(items, intent.key)?.tabs.find(other => other.key === intent.key);
      return tab ? { items: moveTab(items, intent.key, null), own: keep([tab]), deleted } : { items, own, deleted };
    }
    case 'dissolve': {
      const folder = items.find((item): item is TabFolder<CloudTab> => isFolder(item) && item.folder === intent.folder);
      return folder ? { items: dissolveFolder(items, intent.folder), own: keep(folder.tabs), deleted } : { items, own, deleted };
    }
    case 'import': {
      const next = importItems(items, intent.items.filter(item => isFolder(item)), cloudTab);
      return { items: next, own: unfiled(next, keep(intent.items.filter((item): item is CloudTab => !isFolder(item)))), deleted };
    }
    default: return { items: applyIntent(items, intent, cloudTab), own, deleted };
  }
}

/** One change to the account's tabs. The same state when it changes nothing, so a change made twice is made once. */
export function foldIntent(state: CloudState, intent: TabIntent, own: boolean): CloudState {
  if (intent.type === 'batch') return intent.intents.reduce((next, each) => foldIntent(next, each, own), state);
  if (intent.type === 'open' && deletedSet(state.deleted).has(intent.tab.key)) return state;
  let next: CloudState;
  if (intent.type === 'delete') {
    const known = deletedSet(state.deleted), deleted = intent.keys.filter(key => !known.has(key));
    next = { ...state, deleted: deleted.length ? [...state.deleted, ...deleted] : state.deleted };
  } else if (intent.type === 'own') next = { ...state, own: intent.tabs };
  else if (intent.type === 'refresh') next = { ...state, items: applyIntent(state.items, intent, cloudTab), own: state.own && loose(applyIntent<CloudTab>(state.own, intent, cloudTab)) };
  else if (own) next = applyOwn(state, intent);
  else next = { ...state, items: applyIntent(state.items, intent, cloudTab) };
  // Deleted for good wins over every other change, whoever made it and when.
  const items = withoutDeleted(next.items, next.deleted);
  const mine = next.own && loose(withoutDeleted(next.own, next.deleted));
  return items === state.items && mine === state.own && next.deleted === state.deleted ? state : { items, own: mine, deleted: next.deleted };
}

/** The fewest changes that turn one state into the other, for a browser that waited long with many. */
export function intentsBetween(from: CloudState, to: CloudState): TabIntent[] {
  const intents: TabIntent[] = [];
  const had = new Set(allTabs(from.items).map(tab => tab.key)), has = new Set(allTabs(to.items).map(tab => tab.key));
  const known = deletedSet(from.deleted), deleted = to.deleted.filter(key => !known.has(key)), gone = new Set(deleted);
  if (deleted.length) intents.push({ type: 'delete', keys: deleted });
  const closed = [...had].filter(key => !has.has(key) && !gone.has(key));
  if (closed.length) intents.push({ type: 'close', keys: closed });
  for (const item of to.items) {
    if (!isFolder(item)) continue;
    const before = from.items.find((other): other is TabFolder<CloudTab> => isFolder(other) && other.folder === item.folder);
    if (!before) intents.push({ type: 'createFolder', folder: item.folder, name: item.name, tabs: [] });
    else if (before.name !== item.name) intents.push({ type: 'rename', folder: item.folder, name: item.name });
  }
  const old = new Map(allTabs(from.items).map(tab => [tab.key, tab]));
  const places = new Map(from.items.flatMap(item => isFolder(item) ? item.tabs.map(tab => [tab.key, item.folder] as const) : []));
  let after: string | null = null;
  for (const item of to.items) for (const tab of isFolder(item) ? item.tabs : [item]) {
    const before = old.get(tab.key);
    if (!before) intents.push({ type: 'open', tab, after });
    else if (before !== tab && JSON.stringify(before) !== JSON.stringify(tab)) intents.push({ type: 'refresh', tab });
    const folder = isFolder(item) ? item.folder : null;
    if ((places.get(tab.key) ?? null) !== folder) intents.push({ type: 'move', key: tab.key, folder });
    after = tab.key;
  }
  for (const item of from.items) {
    if (isFolder(item) && !to.items.some(other => isFolder(other) && other.folder === item.folder)) intents.push({ type: 'dissolve', folder: item.folder });
  }
  if (JSON.stringify(from.items.map(itemKey)) !== JSON.stringify(to.items.map(itemKey))) intents.push({ type: 'reorder', keys: to.items.map(itemKey) });
  if (to.own && JSON.stringify(from.own) !== JSON.stringify(to.own)) intents.push({ type: 'own', tabs: to.own });
  return intents;
}
