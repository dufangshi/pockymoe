import { act, renderHook, waitFor } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { QuickAskConversationDto, QuickAskExchangeDto, ThreadDetailDto, ThreadEventEnvelope } from '@pockymoe/shared';
import { askQuick, clearQuickAsks, createQuickAskConversation, deleteQuickAskConversation, fetchQuickAsks } from '../lib/api';
import { QUICK_ASK_DRAFT, useQuickAsk } from './useQuickAsk';

vi.mock('../lib/api', async original => ({
  ...(await original<typeof import('../lib/api')>()),
  fetchQuickAsks: vi.fn(),
  createQuickAskConversation: vi.fn(),
  askQuick: vi.fn(),
  deleteQuickAskConversation: vi.fn(),
  clearQuickAsks: vi.fn(),
  stopQuickAsk: vi.fn(),
  retryQuickAsk: vi.fn(),
  renameQuickAskConversation: vi.fn(),
}));

const detail = (id: string) => ({
  thread: { id, workspaceId: 'w', title: 'Main', status: 'running' },
  workspace: { id: 'w', label: 'W' },
  totalTurnCount: 3,
  turns: [{ id: 't3', items: [{ id: 'a3', kind: 'agentMessage', text: 'Use a queue per device' }] }],
}) as unknown as ThreadDetailDto;

const exchange = (patch: Partial<QuickAskExchangeDto> = {}): QuickAskExchangeDto => ({
  id: 'x1', conversationId: 'c1', seq: 1, text: 'why?', question: 'why?', answer: '', status: 'answered',
  meta: { refusedTools: 0, parentRunning: false }, createdAt: '2026-12-08T00:00:00Z', ...patch,
});
const conversation = (patch: Partial<QuickAskConversationDto> = {}): QuickAskConversationDto => ({
  id: 'c1', title: null, createdAt: '2026-12-08T00:00:00Z', updatedAt: '2026-12-08T00:00:00Z', exchanges: [], ...patch,
});
const updated = (payload: Extract<ThreadEventEnvelope, { type: 'thread.quickAsk.updated' }>['payload']) =>
  ({ type: 'thread.quickAsk.updated', threadId: 'main', timestamp: '', payload }) as Extract<ThreadEventEnvelope, { type: 'thread.quickAsk.updated' }>;
const delta = (seq: number, text: string, exchangeId = 'x1') =>
  ({ type: 'thread.quickAsk.delta', threadId: 'main', timestamp: '', payload: { conversationId: 'c1', exchangeId, seq, delta: text } }) as Extract<ThreadEventEnvelope, { type: 'thread.quickAsk.delta' }>;

function setup(enabled = true) {
  return renderHook(({ thread, on }) => useQuickAsk({ threadId: thread, detail: detail(thread), deviceId: null, enabled: on }), {
    initialProps: { thread: 'main', on: enabled },
  });
}

describe('useQuickAsk', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    window.localStorage.clear();
    vi.mocked(fetchQuickAsks).mockResolvedValue({ conversations: [] });
  });

  it('starts a conversation with the passage quoted, kept on the device and out of the thread', async () => {
    vi.mocked(createQuickAskConversation).mockImplementation(async (_thread, input) => conversation({
      exchanges: [exchange({ status: 'answering', text: input.ask!.text, question: input.ask!.question!, streamSeq: 0, phase: 'starting' })],
    }));
    const { result } = setup();
    await waitFor(() => expect(fetchQuickAsks).toHaveBeenCalledWith('main', null));
    act(() => result.current.begin({ text: 'a queue per device', turnId: 't3', itemId: 'a3', ref: 't3/a3' }));
    expect(result.current.open).toBe(true);
    expect(result.current.activeId).toBe(QUICK_ASK_DRAFT);
    expect(result.current.quote).toMatchObject({ text: 'a queue per device', turn: 3 });
    act(() => result.current.ask(' why? '));
    expect(result.current.quote).toBeNull();
    const [thread, input] = vi.mocked(createQuickAskConversation).mock.calls[0]!;
    expect(thread).toBe('main');
    expect(input.ask!.text).toBe('why?');
    expect(input.ask!.quote).toMatchObject({ text: 'a queue per device' });
    expect(input.ask!.question).toMatch(/^<pockymoe-quotes>\n<quote id="1" from="assistant" turn="3" ref="t3\/a3">\na queue per device\n<\/quote>\n<\/pockymoe-quotes>\n\n\[QUOTE 1\]\n\nwhy\?$/);
    await waitFor(() => expect(result.current.activeId).toBe('c1'));
    expect(result.current.summary).toMatchObject({ count: 1, answering: true });
  });

  it('streams an answer in order, reads the list again after a gap, and takes the finished copy', async () => {
    vi.mocked(fetchQuickAsks).mockResolvedValue({ conversations: [conversation({ exchanges: [exchange({ status: 'answering', streamSeq: 0 })] })] });
    const { result } = setup();
    await waitFor(() => expect(result.current.conversations).toHaveLength(1));
    act(() => result.current.onEvent(delta(1, 'Because ')));
    act(() => result.current.onEvent(delta(2, 'retries ')));
    act(() => result.current.onEvent(delta(2, 'retries ')));
    expect(result.current.conversations[0]!.exchanges[0]).toMatchObject({ answer: 'Because retries ', streamSeq: 2, phase: 'writing' });
    vi.mocked(fetchQuickAsks).mockResolvedValue({ conversations: [conversation({ exchanges: [exchange({ status: 'answering', streamSeq: 4, answer: 'Because retries share the' })] })] });
    act(() => result.current.onEvent(delta(5, ' queue.')));
    await waitFor(() => expect(result.current.conversations[0]!.exchanges[0]!.streamSeq).toBe(4), { timeout: 2000 });
    act(() => result.current.onEvent(updated({ reason: 'exchange', conversationId: 'c1', exchange: exchange({ answer: 'Because retries share the queue.', meta: { refusedTools: 0, parentRunning: false, model: 'claude-opus-5-5' } }) })));
    expect(result.current.conversations[0]!.exchanges[0]).toMatchObject({ status: 'answered', answer: 'Because retries share the queue.' });
    // A late copy still answering does not undo the finished one.
    act(() => result.current.onEvent(updated({ reason: 'exchange', conversationId: 'c1', exchange: exchange({ status: 'answering', streamSeq: 9 }) })));
    expect(result.current.conversations[0]!.exchanges[0]!.status).toBe('answered');
  });

  it('sends a passage to the conversation on screen while open, and starts a new one when closed', async () => {
    vi.mocked(fetchQuickAsks).mockResolvedValue({ conversations: [conversation({ exchanges: [exchange({ answer: 'ok' })] })] });
    vi.mocked(askQuick).mockResolvedValue(exchange({ id: 'x2', seq: 2, status: 'answering' }));
    const { result } = setup();
    await waitFor(() => expect(result.current.conversations).toHaveLength(1));
    act(() => result.current.begin());
    expect(result.current.activeId).toBe('c1');
    act(() => result.current.begin({ text: 'a queue per device', turnId: 't3', itemId: 'a3', ref: 't3/a3' }));
    expect(result.current.activeId).toBe('c1');
    act(() => result.current.ask('and then?'));
    await waitFor(() => expect(askQuick).toHaveBeenCalledWith('main', 'c1', expect.objectContaining({ text: 'and then?' }), null));
    act(() => result.current.close());
    act(() => result.current.begin({ text: 'a queue per device', turnId: 't3', itemId: 'a3', ref: 't3/a3' }));
    expect(result.current.activeId).toBe(QUICK_ASK_DRAFT);
  });

  it('marks news unread until its conversation is on screen, and reads another thread’s own asides', async () => {
    vi.mocked(fetchQuickAsks).mockResolvedValue({ conversations: [conversation({ exchanges: [exchange({ answer: 'old' })] })] });
    const { result, rerender } = setup();
    await waitFor(() => expect(result.current.conversations).toHaveLength(1));
    // What was there before this device looked is not news.
    await waitFor(() => expect(window.localStorage.getItem('pockymoe.quickAsk.seen.local:main')).toBe('{"c1":1}'));
    expect(result.current.summary.unread).toBe(false);
    act(() => result.current.onEvent(updated({ reason: 'exchange', conversationId: 'c1', exchange: exchange({ id: 'x2', seq: 2, answer: 'new' }) })));
    expect(result.current.summary).toMatchObject({ unread: true, failed: false });
    act(() => result.current.begin());
    await waitFor(() => expect(result.current.summary.unread).toBe(false));
    vi.mocked(fetchQuickAsks).mockResolvedValue({ conversations: [] });
    rerender({ thread: 'other', on: true });
    expect(result.current.open).toBe(false);
    await waitFor(() => expect(fetchQuickAsks).toHaveBeenLastCalledWith('other', null));
    expect(result.current.conversations).toEqual([]);
  });

  it('closes and clears conversations, and hands one to a side chat only once that exists', async () => {
    vi.mocked(fetchQuickAsks).mockResolvedValue({ conversations: [conversation({ exchanges: [exchange({ answer: 'one' })] }), conversation({ id: 'c2', exchanges: [exchange({ id: 'y1', conversationId: 'c2', answer: 'two' }), exchange({ id: 'y2', conversationId: 'c2', seq: 2, status: 'failed', answer: '' })] })] });
    vi.mocked(deleteQuickAskConversation).mockResolvedValue(undefined as never);
    vi.mocked(clearQuickAsks).mockResolvedValue(undefined as never);
    const { result } = setup();
    await waitFor(() => expect(result.current.conversations).toHaveLength(2));
    expect(result.current.exchanges('c2')).toEqual([{ question: 'why?', answer: 'two' }]);
    act(() => result.current.select('c2'));
    const done = result.current.handOff('c2');
    expect(result.current.open).toBe(false);
    expect(deleteQuickAskConversation).not.toHaveBeenCalled();
    act(() => done());
    await waitFor(() => expect(result.current.conversations.map(item => item.id)).toEqual(['c1']));
    expect(result.current.activeId).toBe('c1');
    await act(() => result.current.clear());
    expect(clearQuickAsks).toHaveBeenCalledWith('main', null);
    expect(result.current.conversations).toEqual([]);
    expect(result.current.activeId).toBe(QUICK_ASK_DRAFT);
  });

  it('reads nothing and stays closed where the harness offers no quick ask', () => {
    const { result } = setup(false);
    act(() => result.current.begin());
    expect(result.current.open).toBe(false);
    expect(fetchQuickAsks).not.toHaveBeenCalled();
  });
});
