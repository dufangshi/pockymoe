import type { ThreadDto } from '@pockymoe/shared';
import type { DesktopIndex } from '../desktop/data/types';
import { getThreadCaches } from '../pages/threadCaches';

/** What a thread's menu needs beyond its row. */
export interface ThreadMenuFacts {
  /** `null`: not known yet. Only a hint for what to offer: the relay and the device check every request. */
  access: 'owner' | 'shared' | null;
  thread: Pick<ThreadDto, 'title' | 'workspaceId' | 'providerSessionId' | 'provider' | 'agentId'> | null;
  /** `undefined`: not known yet; `null`: it has none. */
  workspaceLabel: string | null | undefined;
  /** The device answered for this opening of the menu. */
  fetched: boolean;
}

/** What this page already knows about a thread (`device:thread`), without asking
    anyone: the account's index (its own devices), the conversations seen and the
    lists read in this session. Every one of them is dropped on an account change. */
export function knownThreadFacts(key: string, index: DesktopIndex | null): ThreadMenuFacts {
  const caches = getThreadCaches();
  const split = key.indexOf(':'), device = key.slice(0, split), id = key.slice(split + 1);
  const detail = caches.recentThreadDetails.get(key);
  const thread = [index?.threads.find(row => row.key === key), detail?.thread, caches.lastThreadLists.get(device)?.find(row => row.id === id)]
    .filter(row => row !== undefined)
    .reduce<ThreadDto | null>((latest, row) => latest && latest.updatedAt >= row.updatedAt ? latest : row, null);
  const workspace = index?.workspaces.find(row => row.deviceId === device && row.id === thread?.workspaceId)
    ?? (detail?.workspace?.id === thread?.workspaceId ? detail?.workspace : undefined);
  return { access: knownAccess(key, device, index), thread, workspaceLabel: workspace?.label, fetched: false };
}

function knownAccess(key: string, device: string, index: DesktopIndex | null): ThreadMenuFacts['access'] {
  if (device === 'local') return 'owner';
  const answered = getThreadCaches().recentRelayAccess.get(key);
  if (answered) return answered.kind === 'owner' ? 'owner' : 'shared';
  // The index holds the account's own devices; what others share is listed apart.
  const own = index?.devices.find(row => row.id === device);
  if (own) return own.missingFromPortal ? null : 'owner';
  const others = [...(index?.sharedDevices ?? []).map(row => row.id), ...(index?.projectDevices ?? []).map(row => row.deviceId), ...(index?.orgDevices ?? []).map(row => row.deviceId)];
  return others.includes(device) ? 'shared' : null;
}
