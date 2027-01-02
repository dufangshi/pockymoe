/** Whether this account can open a tab's thread: asked of its device, or known because the device is the account's. */
import { ApiError, request } from './api';
import { allSettledLimited } from './settledLimited';
import { currentSessionActor, subscribeSessionActor } from './sessionActor';

/** `gone`: its device says it no longer exists. `unknown`: offline, refused, or no answer; never a reason to delete. */
export type TabAccess = 'open' | 'gone' | 'unknown';
const TIMEOUT_MS = 8000;

/** A definitive answer from the thread's device that it no longer exists. */
export const isThreadGone = (error: unknown) => error instanceof ApiError && error.statusCode === 404 && /thread.*not found/i.test(error.message);

let own: { actor: string | null | undefined; devices: ReadonlySet<string> } = { actor: undefined, devices: new Set() };
subscribeSessionActor(() => { own = { actor: undefined, devices: new Set() }; });
/** The account's own devices, from the shell's live index: also while they are offline. `actor`: whose index it is. */
export function noteOwnDevices(ids: readonly string[], actor: string | null | undefined) { if (actor === currentSessionActor()) own = { actor, devices: new Set(ids) }; }
export const isOwnDevice = (device: string) => own.actor === currentSessionActor() && own.devices.has(device);

const split = (key: string) => [key.slice(0, key.indexOf(':')), key.slice(key.indexOf(':') + 1)] as const;

export async function checkAccess(keys: readonly string[]): Promise<Map<string, TabAccess>> {
  const result = new Map<string, TabAccess>(), devices = new Map<string, string[]>();
  for (const key of keys) {
    const [device] = split(key);
    if (isOwnDevice(device)) result.set(key, 'open');
    else devices.set(device, [...(devices.get(device) ?? []), key]);
  }
  const init = () => ({ cache: 'no-store' as const, signal: AbortSignal.timeout(TIMEOUT_MS) });
  // One list answers for a device shared as a whole; a thread shared alone is asked about itself.
  const alone: string[] = [];
  await allSettledLimited([...devices], 4, async ([device, wanted]) => {
    try {
      const list = await request<{ id: string }[]>(`relay/devices/${encodeURIComponent(device)}/api/threads?includeAgentThreads=true`, init());
      const ids = new Set(Array.isArray(list) ? list.map(thread => thread.id) : []);
      for (const key of wanted) if (ids.has(split(key)[1])) result.set(key, 'open'); else alone.push(key);
    } catch (error) {
      if (error instanceof ApiError && [401, 403, 404].includes(error.statusCode)) alone.push(...wanted);
      else for (const key of wanted) result.set(key, 'unknown');
    }
  });
  await allSettledLimited(alone, 4, async key => {
    const [device, thread] = split(key);
    try {
      await request(`relay/devices/${encodeURIComponent(device)}/api/threads/${encodeURIComponent(thread)}?view=summary&limit=1&compact=1`, init());
      result.set(key, 'open');
    } catch (error) { result.set(key, isThreadGone(error) ? 'gone' : 'unknown'); }
  });
  return result;
}
