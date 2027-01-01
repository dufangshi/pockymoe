import { beforeEach, describe, expect, it, vi } from 'vitest';
import {
  addTab, allTabs, closeTabs, createFolder, dissolveFolder, isFolder, LEGACY_OPEN_TABS_KEY, mapTabs, moveTab, OPEN_TABS_KEY, openTabItems,
  reloadOpenTabs, renameFolder, reorderItems, subscribeOpenTabs, updateOpenTabs, type OpenTab, type OpenTabItem,
} from './openTabs';

const tab = (key: string): OpenTab => ({ key, title: key, subtitle: '', href: `/threads/${key}` });
const shape = (items: readonly OpenTabItem[]) => items.map(item => isFolder(item) ? { [item.name]: item.tabs.map(entry => entry.key) } : item.key);
const [a, b, c, d] = ['mac:a', 'wsl:b', 'wsl:c', 'local:d'].map(tab) as [OpenTab, OpenTab, OpenTab, OpenTab];

describe('tab folders', () => {
  const filed = createFolder(moveTab(createFolder([a, b, c, d], 'f', 'Work', 'wsl:b'), 'mac:a', 'f'), 'g', 'Later', 'wsl:c');
  it('puts a new folder in its conversation\'s place, and moves conversations of any device into, between and out of folders', () => {
    expect(shape(createFolder([a, b, c], 'f', 'Work', 'wsl:b'))).toEqual(['mac:a', { Work: ['wsl:b'] }, 'wsl:c']);
    expect(shape(filed)).toEqual([{ Work: ['wsl:b', 'mac:a'] }, { Later: ['wsl:c'] }, 'local:d']);
    expect(shape(moveTab(filed, 'mac:a', 'g'))).toEqual([{ Work: ['wsl:b'] }, { Later: ['wsl:c', 'mac:a'] }, 'local:d']);
    expect(shape(moveTab(filed, 'wsl:b', null))).toEqual([{ Work: ['mac:a'] }, 'wsl:b', { Later: ['wsl:c'] }, 'local:d']);
    // A new folder for a filed conversation stands after the one it leaves.
    expect(shape(createFolder(filed, 'h', 'New', 'mac:a'))).toEqual([{ Work: ['wsl:b'] }, { New: ['mac:a'] }, { Later: ['wsl:c'] }, 'local:d']);
  });
  it('makes a folder of two conversations in the place of the first, in one change', () => {
    expect(shape(createFolder([a, b, c, d], 'f', 'Work', 'wsl:c', 'mac:a'))).toEqual(['wsl:b', { Work: ['wsl:c', 'mac:a'] }, 'local:d']);
    // Filed or closed in another window while the name was typed.
    expect(shape(createFolder(filed, 'h', 'New', 'local:d', 'mac:a'))).toEqual([{ Work: ['wsl:b'] }, { Later: ['wsl:c'] }, { New: ['local:d', 'mac:a'] }]);
    expect(shape(createFolder([a, b], 'f', 'Work', 'gone', 'wsl:b'))).toEqual(['mac:a', { Work: ['wsl:b'] }]);
    const made = createFolder([a, b], 'f', 'Work', 'mac:a', 'wsl:b');
    expect(createFolder(made, 'f', 'Work', 'mac:a', 'wsl:b')).toBe(made);
  });
  it('dissolves a folder without closing anything, and keeps one that its last tab left', () => {
    expect(shape(dissolveFolder(filed, 'f'))).toEqual(['wsl:b', 'mac:a', { Later: ['wsl:c'] }, 'local:d']);
    expect(shape(closeTabs(filed, ['wsl:c']))).toEqual([{ Work: ['wsl:b', 'mac:a'] }, { Later: [] }, 'local:d']);
  });
  it('opens a conversation beside the active one\'s folder, never in it', () => {
    expect(shape(addTab(filed, tab('wsl:new'), 'wsl:b'))).toEqual([{ Work: ['wsl:b', 'mac:a'] }, 'wsl:new', { Later: ['wsl:c'] }, 'local:d']);
    expect(shape(addTab(filed, tab('wsl:new'), null)).at(-1)).toBe('wsl:new');
  });
  it('orders folders and tabs together', () => {
    expect(shape(reorderItems(filed, ['local:d', 'folder:g', 'folder:f']))).toEqual(['local:d', { Later: ['wsl:c'] }, { Work: ['wsl:b', 'mac:a'] }]);
  });
  it('returns the same list when a change is made again or changes nothing', () => {
    expect(addTab(filed, tab('mac:a'), null)).toBe(filed);
    expect(moveTab(filed, 'mac:a', 'f')).toBe(filed);
    expect(moveTab(filed, 'local:d', null)).toBe(filed);
    expect(moveTab(filed, 'mac:a', 'gone')).toBe(filed);
    expect(createFolder(filed, 'f', 'Work', 'local:d')).toBe(filed);
    expect(renameFolder(filed, 'f', 'Work')).toBe(filed);
    expect(dissolveFolder(filed, 'gone')).toBe(filed);
    expect(reorderItems(filed, ['folder:f', 'folder:g', 'local:d'])).toBe(filed);
    expect(mapTabs(filed, entry => entry)).toBe(filed);
  });
});

describe('open tabs in storage', () => {
  // The store reads storage once per key and page: a page of its own for each test.
  let KEY: string, LEGACY: string, count = 0;
  const saved = () => JSON.parse(localStorage.getItem(KEY)!) as { items: OpenTabItem[]; legacy: string[]; ops: string[] };
  const write = (key: string, value: unknown) => localStorage.setItem(key, JSON.stringify(value));
  const arrive = (key: string | null = KEY) => window.dispatchEvent(new StorageEvent('storage', { key }));
  /** Another window of this browser, with a store and a page of its own. */
  const otherWindow = async () => { vi.resetModules(); return import('./openTabs'); };
  beforeEach(() => { localStorage.clear(); count += 1; KEY = `${OPEN_TABS_KEY}:${count}`; LEGACY = `${LEGACY_OPEN_TABS_KEY}:${count}`; });

  it('takes over the tabs of the version before, order, agents and files included, and leaves its list as it was', () => {
    const before = [{ ...a, agent: 'codex', files: [{ thread: a.href, path: 'README.md' }] }, b];
    write(LEGACY, before);
    expect(openTabItems(KEY)).toEqual(before);
    updateOpenTabs(KEY, items => createFolder(items, 'f', 'Work', 'wsl:b'));
    expect(shape(saved().items)).toEqual(['mac:a', { Work: ['wsl:b'] }]);
    expect(JSON.parse(localStorage.getItem(LEGACY)!)).toEqual(before);
  });
  it('never brings a closed tab back from the old list, also after a reload or when an old page saves it again, but adds what that page opens', async () => {
    write(LEGACY, [a, b]);
    updateOpenTabs(KEY, items => closeTabs(items, ['mac:a']));
    expect(shape(openTabItems(KEY))).toEqual(['wsl:b']);
    const reloaded = await otherWindow();
    expect(shape(reloaded.openTabItems(KEY))).toEqual(['wsl:b']);
    // A page of the old version still open knows nothing of the close.
    write(LEGACY, [a, b, c]);
    arrive(LEGACY);
    const listener = vi.fn();
    subscribeOpenTabs(KEY, listener);
    reloadOpenTabs(KEY);
    expect(shape(openTabItems(KEY))).toEqual(['wsl:b', 'wsl:c']);
    updateOpenTabs(KEY, items => closeTabs(items, ['wsl:b', 'wsl:c']));
    expect(listener).toHaveBeenCalled();
    expect(shape((await otherWindow()).openTabItems(KEY))).toEqual([]);
    expect(saved().legacy).toEqual(['mac:a', 'wsl:b', 'wsl:c']);
  });
  it('keeps every open tab, however many', () => {
    const many = Array.from({ length: 120 }, (_, at) => tab(`wsl:t${at}`));
    for (const entry of many) updateOpenTabs(KEY, items => addTab(items, entry, null));
    expect(saved().items).toHaveLength(120);
    write(`${LEGACY}-full`, many);
    expect(openTabItems(`${KEY}-full`)).toHaveLength(120);
  });
  it.each([
    ['not JSON', '{'], ['null', 'null'], ['a number', '7'], ['a list', '[1]'], ['no items', '{"version":2}'], ['items of the wrong kind', '{"items":{"a":1},"legacy":5,"ops":"x"}'],
  ])('opens with no tabs when storage holds %s', (_, raw) => {
    localStorage.setItem(KEY, raw);
    expect(openTabItems(KEY)).toEqual([]);
    updateOpenTabs(KEY, items => addTab(items, a, null));
    expect(shape(saved().items)).toEqual(['mac:a']);
  });
  it('rebuilds damaged tabs and folders from the fields they have, and names each conversation once', () => {
    write(KEY, { items: [
      null, 3, 'x', { key: 'wsl:nohref', title: 't' }, { key: '', href: '/', title: 't' },
      { ...a, files: 'README.md', folder: null, tabs: [b], title: 'A', agent: 4, status: 'running' },
      { ...b, files: [{ thread: b.href, path: 'x', extra: 1 }, { path: 'y' }, null], subtitle: 9 },
      { folder: 'f', name: 8, tabs: [{ ...c, folder: 'nested', tabs: [d] }, { folder: 'inner', name: 'Inner', tabs: [d] }, a] },
      { folder: 'f', name: 'Again', tabs: [d] },
      { folder: 'g', name: 'Empty', tabs: 'none' },
    ], legacy: [1, 'wsl:old'], ops: [null] });
    expect(openTabItems(KEY)).toEqual([
      { ...a, title: 'A' },
      { ...b, files: [{ thread: b.href, path: 'x' }] },
      { folder: 'f', name: '', tabs: [c] }, d, { folder: 'g', name: 'Empty', tabs: [] },
    ]);
  });
  it('changes what the other windows left, not what this page last saw, and shows their changes at once', async () => {
    write(KEY, { items: [a] });
    const other = await otherWindow();
    const listener = vi.fn();
    subscribeOpenTabs(KEY, listener);
    other.updateOpenTabs(KEY, items => addTab(items, b, null));
    // No event yet: this page still shows its own list, and must not put it back.
    updateOpenTabs(KEY, items => createFolder(items, 'f', 'Work', 'mac:a'));
    expect(shape(saved().items)).toEqual([{ Work: ['mac:a'] }, 'wsl:b']);
    listener.mockClear();
    other.reloadOpenTabs(KEY);
    other.updateOpenTabs(KEY, items => closeTabs(items, ['mac:a']));
    arrive();
    expect(listener).toHaveBeenCalledTimes(1);
    expect(shape(openTabItems(KEY))).toEqual([{ Work: [] }, 'wsl:b']);
  });
  it('makes a change again when a save made in the same instant overwrote it, and never one another window undid', async () => {
    write(KEY, { items: [a] });
    openTabItems(KEY);
    const other = await otherWindow();
    other.openTabItems(KEY);
    const first = localStorage.getItem(KEY)!;
    updateOpenTabs(KEY, items => addTab(items, b, null));
    // The other window had not seen that save yet.
    localStorage.setItem(KEY, first);
    other.updateOpenTabs(KEY, items => addTab(items, c, null));
    arrive();
    other.reloadOpenTabs(KEY);
    expect(shape(saved().items).sort()).toEqual(['mac:a', 'wsl:b', 'wsl:c']);
    expect(shape(other.openTabItems(KEY))).toEqual(shape(openTabItems(KEY)));
    // Seen and then closed there: it stays closed.
    updateOpenTabs(KEY, items => addTab(items, d, null));
    other.updateOpenTabs(KEY, items => closeTabs(items, ['local:d']));
    arrive();
    expect(allTabs(openTabItems(KEY)).map(entry => entry.key)).not.toContain('local:d');
  });
  it('keeps tabs for the visit when storage takes no more, and empties with cleared site data', () => {
    write(KEY, { items: [a] });
    const full = vi.spyOn(Storage.prototype, 'setItem').mockImplementation(() => { throw new DOMException('full', 'QuotaExceededError'); });
    updateOpenTabs(KEY, items => addTab(items, b, null));
    updateOpenTabs(KEY, items => addTab(items, c, null));
    expect(shape(openTabItems(KEY))).toEqual(['mac:a', 'wsl:b', 'wsl:c']);
    full.mockRestore();
    updateOpenTabs(KEY, items => closeTabs(items, ['wsl:b']));
    expect(shape(saved().items)).toEqual(['mac:a', 'wsl:c']);
    subscribeOpenTabs(KEY, () => undefined);
    localStorage.clear();
    arrive(null);
    expect(openTabItems(KEY)).toEqual([]);
  });
});
