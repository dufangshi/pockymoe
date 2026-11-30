// The org page's Sandboxes tab (docs/sandboxes.md#web, design §6): the
// provisioner line, every sandbox with its state (admins), or the ones
// assigned to me (members), and for admins New sandbox. Each row has the
// managed object menu: Open → Start / Stop → Rebuild… / Reassign… → Delete….
import { ErrorMark, confirmAsync } from '@pockymoe/thread-ui';
import { translate, useI18n } from '@pockymoe/thread-ui/i18n';
import { ArrowRight, Box, FolderOpen, Play, Plus, RefreshCw, Square, Trash2, UserRoundCog } from 'lucide-react';
import { useCallback, useEffect, useState } from 'react';
import { Link, useNavigate } from 'react-router-dom';
import { DeviceStateMark } from '../../components/DeviceStateMark';
import { ManagedObjectMenu, type ManagedAction } from '../../components/managed/ManagedObjectMenu';
import { CreateSandboxDialog, ReassignDialog } from '../../components/sandboxes/SandboxDialogs';
import { FinishSetupButton, type SandboxData } from '../../components/sandboxes/SandboxPanel';
import { SandboxNotice, SandboxStateMark, sandboxState, sizeLabel } from '../../components/sandboxes/parts';
import { devicePageHref } from '../../lib/devicesRoute';
import { needsSetup, removeProvisioner, revokeSandbox, sandboxLifecycle } from '../../lib/sandboxActions';
import { SANDBOXES_CHANGED, sandboxApi, sandboxErrorText, type OrgProvisioner, type SandboxView } from '../../lib/sandboxApi';
import type { OrgData } from './useOrgs';

export interface SandboxList { sandboxes: SandboxView[]; provisioner: OrgProvisioner | null }

/** The org's sandboxes as the relay lists them for me; `null` until known (and for an older relay). */
export function useOrgSandboxes(orgId: string, enabled = true) {
  const [list, setList] = useState<SandboxList | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [revision, setRevision] = useState(0);
  const reload = useCallback(() => setRevision((r) => r + 1), []);
  useEffect(() => { window.addEventListener(SANDBOXES_CHANGED, reload); return () => window.removeEventListener(SANDBOXES_CHANGED, reload); }, [reload]);
  useEffect(() => {
    if (!enabled) return;
    let active = true;
    Promise.resolve().then(() => sandboxApi.list(orgId)).then((next) => {
      if (!active) return;
      if (!next || !Array.isArray(next.sandboxes)) throw new Error('unavailable');
      setList(next); setError(null);
    }).catch((e: unknown) => { if (active) setError(sandboxErrorText(e)); });
    return () => { active = false; };
  }, [orgId, enabled, revision]);
  return { list, error, reload };
}

/** "Provisioner: build-server · online", or what an admin does to get one. */
function ProvisionerLine({ data, provisioner, admin }: { data: OrgData; provisioner: OrgProvisioner | null; admin: boolean }) {
  useI18n();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string>();
  if (!provisioner) return <SandboxNotice tone={admin ? 'warn' : 'info'} testId="sandbox-no-provisioner"
    action={admin ? <Link className="orgs-link" to="/desktop/devices">{translate('sandboxes.yourDevices')}<ArrowRight size={12} aria-hidden /></Link> : undefined}>
    {translate(admin ? 'sandboxes.noProvisionerAdmin' : 'sandboxes.noProvisionerMember')}</SandboxNotice>;
  const remove = async () => {
    if (!await confirmAsync({ title: translate('sandboxes.removeProvisionerTitle', { name: provisioner.deviceName ?? '' }), description: translate('sandboxes.removeProvisionerBody'), confirmLabel: translate('sandboxes.removeProvisioner') })) return;
    setBusy(true); setError(undefined);
    await removeProvisioner(data.org.id, provisioner).catch((e: unknown) => setError(sandboxErrorText(e))).finally(() => setBusy(false));
  };
  return <div className="sandbox-provisioner" data-testid="sandbox-provisioner">
    <span className="sandbox-provisioner-label">{translate('sandboxes.provisioner')}</span>
    <span className="sandbox-provisioner-name">{provisioner.deviceName ?? provisioner.deviceId.slice(0, 8)}</span>
    <DeviceStateMark state={provisioner.online ? 'online' : 'offline'} />
    <span className="orgs-muted">{translate('sandboxes.provisionerOwner', { owner: provisioner.ownerUsername ?? translate('orgs.someone'), connection: provisioner.connectionLabel })}</span>
    {admin ? <button type="button" className="relay-button-secondary sandbox-danger-button min-h-9 px-3 text-xs" disabled={busy} onClick={() => void remove()}>{translate('sandboxes.removeProvisionerMenu')}</button> : null}
    {error ? <ErrorMark message={error} /> : null}
  </div>;
}

function SandboxRow({ data, view, provisioner, admin, onReassign }: { data: OrgData; view: SandboxView; provisioner: OrgProvisioner | null; admin: boolean; onReassign: (view: SandboxView) => void }) {
  useI18n();
  const navigate = useNavigate();
  const [error, setError] = useState<string>();
  const mine = view.assignee?.userId === data.me.userId && !view.deletedAt;
  const state = sandboxState(view);
  const ended = state === 'closed' || state === 'deleted' || !!view.deletedAt;
  const href = admin ? `/desktop/orgs/${encodeURIComponent(data.org.id)}/sandboxes/${encodeURIComponent(view.id)}` : devicePageHref(view.deviceId, 'sandbox');
  const projects = (view.record?.projects ?? []).map((p) => data.projects.find((x) => x.id === p.projectId)?.name ?? translate('orgs.aProject'));
  const run = (work: () => Promise<unknown>) => { setError(undefined); void work().catch((e: unknown) => setError(sandboxErrorText(e))); };
  const offline = !provisioner?.online || view.tokenPending;
  const unavailable = !provisioner?.online ? translate('sandboxes.provisionerOfflineAction', { name: provisioner?.deviceName ?? translate('sandboxes.theProvisioner') }) : translate('sandboxes.awaitingTokenAction');
  const running = state === 'running' || state === 'starting';
  const items: ManagedAction[] = [
    { id: 'open', label: translate('sandboxes.openMenu'), icon: <FolderOpen size={15} />, onSelect: () => navigate(href) },
  ];
  if ((admin || mine) && !ended) {
    items.push(running
      ? { id: 'stop', label: translate('sandboxes.stop'), icon: <Square size={15} />, disabled: offline, ...(offline ? { disabledReason: unavailable } : {}), separator: true, onSelect: () => run(() => sandboxLifecycle(view, provisioner, 'stop')) }
      : { id: 'start', label: translate('sandboxes.start'), icon: <Play size={15} />, disabled: offline, ...(offline ? { disabledReason: unavailable } : {}), separator: true, onSelect: () => run(() => sandboxLifecycle(view, provisioner, 'start')) });
    items.push({ id: 'rebuild', label: translate('sandboxes.rebuildMenu'), icon: <RefreshCw size={15} />, disabled: offline, ...(offline ? { disabledReason: unavailable } : {}), separator: true, onSelect: () => run(async () => {
      if (await confirmAsync({ title: translate('sandboxes.rebuildTitle', { name: view.name }), description: translate('sandboxes.rebuildBody'), confirmLabel: translate('sandboxes.rebuild'), tone: 'primary' })) await sandboxLifecycle(view, provisioner, 'rebuild');
    }) });
    if (view.record) items.push({ id: 'reassign', label: translate(admin ? 'sandboxes.reassignMenu' : 'sandboxes.handOffMenu'), icon: <UserRoundCog size={15} />, onSelect: () => onReassign(view) });
    items.push({ id: 'delete', label: translate(admin ? 'sandboxes.deleteMenu' : 'sandboxes.closeMenu'), icon: <Trash2 size={15} />, tone: 'danger', separator: true, onSelect: () => run(async () => {
      const ok = await confirmAsync(admin
        ? { title: translate('sandboxes.deleteTitle', { name: view.name }), description: translate('sandboxes.deleteBody', { name: view.name }), confirmLabel: translate('sandboxes.delete') }
        : { title: translate('sandboxes.closeTitle', { name: view.name }), description: translate('sandboxes.closeBody'), confirmLabel: translate('sandboxes.close') });
      if (ok) await revokeSandbox(view, provisioner);
    }) });
  }
  return <li className="sandbox-row" data-testid="org-sandbox" data-sandbox={view.name} data-state={state}>
    <span className="sandbox-cell sandbox-cell-name">
      <Box size={15} aria-hidden className="orgs-muted" />
      <Link to={href} className="sandbox-row-link">{view.name}</Link>
      {mine ? <span className="orgs-you">{translate('orgs.you')}</span> : null}
    </span>
    <span className="sandbox-cell" data-label={translate('sandboxes.colAssignee')}>{view.assignee?.username ?? translate('sandboxes.unassigned')}</span>
    <span className="sandbox-cell sandbox-cell-state" data-label={translate('sandboxes.colState')}>
      <SandboxStateMark view={view} />
      {!ended ? <DeviceStateMark state={view.online ? 'online' : 'offline'} /> : null}
      {!ended && view.record && !view.enrolled ? <span className="sandbox-setup-chip">{translate(mine ? 'sandboxes.finishSetup' : 'sandboxes.setupPending')}</span> : null}
    </span>
    <span className="sandbox-cell" data-label={translate('sandboxes.colSize')}>{sizeLabel(view.record?.spec)}</span>
    <span className="sandbox-cell sandbox-cell-projects" data-label={translate('sandboxes.colProjects')} title={projects.join(', ')}>{projects.length ? projects.join(', ') : '—'}</span>
    <span className="sandbox-cell sandbox-cell-menu">
      {error ? <ErrorMark message={error} /> : null}
      <ManagedObjectMenu name={view.name} items={items} className="orgs-menu" />
    </span>
  </li>;
}

export function SandboxesTab({ data, list, error, reload }: { data: OrgData; list: SandboxList | null; error: string | null; reload: () => void }) {
  useI18n();
  const admin = data.trust.admin;
  const writable = data.org.state === 'active';
  const [creating, setCreating] = useState(false);
  const [reassigning, setReassigning] = useState<SandboxView | null>(null);
  if (!list) return error ? <p className="orgs-note">{translate('sandboxes.unavailable')}<ErrorMark message={error} onRetry={reload} /></p> : <div className="product-skeleton h-24 w-full" role="status" aria-busy="true" />;
  const live = list.sandboxes.filter((s) => !s.deletedAt && sandboxState(s) !== 'closed');
  const ended = list.sandboxes.filter((s) => s.deletedAt || sandboxState(s) === 'closed');
  const setups = live.filter((s) => needsSetup(s, data.me));
  const panelData = (view: SandboxView): SandboxData => ({ view, orgName: data.org.name, audit: [], provisioner: list.provisioner, trust: data.trust, members: data.members, me: data.me, admin, assignee: view.assignee?.userId === data.me.userId });
  const rows = (items: SandboxView[]) => <ul className="sandbox-table" role="list">
    <li className="sandbox-row sandbox-row-head" aria-hidden><span>{translate('sandboxes.colName')}</span><span>{translate('sandboxes.colAssignee')}</span><span>{translate('sandboxes.colState')}</span><span>{translate('sandboxes.colSize')}</span><span>{translate('sandboxes.colProjects')}</span><span /></li>
    {items.map((s) => <SandboxRow key={s.id} data={data} view={s} provisioner={list.provisioner} admin={admin} onReassign={setReassigning} />)}
  </ul>;
  return <div className="orgs-tab" data-testid="org-sandboxes">
    {setups.map((s) => <SandboxNotice key={s.id} tone="warn" testId="sandbox-setup-notice" action={<FinishSetupButton compact data={{ view: s, provisioner: list.provisioner }} />}>
      {translate('sandboxes.setupBanner', { org: data.org.name, name: s.name })}</SandboxNotice>)}
    <div className="sandbox-tab-head">
      <ProvisionerLine data={data} provisioner={list.provisioner} admin={admin} />
      {admin && writable && list.provisioner ? <button type="button" className="relay-button-primary min-h-10 px-3 text-sm sandbox-new" onClick={() => setCreating(true)}><Plus size={14} aria-hidden />{translate('sandboxes.new')}</button> : null}
    </div>
    {live.length ? rows(live) : <p className="orgs-empty">{translate(admin ? 'sandboxes.emptyAdmin' : 'sandboxes.emptyMember')}</p>}
    {ended.length ? <section className="orgs-section"><h3 className="orgs-section-head">{translate('sandboxes.endedSection')}</h3>{rows(ended)}</section> : null}
    <p className="settings-note sandbox-authority"><Box size={14} aria-hidden />{translate('sandboxes.localAuthority')}</p>
    {creating && list.provisioner ? <CreateSandboxDialog org={data.org} members={data.members} projects={data.projects} provisioner={list.provisioner} sandboxes={list.sandboxes}
      onClose={(changed) => { setCreating(false); if (changed) reload(); }} /> : null}
    {reassigning ? <ReassignDialog data={panelData(reassigning)} onClose={(changed) => { setReassigning(null); if (changed) reload(); }} /> : null}
  </div>;
}
