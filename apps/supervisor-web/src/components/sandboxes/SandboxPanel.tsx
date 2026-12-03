// One org sandbox (docs/sandboxes.md#web, design §6): its state and lifecycle,
// its assignment, its harness sign-ins and its git state. The same component
// serves an org admin (`/desktop/orgs/:orgId/sandboxes/:sandboxId`) and the
// assignee (the Sandbox tab of the device's own page). Admins see only the
// coarse status the sandbox reports; the assignee gets the controls.
import { ErrorMark, confirmAsync } from '@pockymoe/thread-ui';
import { translate, useI18n } from '@pockymoe/thread-ui/i18n';
import { ArrowRight, Box, Play, RefreshCw, Square, Trash2, UserRoundCog } from 'lucide-react';
import { useCallback, useEffect, useState, type ReactNode } from 'react';
import { Link } from 'react-router-dom';
import { DeviceStateMark } from '../DeviceStateMark';
import { DeviceProjectsPanel } from '../projects/DeviceProjectsPanel';
import { HarnessSignInDialog } from '../HarnessSignInDialog';
import { LimitChips, Tag } from '../environments/ui';
import { agentDisplayName } from '@pockymoe/thread-ui';
import { currentAccount } from '../../lib/accountVault';
import { fetchRelaySession } from '../../lib/api';
import { devicePageHref } from '../../lib/devicesRoute';
import { loadOrgTrust, type OrgTrust } from '../../lib/orgActions';
import { orgApi, type OrgMember } from '../../lib/orgApi';
import { workspacesHref } from '../../lib/relayRoutes';
import {
  deleteSandboxData, EnrollmentIdentityChangeError, verifiedHead, finishSandboxSetup, needsSetup, provisionedSandbox, revokeSandbox, sandboxLifecycle, sendToProvisioner,
} from '../../lib/sandboxActions';
import { SANDBOXES_CHANGED, sandboxApi, sandboxErrorText, type OrgProvisioner, type ProvisionedSandbox, type SandboxAuditItem, type SandboxView } from '../../lib/sandboxApi';
import { ReassignDialog } from './SandboxDialogs';
import { SandboxGitSection, GitSummary } from './SandboxGitSection';
import { SandboxNotice, SandboxStateMark, sandboxState, sizeLabel } from './parts';

export interface SandboxData {
  view: SandboxView;
  orgName: string;
  audit: SandboxAuditItem[];
  provisioner: OrgProvisioner | null;
  trust: OrgTrust | null;
  members: OrgMember[];
  me: { userId: string; accountKeyId: string | null };
  admin: boolean;
  assignee: boolean;
}

/** Everything the panel shows, loaded together; `reload` after any change. */
export function useSandbox(sandboxId: string) {
  const [data, setData] = useState<SandboxData | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [revision, setRevision] = useState(0);
  const reload = useCallback(() => setRevision((r) => r + 1), []);
  useEffect(() => { window.addEventListener(SANDBOXES_CHANGED, reload); return () => window.removeEventListener(SANDBOXES_CHANGED, reload); }, [reload]);
  useEffect(() => {
    let active = true;
    void (async () => {
      const [{ sandbox: view, audit }, session, account] = await Promise.all([sandboxApi.get(sandboxId), fetchRelaySession(), currentAccount()]);
      const me = { userId: session.user?.id ?? account?.userId ?? '', accountKeyId: account?.accountKeyId ?? null };
      const [list, trust, org] = await Promise.all([sandboxApi.list(view.orgId).catch(() => null), loadOrgTrust(view.orgId).then((r) => r.trust).catch(() => null),
        orgApi.org(view.orgId).catch(() => null)]);
      // Only an admin of the verified head gets admin controls; the relay saying so is not enough.
      const admin = !!trust?.chain && !!me.accountKeyId && trust.chain.isAdmin(me.accountKeyId);
      const members = admin ? await orgApi.members(view.orgId).then((r) => r.members).catch(() => []) : [];
      return { view, orgName: org?.name ?? view.orgId.slice(0, 8), audit, provisioner: list?.provisioner ?? null, trust, members, me, admin, assignee: !view.deletedAt && view.assignee?.userId === me.userId };
    })().then((next) => { if (active) { setData(next); setError(null); } }).catch((e: unknown) => { if (active) setError(sandboxErrorText(e)); });
    return () => { active = false; };
  }, [sandboxId, revision]);
  return { data, error, reload };
}

/** What P itself holds for the sandbox (limits it deploys, volumes), when it can be asked. */
function useProvisioned(data: SandboxData | null) {
  const [held, setHeld] = useState<ProvisionedSandbox | null | undefined>(undefined);
  const [inheritedFrom, setInheritedFrom] = useState<string | null>(null);
  const chain = data?.trust?.chain ?? null;
  const provisioner = data?.provisioner ?? null;
  const id = data?.view.id;
  const history = data?.view.history;
  // Admins still ask about a deleted (closed) sandbox: whether its volumes are kept.
  const ask = (data?.admin || (data?.assignee && !data.view.deletedAt)) && provisioner?.online;
  useEffect(() => {
    if (!ask || !chain || !id) { setHeld(undefined); return; }
    let active = true;
    void (async () => {
      const value = await provisionedSandbox(chain, provisioner, id);
      // The previous owner's name only from a history that verifies (P's or the relay's); otherwise no name.
      let name: string | null = null;
      const from = value?.workspaceInheritedFrom;
      if (from) for (const records of [value.history ?? [], history ?? []]) {
        if (!records.length || !await verifiedHead(chain, { history: records })) continue;
        const match = [...records].reverse().find((r) => r.assignee.accountKeyId === from.accountKeyId);
        if (match) { name = match.assignee.label; break; }
      }
      return { value, name };
    })().then(({ value, name }) => { if (active) { setHeld(value); setInheritedFrom(name); } }, () => { if (active) setHeld(undefined); });
    return () => { active = false; };
  }, [ask, chain, provisioner, id, history]);
  return { held, inheritedFrom };
}

function Section({ title, children, testId }: { title: string; children: ReactNode; testId?: string }) {
  return <section className="sandbox-section" aria-label={title} data-testid={testId}>
    <h3 className="sandbox-section-head">{title}</h3>
    {children}
  </section>;
}

function Fact({ label, children }: { label: string; children: ReactNode }) {
  return <div className="sandbox-fact"><dt>{label}</dt><dd>{children}</dd></div>;
}

/** "Finish setup": the assignee's browser signs the sandbox's device certificate (design §4.3). */
export function FinishSetupButton({ data, compact = false, onDone }: { data: Pick<SandboxData, 'view' | 'provisioner'>; compact?: boolean; onDone?: () => void }) {
  useI18n();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string>();
  const { view, provisioner } = data;
  const blocked = !provisioner?.online ? translate('sandboxes.setupProvisionerOffline') : !view.online ? translate('sandboxes.setupSandboxOffline') : null;
  const run = async () => {
    setBusy(true); setError(undefined);
    try {
      try { await finishSandboxSetup(view, provisioner); }
      catch (e) {
        // The sandbox came back to this account with a fresh identity: the existing reinstall confirmation.
        if (!(e instanceof EnrollmentIdentityChangeError)) throw e;
        if (!await confirmAsync({ title: translate('sandboxes.reinstallTitle', { name: view.name }), description: translate('sandboxes.reinstallBody'), confirmLabel: translate('sandboxes.reinstallConfirm'), tone: 'primary' })) return;
        await finishSandboxSetup(view, provisioner, { previousIdentityKey: e.previousIdentityKey, identityKey: e.identityKey });
      }
      onDone?.();
    } catch (e) { setError(sandboxErrorText(e)); }
    finally { setBusy(false); }
  };
  return <span className="sandbox-inline-actions">
    <button type="button" className={`relay-button-primary ${compact ? 'min-h-9 px-3 text-xs' : 'min-h-10 px-4 text-sm'}`} disabled={busy || !!blocked} onClick={() => void run()} data-testid="sandbox-finish-setup">
      {busy ? translate('sandboxes.finishingSetup') : translate('sandboxes.finishSetup')}</button>
    {blocked ? <ErrorMark kind="unavailable" message={blocked} /> : error ? <ErrorMark message={error} onRetry={() => void run()} /> : null}
  </span>;
}

/** Audit events in the reader's words. */
function auditText(item: SandboxAuditItem) {
  const known = ['sandbox.created', 'sandbox.record', 'sandbox.reassigned', 'sandbox.handoff_fork', 'sandbox.token_delivered', 'sandbox.token_redelivered',
    'sandbox.deleted', 'sandbox.enrolled', 'sandbox.start', 'sandbox.stop', 'sandbox.rebuild', 'sandbox.update', 'sandbox.delete', 'sandbox.state', 'sandbox.failed'];
  const actor = item.actorUsername ?? translate('sandboxes.auditSystem');
  if (!known.includes(item.event)) return `${actor} · ${item.event}`;
  const detail = item.detail ?? {};
  return translate(`sandboxes.audit.${item.event.slice('sandbox.'.length)}` as Parameters<typeof translate>[0], {
    actor, revision: String(detail.revision ?? ''), state: String(detail.state ?? ''),
  });
}

/**
 * The panel itself. `context` says where it is: on the org page an admin also
 * gets a link to the device; on the device page the assignee is already there.
 */
export function SandboxPanel({ sandboxId, context }: { sandboxId: string; context: 'org' | 'device' }) {
  useI18n();
  const { data, error, reload } = useSandbox(sandboxId);
  const { held, inheritedFrom } = useProvisioned(data);
  const [busy, setBusy] = useState<string | null>(null);
  const [actionError, setActionError] = useState<string>();
  const [notice, setNotice] = useState<string | null>(null);
  const [reassigning, setReassigning] = useState(false);
  const [signingIn, setSigningIn] = useState<string | null>(null);
  if (!data) return error ? <p className="orgs-note">{translate('sandboxes.unavailable')}<ErrorMark message={error} onRetry={reload} /></p>
    : <div className="product-skeleton h-40 w-full" role="status" aria-busy="true" />;
  const { view, provisioner, admin, assignee } = data;
  const state = sandboxState(view);
  const ended = state === 'deleted' || state === 'closed' || !!view.deletedAt;
  const operator = admin || assignee;
  const pOffline = !provisioner?.online;
  const run = (id: string, work: () => Promise<unknown>) => {
    setBusy(id); setActionError(undefined); setNotice(null);
    void work().then(() => reload()).catch((e: unknown) => setActionError(sandboxErrorText(e))).finally(() => setBusy(null));
  };
  const lifecycle = (action: 'start' | 'stop' | 'rebuild') => run(action, async () => {
    if (action === 'rebuild' && !await confirmAsync({ title: translate('sandboxes.rebuildTitle', { name: view.name }), description: translate('sandboxes.rebuildBody'), confirmLabel: translate('sandboxes.rebuild'), tone: 'primary' })) return;
    await sandboxLifecycle(view, provisioner, action);
  });
  const remove = () => run('delete', async () => {
    // The assignee's Delete closes: the container stops, the data stays for an admin to delete.
    const asAdmin = admin;
    const ok = await confirmAsync(asAdmin
      ? { title: translate('sandboxes.deleteTitle', { name: view.name }), description: translate('sandboxes.deleteBody', { name: view.name }), confirmLabel: translate('sandboxes.delete') }
      : { title: translate('sandboxes.closeTitle', { name: view.name }), description: translate('sandboxes.closeBody'), confirmLabel: translate('sandboxes.close') });
    if (!ok) return;
    const result = await revokeSandbox(view, provisioner);
    if (!result.sentToProvisioner) setNotice(translate('sandboxes.provisionerLater'));
  });
  const deleteData = () => run('deleteData', async () => {
    if (!await confirmAsync({ title: translate('sandboxes.deleteDataTitle', { name: view.name }), description: translate('sandboxes.deleteDataBody'), confirmLabel: translate('sandboxes.deleteData') })) return;
    await deleteSandboxData(view, provisioner);
  });
  const lifecycleBlocked = pOffline ? translate('sandboxes.provisionerOfflineAction', { name: provisioner?.deviceName ?? translate('sandboxes.theProvisioner') })
    : view.tokenPending ? translate('sandboxes.awaitingTokenAction') : null;
  const running = state === 'running' || state === 'starting';
  const transitioning = state === 'starting' || state === 'stopping' || state === 'creating';
  const missingOnP = admin && held === null && !!view.record && !ended;
  const setup = needsSetup(view, data.me);
  const spec = view.record?.spec ?? null;
  const harnesses = view.status?.harnesses ?? [];

  return <div className="sandbox-panel" data-testid="sandbox-panel" data-role={admin && assignee ? 'both' : admin ? 'admin' : assignee ? 'assignee' : 'viewer'} data-sandbox={view.name}>
    {setup ? <SandboxNotice tone="warn" testId="sandbox-setup-notice" action={<FinishSetupButton data={data} onDone={reload} />}>
      {translate('sandboxes.setupBanner', { org: data.orgName, name: view.name })}
    </SandboxNotice> : null}
    {admin && !assignee && !view.enrolled && !ended && view.record ? <SandboxNotice testId="sandbox-awaiting-setup">{translate('sandboxes.awaitingSetup', { name: view.assignee?.username ?? translate('orgs.someone') })}</SandboxNotice> : null}
    {/* Kept repositories come as they are (docs/sandboxes.md, accepted risk): say from whom. */}
    {held?.workspaceInheritedFrom && !ended ? <SandboxNotice tone="warn" testId="sandbox-workspace-inherited">
      {translate('sandboxes.workspaceInherited', { name: inheritedFrom ?? translate('sandboxes.previousAssignee') })}</SandboxNotice> : null}
    {missingOnP ? <SandboxNotice tone="warn" testId="sandbox-missing-on-provisioner" action={<button type="button" className="relay-button-secondary min-h-9 px-3 text-xs" disabled={!!busy} onClick={() => run('send', () => sendToProvisioner(view, provisioner))}>{translate('sandboxes.sendToProvisioner')}</button>}>
      {translate('sandboxes.missingOnProvisioner')}</SandboxNotice> : null}

    <Section title={translate('sandboxes.sectionState')} testId="sandbox-state">
      <div className="sandbox-state-row">
        <SandboxStateMark view={view} />
        <DeviceStateMark state={view.online ? 'online' : 'offline'} />
        {view.providerError && state === 'error' ? <ErrorMark message={view.providerError} /> : null}
        {context === 'org' && assignee ? <Link className="orgs-link" to={devicePageHref(view.deviceId, 'sandbox')}>{translate('sandboxes.openDevicePage')}<ArrowRight size={12} aria-hidden /></Link> : null}
        {context === 'device' && view.online && view.enrolled && assignee ? <Link className="orgs-link" to={workspacesHref(view.deviceId)}>{translate('devices.manageOpen')}<ArrowRight size={12} aria-hidden /></Link> : null}
      </div>
      {spec ? <div className="sandbox-limits"><span className="orgs-muted">{sizeLabel(spec)}</span>
        <Tag tone={spec.profile === 'locked' ? 'neutral' : 'accent'}>
          {translate(spec.profile === 'locked' ? 'sandboxes.badgeLocked' : 'sandboxes.badgeStandard')}
        </Tag>
        {spec.allowTun ? <Tag tone="warning">{translate('sandboxes.badgeTun')}</Tag> : null}
        <LimitChips limits={{ cpu: spec.cpuMillis / 1000, memoryBytes: spec.memoryBytes, pids: spec.pids, nofile: spec.nofile }}
          observed={held?.resource?.limits ?? null} /></div> : null}
      <p className="orgs-muted" data-testid="sandbox-provisioner-line">{provisioner
        ? translate(provisioner.online ? 'sandboxes.provisionerLineOnline' : 'sandboxes.provisionerLineOffline', { name: provisioner.deviceName ?? provisioner.deviceId.slice(0, 8), connection: provisioner.connectionLabel })
        : translate('sandboxes.noProvisionerShort')}</p>
      {operator && !ended ? <div className="sandbox-actions" data-testid="sandbox-lifecycle">
        {running
          ? <button type="button" className="relay-button-primary min-h-10 px-4 text-sm" disabled={!!busy || !!lifecycleBlocked || transitioning} onClick={() => lifecycle('stop')}><Square size={14} aria-hidden />{translate(busy === 'stop' ? 'sandboxes.stopping' : 'sandboxes.stop')}</button>
          : <button type="button" className="relay-button-primary min-h-10 px-4 text-sm" disabled={!!busy || !!lifecycleBlocked || transitioning} onClick={() => lifecycle('start')}><Play size={14} aria-hidden />{translate(busy === 'start' ? 'sandboxes.starting' : 'sandboxes.start')}</button>}
        <button type="button" className="relay-button-secondary min-h-10 px-4 text-sm" disabled={!!busy || !!lifecycleBlocked || transitioning} onClick={() => lifecycle('rebuild')}><RefreshCw size={14} aria-hidden />{translate('sandboxes.rebuildMenu')}</button>
        {lifecycleBlocked ? <ErrorMark kind="unavailable" message={lifecycleBlocked} /> : null}
        {view.tokenPending && !pOffline ? <button type="button" className="relay-button-secondary min-h-10 px-4 text-sm" disabled={!!busy} onClick={() => run('token', () => sandboxApi.redeliverToken(view.id))}>{translate('sandboxes.redeliverToken')}</button> : null}
        <span className="sandbox-actions-gap" />
        <button type="button" className="sandbox-danger-button min-h-10 px-4 text-sm" disabled={!!busy} onClick={remove} data-testid="sandbox-delete"><Trash2 size={14} aria-hidden />{translate(admin ? 'sandboxes.deleteMenu' : 'sandboxes.closeMenu')}</button>
      </div> : null}
      {admin && state === 'closed' && held && !held.volumesDeleted ? <div className="sandbox-actions">
        <span className="orgs-muted">{translate('sandboxes.closedDataKept')}</span>
        <button type="button" className="sandbox-danger-button min-h-10 px-4 text-sm" disabled={!!busy || pOffline} onClick={deleteData} data-testid="sandbox-delete-data"><Trash2 size={14} aria-hidden />{translate('sandboxes.deleteDataMenu')}</button>
        {pOffline ? <ErrorMark kind="unavailable" message={lifecycleBlocked ?? ''} /> : null}
      </div> : null}
      {actionError ? <p className="sandbox-error"><ErrorMark message={actionError} /></p> : null}
      {notice ? <p className="orgs-muted" role="status">{notice}</p> : null}
    </Section>

    <Section title={translate('sandboxes.sectionAssignment')} testId="sandbox-assignment">
      <dl className="sandbox-facts">
        <Fact label={translate('sandboxes.assignee')}>{view.assignee ? <>{view.assignee.username}{view.assignee.userId === data.me.userId ? <span className="orgs-you">{translate('orgs.you')}</span> : null}</> : translate('sandboxes.unassigned')}</Fact>
        {admin ? <Fact label={translate('sandboxes.createdBy')}>{data.members.find((m) => m.userId === view.createdByUserId)?.username ?? translate('orgs.someone')}</Fact> : null}
        <Fact label={translate('sandboxes.revision')}>{view.recordRevision || '—'}</Fact>
        {view.handOffsFrozen ? <Fact label={translate('sandboxes.handOffs')}>{translate('sandboxes.handOffsFrozen')}</Fact> : null}
      </dl>
      {!ended && view.record && (admin || assignee) ? <div className="sandbox-actions">
        <button type="button" className="relay-button-secondary min-h-10 px-4 text-sm" disabled={!!busy || (!admin && view.handOffsFrozen)} onClick={() => setReassigning(true)} data-testid="sandbox-reassign">
          <UserRoundCog size={14} aria-hidden />{translate(admin ? 'sandboxes.reassignMenu' : 'sandboxes.handOffMenu')}</button>
        {!admin && view.handOffsFrozen ? <ErrorMark kind="unavailable" message={translate('sandboxes.error.sandbox_handoffs_frozen')} /> : null}
      </div> : null}
      {admin && data.audit.length ? <details className="sandbox-activity"><summary className="settings-summary">{translate('sandboxes.activity')}</summary>
        <ul className="orgs-audit">{data.audit.slice(0, 20).map((item) => <li key={item.id}><time dateTime={item.at}>{new Date(item.at).toLocaleString()}</time><span>{auditText(item)}</span></li>)}</ul>
      </details> : null}
    </Section>

    {/* The assignee approves project members here (access above read always needs it on a sandbox). */}
    {assignee && !ended && context === 'device' ? <div className="sandbox-section sandbox-projects-section"><DeviceProjectsPanel device={{ id: view.deviceId, name: view.name, connected: view.online }} sandbox /></div> : null}

    <Section title={translate('sandboxes.sectionSignIns')} testId="sandbox-signins">
      {!harnesses.length ? <p className="orgs-muted">{translate(view.status ? 'sandboxes.noHarnesses' : 'sandboxes.statusUnknown')}</p>
        : <ul className="sandbox-list">{harnesses.map((h) => <li key={h.id} className="sandbox-list-row" data-harness={h.id} data-sign-in={h.signIn}>
          <span className="sandbox-list-name">{agentDisplayName(h.id)}</span>
          <span className="sandbox-signin" data-state={h.signIn}>{translate(h.signIn === 'signedIn' ? 'sandboxes.signedIn' : h.signIn === 'needed' ? 'sandboxes.signInNeeded' : 'sandboxes.signInUnknown')}</span>
          {/* Only the assignee signs in, with their own accounts; admins see the state. */}
          {assignee && !ended && view.online && view.enrolled ? <button type="button" className={h.signIn === 'needed' ? 'relay-button-primary min-h-9 px-3 text-xs' : 'relay-button-secondary min-h-9 px-3 text-xs'}
            onClick={() => setSigningIn(h.id)}>{translate('sandboxes.signIn')}</button> : null}
        </li>)}</ul>}
      {/* Signing in needs the sandbox running and set up: one line for the whole list (ui-principles §11). */}
      {assignee && !ended && harnesses.length && (!view.online || !view.enrolled) ? <p className="orgs-muted">{translate(!view.enrolled ? 'sandboxes.needsSetupFirst' : 'sandboxes.sandboxOffline')}</p> : null}
      {!assignee ? <p className="settings-hint">{translate('sandboxes.signInsAdminHint')}</p> : null}
    </Section>

    <Section title={translate('sandboxes.sectionGit')} testId="sandbox-git">
      {assignee && !ended
        ? view.online && view.enrolled ? <SandboxGitSection deviceId={view.deviceId} onSignIn={() => setSigningIn('github-cli')} /> : <p className="orgs-muted">{translate(!view.enrolled ? 'sandboxes.needsSetupFirst' : 'sandboxes.sandboxOffline')}</p>
        : <GitSummary status={view.status} />}
    </Section>

    <p className="settings-note sandbox-authority" data-testid="sandbox-authority"><Box size={14} aria-hidden />{translate('sandboxes.localAuthority')}</p>

    {reassigning ? <ReassignDialog data={data} onClose={(changed) => { setReassigning(false); if (changed) reload(); }} /> : null}
    {signingIn ? <HarnessSignInDialog deviceId={view.deviceId} agentId={signingIn} name={signingIn === 'github-cli' ? translate('sandboxes.githubCli') : agentDisplayName(signingIn)}
      onClose={() => { setSigningIn(null); reload(); }} /> : null}
  </div>;
}
