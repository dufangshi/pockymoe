import { act, renderHook } from '@testing-library/react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { fetchThreadWorkingContext, type ThreadWorkingContext } from '../lib/gitApi';
import { composerBranchOf, useComposerBranch } from './useComposerBranch';

vi.mock('../lib/gitApi', () => ({ fetchThreadWorkingContext: vi.fn() }));
const fetchContext = vi.mocked(fetchThreadWorkingContext);
const context = (copy: object, primary = 'a') => ({ primaryWorkingCopyId: primary, workingCopies: [{ id: 'a', path: '/w/shop', repositoryPath: '/w/shop', branch: 'main', head: '871af5c923', exists: true, ...copy }] }) as unknown as ThreadWorkingContext;
beforeEach(() => { vi.useFakeTimers(); fetchContext.mockReset(); });
afterEach(() => vi.useRealTimers());

it('names the branch, and the worktree only when it is not the main checkout', () => {
  expect(composerBranchOf(context({}))).toEqual({ name: 'main', worktree: null });
  expect(composerBranchOf(context({ path: '/w/trees/shop-2/', branch: 'feat/cart' }))).toEqual({ name: 'feat/cart', worktree: 'shop-2' });
  expect(composerBranchOf(context({ branch: null }))).toEqual({ name: '871af5c9', worktree: null });
});

it('is nothing outside a repository or in a checkout that is gone', () => {
  expect(composerBranchOf(context({ branch: null, head: null }))).toBeNull();
  expect(composerBranchOf(context({ exists: false }))).toBeNull();
  expect(composerBranchOf(context({}, 'other'))).toBeNull();
});

it('reads when a thread opens and after a turn, not while one runs, and keeps the line when a read fails', async () => {
  fetchContext.mockResolvedValue(context({}));
  const props = { threadId: 't1', deviceId: null, enabled: true, paused: false, refreshKey: '1', onOpen: vi.fn() };
  const { result, rerender } = renderHook((next: typeof props) => useComposerBranch(next), { initialProps: props });
  const settle = () => act(async () => { await vi.advanceTimersByTimeAsync(500); });
  expect(result.current).toBeNull();
  await settle();
  expect(result.current?.name).toBe('main');
  rerender({ ...props, paused: true, refreshKey: '2' });
  await settle();
  expect(fetchContext).toHaveBeenCalledOnce();
  fetchContext.mockRejectedValue(new Error('offline'));
  rerender({ ...props, refreshKey: '3' });
  await settle();
  expect(fetchContext).toHaveBeenCalledTimes(2);
  expect(result.current?.name).toBe('main');
  rerender({ ...props, enabled: false });
  expect(result.current).toBeNull();
});
