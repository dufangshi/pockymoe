import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { useState } from 'react';
import { afterEach, expect, it, vi } from 'vitest';
import { setLocale } from '@pockymoe/thread-ui/i18n';
import type { ThreadTurnDto } from '@pockymoe/shared';
import { WorkbenchPaletteContext, type SearchMode, type WorkbenchPalette } from '@pockymoe/thread-ui';
import { ConversationSearch } from './ConversationSearch';
import { fetchThreadConversationPage, fetchThreadTurnDetail, searchThreadMessages, searchConversations } from '../lib/api';

vi.mock('../lib/api', () => ({
  searchConversations: vi.fn(), searchThreadMessages: vi.fn(), fetchThreadConversationPage: vi.fn(), fetchThreadTurnDetail: vi.fn(),
  ApiError: class extends Error { constructor(public statusCode: number) { super('not found'); } },
}));
afterEach(() => { cleanup(); setLocale('en'); vi.resetAllMocks(); });
const current = { id: 'live', hasDeferredItems: false, items: [{ id: 'live-msg', kind: 'agentMessage', text: 'Current cobalt reply' }] } as ThreadTurnDto;
const older = { id: 'old', hasDeferredItems: false, items: [{ id: 'old-msg', kind: 'agentMessage', text: 'Older cobalt decision' }] } as ThreadTurnDto;
function Harness({ onSelect = vi.fn(), onNavigate = vi.fn(), allowGlobal = false, turns = [current], palette = null }: {
  onSelect?: ReturnType<typeof vi.fn>; onNavigate?: ReturnType<typeof vi.fn>; allowGlobal?: boolean; turns?: ThreadTurnDto[]; palette?: WorkbenchPalette | null;
}) {
  const [mode, setMode] = useState<SearchMode | null>(null);
  return <WorkbenchPaletteContext.Provider value={palette}>
    <input aria-label="Prompt" /><button onClick={() => setMode('find')}>Find</button>
    <ConversationSearch threadId="thread-1" workspaceId="workspace-1" deviceLabel="Local device" allowGlobal={allowGlobal} onNavigate={onNavigate} turns={turns} open={mode !== null} mode={mode ?? 'palette'} onOpen={setMode} onClose={() => setMode(null)} onSelect={onSelect} />
  </WorkbenchPaletteContext.Provider>;
}
const field = () => screen.getByRole('combobox', { name: 'Search messages' });
const type = (value: string) => fireEvent.change(field(), { target: { value } });
const press = (key: string, init: { shiftKey?: boolean } = {}) => fireEvent.keyDown(field(), { key, ...init });

// The scope is our own menu: open it, then choose the item in its order.
const pickScope = (scope: 'thread' | 'workspace' | 'device') => {
  fireEvent.click(screen.getByRole('button', { name: /^Search scope/ }));
  fireEvent.click(screen.getAllByRole('menuitemradio')[['thread', 'workspace', 'device'].indexOf(scope)]!);
};

it('opens without loading history, searches live text immediately, and fetches only a selected older turn', async () => {
  vi.mocked(searchThreadMessages).mockResolvedValue({ matches: [{ turnId: 'old', itemId: 'old-msg', role: 'Assistant', text: 'Older cobalt decision' }], hasMore: false });
  vi.mocked(fetchThreadTurnDetail).mockResolvedValue(older);
  const onSelect = vi.fn();
  render(<Harness onSelect={onSelect} />);
  fireEvent.click(screen.getByRole('button', { name: 'Search thread' }));
  expect(screen.getByRole('combobox', { name: 'Search messages' })).toHaveFocus();
  expect(searchThreadMessages).not.toHaveBeenCalled();
  expect(fetchThreadConversationPage).not.toHaveBeenCalled();
  fireEvent.change(screen.getByRole('combobox', { name: 'Search messages' }), { target: { value: 'cobalt' } });
  expect(screen.getByRole('option', { name: /Current cobalt reply/ })).toBeVisible();
  await screen.findByRole('option', { name: /Older cobalt decision/ });
  expect(fetchThreadTurnDetail).not.toHaveBeenCalled();
  fireEvent.click(screen.getByRole('option', { name: /Older cobalt decision/ }));
  await waitFor(() => expect(onSelect).toHaveBeenCalledWith([older], 'old', 'old-msg', 'cobalt'));
  expect(fetchThreadTurnDetail).toHaveBeenCalledExactlyOnceWith('thread-1', 'old');
  expect(fetchThreadConversationPage).not.toHaveBeenCalled();
  // The field stays as the thread's find bar at the chosen hit, its list folded away.
  expect(screen.getByRole('status')).toHaveTextContent('2 / 2');
  expect(screen.queryByRole('option')).not.toBeInTheDocument();
  press('ArrowDown');
  expect(screen.getByRole('option', { name: /Older cobalt decision/ })).toHaveAttribute('aria-selected', 'true');
  expect(searchThreadMessages).toHaveBeenCalledTimes(1);
  fireEvent.keyDown(screen.getByRole('combobox', { name: 'Search messages' }), { key: 'Escape' });
  expect(screen.queryByRole('combobox', { name: 'Search messages' })).not.toBeInTheDocument();
  expect(screen.getByRole('button', { name: 'Search thread' })).toHaveFocus();
});

it('cancels stale queries and ignores a response even if transport cannot abort it', async () => {
  let resolveFirst!: (result: { matches: []; hasMore: false }) => void;
  vi.mocked(searchThreadMessages).mockImplementationOnce(() => new Promise(resolve => { resolveFirst = resolve; }));
  vi.mocked(searchThreadMessages).mockResolvedValueOnce({ matches: [{ turnId: 'old', itemId: 'old-msg', role: 'Assistant', text: 'Newest keyword' }], hasMore: false });
  render(<Harness turns={[]} />);
  fireEvent.click(screen.getByRole('button', { name: 'Search thread' }));
  fireEvent.change(screen.getByRole('combobox', { name: 'Search messages' }), { target: { value: 'first' } });
  await waitFor(() => expect(searchThreadMessages).toHaveBeenCalledTimes(1));
  const signal = vi.mocked(searchThreadMessages).mock.calls[0]![2]!;
  fireEvent.change(screen.getByRole('combobox', { name: 'Search messages' }), { target: { value: 'keyword' } });
  expect(signal.aborted).toBe(true);
  await screen.findByRole('option', { name: /Newest keyword/ });
  resolveFirst({ matches: [], hasMore: false });
  await waitFor(() => expect(screen.getByRole('option', { name: /Newest keyword/ })).toBeVisible());
});

it('uses full pages on old Supervisors without per-turn hydration, and cancels outside clicks', async () => {
  const { ApiError } = await import('../lib/api');
  vi.mocked(searchThreadMessages).mockRejectedValue(new ApiError(404, {} as never));
  vi.mocked(fetchThreadConversationPage).mockResolvedValue({ turns: [older, current], totalTurnCount: 2 } as never);
  render(<Harness />);
  fireEvent.click(screen.getByRole('button', { name: 'Search thread' }));
  fireEvent.change(screen.getByRole('combobox', { name: 'Search messages' }), { target: { value: 'cobalt' } });
  await screen.findByRole('option', { name: /Older cobalt decision/ });
  expect(fetchThreadConversationPage).toHaveBeenCalledTimes(1);
  expect(fetchThreadTurnDetail).not.toHaveBeenCalled();
  fireEvent.pointerDown(document.body);
  expect(screen.queryByRole('combobox', { name: 'Search messages' })).not.toBeInTheDocument();
});

const globalMatch = {
  threadId: 'other-thread', threadTitle: 'Earlier decision', workspaceId: 'workspace-1', workspaceLabel: 'Project',
  workspacePath: '/project', turnId: 'old', itemId: 'old-msg', kind: 'message' as const,
  role: 'Assistant', text: 'Older cobalt decision', createdAt: '2030-01-01',
};
it('searches authorized scopes with pagination and keyboard navigation without scanning histories', async () => {
  vi.mocked(searchConversations).mockResolvedValueOnce({ matches: [globalMatch], hasMore: true, nextOffset: 50, scope: 'device' });
  vi.mocked(searchConversations).mockResolvedValueOnce({ matches: [{ ...globalMatch, text: 'Next cobalt page' }], hasMore: false, nextOffset: null, scope: 'device' });
  const onNavigate = vi.fn();
  render(<Harness allowGlobal onNavigate={onNavigate} />);
  fireEvent.click(screen.getByRole('button', { name: 'Search thread' }));
  pickScope('workspace');
  fireEvent.change(screen.getByRole('combobox', { name: 'Search messages' }), { target: { value: 'cobalt' } });
  await screen.findByRole('option', { name: /Earlier decision.*Older cobalt decision/ });
  expect(searchConversations).toHaveBeenCalledWith('cobalt', 'workspace-1', 0, expect.any(AbortSignal));
  expect(screen.queryByRole('option', { name: /Current cobalt reply/ })).not.toBeInTheDocument();
  fireEvent.click(screen.getByRole('button', { name: 'Next results' }));
  await screen.findByRole('option', { name: /Next cobalt page/ });
  expect(searchConversations).toHaveBeenLastCalledWith('cobalt', 'workspace-1', 50, expect.any(AbortSignal));
  fireEvent.keyDown(screen.getByRole('combobox', { name: 'Search messages' }), { key: 'Enter' });
  expect(onNavigate).toHaveBeenCalledWith(expect.objectContaining({ threadId: 'other-thread', itemId: 'old-msg' }), 'cobalt');
  expect(fetchThreadConversationPage).not.toHaveBeenCalled();
  expect(fetchThreadTurnDetail).not.toHaveBeenCalled();
  expect(searchThreadMessages).not.toHaveBeenCalled();
});
it('cancels global queries on scope changes and reports failure without falling back to browser history scans', async () => {
  let resolveFirst!: (result: Awaited<ReturnType<typeof searchConversations>>) => void;
  vi.mocked(searchConversations).mockImplementationOnce(() => new Promise(resolve => { resolveFirst = resolve; }));
  vi.mocked(searchConversations).mockRejectedValueOnce(new Error('Device unavailable'));
  render(<Harness allowGlobal turns={[]} />);
  fireEvent.click(screen.getByRole('button', { name: 'Search thread' }));
  pickScope('device');
  fireEvent.change(screen.getByRole('combobox', { name: 'Search messages' }), { target: { value: 'cobalt' } });
  await waitFor(() => expect(searchConversations).toHaveBeenCalledTimes(1));
  const signal = vi.mocked(searchConversations).mock.calls[0]![3]!;
  pickScope('workspace');
  expect(signal.aborted).toBe(true);
  await screen.findByRole('alert');
  resolveFirst({ matches: [globalMatch], hasMore: false, nextOffset: null, scope: 'device' });
  expect(screen.getByRole('alert')).toHaveTextContent('Device unavailable');
  expect(screen.queryByRole('option', { name: /Earlier decision/ })).not.toBeInTheDocument();
  expect(fetchThreadConversationPage).not.toHaveBeenCalled();
});
it('never offers global scopes for a thread-only share and closes an in-flight query', async () => {
  vi.mocked(searchThreadMessages).mockImplementation(() => new Promise(() => {}));
  render(<Harness turns={[]} />);
  fireEvent.click(screen.getByRole('button', { name: 'Search thread' }));
  expect(screen.queryByRole('option', { name: 'This device' })).not.toBeInTheDocument();
  expect(screen.queryByRole('option', { name: 'This workspace' })).not.toBeInTheDocument();
  fireEvent.change(screen.getByRole('combobox', { name: 'Search messages' }), { target: { value: 'query' } });
  await waitFor(() => expect(searchThreadMessages).toHaveBeenCalledTimes(1));
  const signal = vi.mocked(searchThreadMessages).mock.calls[0]![2]!;
  fireEvent.keyDown(screen.getByRole('combobox', { name: 'Search messages' }), { key: 'Escape' });
  expect(signal.aborted).toBe(true);
  expect(searchConversations).not.toHaveBeenCalled();
});

it.each([
  { scope: 'device', locale: 'en', trigger: 'Search thread', input: 'Search messages', scopeLabel: 'Search scope',
    hint: 'This search scope is currently unavailable on this device. Update the device runtime, verify the workspace still exists, or search this thread instead.' },
  { scope: 'workspace', locale: 'zh-CN', trigger: '搜索线程', input: '搜索消息', scopeLabel: '搜索范围',
    hint: '此设备上的搜索范围暂不可用。请更新设备运行时、检查工作区是否仍存在，或改为搜索当前线程。' },
])('explains $scope 404 in $locale and waits for an explicit switch before using thread fallback', async ({ scope, locale, trigger, input, scopeLabel, hint }) => {
  const { ApiError } = await import('../lib/api');
  vi.mocked(searchConversations).mockRejectedValue(new ApiError(404, {} as never));
  vi.mocked(searchThreadMessages).mockRejectedValue(new ApiError(404, {} as never));
  vi.mocked(fetchThreadConversationPage).mockResolvedValue({ turns: [older], totalTurnCount: 1 } as never);
  setLocale(locale);
  render(<Harness allowGlobal turns={[]} />);
  fireEvent.click(screen.getByRole('button', { name: trigger }));
  const picker = () => screen.getByRole('button', { name: new RegExp(`^${scopeLabel}`) });
  const choose = (value: string) => {
    fireEvent.click(picker());
    fireEvent.click(screen.getAllByRole('menuitemradio')[['thread', 'workspace', 'device'].indexOf(value)]!);
  };
  choose(scope);
  fireEvent.change(screen.getByRole('combobox', { name: input }), { target: { value: 'cobalt' } });
  expect(await screen.findByRole('alert')).toHaveTextContent(hint);
  // The trigger names the chosen scope, not the current conversation.
  const threadName = locale === 'en' ? 'This thread' : '当前线程';
  expect(picker().textContent).not.toBe(threadName);
  expect(searchConversations).toHaveBeenCalledTimes(1);
  expect(searchThreadMessages).not.toHaveBeenCalled();
  expect(fetchThreadConversationPage).not.toHaveBeenCalled();
  expect(fetchThreadTurnDetail).not.toHaveBeenCalled();
  const scoped = picker().textContent;
  choose('thread');
  await screen.findByRole('option', { name: /Older cobalt decision/ });
  expect(picker().textContent).not.toBe(scoped);
  expect(picker().textContent).toBe(threadName);
  expect(screen.queryByRole('alert')).not.toBeInTheDocument();
  expect(searchThreadMessages).toHaveBeenCalledExactlyOnceWith('thread-1', 'cobalt', expect.any(AbortSignal));
  expect(fetchThreadConversationPage).toHaveBeenCalledTimes(1);
  expect(searchConversations).toHaveBeenCalledTimes(1);
});
it('keeps a global permission denial separate from an unavailable endpoint', async () => {
  const { ApiError } = await import('../lib/api');
  const denied = new ApiError(403, {} as never);
  denied.message = 'Access denied';
  vi.mocked(searchConversations).mockRejectedValue(denied);
  render(<Harness allowGlobal turns={[]} />);
  fireEvent.click(screen.getByRole('button', { name: 'Search thread' }));
  pickScope('device');
  fireEvent.change(screen.getByRole('combobox', { name: 'Search messages' }), { target: { value: 'cobalt' } });
  expect(await screen.findByRole('alert')).toHaveTextContent('Access denied');
  expect(screen.getByRole('alert')).not.toHaveTextContent('Update the device runtime');
  expect(fetchThreadConversationPage).not.toHaveBeenCalled();
  expect(searchThreadMessages).not.toHaveBeenCalled();
});
it('keeps a failed search to a short line whose mark gives the reason and retries it', async () => {
  vi.mocked(searchConversations).mockRejectedValueOnce(new Error('Device unavailable'))
    .mockResolvedValueOnce({ matches: [globalMatch], hasMore: false, nextOffset: null, scope: 'device' });
  render(<Harness allowGlobal turns={[]} />);
  fireEvent.click(screen.getByRole('button', { name: 'Search thread' }));
  pickScope('device');
  fireEvent.change(screen.getByRole('combobox', { name: 'Search messages' }), { target: { value: 'cobalt' } });
  expect(await screen.findByText('Search failed.')).toBeVisible();
  fireEvent.click(screen.getByRole('button', { name: 'Why it failed' }));
  const bubble = screen.getByRole('dialog', { name: 'Why it failed' });
  expect(bubble).toHaveTextContent('Device unavailable');
  // Tapping the bubble keeps the search open.
  fireEvent.pointerDown(bubble);
  fireEvent.click(within(bubble).getByRole('button', { name: 'Retry' }));
  expect(await screen.findByRole('option', { name: /Earlier decision/ })).toBeVisible();
  expect(searchConversations).toHaveBeenCalledTimes(2);
});
it('names the search glyph with data-icon for theme packs', () => {
  render(<Harness />);
  expect(screen.getByRole('button', { name: 'Search thread' }).querySelector('svg')?.getAttribute('data-icon')).toBe('search');
});

const hit = (turnId: string, itemId: string, text = `cobalt ${itemId}`) => ({ turnId, itemId, role: 'Assistant', text });
it('steps through the hits of the thread, loading turns that are not on the page', async () => {
  // Two messages of one turn come as written; they are numbered newest first.
  vi.mocked(searchThreadMessages).mockResolvedValue({ matches: [hit('live', 'live-msg'), hit('old', 'old-ask'), hit('old', 'old-msg')], hasMore: false });
  vi.mocked(fetchThreadTurnDetail).mockResolvedValue(older);
  const onSelect = vi.fn();
  render(<Harness onSelect={onSelect} />);
  fireEvent.click(screen.getByRole('button', { name: 'Find' }));
  expect(screen.queryByRole('listbox')).not.toBeInTheDocument();
  type('cobalt');
  await screen.findByText('1 / 3');
  const at = () => onSelect.mock.calls.at(-1)?.slice(1, 3);
  press('Enter');
  await waitFor(() => expect(at()).toEqual(['live', 'live-msg']));
  expect(fetchThreadTurnDetail).not.toHaveBeenCalled();
  press('Enter');
  await waitFor(() => expect(at()).toEqual(['old', 'old-msg']));
  expect(fetchThreadTurnDetail).toHaveBeenCalledWith('thread-1', 'old');
  expect(screen.getByRole('status')).toHaveAccessibleName('2 of 3');
  fireEvent.click(screen.getByRole('button', { name: 'Next (earlier)' }));
  await waitFor(() => expect(at()).toEqual(['old', 'old-ask']));
  // Past the oldest it starts again; Shift+Enter goes back.
  press('Enter');
  await waitFor(() => expect(at()).toEqual(['live', 'live-msg']));
  press('Enter', { shiftKey: true });
  await waitFor(() => expect(at()).toEqual(['old', 'old-ask']));
  // Reading around the hit leaves the bar; a new word starts over.
  fireEvent.pointerDown(document.body);
  expect(field()).toBeVisible();
  type('current');
  expect(await screen.findByRole('option', { name: /Current cobalt reply/ })).toBeVisible();
});
it('says when there are more hits than one search returns', async () => {
  vi.mocked(searchThreadMessages).mockResolvedValue({ matches: [hit('live', 'live-msg')], hasMore: true });
  render(<Harness />);
  fireEvent.click(screen.getByRole('button', { name: 'Find' }));
  type('cobalt');
  expect(await screen.findByText('1 / 1+')).toBeVisible();
});

const thread = (key: string, title: string) => ({ key, title, subtitle: 'Project', href: `/threads/${key}`, status: 'waiting', favorite: false });
const makePalette = () => ({
  recents: [thread('local:t1', 'Orders table')], threads: [thread('local:t1', 'Orders table'), thread('local:t2', 'Discount rounding')],
  commands: [{ id: 'terminal', label: 'Open terminal', shortcut: 'Ctrl+`', run: vi.fn() }, { id: 'settings', label: 'Settings', run: vi.fn() }], onNavigate: vi.fn(),
});
it('starts as two groups with shortcuts and filters both while messages are searched below', async () => {
  vi.mocked(searchConversations).mockResolvedValue({ matches: [
    { ...globalMatch, threadId: 't2', threadTitle: 'Discount rounding', turnId: null, itemId: null, kind: 'title', role: 'Title' },
    { ...globalMatch, threadId: 't9', threadTitle: 'Discount codes', turnId: null, itemId: null, kind: 'title', role: 'Title' },
    { ...globalMatch, threadId: 't9', threadTitle: 'Discount codes', text: 'a discount code' }], hasMore: false, nextOffset: null, scope: 'device' });
  const palette = makePalette(), onNavigate = vi.fn();
  render(<Harness allowGlobal palette={palette} onNavigate={onNavigate} />);
  fireEvent.click(screen.getByRole('button', { name: 'Search thread' }));
  const groups = () => screen.getAllByRole('group').map(group => [group.getAttribute('aria-label'), within(group).getAllByRole('option').map(option => option.textContent)]);
  expect(groups()).toEqual([['Recent threads', ['Orders tableProject']], ['Actions', ['Open terminalCtrl+`', 'Settings']]]);
  expect(searchConversations).not.toHaveBeenCalled();
  type('discount');
  await screen.findByRole('group', { name: 'Messages' });
  // A thread this page does not list is found by title on the device; one it lists is not repeated.
  expect(groups().slice(0, 1)).toEqual([['Threads', ['Discount roundingProject', 'Discount codesProject']]]);
  expect(screen.queryByRole('group', { name: 'Actions' })).not.toBeInTheDocument();
  press('Enter');
  expect(palette.onNavigate).toHaveBeenCalledExactlyOnceWith('/threads/local:t2');
  expect(screen.queryByRole('combobox')).not.toBeInTheDocument();
});
it('runs an action after giving focus back, and starts empty the next time', async () => {
  const palette = makePalette();
  render(<Harness palette={palette} />);
  const prompt = screen.getByLabelText('Prompt');
  const open = () => { prompt.focus(); fireEvent.click(screen.getByRole('button', { name: 'Search thread' })); };
  palette.commands[1]!.run.mockImplementation(() => expect(prompt).toHaveFocus());
  open(); type('sett'); press('Enter');
  expect(palette.commands[1]!.run).toHaveBeenCalledOnce();
  open();
  expect(field()).toHaveValue('');
  expect(screen.getAllByRole('option')).toHaveLength(3);
  press('ArrowUp');
  expect(screen.getByRole('option', { name: /Settings/ })).toHaveAttribute('aria-selected', 'true');
  press('Escape');
  expect(prompt).toHaveFocus();
  expect(palette.commands[1]!.run).toHaveBeenCalledOnce();
});
