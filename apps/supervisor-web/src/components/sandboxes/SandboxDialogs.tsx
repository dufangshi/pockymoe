// The sandbox windows (design §6): New sandbox, Reassign / Hand off, and
// designating a provisioner. Each has a choose step and a review step that
// says plainly what signing means; only the last button signs.
import { ErrorMark, Select } from '@pockymoe/thread-ui';
import { translate, useI18n } from '@pockymoe/thread-ui/i18n';
import { Check, CircleAlert } from 'lucide-react';
import { useEffect, useMemo, useState, type FormEvent, type ReactNode } from 'react';
import { FormDialog } from '../FormDialog';
import { fetchRelayPortal } from '../../lib/api';
import type { EnvironmentConnectionDto } from '../../lib/environmentApi';
import { orgApi, type OrgMember, type OrgProject, type OrgSummary } from '../../lib/orgApi';
import type { Ceiling, SandboxPreset, SandboxPrivilegeProfile, SandboxRecord } from '../../lib/orgProtocol';
import {
  createSandbox, defaultSandboxImage, designateProvisioner, handOffTargets, provisionerCaps, provisionerVersion, reassignBase, sandboxSpec, signHandOffRecord, signReassign, submitRecord, validSandboxImage,
  type CreateStep, type HandOffTarget, type ReassignBase, type SandboxCaps,
} from '../../lib/sandboxActions';
import { sandboxApi, sandboxErrorText, type OrgProvisioner, type SandboxView } from '../../lib/sandboxApi';
import type { ReviewLine } from '../projects/attachReview';
import { baseReview, createReview, reassignReview } from './sandboxReview';
import { sizeLabel, useReverification } from './parts';
import type { SandboxData } from './SandboxPanel';
import { SANDBOX_PRESETS } from '../../lib/sandboxActions';
import '../projects/projects.css';
import '../../pages/orgs/orgs.css';

function Segmented<T extends string>({ label, value, options, onChange, disabled }: { label: string; value: T; options: { value: T; label: string }[]; onChange: (value: T) => void; disabled?: boolean }) {
  return <span className="product-segmented is-compact" role="radiogroup" aria-label={label}>
    {options.map((o) => <button key={o.value} type="button" role="radio" className="product-segment" aria-checked={value === o.value} disabled={disabled} onClick={() => onChange(o.value)}>{o.label}</button>)}
  </span>;
}

function Review({ lines, testId }: { lines: ReviewLine[]; testId: string }) {
  useI18n();
  return <>
    <h3 className="projects-review-title">{translate('projects.reviewTitle')}</h3>
    <ul className="projects-review" data-testid={testId}>{lines.map((line) => <li key={line.id} data-line={line.id} data-tone={line.tone}>{line.text}</li>)}</ul>
  </>;
}

function Actions({ children }: { children: ReactNode }) { return <div className="form-dialog-actions">{children}</div>; }
const cancelButton = (busy: boolean, onClick: () => void, label: string) =>
  <button type="button" className="relay-button-secondary min-h-10 px-4 text-sm" data-dialog-cancel disabled={busy} onClick={onClick}>{label}</button>;

/** A member an admin can name in a record: a key an admin confirmed, still their current one. */
export const memberConfirmed = (m: OrgMember) => !!m.accountKeyId && !!m.accountPublicKey && m.currentAccountKeyId === m.accountKeyId;

interface ProjectChoice { projectId: string; access: 'view' | 'work'; canCreateThreads: boolean; requireApproval: boolean }
const ceilingOf = (c: ProjectChoice): Ceiling => c.access === 'work'
  ? { threadAccess: 'control', workspaceAccess: 'write', canCreateThreads: c.canCreateThreads }
  : { threadAccess: 'read', workspaceAccess: 'read', canCreateThreads: false };

const STEPS: CreateStep[] = ['relay', 'sign', 'provisioner'];

/** New sandbox: name, assignee, size, projects, then the review; "Sign and create" signs revision 1. */
export function CreateSandboxDialog({ org, members, projects, provisioner, sandboxes, onClose }: {
  org: OrgSummary; members: OrgMember[]; projects: OrgProject[]; provisioner: OrgProvisioner; sandboxes: SandboxView[]; onClose: (changed: boolean) => void;
}) {
  useI18n();
  const [step, setStep] = useState<'choose' | 'review' | 'progress'>('choose');
  const [name, setName] = useState('');
  const [assigneeId, setAssigneeId] = useState('');
  const [preset, setPreset] = useState<SandboxPreset>('small');
  const [profile, setProfile] = useState<SandboxPrivilegeProfile>('standard');
  const [allowTun, setAllowTun] = useState(false);
  const [chosen, setChosen] = useState<ProjectChoice[]>([]);
  const newest = useMemo(() => [...sandboxes].filter((s) => s.record?.spec).sort((a, b) => (b.record!.issuedAt - a.record!.issuedAt))[0]?.record?.spec?.image ?? '', [sandboxes]);
  const [image, setImage] = useState(newest);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string>();
  const [progress, setProgress] = useState<CreateStep | 'done' | null>(null);
  const [result, setResult] = useState<{ sentToProvisioner: boolean } | null>(null);
  const { run, window: reverify } = useReverification();
  // A provisioner I own tells its connection's caps: the sizes are shown and signed within them.
  const [caps, setCaps] = useState<SandboxCaps | null>(null);
  useEffect(() => {
    let active = true;
    void provisionerCaps(provisioner).then((next) => { if (active) setCaps(next); });
    return () => { active = false; };
  }, [provisioner]);
  // Without an earlier sandbox to follow, a provisioner I own names the image of its runtime version.
  useEffect(() => {
    if (newest) return;
    let active = true;
    void provisionerVersion(provisioner).then((version) => { if (active && version) setImage((current) => current || defaultSandboxImage(version)); });
    return () => { active = false; };
  }, [newest, provisioner]);
  const open = projects.filter((p) => !p.closedAt);
  const member = members.find((m) => m.userId === assigneeId);
  const trimmed = name.trim();
  const nameTaken = sandboxes.some((s) => !s.deletedAt && s.name === trimmed);
  const ready = trimmed.length > 0 && [...trimmed].length <= 80 && !nameTaken && !!member && memberConfirmed(member) && validSandboxImage(image);
  const lines = useMemo(() => member ? createReview({
    name: trimmed, assignee: member.username, org: org.name, preset, profile, allowTun: profile === 'standard' && allowTun, caps, image: image.trim(), provisioner: provisioner.deviceName ?? provisioner.deviceId.slice(0, 8), connection: provisioner.connectionLabel,
    projects: chosen.map((c) => ({ name: open.find((p) => p.id === c.projectId)?.name ?? c.projectId, ceiling: ceilingOf(c), requireApproval: c.requireApproval })),
  }) : [], [member, trimmed, org.name, preset, profile, allowTun, caps, image, provisioner, chosen, open]);
  const toggle = (projectId: string, on: boolean) => setChosen((list) => on ? [...list, { projectId, access: 'view', canCreateThreads: false, requireApproval: false }] : list.filter((c) => c.projectId !== projectId));
  const update = (projectId: string, patch: Partial<ProjectChoice>) => setChosen((list) => list.map((c) => c.projectId === projectId ? { ...c, ...patch } : c));
  const sign = async () => {
    if (!member) return;
    setBusy(true); setError(undefined); setStep('progress'); setProgress('relay');
    try {
      const done = await run(() => createSandbox(org.id, { name: trimmed, member, preset, profile, allowTun: profile === 'standard' && allowTun, image, caps, projects: chosen.map((c) => ({ projectId: c.projectId, ceiling: ceilingOf(c), requireApproval: c.requireApproval })) }, provisioner, setProgress));
      setResult({ sentToProvisioner: done.sentToProvisioner }); setProgress('done');
    } catch (e) { setError(sandboxErrorText(e)); setStep('review'); setProgress(null); }
    finally { setBusy(false); }
  };
  const submit = (event: FormEvent) => { event.preventDefault(); if (ready) setStep('review'); };
  return <FormDialog secondary className="sm:!max-w-lg" title={translate('sandboxes.newTitle', { org: org.name })} busy={busy} onClose={() => onClose(!!result)}>
    {step === 'choose' ? <form className="orgs-form projects-form" data-testid="sandbox-create-choose" onSubmit={submit}>
      <label>{translate('sandboxes.name')}<input className="relay-input" autoFocus value={name} maxLength={80} onChange={(e) => setName(e.target.value)} aria-invalid={nameTaken || undefined} />
        {nameTaken ? <small className="sandbox-field-error">{translate('sandboxes.error.name_taken')}</small> : null}</label>
      <div className="projects-field"><span className="projects-label">{translate('sandboxes.assignee')}</span>
        <Select aria-label={translate('sandboxes.assignee')} value={assigneeId} placeholder={translate('sandboxes.chooseAssignee')} onValueChange={setAssigneeId}
          options={members.map((m) => ({ value: m.userId, label: memberConfirmed(m) ? m.username : translate('sandboxes.needsConfirmation', { name: m.username }), disabled: !memberConfirmed(m) }))} />
        <small className="orgs-muted">{translate('sandboxes.assigneeHint')}</small></div>
      <div className="projects-field"><span className="projects-label">{translate('sandboxes.size')}</span>
        <Segmented label={translate('sandboxes.size')} value={preset} onChange={setPreset} options={(['small', 'medium', 'large'] as const).map((p) => ({ value: p, label: translate(`sandboxes.preset.${p}`) }))} />
        <small className="orgs-muted">{sizeLabel(sandboxSpec(preset, '', caps))}{caps && (caps.cpuMillis < SANDBOX_PRESETS[preset].cpuMillis || caps.memoryBytes < SANDBOX_PRESETS[preset].memoryBytes) ? ` · ${translate('sandboxes.cappedByConnection')}` : ''}</small></div>
      <div className="projects-field"><span className="projects-label">{translate('sandboxes.profile')}</span>
        <Segmented label={translate('sandboxes.profile')} value={profile} onChange={(next) => { setProfile(next); if (next !== 'standard') setAllowTun(false); }}
          options={[{ value: 'standard', label: translate('sandboxes.profileStandard') }, { value: 'locked', label: translate('sandboxes.profileLocked') }]} />
        <small className="orgs-muted">{translate(profile === 'standard' ? 'sandboxes.profileStandardHint' : 'sandboxes.profileLockedHint')}</small>
        <label className="projects-check"><input type="checkbox" checked={profile === 'standard' && allowTun} disabled={profile !== 'standard'} onChange={(e) => setAllowTun(e.target.checked)} />
          <span>{translate('sandboxes.allowTun')}</span></label>
        <small className="orgs-muted">{translate('sandboxes.allowTunHint')}</small></div>
      <fieldset className="projects-field sandbox-projects"><legend className="projects-label">{translate('sandboxes.projects')}</legend>
        {open.length ? open.map((p) => {
          const c = chosen.find((x) => x.projectId === p.id);
          return <div key={p.id} className="sandbox-project-choice" data-project={p.name}>
            <label className="projects-check"><input type="checkbox" checked={!!c} onChange={(e) => toggle(p.id, e.target.checked)} /><span><b>{p.name}</b></span></label>
            {c ? <div className="sandbox-project-options">
              <Segmented label={translate('sandboxes.accessIn', { project: p.name })} value={c.access} onChange={(access) => update(p.id, { access, canCreateThreads: access === 'work' && c.canCreateThreads })}
                options={[{ value: 'view', label: translate('sandboxes.accessView') }, { value: 'work', label: translate('sandboxes.accessWork') }]} />
              <label className="projects-check"><input type="checkbox" checked={c.canCreateThreads} disabled={c.access !== 'work'} onChange={(e) => update(p.id, { canCreateThreads: e.target.checked })} />
                <span>{translate('sandboxes.canCreateThreads')}</span>{c.access !== 'work' ? <ErrorMark kind="unavailable" message={translate('sandboxes.canCreateNeedsWork')} /> : null}</label>
              <label className="projects-check"><input type="checkbox" checked={c.requireApproval} onChange={(e) => update(p.id, { requireApproval: e.target.checked })} />
                <span>{translate('sandboxes.requireApproval')}</span></label>
            </div> : null}
          </div>;
        }) : <p className="orgs-note">{translate('sandboxes.noOpenProjects')}</p>}
      </fieldset>
      <label>{translate('sandboxes.image')}<input className="relay-input" value={image} spellCheck={false} onChange={(e) => setImage(e.target.value)} placeholder={defaultSandboxImage('0.0.0')} aria-invalid={(!!image && !validSandboxImage(image)) || undefined} />
        <small className={image && !validSandboxImage(image) ? 'sandbox-field-error' : 'orgs-muted'}>{translate(image && !validSandboxImage(image) ? 'sandboxes.imageInvalid' : 'sandboxes.imageHint')}</small></label>
      <Actions>{cancelButton(busy, () => onClose(false), translate('orgs.cancel'))}
        <button type="submit" className="relay-button-primary min-h-10 px-4 text-sm" disabled={!ready}>{translate('projects.review')}</button></Actions>
    </form>
      : step === 'review' ? <div className="orgs-form projects-form" data-testid="sandbox-create-review">
        <Review lines={lines} testId="sandbox-review-lines" />
        <Actions>{cancelButton(busy, () => setStep('choose'), translate('projects.back'))}
          {error ? <ErrorMark message={error} /> : null}
          <button type="button" className="relay-button-primary min-h-10 px-4 text-sm" disabled={busy} onClick={() => void sign()}>{translate('sandboxes.signAndCreate')}</button></Actions>
      </div>
        : <div className="orgs-form" data-testid="sandbox-create-progress">
          <ol className="sandbox-progress">{STEPS.map((s) => {
            const at = progress === 'done' ? STEPS.length : STEPS.indexOf(progress as CreateStep);
            const index = STEPS.indexOf(s);
            const state = index < at ? 'done' : index === at ? 'active' : 'waiting';
            return <li key={s} data-state={state}>{state === 'done' ? <Check size={14} aria-hidden /> : <span className="sandbox-progress-dot" aria-hidden />}{translate(`sandboxes.progress.${s}`)}</li>;
          })}</ol>
          {result ? <p className="orgs-text" role="status">{result.sentToProvisioner
            ? translate('sandboxes.createdWaiting', { assignee: member?.username ?? '' })
            : <><CircleAlert size={14} aria-hidden className="sandbox-inline-icon" />{translate('sandboxes.createdProvisionerLater')}</>}</p> : null}
          <Actions><button type="button" className="relay-button-primary min-h-10 px-4 text-sm" disabled={busy} onClick={() => onClose(true)}>{translate('sandboxes.done')}</button></Actions>
        </div>}
    {reverify}
  </FormDialog>;
}

/**
 * Reassign (an admin, any member with a confirmed key) or hand off (the
 * assignee, a member whose key an admin certified). "Keep repositories" is
 * off by default and says what it keeps.
 */
export function ReassignDialog({ data, onClose }: { data: SandboxData; onClose: (changed: boolean) => void }) {
  useI18n();
  const { view, admin, provisioner } = data;
  const handOff = !admin;
  const [targets, setTargets] = useState<HandOffTarget[] | null>(handOff ? null : []);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [targetId, setTargetId] = useState('');
  const [keep, setKeep] = useState(false);
  const [step, setStep] = useState<'choose' | 'review'>('choose');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string>();
  const [done, setDone] = useState<string | null>(null);
  // Signed once: a retry (after a failure or a re-sign-in) sends the same record again.
  const [signedRecord, setSignedRecord] = useState<{ key: string; record: SandboxRecord } | null>(null);
  // What the admin's revision signs over, read from P or verified (`reassignBase`), shown in the review.
  const [base, setBase] = useState<ReassignBase | null>(null);
  const [baseError, setBaseError] = useState<string | null>(null);
  const [projectNames, setProjectNames] = useState<Record<string, string>>({});
  const { run, window: reverify } = useReverification();
  useEffect(() => {
    if (handOff || step !== 'review' || base) return;
    let active = true;
    setBaseError(null);
    reassignBase(view, provisioner).then((next) => { if (active) setBase(next); }, (e: unknown) => { if (active) setBaseError(sandboxErrorText(e)); });
    orgApi.projects(view.orgId).then((r) => { if (active) setProjectNames(Object.fromEntries(r.projects.map((p) => [p.id, p.name]))); }, () => {});
    return () => { active = false; };
  }, [handOff, step, base, view, provisioner]);
  useEffect(() => {
    if (!handOff) return;
    let active = true;
    handOffTargets(view.orgId).then((list) => { if (active) setTargets(list); }, (e: unknown) => { if (active) setLoadError(sandboxErrorText(e)); });
    return () => { active = false; };
  }, [handOff, view.orgId]);
  const options = handOff
    ? (targets ?? []).map((t) => ({ value: t.account.userId, label: t.account.label }))
    : data.members.filter((m) => m.userId !== view.assignee?.userId).map((m) => ({ value: m.userId, label: memberConfirmed(m) ? m.username : translate('sandboxes.needsConfirmation', { name: m.username }), disabled: !memberConfirmed(m) }));
  const targetName = options.find((o) => o.value === targetId)?.label ?? '';
  const lines = [...reassignReview({ name: view.name, from: view.assignee?.username ?? null, to: targetName, keepWorkspace: keep, handOff }),
    ...(base ? baseReview(base, projectNames) : [])];
  const choiceKey = `${targetId}|${keep}`;
  const sign = async () => {
    setBusy(true); setError(undefined);
    try {
      const target = targets?.find((t) => t.account.userId === targetId);
      let record = signedRecord?.key === choiceKey ? signedRecord.record : null;
      if (!record) {
        record = handOff ? await signHandOffRecord(view, target!, keep) : await signReassign(view, base!, data.members.find((m) => m.userId === targetId)!, keep);
        setSignedRecord({ key: choiceKey, record });
      }
      const signed = record;
      // Both need a recent sign-in on the relay: asked in place, then the same record again.
      const result = await run(() => submitRecord(view, signed, provisioner, handOff && target?.certificate ? [target.certificate] : []));
      setDone(result.sentToProvisioner ? translate('sandboxes.reassigned', { name: targetName }) : translate('sandboxes.reassignedProvisionerLater', { name: targetName }));
    } catch (e) { setError(sandboxErrorText(e)); }
    finally { setBusy(false); }
  };
  const title = translate(handOff ? 'sandboxes.handOffTitle' : 'sandboxes.reassignTitle', { name: view.name });
  return <FormDialog secondary className="sm:!max-w-lg" title={title} busy={busy} onClose={() => onClose(!!done)}>
    {done ? <div className="orgs-form" data-testid="sandbox-reassign-done"><p className="orgs-text" role="status">{done}</p>
      <Actions><button type="button" className="relay-button-primary min-h-10 px-4 text-sm" onClick={() => onClose(true)}>{translate('sandboxes.done')}</button></Actions></div>
      : step === 'choose' ? <form className="orgs-form projects-form" data-testid="sandbox-reassign-choose" onSubmit={(e) => { e.preventDefault(); if (targetId) setStep('review'); }}>
        {targets === null ? loadError ? <p className="orgs-note">{translate('sandboxes.unavailable')}<ErrorMark message={loadError} /></p> : <div className="product-skeleton h-10 w-full" role="status" aria-busy="true" />
          : <div className="projects-field"><span className="projects-label">{translate('sandboxes.newAssignee')}</span>
            <Select aria-label={translate('sandboxes.newAssignee')} value={targetId} placeholder={translate('sandboxes.chooseAssignee')} onValueChange={setTargetId} options={options} />
            {handOff ? <small className="orgs-muted">{translate('sandboxes.handOffHint')}</small> : null}</div>}
        {/* Both an admin's reassignment and a hand-off choose; starting fresh is the default (design §10.2). */}
        <fieldset className="orgs-choice" data-testid="sandbox-workspace-choice"><legend>{translate('sandboxes.repositories')}</legend>
          <label><input type="radio" name="sandbox-workspace" checked={!keep} onChange={() => setKeep(false)} /><span><b>{translate('sandboxes.startFresh')}</b><small>{translate('sandboxes.startFreshHint')}</small></span></label>
          <label><input type="radio" name="sandbox-workspace" checked={keep} onChange={() => setKeep(true)} data-testid="sandbox-keep-repositories" /><span><b>{translate('sandboxes.keepRepositories')}</b><small>{translate('sandboxes.keepRepositoriesWarning')}</small></span></label>
        </fieldset>
        <Actions>{cancelButton(busy, () => onClose(false), translate('orgs.cancel'))}
          <button type="submit" className="relay-button-primary min-h-10 px-4 text-sm" disabled={!targetId}>{translate('projects.review')}</button></Actions>
      </form>
        : <div className="orgs-form projects-form" data-testid="sandbox-reassign-review">
          {!handOff && !base ? baseError ? <p className="orgs-note">{translate('sandboxes.unavailable')}<ErrorMark message={baseError} /></p> : <div className="product-skeleton h-10 w-full" role="status" aria-busy="true" /> : null}
          <Review lines={lines} testId="sandbox-reassign-lines" />
          <Actions>{cancelButton(busy, () => setStep('choose'), translate('projects.back'))}
            {error ? <ErrorMark message={error} /> : null}
            <button type="button" className="relay-button-primary min-h-10 px-4 text-sm" disabled={busy || (!handOff && !base)} onClick={() => void sign()}>{translate(handOff ? 'sandboxes.signAndHandOff' : 'sandboxes.signAndReassign')}</button></Actions>
        </div>}
    {reverify}
  </FormDialog>;
}

/**
 * "Use for sandboxes…" on a Dokploy connection of the admin's own device: pick
 * the org (one the account administers), review, "Sign and designate".
 */
export function DesignateProvisionerDialog({ deviceId, deviceName: given, connection, orgs, onClose }: {
  deviceId: string; deviceName?: string; connection: EnvironmentConnectionDto; orgs: OrgSummary[]; onClose: (changed: boolean) => void;
}) {
  useI18n();
  // The device's own name from the account's device list, so the review names it.
  const [listed, setListed] = useState<string | null>(null);
  useEffect(() => {
    if (given) return;
    let active = true;
    Promise.resolve().then(() => fetchRelayPortal()).then((portal) => { if (active) setListed(portal?.devices?.find((d) => d.id === deviceId)?.name ?? null); }).catch(() => {});
    return () => { active = false; };
  }, [deviceId, given]);
  const deviceName = given ?? listed ?? translate('sandboxes.thisDevice');
  const [orgId, setOrgId] = useState(orgs[0]?.id ?? '');
  const [current, setCurrent] = useState<OrgProvisioner | null | undefined>(undefined);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string>();
  const org = orgs.find((o) => o.id === orgId);
  useEffect(() => {
    if (!orgId) return;
    let active = true;
    setCurrent(undefined);
    sandboxApi.list(orgId).then((r) => { if (active) setCurrent(r.provisioner); }, () => { if (active) setCurrent(null); });
    return () => { active = false; };
  }, [orgId]);
  const purposes = connection.purposes ?? ['environments'];
  const lines: ReviewLine[] = org ? [
    { id: 'who', text: translate('sandboxes.review.designateWho', { org: org.name, device: deviceName, connection: connection.name }) },
    { id: 'always', text: translate('sandboxes.review.designateAlwaysOn', { device: deviceName }) },
    ...(purposes.includes('sandboxes') ? [] : [{ id: 'purpose', text: translate('sandboxes.review.designatePurpose', { connection: connection.name }) }]),
    ...(current && current.deviceId !== deviceId ? [{ id: 'replace', text: translate('sandboxes.review.designateReplaces', { device: current.deviceName ?? current.deviceId.slice(0, 8) }), tone: 'warn' as const }] : []),
    { id: 'authority', text: translate('sandboxes.localAuthority'), tone: 'warn' },
  ] : [];
  const sign = async () => {
    if (!org) return;
    setBusy(true); setError(undefined);
    try { await designateProvisioner(org.id, deviceId, connection); onClose(true); }
    catch (e) { setError(sandboxErrorText(e)); setBusy(false); }
  };
  const already = current?.deviceId === deviceId;
  return <FormDialog secondary className="sm:!max-w-lg" title={translate('sandboxes.designateTitle', { connection: connection.name })} busy={busy} onClose={() => onClose(false)}>
    <div className="orgs-form projects-form" data-testid="sandbox-designate">
      {orgs.length > 1 ? <div className="projects-field"><span className="projects-label">{translate('sandboxes.organization')}</span>
        <Select aria-label={translate('sandboxes.organization')} value={orgId} onValueChange={setOrgId} options={orgs.map((o) => ({ value: o.id, label: o.name }))} /></div> : null}
      {already ? <p className="orgs-note">{translate('sandboxes.alreadyProvisioner', { org: org?.name ?? '' })}</p> : <Review lines={lines} testId="sandbox-designate-lines" />}
      <Actions>{cancelButton(busy, () => onClose(false), translate('orgs.cancel'))}
        {error ? <ErrorMark message={error} /> : null}
        <button type="button" className="relay-button-primary min-h-10 px-4 text-sm" disabled={busy || !org || already || current === undefined} onClick={() => void sign()}>{busy ? translate('orgs.signing') : translate('sandboxes.signAndDesignate')}</button></Actions>
    </div>
  </FormDialog>;
}

/** The orgs this account administers (the relay's word; signing checks the verified chain). */
export function useAdminOrgs(enabled: boolean) {
  const [orgs, setOrgs] = useState<OrgSummary[]>([]);
  useEffect(() => {
    if (!enabled) return;
    let active = true;
    Promise.resolve().then(() => orgApi.list()).then((r) => { if (active) setOrgs((r?.orgs ?? []).filter((o) => o.role === 'admin' && !o.awaitingGenesis && o.state === 'active')); }).catch(() => {});
    return () => { active = false; };
  }, [enabled]);
  return orgs;
}
