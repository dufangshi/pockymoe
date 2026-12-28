import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { insertThreadTurns, type ThreadTurnDto } from '@pockymoe/shared';
import { fetchThreadTurnOutline } from './api';

beforeEach(() => { localStorage.clear(); });
afterEach(() => { vi.unstubAllGlobals(); });

const answer = (turns: unknown[]) => {
  const fetch = vi.fn(async () => Response.json({ totalTurnCount: turns.length, turns }));
  vi.stubGlobal('fetch', fetch);
  return fetch;
};
const row = { turnId: 't1', turnNumber: 1, startedAt: '2026-01-01T00:00:00Z', status: 'completed' };

it("reads a thread's outline with every prompt of each turn", async () => {
  const prompts = [{ itemId: 'u1', text: 'Fix it', createdAt: null }, { itemId: 'u2', text: 'And test it', createdAt: null }];
  const fetch = answer([{ ...row, prompts }]);
  await expect(fetchThreadTurnOutline('thread')).resolves.toEqual({ totalTurnCount: 1, turns: [{ ...row, prompts }] });
  expect((fetch.mock.calls as unknown as string[][])[0]![0]).toContain('api/threads/thread/export-turns?view=outline');
});

it('makes one prompt per turn of what an older device answers', async () => {
  answer([{ ...row, userPromptPreview: 'Fix it' }, { ...row, turnId: 't2', userPromptPreview: '' }]);
  const { turns } = await fetchThreadTurnOutline('thread');
  expect(turns.map(turn => turn.prompts)).toEqual([[{ itemId: null, text: 'Fix it', createdAt: row.startedAt }], []]);
  expect(turns[0]).not.toHaveProperty('userPromptPreview');
});

it('puts loaded turns where they belong among the ones shown', () => {
  const turn = (n: number, startedAt = `2026-01-01T00:${String(n).padStart(2, '0')}:00Z`) => ({ id: `t${n}`, startedAt, status: 'completed', error: null, items: [] }) as ThreadTurnDto;
  const ids = (turns: ThreadTurnDto[]) => turns.map(value => value.id).join(' ');
  const shown = [turn(2), turn(9), turn(10)];
  expect(ids(insertThreadTurns(shown, [turn(5), turn(6)]))).toBe('t2 t5 t6 t9 t10');
  // A page that meets the loaded ones joins them, even without start times.
  expect(ids(insertThreadTurns(shown, [turn(7, ''), turn(8, ''), turn(9)]))).toBe('t2 t7 t8 t9 t10');
  expect(ids(insertThreadTurns(shown, [turn(1)]))).toBe('t1 t2 t9 t10');
  expect(insertThreadTurns(shown, [turn(9), turn(10)])).toBe(shown);
});
