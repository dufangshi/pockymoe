import { describe, expect, it } from 'vitest';
import type { RelayPortalSummaryDto } from '@pockymoe/shared';
import { canStartOn, firstNewThreadDevice, newThreadDevices } from './newThreadDevices';

const grant = (over: Record<string, unknown>) => ({
  id: 'g', ownerUserId: 'bob', ownerUsername: 'bob', targetUserId: 'me', targetUsername: 'me', deviceId: 'd', deviceName: 'D',
  scope: 'device', threadId: null, threadTitle: null, workspaceId: null, workspaceLabel: null, workspaceScope: 'all', workspaceIds: [],
  label: null, threadAccess: 'control', workspaceAccess: 'read', canCreateThreads: true, createdAt: '', revokedAt: null, expiresAt: null,
  lastAccessedAt: null, lastAccessedByUsername: null, accessEvents: [], deviceConnected: true, ...over,
});

function portal(over: Partial<RelayPortalSummaryDto>): RelayPortalSummaryDto {
  return { user: { id: 'me', email: '', username: 'me', role: 'user', enabled: true, createdAt: '' }, devices: [], sharedWithMe: [], sharedByMe: [], ...over } as RelayPortalSummaryDto;
}

describe('the new-thread window lists', () => {
  it('own devices first, then shares; a device share allows anywhere, a workspace share only there, a thread share nothing', () => {
    const rows = newThreadDevices(portal({
      devices: [
        { id: 'own-off', ownerUserId: 'me', name: 'b-own', connected: false } as never,
        { id: 'own-on', ownerUserId: 'me', name: 'a-own', connected: true } as never,
      ],
      sharedDevicesWithMe: [
        grant({ deviceId: 'dev-share', deviceName: 'whole' }),
        grant({ deviceId: 'ws-share', deviceName: 'one', scope: 'workspace', workspaceId: 'w1' }),
        grant({ deviceId: 'read-only', deviceName: 'reader', threadAccess: 'read' }),
      ] as never,
      sharedThreadsWithMe: [grant({ deviceId: 'thread-share', deviceName: 'thread', scope: 'thread', threadId: 't' })] as never,
    }));
    expect(rows.map(row => row.id)).toEqual(['own-on', 'own-off', 'ws-share', 'dev-share', 'read-only', 'thread-share']);
    expect(rows.map(row => [row.id, row.allowed, row.workspaceIds])).toEqual([
      ['own-on', true, null], ['own-off', true, null], ['ws-share', true, ['w1']], ['dev-share', true, null],
      ['read-only', false, []], ['thread-share', false, []],
    ]);
    expect(rows.find(row => row.id === 'dev-share')?.via).toEqual({ kind: 'shared', owner: 'bob' });
    // Offline or not allowed: listed, not usable.
    expect(rows.filter(canStartOn).map(row => row.id)).toEqual(['own-on', 'ws-share', 'dev-share']);
  });

  it('widens a device reached several ways, and reads org and project access', () => {
    const rows = newThreadDevices(portal({
      sharedDevicesWithMe: [grant({ deviceId: 'x', scope: 'workspace', workspaceId: 'w1' }), grant({ deviceId: 'x', scope: 'workspace', workspaceId: 'w2' })] as never,
      orgDevices: [{ orgDeviceId: 'od', deviceId: 'org', deviceName: 'O', ownerUserId: 'c', ownerUsername: 'carol', scope: 'device', visibility: 'allMembers', threadAccess: 'control', workspaceAccess: 'read', canCreateThreads: false, allowTerminal: false, deviceConnected: true, via: { orgId: 'o', orgName: 'Acme' } }] as never,
      projectDevices: [
        { attachmentId: 'a', role: 'contributor', approvalPending: false, via: { projectId: 'p', projectName: 'Web', orgId: 'o', orgName: 'Acme' }, deviceId: 'proj', deviceName: 'P', ownerUsername: 'dan', scope: 'device', threadAccess: 'control', canCreateThreads: true, deviceConnected: true },
        { attachmentId: 'b', role: 'contributor', approvalPending: true, via: { projectId: 'p', projectName: 'Web', orgId: 'o', orgName: 'Acme' }, deviceId: 'waiting', deviceName: 'W', scope: 'device', threadAccess: 'control', canCreateThreads: true, deviceConnected: true },
      ] as never,
    }));
    expect(rows.find(row => row.id === 'x')?.workspaceIds).toEqual(['w1', 'w2']);
    expect(rows.find(row => row.id === 'org')).toMatchObject({ allowed: false, via: { kind: 'org', org: 'Acme', owner: 'carol' } });
    expect(rows.find(row => row.id === 'proj')).toMatchObject({ allowed: true, via: { kind: 'project', project: 'Web' } });
    // Waiting for the owner's approval: not listed.
    expect(rows.some(row => row.id === 'waiting')).toBe(false);
  });

  it('starts, without a page device, on the first usable device of the account, then any other', () => {
    const rows = newThreadDevices(portal({
      devices: [{ id: 'own-off', ownerUserId: 'me', name: 'mine', connected: false } as never],
      sharedDevicesWithMe: [grant({ deviceId: 'shared' })] as never,
    }));
    expect(firstNewThreadDevice(rows)).toBe('shared');
    expect(firstNewThreadDevice([])).toBeNull();
  });
});
