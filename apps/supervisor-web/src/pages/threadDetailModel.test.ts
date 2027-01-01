import { describe, expect, it } from 'vitest';
import { ApiError } from '../lib/api';
import type { ContextInspectionSnapshotDto, ThreadDetailDto, ThreadDto } from '../../../../packages/shared/src/index';
import {
  appendManualCompaction,
  resolveThreadContextUsage,
  applyTurnSettlement,
  compareThreadDetailFreshness,
  mergeMonotonicThreadDetail,
  mergePendingRequests,
  mergeThreadContextUsage,
  mergeThreadGroup,
  requestIsGone,
  latestLivePlan,
} from './threadDetailModel';

const base = { availability: 'available' as const, remainingPercent: 90, tokensInContextWindow: 10, modelContextWindow: 100, updatedAt: '2026-11-01T00:00:00Z' };
const details = { source: 'codexTrace', usedTokens: 8 } as ContextInspectionSnapshotDto;

it('settles a recovering turn from a stop notice before history arrives', () => {
  const waiting = makeDetail({ status: 'recovering' });
  waiting.thread.activeTurnId = null;
  waiting.thread.lastError = 'unconfirmed';
  waiting.turns[0]!.status = 'recovering';
  waiting.turns[0]!.error = 'unconfirmed';
  const timestamp = '2026-11-01T00:11:00.000Z';
  const stopped = applyTurnSettlement(waiting, {
    type: 'thread.updated', threadId: waiting.thread.id, timestamp,
    payload: { turnId: 'turn-2', status: 'interrupted' },
  });
  expect(stopped.thread).toMatchObject({ status: 'interrupted', lastError: null, activeTurnId: null });
  expect(stopped.turns[0]).toMatchObject({ status: 'interrupted', completedAt: timestamp, error: null });
  expect(stopped.turns[0]!.items).toBe(waiting.turns[0]!.items);
  waiting.thread.updatedAt = '2026-11-01T00:12:00.000Z';
  expect(mergeMonotonicThreadDetail(stopped, waiting).accepted).toBe(false);
  expect(applyTurnSettlement(stopped, {
    type: 'thread.turn.completed', threadId: waiting.thread.id, timestamp,
    payload: { turnId: 'turn-2', status: 'recovering', error: 'unconfirmed' },
  })).toBe(stopped);
});

it('does not stop the next turn or mistake an uncertain result for idle', () => {
  const running = makeDetail();
  const event = {
    type: 'thread.turn.completed' as const, threadId: running.thread.id, timestamp: running.thread.updatedAt,
    payload: { turnId: 'turn-1', status: 'interrupted' as const, error: null },
  };
  expect(applyTurnSettlement(running, event)).toBe(running);
  const uncertain = applyTurnSettlement(running, {
    ...event, payload: { turnId: 'turn-2', status: 'recovering', error: 'unconfirmed' },
  });
  expect(uncertain.thread.status).toBe('recovering');
  expect(uncertain.turns[0]!.completedAt).toBeNull();
});

it('keeps the last analysis through a plain usage update, and takes a newer one', () => {
  expect(mergeThreadContextUsage({ ...base, details }, base).details).toBe(details);
  expect(mergeThreadContextUsage(undefined, base)).toBe(base);
  const newer = { ...details, usedTokens: 9 };
  expect(mergeThreadContextUsage({ ...base, details }, { ...base, details: newer }).details).toBe(newer);
});

describe('what a thread waits for', () => {
  const request = (id: string, second = 0) => ({ id, kind: 'permissionRequest', createdAt: `2026-12-27T00:00:0${second}Z`, questions: [] }) as unknown as ThreadDetailDto['pendingRequests'][number];
  const ids = (list: ThreadDetailDto['pendingRequests']) => list.map((entry) => entry.id);

  it('drops a request the Supervisor no longer lists, also when the event that settled it was missed', () => {
    expect(ids(mergePendingRequests([request('old')], [request('now', 1)], new Set(), { arrivals: new Map([['old', 10]]), askedAt: 20 }))).toEqual(['now']);
  });

  it('keeps a request that arrived while the list was on its way, oldest first', () => {
    const merged = mergePendingRequests([request('late', 2)], [request('first', 1)], new Set(), { arrivals: new Map([['late', 30]]), askedAt: 20 });
    expect(ids(merged)).toEqual(['first', 'late']);
  });

  it('never brings back one that was just answered', () => {
    expect(ids(mergePendingRequests([], [request('answered'), request('open')], new Set(['answered'])))).toEqual(['open']);
  });

  it('keeps what is there when nobody knows when the list was asked for', () => {
    expect(ids(mergePendingRequests([request('a')], [], new Set()))).toEqual(['a']);
  });

  it('tells a settled request from an answer that failed', () => {
    const error = (status: number, message: string) => new ApiError(status, { code: 'x', message } as never);
    expect(requestIsGone(error(409, 'This request was already answered'))).toBe(true);
    expect(requestIsGone(error(404, 'request not found'))).toBe(true);
    expect(requestIsGone(error(404, 'thread not found'))).toBe(false);
    expect(requestIsGone(error(502, 'offline'))).toBe(false);
    expect(requestIsGone(new TypeError('Failed to fetch'))).toBe(false);
  });
});

function makeDetail(overrides: {
  id?: string;
  updatedAt?: string;
  isLoaded?: boolean;
  status?: ThreadDetailDto['thread']['status'];
  totalTurnCount?: number;
  turns?: ThreadDetailDto['turns'];
} = {}): ThreadDetailDto {
  return {
    thread: {
      id: overrides.id ?? 'thread-1',
      workspaceId: 'ws-1',
      provider: 'claude',
      agentId: 'claude',
      providerSessionId: 'sess-1',
      source: 'local_provider_import',
      title: 'Test Thread',
      model: 'claude-opus-5-5',
      reasoningEffort: null,
      collaborationMode: 'default',
      approvalMode: 'guarded',
      sandboxMode: null,
      status: overrides.status ?? 'running',
      summaryText: null,
      lastError: null,
      activeTurnId: 'turn-2',
      isLoaded: overrides.isLoaded ?? true,
      isPinned: false,
      createdAt: '2026-11-01T00:00:00.000Z',
      updatedAt: overrides.updatedAt ?? '2026-11-01T00:10:00.000Z',
      lastTurnStartedAt: '2026-11-01T00:05:00.000Z',
      lastTurnCompletedAt: null,
    },
    workspace: {
      id: 'ws-1',
      hostId: 'host-1',
      label: 'Repo',
      absPath: '/tmp/repo',
      isFavorite: false,
      createdAt: '2026-11-01T00:00:00.000Z',
      lastOpenedAt: '2026-11-01T00:00:00.000Z',
    },
    workspacePathStatus: 'present',
    turns: overrides.turns ?? [
      {
        id: 'turn-2',
        startedAt: '2026-11-01T00:05:00.000Z',
        status: 'inProgress',
        error: null,
        deferredItemCount: 5,
        items: [
          { id: 'u1', kind: 'userMessage', text: 'Prompt', createdAt: '2026-11-01T00:05:00.000Z' },
          { id: 'a1', kind: 'agentMessage', text: 'Progress 1', createdAt: '2026-11-01T00:08:00.000Z' },
        ],
      },
    ],
    totalTurnCount: overrides.totalTurnCount ?? 2,
    pendingRequests: [],
    pendingSteers: [],
  };
}

describe('compareThreadDetailFreshness and mergeMonotonicThreadDetail', () => {
  it('rejects a slower response with an older updatedAt and preserves newer turns', () => {
    const newer = makeDetail({ updatedAt: '2026-11-01T00:20:00.000Z', totalTurnCount: 3 });
    const older = makeDetail({ updatedAt: '2026-11-01T00:10:00.000Z', totalTurnCount: 2 });

    expect(compareThreadDetailFreshness(newer, older)).toBeLessThan(0);
    expect(compareThreadDetailFreshness(older, newer)).toBeGreaterThan(0);

    const merged = mergeMonotonicThreadDetail(newer, older);
    expect(merged.accepted).toBe(false);
    expect(merged.detail).toBe(newer);
  });

  it('rejects an older running-turn snapshot even when thread.updatedAt ties', () => {
    const newer = makeDetail({
      updatedAt: '2026-11-01T00:10:00.000Z',
      turns: [
        {
          id: 'turn-2',
          startedAt: '2026-11-01T00:05:00.000Z',
          status: 'inProgress',
          error: null,
          deferredItemCount: 12,
          items: [
            { id: 'u1', kind: 'userMessage', text: 'Prompt', createdAt: '2026-11-01T00:05:00.000Z' },
            { id: 'a2', kind: 'agentMessage', text: 'Newer output', createdAt: '2026-11-01T00:10:00.000Z' },
          ],
        },
      ],
    });
    const older = makeDetail({
      updatedAt: '2026-11-01T00:10:00.000Z',
      turns: [
        {
          id: 'turn-2',
          startedAt: '2026-11-01T00:05:00.000Z',
          status: 'inProgress',
          error: null,
          deferredItemCount: 5,
          items: [
            { id: 'u1', kind: 'userMessage', text: 'Prompt', createdAt: '2026-11-01T00:05:00.000Z' },
            { id: 'a1', kind: 'agentMessage', text: 'Older output', createdAt: '2026-11-01T00:08:00.000Z' },
          ],
        },
      ],
    });

    expect(compareThreadDetailFreshness(newer, older)).toBeLessThan(0);
    expect(mergeMonotonicThreadDetail(newer, older).accepted).toBe(false);
  });

  it('promotes isLoaded from a slower parallel resume without regressing newer turns', () => {
    const fresherRead = makeDetail({
      updatedAt: '2026-11-01T00:25:00.000Z',
      isLoaded: false,
      totalTurnCount: 4,
      turns: [
        {
          id: 'turn-4',
          startedAt: '2026-11-01T00:24:00.000Z',
          status: 'completed',
          error: null,
          items: [{ id: 'a4', kind: 'agentMessage', text: 'Newest reply', createdAt: '2026-11-01T00:25:00.000Z' }],
        },
      ],
    });
    const slowerResume = makeDetail({
      updatedAt: '2026-11-01T00:10:00.000Z',
      isLoaded: true,
      totalTurnCount: 2,
    });

    const merged = mergeMonotonicThreadDetail(fresherRead, slowerResume, { fromResume: true });
    expect(merged.accepted).toBe(false);
    expect(merged.detail.thread.isLoaded).toBe(true);
    expect(merged.detail.totalTurnCount).toBe(4);
    expect(merged.detail.turns[0]?.items[0]?.text).toBe('Newest reply');
  });

  it('allows an authoritative rollback even with fewer turns when updatedAt advances or authoritative is set', () => {
    const before = makeDetail({ updatedAt: '2026-11-01T00:20:00.000Z', totalTurnCount: 5 });
    const rolledBack = makeDetail({ updatedAt: '2026-11-01T00:21:00.000Z', totalTurnCount: 2 });

    expect(compareThreadDetailFreshness(before, rolledBack)).toBeGreaterThan(0);
    expect(mergeMonotonicThreadDetail(before, rolledBack).accepted).toBe(true);

    const sameTimestampAuth = makeDetail({ updatedAt: '2026-11-01T00:20:00.000Z', totalTurnCount: 2 });
    expect(mergeMonotonicThreadDetail(before, sameTimestampAuth, { authoritative: true }).accepted).toBe(true);
  });
});

describe('latestLivePlan', () => {
  const plan = (turnId: string, updatedAt: string) => ({ turnId, explanation: null, plan: [{ step: 'a', status: 'pending' }], updatedAt });
  const shown = plan('t1', '2026-12-28T10:00:05.000Z');

  it('keeps the events\' plan of the running turn when the answer has none', () => {
    expect(latestLivePlan(shown, null, 't1')).toBe(shown);
    expect(latestLivePlan(shown, null, 't2')).toBeNull();
    expect(latestLivePlan(shown, null, null)).toBeNull();
  });

  it('takes the answer unless a newer event was already shown', () => {
    const older = plan('t1', '2026-12-28T10:00:01.000Z'), newer = plan('t1', '2026-12-28T10:00:09.000Z');
    expect(latestLivePlan(null, older, 't1')).toBe(older);
    expect(latestLivePlan(shown, older, 't1')).toBe(shown);
    expect(latestLivePlan(shown, newer, 't1')).toBe(newer);
  });
});

it('keeps one manual compaction on a finished turn without reviving the old context', () => {
  const tokens = { totalTokens: 83, inputTokens: 80, outputTokens: 3, cachedInputTokens: 0, reasoningOutputTokens: 0 };
  const detail = makeDetail({ turns: [{ id: 't1', items: [], startedAt: base.updatedAt, error: null, status: 'completed', tokenUsage: {
    last: tokens, total: tokens, modelContextWindow: 100,
  } }] });
  expect(resolveThreadContextUsage(detail)?.tokensInContextWindow).toBe(83);
  const item = { id: 'manual-compact:1', sourceTurnId: 't1', kind: 'contextCompaction' as const, text: 'Context compacted' };
  const once = appendManualCompaction(detail, item);
  expect(appendManualCompaction(once, item)).toBe(once);
  expect(once.turns[0]?.items).toEqual([item]);
  once.thread.contextUsage = mergeThreadContextUsage({ ...base, details }, {
    availability: 'unavailable', updatedAt: base.updatedAt, tokensInContextWindow: null, modelContextWindow: null, remainingPercent: null,
  });
  expect(resolveThreadContextUsage(once)?.availability).toBe('unavailable');
  expect(resolveThreadContextUsage(once)?.details).toBeUndefined();
});

describe('mergeThreadGroup', () => {
  const thread = (id: string, rootThreadId: string | null = null, parentThreadId = rootThreadId) => ({ id, rootThreadId, parentThreadId }) as ThreadDto;
  const list = [thread('root'), thread('a', 'root'), thread('b', 'root'), thread('a1', 'root', 'a'), thread('other')];
  const shape = (threads: ThreadDto[]) => Object.fromEntries(threads.map((entry) => [entry.id, [entry.rootThreadId, entry.parentThreadId]]));
  it('replaces the conversation it read and keeps the others', () => {
    expect(shape(mergeThreadGroup(list, [thread('root'), thread('a', 'root')], 'root')))
      .toEqual({ root: [null, null], a: ['root', 'root'], other: [null, null] });
  });
  it('keeps siblings and the real root when only an agent thread was read', () => {
    expect(shape(mergeThreadGroup(list, [thread('a'), thread('a1', 'a')], 'a'))).toEqual(shape(list));
  });
  it('takes the read as it is when nothing else is known', () => {
    const read = [thread('a'), thread('a1', 'a')];
    expect(mergeThreadGroup([], read, 'a')).toEqual(read);
  });
});
