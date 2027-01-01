import { describe, expect, it } from 'vitest';
import { isFolder } from './openTabs';
import { cloudIntent, foldIntent, intentsBetween, isCloudKey, type CloudItem, type CloudState, type CloudTab, type TabIntent } from './tabIntents';

const key = (name: string) => `mac:${name.charCodeAt(0).toString(16).padStart(8, '0')}-0000-4000-8000-000000000000`;
const tab = (name: string): CloudTab => ({ key: key(name), title: name, subtitle: '' });
const shape = (items: readonly CloudItem[]) => items.map(item => isFolder(item) ? `${item.name}(${item.tabs.map(entry => entry.title).join('')})` : item.title).join(' ');
const state = (items: CloudItem[], own: CloudTab[] | null = null, deleted: string[] = []): CloudState => ({ items, own, deleted });
const folder = (id: string, name: string, ...names: string[]) => ({ folder: id, name, tabs: names.map(tab) });
const fold = (from: CloudState, own: boolean, ...intents: TabIntent[]) => intents.reduce((next, intent) => foldIntent(next, intent, own), from);

describe('changes to the account\'s tabs', () => {
  it('are made again on what another browser left, each for what it meant', () => {
    // Elsewhere meanwhile: c closed, d opened, the folder renamed.
    const now = state([tab('d'), folder('f', 'Renamed', 'a'), tab('b')]);
    expect(shape(fold(now, false,
      { type: 'move', key: key('b'), folder: 'f' }, { type: 'move', key: key('c'), folder: 'f' },
      { type: 'refresh', tab: { ...tab('c'), title: 'C!' } }, { type: 'open', tab: tab('e'), after: key('c') },
    ).items)).toBe('d Renamed(ab) e');
    // A tab nobody here knew of keeps its place in a new order.
    expect(shape(fold(state([tab('a'), tab('x'), tab('b')]), false, { type: 'reorder', keys: [key('b'), key('a')] }).items)).toBe('b x a');
    // Filing into a folder that is gone leaves the tab open.
    expect(shape(fold(state([tab('a')]), false, { type: 'move', key: key('a'), folder: 'gone' }).items)).toBe('a');
  });
  it('never bring back what was deleted for good, whoever asks and however', () => {
    const now = state([tab('a')], [tab('a')], []);
    const gone = fold(now, false, { type: 'delete', keys: [key('a')] });
    expect(gone).toEqual({ items: [], own: [], deleted: [key('a')] });
    for (const own of [false, true]) expect(fold(gone, own,
      { type: 'open', tab: tab('a'), after: null }, { type: 'own', tabs: [tab('a')] }, { type: 'import', items: [tab('a'), folder('f', 'F', 'a', 'b')] },
    )).toMatchObject({ deleted: [key('a')], items: [{ folder: 'f', tabs: [tab('b')] }], own: [] });
  });
  it('return the same state when they change nothing', () => {
    const now = state([folder('f', 'F', 'a'), tab('b')], [tab('c')], [key('d')]);
    for (const own of [false, true]) for (const intent of [
      { type: 'open', tab: tab('a'), after: null }, { type: 'close', keys: [key('z')] }, { type: 'delete', keys: [key('d')] },
      { type: 'refresh', tab: tab('z') }, { type: 'rename', folder: 'f', name: 'F' }, { type: 'dissolve', folder: 'gone' }, { type: 'move', key: key('a'), folder: 'f' },
    ] satisfies TabIntent[]) expect(foldIntent(now, intent, own)).toBe(now);
  });
  it('import by folder id, never by name, take in loose tabs, and keep an empty folder', () => {
    const now = state([folder('f', 'Work', 'a'), tab('b'), folder('g', 'Later', 'c')]);
    expect(shape(fold(now, false, { type: 'import', items: [folder('h', 'Work', 'b', 'c', 'd'), folder('f', 'Old name', 'e'), folder('i', 'Empty')] }).items))
      .toBe('Work(ae) Work(bd) Later(c) Empty()');
  });
});

describe('a browser that keeps its loose tabs to itself', () => {
  const now = state([tab('a'), folder('f', 'F', 'b'), tab('c'), folder('g', 'G', 'd')], [tab('x'), tab('c')]);
  it('opens, closes and orders them without touching the shared loose ones', () => {
    const next = fold(now, true, { type: 'open', tab: tab('y'), after: key('x') }, { type: 'close', keys: [key('c'), key('a')] },
      { type: 'reorder', keys: ['folder:g', key('y'), key('a'), 'folder:f', key('x')] });
    expect(shape(next.items)).toBe('a G(d) c F(b)');
    expect(shape(next.own!)).toBe('y x');
  });
  it('shares folders: filing, taking out, ungrouping and closing there reach everyone', () => {
    const filed = fold(now, true, { type: 'move', key: key('x'), folder: 'f' }, { type: 'move', key: key('c'), folder: 'g' });
    expect([shape(filed.items), shape(filed.own!)]).toEqual(['a F(bx) G(dc)', '']);
    const out = fold(filed, true, { type: 'move', key: key('x'), folder: null }, { type: 'dissolve', folder: 'g' }, { type: 'close', keys: [key('b')] });
    // What leaves a folder stays open for everyone, and here.
    expect([shape(out.items), shape(out.own!)]).toEqual(['a F() x d c', 'x d c']);
    expect(shape(fold(now, true, { type: 'createFolder', folder: 'h', name: 'H', tabs: [key('x'), key('c')] }).items)).toBe('a F(b) G(d) H(xc)');
  });
});

it('keeps to this browser what is not the account\'s, and what the relay would refuse', () => {
  expect([key('a'), 'local:61000000-0000-4000-8000-000000000000', 'pockymoe-tour:c27d9e41-5b8a-4f3c-8e61-2d4b7a9c1e01', 'mac:thread-1', 'mac:', 'a b:61000000-0000-4000-8000-000000000000'].map(isCloudKey))
    .toEqual([true, false, false, false, false, false]);
  const extra = { ...tab('a'), href: '/secret', files: [{ thread: 't', path: 'p' }], agent: 'acp:codex' };
  expect(cloudIntent({ type: 'batch', intents: [
    { type: 'close', keys: ['local:x'] }, { type: 'open', tab: extra, after: null },
    { type: 'batch', intents: [{ type: 'import', items: [{ folder: 'f', name: 'F', tabs: [extra, { ...tab('b'), key: 'mac:old' }] }] }] },
    { type: 'refresh', tab: { ...tab('c'), agent: 'not valid', title: 'x'.repeat(9000) } },
  ] })).toEqual({ type: 'batch', intents: [
    { type: 'open', tab: { ...tab('a'), agent: 'acp:codex' }, after: null },
    { type: 'batch', intents: [{ type: 'import', items: [{ folder: 'f', name: 'F', tabs: [{ ...tab('a'), agent: 'acp:codex' }] }] }] },
    { type: 'refresh', tab: { ...tab('c'), title: 'x'.repeat(1000) } },
  ] });
  expect(cloudIntent({ type: 'move', key: 'local:x', folder: 'f' })).toBeNull();
});

it('sums many changes up as few that lead to the same tabs', () => {
  const from = state([tab('a'), folder('f', 'F', 'b', 'c'), folder('g', 'G', 'd'), tab('e')], [tab('a')]);
  const to = fold(from, false, { type: 'close', keys: [key('a')] }, { type: 'delete', keys: [key('e')] }, { type: 'dissolve', folder: 'g' },
    { type: 'createFolder', folder: 'h', name: 'H', tabs: [key('c')] }, { type: 'open', tab: tab('n'), after: null }, { type: 'move', key: key('n'), folder: 'h' },
    { type: 'rename', folder: 'f', name: 'F2' }, { type: 'refresh', tab: { ...tab('b'), title: 'B' } }, { type: 'own', tabs: [tab('x')] }, { type: 'reorder', keys: [key('d'), 'folder:h', 'folder:f'] });
  expect(shape(to.items)).toBe('d H(cn) F2(B)');
  const sum = intentsBetween(from, to);
  expect(fold(from, false, ...sum)).toEqual(to);
  expect(intentsBetween(to, to)).toEqual([]);
});
