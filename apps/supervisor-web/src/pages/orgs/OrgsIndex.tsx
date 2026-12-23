import { ErrorMark, confirmAsync } from '@pockymoe/thread-ui';
import { translate, useI18n } from '@pockymoe/thread-ui/i18n';
import { Building2, ChevronRight, FolderKanban, MailOpen, Monitor, PenLine, Users } from 'lucide-react';
import { useState } from 'react';
import { Link } from 'react-router-dom';
import { fetchRelaySession } from '../../lib/api';
import { acceptInvitation, declineInvitation, signGenesis } from '../../lib/orgActions';
import { orgErrorText, type MyInvitation, type OrgSummary } from '../../lib/orgApi';
import { OrgMonogram, OrgRoleChip, OrgStateBadge } from './parts';
import type { OrgList } from './useOrgs';

/** One invitation to accept or decline. */
export function InvitationCard({ invitation }: { invitation: MyInvitation }) {
  useI18n();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string>();
  const run = (work: () => Promise<unknown>) => {
    setBusy(true); setError(undefined);
    void work().catch((e: unknown) => setError(orgErrorText(e))).finally(() => setBusy(false));
  };
  const decline = () => run(async () => {
    if (await confirmAsync({ title: translate('orgs.declineTitle', { org: invitation.orgName }), description: translate('orgs.declineBody'), confirmLabel: translate('orgs.decline') }))
      await declineInvitation(invitation);
  });
  const by = invitation.invitedByUsername;
  const asAdmin = invitation.role === 'admin';
  const label = translate(asAdmin ? 'orgs.invitationToAdmin' : 'orgs.invitationTo', { org: invitation.orgName });
  return <section className="orgs-card" data-tone="attention" aria-label={label} data-testid="org-invitation" data-role={invitation.role}>
    <h3 className="orgs-card-title"><MailOpen size={16} aria-hidden />{by ? translate(asAdmin ? 'orgs.invitedByAdmin' : 'orgs.invitedBy', { name: by, org: invitation.orgName }) : label}</h3>
    {/* Accepting an invitation to join as admin is the consent to become one (no second step). */}
    {asAdmin && invitation.status !== 'accepted' ? <p className="orgs-text" data-state="adminConsent">{translate('orgs.adminInviteConsent')}</p> : null}
    {invitation.status === 'accepted' ? <>
      <p className="orgs-text" data-state="accepted">{translate('orgs.acceptedWaiting')}</p>
      <div className="orgs-actions"><button type="button" className="relay-button-secondary min-h-10 px-3 text-sm" disabled={busy} onClick={decline}>{translate('orgs.decline')}</button>{error ? <ErrorMark message={error} /> : null}</div>
    </> : <>
      <div className="orgs-actions">
        <button type="button" className="relay-button-primary min-h-10 px-3 text-sm" disabled={busy} onClick={() => run(() => acceptInvitation(invitation))}>{translate('inbox.accept')}</button>
        <button type="button" className="relay-button-secondary min-h-10 px-3 text-sm" disabled={busy} onClick={decline}>{translate('orgs.decline')}</button>
        {error ? <ErrorMark message={error} /> : null}
      </div>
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
  if (!list) return error ? <p className="orgs-note">{translate('orgs.unavailable')}<ErrorMark message={error} onRetry={onRetry} /></p> : <div className="product-skeleton h-28 w-full" role="status" aria-busy="true" />;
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
      {orgs.length ? (
        <ul className="orgs-index-grid">
          {orgs.map((org) => (
            <li key={org.id}>
              <Link className="orgs-org-card" to={`/desktop/orgs/${encodeURIComponent(org.id)}`} data-testid="org-index-card">
                <div className="orgs-org-card-top">
                  <OrgMonogram name={org.name} size="sm" />
                  <div className="orgs-org-card-title">
                    <span className="orgs-org-card-name" title={org.name}>{org.name}</span>
                    <div className="orgs-org-card-badges">
                      <OrgRoleChip role={org.role} />
                      <OrgStateBadge state={org.state} showActive />
                    </div>
                  </div>
                  <ChevronRight size={16} aria-hidden className="orgs-row-chevron" />
                </div>
                <div className="orgs-org-card-stats">
                  {org.deviceCount !== undefined ? (
                    <span className="orgs-org-stat"><Monitor size={13} aria-hidden />{translate('orgs.deviceCount', { count: org.deviceCount })}</span>
                  ) : null}
                  {org.memberCount !== undefined ? (
                    <span className="orgs-org-stat"><Users size={13} aria-hidden />{translate('orgs.memberCount', { count: org.memberCount })}</span>
                  ) : null}
                  {org.projectCount !== undefined ? (
                    <span className="orgs-org-stat"><FolderKanban size={13} aria-hidden />{translate('orgs.projectCount', { count: org.projectCount })}</span>
                  ) : null}
                </div>
              </Link>
            </li>
          ))}
        </ul>
      ) : (
        <div className="orgs-empty-card" data-testid="orgs-empty">
          <Building2 size={28} aria-hidden />
          <h3>{translate('orgs.noOrgs')}</h3>
          <p>{translate('orgs.noOrgsHint')}</p>
        </div>
      )}
    </section>
  </div>;
}
