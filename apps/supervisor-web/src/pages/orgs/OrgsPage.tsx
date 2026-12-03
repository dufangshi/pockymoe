// Organizations: the account's orgs and invitations (`/desktop/orgs`), one
// org with its Devices, Members, Projects, Activity and Settings tabs
// (`/desktop/orgs/:orgId?tab=`), and one of its sandboxes for admins
// (`/desktop/orgs/:orgId/sandboxes/:sandboxId`).
import { ErrorMark } from '@pockymoe/thread-ui';
import { translate, useI18n } from '@pockymoe/thread-ui/i18n';
import { ArrowLeft, Box, ExternalLink, FolderKanban, MailOpen, Monitor, Plus, Users } from 'lucide-react';
import { useEffect, useState, type ReactNode } from 'react';
import { Link, useNavigate, useParams, useSearchParams } from 'react-router-dom';
import { ProductHeader } from '../../components/ProductHeader';
import { SandboxPanel } from '../../components/sandboxes/SandboxPanel';
import { sandboxState } from '../../components/sandboxes/parts';
import { useDesktopWorkspaceLayout, WorkspacesFrame } from '../../desktop/WorkspacesFrame';
import { useDesktopSelector } from '../../desktop/data';
import { resignPendingRevocations } from '../../lib/orgActions';
import { orgErrorText } from '../../lib/orgApi';
import { sandboxApi } from '../../lib/sandboxApi';
import { ActivityTab } from './ActivityTab';
import { DevicesTab } from './DevicesTab';
import { MembersTab } from './MembersTab';
import { GenesisCard, OrgsIndex } from './OrgsIndex';
import { FORKS_DOC, OrgBanner, OrgMonogram, OrgRoleChip, OrgStateBadge } from './parts';
import { ProjectsTab } from './ProjectsTab';
import { useOrgSandboxes } from './SandboxesTab';
import { SettingsTab } from './SettingsTab';
import { useOrg, useOrgList, type OrgData } from './useOrgs';
import './orgs.css';

type OrgTab = 'devices' | 'members' | 'projects' | 'activity' | 'settings';

function PendingRevocations({ data }: { data: OrgData }) {
  useI18n();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string>();
  const count = data.trust.pendingRevocations.length;
  if (!data.trust.admin || !count) return null;
  const frozen = data.trust.forkedAt !== null;
  const sign = () => { setBusy(true); setError(undefined); void resignPendingRevocations(data.org.id).catch((e: unknown) => setError(orgErrorText(e))).finally(() => setBusy(false)); };
  return <OrgBanner tone="warn" testId="org-pending-revocations" title={translate('orgs.pendingRevocationsTitle', { count })}
    action={<><button type="button" className="relay-button-primary min-h-10 px-3 text-sm" disabled={busy || frozen} onClick={sign}>{busy ? translate('orgs.signing') : translate('orgs.signAgain')}</button>
      {frozen ? <ErrorMark kind="unavailable" message={translate('orgs.frozenNoGrants')} /> : error ? <ErrorMark message={error} onRetry={sign} /> : null}</>}>
    <p>{translate('orgs.pendingRevocationsText')}</p>
  </OrgBanner>;
}

/** What is wrong with the org as a whole, and what admins and members can still do. */
function OrgBanners({ data }: { data: OrgData }) {
  useI18n();
  const { trust, org } = data;
  const banners: ReactNode[] = [];
  if (trust.pinStatus === 'invalid' && !org.awaitingGenesis) banners.push(<OrgBanner key="invalid" tone="danger" testId="org-chain-invalid" title={translate('orgs.chainInvalidTitle')}><p>{translate('orgs.chainInvalidText')}</p></OrgBanner>);
  if (trust.pinStatus === 'rollback' || trust.pinStatus === 'mismatch') banners.push(<OrgBanner key="pin" tone="danger" testId="org-pin-mismatch" title={translate('orgs.pinMismatchTitle')}>
    <p>{translate(trust.pinStatus === 'rollback' ? 'orgs.pinRollbackText' : 'orgs.pinMismatchText', { revision: trust.pin?.revision ?? 0 })}</p></OrgBanner>);
  if (trust.forkedAt !== null) banners.push(<OrgBanner key="fork" tone="warn" testId="org-frozen" title={translate('orgs.frozenTitle')}>
    <p>{translate('orgs.frozenText', { revision: trust.forkedAt })}</p>
    <p>{translate(trust.admin ? 'orgs.frozenAdmin' : 'orgs.frozenMember')}</p>
    <p>{translate('orgs.frozenOwners')} <a className="orgs-link" href={FORKS_DOC} target="_blank" rel="noreferrer">{translate('orgs.frozenLearnMore')}<ExternalLink size={12} aria-hidden /></a></p>
  </OrgBanner>);
  if (org.state === 'closed') banners.push(<OrgBanner key="closed" tone="info" title={translate('orgs.closedTitle')}><p>{translate('orgs.closedText')}</p></OrgBanner>);
  if (org.state === 'disabled') banners.push(<OrgBanner key="disabled" tone="warn" title={translate('orgs.disabledTitle')}><p>{translate('orgs.disabledText')}</p></OrgBanner>);
  return <>{banners}<PendingRevocations data={data} /></>;
}

function OrgDetail({ orgId }: { orgId: string }) {
  useI18n();
  const { data, error, reload } = useOrg(orgId);
  const [params] = useSearchParams();
  const navigate = useNavigate();
  const [addDeviceOpen, setAddDeviceOpen] = useState(false);
  const [inviteOpen, setInviteOpen] = useState(false);
  const [createProjectOpen, setCreateProjectOpen] = useState(false);
  const [createSandboxOpen, setCreateSandboxOpen] = useState(false);

  const rawRequested = params.get('tab');
  // Keep `?tab=sandboxes` working cleanly by opening Devices pre-filtered to Sandboxes.
  const requested = (rawRequested === 'sandboxes' ? 'devices' : rawRequested) as OrgTab | null;
  const admin = data?.trust.admin ?? false;
  const sandboxes = useOrgSandboxes(orgId, !!data && !data.org.awaitingGenesis);

  const tabs: OrgTab[] = admin
    ? ['devices', 'members', 'projects', 'activity', 'settings']
    : ['devices', 'members', 'projects', 'settings'];
  const tab: OrgTab = requested && tabs.includes(requested) ? requested : 'devices';
  const choose = (next: OrgTab) => navigate(
    next === 'devices' ? `/desktop/orgs/${encodeURIComponent(orgId)}` : `/desktop/orgs/${encodeURIComponent(orgId)}?tab=${next}`,
  );
  const back = <nav className="orgs-breadcrumb"><Link to="/desktop/orgs"><ArrowLeft size={14} aria-hidden />{translate('orgs.allOrgs')}</Link></nav>;

  if (!data) {
    return <>{back}{error ? <p className="orgs-note">{translate('orgs.unavailable')}<ErrorMark message={error} onRetry={reload} /></p> : <div className="product-skeleton h-28 w-full" role="status" aria-busy="true" />}</>;
  }

  const writable = data.org.state === 'active';
  const writableAdmin = data.org.state === 'active' || data.org.state === 'frozen';

  const liveOrgDevices = data.orgDevices.filter((d) => d.status === 'live');
  const liveSandboxes = (sandboxes.list?.sandboxes ?? []).filter((s) => !s.deletedAt && sandboxState(s) !== 'closed');
  const totalDevices = liveOrgDevices.length + liveSandboxes.length;
  const onlineDevices = liveOrgDevices.filter((d) => d.deviceConnected).length + liveSandboxes.filter((s) => s.online).length;
  const adminCount = data.trust.chain?.head.admins.length ?? data.members.filter((m) => m.role === 'admin').length;
  const openProjects = data.projects.filter((p) => !p.closedAt).length;
  const pendingInvites = (data.invitations ?? []).filter((i) => i.status === 'sent' || i.status === 'accepted').length;
  // Accepted invitations wait for an admin to compare safety codes with the invitee.
  const invitesWaitingForMe = (data.invitations ?? []).filter((i) => i.status === 'accepted').length;
  const liveChannels = data.channels.filter((c) => c.status === 'live').length;

  const label = {
    devices: 'orgs.tabDevices',
    members: 'orgs.tabMembers',
    projects: 'orgs.tabProjects',
    activity: 'orgs.tabActivity',
    settings: 'orgs.tabSettings',
  } as const;

  const tabCount: Partial<Record<OrgTab, number>> = {
    devices: totalDevices,
    members: data.members.length,
    projects: openProjects,
  };

  // One place for a tab's main actions: the header, never repeated in the tab's toolbar.
  let headerCta: ReactNode = null;
  if (!data.org.awaitingGenesis) {
    if (tab === 'devices' && writable) {
      headerCta = <>
        {admin && sandboxes.list?.provisioner ? (
          <button type="button" className="relay-button-secondary min-h-10 px-3.5 text-sm" onClick={() => setCreateSandboxOpen(true)}>
            <Box size={15} aria-hidden />
            {translate('sandboxes.new')}
          </button>
        ) : null}
        <button type="button" className="relay-button-primary min-h-10 px-3.5 text-sm" onClick={() => setAddDeviceOpen(true)}>
          <Plus size={15} aria-hidden />
          {translate('orgs.devices.addDevice')}
        </button>
      </>;
    } else if (tab === 'members' && admin && writableAdmin) {
      headerCta = (
        <button type="button" className="relay-button-primary min-h-10 px-3.5 text-sm" onClick={() => setInviteOpen(true)}>
          <Plus size={15} aria-hidden />
          {translate('orgs.members.inviteButton')}
        </button>
      );
    } else if (tab === 'projects' && admin && writableAdmin) {
      headerCta = (
        <button type="button" className="relay-button-primary min-h-10 px-3.5 text-sm" onClick={() => setCreateProjectOpen(true)}>
          <Plus size={15} aria-hidden />
          {translate('orgs.newProject')}
        </button>
      );
    }
  }

  return <div className="orgs-detail" data-org={data.org.name}>
    {back}
    <header className="orgs-header">
      <div className="orgs-header-identity">
        <OrgMonogram name={data.org.name} />
        <div className="orgs-header-text">
          <div className="orgs-header-title-row">
            <h1 title={data.org.name}>{data.org.name}</h1>
            <OrgStateBadge state={data.org.state} showActive />
            <OrgRoleChip role={data.org.awaitingGenesis ? null : admin ? 'admin' : 'member'} />
          </div>
        </div>
      </div>
      {headerCta ? <div className="orgs-header-actions">{headerCta}</div> : null}
    </header>

    {data.org.awaitingGenesis ? data.org.namedFirstAdmin !== false ? <GenesisCard org={data.org} /> : null : <>
      <OrgBanners data={data} />

      <section className="orgs-kpi-grid" aria-label={translate('orgs.orgPage')} data-testid="org-kpi-strip">
        <div className="orgs-kpi-card">
          <div className="orgs-kpi-head">
            <span>{translate('orgs.kpiDevices')}</span>
            <Monitor size={15} aria-hidden className="orgs-kpi-icon" />
          </div>
          <div className="orgs-kpi-value">{totalDevices}</div>
          <div className="orgs-kpi-sub">{totalDevices ? translate('orgs.kpiDevicesSub', { online: onlineDevices, total: totalDevices }) : translate('orgs.kpiDevicesNone')}</div>
        </div>
        <div className="orgs-kpi-card">
          <div className="orgs-kpi-head">
            <span>{translate('orgs.kpiMembers')}</span>
            <Users size={15} aria-hidden className="orgs-kpi-icon" />
          </div>
          <div className="orgs-kpi-value">{data.members.length}</div>
          <div className="orgs-kpi-sub">{translate('orgs.kpiMembersSub', { count: adminCount })}</div>
        </div>
        <div className="orgs-kpi-card">
          <div className="orgs-kpi-head">
            <span>{translate('orgs.kpiProjects')}</span>
            <FolderKanban size={15} aria-hidden className="orgs-kpi-icon" />
          </div>
          <div className="orgs-kpi-value">{openProjects}</div>
          <div className="orgs-kpi-sub">{translate('orgs.kpiProjectsSub', { count: liveChannels })}</div>
        </div>
        {admin ? (
          <div className="orgs-kpi-card">
            <div className="orgs-kpi-head">
              <span>{translate('orgs.kpiInvitations')}</span>
              <MailOpen size={15} aria-hidden className="orgs-kpi-icon" />
            </div>
            <div className="orgs-kpi-value">{pendingInvites}</div>
            <div className="orgs-kpi-sub">{invitesWaitingForMe ? translate('orgs.kpiInvitationsSub', { count: invitesWaitingForMe }) : translate('orgs.kpiInvitationsNone')}</div>
          </div>
        ) : null}
      </section>

      <div className="orgs-tabs" role="tablist" aria-label={translate('orgs.orgPage')}>
        {tabs.map((id) => (
          <button
            key={id}
            type="button"
            role="tab"
            id={`org-tab-${id}`}
            aria-selected={tab === id}
            aria-controls="org-tab-panel"
            tabIndex={tab === id ? 0 : -1}
            onClick={() => choose(id)}
            onKeyDown={(event) => {
              if (!['ArrowLeft', 'ArrowRight', 'Home', 'End'].includes(event.key)) return;
              event.preventDefault();
              const at = tabs.indexOf(tab);
              const next = event.key === 'Home' ? tabs[0]! : event.key === 'End' ? tabs.at(-1)! : tabs[(at + (event.key === 'ArrowRight' ? 1 : tabs.length - 1)) % tabs.length]!;
              choose(next);
              document.getElementById(`org-tab-${next}`)?.focus();
            }}
          >
            <span>{translate(label[id])}</span>
            {tabCount[id] !== undefined ? <span className="orgs-tab-count" aria-hidden="true">{tabCount[id]}</span> : null}
          </button>
        ))}
      </div>

      <div role="tabpanel" id="org-tab-panel" aria-labelledby={`org-tab-${tab}`}>
        {tab === 'devices' ? (
          <DevicesTab
            data={data}
            sandboxes={sandboxes.list}
            sandboxesError={sandboxes.error}
            reloadSandboxes={sandboxes.reload}
            initialFilter={rawRequested === 'sandboxes' ? 'sandboxes' : 'all'}
            addDeviceOpen={addDeviceOpen}
            setAddDeviceOpen={setAddDeviceOpen}
            createSandboxOpen={createSandboxOpen}
            setCreateSandboxOpen={setCreateSandboxOpen}
          />
        ) : tab === 'members' ? (
          <MembersTab data={data} inviteOpen={inviteOpen} setInviteOpen={setInviteOpen} />
        ) : tab === 'projects' ? (
          <ProjectsTab data={data} creating={createProjectOpen} setCreating={setCreateProjectOpen} />
        ) : tab === 'activity' ? (
          <ActivityTab data={data} />
        ) : (
          <SettingsTab data={data} sandboxes={sandboxes.list} />
        )}
      </div>
    </>}
  </div>;
}

/** One sandbox of the org, for its admins (the assignee's home for it is the device's page). */
function OrgSandbox({ orgId, sandboxId }: { orgId: string; sandboxId: string }) {
  useI18n();
  return <div className="orgs-detail" data-page="org-sandbox">
    <nav className="orgs-breadcrumb"><Link to={`/desktop/orgs/${encodeURIComponent(orgId)}`}><ArrowLeft size={14} aria-hidden />{translate('sandboxes.backToSandboxes')}</Link></nav>
    <SandboxHeading sandboxId={sandboxId} />
    <SandboxPanel key={sandboxId} sandboxId={sandboxId} context="org" />
  </div>;
}

function SandboxHeading({ sandboxId }: { sandboxId: string }) {
  const [name, setName] = useState<string | null>(null);
  useEffect(() => {
    let active = true;
    sandboxApi.get(sandboxId).then((r) => { if (active) setName(r.sandbox.name); }, () => {});
    return () => { active = false; };
  }, [sandboxId]);
  return <header className="orgs-header"><h1 title={name ?? ''}>{name ?? translate('sandboxes.sandbox')}</h1></header>;
}

function OrgsContent({ title = true }: { title?: boolean }) {
  useI18n();
  const { orgId, sandboxId } = useParams();
  const { data, error, reload } = useOrgList();
  if (orgId && sandboxId) return <OrgSandbox key={sandboxId} orgId={orgId} sandboxId={sandboxId} />;
  if (orgId) return <OrgDetail key={orgId} orgId={orgId} />;
  return <>
    <div className="orgs-index-header">
      <div>
        {title ? <h1 className="orgs-title">{translate('orgs.title')}</h1> : null}
        <p className="orgs-lead">{translate('orgs.lead')}</p>
      </div>
    </div>
    <OrgsIndex list={data} error={error} onRetry={reload} />
  </>;
}

function DesktopOrgsPage() {
  const deviceId = useDesktopSelector((index) => index.devices.find((device) => device.connected)?.id ?? index.devices[0]?.id ?? null);
  return <WorkspacesFrame deviceId={deviceId} sharedOnly={false}><div className="desktop-workspaces-content orgs-page" data-page="orgs"><OrgsContent /></div></WorkspacesFrame>;
}

export function OrgsPage() {
  useI18n();
  const desktop = useDesktopWorkspaceLayout();
  if (desktop) return <DesktopOrgsPage />;
  return <div className="product-page orgs-page" data-page="orgs">
    <ProductHeader title={translate('orgs.title')} />
    <OrgsContent title={false} />
  </div>;
}
