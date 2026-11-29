import { ErrorMark, confirmAsync } from '@pockymoe/thread-ui';
import { translate, useI18n } from '@pockymoe/thread-ui/i18n';
import { Building2, ChevronRight, MailOpen, PenLine } from 'lucide-react';
import { useEffect, useState } from 'react';
import { Link } from 'react-router-dom';
import { AccountSafetyCode, SafetyCodeEntry } from '../../components/SignedShareDetails';
import { safetyCode } from '../../lib/accountVault';
import { fetchRelaySession } from '../../lib/api';
import { acceptInvitation, declineInvitation, signGenesis } from '../../lib/orgActions';
import { orgErrorText, type MyInvitation, type OrgSummary } from '../../lib/orgApi';
import { OrgRoleChip, OrgStateBadge } from './parts';
import type { OrgList } from './useOrgs';

/** One invitation: pick an admin, compare their safety code with them, then accept (or decline). */
export function InvitationCard({ invitation }: { invitation: MyInvitation }) {
  useI18n();
  const [adminKey, setAdminKey] = useState(invitation.admins[0]?.accountKeyId ?? '');
  const [code, setCode] = useState('');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string>();
  const admin = invitation.admins.find((a) => a.accountKeyId === adminKey);
  const adminName = admin?.username ?? admin?.label ?? '';
  useEffect(() => {
    let active = true;
    setCode('');
    if (adminKey) void safetyCode(adminKey).then((value) => { if (active) setCode(value); });
    return () => { active = false; };
  }, [adminKey]);
  const run = (work: () => Promise<unknown>) => {
    setBusy(true); setError(undefined);
    void work().catch((e: unknown) => setError(orgErrorText(e))).finally(() => setBusy(false));
  };
  const decline = () => run(async () => {
    if (await confirmAsync({ title: translate('orgs.declineTitle', { org: invitation.orgName }), description: translate('orgs.declineBody'), confirmLabel: translate('orgs.decline') }))
      await declineInvitation(invitation);
  });
  const by = invitation.invitedByUsername;
  return <section className="orgs-card" aria-label={translate('orgs.invitationTo', { org: invitation.orgName })} data-testid="org-invitation">
    <h3 className="orgs-card-title"><MailOpen size={16} aria-hidden />{by ? translate('orgs.invitedBy', { name: by, org: invitation.orgName }) : translate('orgs.invitationTo', { org: invitation.orgName })}</h3>
    {invitation.status === 'accepted' ? <>
      <p className="orgs-text" data-state="accepted">{translate('orgs.acceptedWaiting')}</p>
      <AccountSafetyCode hint={translate('orgs.yourCodeForAdmins')} />
      <div className="orgs-actions"><button type="button" className="relay-button-secondary min-h-10 px-3 text-sm" disabled={busy} onClick={decline}>{translate('orgs.decline')}</button>{error ? <ErrorMark message={error} /> : null}</div>
    </> : <>
    <p className="orgs-text">{translate('orgs.acceptLead')}</p>
    {invitation.admins.length > 1 ? <fieldset className="orgs-admin-choice">
      <legend>{translate('orgs.checkWhichAdmin')}</legend>
      {invitation.admins.map((a) => <label key={a.accountKeyId}><input type="radio" name={`admin-${invitation.id}`} checked={a.accountKeyId === adminKey} onChange={() => setAdminKey(a.accountKeyId)} />{a.username ?? a.label}</label>)}
    </fieldset> : null}
    <SafetyCodeEntry key={adminKey} name={adminName} expected={code} busy={busy} error={error}
      mismatchText={translate('orgs.adminCodeMismatch', { name: adminName })} onStopSharing={decline} stopLabel={translate('orgs.decline')}
      onApprove={(confirmed) => run(() => acceptInvitation(invitation, adminKey, confirmed))} />
    <AccountSafetyCode hint={translate('orgs.yourCodeForAdmins')} />
    <div className="orgs-actions"><button type="button" className="relay-button-secondary min-h-10 px-3 text-sm" disabled={busy} onClick={decline}>{translate('orgs.decline')}</button></div>
    </>}
  </section>;
}

/** The first admin the relay operator named signs revision 1 of the admin list. */
export function GenesisCard({ org }: { org: OrgSummary }) {
  useI18n();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string>();
  const sign = () => {
    setBusy(true); setError(undefined);
    void fetchRelaySession().then((session) => signGenesis(org, session.user?.username ?? ''))
      .catch((e: unknown) => setError(orgErrorText(e))).finally(() => setBusy(false));
  };
  return <section className="orgs-card" data-tone="attention" aria-label={org.name} data-testid="org-genesis">
    <h3 className="orgs-card-title"><PenLine size={16} aria-hidden />{translate('orgs.genesisTitle', { org: org.name })}</h3>
    <p className="orgs-text">{translate('orgs.genesisText')}</p>
    <div className="orgs-actions">
      <button type="button" className="relay-button-primary min-h-10 px-3 text-sm" disabled={busy} onClick={sign}>{busy ? translate('orgs.signing') : translate('orgs.genesisSign')}</button>
      {error ? <ErrorMark message={error} onRetry={sign} /> : null}
    </div>
  </section>;
}

export function OrgsIndex({ list, error, onRetry }: { list: OrgList | null; error: string | null; onRetry: () => void }) {
  useI18n();
  if (!list) return error ? <p className="orgs-note">{translate('orgs.unavailable')}<ErrorMark message={error} onRetry={onRetry} /></p> : <div className="product-skeleton h-24 w-full" role="status" aria-busy="true" />;
  const waiting = list.orgs.filter((o) => o.awaitingGenesis && o.namedFirstAdmin);
  const orgs = list.orgs.filter((o) => !o.awaitingGenesis);
  return <div className="orgs-index">
    {list.invitations.length || waiting.length ? <section className="orgs-section" aria-labelledby="orgs-waiting">
      <h2 id="orgs-waiting" className="orgs-section-head">{translate('orgs.waitingForYou')}</h2>
      {waiting.map((org) => <GenesisCard key={org.id} org={org} />)}
      {list.invitations.map((invitation) => <InvitationCard key={invitation.id} invitation={invitation} />)}
    </section> : null}
    <section className="orgs-section" aria-labelledby="orgs-mine">
      <h2 id="orgs-mine" className="orgs-section-head">{translate('orgs.yourOrgs')}</h2>
      {orgs.length ? <ul className="orgs-list">{orgs.map((org) => <li key={org.id}>
        <Link className="orgs-row-link" to={`/desktop/orgs/${encodeURIComponent(org.id)}`}>
          <Building2 size={16} aria-hidden />
          <span className="orgs-row-name">{org.name}</span>
          <OrgRoleChip role={org.role} />
          <OrgStateBadge state={org.state} />
          <ChevronRight size={16} aria-hidden className="orgs-row-chevron" />
        </Link>
      </li>)}</ul> : <p className="orgs-note">{translate('orgs.noOrgs')}</p>}
    </section>
  </div>;
}
