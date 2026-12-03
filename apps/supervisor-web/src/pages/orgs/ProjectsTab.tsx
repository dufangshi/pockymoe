import { ErrorMark, Select, confirmAsync } from '@pockymoe/thread-ui';
import { translate, useI18n } from '@pockymoe/thread-ui/i18n';
import { ArrowRight, ArrowLeftRight, ChevronDown, ChevronRight, FolderKanban, Monitor, Pencil, Plus, Trash2, UserMinus, Users } from 'lucide-react';
import { useCallback, useEffect, useState, type FormEvent } from 'react';
import { Link, useNavigate } from 'react-router-dom';
import { FormDialog } from '../../components/FormDialog';
import { ManagedObjectMenu, type ManagedAction } from '../../components/managed/ManagedObjectMenu';
import { closeProject, createProject, renameProject, resignCertificate, revokeProjectMember, setProjectRole } from '../../lib/orgActions';
import { orgApi, orgErrorText, ORGS_CHANGED, type OrgProject, type ProjectMember } from '../../lib/orgApi';
import type { ProjectRole } from '../../lib/orgProtocol';
import { ChannelsSection } from './ChannelsSection';
import { ProjectRoleChoice, UserAvatar, projectRoleLabel } from './parts';
import type { OrgData } from './useOrgs';

function NameDialog({ title, initial, submitLabel, onSubmit, onClose }: { title: string; initial: string; submitLabel: string; onSubmit: (name: string) => Promise<unknown>; onClose: () => void }) {
  useI18n();
  const [name, setName] = useState(initial);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string>();
  const valid = name.trim().length > 0 && [...name.trim()].length <= 80;
  const submit = (event: FormEvent) => {
    event.preventDefault();
    if (!valid) return;
    setBusy(true); setError(undefined);
    void onSubmit(name).then(onClose).catch((e: unknown) => { setError(orgErrorText(e)); setBusy(false); });
  };
  return <FormDialog secondary className="sm:!max-w-md" title={title} onClose={onClose} busy={busy}>
    <form className="orgs-form" onSubmit={submit}>
      <div className="orgs-field">
        <label className="orgs-field-label" htmlFor="project-name-input">{translate('orgs.projectName')}</label>
        <input id="project-name-input" type="text" className="relay-input" autoFocus value={name} maxLength={80} onChange={(event) => setName(event.target.value)} />
      </div>
      <div className="form-dialog-actions">
        <button type="button" className="relay-button-secondary min-h-10 px-4 text-sm" data-dialog-cancel disabled={busy} onClick={onClose}>{translate('orgs.cancel')}</button>
        {error ? <ErrorMark message={error} /> : null}
        <button type="submit" className="relay-button-primary min-h-10 px-4 text-sm" disabled={!valid || busy || name.trim() === initial.trim()}>{submitLabel}</button>
      </div>
    </form>
  </FormDialog>;
}

function useProjectMembers(projectId: string, enabled: boolean) {
  const [members, setMembers] = useState<ProjectMember[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [revision, setRevision] = useState(0);
  const reload = useCallback(() => setRevision((r) => r + 1), []);
  useEffect(() => { window.addEventListener(ORGS_CHANGED, reload); return () => window.removeEventListener(ORGS_CHANGED, reload); }, [reload]);
  useEffect(() => {
    if (!enabled) return;
    let active = true;
    orgApi.projectMembers(projectId).then((next) => { if (active) { setMembers(next.members); setError(null); } })
      .catch((e: unknown) => { if (active) setError(orgErrorText(e)); });
    return () => { active = false; };
  }, [projectId, enabled, revision]);
  return { members, error, reload };
}

/** One member of a project: their role, and what an admin can fix about their certificate. */
function ProjectMemberRow({ data, project, row, admin, frozen }: { data: OrgData; project: OrgProject; row: ProjectMember; admin: boolean; frozen: boolean }) {
  useI18n();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string>();
  const orgId = data.org.id;
  const member = data.members.find((m) => m.userId === row.userId);
  const run = (work: () => Promise<unknown>) => { setBusy(true); setError(undefined); void work().catch((e: unknown) => setError(orgErrorText(e))).finally(() => setBusy(false)); };
  const left = Boolean(row.removedAt);
  const stale = admin && !left && row.signerCurrent === false;
  const remove = () => run(async () => {
    if (await confirmAsync({ title: translate('orgs.removeFromProjectTitle', { name: row.username, project: project.name }), description: translate('orgs.removeFromProjectBody', { name: row.username }), confirmLabel: translate('orgs.removeFromProject') }))
      await revokeProjectMember(orgId, project.id, row);
  });
  const items: ManagedAction[] = admin && !left ? [{ id: 'remove', label: translate('orgs.removeFromProjectMenu'), icon: <UserMinus size={15} />, tone: 'danger', onSelect: remove }] : [];
  return <li className="orgs-member-row" data-member={row.username} data-testid="project-member">
    <div className="orgs-member-main">
      <div className="orgs-member-identity">
        <UserAvatar name={row.username} size="sm" />
        <span className="orgs-member-name">
          <span>{row.username}</span>
          {row.userId === data.me.userId ? <span className="orgs-you">{translate('orgs.you')}</span> : null}
        </span>
      </div>
      <div className="orgs-member-meta">
        {admin && !left && member
          ? <ProjectRoleChoice value={row.role} disabled={busy || frozen} label={translate('orgs.roleIn', { name: row.username, project: project.name })} onChange={(role) => run(() => setProjectRole(orgId, project.id, member, role, row))} />
          : <span className="orgs-chip">{projectRoleLabel(row.role)}</span>}
        {error ? <ErrorMark message={error} /> : null}
        {items.length ? <ManagedObjectMenu name={row.username} items={items} className="orgs-menu" /> : null}
      </div>
    </div>
    {left ? <p className="orgs-member-note" data-tone="warn" data-state="revocationPending">{translate('orgs.revocationPending')}
      <button type="button" className="relay-button-secondary min-h-8 px-2.5 text-xs" disabled={busy} onClick={() => run(() => revokeProjectMember(orgId, project.id, row))}>{translate('orgs.revoke')}</button></p> : null}
    {stale ? <p className="orgs-member-note" data-tone="warn" data-state="signerNotCurrent">{translate('orgs.signerNotCurrent')}
      <button type="button" className="relay-button-secondary min-h-8 px-2.5 text-xs" disabled={busy || frozen} onClick={() => run(() => resignCertificate(orgId, project.id, row))}>{translate('orgs.signAgain')}</button>
      {frozen ? <ErrorMark kind="unavailable" message={translate('orgs.frozenNoGrants')} /> : null}</p> : null}
  </li>;
}

function AddProjectMember({ data, project, present, frozen }: { data: OrgData; project: OrgProject; present: Set<string>; frozen: boolean }) {
  useI18n();
  const candidates = data.members.filter((m) => !present.has(m.userId));
  const [userId, setUserId] = useState('');
  const [role, setRole] = useState<ProjectRole>('viewer');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string>();
  if (!candidates.length) return null;
  const member = candidates.find((m) => m.userId === userId);
  const add = () => {
    if (!member) return;
    setBusy(true); setError(undefined);
    void setProjectRole(data.org.id, project.id, member, role).then(() => setUserId('')).catch((e: unknown) => setError(orgErrorText(e))).finally(() => setBusy(false));
  };
  return <div className="orgs-add-member" data-testid="add-project-member">
    <Select aria-label={translate('orgs.addMemberWho', { project: project.name })} value={userId} placeholder={translate('orgs.chooseMember')} onValueChange={setUserId}
      options={candidates.map((m) => ({ value: m.userId, label: m.username }))} />
    <ProjectRoleChoice value={role} onChange={setRole} label={translate('orgs.newMemberRole')} />
    <button type="button" className="relay-button-primary min-h-9 px-3 text-xs" disabled={!member || busy || frozen} onClick={add}><Plus size={13} aria-hidden />{translate('orgs.addToProject')}</button>
    {frozen ? <ErrorMark kind="unavailable" message={translate('orgs.frozenNoGrants')} /> : error ? <ErrorMark message={error} /> : null}
  </div>;
}

function ProjectCard({ data, project, admin, frozen, expandedByDefault }: { data: OrgData; project: OrgProject; admin: boolean; frozen: boolean; expandedByDefault: boolean }) {
  useI18n();
  const navigate = useNavigate();
  const [open, setOpen] = useState(expandedByDefault);
  const [renaming, setRenaming] = useState(false);
  const [error, setError] = useState<string>();
  const visible = admin || Boolean(project.myRole);
  const href = `/desktop/projects/${encodeURIComponent(project.id)}`;
  const { members, error: loadError, reload } = useProjectMembers(project.id, open && visible);
  const close = async () => {
    if (!await confirmAsync({ title: translate('orgs.closeProjectTitle', { project: project.name }), description: translate('orgs.closeProjectBody'), confirmLabel: translate('orgs.closeProject') })) return;
    setError(undefined);
    await closeProject(data.org.id, project).catch((e: unknown) => setError(orgErrorText(e)));
  };
  const items: ManagedAction[] = admin && !project.closedAt ? [
    { id: 'open', label: translate('orgs.projects.openPage'), icon: <ArrowRight size={15} />, onSelect: () => navigate(href) },
    { id: 'rename', label: translate('orgs.renameMenu'), icon: <Pencil size={15} />, separator: true, onSelect: () => setRenaming(true) },
    { id: 'close', label: translate('orgs.closeProjectMenu'), icon: <Trash2 size={15} />, tone: 'danger', separator: true, onSelect: () => void close() },
  ] : [];
  const live = members?.filter((m) => !m.removedAt) ?? [];
  const channelCount = data.channels.filter((c) => c.status === 'live' && (c.projectA === project.id || c.projectB === project.id)).length;

  return <li className="orgs-project-card" data-project={project.name} data-testid="org-project">
    <div className="orgs-project-card-head">
      <span className="orgs-project-icon"><FolderKanban size={16} aria-hidden /></span>
      <div className="orgs-project-title-group">
        <Link to={href} className="orgs-project-link" title={project.name}>{project.name}</Link>
        <div className="orgs-project-sub">
          {project.myRole ? <span className="orgs-chip">{projectRoleLabel(project.myRole)}</span> : null}
          {project.memberCount !== undefined ? (
            <span className="orgs-org-stat"><Users size={12} aria-hidden />{translate('orgs.memberCount', { count: project.memberCount })}</span>
          ) : null}
          {project.deviceCount !== undefined ? (
            <span className="orgs-org-stat" data-stat="devices"><Monitor size={12} aria-hidden />{translate('orgs.deviceCount', { count: project.deviceCount })}</span>
          ) : null}
          {channelCount ? <span className="orgs-org-stat"><ArrowLeftRight size={12} aria-hidden />{translate('orgs.projects.channelCount', { count: channelCount })}</span> : null}
          {project.closedAt ? <span className="orgs-state" data-state="closed">{translate('orgs.projectClosed')}</span> : null}
        </div>
      </div>
      {error ? <ErrorMark message={error} /> : null}
      {items.length ? <ManagedObjectMenu name={project.name} items={items} className="orgs-menu" /> : null}
    </div>

    <div className="orgs-project-card-actions">
      <button type="button" className="orgs-disclosure-button" aria-expanded={open} onClick={() => setOpen((v) => !v)}>
        {open ? <ChevronDown size={14} aria-hidden /> : <ChevronRight size={14} aria-hidden />}
        {translate(open ? 'orgs.projects.hideMembers' : 'orgs.projects.manageMembers')}
      </button>
      <Link to={href} className="orgs-link text-xs">
        {translate('orgs.projects.openPage')}
        <ArrowRight size={12} aria-hidden />
      </Link>
    </div>

    {open ? <div className="orgs-project-body">
      {!visible ? <p className="orgs-note">{translate('orgs.projectMembersHidden')}</p>
        : !members ? loadError ? <p className="orgs-note">{translate('orgs.unavailable')}<ErrorMark message={loadError} onRetry={reload} /></p> : <div className="product-skeleton h-10 w-full" role="status" aria-busy="true" />
          : <>
            {members.length ? <div className="orgs-panel"><ul className="orgs-members">{members.map((row) => <ProjectMemberRow key={row.userId} data={data} project={project} row={row} admin={admin} frozen={frozen} />)}</ul></div> : <p className="orgs-note">{translate('orgs.projectEmpty')}</p>}
            {admin && !project.closedAt ? <AddProjectMember data={data} project={project} present={new Set(live.map((m) => m.userId))} frozen={frozen} /> : null}
          </>}
    </div> : null}

    {renaming ? <NameDialog title={translate('orgs.renameProjectTitle')} initial={project.name} submitLabel={translate('orgs.rename')} onSubmit={(name) => renameProject(project, name)} onClose={() => setRenaming(false)} /> : null}
  </li>;
}

export function ProjectsTab({
  data,
  creating,
  setCreating,
}: {
  data: OrgData;
  creating: boolean;
  setCreating: (open: boolean) => void;
}) {
  useI18n();
  const admin = data.trust.admin;
  const frozen = data.trust.forkedAt !== null;
  const writable = data.org.state === 'active' || data.org.state === 'frozen';
  const open = data.projects.filter((p) => !p.closedAt);
  const closed = data.projects.filter((p) => p.closedAt);

  return <div className="orgs-tab" data-testid="org-projects-tab">
    {open.length ? (
      <ul className="orgs-project-grid">
        {open.map((p) => <ProjectCard key={p.id} data={data} project={p} admin={admin && writable} frozen={frozen} expandedByDefault={false} />)}
      </ul>
    ) : (
      <div className="orgs-empty-card">
        <FolderKanban size={26} aria-hidden />
        <p>{translate(admin ? 'orgs.noProjectsAdmin' : 'orgs.noProjects')}</p>
        {admin && writable ? (
          <button type="button" className="relay-button-primary min-h-9 px-3 text-sm" onClick={() => setCreating(true)}>
            <Plus size={14} aria-hidden />{translate('orgs.newProject')}
          </button>
        ) : null}
      </div>
    )}

    {open.length || data.channels.length ? <ChannelsSection data={data} admin={admin && writable} frozen={frozen} /> : null}

    {closed.length ? (
      <section className="orgs-section">
        <h3 className="orgs-section-head">{translate('orgs.closedProjects')}</h3>
        <ul className="orgs-project-grid">
          {closed.map((p) => <ProjectCard key={p.id} data={data} project={p} admin={false} frozen={frozen} expandedByDefault={false} />)}
        </ul>
      </section>
    ) : null}

    {creating ? <NameDialog title={translate('orgs.newProjectTitle')} initial="" submitLabel={translate('orgs.create')} onSubmit={(name) => createProject(data.org.id, name)} onClose={() => setCreating(false)} /> : null}
  </div>;
}
