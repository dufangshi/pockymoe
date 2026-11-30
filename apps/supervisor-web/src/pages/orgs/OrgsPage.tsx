// Organizations: the account's orgs and invitations (`/desktop/orgs`), one
// org with its Projects, Members, Sandboxes and Activity tabs (`/desktop/orgs/:orgId?tab=`),
// and one of its sandboxes for admins (`/desktop/orgs/:orgId/sandboxes/:sandboxId`).
// Reached from the account menu, only by accounts in an org or invited to one
// (docs/orgs-and-projects.md#the-web, docs/ui-principles.md §1).
import { ErrorMark } from '@pockymoe/thread-ui';
import { translate, useI18n } from '@pockymoe/thread-ui/i18n';
import { ArrowLeft, ExternalLink } from 'lucide-react';
import { useEffect, useState, type ReactNode } from 'react';
import { Link, useNavigate, useParams, useSearchParams } from 'react-router-dom';
import { ProductHeader } from '../../components/ProductHeader';
import { useDesktopWorkspaceLayout, WorkspacesFrame } from '../../desktop/WorkspacesFrame';
import { useDesktopSelector } from '../../desktop/data';
import { resignPendingRevocations } from '../../lib/orgActions';
import { orgErrorText } from '../../lib/orgApi';
import { sandboxApi } from '../../lib/sandboxApi';
import { ActivityTab } from './ActivityTab';
import { MembersTab } from './MembersTab';
import { GenesisCard, OrgsIndex } from './OrgsIndex';
import { FORKS_DOC, OrgBanner, OrgRoleChip, OrgStateBadge } from './parts';
import { ProjectsTab } from './ProjectsTab';
import { SandboxesTab, useOrgSandboxes } from './SandboxesTab';
import { SandboxPanel } from '../../components/sandboxes/SandboxPanel';
import { useOrg, useOrgList, type OrgData } from './useOrgs';
import './orgs.css';

type OrgTab = 'projects' | 'members' | 'sandboxes' | 'activity';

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
  const requested = params.get('tab') as OrgTab | null;
  const admin = data?.trust.admin ?? false;
  const sandboxes = useOrgSandboxes(orgId, !!data && !data.org.awaitingGenesis);
  // Admins always see Sandboxes; a member only while one is assigned to them (design §6).
  const mine = !!sandboxes.list?.sandboxes.some((s) => !s.deletedAt && s.assignee?.userId === data?.me.userId);
  const tabs: OrgTab[] = [...(['projects', 'members'] as const), ...(admin || mine ? ['sandboxes' as const] : []), ...(admin ? ['activity' as const] : [])];
  const tab: OrgTab = requested && tabs.includes(requested) ? requested : 'projects';
  const choose = (next: OrgTab) => navigate(next === 'projects' ? `/desktop/orgs/${encodeURIComponent(orgId)}` : `/desktop/orgs/${encodeURIComponent(orgId)}?tab=${next}`);
  const back = <nav className="orgs-breadcrumb"><Link to="/desktop/orgs"><ArrowLeft size={14} aria-hidden />{translate('orgs.allOrgs')}</Link></nav>;
  if (!data) return <>{back}{error ? <p className="orgs-note">{translate('orgs.unavailable')}<ErrorMark message={error} onRetry={reload} /></p> : <div className="product-skeleton h-24 w-full" role="status" aria-busy="true" />}</>;
  const label = { projects: 'orgs.tabProjects', members: 'orgs.tabMembers', sandboxes: 'sandboxes.tab', activity: 'orgs.tabActivity' } as const;
  return <div className="orgs-detail" data-org={data.org.name}>
    {back}
    <header className="orgs-header">
      <h1 title={data.org.name}>{data.org.name}</h1>
      <OrgRoleChip role={data.org.awaitingGenesis ? null : admin ? 'admin' : 'member'} />
      <OrgStateBadge state={data.org.state} />
    </header>
    {data.org.awaitingGenesis ? data.org.namedFirstAdmin !== false ? <GenesisCard org={data.org} /> : null : <>
      <OrgBanners data={data} />
      <div className="orgs-tabs" role="tablist" aria-label={translate('orgs.orgPage')}>{tabs.map((id) => <button key={id} type="button" role="tab" id={`org-tab-${id}`} aria-selected={tab === id} aria-controls="org-tab-panel" tabIndex={tab === id ? 0 : -1}
        onClick={() => choose(id)} onKeyDown={(event) => {
          if (!['ArrowLeft', 'ArrowRight', 'Home', 'End'].includes(event.key)) return;
          event.preventDefault();
          const at = tabs.indexOf(tab);
          const next = event.key === 'Home' ? tabs[0]! : event.key === 'End' ? tabs.at(-1)! : tabs[(at + (event.key === 'ArrowRight' ? 1 : tabs.length - 1)) % tabs.length]!;
          choose(next); document.getElementById(`org-tab-${next}`)?.focus();
        }}>{translate(label[id])}</button>)}</div>
      <div role="tabpanel" id="org-tab-panel" aria-labelledby={`org-tab-${tab}`}>
        {tab === 'projects' ? <ProjectsTab data={data} /> : tab === 'members' ? <MembersTab data={data} />
          : tab === 'sandboxes' ? <SandboxesTab data={data} list={sandboxes.list} error={sandboxes.error} reload={sandboxes.reload} /> : <ActivityTab data={data} />}
      </div>
    </>}
  </div>;
}

/** One sandbox of the org, for its admins (the assignee's home for it is the device's page). */
function OrgSandbox({ orgId, sandboxId }: { orgId: string; sandboxId: string }) {
  useI18n();
  return <div className="orgs-detail" data-page="org-sandbox">
    <nav className="orgs-breadcrumb"><Link to={`/desktop/orgs/${encodeURIComponent(orgId)}?tab=sandboxes`}><ArrowLeft size={14} aria-hidden />{translate('sandboxes.backToSandboxes')}</Link></nav>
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
    {title ? <h1 className="orgs-title">{translate('orgs.title')}</h1> : null}
    <p className="orgs-lead">{translate('orgs.lead')}</p>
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
  return <div className="product-page !max-w-4xl orgs-page" data-page="orgs">
    <ProductHeader title={translate('orgs.title')} />
    <OrgsContent title={false} />
  </div>;
}
