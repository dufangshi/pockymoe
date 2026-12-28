import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { MemoryRouter, Route, Routes } from 'react-router-dom';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { setLocale } from '@pockymoe/thread-ui/i18n';
import { AppShellNavContext, type AppShellNavContextValue } from './AppShellNavContext';
import { PageSearch } from './PageSearch';
import { searchHitHref } from './usePageSearch';

const api = vi.hoisted(() => ({ relay: false, fetchThreads: vi.fn(async () => []), search: vi.fn() }));
vi.mock('../lib/api', async original => ({ ...await original<typeof import('../lib/api')>(), relayModeActive: () => api.relay, fetchThreads: api.fetchThreads, searchConversations: api.search }));
vi.mock('../pages/useWorkbenchNavigation', () => ({ useWorkbenchNavigation: () => ({ threads: [{ key: 'local:t1', title: 'Orders table', subtitle: 'Shop', href: '/threads/t1', status: 'idle', favorite: false }] }) }));
const openNewThread = vi.hoisted(() => vi.fn());
vi.mock('./create/CreateWindows', () => ({ useCreateWindows: () => ({ openNewThread }) }));

const openSettings = vi.fn();
const show = (path = '/workspaces', page = <main><input aria-label="Page" /></main>, shell: Partial<AppShellNavContextValue> = {}) => render(
  <MemoryRouter initialEntries={[path]}><AppShellNavContext.Provider value={{ effectiveTheme: 'light', setThemeMode: vi.fn(), openSettings, ...shell } as unknown as AppShellNavContextValue}>
    <Routes><Route path="/threads/:id" element={<p>thread page</p>} /><Route path="*" element={page} /></Routes><PageSearch />
  </AppShellNavContext.Provider></MemoryRouter>);
const key = () => fireEvent.keyDown(document.activeElement ?? document.body, { key: 'k', ctrlKey: true });
beforeEach(() => { setLocale('en', false); api.relay = false; vi.clearAllMocks(); });
afterEach(cleanup);

it('opens the same search over a page without a workbench, and goes to a thread', async () => {
  show();
  screen.getByLabelText('Page').focus();
  expect(key()).toBe(false);
  expect(screen.getAllByRole('group').map(group => group.getAttribute('aria-label'))).toEqual(['Recent threads', 'Actions']);
  fireEvent.keyDown(screen.getByRole('combobox'), { key: 'Escape' });
  expect(screen.getByLabelText('Page')).toHaveFocus();
  key();
  fireEvent.keyDown(screen.getByRole('combobox'), { key: 'Enter' });
  expect(await screen.findByText('thread page')).toBeVisible();
  expect(screen.queryByRole('combobox')).not.toBeInTheDocument();
});
it('leaves the key alone under settings and where a workbench answers', () => {
  const view = show('/workspaces', undefined, { settingsOpen: true });
  expect(key()).toBe(true);
  view.unmount();
  show('/workspaces', <main><div className="matter-workbench" /></main>);
  expect(key()).toBe(true);
  expect(screen.queryByRole('combobox')).not.toBeInTheDocument();
});
it('searches no device from an account page of the relay', async () => {
  api.relay = true;
  show('/relay-account');
  key();
  fireEvent.change(screen.getByRole('combobox'), { target: { value: 'orders' } });
  expect(screen.getByRole('option', { name: /Orders table/ })).toBeVisible();
  await waitFor(() => new Promise(resolve => setTimeout(resolve, 300)));
  expect(api.search).not.toHaveBeenCalled();
  expect(api.fetchThreads).not.toHaveBeenCalled();
});
it('links a hit to its message, and a title to its thread', () => {
  expect(searchHitHref({ threadId: 't', turnId: 'a', itemId: 'b' }, 'x y', null)).toBe('/threads/t?searchTurn=a&searchItem=b&searchQuery=x+y');
  expect(searchHitHref({ threadId: 't', turnId: null, itemId: null }, 'x', 'dev')).toBe('/devices/dev/threads/t');
});
