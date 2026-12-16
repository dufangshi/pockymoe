import { afterEach, expect, it, vi } from 'vitest';
import { observeSessionActor } from './sessionActor';
import { clearSessionLifetime, signInReason, trackSession, watchSessionActivity } from './sessionLifetime';

const day = 86_400_000;
afterEach(() => {
  vi.useRealTimers();
  observeSessionActor(null);
  clearSessionLifetime();
});

it('renews on activity only in the last week, with a retry after a failed request', async () => {
  vi.useFakeTimers();
  const now = Date.now();
  observeSessionActor('relay:user');
  trackSession({ authenticated: true, user: { id: 'user' }, sessionExpiresAt: now + 30 * day, renewAfter: now + 23 * day } as never);
  const renew = vi.fn().mockRejectedValueOnce(new TypeError('offline')).mockResolvedValue({ sessionExpiresAt: now + 53 * day });
  const stop = watchSessionActivity(renew);
  try {
    vi.advanceTimersByTime(23 * day);
    expect(renew).not.toHaveBeenCalled();
    document.dispatchEvent(new Event('pointerdown'));
    document.dispatchEvent(new Event('keydown'));
    expect(renew).toHaveBeenCalledTimes(1);
    await vi.advanceTimersByTimeAsync(60_000);
    window.dispatchEvent(new Event('online'));
    await vi.advanceTimersByTimeAsync(8 * day);
    expect(renew).toHaveBeenCalledTimes(2);
    expect(signInReason()).toBe('auth.sessionUnavailable');
    vi.advanceTimersByTime(23 * day);
    expect(signInReason()).toBe('auth.sessionExpired');
    observeSessionActor('relay:other');
    document.dispatchEvent(new Event('keydown'));
    expect(renew).toHaveBeenCalledTimes(2);
  } finally { stop(); }
});

it('does not renew an ordinary session and forgets expiry on explicit logout', () => {
  observeSessionActor('relay:user');
  trackSession({ authenticated: true, user: { id: 'user' }, sessionExpiresAt: Date.now() + day } as never);
  const renew = vi.fn();
  const stop = watchSessionActivity(renew);
  window.dispatchEvent(new Event('online'));
  stop();
  expect(renew).not.toHaveBeenCalled();
  clearSessionLifetime();
  expect(signInReason()).toBeNull();
});
