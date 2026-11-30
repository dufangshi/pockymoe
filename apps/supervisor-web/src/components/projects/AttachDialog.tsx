// "Add to project…": the owner picks a project of an org they belong to, the
// scope and the ceiling, reviews what that means, and signs (docs/orgs-and-projects.md#the-web).
import { ErrorMark, Select } from '@pockymoe/thread-ui';
import { translate, useI18n } from '@pockymoe/thread-ui/i18n';
import type { WorkspaceDto } from '@pockymoe/shared';
import { CircleAlert, ShieldAlert } from 'lucide-react';
import { useEffect, useMemo, useState, type FormEvent, type ReactNode } from 'react';
import { Link } from 'react-router-dom';
import { FormDialog } from '../FormDialog';
import { deviceRequest } from '../../lib/api';
import { deviceSettingsHref } from '../../lib/devicesRoute';
import { loadOrgTrust } from '../../lib/orgActions';
import { orgApi, type OrgProject, type OrgSummary } from '../../lib/orgApi';
import type { Ceiling } from '../../lib/orgProtocol';
import { attachDevice, changeAttachment, changeWidens, normalCeiling, signableChain } from '../../lib/projectActions';
import { errorCode, projectApi, projectErrorText, type DeviceAttachments, type StoredAttachment } from '../../lib/projectApi';
import { isProtectedSharingDevice } from '../../lib/sharedDeviceTrust';
import { attachReview, type ReviewLine } from './attachReview';
import '../../pages/orgs/orgs.css';
import './projects.css';

export interface AttachDevice { id: string; name: string; connected: boolean }
interface Candidate { org: OrgSummary; project: OrgProject }

const DAY = 86_400_000;
type Expiry = 'none' | 'keep' | '1d' | '7d' | '30d' | '90d';
const EXPIRY_DAYS: Partial<Record<Expiry, number>> = { '1d': 1, '7d': 7, '30d': 30, '90d': 90 };

/** What the dialog needs to offer choices: the projects I am in, the device's projects state and its workspaces. */
function useAttachOptions(device: AttachDevice) {
  const [data, setData] = useState<{ candidates: Candidate[]; device: DeviceAttachments | null; workspaces: WorkspaceDto[] } | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [revision, setRevision] = useState(0);
  useEffect(() => {
    let active = true;
    void (async () => {
      const { orgs } = await orgApi.list();
      const usable = orgs.filter((o) => !o.awaitingGenesis && o.state !== 'closed' && o.state !== 'disabled');
      const lists = await Promise.all(usable.map(async (org) => ({ org, projects: (await orgApi.projects(org.id)).projects.filter((p) => !p.closedAt) })));
      const [deviceState, workspaces] = await Promise.all([
        projectApi.deviceAttachments(device.id).catch(() => null),
        device.connected ? deviceRequest<WorkspaceDto[]>(device.id, 'api/workspaces').catch(() => []) : Promise.resolve([]),
      ]);
      return { candidates: lists.flatMap(({ org, projects }) => projects.map((project) => ({ org, project }))), device: deviceState, workspaces };
    })().then((next) => { if (active) { setData(next); setError(null); } }).catch((e: unknown) => { if (active) setError(projectErrorText(e)); });
    return () => { active = false; };
  }, [device.id, device.connected, revision]);
  return { data, error, retry: () => setRevision((r) => r + 1) };
}

function Segmented<T extends string>({ label, value, options, onChange, disabled }: { label: string; value: T; options: { value: T; label: string }[]; onChange: (value: T) => void; disabled?: boolean }) {
  return <span className="product-segmented is-compact" role="radiogroup" aria-label={label}>
    {options.map((o) => <button key={o.value} type="button" role="radio" className="product-segment" aria-checked={value === o.value} disabled={disabled} onClick={() => onChange(o.value)}>{o.label}</button>)}
  </span>;
}

/** A condition that decides whether the dialog can be used at all: one visible line, not a mark (ui-principles §11). */
function Notice({ tone, children, testId }: { tone: 'warn' | 'danger'; children: ReactNode; testId?: string }) {
  const Icon = tone === 'danger' ? ShieldAlert : CircleAlert;
  return <p className="projects-notice" data-tone={tone} role="note" data-testid={testId}><Icon size={14} aria-hidden />{children}</p>;
}

/**
 * Attach the device to a project, or (with `change`) change an attachment's
 * access. Two steps: the choices, then a review that says plainly what the
 * org's admins can then do. Only "Sign and attach" signs.
 */
export function AttachDialog({ device, change, onClose }: { device: AttachDevice; change?: StoredAttachment; onClose: (changed: boolean) => void }) {
  useI18n();
  const { data, error: loadError, retry } = useAttachOptions(device);
  const [step, setStep] = useState<'choose' | 'review'>('choose');
  const [projectKey, setProjectKey] = useState(change ? `${change.orgId}/${change.projectId}` : '');
  const [scope, setScope] = useState<'device' | 'workspace'>(change?.scope ?? 'device');
  const [workspaces, setWorkspaces] = useState<string[]>(change?.workspaceId ? [change.workspaceId] : []);
  const [ceiling, setCeiling] = useState<Ceiling>(change?.ceiling ?? { threadAccess: 'read', workspaceAccess: 'read', canCreateThreads: false });
  const [requireApproval, setRequireApproval] = useState(change?.requireApproval ?? false);
  const [expiry, setExpiry] = useState<Expiry>(change?.expiresAt ? 'keep' : 'none');
  const [review, setReview] = useState<{ lines: ReviewLine[]; blocked: string | null } | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string>();

  const candidate = data?.candidates.find((c) => `${c.org.id}/${c.project.id}` === projectKey);
  const orgName = candidate?.org.name ?? change?.orgName ?? '';
  const projectName = candidate?.project.name ?? change?.projectName ?? '';
  const otherOrg = data?.device?.orgId && data.device.orgId !== (change?.orgId ?? candidate?.org.id) ? data.device.orgId : null;
  const supported = data?.device ? data.device.projectsSupported : true;
  const liveHere = (projectId: string) => (data?.device?.attachments ?? []).some((a) => a.projectId === projectId && a.status === 'live' && a.scope === 'device' && a.id !== change?.id);
  const workspaceLabel = (id: string) => data?.workspaces.find((w) => w.id === id)?.label ?? (change?.workspaceId === id ? change.workspaceLabel ?? id : id);
  const expiresAt = expiry === 'none' ? null : expiry === 'keep' ? change?.expiresAt ?? null : Date.now() + EXPIRY_DAYS[expiry]! * DAY;
  const chosenWorkspaces = scope === 'workspace' ? workspaces : [];
  const ready = Boolean(candidate || change) && supported && !otherOrg && (scope === 'device' || chosenWorkspaces.length > 0) && !(candidate && !change && liveHere(candidate.project.id) && scope === 'device');

  const options = useMemo(() => (data?.candidates ?? []).map(({ org, project }) => {
    const reason = org.state === 'frozen' ? translate('projects.error.org_fork')
      : data?.device?.orgId && data.device.orgId !== org.id ? translate('projects.error.device_in_other_org') : null;
    return { value: `${org.id}/${project.id}`, label: project.name, group: org.name, disabled: Boolean(reason) };
  }), [data]);

  const toReview = async (event: FormEvent) => {
    event.preventDefault();
    if (!ready) return;
    setBusy(true); setError(undefined);
    const orgId = change?.orgId ?? candidate!.org.id, projectId = change?.projectId ?? candidate!.project.id;
    try {
      const [{ trust }, members, bound] = await Promise.all([
        loadOrgTrust(orgId),
        orgApi.projectMembers(projectId).then((r) => r.members.filter((m) => !m.removedAt).length).catch(() => null),
        isProtectedSharingDevice(device.id).catch(() => false),
      ]);
      let blocked: string | null = null;
      try { signableChain(trust); } catch (e) { blocked = projectErrorText(e); }
      // A protected device has to take the record now; offline, nothing would be signed for it.
      if (!blocked && bound && !device.connected) blocked = translate('projects.error.device_offline');
      const next = { orgId, projectId, scope, workspaceId: scope === 'workspace' ? chosenWorkspaces[0] ?? null : null, ceiling: normalCeiling(ceiling) };
      setReview({
        blocked,
        lines: attachReview({
          device: device.name, org: orgName, project: projectName, memberCount: members,
          admins: trust.chain?.head.admins.map((a) => a.label) ?? [], scope, workspaces: chosenWorkspaces.map(workspaceLabel),
          ceiling: normalCeiling(ceiling), requireApproval, expiresAt, bound,
          change: change ? { widens: changeWidens(change, next), approvalsBefore: change.requireApproval } : undefined,
        }),
      });
      setStep('review');
    } catch (e) { setError(projectErrorText(e)); }
    finally { setBusy(false); }
  };

  const sign = async () => {
    setBusy(true); setError(undefined);
    try {
      if (change) {
        const id = chosenWorkspaces[0];
        await changeAttachment(change, { scope, workspace: scope === 'workspace' && id ? { id, label: workspaceLabel(id) } : null, ceiling, requireApproval, expiresAt });
      } else {
        await attachDevice(device.id, { orgId: candidate!.org.id, projectId: candidate!.project.id, scope, workspaces: chosenWorkspaces.map((id) => ({ id, label: workspaceLabel(id) })), ceiling, requireApproval, expiresAt });
      }
      onClose(true);
    } catch (e) {
      const refused = (e as { deviceRefused?: boolean }).deviceRefused;
      setError(refused ? translate('projects.error.deviceRefusedRolledBack', { reason: projectErrorText(e) }) : projectErrorText(e));
      setBusy(false);
      if (errorCode(e) === 'device_update_required' || errorCode(e) === 'device_in_other_org') { setStep('choose'); retry(); }
    }
  };

  const title = change ? translate('projects.changeTitle', { project: projectName, device: device.name }) : translate('projects.attachTitle', { device: device.name });
  const cancel = <button type="button" className="relay-button-secondary min-h-10 px-4 text-sm" data-dialog-cancel disabled={busy} onClick={() => step === 'review' ? setStep('choose') : onClose(false)}>{translate(step === 'review' ? 'projects.back' : 'orgs.cancel')}</button>;
  return <FormDialog secondary className="sm:!max-w-lg" title={title} busy={busy} onClose={() => onClose(false)}>
    {!data ? loadError ? <p className="orgs-note">{translate('orgs.unavailable')}<ErrorMark message={loadError} onRetry={retry} /></p> : <div className="product-skeleton h-40 w-full" role="status" aria-busy="true" />
      : step === 'choose' ? <form className="orgs-form projects-form" data-testid="attach-choose" onSubmit={(e) => void toReview(e)}>
        {!supported ? <Notice tone="warn" testId="attach-update-required">{translate('projects.error.device_update_required')} <Link className="orgs-link" to={deviceSettingsHref(device.id, 'device')}>{translate('projects.openDeviceSettings')}</Link></Notice> : null}
        {otherOrg ? <Notice tone="warn" testId="attach-other-org">{translate('projects.error.device_in_other_org')}</Notice> : null}
        {!change && !data.candidates.length ? <p className="orgs-note">{translate('projects.noProjects')} <Link className="orgs-link" to="/desktop/orgs">{translate('orgs.title')}</Link></p> : null}
        {change ? <div className="projects-field"><span className="projects-label">{translate('projects.project')}</span><span>{projectName} · {orgName}</span></div>
          : <div className="projects-field"><span className="projects-label">{translate('projects.project')}</span>
            <Select aria-label={translate('projects.project')} value={projectKey} placeholder={translate('projects.chooseProject')} onValueChange={setProjectKey} options={options} /></div>}
        <div className="projects-field"><span className="projects-label" id="attach-scope">{translate('projects.scope')}</span>
          <Segmented label={translate('projects.scope')} value={scope} onChange={setScope} options={[{ value: 'device', label: translate('projects.scopeDevice') }, { value: 'workspace', label: translate(change ? 'projects.scopeWorkspace' : 'projects.scopeWorkspaces') }]} />
          {scope === 'workspace' ? data.workspaces.length || change?.workspaceId ? <fieldset className="projects-workspaces" aria-labelledby="attach-scope">
            {(data.workspaces.length ? data.workspaces : [{ id: change!.workspaceId!, label: change!.workspaceLabel ?? change!.workspaceId! } as WorkspaceDto]).map((w) => <label key={w.id}>
              <input type={change ? 'radio' : 'checkbox'} name="attach-workspace" checked={workspaces.includes(w.id)} onChange={(e) => setWorkspaces((list) => change ? [w.id] : e.target.checked ? [...list, w.id] : list.filter((id) => id !== w.id))} />
              <span>{w.label}</span></label>)}
            {!change ? <small className="orgs-muted">{translate('projects.workspacesHint')}</small> : null}
          </fieldset> : <p className="orgs-note">{translate(device.connected ? 'projects.noWorkspaces' : 'projects.workspacesOffline')}</p> : null}
        </div>
        <div className="projects-field"><span className="projects-label">{translate('projects.ceiling')}</span>
          <div className="projects-ceiling">
            <span className="projects-sublabel">{translate('projects.threadAccess')}</span>
            <Segmented label={translate('projects.threadAccess')} value={ceiling.threadAccess} onChange={(threadAccess) => setCeiling((c) => ({ ...c, threadAccess, canCreateThreads: threadAccess === 'control' && c.canCreateThreads }))}
              options={[{ value: 'read', label: translate('projects.threadRead') }, { value: 'control', label: translate('projects.threadControl') }]} />
            <span className="projects-sublabel">{translate('projects.workspaceAccess')}</span>
            <Segmented label={translate('projects.workspaceAccess')} value={ceiling.workspaceAccess} onChange={(workspaceAccess) => setCeiling((c) => ({ ...c, workspaceAccess }))}
              options={[{ value: 'none', label: translate('projects.filesNone') }, { value: 'read', label: translate('projects.filesRead') }, { value: 'write', label: translate('projects.filesWrite') }]} />
          </div>
          <label className="projects-check"><input type="checkbox" checked={ceiling.canCreateThreads && ceiling.threadAccess === 'control'} disabled={ceiling.threadAccess !== 'control'} onChange={(e) => setCeiling((c) => ({ ...c, canCreateThreads: e.target.checked }))} />
            <span>{translate('projects.canCreateThreads')}</span>{ceiling.threadAccess !== 'control' ? <ErrorMark kind="unavailable" message={translate('projects.canCreateNeedsControl')} /> : null}</label>
        </div>
        <label className="projects-check"><input type="checkbox" checked={requireApproval} onChange={(e) => setRequireApproval(e.target.checked)} />
          <span><b>{translate('projects.requireApproval')}</b><small>{translate('projects.requireApprovalHint')}</small></span></label>
        <div className="projects-field"><span className="projects-label">{translate('projects.expiry')}</span>
          <Select aria-label={translate('projects.expiry')} value={expiry} onValueChange={(v) => setExpiry(v as Expiry)} options={[
            ...(change?.expiresAt ? [{ value: 'keep', label: translate('projects.expiryKeep', { date: new Date(change.expiresAt).toLocaleDateString() }) }] : []),
            { value: 'none', label: translate('projects.expiryNone') }, { value: '1d', label: translate('projects.expiryDays', { count: 1 }) },
            { value: '7d', label: translate('projects.expiryDays', { count: 7 }) }, { value: '30d', label: translate('projects.expiryDays', { count: 30 }) }, { value: '90d', label: translate('projects.expiryDays', { count: 90 }) },
          ]} /></div>
        <div className="form-dialog-actions">
          {cancel}
          {error ? <ErrorMark message={error} /> : null}
          <button type="submit" className="relay-button-primary min-h-10 px-4 text-sm" disabled={!ready || busy}>{translate('projects.review')}</button>
        </div>
      </form>
        : <div className="orgs-form projects-form" data-testid="attach-review">
          <h3 className="projects-review-title">{translate('projects.reviewTitle')}</h3>
          {review?.blocked ? <Notice tone="danger" testId="attach-blocked">{review.blocked}</Notice> : null}
          <ul className="projects-review">{review?.lines.map((line) => <li key={line.id} data-line={line.id} data-tone={line.tone}>{line.text}</li>)}</ul>
          <div className="form-dialog-actions">
            {cancel}
            {error ? <ErrorMark message={error} /> : null}
            <button type="button" className="relay-button-primary min-h-10 px-4 text-sm" disabled={busy || Boolean(review?.blocked)} onClick={() => void sign()}>{busy ? translate('orgs.signing') : translate(change ? 'projects.signAndSave' : 'projects.signAndAttach')}</button>
          </div>
        </div>}
  </FormDialog>;
}
