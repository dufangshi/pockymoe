import type { RelayPortalSummaryDto, RelayThreadAccessDto } from '@pockymoe/shared';

/**
 * A device the new-thread window offers. `allowed` mirrors `newThreadScope`
 * (lib/shareRules.ts) for what the portal says about the reader's access; the
 * device still checks the request itself.
 */
export interface NewThreadDevice {
  id: string;
  name: string;
  connected: boolean;
  owned: boolean;
  /** Who shared it, or the org/project it comes through ("Acme · alice"). */
  via: { kind: 'shared'; owner: string } | { kind: 'org'; org: string; owner: string } | { kind: 'project'; project: string; org: string; owner: string } | null;
  /** May this account start threads there. */
  allowed: boolean;
  /** The only workspaces a workspace share may start threads in; null: any. */
  workspaceIds: string[] | null;
  /** Sandboxes say whose org they are. */
  sandboxOrg?: string | undefined;
}

type Access = { scope?: string | null | undefined; workspaceId?: string | null | undefined; threadAccess?: RelayThreadAccessDto | undefined; canCreateThreads?: boolean | undefined };

/** What one grant, share, org or project entry allows: anywhere (null), some workspaces, or nothing (false). */
function reach(access: Access): string[] | null | false {
  if (access.threadAccess !== 'control' || !access.canCreateThreads) return false;
  if (access.scope === 'device') return null;
  if (access.scope === 'workspace' && access.workspaceId) return [access.workspaceId];
  return false;
}

/**
 * The account's own devices, then devices shared with it, then those reached
 * through organizations and projects; one row per device. Several entries for
 * one device widen what it allows (a device share wins over workspace shares).
 */
export function newThreadDevices(portal: RelayPortalSummaryDto): NewThreadDevice[] {
  const me = portal.user.id;
  const rows = new Map<string, NewThreadDevice>();
  const merge = (row: NewThreadDevice, allows: string[] | null | false) => {
    const existing = rows.get(row.id);
    const target = existing ?? { ...row, allowed: false, workspaceIds: [] as string[] | null };
    target.connected = target.connected || row.connected;
    if (allows !== false) {
      target.allowed = true;
      target.workspaceIds = allows === null || target.workspaceIds === null ? null
        : [...new Set([...(target.workspaceIds ?? []), ...allows])];
    }
    if (!existing) rows.set(row.id, target);
  };
  for (const device of portal.devices) {
    const owned = device.ownerUserId === me;
    merge({ id: device.id, name: device.name, connected: device.connected, owned, via: owned ? null : { kind: 'shared', owner: '' }, allowed: true, workspaceIds: null,
      ...(device.sandbox ? { sandboxOrg: device.sandbox.orgName } : {}) }, owned ? null : false);
  }
  for (const grant of [...(portal.sharedDevicesWithMe ?? []), ...(portal.sharedThreadsWithMe ?? [])]) {
    if (grant.revokedAt || grant.pending) continue;
    merge({ id: grant.deviceId, name: grant.deviceName || grant.deviceId.slice(0, 8), connected: grant.deviceConnected === true, owned: false,
      via: { kind: 'shared', owner: grant.ownerUsername }, allowed: false, workspaceIds: null }, reach(grant));
  }
  // Single-thread shares never start threads.
  for (const share of portal.sharedWithMe ?? []) {
    if (share.revokedAt || share.pending) continue;
    merge({ id: share.deviceId, name: share.deviceName || share.deviceId.slice(0, 8), connected: share.deviceConnected === true, owned: false,
      via: { kind: 'shared', owner: share.ownerUsername }, allowed: false, workspaceIds: null }, false);
  }
  for (const entry of portal.orgDevices ?? []) {
    merge({ id: entry.deviceId, name: entry.deviceName || entry.deviceId.slice(0, 8), connected: entry.deviceConnected === true, owned: false,
      via: { kind: 'org', org: entry.via.orgName, owner: entry.ownerUsername }, allowed: false, workspaceIds: null }, reach(entry));
  }
  for (const entry of portal.projectDevices ?? []) {
    if (entry.approvalPending || !entry.deviceId) continue;
    merge({ id: entry.deviceId, name: entry.deviceName || entry.deviceId.slice(0, 8), connected: entry.deviceConnected === true, owned: false,
      via: { kind: 'project', project: entry.via.projectName, org: entry.via.orgName, owner: entry.ownerUsername ?? '' }, allowed: false, workspaceIds: null }, reach(entry));
  }
  const order = (row: NewThreadDevice) => (row.owned ? 0 : row.via?.kind === 'shared' ? 1 : row.via?.kind === 'org' ? 2 : 3);
  // Within a group, the ones a thread can start on now come first.
  return [...rows.values()].sort((a, b) => order(a) - order(b) || Number(canStartOn(b)) - Number(canStartOn(a)) || a.name.localeCompare(b.name));
}

/** Where a new thread may start: allowed and online. */
export const canStartOn = (device: NewThreadDevice) => device.allowed && device.connected;

/**
 * The device the window starts on when no page names one (the map, the devices
 * overview): the first usable device of the account's own, then any other.
 * Null when none can take a thread.
 */
export function firstNewThreadDevice(devices: readonly NewThreadDevice[]) {
  return devices.find(device => device.owned && canStartOn(device))?.id ?? devices.find(canStartOn)?.id ?? null;
}
