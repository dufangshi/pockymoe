/**
 * The open tabs as the pages use them. Signed in to a relay they are the
 * account's (`accountTabs.ts`), the same in all its browsers; in local mode, in a
 * host's embedded UI and in the tour they are this browser's alone (`openTabs.ts`).
 */
import { useEffect, useMemo, useRef, useSyncExternalStore } from 'react';
import { AccountTabs, type TabSyncMode } from './accountTabs';
import { relayModeActive } from './api';
import { allTabs, mapTabs, OPEN_FILES_LIMIT, openTabItems, reloadOpenTabs, subscribeOpenTabs, updateOpenTabs, type OpenFileTab, type OpenTab, type OpenTabItem } from './openTabs';
import { threadHref } from './relayRoutes';
import { currentSessionActor, subscribeSessionActor } from './sessionActor';
import { applyIntent, type CloudTab, type TabIntent } from './tabIntents';
import { TabLayouts } from './tabLayouts';
import { TabSyncError } from './tabRelay';
import { TabSyncEngine } from './tabSyncEngine';

interface Account { tabs: AccountTabs; engine: TabSyncEngine; layouts: TabLayouts }
const accounts = new Map<string, Account>();
/** One per account and page, whatever shows its tabs. */
export function accountTabs(userId: string): Account {
  let account = accounts.get(userId);
  if (!account) {
    const tabs = new AccountTabs(userId), engine = new TabSyncEngine(tabs);
    account = { tabs, engine, layouts: new TabLayouts(tabs, engine) };
    accounts.set(userId, account);
  }
  return account;
}
const RELAY_ACTOR = 'relay:';
/**
 * The signed-in account's tabs; `signedOut` shows none rather than somebody's.
 * Undefined: this browser's own list. A page stays with the account it opened
 * under: when another window signs in as somebody else it is still mounted, with
 * the first account's threads, and must not put them among the other's tabs.
 */
function useAccount(relay: boolean): Account | 'signedOut' | undefined {
  const actor = useSyncExternalStore(subscribeSessionActor, currentSessionActor);
  const opened = useRef(actor);
  opened.current ??= actor;
  if (!relay || actor === undefined) return undefined;
  if (actor !== opened.current) return 'signedOut';
  return actor?.startsWith(RELAY_ACTOR) ? accountTabs(actor.slice(RELAY_ACTOR.length)) : 'signedOut';
}

export interface WorkbenchTabs {
  /** Whose tabs, and which of them this browser shows: a page's visit belongs to it. */
  scope: string;
  items: () => OpenTabItem[];
  subscribe: (listener: () => void) => () => void;
  change: (intent: TabIntent) => void;
  reload: () => void;
  filesOf: (key: string) => OpenFileTab[];
  setFiles: (key: string, update: (files: OpenFileTab[]) => OpenFileTab[]) => void;
  isDeleted: (key: string) => boolean;
  /** Old tabs of this browser that may be this account's (`takeLegacy`). */
  legacy: () => OpenTabItem[];
  takeLegacy: (mine: (key: string) => boolean) => void;
}
const NONE: OpenTabItem[] = [], nothing = () => undefined, noTabs = () => NONE, unheard = () => nothing;
const signedOut: WorkbenchTabs = { scope: 'signed-out', items: noTabs, subscribe: unheard, change: nothing, reload: nothing, filesOf: () => [], setFiles: nothing, isDeleted: () => false, legacy: noTabs, takeLegacy: nothing };

const browserTab = (tab: CloudTab): OpenTab => {
  const at = tab.key.indexOf(':'), device = tab.key.slice(0, at);
  return { ...tab, href: threadHref(tab.key.slice(at + 1), device === 'local' ? null : device) };
};
function browserTabs(key: string): WorkbenchTabs {
  const filesOf = (tab: string) => allTabs(openTabItems(key)).find(entry => entry.key === tab)?.files ?? [];
  return {
    scope: key, items: () => openTabItems(key), subscribe: listener => subscribeOpenTabs(key, listener), reload: () => reloadOpenTabs(key),
    change: intent => updateOpenTabs(key, items => applyIntent(items, intent, browserTab)),
    filesOf, isDeleted: () => false, legacy: noTabs, takeLegacy: nothing,
    setFiles: (tab, update) => updateOpenTabs(key, items => mapTabs(items, entry => {
      if (entry.key !== tab) return entry;
      const before = entry.files ?? [], files = update(before);
      return files === before ? entry : { ...entry, files: files.slice(-OPEN_FILES_LIMIT) };
    })),
  };
}

/** The open tabs here. `key` names this browser's own list, for when there is no account. */
export function useWorkbenchTabs(relay: boolean, key: string): WorkbenchTabs & { shown: OpenTabItem[] } {
  const account = useAccount(relay);
  const mode = useSyncExternalStore(account && account !== 'signedOut' ? account.tabs.subscribe : unheard, account && account !== 'signedOut' ? account.tabs.mode : noMode);
  const tabs = useMemo((): WorkbenchTabs => {
    if (account === 'signedOut') return signedOut;
    if (!account) return browserTabs(key);
    const store = account.tabs;
    return {
      scope: `${store.userId}:${mode}`, items: store.items, subscribe: store.subscribe, change: intent => store.change(intent), reload: () => store.load(),
      filesOf: tab => store.filesOf(tab), setFiles: (tab, update) => store.setFiles(tab, update), isDeleted: tab => store.isDeleted(tab),
      legacy: () => store.legacy(), takeLegacy: mine => {
        // An empty folder says nothing of whose it is, unless everything beside it is this account's.
        store.takeLegacy(mine, undefined, allTabs(store.legacy()).every(tab => mine(tab.key)));
      },
    };
  }, [account, key, mode]);
  useEffect(() => account && account !== 'signedOut' ? account.engine.start() : undefined, [account]);
  const shown = useSyncExternalStore(tabs.subscribe, tabs.items);
  return useMemo(() => ({ ...tabs, shown }), [tabs, shown]);
}
const noMode = (): TabSyncMode => 'shared';

const VISIT_KEY = 'pockymoe.tab-visit.v1';
/**
 * Whether the page shows this conversation because the reader went there. A
 * reload, a page the browser put away and brought back, or new facts about the
 * thread are the same visit: they never reopen a tab closed elsewhere meanwhile.
 */
export function isNewVisit(scope: string, key: string) {
  const state = window.history.state as { key?: unknown; idx?: unknown } | null;
  if (!state || (state.key === undefined && state.idx === undefined)) return true;
  const visit = JSON.stringify([scope, key, state.idx, state.key]);
  try {
    if (sessionStorage.getItem(VISIT_KEY) === visit) return false;
    sessionStorage.setItem(VISIT_KEY, visit);
  } catch { /* Every mount counts as a visit. */ }
  return true;
}

const none = { status: 'unavailable', full: false } as const, noState = () => none, noCount = () => 0;
const unavailable = () => Promise.reject(new TabSyncError('unavailable'));

/** The account's tabs as the settings show them. Follows the one sync of the page. */
export function useTabSyncSettings() {
  const found = useAccount(relayModeActive()), account = found === 'signedOut' ? undefined : found;
  useEffect(() => account?.engine.start(), [account]);
  const mode = useSyncExternalStore(account?.tabs.subscribe ?? unheard, account?.tabs.mode ?? noMode);
  const legacyCount = useSyncExternalStore(account?.tabs.subscribe ?? unheard, account ? account.tabs.legacyCount : noCount);
  const { status, full } = useSyncExternalStore(account?.engine.subscribe ?? unheard, account?.engine.state ?? noState);
  return useMemo(() => ({
    mode, status, full, legacyCount, browserId: account?.tabs.browserId ?? '',
    setMode: (next: TabSyncMode) => account?.tabs.setMode(next),
    history: account?.layouts.history ?? unavailable, restore: account?.layouts.restore ?? unavailable,
    otherBackups: account?.layouts.otherBackups ?? unavailable, importBackup: account?.layouts.importBackup ?? unavailable,
    importLegacy: account?.layouts.importLegacy ?? unavailable,
  }), [account, mode, status, full, legacyCount]);
}
