// The device page's Access tab, above the shares: the device's attachments to
// projects with their members, approvals, changes, detaching, what the device
// itself holds, and fork resolution (docs/orgs-and-projects.md#the-web).
import { ErrorMark, confirmAsync } from '@pockymoe/thread-ui';
import { getLocale, translate, useI18n } from '@pockymoe/thread-ui/i18n';
import { ExternalLink, FolderKanban, Plus, SlidersHorizontal, Trash2, Unplug } from 'lucide-react';
import { useCallback, useEffect, useState } from 'react';
import { Link, useNavigate } from 'react-router-dom';
import { ManagedObjectMenu, type ManagedAction } from '../managed/ManagedObjectMenu';
import { loadOrgTrust } from '../../lib/orgActions';
import { orgApi } from '../../lib/orgApi';
import type { Roster, VerifiedChain } from '../../lib/orgProtocol';
import { approvable, approveMembers, detachAttachment, forkBranches, reinstall, removeFromDevice, resolveFork, signableChain, type ForkBranch } from '../../lib/projectActions';
import { projectApi, projectErrorText, type AttachmentMember, type DeviceAttachments, type DeviceProjectsView, type StoredAttachment } from '../../lib/projectApi';
import { isProtectedSharingDevice } from '../../lib/sharedDeviceTrust';
import { FORKS_DOC } from '../../pages/orgs/parts';
import { AttachDialog, type AttachDevice } from './AttachDialog';
import { accessText, scopeText } from './format';
import { useInOrg, useProjectsChanged } from './useProjects';
import '../../pages/orgs/orgs.css';
import './projects.css';

interface PanelData {
  relay: DeviceAttachments;
  /** What the device itself holds (bound and online); null when it cannot be read. */
  device: DeviceProjectsView | null;
  bound: boolean;
  /** Members whose exact certificate verifies here, per attachment. */
  approvable: Record<string, Set<string>>;
  chains: Record<string, VerifiedChain | null>;
}

function usePanel(device: AttachDevice) {
  const [data, setData] = useState<PanelData | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [revision, setRevision] = useState(0);
  const reload = useCallback(() => setRevision((r) => r + 1), []);
  useProjectsChanged(reload);
  useEffect(() => {
    let active = true;
    void (async () => {
      const relay = await projectApi.deviceAttachments(device.id);
      const bound = await isProtectedSharingDevice(device.id).catch(() => false);
      const deviceView = bound && device.connected && relay.attachments.length ? await projectApi.deviceView(device.id).catch(() => null) : null;
      const chains: PanelData['chains'] = {};
      const ok: PanelData['approvable'] = {};
      for (const orgId of new Set(relay.attachments.filter((a) => a.status === 'live').map((a) => a.orgId))) {
        try { chains[orgId] = signableChain((await loadOrgTrust(orgId)).trust, true); } catch { chains[orgId] = null; }
      }
      for (const a of relay.attachments) {
        const chain = chains[a.orgId];
        // A sandbox also asks approval for access above read: compute it for those too.
        if (chain && needsApproval(a, true) && a.members) ok[a.id] = new Set((await approvable(chain, a, a.members)).map((m) => m.userId));
      }
      return { relay, device: deviceView, bound, approvable: ok, chains };
    })().then((next) => { if (active) { setData(next); setError(null); } }).catch((e: unknown) => { if (active) setError(projectErrorText(e)); });
    return () => { active = false; };
  }, [device.id, device.connected, revision]);
  return { data, error, reload };
}

/** How the device's own copy compares with the relay's record. */
function deviceState(data: PanelData, a: StoredAttachment): 'same' | 'missing' | 'different' | 'leftover' | 'unknown' {
  if (!data.bound || !data.device) return 'unknown';
  const held = data.device.attachments.find((d) => d.attachment.attachmentId === a.id);
  const relayLive = a.status === 'live';
  if (!relayLive) return held && held.status === 'live' ? 'leftover' : 'same';
  if (!held) return 'missing';
  return held.attachment.signature === a.record?.signature ? 'same' : 'different';
}

function MemberRow({ member, stored: _stored, approval, owner, canApprove, onApprove, busy }: { member: AttachmentMember; stored: StoredAttachment; approval: boolean; owner: boolean; canApprove: boolean; onApprove: () => void; busy: boolean }) {
  useI18n();
  const state = owner ? 'owner' : member.live ? 'live' : !member.signerCurrent ? 'signer' : approval && !member.approved ? 'pending' : 'none';
  return <li className="orgs-member-row" data-testid="attachment-member" data-member={member.username} data-state={state}>
    <div className="orgs-member-main">
      <span className="orgs-member-name">{member.username}</span>
      <span className="orgs-chip">{translate(member.role === 'contributor' ? 'orgs.contributor' : 'orgs.viewer')}</span>
      <span className="orgs-muted">{accessText(member)}</span>
      <span className="projects-member-state" data-state={state}>{translate(`projects.memberState.${state}`)}</span>
      {state === 'pending' ? <>
        <button type="button" className="relay-button-primary min-h-9 px-3 text-xs" disabled={busy || !canApprove} onClick={onApprove}>{translate('projects.approve')}</button>
        {!canApprove ? <ErrorMark kind="unavailable" message={translate('projects.cannotApprove')} /> : null}
      </> : null}
    </div>
  </li>;
}

/** On a sandbox, control, writes or starting conversations need the assignee's approval of each member. */
const needsApproval = (stored: StoredAttachment, sandbox: boolean) => stored.requireApproval
  || (sandbox && (stored.ceiling.threadAccess !== 'read' || stored.ceiling.workspaceAccess === 'write' || stored.ceiling.canCreateThreads));

function AttachmentCard({ data, stored, device, sandbox, onChange }: { data: PanelData; stored: StoredAttachment; device: AttachDevice; sandbox: boolean; onChange: (a: StoredAttachment) => void }) {
  useI18n();
  const navigate = useNavigate();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string>();
  const run = (work: () => Promise<unknown>) => { setBusy(true); setError(undefined); void work().catch((e: unknown) => setError(projectErrorText(e))).finally(() => setBusy(false)); };
  const live = stored.status === 'live';
  const members = stored.members ?? [];
  const ok = data.approvable[stored.id] ?? new Set<string>();
  const approval = needsApproval(stored, sandbox);
  const waiting = members.filter((m) => approval && !m.approved && m.userId !== stored.ownerUserId && m.signerCurrent);
  const held = deviceState(data, stored);
  const detach = () => run(async () => {
    if (!await confirmAsync({ title: translate('projects.detachTitle', { device: device.name, project: stored.projectName ?? '' }), description: translate('projects.detachBody', { project: stored.projectName ?? '' }), confirmLabel: translate('projects.detach') })) return;
    const { deviceRemoved } = await detachAttachment(stored);
    if (!deviceRemoved) throw Object.assign(new Error('device_offline'), { code: 'device_offline' });
  });
  const items: ManagedAction[] = [
    { id: 'open', label: translate('projects.openProject'), icon: <FolderKanban size={15} />, onSelect: () => navigate(`/desktop/projects/${encodeURIComponent(stored.projectId)}`) },
    ...(live ? [
      ...(sandbox ? [] : [{ id: 'change', label: translate('projects.changeMenu'), icon: <SlidersHorizontal size={15} />, onSelect: () => onChange(stored) }]),
      { id: 'detach', label: translate('projects.detachMenu'), icon: <Trash2 size={15} />, tone: 'danger' as const, separator: true, onSelect: detach },
    ] : []),
  ];
  return <li className="projects-attachment" data-testid="device-attachment" data-project={stored.projectName ?? stored.projectId} data-status={stored.status}>
    <div className="orgs-project-head">
      <div className="projects-attachment-title">
        <FolderKanban size={16} aria-hidden />
        <Link className="orgs-row-name projects-link" to={`/desktop/projects/${encodeURIComponent(stored.projectId)}`}>{stored.projectName ?? stored.projectId}</Link>
        <span className="orgs-muted">{stored.orgName}</span>
        {!live ? <span className="orgs-state" data-state={stored.status}>{translate(`projects.status.${stored.status ?? 'closed'}`)}</span> : null}
      </div>
      {error ? <ErrorMark message={error} /> : null}
      <ManagedObjectMenu name={stored.projectName ?? stored.projectId} items={items} className="orgs-menu" />
    </div>
    <div className="orgs-project-body">
      <p className="projects-summary">
        <span>{scopeText(stored)}</span>
        <span>{accessText(stored.ceiling)}</span>
        {approval ? <span>{translate('projects.approvalRequired')}</span> : null}
        {stored.expiresAt ? <span>{translate('projects.endsAt', { date: new Date(stored.expiresAt).toLocaleString(getLocale(), { dateStyle: 'medium', timeStyle: 'short' }) })}</span> : null}
      </p>
      {held === 'missing' || held === 'different' ? <p className="orgs-member-note" data-tone="warn" data-state={`device-${held}`}>{translate(held === 'missing' ? 'projects.deviceMissing' : 'projects.deviceDifferent')}
        <button type="button" className="relay-button-secondary min-h-9 px-3 text-xs" disabled={busy || !device.connected} onClick={() => run(() => reinstall(stored))}>{translate('projects.install')}</button></p> : null}
      {held === 'leftover' ? <p className="orgs-member-note" data-tone="warn" data-state="device-leftover">{translate('projects.deviceLeftover')}
        <button type="button" className="relay-button-secondary min-h-9 px-3 text-xs" disabled={busy || !device.connected} onClick={() => run(() => removeFromDevice(device.id, stored.id))}>{translate('projects.removeFromDevice')}</button></p> : null}
      {live ? members.length ? <>
        <ul className="orgs-members" aria-label={translate('projects.membersOf', { project: stored.projectName ?? '' })}>{members.map((m) => <MemberRow key={m.userId} member={m} stored={stored} approval={approval} owner={m.userId === stored.ownerUserId} canApprove={ok.has(m.userId)} busy={busy} onApprove={() => run(() => approveMembers(stored, [m]))} />)}</ul>
        {waiting.length > 1 ? <div className="orgs-actions"><button type="button" className="relay-button-secondary min-h-10 px-3 text-sm" disabled={busy || !waiting.some((m) => ok.has(m.userId))} onClick={() => run(() => approveMembers(stored, waiting.filter((m) => ok.has(m.userId))))}>{translate('projects.approveAll', { count: waiting.length })}</button></div> : null}
      </> : <p className="orgs-note">{translate('projects.noMembersYet')}</p> : null}
    </div>
  </li>;
}

/** Two admin lists were signed for one revision: the owner chooses which this device follows. */
function ForkChoice({ device, orgId, orgName, deviceFork, attachments }: { device: AttachDevice; orgId: string; orgName: string; deviceFork: Roster | null; attachments: StoredAttachment[] }) {
  useI18n();
  const [branches, setBranches] = useState<ForkBranch[] | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string>();
  useEffect(() => {
    let active = true;
    orgApi.state(orgId).then((state) => forkBranches(state, deviceFork)).then((next) => { if (active) setBranches(next); }).catch((e: unknown) => { if (active) setError(projectErrorText(e)); });
    return () => { active = false; };
  }, [orgId, deviceFork]);
  const follow = async (branch: ForkBranch) => {
    const admins = branch.roster.admins.map((a) => a.label).join(', ');
    if (!await confirmAsync({ title: translate('projects.forkFollowTitle', { org: orgName }), description: translate('projects.forkFollowBody', { admins, device: device.name }), confirmLabel: translate('projects.forkFollow'), tone: 'primary' })) return;
    setBusy(true); setError(undefined);
    try { await resolveFork(device.id, attachments, branch); } catch (e) { setError(projectErrorText(e)); } finally { setBusy(false); }
  };
  return <section className="orgs-banner" data-tone="warn" role="alert" aria-label={translate('projects.forkTitle', { org: orgName })} data-testid="attachment-fork">
    <p className="orgs-banner-title"><Unplug size={15} aria-hidden />{translate('projects.forkTitle', { org: orgName })}</p>
    <div className="orgs-banner-text">
      <p>{translate('projects.forkText', { revision: branches?.[0]?.revision ?? 0, device: device.name })} <a className="orgs-link" href={FORKS_DOC} target="_blank" rel="noreferrer">{translate('orgs.frozenLearnMore')}<ExternalLink size={12} aria-hidden /></a></p>
    </div>
    {branches ? branches.length > 1 ? <ul className="projects-branches">{branches.map((b) => {
      const signer = b.roster.admins.find((a) => a.accountKeyId === b.roster.signerAccountKeyId)?.label;
      return <li key={b.rosterHash} className="orgs-card" data-testid="fork-branch">
        <p className="orgs-card-title">{translate(b.onRelay ? 'projects.forkBranchRelay' : 'projects.forkBranchOther', { revision: b.revision })}</p>
        <p className="orgs-text">{translate('projects.forkAdmins', { admins: b.roster.admins.map((a) => a.label).join(', ') })}</p>
        {signer ? null : <p className="orgs-muted">{translate('projects.forkSignedByFormer')}</p>}
        <div className="orgs-actions"><button type="button" className="relay-button-secondary min-h-10 px-3 text-sm" disabled={busy || !device.connected} onClick={() => void follow(b)}>{translate('projects.forkFollow')}</button></div>
      </li>;
    })}</ul> : <p className="orgs-note">{translate('projects.forkNoEvidence')}</p> : error ? null : <div className="product-skeleton h-16 w-full" role="status" aria-busy="true" />}
    {error ? <ErrorMark message={error} /> : null}
  </section>;
}

/** The device's projects: what it is attached to, who gets in, and the owner's actions. */
/**
 * `sandbox`: an org sandbox's projects come only from its record (design §4.6). The
 * assignee cannot add or change them, may detach one, and approves each member
 * whose access is above read, whatever `requireApproval` says (docs/sandboxes.md#sandbox-mode).
 */
export function DeviceProjectsPanel({ device, sandbox = false }: { device: AttachDevice; sandbox?: boolean }) {
  useI18n();
  const { data, error, reload } = usePanel(device);
  const [dialog, setDialog] = useState<{ change?: StoredAttachment } | null>(null);
  const attachments = data?.relay.attachments ?? [];
  const live = attachments.filter((a) => a.status === 'live');
  const ended = attachments.filter((a) => a.status !== 'live' && (deviceState(data!, a) === 'leftover' || attachments.indexOf(a) < 10));
  const frozen = (data?.device?.orgs ?? []).filter((o) => o.frozen);
  const relayFrozen = live.filter((a) => data?.chains[a.orgId]?.frozen).map((a) => a.orgId);
  const forkOrgs = [...new Set([...frozen.map((o) => o.orgId), ...relayFrozen])];
  // An account in no org, with a device in no project, has nothing here (as the menus offer nothing).
  const inOrg = useInOrg();
  if (!inOrg && data && !attachments.length) return null;
  return <section className="projects-device orgs-section" aria-labelledby="device-projects-title" data-testid="device-projects">
    <header className="orgs-section-head projects-head">
      <h2 id="device-projects-title">{translate('projects.title')}</h2>
      {sandbox ? null : <button type="button" className="relay-button-secondary min-h-9 px-3 text-sm" onClick={() => setDialog({})}><Plus size={14} aria-hidden />{translate('projects.addToProject')}</button>}
    </header>
    {!data ? error ? <p className="orgs-note">{translate('orgs.unavailable')}<ErrorMark message={error} onRetry={reload} /></p> : <div className="product-skeleton h-16 w-full" role="status" aria-busy="true" />
      : <>
        {!data.relay.projectsSupported && live.length === 0 ? <p className="orgs-muted">{translate('projects.error.device_update_required')}</p> : null}
        {forkOrgs.map((orgId) => <ForkChoice key={orgId} device={device} orgId={orgId} orgName={live.find((a) => a.orgId === orgId)?.orgName ?? ''} deviceFork={frozen.find((o) => o.orgId === orgId)?.fork ?? null} attachments={live.filter((a) => a.orgId === orgId)} />)}
        {sandbox ? <p className="settings-hint">{translate('sandboxes.projectsHint')}</p> : null}
        {live.length ? <ul className="projects-attachments">{live.map((a) => <AttachmentCard key={a.id} data={data} stored={a} device={device} sandbox={sandbox} onChange={(change) => setDialog({ change })} />)}</ul>
          : <p className="orgs-muted" data-testid="device-projects-empty">{translate('projects.deviceNone')}</p>}
        {ended.length ? <details className="projects-ended"><summary className="settings-summary">{translate('projects.ended', { count: ended.length })}</summary>
          <ul className="projects-attachments">{ended.map((a) => <AttachmentCard key={a.id} data={data} stored={a} device={device} sandbox={sandbox} onChange={() => {}} />)}</ul></details> : null}
      </>}
    {dialog ? <AttachDialog device={device} {...(dialog.change ? { change: dialog.change } : {})} onClose={(changed) => { setDialog(null); if (changed) reload(); }} /> : null}
  </section>;
}
