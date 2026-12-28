import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { loadThreadGlance } from './threadGlance';

beforeEach(() => { localStorage.clear(); });
afterEach(() => { vi.unstubAllGlobals(); vi.useRealTimers(); });

const urls = (fetch: { mock: { calls: unknown[][] } }) => fetch.mock.calls.map(call => String(call[0]));

it('asks a device once per thread and minute, and again when its status changes', async () => {
  vi.useFakeTimers({ toFake: ['Date'] });
  const glance = { model: 'large', reasoningEffort: null, branch: 'main' };
  const fetch = vi.fn(async (..._args: unknown[]) => Response.json(glance));
  vi.stubGlobal('fetch', fetch);
  await expect(loadThreadGlance('local:one', 'running')).resolves.toEqual(glance);
  await loadThreadGlance('local:one', 'running');
  expect(urls(fetch)).toHaveLength(1);
  expect(urls(fetch)[0]).toContain('api/threads/one/summary?view=glance');
  await loadThreadGlance('local:one', 'unread');
  expect(urls(fetch)).toHaveLength(2);
  vi.setSystemTime(Date.now() + 61_000);
  await loadThreadGlance('local:one', 'unread');
  expect(urls(fetch)).toHaveLength(3);
});

it("reads how the last answer ends from an older device's summary", async () => {
  const fetch = vi.fn(async (url: unknown) => String(url).includes('view=glance')
    ? Response.json({ error: { code: 'bad_request', message: 'unknown field' } }, { status: 400 })
    : Response.json({ messages: [{ role: 'user', text: 'Fix' }, { role: 'assistant', text: 'All fixed.' }, { role: 'user', text: 'Thanks' }], truncated: false }));
  vi.stubGlobal('fetch', fetch);
  await expect(loadThreadGlance('local:old', 'idle')).resolves.toEqual({ model: null, reasoningEffort: null, answer: 'All fixed.' });
});

it('forgets a failure, so the next look asks again', async () => {
  const fetch = vi.fn(async () => Response.json({ error: { code: 'not_found', message: 'gone' } }, { status: 404 }));
  vi.stubGlobal('fetch', fetch);
  await expect(loadThreadGlance('local:gone', 'idle')).rejects.toThrow();
  await expect(loadThreadGlance('local:gone', 'idle')).rejects.toThrow();
  expect(fetch).toHaveBeenCalledTimes(2);
});
