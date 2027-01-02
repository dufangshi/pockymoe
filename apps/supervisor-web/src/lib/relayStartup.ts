import { sessionRevision, subscribeSessionActor } from './sessionActor';

/** Only share live reads. A retry or an account switch always starts a new request. */
export function shareSessionRead<T>(read: () => Promise<T>) {
  let active: { revision: number; promise: Promise<T> } | undefined;
  return () => {
    const revision = sessionRevision();
    if (active?.revision === revision) return active.promise;
    const current = { revision, promise: read() };
    active = current;
    const clear = () => { if (active === current) active = undefined; };
    current.promise.then(clear, clear);
    return current.promise;
  };
}

// Leave connections free for the device handshake when reloading a thread.
// An offline device must not hold up the rest of the workbench indefinitely.
const secondary = new Set(['relay/portal', 'relay/orgs', 'relay/inbox', 'relay/account/workbench', 'relay/account/workbench/tabs', 'relay/account/preferences']);
let opening: { revision: number; done: Promise<void> } | undefined;

export function prioritizeThread(detail: Promise<void>) {
  let release!: () => void;
  const done = new Promise<void>(resolve => { release = resolve; });
  const current = { revision: sessionRevision(), done };
  opening = current;
  const finish = () => {
    clearTimeout(timer);
    unsubscribe();
    if (opening === current) opening = undefined;
    release();
  };
  const timer = setTimeout(finish, 1800);
  const unsubscribe = subscribeSessionActor(finish);
  detail.then(finish, finish);
  return finish;
}

export function waitForThread(input: RequestInfo, init?: RequestInit) {
  const pending = opening;
  if (!pending || pending.revision !== sessionRevision() || typeof input !== 'string' ||
      !secondary.has(input.split('?', 1)[0]!) || (init?.method && init.method !== 'GET')) return;
  return pending.done.then(() => {
    init?.signal?.throwIfAborted();
    if (pending.revision !== sessionRevision()) throw new DOMException('Account changed', 'AbortError');
  });
}
