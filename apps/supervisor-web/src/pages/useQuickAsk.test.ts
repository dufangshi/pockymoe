import { act, renderHook, waitFor } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { QuickAskResultDto, ThreadDetailDto } from '@pockymoe/shared';
import { quickAsk } from '../lib/api';
import { QUICK_ASK_HISTORY, useQuickAsk } from './useQuickAsk';

vi.mock('../lib/api', async original => ({
  ...(await original<typeof import('../lib/api')>()),
  quickAsk: vi.fn(),
}));

const detail = {
  thread: { id: 'main', workspaceId: 'w', title: 'Main', status: 'running' },
  workspace: { id: 'w', label: 'W' },
  totalTurnCount: 3,
  turns: [{ id: 't3', items: [{ id: 'a3', kind: 'agentMessage', text: 'Use a queue per device' }] }],
} as unknown as ThreadDetailDto;
const result = (answer: string, refusedTools = 0): QuickAskResultDto => ({
  answer, method: 'codex-thread-sample', parentRunning: true, refusedTools, seconds: 2,
  usage: { requests: 1, inputTokens: 25372, cachedInputTokens: 25088, cacheWriteInputTokens: 0, outputTokens: 18 },
});

function setup(enabled = true) {
  return renderHook(({ thread, on }) => useQuickAsk({ threadId: thread, detail: thread === 'main' ? detail : null, deviceId: null, enabled: on }), {
    initialProps: { thread: 'main', on: enabled },
  });
}

describe('useQuickAsk', () => {
  beforeEach(() => vi.mocked(quickAsk).mockReset());

  it('asks about the selection with the passage quoted and keeps the answer out of the thread', async () => {
    vi.mocked(quickAsk).mockResolvedValue(result('Because retries share the queue.'));
    const { result: hook } = setup();
    act(() => hook.current.begin({ text: 'a queue per device', turnId: 't3', itemId: 'a3', ref: 't3/a3' }));
    expect(hook.current.open).toBe(true);
    expect(hook.current.quote).toMatchObject({ text: 'a queue per device', turn: 3 });
    act(() => hook.current.ask(' why? '));
    expect(hook.current.quote).toBeNull();
    expect(hook.current.entries[0]).toMatchObject({ text: 'why?', pending: true });
    const [thread, input] = vi.mocked(quickAsk).mock.calls[0]!;
    expect(thread).toBe('main');
    expect(input.question).toMatch(/^<pockymoe-quotes>\n<quote id="1" from="assistant" turn="3" ref="t3\/a3">\na queue per device\n<\/quote>\n<\/pockymoe-quotes>\n\n\[QUOTE 1\]\n\nwhy\?$/);
    expect(input.history).toEqual([]);
    await waitFor(() => expect(hook.current.entries[0]).toMatchObject({ pending: false, answer: 'Because retries share the queue.' }));
  });

  it('replays the earlier answered exchanges, at most twenty, with a follow-up', async () => {
    vi.mocked(quickAsk).mockImplementation(async (...args: unknown[]) => result(`a${(args[1] as { history?: unknown[] } | undefined)?.history?.length ?? 0}`));
    const { result: hook } = setup();
    act(() => hook.current.begin());
    for (let i = 0; i < QUICK_ASK_HISTORY + 2; i += 1) {
      act(() => hook.current.ask(`q${i}`));
      await waitFor(() => expect(hook.current.entries.at(-1)?.pending).toBe(false));
    }
    const last = vi.mocked(quickAsk).mock.calls.at(-1)![1];
    expect(last.history).toHaveLength(QUICK_ASK_HISTORY);
    expect(last.history![0]!.question).toBe('q1');
    expect(hook.current.exchanges()).toHaveLength(QUICK_ASK_HISTORY + 2);
  });

  it('keeps a failure for retry, says when the model wanted a tool, and forgets the aside on another thread', async () => {
    vi.mocked(quickAsk).mockRejectedValueOnce(new Error('session busy')).mockResolvedValueOnce(result('', 1));
    const { result: hook, rerender } = setup();
    act(() => hook.current.begin());
    act(() => hook.current.ask('what now?'));
    await waitFor(() => expect(hook.current.entries[0]?.error).toBe('session busy'));
    act(() => hook.current.retry(hook.current.entries[0]!.id));
    await waitFor(() => expect(hook.current.entries[0]).toMatchObject({ pending: false, answer: null, refusedTools: 1, error: null }));
    expect(hook.current.exchanges()).toEqual([]);
    rerender({ thread: 'other', on: true });
    expect(hook.current.open).toBe(false);
    expect(hook.current.entries).toEqual([]);
  });

  it('stays closed where the harness offers no quick ask', () => {
    const { result: hook } = setup(false);
    act(() => hook.current.begin());
    expect(hook.current.open).toBe(false);
  });
});
