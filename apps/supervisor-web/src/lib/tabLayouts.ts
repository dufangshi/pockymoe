/** Bringing tabs back: an earlier layout, another browser's own tabs, or what this browser kept before sync. */
import { readBrowsers, readCloudItems, type AccountTabs } from './accountTabs';
import { allTabs, closeTabs, isFolder } from './openTabs';
import { checkAccess } from './tabAccess';
import type { CloudItem, CloudState, CloudTab } from './tabIntents';
import { inWords, TabSyncError } from './tabRelay';
import { writeBody, type TabSyncEngine } from './tabSyncEngine';

export interface TabLayout { revision: number; savedAt: string; count: number }
export interface TabBackup { id: string; count: number; preview: string }

interface Saved { revision: number; savedAt: string; items: CloudItem[]; browsers: Record<string, CloudTab[]> }
const PREVIEW_TITLES = 3;
const filedIn = (items: readonly CloudItem[]) => new Set(allTabs(items.filter(item => isFolder(item))).map(tab => tab.key));

export class TabLayouts {
  /** The account's revision when the list on screen was read: what the reader compared the layouts with. */
  private listedAt: number | null = null;
  constructor(private readonly tabs: AccountTabs, private readonly engine: TabSyncEngine) {}

  private async saved(): Promise<Saved[]> {
    return (await this.engine.relay.history()).flatMap(value => {
      const entry = value as Partial<Saved> | null;
      return entry && Number.isSafeInteger(entry.revision) && typeof entry.savedAt === 'string'
        ? [{ revision: entry.revision!, savedAt: entry.savedAt, items: readCloudItems(entry.items), browsers: readBrowsers(entry.browsers) }] : [];
    });
  }
  /** What restoring a layout would make of the account's tabs, in this browser's mode. */
  private restored(layout: Saved): CloudState {
    const now = this.tabs.current();
    const items = closeTabs(layout.items, now.deleted);
    if (this.tabs.mode() === 'shared') return { ...now, items };
    // Everyone's folders and this browser's loose tabs; the shared loose tabs stay, with what leaves a folder.
    const folders = new Map(items.flatMap(item => isFolder(item) ? [[item.folder, item] as const] : []));
    const filed = filedIn(items);
    const left = now.items.flatMap((item): CloudItem[] => {
      if (!isFolder(item)) return filed.has(item.key) ? [] : [item];
      const folder = folders.get(item.folder);
      folders.delete(item.folder);
      return [...(folder ? [folder] : []), ...item.tabs.filter(tab => !filed.has(tab.key))];
    });
    const own = layout.browsers[this.tabs.browserId];
    return { ...now, items: [...left, ...folders.values()], own: own ? closeTabs<CloudTab>(own, now.deleted) as CloudTab[] : now.own };
  }
  /** What this browser shows of the account's tabs. */
  private visible(state: CloudState): CloudItem[] {
    if (this.tabs.mode() === 'shared') return state.items;
    const filed = filedIn(state.items);
    return [...state.items.filter(item => isFolder(item)), ...(state.own ?? []).filter(tab => !filed.has(tab.key))];
  }

  /** Earlier layouts that differ from the one shown, newest first. */
  history = async (): Promise<TabLayout[]> => {
    try {
      const listedAt = this.tabs.revision(), saved = await this.saved();
      this.listedAt = listedAt;
      const now = JSON.stringify(this.visible(this.tabs.current()));
      return saved.sort((a, b) => b.revision - a.revision).flatMap(layout => {
        const shown = this.visible(this.restored(layout));
        return JSON.stringify(shown) === now ? [] : [{ revision: layout.revision, savedAt: layout.savedAt, count: allTabs(shown).length }];
      });
    } catch (error) { throw inWords(error); }
  };
  /**
   * Puts an earlier layout back as one write, made from the tabs as they were when
   * the list was read. It is never kept for later and never made again on newer
   * tabs: what anybody changed meanwhile stays, and the reader looks again.
   */
  restore = async (revision: number) => {
    const { tabs, engine } = this, from = this.listedAt;
    const check = () => {
      if (from === null || tabs.revision() !== from) throw new TabSyncError('changed');
      if (tabs.waiting().length || tabs.sent()) throw new TabSyncError('waiting');
    };
    try {
      if (['offline', 'unavailable'].includes(engine.state().status)) throw new TabSyncError(engine.state().status as 'offline' | 'unavailable');
      check();
      await engine.exclusive(async () => {
        const layout = (await this.saved()).find(entry => entry.revision === revision);
        tabs.load();
        check();
        if (!layout) throw new TabSyncError('missing');
        const document = await engine.relay.writeNow(writeBody(tabs, tabs.baseState(), this.restored(layout)));
        if (!document) throw new TabSyncError('changed');
        tabs.adopt(document, from);
      });
    } catch (error) {
      // Shows what changed, or what a lost answer did after all.
      void engine.sync();
      throw inWords(error);
    }
  };

  /** Another browser's own tabs that this one can open and does not show. */
  private joinable(tabs: readonly CloudTab[]) {
    const now = this.tabs.current(), here = filedIn(now.items);
    for (const tab of this.tabs.mode() === 'shared' ? allTabs(now.items) : now.own ?? []) here.add(tab.key);
    return tabs.filter(tab => !here.has(tab.key) && !now.deleted.includes(tab.key));
  }
  /** The tabs other browsers keep to themselves, for one whose own data was cleared. */
  otherBackups = async (): Promise<TabBackup[]> => {
    try {
      await this.engine.exclusive(() => this.engine.read());
      const found = Object.entries(this.tabs.browsers()).filter(([id]) => id !== this.tabs.browserId).map(([id, tabs]) => ({ id, tabs: this.joinable(tabs) }));
      const access = await checkAccess([...new Set(found.flatMap(backup => backup.tabs.map(tab => tab.key)))]);
      return found.flatMap(({ id, tabs }) => {
        const open = tabs.filter(tab => access.get(tab.key) === 'open');
        return open.length ? [{ id, count: open.length, preview: open.slice(0, PREVIEW_TITLES).map(tab => tab.title).join(' · ') }] : [];
      });
    } catch (error) { throw inWords(error); }
  };
  /** Adds them to this browser's loose tabs. The other browser's own stay as they are. */
  importBackup = async (id: string): Promise<number> => {
    try {
      const wanted = this.joinable(this.tabs.browsers()[id] ?? []), access = await checkAccess(wanted.map(tab => tab.key));
      const items = this.joinable(wanted).filter(tab => access.get(tab.key) === 'open');
      if (items.length) this.tabs.change({ type: 'import', items });
      return items.length;
    } catch (error) { throw inWords(error); }
  };

  /** The old list names no account: only what this one can open joins its tabs. The rest stays there. */
  importLegacy = async (): Promise<{ imported: number; left: number }> => {
    try {
      const access = await checkAccess(allTabs(this.tabs.legacy()).map(tab => tab.key));
      const imported = this.tabs.takeLegacy(key => access.get(key) === 'open', key => access.get(key) === 'gone', true);
      return { imported, left: this.tabs.legacyCount() };
    } catch (error) { throw inWords(error); }
  };
}
