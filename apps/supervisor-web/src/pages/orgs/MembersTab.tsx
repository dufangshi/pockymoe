import { ErrorMark, confirmAsync } from '@pockymoe/thread-ui';
import { translate, useI18n } from '@pockymoe/thread-ui/i18n';
import { LogOut, ShieldMinus, ShieldPlus, UserMinus, X } from 'lucide-react';
import { useEffect, useState, type FormEvent } from 'react';
import { useNavigate } from 'react-router-dom';
import { FormDialog } from '../../components/FormDialog';
import { ManagedObjectMenu, type ManagedAction } from '../../components/managed/ManagedObjectMenu';
import { AccountSafetyCode, SafetyCodeEntry } from '../../components/SignedShareDetails';
import { safetyCode } from '../../lib/accountVault';
import { approveInvitation, confirmMemberKey, leaveOrg, promote, removeAdmin, removeMember } from '../../lib/orgActions';
import { orgApi, orgErrorText, type OrgInvitation, type OrgMember } from '../../lib/orgApi';
import { OrgRoleChip } from './parts';
import type { OrgData } from './useOrgs';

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

function MemberRow({ data, member, admin, frozen, onRemoveAdmin }: { data: OrgData; member: OrgMember; admin: boolean; frozen: boolean; onRemoveAdmin: (member: OrgMember, leaveOrg: boolean) => void }) {
  useI18n();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string>();
  const isAdmin = data.trust.chain?.head.admins.some((a) => a.userId === member.userId) ?? member.role === 'admin';
  const me = member.userId === data.me.userId;
  const lastAdmin = isAdmin && (data.trust.chain?.head.admins.length ?? 0) <= 1;
  const keyChanged = admin && member.accountKeyId && member.currentAccountKeyId && member.accountKeyId !== member.currentAccountKeyId;
  const code = useCode(keyChanged ? member.currentAccountKeyId : null);
  const run = (work: () => Promise<unknown>) => { setBusy(true); setError(undefined); void work().catch((e: unknown) => setError(orgErrorText(e))).finally(() => setBusy(false)); };
  const items: ManagedAction[] = [];
  if (admin && !me) {
    if (!isAdmin) items.push({ id: 'promote', label: translate('orgs.makeAdmin'), icon: <ShieldPlus size={15} />, disabled: frozen, ...(frozen ? { disabledReason: translate('orgs.frozenNoRoster') } : {}), onSelect: () => run(() => promote(data.org.id, member)) });
    else items.push({ id: 'demote', label: translate('orgs.removeAdminMenu'), icon: <ShieldMinus size={15} />, disabled: frozen || lastAdmin, ...(frozen ? { disabledReason: translate('orgs.frozenNoRoster') } : lastAdmin ? { disabledReason: translate('orgs.error.last_admin') } : {}), onSelect: () => onRemoveAdmin(member, false) });
    items.push({ id: 'remove', label: translate('orgs.removeFromOrgMenu'), icon: <UserMinus size={15} />, tone: 'danger', separator: true,
      disabled: isAdmin && frozen, ...(isAdmin && frozen ? { disabledReason: translate('orgs.frozenNoRoster') } : {}),
      onSelect: () => {
        if (isAdmin) { onRemoveAdmin(member, true); return; }
        run(async () => {
          if (await confirmAsync({ title: translate('orgs.removeMemberTitle', { name: member.username }), description: translate('orgs.removeMemberBody', { name: member.username }), confirmLabel: translate('orgs.removeFromOrg') }))
            await removeMember(data.org.id, member);
        });
      } });
  }
  return <li className="orgs-member-row" data-member={member.username} data-testid="org-member">
    <div className="orgs-member-main">
      <span className="orgs-member-name">{member.username}{me ? <span className="orgs-you">{translate('orgs.you')}</span> : null}</span>
      <OrgRoleChip role={isAdmin ? 'admin' : 'member'} />
      {error ? <ErrorMark message={error} /> : null}
      {items.length ? <ManagedObjectMenu name={member.username} items={items} className="orgs-menu" /> : null}
    </div>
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
      <span className="orgs-member-name">{name}</span>
      <OrgRoleChip role={invitation.role} />
      <span className="orgs-muted">{translate(accepted ? 'orgs.invitationAccepted' : 'orgs.invitationSent')}</span>
      {!accepted && error ? <ErrorMark message={error} /> : null}
      <button type="button" className="orgs-icon-button" aria-label={translate('orgs.cancelInvitationFor', { name })} disabled={busy} onClick={cancel}><X size={15} aria-hidden /></button>
    </div>
    {accepted ? <div className="orgs-member-note">
      <p>{translate('orgs.approveLead', { name })}</p>
      <SafetyCodeEntry key={account?.accountKeyId ?? 'loading'} name={name} expected={code} busy={busy || !account} error={error}
        mismatchText={translate('orgs.inviteeCodeMismatch', { name })} onStopSharing={cancel} stopLabel={translate('orgs.cancelInvitation')}
        onApprove={(confirmed) => {
          if (!account || !invitation.userId) return;
          setBusy(true); setError(undefined);
          void approveInvitation(data.org.id, invitation.id, { ...account, userId: invitation.userId }, confirmed, true)
            .catch((e: unknown) => setError(orgErrorText(e))).finally(() => setBusy(false));
        }} />
    </div> : null}
  </li>;
}

function InviteForm({ data }: { data: OrgData }) {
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
    void orgApi.invite(data.org.id, value, role).then(() => { setSent(value); setLogin(''); window.dispatchEvent(new Event('pockymoe-orgs-changed')); })
      .catch((e: unknown) => setError(orgErrorText(e))).finally(() => setBusy(false));
  };
  return <form className="orgs-invite" onSubmit={submit} data-testid="org-invite-form">
    <label className="orgs-invite-login">{translate('orgs.inviteWho')}<input className="relay-input" value={login} placeholder={translate('orgs.invitePlaceholder')} onChange={(event) => setLogin(event.target.value)} autoComplete="off" /></label>
    <span className="product-segmented is-compact" role="radiogroup" aria-label={translate('orgs.inviteAs')}>
      {(['member', 'admin'] as const).map((value) => <button key={value} type="button" role="radio" className="product-segment" aria-checked={role === value} onClick={() => setRole(value)}>{translate(value === 'admin' ? 'orgs.roleAdmin' : 'orgs.roleMember')}</button>)}
    </span>
    <button type="submit" className="relay-button-primary min-h-10 px-3 text-sm" disabled={busy || !login.trim()}>{translate('orgs.invite')}</button>
    {error ? <ErrorMark message={error} /> : null}
    {sent ? <p className="orgs-saved" role="status">{translate('orgs.inviteSent', { login: sent })}</p> : null}
  </form>;
}

export function MembersTab({ data }: { data: OrgData }) {
  useI18n();
  const navigate = useNavigate();
  const admin = data.trust.admin;
  const writable = data.org.state === 'active' || data.org.state === 'frozen';
  const frozen = data.trust.forkedAt !== null;
  const [removing, setRemoving] = useState<{ member: OrgMember; leaveOrg: boolean } | null>(null);
  const [leaveError, setLeaveError] = useState<string>();
  const [leaving, setLeaving] = useState(false);
  const iAmAdmin = data.trust.chain?.head.admins.some((a) => a.userId === data.me.userId) ?? false;
  const lastAdmin = iAmAdmin && (data.trust.chain?.head.admins.length ?? 0) <= 1;
  const waiting = (data.invitations ?? []).filter((i) => i.status === 'sent' || i.status === 'accepted');
  const leave = () => {
    setLeaving(true); setLeaveError(undefined);
    void (async () => {
      if (!await confirmAsync({ title: translate('orgs.leaveTitle', { org: data.org.name }), description: translate(iAmAdmin ? 'orgs.leaveBodyAdmin' : 'orgs.leaveBody'), confirmLabel: translate('orgs.leave') })) return;
      await leaveOrg(data.org.id);
      navigate('/desktop/orgs');
    })().catch((e: unknown) => setLeaveError(orgErrorText(e))).finally(() => setLeaving(false));
  };
  return <div className="orgs-tab">
    <ul className="orgs-members">{data.members.map((member) => <MemberRow key={member.userId} data={data} member={member} admin={admin && writable} frozen={frozen} onRemoveAdmin={(m, leaveOrg) => setRemoving({ member: m, leaveOrg })} />)}</ul>
    {admin && writable ? <section className="orgs-section" aria-labelledby="orgs-invitations">
      <h3 id="orgs-invitations" className="orgs-section-head">{translate('orgs.invitations')}</h3>
      <p className="orgs-text">{translate('orgs.inviteLead')}</p>
      <InviteForm data={data} />
      {waiting.length ? <ul className="orgs-members">{waiting.map((i) => <InvitationRow key={i.id} data={data} invitation={i} />)}</ul> : null}
      <AccountSafetyCode hint={translate('orgs.yourCodeForInvitees')} />
    </section> : null}
    <section className="orgs-section orgs-danger-zone">
      <div className="orgs-actions">
        <button type="button" className="ui-action-danger min-h-10 rounded-md px-3 text-sm inline-flex items-center gap-2 disabled:cursor-not-allowed disabled:opacity-50" disabled={leaving || lastAdmin} onClick={leave}><LogOut size={14} aria-hidden />{translate('orgs.leave')}</button>
        {lastAdmin ? <ErrorMark kind="unavailable" message={translate('orgs.error.last_admin')} /> : leaveError ? <ErrorMark message={leaveError} /> : null}
      </div>
    </section>
    {removing ? <RemoveAdminDialog data={data} member={removing.member} leaveOrg={removing.leaveOrg} onClose={() => setRemoving(null)} /> : null}
  </div>;
}
