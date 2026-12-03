import { ErrorMark, confirmAsync } from '@pockymoe/thread-ui';
import { translate, useI18n } from '@pockymoe/thread-ui/i18n';
import { CheckCircle2, KeyRound, MailOpen, Search, ShieldMinus, ShieldPlus, UserMinus, Users, X } from 'lucide-react';
import { useEffect, useMemo, useState, type FormEvent } from 'react';
import { FormDialog } from '../../components/FormDialog';
import { ManagedObjectMenu, type ManagedAction } from '../../components/managed/ManagedObjectMenu';
import { AccountSafetyCode, SafetyCodeEntry } from '../../components/SignedShareDetails';
import { safetyCode } from '../../lib/accountVault';
import { approveInvitation, confirmMemberKey, promote, removeAdmin, removeMember } from '../../lib/orgActions';
import { orgApi, orgErrorText, type OrgInvitation, type OrgMember } from '../../lib/orgApi';
import { OrgRoleChip, UserAvatar } from './parts';
import type { OrgData } from './useOrgs';

type MemberFilter = 'all' | 'admins' | 'members' | 'pending';

function useCode(accountKeyId: string | null | undefined) {
  const [code, setCode] = useState('');
  useEffect(() => {
    let active = true;
    setCode('');
    if (accountKeyId) void safetyCode(accountKeyId).then((value) => { if (active) setCode(value); });
    return () => { active = false; };
  }, [accountKeyId]);
  return code;
}

/**
 * Removing an admin: keep the memberships they certified (this browser signs
 * them again) or also revoke them, the owner decision on #193. Their pending
 * revocations are signed again either way (docs/orgs-and-projects.md#removing-an-admin).
 */
function RemoveAdminDialog({ data, member, leaveOrg, onClose }: { data: OrgData; member: OrgMember; leaveOrg: boolean; onClose: () => void }) {
  useI18n();
  const [mode, setMode] = useState<'keep' | 'revoke'>('keep');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string>();
  const signed = data.trust.chain?.head.admins.find((a) => a.userId === member.userId)?.accountKeyId;
  const pending = data.trust.revocations.filter((r) => r.signerAccountKeyId === signed).length;
  const submit = (event: FormEvent) => {
    event.preventDefault();
    setBusy(true); setError(undefined);
    void removeAdmin(data.org.id, member, mode, leaveOrg).then(onClose).catch((e: unknown) => { setError(orgErrorText(e)); setBusy(false); });
  };
  return <FormDialog secondary className="sm:!max-w-lg" title={translate(leaveOrg ? 'orgs.removeAdminFromOrgTitle' : 'orgs.removeAdminTitle', { name: member.username })} onClose={onClose} busy={busy} focusCancel>
    <form className="orgs-form" onSubmit={submit} data-testid="remove-admin-dialog">
      <p className="orgs-text">{translate(leaveOrg ? 'orgs.removeAdminFromOrgLead' : 'orgs.removeAdminLead', { name: member.username })}</p>
      <fieldset className="orgs-choice">
        <legend>{translate('orgs.whatTheyAdded', { name: member.username })}</legend>
        <label><input type="radio" name="admin-removal" checked={mode === 'keep'} onChange={() => setMode('keep')} /><span><b>{translate('orgs.keepTheirMembers')}</b><small>{translate('orgs.keepTheirMembersHint')}</small></span></label>
        <label><input type="radio" name="admin-removal" checked={mode === 'revoke'} onChange={() => setMode('revoke')} /><span><b>{translate('orgs.revokeTheirMembers')}</b><small>{translate('orgs.revokeTheirMembersHint')}</small></span></label>
      </fieldset>
      {pending ? <p className="settings-note">{translate('orgs.resignTheirRevocations', { count: pending })}</p> : null}
      <div className="form-dialog-actions">
        <button type="button" className="relay-button-secondary min-h-10 px-4 text-sm" data-dialog-cancel disabled={busy} onClick={onClose}>{translate('orgs.cancel')}</button>
        {error ? <ErrorMark message={error} /> : null}
        <button type="submit" className="ui-action-danger min-h-10 rounded-md px-4 text-sm font-semibold disabled:cursor-not-allowed disabled:opacity-50" disabled={busy}>{busy ? translate('orgs.signing') : translate(leaveOrg ? 'orgs.removeFromOrg' : 'orgs.removeAdmin')}</button>
      </div>
    </form>
  </FormDialog>;
}

/** Clean modal dialog for inviting a member (replaces inline form & bottom safety code dump). */
export function InviteMemberDialog({ data, onClose }: { data: OrgData; onClose: () => void }) {
  useI18n();
  const [login, setLogin] = useState('');
  const [role, setRole] = useState<'member' | 'admin'>('member');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string>();
  const [sent, setSent] = useState<string | null>(null);
  const submit = (event: FormEvent) => {
    event.preventDefault();
    const value = login.trim();
    if (!value) return;
    setBusy(true); setError(undefined); setSent(null);
    void orgApi.invite(data.org.id, value, role)
      .then(() => {
        setSent(value);
        setLogin('');
        window.dispatchEvent(new Event('pockymoe-orgs-changed'));
      })
      .catch((e: unknown) => setError(orgErrorText(e)))
      .finally(() => setBusy(false));
  };
  return (
    <FormDialog secondary className="sm:!max-w-lg" title={translate('orgs.members.inviteTitle', { org: data.org.name })} onClose={onClose} busy={busy}>
      <form className="orgs-form" onSubmit={submit} data-testid="org-invite-form">
        <p className="orgs-text">{translate('orgs.inviteLead')}</p>
        <div className="orgs-field">
          <label className="orgs-field-label" htmlFor="orgs-invite-input">{translate('orgs.inviteWho')}</label>
          <input
            id="orgs-invite-input"
            type="text"
            className="relay-input"
            autoFocus
            value={login}
            placeholder={translate('orgs.invitePlaceholder')}
            onChange={(event) => setLogin(event.target.value)}
            autoComplete="off"
          />
        </div>
        <div className="orgs-field">
          <span className="orgs-field-label" id="orgs-invite-role">{translate('orgs.inviteAs')}</span>
          <span className="product-segmented is-compact" role="radiogroup" aria-labelledby="orgs-invite-role">
            {(['member', 'admin'] as const).map((value) => (
              <button key={value} type="button" role="radio" className="product-segment" aria-checked={role === value} onClick={() => setRole(value)}>
                {translate(value === 'admin' ? 'orgs.roleAdmin' : 'orgs.roleMember')}
              </button>
            ))}
          </span>
        </div>
        {sent ? <p className="orgs-saved" role="status">{translate('orgs.inviteSent', { login: sent })}</p> : null}
        <details className="orgs-disclosure">
          <summary><KeyRound size={14} aria-hidden />{translate('orgs.members.showMyCode')}</summary>
          <div className="orgs-disclosure-body">
            <AccountSafetyCode hint={translate('orgs.yourCodeForInvitees')} />
          </div>
        </details>
        <div className="form-dialog-actions">
          <button type="button" className="relay-button-secondary min-h-10 px-4 text-sm" data-dialog-cancel disabled={busy} onClick={onClose}>
            {translate('orgs.cancel')}
          </button>
          {error ? <ErrorMark message={error} /> : null}
          <button type="submit" className="relay-button-primary min-h-10 px-4 text-sm" disabled={busy || !login.trim()}>
            {translate('orgs.invite')}
          </button>
        </div>
      </form>
    </FormDialog>
  );
}

function MemberRow({ data, member, admin, frozen, onRemoveAdmin }: { data: OrgData; member: OrgMember; admin: boolean; frozen: boolean; onRemoveAdmin: (member: OrgMember, leaveOrg: boolean) => void }) {
  useI18n();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string>();
  // Making someone an admin sends them an invitation; they become one when they accept it.
  const [adminInviteSent, setAdminInviteSent] = useState(false);
  const isAdmin = data.trust.chain?.head.admins.some((a) => a.userId === member.userId) ?? member.role === 'admin';
  const me = member.userId === data.me.userId;
  const lastAdmin = isAdmin && (data.trust.chain?.head.admins.length ?? 0) <= 1;
  const keyChanged = admin && Boolean(member.accountKeyId && member.currentAccountKeyId && member.accountKeyId !== member.currentAccountKeyId);
  const code = useCode(keyChanged ? member.currentAccountKeyId : null);
  const run = (work: () => Promise<unknown>) => { setBusy(true); setError(undefined); void work().catch((e: unknown) => setError(orgErrorText(e))).finally(() => setBusy(false)); };
  const items: ManagedAction[] = [];
  if (admin && !me) {
    if (!isAdmin) {
      items.push({ id: 'promote', label: translate('orgs.makeAdmin'), icon: <ShieldPlus size={15} />, disabled: frozen, ...(frozen ? { disabledReason: translate('orgs.frozenNoRoster') } : {}), onSelect: () => run(async () => { setAdminInviteSent(false); await promote(data.org.id, member); setAdminInviteSent(true); }) });
    } else {
      items.push({ id: 'demote', label: translate('orgs.removeAdminMenu'), icon: <ShieldMinus size={15} />, disabled: frozen || lastAdmin, ...(frozen ? { disabledReason: translate('orgs.frozenNoRoster') } : lastAdmin ? { disabledReason: translate('orgs.error.last_admin') } : {}), onSelect: () => onRemoveAdmin(member, false) });
    }
    items.push({
      id: 'remove',
      label: translate('orgs.removeFromOrgMenu'),
      icon: <UserMinus size={15} />,
      tone: 'danger',
      separator: true,
      disabled: isAdmin && frozen,
      ...(isAdmin && frozen ? { disabledReason: translate('orgs.frozenNoRoster') } : {}),
      onSelect: () => {
        if (isAdmin) { onRemoveAdmin(member, true); return; }
        run(async () => {
          if (await confirmAsync({ title: translate('orgs.removeMemberTitle', { name: member.username }), description: translate('orgs.removeMemberBody', { name: member.username }), confirmLabel: translate('orgs.removeFromOrg') }))
            await removeMember(data.org.id, member);
        });
      },
    });
  }
  return <li className="orgs-member-row" data-member={member.username} data-testid="org-member">
    <div className="orgs-member-main">
      <div className="orgs-member-identity">
        <UserAvatar name={member.username} />
        <span className="orgs-member-name">
          <span>{member.username}</span>
          {me ? <span className="orgs-you">{translate('orgs.you')}</span> : null}
        </span>
      </div>
      <div className="orgs-member-meta">
        <OrgRoleChip role={isAdmin ? 'admin' : 'member'} />
        {keyChanged ? (
          <span className="orgs-tag is-warn">{translate('orgs.members.statusKeyChanged')}</span>
        ) : admin && member.accountKeyId ? (
          <span className="orgs-tag is-ok"><CheckCircle2 size={11} aria-hidden />{translate('orgs.members.statusActive')}</span>
        ) : null}
        {error ? <ErrorMark message={error} /> : null}
        {items.length ? <ManagedObjectMenu name={member.username} items={items} className="orgs-menu" /> : null}
      </div>
    </div>
    {adminInviteSent && !isAdmin ? <p className="orgs-member-note" role="status" data-state="adminInviteSent">{translate('orgs.adminInviteSent', { name: member.username })}</p> : null}
    {keyChanged ? <div className="orgs-member-note" data-tone="warn" data-state="keyChanged">
      <p>{translate('orgs.memberKeyChanged', { name: member.username })}</p>
      <SafetyCodeEntry name={member.username} expected={code} busy={busy} mismatchText={translate('orgs.memberCodeMismatch', { name: member.username })} onApprove={(confirmed) => run(() => confirmMemberKey(data.org.id, member, confirmed))} />
    </div> : null}
  </li>;
}

/** An accepted invitation waits for an admin to check the invitee's code. */
function InvitationRow({ data, invitation }: { data: OrgData; invitation: OrgInvitation }) {
  useI18n();
  const [account, setAccount] = useState<{ accountKeyId: string; accountPublicKey: string } | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string>();
  const accepted = invitation.status === 'accepted';
  useEffect(() => {
    if (!accepted) return;
    let active = true;
    orgApi.invitationAccount(data.org.id, invitation.id).then((next) => { if (active) setAccount(next); }).catch((e: unknown) => { if (active) setError(orgErrorText(e)); });
    return () => { active = false; };
  }, [accepted, data.org.id, invitation.id]);
  const code = useCode(account?.accountKeyId);
  const name = invitation.username ?? invitation.login;
  const cancel = () => {
    setBusy(true); setError(undefined);
    void (async () => {
      if (await confirmAsync({ title: translate('orgs.cancelInvitationTitle', { name }), description: translate('orgs.cancelInvitationBody'), confirmLabel: translate('orgs.cancelInvitation') }))
        await orgApi.cancelInvitation(data.org.id, invitation.id).then(() => window.dispatchEvent(new Event('pockymoe-orgs-changed')));
    })().catch((e: unknown) => setError(orgErrorText(e))).finally(() => setBusy(false));
  };
  return <li className="orgs-member-row" data-testid="org-invitation-row" data-login={invitation.login}>
    <div className="orgs-member-main">
      <div className="orgs-member-identity">
        <UserAvatar name={name} />
        <span className="orgs-member-name">{name}</span>
      </div>
      <div className="orgs-member-meta">
        {invitation.role === 'admin'
          ? <span className="orgs-chip" data-role="admin">{translate('orgs.members.adminInvitation')}</span>
          : <OrgRoleChip role="member" />}
        <span className={`orgs-tag${accepted ? ' is-control' : ''}`}>
          {translate(accepted ? 'orgs.invitationAccepted' : 'orgs.invitationSent')}
        </span>
        {!accepted && error ? <ErrorMark message={error} /> : null}
        <button type="button" className="orgs-icon-button" aria-label={translate('orgs.cancelInvitationFor', { name })} disabled={busy} onClick={cancel}><X size={15} aria-hidden /></button>
      </div>
    </div>
    {accepted ? <div className="orgs-member-note">
      <p>{translate(invitation.role === 'admin' ? 'orgs.approveLeadAdmin' : 'orgs.approveLead', { name })}</p>
      <SafetyCodeEntry key={account?.accountKeyId ?? 'loading'} name={name} expected={code} busy={busy || !account} error={error}
        mismatchText={translate('orgs.inviteeCodeMismatch', { name })} onStopSharing={cancel} stopLabel={translate('orgs.cancelInvitation')}
        onApprove={(confirmed) => {
          if (!account || !invitation.userId) return;
          setBusy(true); setError(undefined);
          void approveInvitation(data.org.id, invitation.id, { ...account, userId: invitation.userId, label: name }, confirmed, invitation.role)
            .catch((e: unknown) => setError(orgErrorText(e))).finally(() => setBusy(false));
        }} />
    </div> : null}
  </li>;
}

export function MembersTab({
  data,
  inviteOpen,
  setInviteOpen,
}: {
  data: OrgData;
  inviteOpen: boolean;
  setInviteOpen: (open: boolean) => void;
}) {
  useI18n();
  const admin = data.trust.admin;
  const writable = data.org.state === 'active' || data.org.state === 'frozen';
  const frozen = data.trust.forkedAt !== null;
  const [filter, setFilter] = useState<MemberFilter>('all');
  const [query, setQuery] = useState('');
  const [removing, setRemoving] = useState<{ member: OrgMember; leaveOrg: boolean } | null>(null);

  const waiting = useMemo(
    () => (data.invitations ?? []).filter((i) => i.status === 'sent' || i.status === 'accepted'),
    [data.invitations],
  );
  const q = query.trim().toLowerCase();

  const filteredMembers = useMemo(() => {
    if (filter === 'pending') return [];
    return data.members.filter((m) => {
      const isAdmin = data.trust.chain?.head.admins.some((a) => a.userId === m.userId) ?? m.role === 'admin';
      if (filter === 'admins' && !isAdmin) return false;
      if (filter === 'members' && isAdmin) return false;
      if (q && !m.username.toLowerCase().includes(q)) return false;
      return true;
    });
  }, [data.members, data.trust.chain, filter, q]);

  const filteredInvitations = useMemo(() => {
    if (!admin || (filter !== 'all' && filter !== 'pending')) return [];
    if (!q) return waiting;
    return waiting.filter((i) => (i.username ?? i.login).toLowerCase().includes(q) || i.login.toLowerCase().includes(q));
  }, [admin, filter, q, waiting]);

  const filterKeys: MemberFilter[] = admin ? ['all', 'admins', 'members', 'pending'] : ['all', 'admins', 'members'];

  return <div className="orgs-tab" data-testid="org-members-tab">
    <div className="orgs-toolbar">
      <div className="orgs-toolbar-left">
        <span className="product-segmented is-compact" role="radiogroup" aria-label={translate('orgs.tabMembers')}>
          {filterKeys.map((key) => (
            <button key={key} type="button" role="radio" className="product-segment" aria-checked={filter === key} onClick={() => setFilter(key)}>
              {translate(
                key === 'all' ? 'orgs.members.filterAll'
                  : key === 'admins' ? 'orgs.members.filterAdmins'
                    : key === 'members' ? 'orgs.members.filterMembers' : 'orgs.members.filterPending',
              )}
              {key === 'pending' && waiting.length > 0 ? ` (${waiting.length})` : ''}
            </button>
          ))}
        </span>
        <label className="orgs-search">
          <Search size={14} aria-hidden className="orgs-search-icon" />
          <input
            type="search"
            className="orgs-search-input"
            value={query}
            placeholder={translate('orgs.members.searchPlaceholder')}
            aria-label={translate('orgs.members.searchPlaceholder')}
            onChange={(e) => setQuery(e.target.value)}
          />
        </label>
      </div>
    </div>

    {filter !== 'pending' ? (
      filteredMembers.length > 0 ? (
        <div className="orgs-panel">
          <ul className="orgs-members">
            {filteredMembers.map((member) => (
              <MemberRow
                key={member.userId}
                data={data}
                member={member}
                admin={admin && writable}
                frozen={frozen}
                onRemoveAdmin={(m, leaveOrg) => setRemoving({ member: m, leaveOrg })}
              />
            ))}
          </ul>
        </div>
      ) : (
        <div className="orgs-empty-card">
          <Users size={24} aria-hidden />
          <p>{translate('orgs.members.noMatches')}</p>
        </div>
      )
    ) : null}

    {admin && (filter === 'pending' || filteredInvitations.length > 0) ? (
      <section className="orgs-section" aria-labelledby="orgs-invitations">
        <h3 id="orgs-invitations" className="orgs-section-head">{translate('orgs.invitations')}</h3>
        {filteredInvitations.length > 0 ? (
          <div className="orgs-panel">
            <ul className="orgs-members">
              {filteredInvitations.map((i) => <InvitationRow key={i.id} data={data} invitation={i} />)}
            </ul>
          </div>
        ) : (
          <div className="orgs-empty-card">
            <MailOpen size={24} aria-hidden />
            <p>{translate('orgs.members.pendingEmpty')}</p>
          </div>
        )}
      </section>
    ) : null}

    {inviteOpen && admin && writable ? <InviteMemberDialog data={data} onClose={() => setInviteOpen(false)} /> : null}
    {removing ? <RemoveAdminDialog data={data} member={removing.member} leaveOrg={removing.leaveOrg} onClose={() => setRemoving(null)} /> : null}
  </div>;
}
