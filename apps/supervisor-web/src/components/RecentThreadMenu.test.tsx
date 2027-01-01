import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import type { RuntimeConfigDto, ThreadDetailDto } from '@pockymoe/shared';
import { setLocale } from '@pockymoe/thread-ui/i18n';
import type { TabFolderActions } from '@pockymoe/thread-ui';
import { RecentThreadMenu } from './RecentThreadMenu';
import { HostCapabilitiesProvider } from '../lib/hostCapabilities';
import { ApiError, fetchRelayAccess, fetchRuntimeConfig, request } from '../lib/api';
vi.mock('../lib/api', async original => ({ ...(await original<typeof import('../lib/api')>()), fetchRelayAccess:vi.fn(), fetchRuntimeConfig:vi.fn(), request:vi.fn() }));
const thread = { key:'local:reply-1',title:'reply 1',href:'/threads/reply-1',favorite:false,subtitle:'Project',status:'idle' };
const detail = { thread:{id:'reply-1',title:'reply 1',workspaceId:'project'} } as ThreadDetailDto;
beforeEach(() => {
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
it.each(['owner', 'shared'])('asks for access to the agent thread itself and offers rename and delete only to its owner (%s)', async kind => {
  vi.mocked(request).mockResolvedValue({ thread: { id: 'child', title: 'child', providerSessionId: 'session-1' } } as ThreadDetailDto);
  vi.mocked(fetchRelayAccess).mockResolvedValue({ kind } as Awaited<ReturnType<typeof fetchRelayAccess>>);
  const onClose = vi.fn(), returnFocus = document.body.appendChild(document.createElement('button'));
  render(<HostCapabilitiesProvider scope="local"><RecentThreadMenu thread={{ ...thread, key: 'dev-1:child', title: 'child' }} currentKey="" context={{ x: 40, y: 40, returnFocus, onClose }}
    onFavorite={vi.fn()} onRenamed={vi.fn()} onRemoved={vi.fn()} onNavigate={vi.fn()} /></HostCapabilitiesProvider>);
  // The details and the access arrive together; the copy item shows they did.
  await waitFor(() => expect(screen.getByRole('menuitem', { name: 'Copy harness session ID' })).toBeEnabled());
  expect(fetchRelayAccess).toHaveBeenCalledWith({ deviceId: 'dev-1', threadId: 'child' });
  for (const name of ['Rename thread', 'Delete thread']) expect(screen.queryAllByRole('menuitem', { name })).toHaveLength(kind === 'owner' ? 1 : 0);
  fireEvent.keyDown(screen.getByRole('menuitem', { name: 'Open thread' }), { key: 'Escape' });
  expect(returnFocus).toHaveFocus();
  await waitFor(() => expect(onClose).toHaveBeenCalled());
  returnFocus.remove();
});
