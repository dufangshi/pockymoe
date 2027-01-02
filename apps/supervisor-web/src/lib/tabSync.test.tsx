import { act, renderHook, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import type { ThreadDto } from '@pockymoe/shared';
import { useWorkbenchNavigation } from '../pages/useWorkbenchNavigation';
import { ApiError, relayModeActive, request } from './api';
import { OPEN_TABS_KEY } from './openTabs';
import { observeSessionActor } from './sessionActor';
import { accountTabs, useTabSyncSettings } from './tabSync';

vi.mock('./api', async original => ({ ...await original<typeof import('./api')>(), request: vi.fn(), relayModeActive: vi.fn(() => true) }));

const id = (n: number) => `0000000${n}-0000-4000-8000-000000000000`, key = (n: number, device = 'wsl') => `${device}:${id(n)}`;
const thread = (n: number, title = `T${n}`) => ({ id: id(n), workspaceId: 'w', title, status: 'idle', createdAt: `2027-01-0${n}` }) as ThreadDto;
const tab = (n: number, device?: string) => ({ key: key(n, device), title: `T${n}`, subtitle: '' });
let users = 0, user = '', doc: { userId: string; revision: number; items: unknown[]; deleted: string[]; browsers: object };
let recents: unknown[], writes: { userId: string; deleted: string[] }[];
/** What another browser of the account made of the tabs, read here. */
const elsewhere = async (items: unknown[], deleted: string[] = []) => { doc = { ...doc, revision: doc.revision + 1, items, deleted }; await act(() => accountTabs(user).engine.sync()); };
const go = (n: number) => window.history.pushState({ key: `k${n}`, idx: n }, '');
const keys = (view: { current: ReturnType<typeof useWorkbenchNavigation> }) => view.current.openTabs.map(entry => entry.key);

beforeEach(() => {
  localStorage.clear(); sessionStorage.clear();
  // Accounts live as long as the page: each test signs in as a new one.
  user = `user-${++users}`; recents = []; writes = [];
  doc = { userId: user, revision: 0, items: [], deleted: [], browsers: {} };
  observeSessionActor(`relay:${user}`);
  vi.mocked(request).mockImplementation(async (path, init) => {
    if (path === 'relay/account/workbench') return init?.method === 'DELETE' ? { threads: [], notifications: [] } : { threads: recents, notifications: [] };
    if (String(path).split('?')[0] === 'relay/account/workbench/tabs') {
      if (init?.method === 'PUT') {
        const body = JSON.parse(String(init.body)); writes.push(body);
        doc = { ...doc, revision: doc.revision + 1, items: body.items, deleted: [...doc.deleted, ...body.deleted] };
      }
      if (path === `relay/account/workbench/tabs?knownRevision=${doc.revision}`) return { userId: doc.userId, revision: doc.revision, unchanged: true };
      return structuredClone(doc);
    }
    if (String(path).includes(id(9))) throw new ApiError(404, { code: 'not_found', message: 'thread not found' });
    if (String(path).startsWith('relay/devices/away/api/threads?')) return [];
    throw new ApiError(503, { code: 'service_unavailable', message: 'offline' });
  });
});
afterEach(() => { window.history.replaceState(null, ''); });

it('a tab closed elsewhere stays closed through a new title and a reload, and opens again when the reader goes there', async () => {
  go(1);
  const list = [thread(1), thread(2)], open = (threads: ThreadDto[]) => renderHook(props => useWorkbenchNavigation(null, props.threads, 'wsl', id(1)), { initialProps: { threads } });
  const page = open(list);
  await waitFor(() => expect(doc.items).toHaveLength(1));
  await elsewhere([tab(2)]);
  page.rerender({ threads: [thread(1, 'Renamed'), thread(2)] });
  const stored = () => accountTabs(user).tabs.items().map(item => 'key' in item && item.key);
  expect(stored()).toEqual([key(2)]);
  // The page itself still stands in the strip while it is read.
  expect(keys(page.result)).toEqual([key(2), key(1)]);
  page.unmount();
  const reloaded = open(list);
  await act(() => accountTabs(user).engine.sync());
  expect(stored()).toEqual([key(2)]);
  reloaded.unmount();
  go(2);
  const again = open(list);
  expect(stored()).toEqual([key(2), key(1)]);
  again.unmount();
});

it('a thread deleted for good leaves every list, the open page\'s too, and says so to the account', async () => {
  go(1);
  recents = [{ deviceId: 'away', threadId: id(9), title: 'Gone', workspaceLabel: 'W', favorite: false }];
  doc.items = [tab(1), tab(2), tab(9, 'away')];
  const page = renderHook(() => useWorkbenchNavigation(null, [thread(1), thread(2)], 'wsl', id(1)));
  await waitFor(() => expect(keys(page.result)).toEqual([key(1), key(2)]));
  await waitFor(() => expect(doc.deleted).toEqual([key(9, 'away')]));
  await act(async () => { await page.result.current.onThreadRemoved(key(2)); });
  await waitFor(() => expect(doc.deleted).toEqual([key(9, 'away'), key(2)]));
  await elsewhere([], [...doc.deleted, key(1)]);
  expect(keys(page.result)).toEqual([]);
  page.unmount();
});

it('a page still mounted after another window signs in as somebody else shows and sends nothing of theirs', async () => {
  go(1);
  localStorage.setItem(OPEN_TABS_KEY, JSON.stringify({ items: [{ ...tab(1), href: '/a' }, { ...tab(3, 'theirs'), href: '/b' }] }));
  const page = renderHook(({ title }) => useWorkbenchNavigation(null, [thread(1, title)], 'wsl', id(1)), { initialProps: { title: 'T1' } });
  // Its device answered for the first; nothing says whose the second is.
  await waitFor(() => expect(doc.items).toEqual([tab(1)]));
  expect(accountTabs(user).tabs.legacyCount()).toBe(1);
  const before = writes.length;
  doc = { ...doc, userId: 'somebody', revision: 0, items: [] };
  act(() => observeSessionActor('relay:somebody'));
  page.rerender({ title: 'Secret' });
  act(() => page.result.current.onCloseTab(key(1)));
  await act(() => accountTabs('somebody').engine.sync());
  expect([writes.length, accountTabs('somebody').tabs.items()]).toEqual([before, []]);
  expect(accountTabs(user).tabs.items()).toHaveLength(1);
  page.unmount();
});

it('gives the settings the sync of the page, and nothing without a relay', async () => {
  doc.items = [tab(1)];
  const settings = renderHook(() => useTabSyncSettings());
  expect(settings.result.current).toMatchObject({ mode: 'shared', status: 'loading', full: false });
  await waitFor(() => expect(settings.result.current.status).toBe('synced'));
  act(() => settings.result.current.setMode('independent'));
  await waitFor(() => expect(settings.result.current).toMatchObject({ mode: 'independent', status: 'synced' }));
  expect(writes.at(-1)).toMatchObject({ browserId: settings.result.current.browserId, browserTabs: [tab(1)] });
  settings.unmount();
  vi.mocked(relayModeActive).mockReturnValue(false);
  const local = renderHook(() => useTabSyncSettings());
  expect(local.result.current.status).toBe('unavailable');
  await expect(local.result.current.restore(1)).rejects.toMatchObject({ reason: 'unavailable' });
  local.unmount();
  vi.mocked(relayModeActive).mockReturnValue(true);
});
