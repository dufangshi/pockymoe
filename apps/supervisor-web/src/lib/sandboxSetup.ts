// The sandboxes assigned to this account, across its orgs, for the places that
// point at them: the bell, the device cards and the org page ("Finish setup",
// docs/sandboxes.md#web). One shared, briefly cached read; it only lists, and
// everything signed is verified again by sandboxActions.ts first.
import { useEffect, useSyncExternalStore } from 'react';
import { relayModeActive, fetchRelaySession } from './api';
import { orgApi, ORGS_CHANGED } from './orgApi';
import { currentAccount } from './accountVault';
import { SANDBOXES_CHANGED, sandboxApi, type OrgProvisioner, type SandboxView } from './sandboxApi';
import { needsSetup } from './sandboxActions';

export interface MySandbox { view: SandboxView; orgName: string; provisioner: OrgProvisioner | null; setup: boolean }
interface Snapshot { sandboxes: MySandbox[]; loaded: boolean }

const TTL_MS = 60_000;
let snapshot: Snapshot = { sandboxes: [], loaded: false };
let loadedAt = 0;
let inflight: Promise<void> | null = null;
const listeners = new Set<() => void>();
const publish = (next: Snapshot) => { snapshot = next; for (const l of listeners) l(); };

async function load() {
  const [{ orgs }, session, account] = await Promise.all([orgApi.list(), fetchRelaySession(), currentAccount()]);
  const me = { userId: session.user?.id ?? account?.userId ?? '', accountKeyId: account?.accountKeyId ?? null };
  const usable = orgs.filter((o) => !o.awaitingGenesis && o.state !== 'disabled');
  const lists = await Promise.all(usable.map((org) => sandboxApi.list(org.id).then((r) => r.sandboxes
    .filter((view) => !view.deletedAt && view.assignee?.userId === me.userId)
    .map((view) => ({ view, orgName: org.name, provisioner: r.provisioner, setup: needsSetup(view, me) })), () => [] as MySandbox[])));
  return lists.flat();
}

/** Read again now (after a change), or when the cached list is older than a minute. */
export function refreshMySandboxes(force = false) {
  if (!relayModeActive()) return Promise.resolve();
  if (inflight) return inflight;
  if (!force && snapshot.loaded && Date.now() - loadedAt < TTL_MS) return Promise.resolve();
  inflight = load().then((sandboxes) => { loadedAt = Date.now(); publish({ sandboxes, loaded: true }); }, () => { loadedAt = Date.now(); if (!snapshot.loaded) publish({ sandboxes: [], loaded: true }); })
    .finally(() => { inflight = null; });
  return inflight;
}

const changed = () => void refreshMySandboxes(true);
function subscribe(listener: () => void) {
  listeners.add(listener);
  if (listeners.size === 1 && typeof window !== 'undefined') {
    window.addEventListener(SANDBOXES_CHANGED, changed);
    window.addEventListener(ORGS_CHANGED, changed);
  }
  return () => {
    listeners.delete(listener);
    if (!listeners.size && typeof window !== 'undefined') {
      window.removeEventListener(SANDBOXES_CHANGED, changed);
      window.removeEventListener(ORGS_CHANGED, changed);
    }
  };
}

/** My assigned sandboxes; `setup` marks those waiting for me to finish setup. */
export function useMySandboxes(enabled = true) {
  const value = useSyncExternalStore(subscribe, () => snapshot, () => snapshot);
  useEffect(() => { if (enabled) void refreshMySandboxes(); }, [enabled]);
  return value;
}

/** For tests. */
export function resetMySandboxes() { snapshot = { sandboxes: [], loaded: false }; loadedAt = 0; inflight = null; }
