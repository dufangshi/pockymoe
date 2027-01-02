import { afterEach, expect, it, vi } from 'vitest';
import { observeSessionActor } from './sessionActor';
import { prioritizeThread, shareSessionRead, waitForThread } from './relayStartup';

afterEach(() => { vi.useRealTimers(); observeSessionActor(null); });

it('shares only pending work and keeps a later account independent of old cleanup', async () => {
  const read = vi.fn(async () => 'session');
  const get = shareSessionRead(read);
  observeSessionActor('relay:a');
  const a = get();
  expect(get()).toBe(a);
  observeSessionActor('relay:b');
  const b = get();
  expect(b).not.toBe(a);
  expect(get()).toBe(b);
  await Promise.all([a, b]);
  read.mockRejectedValueOnce(new Error('offline'));
  await expect(get()).rejects.toThrow('offline');
  await expect(get()).resolves.toBe('session');
  expect(read).toHaveBeenCalledTimes(4);
});

it('only holds secondary reads, never auth, thread detail or writes, and releases on failure', async () => {
  prioritizeThread(Promise.reject(new Error('offline')));
  expect(waitForThread('relay/auth/session')).toBeUndefined();
  expect(waitForThread('relay/account/workbench/tabs/history?x=1')).toBeUndefined();
  await expect(waitForThread('relay/account/workbench/tabs?knownRevision=4')).resolves.toBeUndefined();
  prioritizeThread(Promise.reject(new Error('offline')));
  expect(waitForThread('api/threads/id')).toBeUndefined();
  expect(waitForThread('relay/account/preferences', { method: 'PUT' })).toBeUndefined();
  await expect(waitForThread('relay/account/preferences')).resolves.toBeUndefined();
  expect(waitForThread('relay/portal')).toBeUndefined();
});

it('releases queued reads when the device takes too long', async () => {
  vi.useFakeTimers();
  prioritizeThread(new Promise<void>(() => {}));
  const queued = waitForThread('relay/portal');
  vi.advanceTimersByTime(1800);
  await expect(queued).resolves.toBeUndefined();
  expect(waitForThread('relay/inbox')).toBeUndefined();
});

it('cancels stale reads across logout and abort', async () => {
  vi.useFakeTimers();
  observeSessionActor('relay:a');
  prioritizeThread(new Promise<void>(() => {}));
  const controller = new AbortController();
  const aborted = waitForThread('relay/inbox', { signal: controller.signal });
  const old = waitForThread('relay/portal');
  controller.abort();
  observeSessionActor(null);
  expect(waitForThread('relay/portal')).toBeUndefined();
  vi.advanceTimersByTime(1800);
  await expect(old).rejects.toMatchObject({ name: 'AbortError' });
  await expect(aborted).rejects.toMatchObject({ name: 'AbortError' });
});
