import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import type { RelayEffectiveAccessDto, RuntimeConfigDto, ThreadDetailDto } from '@pockymoe/shared';
import { setLocale } from '@pockymoe/thread-ui/i18n';
import type { TabFolderActions, ThreadMenuContext, WorkbenchThread } from '@pockymoe/thread-ui';
import { RecentThreadMenu } from './RecentThreadMenu';
import { HostCapabilitiesProvider } from '../lib/hostCapabilities';
import { ApiError, fetchRelayAccess, fetchRuntimeConfig, relayModeActive, request } from '../lib/api';
import { DesktopStoreContext, MobileIndexContext } from '../desktop/data/context';
import type { DesktopIndexStore } from '../desktop/data/store';
import type { DesktopIndex } from '../desktop/data/types';
import { getThreadCaches } from '../pages/threadCaches';
vi.mock('../lib/api', async original => ({ ...(await original<typeof import('../lib/api')>()), fetchRelayAccess:vi.fn(), fetchRuntimeConfig:vi.fn(), relayModeActive:vi.fn(), request:vi.fn() }));
const thread = { key:'local:reply-1',title:'reply 1',href:'/threads/reply-1',favorite:false,subtitle:'Project',status:'idle' };
const detail = { thread:{id:'reply-1',title:'reply 1',workspaceId:'project'} } as ThreadDetailDto;
beforeEach(() => {
  // What one test's menu learned is not known in the next.
  const caches = getThreadCaches();
  caches.recentRelayAccess.clear(); caches.lastThreadLists.clear(); caches.recentThreadDetails.clear();
  vi.mocked(relayModeActive).mockReturnValue(false);
  setLocale('en',false);
  vi.mocked(fetchRuntimeConfig).mockResolvedValue({hostScope:{kind:'treerAgent',hubId:'hub',boundThreadId:'root'}} as RuntimeConfigDto);
  vi.mocked(request).mockResolvedValue(detail);
});
afterEach(() => { cleanup();vi.clearAllMocks(); });
function mount() {
  const renamed=vi.fn().mockResolvedValue(undefined), removed=vi.fn().mockResolvedValue(undefined), navigate=vi.fn(), favorite=vi.fn().mockResolvedValue(undefined);
  render(<HostCapabilitiesProvider scope="local"><RecentThreadMenu thread={thread} currentKey={thread.key} onFavorite={favorite} onRenamed={renamed} onRemoved={removed} onNavigate={navigate} /></HostCapabilitiesProvider>);
  return {renamed,removed,navigate,favorite};
}
it('offers scoped favorite, rename and confirmed deletion, with successful requests', async () => {
  const {renamed,removed,navigate}=mount();
  fireEvent.click(await screen.findByRole('button',{name:'Actions for reply 1'}));
  expect(screen.queryByRole('menuitem', { name: 'Session details' })).toBeNull();
  fireEvent.click(await screen.findByRole('menuitem', { name: 'Rename thread' }));
  fireEvent.change(screen.getByRole('textbox',{name:'Thread title'}),{target:{value:'renamed'}});
  fireEvent.click(screen.getByRole('button',{name:'Save'}));
  await waitFor(() => expect(renamed).toHaveBeenCalledWith('local:reply-1','renamed'));
  expect(request).toHaveBeenCalledWith('api/threads/reply-1',expect.objectContaining({method:'PATCH',body:'{"title":"renamed"}'}));
  fireEvent.click(screen.getByRole('button',{name:'Actions for reply 1'}));
  fireEvent.click(await screen.findByRole('menuitem', { name: 'Delete thread' }));
  expect(removed).not.toHaveBeenCalled();
  fireEvent.click(screen.getByRole('button',{name:'Delete'}));
  await waitFor(() => expect(removed).toHaveBeenCalledWith('local:reply-1'));
  expect(request).toHaveBeenCalledWith('api/threads/reply-1',{method:'DELETE'});
  expect(navigate).toHaveBeenCalled(); expect(screen.queryByRole('alert')).toBeNull();
});
it.each([403,404])('silently removes a stale menu reference (%s)', async status => {
  vi.mocked(request).mockRejectedValue(new ApiError(status,{code:'thread_scope_forbidden',message:'Denied'}));
  const {removed}=mount();
  fireEvent.click(await screen.findByRole('button',{name:'Actions for reply 1'}));
  await waitFor(() => expect(removed).toHaveBeenCalledWith(thread.key));
  expect(screen.queryByRole('dialog')).toBeNull(); expect(screen.queryByText('Denied')).toBeNull();
});
it('names its icons with data-icon for theme packs', async () => {
  mount();
  const trigger = await screen.findByRole('button',{name:'Actions for reply 1'});
  expect(trigger.querySelector('svg')?.getAttribute('data-icon')).toBe('more');
  fireEvent.click(trigger);
  const icon = async (name: string) => (await screen.findByRole('menuitem',{name})).querySelector('svg')?.getAttribute('data-icon');
  expect(await icon('Star thread')).toBe('shortcut');
  expect(await icon('Open thread')).toBe('open');
  expect(await icon('Rename thread')).toBe('rename');
  expect(await icon('Delete thread')).toBe('delete');
});
it('confirms a copy on the item that copied, then closes', async () => {
  const writeText = vi.fn(async () => undefined);
  Object.assign(navigator, { clipboard: { writeText } });
  mount();
  fireEvent.click(await screen.findByRole('button',{name:'Actions for reply 1'}));
  const item = await screen.findByRole('menuitem', { name: 'Copy thread ID' });
  fireEvent.click(item);
  await waitFor(() => expect(item).toHaveAttribute('data-copy-state','copied'));
  // Labelled, so an agent knows it names a Pockymoe thread.
  expect(writeText).toHaveBeenCalledWith('pockymoe_session_id: reply-1');
  expect(item).toHaveTextContent('Copied');
  // No separate notice at the foot of the menu.
  expect(screen.queryByRole('status')).toBeNull();
  await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull(), { timeout: 2000 });
});

it('follows a visible trigger while scrolling without reloading its detail', async () => {
  mount();
  const trigger = await screen.findByRole('button', { name: 'Actions for reply 1' });
  let top = 100;
  vi.spyOn(trigger, 'getBoundingClientRect').mockImplementation(() => new DOMRect(40, top, 40, 40));
  fireEvent.click(trigger);
  const item = await screen.findByRole('menuitem', { name: 'Copy harness session ID' });
  await waitFor(() => expect(request).toHaveBeenCalled());
  const before = vi.mocked(request).mock.calls.length;
  top = 160;
  fireEvent.scroll(window);
  expect(item.closest('.recent-thread-menu')).toHaveStyle({ top: '206px' });
  expect(request).toHaveBeenCalledTimes(before);
});
it('is a menu, and from an editor tab it closes the tab or its neighbours apart from Delete', async () => {
  const close = vi.fn(), closeOthers = vi.fn(), closeRight = vi.fn(), onClose = vi.fn();
  render(<HostCapabilitiesProvider scope="local"><RecentThreadMenu thread={thread} currentKey={thread.key} onFavorite={vi.fn()} onRenamed={vi.fn()} onRemoved={vi.fn()} onNavigate={vi.fn()}
    context={{ x: 10, y: 10, onClose, tab: { close, closeOthers, closeRight } }} /></HostCapabilitiesProvider>);
  const menu = await screen.findByRole('menu', { name: 'Thread actions: reply 1' });
  await screen.findByRole('menuitem', { name: 'Delete thread' });
  const labels = Array.from(menu.querySelectorAll('[role=menuitem], [role=separator]')).map(item => item.getAttribute('role') === 'separator' ? '—' : item.textContent);
  expect(labels.slice(-6)).toEqual(['—', 'Close tab', 'Close other tabs', 'Close tabs to the right', '—', 'Delete thread']);
  fireEvent.click(screen.getByRole('menuitem', { name: 'Close other tabs' }));
  expect(closeOthers).toHaveBeenCalledTimes(1);
  expect(close).not.toHaveBeenCalled();
});
it('files an open conversation: the folders open in place, and one already in a folder can also leave it', async () => {
  const folders = { current: null as string | null, list: [] as { key: string; name: string }[], moveTo: vi.fn(), create: vi.fn() };
  const show = (extra: Partial<TabFolderActions>) => render(<HostCapabilitiesProvider scope="local"><RecentThreadMenu thread={thread} currentKey={thread.key} onFavorite={vi.fn()} onRenamed={vi.fn()} onRemoved={vi.fn()} onNavigate={vi.fn()}
    context={{ x: 10, y: 10, onClose: vi.fn(), tab: { close: vi.fn(), folders: { ...folders, ...extra } } }} /></HostCapabilitiesProvider>);
  const first = show({});
  fireEvent.click(await screen.findByRole('menuitem', { name: 'New folder' }));
  expect(folders.create).toHaveBeenCalledTimes(1);
  expect(screen.queryByRole('menu')).toBeNull();
  first.unmount();
  const list = [{ key: 'folder:f', name: 'Work' }, { key: 'folder:g', name: 'Later' }];
  const second = show({ list });
  const add = await screen.findByRole('menuitem', { name: 'Add to folder' });
  expect(screen.queryByRole('menuitemradio')).toBeNull();
  expect(screen.queryByRole('menuitem', { name: 'Remove from folder' })).toBeNull();
  fireEvent.click(add);
  expect(add).toHaveAttribute('aria-expanded', 'true');
  fireEvent.click(screen.getByRole('menuitemradio', { name: 'Later' }));
  expect(folders.moveTo).toHaveBeenCalledWith('folder:g');
  second.unmount();
  const moveOut = vi.fn();
  show({ list, current: 'folder:f', moveOut });
  fireEvent.click(await screen.findByRole('menuitem', { name: 'Move to another folder' }));
  expect(screen.getByRole('menuitemradio', { name: 'Work' })).toBeChecked();
  expect(screen.getByRole('menuitemradio', { name: 'Work' })).toBeDisabled();
  fireEvent.click(screen.getByRole('menuitem', { name: 'Remove from folder' }));
  expect(moveOut).toHaveBeenCalledTimes(1);
});
it('from an open conversation\'s row, its ⋯ takes it off the open list, apart from Delete', async () => {
  const close = vi.fn();
  render(<HostCapabilitiesProvider scope="local"><RecentThreadMenu thread={thread} currentKey={thread.key} onFavorite={vi.fn()} onRenamed={vi.fn()} onRemoved={vi.fn()} onNavigate={vi.fn()}
    row={{ close }} /></HostCapabilitiesProvider>);
  fireEvent.click(await screen.findByRole('button', { name: 'Actions for reply 1' }));
  const menu = await screen.findByRole('menu', { name: 'Thread actions: reply 1' });
  await screen.findByRole('menuitem', { name: 'Delete thread' });
  const labels = Array.from(menu.querySelectorAll('[role=menuitem], [role=separator]')).map(item => item.getAttribute('role') === 'separator' ? '—' : item.textContent);
  expect(labels.slice(-4)).toEqual(['—', 'Remove from open threads', '—', 'Delete thread']);
  fireEvent.click(screen.getByRole('menuitem', { name: 'Remove from open threads' }));
  expect(close).toHaveBeenCalledTimes(1);
  expect(screen.queryByRole('menu')).toBeNull();
});
it.each([
  ['/threads/next-tab', '/threads/next-tab'],
  [null, null],
])('after deleting, goes where the navigation says (%s), before the tab list changes', async (target, expected) => {
  const order: string[] = [];
  const navigate = vi.fn(() => { order.push('navigate'); }), removed = vi.fn(async () => { order.push('removed'); });
  const hrefAfterRemoving = vi.fn(() => target);
  render(<HostCapabilitiesProvider scope="local"><RecentThreadMenu thread={thread} currentKey={thread.key} onFavorite={vi.fn()} onRenamed={vi.fn()} onRemoved={removed} onNavigate={navigate} hrefAfterRemoving={hrefAfterRemoving} /></HostCapabilitiesProvider>);
  fireEvent.click(await screen.findByRole('button', { name: 'Actions for reply 1' }));
  fireEvent.click(await screen.findByRole('menuitem', { name: 'Delete thread' }));
  fireEvent.click(screen.getByRole('button', { name: 'Delete' }));
  await waitFor(() => expect(removed).toHaveBeenCalledWith('local:reply-1'));
  expect(hrefAfterRemoving).toHaveBeenCalledWith('local:reply-1');
  if (expected) { expect(navigate).toHaveBeenCalledWith(expected, { replace: true }); expect(order).toEqual(['navigate', 'removed']); }
  else expect(navigate).not.toHaveBeenCalled();
});

it('acts on the agent thread it was opened for, never on its open parent', async () => {
  const child = { ...thread, key: 'local:child', title: 'child', href: '/threads/child', rootKey: 'local:reply-1', parentKey: 'local:reply-1' };
  vi.mocked(request).mockResolvedValue({ thread: { id: 'child', title: 'child', workspaceId: 'project' } } as ThreadDetailDto);
  const removed = vi.fn().mockResolvedValue(undefined), navigate = vi.fn(), onClose = vi.fn();
  const returnFocus = document.body.appendChild(document.createElement('button'));
  // The parent is the open page, so deleting the child leaves nothing to navigate away from.
  const hrefAfterRemoving = vi.fn(() => null);
  render(<HostCapabilitiesProvider scope="local"><RecentThreadMenu thread={child} currentKey="local:reply-1" context={{ x: 40, y: 40, returnFocus, onClose }}
    hrefAfterRemoving={hrefAfterRemoving} onFavorite={vi.fn()} onRenamed={vi.fn()} onRemoved={removed} onNavigate={navigate} /></HostCapabilitiesProvider>);
  fireEvent.click(await screen.findByRole('menuitem', { name: 'Delete thread' }));
  expect(screen.queryByRole('menuitem', { name: 'Close tab' })).toBeNull();
  fireEvent.click(screen.getByRole('button', { name: 'Delete' }));
  await waitFor(() => expect(removed).toHaveBeenCalledWith('local:child'));
  expect(vi.mocked(request).mock.calls.filter(([, init]) => init?.method === 'DELETE')).toEqual([['api/threads/child', { method: 'DELETE' }]]);
  expect(vi.mocked(request).mock.calls.some(([path]) => String(path).includes('reply-1'))).toBe(false);
  expect(hrefAfterRemoving).toHaveBeenCalledWith('local:child');
  expect(navigate).not.toHaveBeenCalled();
  returnFocus.remove();
});
it.each(['owner', 'shared'])('asks for access to the agent thread itself and lets only its owner rename and delete (%s)', async kind => {
  vi.mocked(request).mockResolvedValue({ thread: { id: 'child', title: 'child', providerSessionId: 'session-1' } } as ThreadDetailDto);
  vi.mocked(fetchRelayAccess).mockResolvedValue({ kind } as Awaited<ReturnType<typeof fetchRelayAccess>>);
  const onClose = vi.fn(), returnFocus = document.body.appendChild(document.createElement('button'));
  render(<HostCapabilitiesProvider scope="local"><RecentThreadMenu thread={{ ...thread, key: 'dev-1:child', title: 'child' }} currentKey="" context={{ x: 40, y: 40, returnFocus, onClose }}
    onFavorite={vi.fn()} onRenamed={vi.fn()} onRemoved={vi.fn()} onNavigate={vi.fn()} /></HostCapabilitiesProvider>);
  await waitFor(() => expect(screen.getByRole('menuitem', { name: 'Copy harness session ID' })).toBeEnabled());
  await waitFor(() => expect(screen.getByRole('menuitem', { name: 'Delete thread' })).not.toHaveAttribute('aria-busy'));
  expect(fetchRelayAccess).toHaveBeenCalledWith({ deviceId: 'dev-1', threadId: 'child' });
  for (const name of ['Rename thread', 'Delete thread']) expect((screen.getByRole('menuitem', { name }) as HTMLButtonElement).disabled).toBe(kind !== 'owner');
  fireEvent.keyDown(screen.getByRole('menuitem', { name: 'Open thread' }), { key: 'Escape' });
  expect(returnFocus).toHaveFocus();
  await waitFor(() => expect(onClose).toHaveBeenCalled());
  returnFocus.remove();
});

// The menu opens complete and stays still, however slowly the relay and the device answer.
function deferred<T>() {
  let resolve!: (value: T) => void, reject!: (error: unknown) => void;
  const promise = new Promise<T>((done, fail) => { resolve = done; reject = fail; });
  return { promise, resolve, reject };
}
const remote: WorkbenchThread = { ...thread, key: 'dev-1:t-1', title: 'Fix login', href: '/relay/devices/dev-1/threads/t-1', agent: 'codex' };
const remoteThread = { id: 't-1', title: 'Fix login', workspaceId: 'ws-1', provider: 'codex', agentId: 'codex', providerSessionId: 'session-1', updatedAt: '2027-01-01T00:00:00Z' };
const remoteDetail = { thread: remoteThread, workspace: { id: 'ws-1', label: 'App' } } as ThreadDetailDto;
const ownIndex = { devices: [{ id: 'dev-1' }], threads: [{ ...remoteThread, key: 'dev-1:t-1', deviceId: 'dev-1' }], workspaces: [{ id: 'ws-1', deviceId: 'dev-1', label: 'App' }] } as unknown as DesktopIndex;
/** Both requests stay open until the test answers them. */
function slowRequests() {
  const details = deferred<ThreadDetailDto>(), access = deferred<RelayEffectiveAccessDto>();
  vi.mocked(relayModeActive).mockReturnValue(true);
  vi.mocked(fetchRuntimeConfig).mockResolvedValue({} as RuntimeConfigDto);
  vi.mocked(request).mockReturnValue(details.promise);
  vi.mocked(fetchRelayAccess).mockReturnValue(access.promise);
  return { details, access };
}
/** Opened from a tab's right-click; returns what the first frame showed. */
async function openAt(of: WorkbenchThread, index?: DesktopIndex, options: { tab?: ThreadMenuContext['tab']; phone?: boolean } = {}) {
  const store = index ? { getSnapshot: () => index } as DesktopIndexStore : null;
  const Index = options.phone ? MobileIndexContext : DesktopStoreContext;
  const onClose = vi.fn();
  const view = render(<HostCapabilitiesProvider scope="local"><Index.Provider value={store}><RecentThreadMenu thread={of} currentKey="" context={{ x: 10, y: 10, onClose, tab: options.tab }}
    onFavorite={vi.fn()} onRenamed={vi.fn()} onRemoved={vi.fn()} onNavigate={vi.fn()} /></Index.Provider></HostCapabilitiesProvider>);
  const menu = await screen.findByRole('menu');
  return { menu, first: items(menu), view, onClose };
}
const items = (menu: HTMLElement) => Array.from(menu.querySelectorAll<HTMLElement>('[role^=menuitem], [role=separator]'));
const names = (list: HTMLElement[]) => list.map(item => item.getAttribute('role') === 'separator' ? '—' : item.textContent);
const settle = () => act(async () => { await new Promise(resolve => setTimeout(resolve)); });
const OWNER_ITEMS = ['Star thread', 'Open thread', 'Copy thread ID', 'Copy harness session ID', 'Copy Codex deeplink', 'Share thread', 'Rename thread'];

it.each([['desktop', false], ['phone', true]])('opens complete and usable from the account index, before any request answers (%s)', async (_host, phone) => {
  const { details, access } = slowRequests();
  const { menu, first } = await openAt(remote, ownIndex, { tab: { close: vi.fn(), folders: { current: null, list: [], moveTo: vi.fn(), create: vi.fn() } }, phone });
  expect(names(first)).toEqual([...OWNER_ITEMS, '—', 'New folder', '—', 'Close tab', '—', 'Delete thread']);
  for (const item of first) expect(item).not.toBeDisabled();
  const open = screen.getByRole('menuitem', { name: 'Open thread' });
  open.focus();
  access.resolve({ kind: 'owner' } as RelayEffectiveAccessDto);
  await settle();
  details.resolve(remoteDetail);
  await settle();
  // The very same items: none added, removed, replaced or moved.
  expect(items(menu)).toEqual(first);
  for (const [index, item] of items(menu).entries()) expect(item).toBe(first[index]);
  expect(open).toHaveFocus();
});
it('says nothing when a refresh of what it already knows fails', async () => {
  const { details, access } = slowRequests();
  const { menu, first } = await openAt(remote, ownIndex);
  details.reject(new Error('offline')); access.reject(new Error('offline'));
  await settle();
  expect(names(items(menu))).toEqual(names(first));
  for (const item of items(menu)) expect(item).not.toBeDisabled();
  expect(screen.queryByRole('alert')).toBeNull();
  expect(menu.querySelector('.error-mark')).toBeNull();
});
it.each(['sharedDevices', 'projectDevices', 'orgDevices'])('never shows the owner\'s items for a device reached through %s', async list => {
  const { details, access } = slowRequests();
  const index = { devices: [], threads: [], workspaces: [], [list]: [{ id: 'dev-1', deviceId: 'dev-1' }] } as unknown as DesktopIndex;
  const { menu, first } = await openAt(remote, index);
  expect(names(first)).toEqual(OWNER_ITEMS.slice(0, 5));
  access.resolve({ kind: 'shared' } as RelayEffectiveAccessDto); details.resolve(remoteDetail);
  await settle();
  expect(names(items(menu))).toEqual(names(first));
});
it('with nothing known, holds every place and takes the relay\'s answer without waiting for a slow device', async () => {
  const { details, access } = slowRequests();
  const { menu, first } = await openAt(remote);
  expect(names(first)).toEqual([...OWNER_ITEMS, 'Delete thread']);
  expect(screen.getByRole('menuitem', { name: 'Open thread' })).toBeEnabled();
  for (const name of ['Share thread', 'Rename thread', 'Delete thread']) expect(screen.getByRole('menuitem', { name })).toBeDisabled();
  access.resolve({ kind: 'owner' } as RelayEffectiveAccessDto);
  await settle();
  for (const name of ['Rename thread', 'Delete thread']) expect(screen.getByRole('menuitem', { name })).toBeEnabled();
  // Sharing also writes the workspace's name, which only the device knows.
  expect(screen.getByRole('menuitem', { name: 'Share thread' })).toBeDisabled();
  details.resolve(remoteDetail);
  await settle();
  for (const [index, item] of items(menu).entries()) { expect(item).toBe(first[index]); expect(item).not.toBeDisabled(); }
});
it('keeps the places of items that turn out not to apply, says why, and leaves them out next time', async () => {
  const { details, access } = slowRequests();
  const { menu, first, view } = await openAt(remote);
  access.resolve({ kind: 'shared' } as RelayEffectiveAccessDto); details.resolve(remoteDetail);
  await settle();
  expect(names(items(menu))).toEqual(names(first));
  for (const name of ['Share thread', 'Rename thread', 'Delete thread']) expect(screen.getByRole('menuitem', { name })).toBeDisabled();
  fireEvent.click(screen.getAllByRole('button', { name: 'Why it is unavailable' })[0]!);
  expect(screen.getByRole('dialog')).toHaveTextContent('Only the thread’s owner can share, rename or delete it.');
  view.unmount();
  slowRequests();
  expect(names((await openAt(remote)).first)).toEqual(OWNER_ITEMS.slice(0, 5));
});
it('a failed check keeps the items in place and can be retried without leaving the menu', async () => {
  const { details, access } = slowRequests();
  const { menu, first } = await openAt(remote);
  access.reject(new Error('relay unreachable')); details.reject(new Error('device offline'));
  await settle();
  expect(names(items(menu))).toEqual(names(first));
  // Each reason is said once.
  expect(screen.getAllByRole('alert').map(item => item.textContent)).toEqual(['Device unavailable. You can still manage this shortcut.', 'Unable to verify relay permissions.']);
  const again = slowRequests();
  const marks = menu.querySelectorAll<HTMLElement>('.error-mark');
  fireEvent.click(marks[marks.length - 1]!);
  expect(screen.getByRole('dialog')).toHaveTextContent('relay unreachable');
  const retry = screen.getByRole('button', { name: 'Retry' });
  retry.focus(); fireEvent.click(retry);
  expect(menu.querySelector('.error-mark')).toBeNull();
  expect(menu).toContainElement(document.activeElement as HTMLElement);
  again.access.resolve({ kind: 'owner' } as RelayEffectiveAccessDto); again.details.resolve(remoteDetail);
  await settle();
  for (const [index, item] of items(menu).entries()) { expect(item).toBe(first[index]); expect(item).not.toBeDisabled(); }
});
it('keeps the keyboard in the menu when the focused item stops applying', async () => {
  const { access } = slowRequests();
  const { menu } = await openAt(remote, ownIndex);
  screen.getByRole('menuitem', { name: 'Delete thread' }).focus();
  access.resolve({ kind: 'shared' } as RelayEffectiveAccessDto);
  await settle();
  expect(screen.getByRole('menuitem', { name: 'Star thread' })).toHaveFocus();
  fireEvent.keyDown(document.activeElement!, { key: 'ArrowDown' });
  expect(screen.getByRole('menuitem', { name: 'Open thread' })).toHaveFocus();
  expect(menu).toBeInTheDocument();
});
it('a closed agent thread, in no list, still opens with its own items in place', async () => {
  const { details } = slowRequests();
  vi.mocked(relayModeActive).mockReturnValue(false);
  const child = { ...thread, key: 'local:child', title: 'child', agent: 'claude', parentKey: 'local:reply-1', closedAt: '2027-01-01T00:00:00Z' };
  const { menu, first } = await openAt(child);
  expect(names(first)).toEqual(['Star thread', 'Open thread', 'Copy thread ID', 'Copy harness session ID', 'Rename thread', 'Delete thread']);
  expect(first.filter(item => (item as HTMLButtonElement).disabled).map(item => item.textContent)).toEqual(['Copy harness session ID']);
  details.resolve({ thread: { ...remoteThread, id: 'child', title: 'child', provider: 'claude', agentId: 'claude' } } as ThreadDetailDto);
  await settle();
  for (const [index, item] of items(menu).entries()) { expect(item).toBe(first[index]); expect(item).not.toBeDisabled(); }
});
it('without an account index, uses the lists this page read', async () => {
  slowRequests();
  vi.mocked(relayModeActive).mockReturnValue(false);
  getThreadCaches().lastThreadLists.set('local', [{ ...remoteThread, id: 'reply-1', title: 'reply 1' }] as never);
  const { first } = await openAt(thread);
  expect(names(first)).toEqual(['Star thread', 'Open thread', 'Copy thread ID', 'Copy harness session ID', 'Copy Codex deeplink', 'Rename thread', 'Delete thread']);
  for (const item of first) expect(item).not.toBeDisabled();
});

it('reserves the Codex link while the list still has no session ID', async () => {
  const { details } = slowRequests();
  const index = { ...ownIndex, threads: ownIndex.threads.map(row => ({ ...row, providerSessionId: null })) };
  const { menu, first } = await openAt(remote, index);
  const link = screen.getByRole('menuitem', { name: 'Copy Codex deeplink' });
  expect(link).toBeDisabled();
  details.resolve(remoteDetail);
  await waitFor(() => expect(link).toBeEnabled());
  expect(names(items(menu))).toEqual(names(first));
});
