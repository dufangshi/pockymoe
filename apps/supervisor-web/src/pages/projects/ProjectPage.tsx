// One project (`/desktop/projects/:projectId`): its org, members (as the
// visibility rules allow), the devices attached to it with the reader's own
// access, and the admins' and owners' actions (docs/orgs-and-projects.md#the-web).
import { ErrorMark, confirmAsync } from '@pockymoe/thread-ui';
import { translate, useI18n } from '@pockymoe/thread-ui/i18n';
import { ArrowLeft, ArrowLeftRight, ArrowRight, FolderKanban, Hourglass, MoveLeft, MoveRight, Settings, Unplug } from 'lucide-react';
import { useCallback, useEffect, useState } from 'react';
import { Link, useParams } from 'react-router-dom';
import { DeviceStateMark } from '../../components/DeviceStateMark';
import { projectDeviceHref } from '../../components/DeviceSwitcher';
import { ManagedObjectMenu } from '../../components/managed/ManagedObjectMenu';
import { ProductHeader } from '../../components/ProductHeader';
import { accessText, scopeText } from '../../components/projects/format';
import { useProjectDevices, useProjectsChanged } from '../../components/projects/useProjects';
import { useDesktopWorkspaceLayout, WorkspacesFrame } from '../../desktop/WorkspacesFrame';
import { useDesktopSelector } from '../../desktop/data';
import { fetchRelaySession } from '../../lib/api';
import { devicePageHref } from '../../lib/devicesRoute';
import { loadOrgTrust, revokeAttachment } from '../../lib/orgActions';
import { orgApi, orgErrorText, type OrgChannel, type OrgProject, type OrgSummary, type ProjectMember } from '../../lib/orgApi';
import { errorCode, projectApi, projectErrorText, type StoredAttachment } from '../../lib/projectApi';
import { UserAvatar, projectRoleLabel } from '../orgs/parts';
import '../orgs/orgs.css';
import '../../components/projects/projects.css';

interface ProjectData {
  org: OrgSummary; project: OrgProject; admin: boolean; me: string;
  /** Null when the reader may not see them (an org member outside the project). */
  members: ProjectMember[] | null;
  attachments: StoredAttachment[] | null;
  /** Live channels linking this project to another, as the relay lists them for me. */
  channels: OrgChannel[];
}

/** Find the project among the reader's orgs: there is no project route outside its org. */
async function loadProject(projectId: string): Promise<ProjectData | null> {
  const [{ orgs }, session] = await Promise.all([orgApi.list(), fetchRelaySession()]);
  for (const org of orgs.filter((o) => !o.awaitingGenesis)) {
    const project = (await orgApi.projects(org.id)).projects.find((p) => p.id === projectId);
    if (!project) continue;
    const hidden = (e: unknown) => { if (errorCode(e) === 'project_member_required') return null; throw e; };
    const [{ trust }, members, attachments, channels] = await Promise.all([
      loadOrgTrust(org.id),
      orgApi.projectMembers(projectId).then((r) => r.members.filter((m) => !m.removedAt), hidden),
      projectApi.projectAttachments(projectId).then((r) => r.attachments, hidden),
      orgApi.channels(org.id).then((r) => r.channels.filter((c) => c.status === 'live' && (c.projectA === projectId || c.projectB === projectId)), () => [] as OrgChannel[]),
    ]);
    return { org, project, admin: trust.admin, me: session.user?.id ?? '', members, attachments, channels };
  }
  return null;
}

function useProject(projectId: string) {
  const [data, setData] = useState<ProjectData | null | undefined>(undefined);
  const [error, setError] = useState<string | null>(null);
  const [revision, setRevision] = useState(0);
  const reload = useCallback(() => setRevision((r) => r + 1), []);
  useProjectsChanged(reload);
  useEffect(() => {
    let active = true;
    loadProject(projectId).then((next) => { if (active) { setData(next); setError(null); } }).catch((e: unknown) => { if (active) setError(orgErrorText(e)); });
    return () => { active = false; };
  }, [projectId, revision]);
  return { data, error, reload };
}

function AttachedDevice({ data, attachment }: { data: ProjectData; attachment: StoredAttachment }) {
  useI18n();
  const { devices } = useProjectDevices();
  const [error, setError] = useState<string>();
  const mine = attachment.ownerUserId === data.me;
  const entry = devices?.find((d) => d.attachmentId === attachment.id && d.deviceId);
  const detach = async () => {
    if (!await confirmAsync({ title: translate('projects.adminDetachTitle', { device: attachment.deviceName ?? '', project: data.project.name }), description: translate('projects.adminDetachBody', { owner: attachment.ownerUsername ?? '' }), confirmLabel: translate('projects.detach') })) return;
    setError(undefined);
    await revokeAttachment(data.org.id, attachment.id).catch((e: unknown) => setError(projectErrorText(e)));
  };
  return <li className="projects-device-row" data-testid="project-device" data-device={attachment.deviceName}>
    <span className="projects-device-name"><DeviceStateMark showLabel={false} state={attachment.deviceConnected ? 'online' : 'offline'} /><span>{attachment.deviceName}</span></span>
    <span className="projects-via">{[mine ? translate('projects.yourDevice') : translate('projects.ownedBy', { owner: attachment.ownerUsername ?? '' }), scopeText(attachment), accessText(attachment.ceiling)].join(' · ')}</span>
    {!mine && entry ? <span className="projects-via" data-testid="project-device-access">{translate('projects.yourAccess', { access: accessText({ threadAccess: entry.threadAccess ?? 'read', workspaceAccess: entry.workspaceAccess ?? 'none', canCreateThreads: entry.canCreateThreads ?? false }) })}</span> : null}
    {error ? <ErrorMark message={error} /> : null}
    {mine ? <Link className="relay-button-secondary min-h-9 px-3 text-sm projects-open" to={devicePageHref(attachment.deviceId, 'access')}><Settings size={14} aria-hidden />{translate('projects.manageOnDevice')}</Link>
      : entry ? <Link className="relay-button-primary min-h-9 px-3 text-sm projects-open" to={projectDeviceHref({ id: entry.deviceId!, workspaceId: entry.scope === 'workspace' ? entry.workspaceId : null })}><ArrowRight size={14} aria-hidden />{translate('devices.manageOpen')}</Link> : null}
    {data.admin && !mine ? <ManagedObjectMenu name={attachment.deviceName ?? attachment.deviceId} className="orgs-menu" items={[{ id: 'detach', label: translate('projects.detachMenu'), icon: <Unplug size={15} />, tone: 'danger', onSelect: () => void detach() }]} /> : null}
  </li>;
}

/**
 * Which other projects this one's threads can write to, and in which direction.
 */
export function ProjectMessaging({ data }: { data: ProjectData }) {
  useI18n();
  const id = data.project.id;
  return <section className="orgs-settings-card" aria-labelledby="project-messaging" data-testid="project-messaging">
    <div className="orgs-settings-card-head">
      <h2 id="project-messaging">{translate('projects.messaging')}</h2>
      <p>{translate('projects.messagingLead', { project: data.project.name })}</p>
    </div>
    {data.channels.length ? <ul className="orgs-channels-grid">{data.channels.map((c) => {
      const mineA = c.projectA === id;
      const other = (mineA ? c.projectBName : c.projectAName) ?? (mineA ? c.projectB : c.projectA).slice(0, 8);
      const [Icon, text] = c.direction === 'both' ? [ArrowLeftRight, translate('projects.channelBoth', { project: other })]
        : mineA ? [MoveRight, translate('projects.channelSends', { project: other })] : [MoveLeft, translate('projects.channelReceives', { project: other })];
      return <li key={c.channelId} className="orgs-channel-card" data-testid="project-channel" data-direction={c.direction === 'both' ? 'both' : mineA ? 'sends' : 'receives'} data-project={other}>
        <div className="orgs-channel-main">
          <span className="orgs-channel-badge"><Icon size={14} aria-hidden /></span>
          <div className="orgs-channel-text">
            <span className="orgs-channel-title">{text}</span>
            {c.direction === 'aToB' ? <span className="orgs-muted">{translate('projects.channelNoReplies')}</span> : null}
          </div>
        </div>
      </li>;
    })}</ul> : <p className="orgs-note">{translate('projects.channelsNone', { project: data.project.name })}</p>}
    <p className="orgs-muted">{translate('projects.threadsHint')} <code>pockymoe project threads</code></p>
    {data.admin ? <p><Link className="orgs-link" to={`/desktop/orgs/${encodeURIComponent(data.org.id)}?tab=projects`}>{translate('projects.manageChannels', { org: data.org.name })}</Link></p> : null}
  </section>;
}

function ProjectDetail({ projectId }: { projectId: string }) {
  useI18n();
  const { data, error, reload } = useProject(projectId);
  const { devices } = useProjectDevices();
  const back = (org?: OrgSummary) => (
    <nav className="orgs-breadcrumb">
      <Link to={org ? `/desktop/orgs/${encodeURIComponent(org.id)}` : '/desktop/orgs'}>
        <ArrowLeft size={14} aria-hidden />{org ? org.name : translate('orgs.allOrgs')}
      </Link>
    </nav>
  );
  if (data === undefined) return <>{back()}{error ? <p className="orgs-note">{translate('orgs.unavailable')}<ErrorMark message={error} onRetry={reload} /></p> : <div className="product-skeleton h-28 w-full" role="status" aria-busy="true" />}</>;
  if (data === null) return <>{back()}<div className="orgs-empty-card" data-testid="project-missing">{translate('projects.projectMissing')}</div></>;
  const pending = (devices ?? []).filter((d) => d.via.projectId === projectId && d.approvalPending);
  const role = data.project.myRole;
  return <div className="orgs-detail projects-page" data-project={data.project.name} data-testid="project-page">
    {back(data.org)}
    <header className="orgs-header">
      <div className="orgs-header-identity">
        <span className="orgs-monogram"><FolderKanban size={20} aria-hidden /></span>
        <div className="orgs-header-text">
          <div className="orgs-header-title-row">
            <h1 title={data.project.name}>{data.project.name}</h1>
            {role ? <span className="orgs-chip">{projectRoleLabel(role)}</span> : null}
            {data.admin ? <span className="orgs-chip" data-role="admin">{translate('orgs.roleAdmin')}</span> : null}
            {data.project.closedAt ? <span className="orgs-state" data-state="closed">{translate('orgs.projectClosed')}</span> : null}
          </div>
          <p className="orgs-lead">{translate('projects.pageLead', { org: data.org.name })}</p>
        </div>
      </div>
    </header>

    <section className="orgs-settings-card" aria-labelledby="project-devices">
      <div className="orgs-settings-card-head">
        <h2 id="project-devices">{translate('projects.devices')}</h2>
      </div>
      {pending.map((d) => <p key={d.attachmentId} className="orgs-member-note" data-tone="warn" data-testid="project-device-pending"><Hourglass size={14} aria-hidden />{translate('projects.waitingForOwner')}</p>)}
      {data.attachments === null ? <p className="orgs-note">{translate('projects.devicesHidden')}</p>
        : data.attachments.length ? <ul className="projects-list">{data.attachments.map((a) => <AttachedDevice key={a.id} data={data} attachment={a} />)}</ul>
          : <p className="orgs-empty">{translate('projects.noDevices')}</p>}
      <p className="orgs-muted">{translate('projects.attachHint')}</p>
    </section>

    {data.project.closedAt ? null : <ProjectMessaging data={data} />}

    <section className="orgs-settings-card" aria-labelledby="project-members">
      <div className="orgs-settings-card-head">
        <h2 id="project-members">{translate('orgs.tabMembers')}</h2>
      </div>
      {data.members === null ? <p className="orgs-note">{translate('orgs.projectMembersHidden')}</p>
        : data.members.length ? <div className="orgs-panel"><ul className="orgs-members">{data.members.map((m) => <li key={m.userId} className="orgs-member-row" data-testid="project-page-member" data-member={m.username}>
          <div className="orgs-member-main">
            <div className="orgs-member-identity">
              <UserAvatar name={m.username} size="sm" />
              <span className="orgs-member-name"><span>{m.username}</span>{m.userId === data.me ? <span className="orgs-you">{translate('orgs.you')}</span> : null}</span>
            </div>
            <span className="orgs-chip">{projectRoleLabel(m.role)}</span>
          </div>
        </li>)}</ul></div> : <p className="orgs-note">{translate('orgs.projectEmpty')}</p>}
      {data.admin ? <p><Link className="orgs-link" to={`/desktop/orgs/${encodeURIComponent(data.org.id)}?tab=projects`}>{translate('projects.manageMembers', { org: data.org.name })}</Link></p> : null}
    </section>
  </div>;
}

function Content() {
  const { projectId = '' } = useParams();
  return <ProjectDetail key={projectId} projectId={projectId} />;
}

function DesktopProjectPage() {
  const deviceId = useDesktopSelector((index) => index.devices.find((device) => device.connected)?.id ?? index.devices[0]?.id ?? null);
  return <WorkspacesFrame deviceId={deviceId} sharedOnly={false}><div className="desktop-workspaces-content orgs-page" data-page="project"><Content /></div></WorkspacesFrame>;
}

export function ProjectPage() {
  useI18n();
  const desktop = useDesktopWorkspaceLayout();
  if (desktop) return <DesktopProjectPage />;
  return <div className="product-page orgs-page" data-page="project">
    <ProductHeader title={translate('projects.pageTitle')} />
    <Content />
  </div>;
}
