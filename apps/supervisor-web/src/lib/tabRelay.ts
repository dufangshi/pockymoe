/** The relay's side of the account's tabs: its requests, and why one failed. */
import { readDocument, type CloudDocument, type SentWrite } from './accountTabs';
import { ApiError, request } from './api';
import { currentSessionActor } from './sessionActor';
import { tabSyncErrorText, type TabSyncErrorMessage } from './tabSyncI18n';

const PATH = 'relay/account/workbench/tabs';
const REQUEST_TIMEOUT_MS = 15_000;

/** A failure in the reader's words. */
export class TabSyncError extends Error {
  constructor(readonly reason: TabSyncErrorMessage) { super(tabSyncErrorText(reason)); }
}
export const isFull = (error: unknown) => error instanceof ApiError && [413, 422].includes(error.statusCode);
/** The relay understood the write and will not take it: the same one again is refused again. */
export const isRefused = (error: unknown) => isFull(error) || (error instanceof ApiError && error.statusCode === 400);
/** The relay may have taken the write although no answer came back. */
const unanswered = (error: unknown) => error instanceof TypeError || (error instanceof DOMException && ['TimeoutError', 'AbortError'].includes(error.name))
  || (error instanceof ApiError && [502, 503, 504].includes(error.statusCode));
export function inWords(error: unknown): TabSyncError {
  if (error instanceof TabSyncError) return error;
  if (isFull(error)) return new TabSyncError('full');
  if (error instanceof ApiError && [401, 403].includes(error.statusCode)) return new TabSyncError('account');
  return new TabSyncError(unanswered(error) ? 'offline' : 'failed');
}
/** No such route, or something else answered for the relay. */
const known = (error: unknown) => error instanceof SyntaxError || (error instanceof ApiError && [404, 405, 501].includes(error.statusCode)) ? new TabSyncError('unavailable') : error;

export class TabRelay {
  constructor(private readonly userId: string) {}

  /** Another window may have signed in as somebody else: their session neither sends nor answers for these tabs. */
  private own<T extends { userId?: unknown }>(value: T): T {
    if (value.userId !== this.userId) throw new TabSyncError('account');
    return value;
  }
  private async send(path: string, init: RequestInit) {
    if (currentSessionActor() !== `relay:${this.userId}`) throw new TabSyncError('account');
    try { return await request<unknown>(path, { ...init, signal: AbortSignal.timeout(REQUEST_TIMEOUT_MS) }); }
    catch (error) { throw known(error); }
  }
  private document(value: unknown): CloudDocument {
    const document = readDocument(value);
    if (!document) throw new TabSyncError('unavailable');
    return this.own(document);
  }
  /**
   * The account's tabs; null when they are still at revision `known`, which the
   * relay then says without sending them. One from before that answers with all of them.
   */
  async read(known: number | null = null): Promise<CloudDocument | null> {
    if (known !== null) {
      const value = await this.send(`${PATH}?knownRevision=${known}`, { cache: 'no-store' }) as { userId?: unknown; revision?: unknown; unchanged?: unknown } | null;
      if (value?.unchanged !== true) return this.document(value);
      if (this.own(value).revision === known) return null;
      // An answer about another revision says nothing of this one.
    }
    return this.document(await this.send(PATH, { cache: 'no-store' }));
  }
  /** Null when another change came first: the page's error keeps only its text, so the newest tabs are read again. */
  async write(body: SentWrite['body']): Promise<CloudDocument | null> {
    try { return this.document(await this.send(PATH, { method: 'PUT', body: JSON.stringify(body) })); }
    catch (error) { if (error instanceof ApiError && error.statusCode === 409) return null; throw error; }
  }
  /** A write that is not kept: an answer that got lost is asked for once more, under the same name. */
  async writeNow(body: SentWrite['body']) {
    try { return await this.write(body); } catch (error) { if (!unanswered(error)) throw error; return this.write(body); }
  }
  async history(): Promise<unknown[]> {
    const value = await this.send(`${PATH}/history`, { cache: 'no-store' }) as { userId?: unknown; history?: unknown } | null;
    if (!value || !Array.isArray(value.history)) throw new TabSyncError('unavailable');
    return this.own(value).history as unknown[];
  }
}
