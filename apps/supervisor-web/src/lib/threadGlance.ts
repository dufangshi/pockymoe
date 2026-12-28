import type { ThreadGlanceDto } from '@pockymoe/shared';
import { ApiError, request } from './api';
import { sessionRevision } from './sessionActor';

const KEEP_MS = 60_000, KEEP = 200;
const kept = new Map<string, { status: string; session: number; at: number; value: Promise<ThreadGlanceDto | null> }>();

async function read(base: string): Promise<ThreadGlanceDto | null> {
  try {
    return await request<ThreadGlanceDto>(`${base}/summary?view=glance`, { cache: 'no-store' });
  } catch (error) {
    if (!(error instanceof ApiError) || error.statusCode !== 400) throw error;
    // An older device knows only the summary: at least how the answer ends.
    const { messages } = await request<{ messages: Array<{ role: string; text: string }> }>(`${base}/summary?turns=5&maxChars=9600`, { cache: 'no-store' });
    const answer = messages.findLast(message => message.role === 'assistant')?.text.slice(-1200);
    return answer ? { model: null, reasoningEffort: null, answer } : null;
  }
}

/** A thread's hover card (`device:thread` key), asked for once a minute at most, or
    again when its status or the signed-in account changed. Reads the journal only; no harness starts. */
export function loadThreadGlance(key: string, status: string) {
  const known = kept.get(key);
  if (known && known.status === status && known.session === sessionRevision() && Date.now() - known.at < KEEP_MS) return known.value;
  const split = key.indexOf(':'), device = key.slice(0, split), id = key.slice(split + 1);
  const value = read(`${device === 'local' ? '' : `relay/devices/${encodeURIComponent(device)}/`}api/threads/${encodeURIComponent(id)}`);
  const entry = { status, session: sessionRevision(), at: Date.now(), value };
  kept.delete(key);
  kept.set(key, entry);
  if (kept.size > KEEP) kept.delete(kept.keys().next().value!);
  value.catch(() => { if (kept.get(key) === entry) kept.delete(key); });
  return value;
}
