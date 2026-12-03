import { ErrorMark, confirmAsync } from '@pockymoe/thread-ui';
import { translate, useI18n } from '@pockymoe/thread-ui/i18n';
import {
  ArrowRight, Box, Eye, FolderOpen, Monitor, Play, Plus, RefreshCw, Search, Shield, SlidersHorizontal, Square, Terminal, Trash2, UserRoundCog,
} from 'lucide-react';
import { useMemo, useState } from 'react';
import { Link, useNavigate } from 'react-router-dom';
import { DeviceStateMark } from '../../components/DeviceStateMark';
import { projectDeviceHref } from '../../components/DeviceSwitcher';
import { ManagedObjectMenu, type ManagedAction } from '../../components/managed/ManagedObjectMenu';
import { CreateSandboxDialog, ReassignDialog } from '../../components/sandboxes/SandboxDialogs';
import { FinishSetupButton, type SandboxData } from '../../components/sandboxes/SandboxPanel';
import { SandboxNotice, SandboxStateMark, sandboxState, sizeLabel } from '../../components/sandboxes/parts';
import { devicePageHref } from '../../lib/devicesRoute';
import { removeOrgDevice } from '../../lib/orgActions';
import { orgErrorText, type OrgDeviceItem } from '../../lib/orgApi';
import type { OrgDeviceAccess } from '../../lib/orgProtocol';
import { needsSetup, revokeSandbox, sandboxLifecycle } from '../../lib/sandboxActions';
import { sandboxErrorText, type OrgProvisioner, type SandboxView } from '../../lib/sandboxApi';
import { AddOrgDeviceDialog, OrgDevicePolicyDialog } from './OrgDeviceDialogs';
import type { SandboxList } from './SandboxesTab';
import type { OrgData } from './useOrgs';

export type DeviceFilter = 'all' | 'devices' | 'sandboxes';

function visibilityLabel(item: OrgDeviceItem): string {
  const policy = item.policy;
  if (!policy || policy.visibility === 'allMembers') return translate('orgs.devices.visAllMembers');
  if (policy.visibility === 'projects') return translate('orgs.devices.visProjects', { count: policy.projectIds.length });
  return translate('orgs.devices.visMembers', { count: policy.memberUserIds.length });
}

function AccessTags({ access }: { access: OrgDeviceAccess }) {
  return (
    <div className="orgs-device-tags">
      <span className={`orgs-tag${access.threadAccess === 'control' ? ' is-control' : ''}`}>
        {translate(access.threadAccess === 'control' ? 'orgs.devices.tagControl' : 'orgs.devices.tagRead')}
      </span>
      {access.workspaceAccess === 'write' ? (
        <span className="orgs-tag">{translate('orgs.devices.tagFilesWrite')}</span>
      ) : access.workspaceAccess === 'read' ? (
        <span className="orgs-tag">{translate('orgs.devices.tagFilesRead')}</span>
      ) : null}
      {access.canCreateThreads && access.threadAccess === 'control' ? (
        <span className="orgs-tag">{translate('orgs.devices.tagCreateThreads')}</span>
      ) : null}
      {access.allowTerminal && access.threadAccess === 'control' ? (
        <span className="orgs-tag is-terminal">
          <Terminal size={11} aria-hidden />
          {translate('orgs.devices.tagTerminal')}
        </span>
      ) : null}
    </div>
  );
}

function OrgDeviceCard({
  data,
  item,
  admin,
  writable,
  onConfigurePolicy,
  onEditCeiling,
}: {
  data: OrgData;
  item: OrgDeviceItem;
  admin: boolean;
  writable: boolean;
  onConfigurePolicy: (item: OrgDeviceItem) => void;
  onEditCeiling: (item: OrgDeviceItem) => void;
}) {
  useI18n();
  const navigate = useNavigate();
  const [error, setError] = useState<string>();
  const mine = item.ownerUserId === data.me.userId;
  const href = projectDeviceHref({ id: item.deviceId, workspaceId: item.scope === 'workspace' ? item.workspaceId : null });
  const canOpen = mine || Boolean(item.effectiveAccess);
  const shownAccess: OrgDeviceAccess = item.effectiveAccess
    ?? item.policy?.defaultAccess
    ?? { threadAccess: 'read', workspaceAccess: 'none', canCreateThreads: false, allowTerminal: false };
  const stalePolicy = admin && Boolean(item.policy && !item.policy.signerCurrent);

  const remove = async () => {
    const ok = await confirmAsync({
      title: translate('orgs.devices.removeTitle', { device: item.deviceName, org: data.org.name }),
      description: mine
        ? translate('orgs.devices.removeBodyOwner')
        : translate('orgs.devices.removeBodyAdmin', { owner: item.ownerUsername }),
      confirmLabel: translate('orgs.devices.removeConfirm'),
    });
    if (!ok) return;
    setError(undefined);
    await removeOrgDevice(data.org.id, item, mine).catch((e: unknown) => setError(orgErrorText(e)));
  };

  const menuItems: ManagedAction[] = [];
  if (canOpen) {
    menuItems.push({ id: 'open', label: translate('devices.manageOpen'), icon: <FolderOpen size={15} />, onSelect: () => navigate(href) });
  }
  if (admin && writable) {
    menuItems.push({
      id: 'policy',
      label: translate('orgs.devices.configurePolicyMenu'),
      icon: <SlidersHorizontal size={15} />,
      separator: menuItems.length > 0,
      onSelect: () => onConfigurePolicy(item),
    });
  }
  if (mine && writable) {
    menuItems.push({
      id: 'ceiling',
      label: translate('orgs.devices.editCeilingMenu'),
      icon: <Shield size={15} />,
      onSelect: () => onEditCeiling(item),
    });
  }
  if ((mine || admin) && item.status === 'live') {
    menuItems.push({
      id: 'remove',
      label: translate('orgs.devices.removeMenu'),
      icon: <Trash2 size={15} />,
      tone: 'danger',
      separator: menuItems.length > 0,
      onSelect: () => void remove(),
    });
  }

  return (
    <li className="orgs-device-card" data-testid="org-device-card" data-device={item.deviceName} data-kind="device">
      <div className="orgs-device-card-head">
        <div className="orgs-device-title-block">
          <div className="orgs-device-name-row">
            <DeviceStateMark showLabel={false} state={item.deviceConnected ? 'online' : 'offline'} />
            {canOpen ? (
              <Link to={href} className="orgs-device-name" title={item.deviceName}>{item.deviceName}</Link>
            ) : (
              <span className="orgs-device-name" title={item.deviceName}>{item.deviceName}</span>
            )}
            <span className="orgs-tag is-device"><Monitor size={11} aria-hidden />{translate('orgs.devices.typeDevice')}</span>
          </div>
          <div className="orgs-device-meta">
            <span className="orgs-device-meta-item"><Eye size={12} aria-hidden />{visibilityLabel(item)}</span>
            {item.scope === 'workspace' ? (
              <span className="orgs-device-meta-item">· {item.workspaceLabel ?? item.workspaceId}</span>
            ) : null}
          </div>
        </div>
        {menuItems.length ? <ManagedObjectMenu name={item.deviceName} items={menuItems} className="orgs-menu" /> : null}
      </div>

      <AccessTags access={shownAccess} />

      {stalePolicy ? (
        <div className="orgs-member-note" data-tone="warn">
          <div className="orgs-member-note-row">
            <span>{translate('orgs.devices.signerNotCurrent')}</span>
            <button type="button" className="relay-button-secondary min-h-8 px-2.5 text-xs" onClick={() => onConfigurePolicy(item)}>
              {translate('orgs.devices.configurePolicyMenu')}
            </button>
          </div>
        </div>
      ) : null}

      {error ? <ErrorMark message={error} /> : null}

      <div className="orgs-device-footer">
        <span className="orgs-device-owner">
          {mine ? translate('projects.yourDevice') : translate('projects.ownedBy', { owner: item.ownerUsername })}
          {mine ? <span className="orgs-you">{translate('orgs.you')}</span> : null}
        </span>
        <div className="orgs-device-footer-actions">
          {admin && writable ? (
            <button type="button" className="relay-button-secondary min-h-8 px-2.5 text-xs" onClick={() => onConfigurePolicy(item)}>
              <SlidersHorizontal size={12} aria-hidden />
              {translate('orgs.devices.configurePolicyMenu').replace(/…$/, '')}
            </button>
          ) : null}
          {canOpen ? (
            <Link to={href} className="relay-button-primary min-h-8 px-3 text-xs">
              {translate('devices.manageOpen')}
              <ArrowRight size={12} aria-hidden />
            </Link>
          ) : null}
        </div>
      </div>
    </li>
  );
}

function OrgSandboxCard({
  data,
  view,
  provisioner,
  admin,
  onReassign,
}: {
  data: OrgData;
  view: SandboxView;
  provisioner: OrgProvisioner | null;
  admin: boolean;
  onReassign: (view: SandboxView) => void;
}) {
  useI18n();
  const navigate = useNavigate();
  const [error, setError] = useState<string>();
  const mine = view.assignee?.userId === data.me.userId && !view.deletedAt;
  const state = sandboxState(view);
  const ended = state === 'closed' || state === 'deleted' || Boolean(view.deletedAt);
  const href = admin ? `/desktop/orgs/${encodeURIComponent(data.org.id)}/sandboxes/${encodeURIComponent(view.id)}` : devicePageHref(view.deviceId, 'sandbox');
  const projects = (view.record?.projects ?? []).map((p) => data.projects.find((x) => x.id === p.projectId)?.name ?? translate('orgs.aProject'));
  const run = (work: () => Promise<unknown>) => { setError(undefined); void work().catch((e: unknown) => setError(sandboxErrorText(e))); };
  const offline = !provisioner?.online || view.tokenPending;
  const unavailable = !provisioner?.online
    ? translate('sandboxes.provisionerOfflineAction', { name: provisioner?.deviceName ?? translate('sandboxes.theProvisioner') })
    : translate('sandboxes.awaitingTokenAction');
  const running = state === 'running' || state === 'starting';

  const items: ManagedAction[] = [
    { id: 'open', label: translate('sandboxes.openMenu'), icon: <FolderOpen size={15} />, onSelect: () => navigate(href) },
  ];
  if ((admin || mine) && !ended) {
    items.push(
      running
        ? { id: 'stop', label: translate('sandboxes.stop'), icon: <Square size={15} />, disabled: offline, ...(offline ? { disabledReason: unavailable } : {}), separator: true, onSelect: () => run(() => sandboxLifecycle(view, provisioner, 'stop')) }
        : { id: 'start', label: translate('sandboxes.start'), icon: <Play size={15} />, disabled: offline, ...(offline ? { disabledReason: unavailable } : {}), separator: true, onSelect: () => run(() => sandboxLifecycle(view, provisioner, 'start')) },
    );
    items.push({
      id: 'rebuild',
      label: translate('sandboxes.rebuildMenu'),
      icon: <RefreshCw size={15} />,
      disabled: offline,
      ...(offline ? { disabledReason: unavailable } : {}),
      separator: true,
      onSelect: () => run(async () => {
        if (await confirmAsync({ title: translate('sandboxes.rebuildTitle', { name: view.name }), description: translate('sandboxes.rebuildBody'), confirmLabel: translate('sandboxes.rebuild'), tone: 'primary' }))
          await sandboxLifecycle(view, provisioner, 'rebuild');
      }),
    });
    if (view.record) {
      items.push({ id: 'reassign', label: translate(admin ? 'sandboxes.reassignMenu' : 'sandboxes.handOffMenu'), icon: <UserRoundCog size={15} />, onSelect: () => onReassign(view) });
    }
    items.push({
      id: 'delete',
      label: translate(admin ? 'sandboxes.deleteMenu' : 'sandboxes.closeMenu'),
      icon: <Trash2 size={15} />,
      tone: 'danger',
      separator: true,
      onSelect: () => run(async () => {
        const ok = await confirmAsync(admin
          ? { title: translate('sandboxes.deleteTitle', { name: view.name }), description: translate('sandboxes.deleteBody', { name: view.name }), confirmLabel: translate('sandboxes.delete') }
          : { title: translate('sandboxes.closeTitle', { name: view.name }), description: translate('sandboxes.closeBody'), confirmLabel: translate('sandboxes.close') });
        if (ok) await revokeSandbox(view, provisioner);
      }),
    });
  }

  return (
    <li className="orgs-device-card" data-testid="org-sandbox" data-sandbox={view.name} data-state={state} data-ended={ended ? 'true' : undefined} data-kind="sandbox">
      <div className="orgs-device-card-head">
        <div className="orgs-device-title-block">
          <div className="orgs-device-name-row">
            {!ended ? <DeviceStateMark showLabel={false} state={view.online ? 'online' : 'offline'} /> : null}
            <Link to={href} className="orgs-device-name" title={view.name}>{view.name}</Link>
            <span className="orgs-tag is-sandbox"><Box size={11} aria-hidden />{translate('orgs.devices.typeSandbox')}</span>
          </div>
          <div className="orgs-device-meta">
            <SandboxStateMark view={view} />
            <span>· {sizeLabel(view.record?.spec)}</span>
            {projects.length ? <span title={projects.join(', ')}>· {projects.join(', ')}</span> : null}
          </div>
        </div>
        <ManagedObjectMenu name={view.name} items={items} className="orgs-menu" />
      </div>

      {!ended && view.record && !view.enrolled ? (
        <div className="orgs-device-tags">
          <span className="orgs-tag is-warn">{translate(mine ? 'sandboxes.finishSetup' : 'sandboxes.setupPending')}</span>
        </div>
      ) : null}

      {error ? <ErrorMark message={error} /> : null}

      <div className="orgs-device-footer">
        <span className="orgs-device-owner">
          {view.assignee?.username
            ? translate('orgs.devices.visAssigned', { name: view.assignee.username })
            : translate('sandboxes.unassigned')}
          {mine ? <span className="orgs-you">{translate('orgs.you')}</span> : null}
        </span>
        <div className="orgs-device-footer-actions">
          <Link to={href} className="relay-button-primary min-h-8 px-3 text-xs">
            {translate('devices.manageOpen')}
            <ArrowRight size={12} aria-hidden />
          </Link>
        </div>
      </div>
    </li>
  );
}

export function DevicesTab({
  data,
  sandboxes,
  sandboxesError,
  reloadSandboxes,
  initialFilter = 'all',
  addDeviceOpen,
  setAddDeviceOpen,
}: {
  data: OrgData;
  sandboxes: SandboxList | null;
  sandboxesError: string | null;
  reloadSandboxes: () => void;
  initialFilter?: DeviceFilter;
  addDeviceOpen: boolean;
  setAddDeviceOpen: (open: boolean) => void;
}) {
  useI18n();
  const admin = data.trust.admin;
  const writable = data.org.state === 'active';
  const [filter, setFilter] = useState<DeviceFilter>(initialFilter);
  const [query, setQuery] = useState('');
  const [editingCeiling, setEditingCeiling] = useState<OrgDeviceItem | null>(null);
  const [configuringPolicy, setConfiguringPolicy] = useState<OrgDeviceItem | null>(null);
  const [creatingSandbox, setCreatingSandbox] = useState(false);
  const [reassigning, setReassigning] = useState<SandboxView | null>(null);

  const liveOrgDevices = useMemo(
    () => data.orgDevices.filter((d) => d.status === 'live'),
    [data.orgDevices],
  );
  const allSandboxes = sandboxes?.sandboxes ?? [];
  const liveSandboxes = useMemo(
    () => allSandboxes.filter((s) => !s.deletedAt && sandboxState(s) !== 'closed'),
    [allSandboxes],
  );
  const endedSandboxes = useMemo(
    () => allSandboxes.filter((s) => Boolean(s.deletedAt) || sandboxState(s) === 'closed'),
    [allSandboxes],
  );
  const setups = liveSandboxes.filter((s) => needsSetup(s, data.me));

  const q = query.trim().toLowerCase();
  const filteredDevices = useMemo(() => {
    if (filter === 'sandboxes') return [];
    if (!q) return liveOrgDevices;
    return liveOrgDevices.filter((d) =>
      d.deviceName.toLowerCase().includes(q)
      || d.ownerUsername.toLowerCase().includes(q)
      || (d.workspaceLabel ?? '').toLowerCase().includes(q),
    );
  }, [filter, liveOrgDevices, q]);

  const filteredSandboxes = useMemo(() => {
    if (filter === 'devices') return [];
    if (!q) return liveSandboxes;
    return liveSandboxes.filter((s) =>
      s.name.toLowerCase().includes(q)
      || (s.assignee?.username ?? '').toLowerCase().includes(q),
    );
  }, [filter, liveSandboxes, q]);

  const panelData = (view: SandboxView): SandboxData => ({
    view,
    orgName: data.org.name,
    audit: [],
    provisioner: sandboxes?.provisioner ?? null,
    trust: data.trust,
    members: data.members,
    me: data.me,
    admin,
    assignee: view.assignee?.userId === data.me.userId,
  });

  const totalLive = liveOrgDevices.length + liveSandboxes.length;
  const shownCount = filteredDevices.length + filteredSandboxes.length;

  return (
    <div className="orgs-tab" data-testid="org-devices-tab">
      {setups.map((s) => (
        <SandboxNotice
          key={s.id}
          tone="warn"
          testId="sandbox-setup-notice"
          action={<FinishSetupButton compact data={{ view: s, provisioner: sandboxes?.provisioner ?? null }} />}
        >
          {translate('sandboxes.setupBanner', { org: data.org.name, name: s.name })}
        </SandboxNotice>
      ))}

      <div className="orgs-toolbar">
        <div className="orgs-toolbar-left">
          <span className="product-segmented is-compact" role="radiogroup" aria-label={translate('orgs.tabDevices')}>
            {(['all', 'devices', 'sandboxes'] as const).map((key) => (
              <button
                key={key}
                type="button"
                role="radio"
                className="product-segment"
                aria-checked={filter === key}
                onClick={() => setFilter(key)}
              >
                {translate(
                  key === 'all' ? 'orgs.devices.filterAll' : key === 'devices' ? 'orgs.devices.filterNormal' : 'orgs.devices.filterSandbox',
                )}
              </button>
            ))}
          </span>
          <label className="orgs-search">
            <Search size={14} aria-hidden className="orgs-search-icon" />
            <input
              type="search"
              className="orgs-search-input"
              value={query}
              placeholder={translate('orgs.devices.searchPlaceholder')}
              onChange={(e) => setQuery(e.target.value)}
            />
          </label>
        </div>

        <div className="orgs-toolbar-right">
          {writable ? (
            <button type="button" className="relay-button-primary min-h-9 px-3 text-sm" onClick={() => setAddDeviceOpen(true)}>
              <Plus size={14} aria-hidden />
              {translate('orgs.devices.addDevice')}
            </button>
          ) : null}
          {admin && writable && sandboxes?.provisioner ? (
            <button type="button" className="relay-button-secondary min-h-9 px-3 text-sm" onClick={() => setCreatingSandbox(true)}>
              <Box size={14} aria-hidden />
              {translate('sandboxes.new')}
            </button>
          ) : null}
        </div>
      </div>

      {sandboxesError && filter === 'sandboxes' ? (
        <p className="orgs-note">{translate('sandboxes.unavailable')} <ErrorMark message={sandboxesError} onRetry={reloadSandboxes} /></p>
      ) : null}

      {shownCount > 0 ? (
        <ul className="orgs-device-grid" role="list">
          {filteredDevices.map((item) => (
            <OrgDeviceCard
              key={item.id}
              data={data}
              item={item}
              admin={admin}
              writable={writable}
              onConfigurePolicy={setConfiguringPolicy}
              onEditCeiling={setEditingCeiling}
            />
          ))}
          {filteredSandboxes.map((view) => (
            <OrgSandboxCard
              key={view.id}
              data={data}
              view={view}
              provisioner={sandboxes?.provisioner ?? null}
              admin={admin}
              onReassign={setReassigning}
            />
          ))}
        </ul>
      ) : (
        <div className="orgs-empty-card" data-testid="org-devices-empty">
          <Monitor size={28} aria-hidden />
          <h3>{translate(totalLive > 0 ? 'orgs.devices.noMatches' : 'orgs.devices.emptyTitle')}</h3>
          {totalLive === 0 ? <p>{translate('orgs.devices.emptyHint')}</p> : null}
          {totalLive === 0 && writable ? (
            <div className="orgs-actions">
              <button type="button" className="relay-button-primary min-h-9 px-3 text-sm" onClick={() => setAddDeviceOpen(true)}>
                <Plus size={14} aria-hidden />
                {translate('orgs.devices.addDevice')}
              </button>
              {admin && sandboxes?.provisioner ? (
                <button type="button" className="relay-button-secondary min-h-9 px-3 text-sm" onClick={() => setCreatingSandbox(true)}>
                  <Box size={14} aria-hidden />
                  {translate('sandboxes.new')}
                </button>
              ) : null}
            </div>
          ) : null}
        </div>
      )}

      {filter !== 'devices' && endedSandboxes.length > 0 ? (
        <section className="orgs-section">
          <h3 className="orgs-section-head">{translate('sandboxes.endedSection')}</h3>
          <ul className="orgs-device-grid" role="list">
            {endedSandboxes.map((view) => (
              <OrgSandboxCard
                key={view.id}
                data={data}
                view={view}
                provisioner={sandboxes?.provisioner ?? null}
                admin={admin}
                onReassign={setReassigning}
              />
            ))}
          </ul>
        </section>
      ) : null}

      {addDeviceOpen ? <AddOrgDeviceDialog data={data} onClose={() => setAddDeviceOpen(false)} /> : null}
      {editingCeiling ? <AddOrgDeviceDialog data={data} editing={editingCeiling} onClose={() => setEditingCeiling(null)} /> : null}
      {configuringPolicy ? <OrgDevicePolicyDialog data={data} item={configuringPolicy} onClose={() => setConfiguringPolicy(null)} /> : null}
      {creatingSandbox && sandboxes?.provisioner ? (
        <CreateSandboxDialog
          org={data.org}
          members={data.members}
          projects={data.projects}
          provisioner={sandboxes.provisioner}
          sandboxes={sandboxes.sandboxes}
          onClose={(changed) => { setCreatingSandbox(false); if (changed) reloadSandboxes(); }}
        />
      ) : null}
      {reassigning ? (
        <ReassignDialog
          data={panelData(reassigning)}
          onClose={(changed) => { setReassigning(null); if (changed) reloadSandboxes(); }}
        />
      ) : null}
    </div>
  );
}
