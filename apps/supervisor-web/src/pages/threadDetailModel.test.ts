import { describe, expect, it } from 'vitest';
import type { ContextInspectionSnapshotDto, ThreadDetailDto } from '../../../../packages/shared/src/index';
import {
  compareThreadDetailFreshness,
  mergeMonotonicThreadDetail,
  mergeThreadContextUsage,
} from './threadDetailModel';

const base = { availability: 'available' as const, remainingPercent: 90, tokensInContextWindow: 10, modelContextWindow: 100, updatedAt: '2026-11-01T00:00:00Z' };
const details = { source: 'codexTrace', usedTokens: 8 } as ContextInspectionSnapshotDto;

it('keeps the last analysis through a plain usage update, and takes a newer one', () => {
  expect(mergeThreadContextUsage({ ...base, details }, base).details).toBe(details);
  expect(mergeThreadContextUsage(undefined, base)).toBe(base);
  const newer = { ...details, usedTokens: 9 };
  expect(mergeThreadContextUsage({ ...base, details }, { ...base, details: newer }).details).toBe(newer);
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
