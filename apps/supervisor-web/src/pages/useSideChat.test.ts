import { act, renderHook, waitFor } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { SideChatCreatedDto, ThreadDetailDto, ThreadDto } from '@pockymoe/shared';
import type { QuoteScope } from '@pockymoe/thread-ui';
import { createSideChat, deviceRequest } from '../lib/api';
import { sideChatParent, toPromptQuote, useSideChat } from './useSideChat';

vi.mock('../lib/api', async original => ({
  ...(await original<typeof import('../lib/api')>()),
  createSideChat: vi.fn(),
  deviceRequest: vi.fn(),
  fetchSideChats: vi.fn(),
}));

const detail = {
  thread: { id: 'main', workspaceId: 'w', title: 'Main', status: 'running' },
  workspace: { id: 'w', label: 'W' },
  totalTurnCount: 12,
  turns: [
    { id: 't11', items: [{ id: 'u11', kind: 'userMessage', text: 'why?' }, { id: 'a11', kind: 'agentMessage', text: 'The cache is cold' }] },
    { id: 't12', items: [] },
  ],
} as unknown as ThreadDetailDto;
const side = { id: 'side-1', workspaceId: 'w', title: 'Side chat', sideOfThreadId: 'main' } as ThreadDto;
const created = (context: 'fork' | 'handoff'): SideChatCreatedDto => ({ thread: side, context, turns: 11 });
const selection = { text: 'The cache is cold', turnId: 't11', itemId: 'a11', ref: 't11/a11' };

function setup(referenceId: string | null = null) {
  const calls = { show: vi.fn(), hide: vi.fn(), focus: vi.fn(), created: vi.fn() };
  const hook = renderHook(({ reference }) => useSideChat({
    threadId: 'main', detail, deviceId: null, enabled: true,
    referenceId: reference, referenceThread: null,
    showReference: calls.show, hideReference: calls.hide, focusReference: calls.focus, onCreated: calls.created,
  }), { initialProps: { reference: referenceId } });
  return { ...hook, calls };
}

describe('useSideChat', () => {
  beforeEach(() => { vi.mocked(createSideChat).mockReset(); vi.mocked(deviceRequest).mockReset(); });

  it('quotes a selection as the prompt quote of its turn', () => {
    expect(toPromptQuote(selection, detail)).toEqual({ text: 'The cache is cold', from: 'assistant', turn: 11, turnId: 't11', itemId: 'a11' });
    expect(toPromptQuote({ ...selection, itemId: 'u11' }, detail).from).toBe('user');
    expect(toPromptQuote({ ...selection, turnId: 'gone' }, detail).turn).toBeNull();
  });

  it('forks, opens the split and puts the quote in its composer once', async () => {
    vi.mocked(createSideChat).mockResolvedValue(created('fork'));
    const { result, rerender, calls } = setup();
    act(() => result.current.ask(selection));
    expect(result.current.opening).toEqual({ key: 'local:main', error: null });
    await waitFor(() => expect(calls.show).toHaveBeenCalledWith('side-1'));
    expect(createSideChat).toHaveBeenCalledWith('main', {}, null);
    expect(result.current.opening).toBeNull();
    expect(calls.created).toHaveBeenCalledWith(side);
    expect(sideChatParent('local', 'side-1')).toBe('main');
    rerender({ reference: 'side-1' });
    const insert = vi.fn(() => true);
    const scope = { insert } as unknown as QuoteScope;
    act(() => result.current.onReferenceQuoteScope(scope));
    expect(insert).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ text: 'The cache is cold', turn: 11 }));
    expect(calls.focus).toHaveBeenCalledOnce();
    act(() => result.current.onReferenceQuoteScope(scope));
    expect(insert).toHaveBeenCalledOnce();
    expect(result.current.handoff).toBe(false);
  });

  it('says when the harness handed the conversation over as text', async () => {
    vi.mocked(createSideChat).mockResolvedValue(created('handoff'));
    const { result, rerender, calls } = setup();
    act(() => result.current.ask());
    await waitFor(() => expect(calls.show).toHaveBeenCalled());
    rerender({ reference: 'side-1' });
    expect(result.current.handoff).toBe(true);
  });

  it('keeps a failure in the pane for retry and deletes a side chat closed while forking', async () => {
    vi.mocked(createSideChat).mockRejectedValueOnce(new Error('session busy'));
    const { result, calls } = setup();
    act(() => result.current.ask(selection));
    await waitFor(() => expect(result.current.opening?.error).toBe('session busy'));
    let resolve!: (value: SideChatCreatedDto) => void;
    vi.mocked(createSideChat).mockReturnValueOnce(new Promise(done => { resolve = done; }));
    vi.mocked(deviceRequest).mockResolvedValue(undefined);
    act(() => result.current.retry());
    expect(result.current.opening?.error).toBeNull();
    act(() => result.current.cancel());
    expect(result.current.opening).toBeNull();
    await act(async () => resolve(created('fork')));
    expect(calls.show).not.toHaveBeenCalled();
    expect(deviceRequest).toHaveBeenCalledWith(null, 'api/threads/side-1', { method: 'DELETE' });
  });
});
