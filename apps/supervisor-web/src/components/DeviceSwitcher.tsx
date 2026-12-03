import { ChevronDown, FolderKanban, LayoutGrid, Settings } from 'lucide-react';
import type { RelayOrgDeviceDto, RelayProjectDeviceDto } from '@pockymoe/shared';
import { translate, useI18n } from '@pockymoe/thread-ui/i18n';
import { DeviceStateMark } from './DeviceStateMark';
import { ManagedObjectMenu, type ManagedAction } from './managed/ManagedObjectMenu';
import { deviceSettingsHref } from '../lib/devicesRoute';
import { threadsHref, workspacesHref } from '../lib/relayRoutes';
import { useContext, useMemo } from 'react';
import { useNavigate } from 'react-router-dom';
import { DesktopStoreContext } from '../desktop/data/context';
import { useDesktopSelector } from '../desktop/data';

/** A device the switcher lists: one of the account's own, or one shared with it. */
export interface SwitcherDevice {
  id: string;
  name: string;
  connected: boolean;
  /** Someone else's device: who shared it. Only opening it is offered here. */
  sharedBy?: string | undefined;
  /** An org sandbox assigned to me: the org's name, for "Sandbox · Acme" (ui-principles §15). */
  sandboxOrg?: string | undefined;
}

/** A device reached through a project: listed in its project's group, only to open (issue #193). */
export interface SwitcherProjectDevice {
  id: string; name: string; connected: boolean;
  projectId: string; projectName: string; orgName: string; owner: string;
  /** A workspace attachment opens that workspace; the device's list is not the member's. */
  workspaceId?: string | null | undefined;
}

/** A regular device reached directly through an organization (`orgDevices`). */
export interface SwitcherOrgDevice {
  id: string; orgDeviceId: string; name: string; connected: boolean;
  orgId: string; orgName: string; owner: string;
  workspaceId?: string | null | undefined;
}

/** More projects than this fold into one "Projects…" entry (ui-principles §15). */
export const SWITCHER_PROJECT_GROUPS = 3;

/** The approved entries of `projectDevices`, one per device and project. */
export function switcherProjectDevices(entries: readonly RelayProjectDeviceDto[] | undefined): SwitcherProjectDevice[] {
  const rows = new Map<string, SwitcherProjectDevice>();
  for (const e of entries ?? []) {
    if (e.approvalPending || !e.deviceId) continue;
    const key = `${e.via.projectId}:${e.deviceId}:${e.scope === 'workspace' ? e.workspaceId ?? '' : ''}`;
    if (rows.has(key)) continue;
    rows.set(key, { id: e.deviceId, name: e.deviceName || e.deviceId.slice(0, 8), connected: e.deviceConnected === true, projectId: e.via.projectId, projectName: e.via.projectName,
      orgName: e.via.orgName, owner: e.ownerUsername ?? '', workspaceId: e.scope === 'workspace' ? e.workspaceId ?? null : null });
  }
  return [...rows.values()].sort((a, b) => a.projectName.localeCompare(b.projectName) || Number(b.connected) - Number(a.connected) || a.name.localeCompare(b.name));
}

/** Regular devices reached directly through an organization, sorted by org and connection state. */
export function switcherOrgDevices(entries: readonly RelayOrgDeviceDto[] | undefined): SwitcherOrgDevice[] {
  const rows = new Map<string, SwitcherOrgDevice>();
  for (const e of entries ?? []) {
    const key = `${e.via.orgId}:${e.deviceId}:${e.scope === 'workspace' ? e.workspaceId ?? '' : ''}`;
    if (rows.has(key)) continue;
    rows.set(key, {
      id: e.deviceId,
      orgDeviceId: e.orgDeviceId,
      name: e.deviceName || e.deviceId.slice(0, 8),
      connected: e.deviceConnected === true,
      orgId: e.via.orgId,
      orgName: e.via.orgName,
      owner: e.ownerUsername ?? '',
      workspaceId: e.scope === 'workspace' ? e.workspaceId ?? null : null,
    });
  }
  return [...rows.values()].sort((a, b) => a.orgName.localeCompare(b.orgName) || Number(b.connected) - Number(a.connected) || a.name.localeCompare(b.name));
}

/** Where a project or org device opens: its attached workspace, or its workspaces. */
export const projectDeviceHref = (device: Pick<SwitcherProjectDevice, 'id' | 'workspaceId'>) => device.workspaceId ? threadsHref(device.workspaceId, device.id) : workspacesHref(device.id);

/**
 * The one device switcher, at the top of the thread, workspace and device
 * sidebars (issue #115): the current device with its connection state; the menu
 * lists the account's devices and those shared with it (marked), then
 * org devices, project devices, "Manage this device…" and "All devices".
 */
export function DeviceSwitcher({ devices, projects = [], orgDevices = [], currentId, hrefFor, navigate, className = '' }: {
  devices: readonly SwitcherDevice[];
  /** Devices reached through projects: one group per project, after those shared with me. */
  projects?: readonly SwitcherProjectDevice[];
  /** Regular devices reached directly through organizations. */
  orgDevices?: readonly SwitcherOrgDevice[];
  /** Null on a page about every device (the devices overview). */
  currentId: string | null;
  hrefFor(deviceId: string): string;
  navigate(path: string): void;
  className?: string;
}) {
  useI18n();
  const own = devices.find(device => device.id === currentId);
  const viaOrg = own ? undefined : orgDevices.find(device => device.id === currentId);
  const viaProject = own || viaOrg ? undefined : projects.find(device => device.id === currentId);
  const current = own
    ?? (viaOrg ? { id: viaOrg.id, name: viaOrg.name, connected: viaOrg.connected, sharedBy: viaOrg.owner } : undefined)
    ?? (viaProject ? { id: viaProject.id, name: viaProject.name, connected: viaProject.connected, sharedBy: viaProject.owner } : undefined);
  const name = current?.name ?? (currentId ? currentId.slice(0, 8) : translate('desktopDevices.allDevices'));
  const orgItems: ManagedAction[] = orgDevices.map((device, index) => ({
    id: `org-device:${device.orgDeviceId}`,
    label: device.name,
    icon: <DeviceStateMark showLabel={false} state={device.connected ? 'online' : 'offline'} />,
    detail: translate('orgs.devices.switcherViaOrg', { org: device.orgName, owner: device.owner }),
    checked: device.id === currentId,
    separator: index === 0 ? devices.length > 0 : orgDevices[index - 1]!.orgId !== device.orgId,
    onSelect: () => navigate(projectDeviceHref(device)),
  }));
  const groups = [...new Set(projects.map(device => device.projectId))];
  const hasBeforeProjects = devices.length > 0 || orgItems.length > 0;
  // One group per project, "Web · Acme", its devices marked by owner; with many projects, one entry instead.
  const projectItems: ManagedAction[] = groups.length > SWITCHER_PROJECT_GROUPS
    ? [{ id: 'projects', label: translate('projects.switcherProjects'), icon: <FolderKanban />, separator: hasBeforeProjects, detail: translate('projects.switcherProjectsCount', { count: groups.length }), onSelect: () => navigate('/desktop/orgs') }]
    : projects.map((device, index) => ({
      id: `project:${device.projectId}:${device.id}:${device.workspaceId ?? ''}`,
      label: device.name,
      icon: <DeviceStateMark showLabel={false} state={device.connected ? 'online' : 'offline'} />,
      detail: translate('projects.switcherVia', { project: device.projectName, org: device.orgName, owner: device.owner }),
      checked: device.id === currentId,
      // A line before each project's group, except at the very top of the menu.
      separator: index === 0 ? hasBeforeProjects : projects[index - 1]!.projectId !== device.projectId,
      onSelect: () => navigate(projectDeviceHref(device)),
    }));
  const items: ManagedAction[] = [
    ...devices.map(device => ({
      id: `device:${device.id}`,
      label: device.name,
      icon: <DeviceStateMark showLabel={false} state={device.connected ? 'online' : 'offline'} />,
      ...(device.sharedBy !== undefined ? { detail: device.sharedBy ? translate('devices.sharedBy', { owner: device.sharedBy }) : translate('devices.sharedMark') }
        : device.sandboxOrg ? { detail: translate('sandboxes.deviceLabel', { org: device.sandboxOrg }) } : {}),
      checked: device.id === currentId,
      onSelect: () => navigate(hrefFor(device.id)),
    })),
    ...orgItems,
    ...projectItems,
    // A shared device is managed by its owner: here it is only opened.
    ...(current && current.sharedBy === undefined ? [{ id: 'manage', label: translate('devices.manageThisDevice'), icon: <Settings />, separator: true, onSelect: () => navigate(deviceSettingsHref(current.id)) }] : []),
    { id: 'all', label: translate('desktopDevices.allDevices'), icon: <LayoutGrid />, separator: !(current && current.sharedBy === undefined), onSelect: () => navigate('/desktop/devices') },
  ];
  const state = current ? (current.connected ? 'online' : 'offline') : null;
  return (
    <ManagedObjectMenu
      name={name}
      items={items}
      className={`device-switcher ${className}`}
      trigger={{
        label: state ? translate('devices.switcherLabel', { device: name, state: translate(state === 'online' ? 'desktopDevices.online' : 'desktopDevices.offline') }) : translate('devices.switcherLabelAll', { device: name }),
        menuLabel: translate('devices.switcherMenu'),
        content: <>
          {state ? <DeviceStateMark showLabel={false} state={state} /> : null}
          <span className="managed-menu-switch-name">{name}</span>
          {current?.sharedBy !== undefined ? <span className="managed-menu-switch-shared">{viaOrg ? viaOrg.orgName : viaProject ? viaProject.projectName : translate('devices.sharedMark')}</span>
            : own?.sandboxOrg ? <span className="managed-menu-switch-shared">{translate('sandboxes.deviceLabel', { org: own.sandboxOrg })}</span> : null}
          <ChevronDown aria-hidden="true" />
        </>,
      }}
    />
  );
}

/** The switcher over the account index of the computer's navigation shell; nothing without one (a phone, local mode). */
export function IndexedDeviceSwitcher(props: { currentId: string | null; hrefFor(deviceId: string): string; className?: string }) {
  return useContext(DesktopStoreContext) ? <IndexedSwitcher {...props} /> : null;
}

function IndexedSwitcher({ currentId, hrefFor, className }: { currentId: string | null; hrefFor(deviceId: string): string; className?: string | undefined }) {
  const navigate = useNavigate();
  const owned = useDesktopSelector(index => index.devices);
  const shared = useDesktopSelector(index => index.sharedDevices);
  const viaProjects = useDesktopSelector(index => index.projectDevices);
  const viaOrgs = useDesktopSelector(index => index.orgDevices);
  const projects = useMemo(() => switcherProjectDevices(viaProjects), [viaProjects]);
  const orgDevices = useMemo(() => switcherOrgDevices(viaOrgs), [viaOrgs]);
  const devices = useMemo<SwitcherDevice[]>(() => [
    ...[...owned].sort((a, b) => Number(b.connected) - Number(a.connected) || a.name.localeCompare(b.name)).map(({ id, name, connected, sandbox }) => ({ id, name, connected, ...(sandbox ? { sandboxOrg: sandbox.orgName } : {}) })),
    ...(shared ?? []).map(({ id, name, connected, ownerName }) => ({ id, name, connected, sharedBy: ownerName })),
  ], [owned, shared]);
  return <DeviceSwitcher devices={devices} projects={projects} orgDevices={orgDevices} currentId={currentId} hrefFor={hrefFor} navigate={navigate} {...(className ? { className } : {})} />;
}
