// Users › Registration links against the relay's list shape: search, status
// filter and pages on the relay, the link window (new and copied again),
// legacy links that cannot be copied again, and revoking with a confirmation.
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { MemoryRouter } from 'react-router-dom';
import { afterEach, beforeAll, describe, expect, it, vi } from 'vitest';
import { setLocale } from '@pockymoe/thread-ui/i18n';
import type { RelaySessionDto } from '@pockymoe/shared';
import links from './__fixtures__/registration-links.json';

vi.setConfig({ testTimeout: 20_000 });

const calls: Array<{ path: string; method: string }> = [];
let empty = false;

function respond(path: string, method: string) {
  const route = path.replace(/^relay\/admin\/?/, '').split('?')[0] ?? '';
  if (route === 'registration-links' && method === 'POST') return { id: '9d0e1f2a-0000-4000-8000-000000000001', token: 'NEW-TOKEN', expiresAt: 1796745600000 };
  if (route.endsWith('/reveal')) return { id: route.split('/')[1], token: 'AGAIN-TOKEN' };
  if (method === 'DELETE') return undefined;
  if (route === 'registration-links') return empty ? { ...links, items: [], total: 0 } : links;
  if (route === 'attention') return { pendingRegistrations: 0, oldestPendingAt: null };
  throw Object.assign(new Error('not found'), { statusCode: 404 });
}

vi.mock('../../lib/api', async (importOriginal) => {
  const actual = await importOriginal<typeof import('../../lib/api')>();
  return {
    ...actual,
    request: vi.fn(async (input: string, init?: RequestInit) => {
      const method = init?.method ?? 'GET';
      calls.push({ path: String(input), method });
      return structuredClone(respond(String(input), method));
    }),
  };
});

vi.mock('../../components/RelaySecurity', () => ({ RelaySecurityPanel: () => null }));

const { RelayAdminConsole } = await import('./RelayAdminConsole');
const session = { authenticated: true, registrationEnabled: true, user: { id: 'admin', username: 'opsadmin', email: 'ops@relay.example', role: 'admin', enabled: true, createdAt: '2026-01-01T00:00:00Z' } } as RelaySessionDto;

function renderLinks(query = '') {
  return render(
    <MemoryRouter initialEntries={[`/relay-admin?tab=users&sub=links${query}`]}>
      <RelayAdminConsole onLogout={() => undefined} onUnauthorized={() => undefined} session={session} />
    </MemoryRouter>,
  );
}

const listCalls = () => calls.filter((call) => call.method === 'GET' && call.path.startsWith('relay/admin/registration-links'));

beforeAll(() => setLocale('en', false));
afterEach(() => {
  cleanup();
  calls.length = 0;
  empty = false;
  localStorage.clear();
});

describe('registration links', () => {
  it('lists links like the users: status by shape and word, pages, and a menu only where there is something to do', async () => {
    renderLinks();
    const table = within(await screen.findByRole('region', { name: 'Registration links' })).getByRole('table');
    expect(within(table).getAllByRole('row')).toHaveLength(links.items.length + 1);
    expect(screen.getByText(`1–25 of ${links.total}`)).toBeInTheDocument();
    for (const word of ['Used', 'Revoked', 'Expired']) expect(within(table).getAllByText(word).length).toBeGreaterThan(0);
    expect(within(table).getByText('linyue')).toBeInTheDocument();
    // The active link and the legacy one have a ⋯ menu; used, revoked and expired ones do not.
    expect(within(table).getAllByRole('button', { name: /^Actions for link/ })).toHaveLength(2);
    // The legacy link says why it cannot be copied again.
    const why = within(table).getByRole('button', { name: 'Why it is unavailable' });
    fireEvent.click(why);
    expect((await screen.findAllByText(/created before links could be copied again/)).length).toBeGreaterThan(0);
    fireEvent.click(within(table).getByRole('button', { name: 'Actions for link c41e9b05' }));
    const legacyMenu = await screen.findByRole('menu', { name: 'Actions for link c41e9b05' });
    expect(within(legacyMenu).queryByRole('menuitem', { name: 'Copy link…' })).toBeNull();
    expect(within(legacyMenu).getByRole('menuitem', { name: 'Revoke link…' })).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'Next page' }));
    await waitFor(() => expect(listCalls().some((call) => call.path.includes('page=2'))).toBe(true));
  });

  it('asks the relay for the search, the status filter and the sort', async () => {
    renderLinks();
    within(await screen.findByRole('region', { name: 'Registration links' })).getByRole('table');
    fireEvent.change(screen.getByRole('searchbox', { name: 'Search link ID or account' }), { target: { value: 'liny' } });
    await waitFor(() => expect(listCalls().some((call) => call.path.includes('q=liny'))).toBe(true));
    fireEvent.click(within(screen.getByRole('group', { name: 'Filter registration links' })).getByRole('button', { name: /^Status/ }));
    const menu = await screen.findByRole('menu', { name: 'Status' });
    fireEvent.click(within(menu).getByRole('menuitemradio', { name: /Used\s*17/ }));
    await waitFor(() => expect(listCalls().some((call) => call.path.includes('status=used') && call.path.includes('q=liny'))).toBe(true));
    fireEvent.click(screen.getByRole('button', { name: /^Expires/ }));
    await waitFor(() => expect(listCalls().some((call) => call.path.includes('sort=expires') && call.path.includes('dir=desc'))).toBe(true));
  });

  it('shows a new link in a window with Copy at the bottom', async () => {
    renderLinks();
    within(await screen.findByRole('region', { name: 'Registration links' })).getByRole('table');
    fireEvent.click(screen.getByRole('button', { name: 'Create registration link' }));
    const dialog = await screen.findByRole('dialog', { name: 'Registration link created' });
    expect(within(dialog).getByText(/#register=NEW-TOKEN$/)).toBeInTheDocument();
    expect(within(dialog).getByRole('button', { name: 'Copy link' })).toBeInTheDocument();
    expect(within(dialog).getByRole('button', { name: 'Close' })).toBeInTheDocument();
    expect(calls.some((call) => call.method === 'POST' && call.path === 'relay/admin/registration-links')).toBe(true);
  });

  it('copies an active link again: the window reads it from the relay', async () => {
    renderLinks();
    const table = within(await screen.findByRole('region', { name: 'Registration links' })).getByRole('table');
    fireEvent.click(within(table).getByRole('button', { name: 'Actions for link 7f3c2a91' }));
    fireEvent.click(await screen.findByRole('menuitem', { name: 'Copy link…' }));
    const dialog = await screen.findByRole('dialog', { name: 'Registration link' });
    expect(await within(dialog).findByText(/#register=AGAIN-TOKEN$/)).toBeInTheDocument();
    expect(calls.some((call) => call.method === 'POST' && call.path === `relay/admin/registration-links/${links.items[0]!.id}/reveal`)).toBe(true);
  });

  it('revokes only after the confirmation', async () => {
    renderLinks();
    const table = within(await screen.findByRole('region', { name: 'Registration links' })).getByRole('table');
    fireEvent.click(within(table).getByRole('button', { name: 'Actions for link 7f3c2a91' }));
    fireEvent.click(await screen.findByRole('menuitem', { name: 'Revoke link…' }));
    const confirm = await screen.findByRole('dialog', { name: 'Revoke link' });
    expect(calls.some((call) => call.method === 'DELETE')).toBe(false);
    fireEvent.click(within(confirm).getByRole('button', { name: 'Revoke link' }));
    await waitFor(() => expect(calls.some((call) => call.method === 'DELETE' && call.path.endsWith(links.items[0]!.id))).toBe(true));
  });

  it('tells an empty list from a filtered one', async () => {
    empty = true;
    renderLinks();
    expect(await screen.findByText('No registration links yet.')).toBeInTheDocument();
    cleanup();
    renderLinks('&status=revoked');
    expect(await screen.findByText('No registration links match.')).toBeInTheDocument();
  });
});
