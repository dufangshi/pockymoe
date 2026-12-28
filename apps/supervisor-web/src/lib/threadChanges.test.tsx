import { act } from '@testing-library/react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { ApiError } from './api';
import type { GitStatus } from './gitApi';
import { ThreadChangesStore } from './threadChanges';

const status = (over: Partial<GitStatus> = {}): GitStatus => ({
  workingCopyId: 'main', path: '/repo', branch: 'main', head: 'abc', truncated: false, additions: 3, deletions: 1,
  files: [{ path: 'src/a.ts', indexStatus: ' ', worktreeStatus: 'M' }, { path: 'new.ts', indexStatus: '?', worktreeStatus: '?' }], ...over,
});
let fetchStatus: ReturnType<typeof vi.fn>;
let store: ThreadChangesStore;
beforeEach(() => {
  vi.useFakeTimers();
  fetchStatus = vi.fn(async () => status());
  store = new ThreadChangesStore('t', null, fetchStatus as never);
});
afterEach(() => { vi.useRealTimers(); });
const pass = (ms: number) => act(async () => { await vi.advanceTimersByTimeAsync(ms); });

it('reads once for any number of updates, in the letters the Git panel uses', async () => {
  const release = store.use(false);
  store.refresh(); store.refresh(); store.refresh();
  await pass(0);
  expect(fetchStatus).toHaveBeenCalledTimes(1);
  expect(store.get()).toMatchObject({ additions: 3, deletions: 1, count: 2 });
  expect([...store.get()!.files]).toEqual([['/repo/src/a.ts', 'modified'], ['/repo/new.ts', 'untracked']]);
  await pass(60_000);
  // Nothing moved: nothing is asked.
  expect(fetchStatus).toHaveBeenCalledTimes(1);
  release();
});

it('keeps its distance while a turn runs and reads again when it ends', async () => {
  const release = store.use(true);
  store.refresh(); await pass(0);
  for (let i = 0; i < 40; i++) { store.refresh(); await pass(100); }
  expect(fetchStatus).toHaveBeenCalledTimes(1);
  await pass(1_100);
  expect(fetchStatus).toHaveBeenCalledTimes(2);
  await pass(2_000);
  store.setRunning(false); await pass(0);
  expect(fetchStatus).toHaveBeenCalledTimes(3);
  release();
});

it('tells listeners only of a difference', async () => {
  const heard = vi.fn();
  store.subscribe(heard);
  const release = store.use(false);
  store.refresh(); await pass(0);
  store.refresh(); await pass(1_000);
  expect(fetchStatus).toHaveBeenCalledTimes(2);
  expect(heard).toHaveBeenCalledTimes(1);
  release();
});

it("takes the open Git panel's answers instead of asking, for the thread's own checkout only", async () => {
  const release = store.use(false);
  const letGo = store.hold();
  store.refresh(); await pass(5_000);
  expect(fetchStatus).not.toHaveBeenCalled();
  store.publish(status({ files: [], additions: 0, deletions: 0 }), 'main');
  expect(store.get()).toMatchObject({ count: 0 });
  store.publish(status({ workingCopyId: 'other' }), 'main');
  expect(store.get()).toMatchObject({ count: 0 });
  store.refresh();
  letGo(); await pass(1_000);
  expect(fetchStatus).toHaveBeenCalledTimes(1);
  release();
});

it('shows nothing without a repository, and asks again only after a while', async () => {
  fetchStatus.mockRejectedValue(new ApiError(400, { code: 'bad_request', message: 'thread directory is not a Git working copy' }));
  const release = store.use(false);
  store.refresh(); await pass(0);
  expect(store.get()).toBeNull();
  for (let i = 0; i < 10; i++) { store.refresh(); await pass(1_000); }
  expect(fetchStatus).toHaveBeenCalledTimes(1);
  release();
});

it('keeps the last answer while the device is out of reach, and shows nothing for an older device', async () => {
  const release = store.use(false);
  store.refresh(); await pass(0);
  fetchStatus.mockRejectedValue(new TypeError('Failed to fetch'));
  store.refresh(); await pass(1_000);
  expect(store.get()).toMatchObject({ count: 2 });
  const { path: _path, ...old } = status();
  fetchStatus.mockResolvedValue(old);
  store.refresh(); await pass(5_000);
  expect(store.get()).toBeNull();
  release();
});

it('asks for nothing once nobody shows it', async () => {
  store.use(false)();
  store.refresh(); await pass(5_000);
  expect(fetchStatus).not.toHaveBeenCalled();
});
