import { ErrorMark, confirmAsync } from '@pockymoe/thread-ui';
import { translate, useI18n } from '@pockymoe/thread-ui/i18n';
import { AlertTriangle, ArrowRight, Box, Building2, KeyRound, Lock, LogOut, Shield } from 'lucide-react';
import { useState, type FormEvent } from 'react';
import { Link, useNavigate } from 'react-router-dom';
import { DeviceStateMark } from '../../components/DeviceStateMark';
import { AccountSafetyCode } from '../../components/SignedShareDetails';
import { SandboxNotice } from '../../components/sandboxes/parts';
import { closeOrganization, leaveOrg, updateOrgSettings } from '../../lib/orgActions';
import { orgErrorText } from '../../lib/orgApi';
import { removeProvisioner } from '../../lib/sandboxActions';
import { sandboxErrorText, type OrgProvisioner } from '../../lib/sandboxApi';
import type { SandboxList } from './SandboxesTab';
import type { OrgData } from './useOrgs';

function ProvisionerSettingsCard({ data, provisioner, admin }: { data: OrgData; provisioner: OrgProvisioner | null; admin: boolean }) {
  useI18n();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string>();
  const remove = async () => {
    if (!provisioner) return;
    if (!await confirmAsync({
      title: translate('sandboxes.removeProvisionerTitle', { name: provisioner.deviceName ?? '' }),
      description: translate('sandboxes.removeProvisionerBody'),
      confirmLabel: translate('sandboxes.removeProvisioner'),
    })) return;
    setBusy(true); setError(undefined);
    await removeProvisioner(data.org.id, provisioner)
      .catch((e: unknown) => setError(sandboxErrorText(e)))
      .finally(() => setBusy(false));
  };
  return (
    <section className="orgs-settings-card" data-testid="org-settings-provisioner">
      <div className="orgs-settings-card-head">
        <h3><Box size={16} aria-hidden />{translate('orgs.settings.provisionerTitle')}</h3>
        <p>{translate('orgs.settings.provisionerLead')}</p>
      </div>
      {provisioner ? (
        <div className="sandbox-provisioner" data-testid="sandbox-provisioner">
          <span className="sandbox-provisioner-label">{translate('sandboxes.provisioner')}</span>
          <span className="sandbox-provisioner-name">{provisioner.deviceName ?? provisioner.deviceId.slice(0, 8)}</span>
          <DeviceStateMark state={provisioner.online ? 'online' : 'offline'} />
          <span className="orgs-muted">{translate('sandboxes.provisionerOwner', { owner: provisioner.ownerUsername ?? translate('orgs.someone'), connection: provisioner.connectionLabel })}</span>
          {admin ? (
            <button type="button" className="sandbox-danger-button min-h-9 px-3 text-xs" disabled={busy} onClick={() => void remove()}>
              {translate('sandboxes.removeProvisionerMenu')}
            </button>
          ) : null}
          {error ? <ErrorMark message={error} /> : null}
        </div>
      ) : (
        <SandboxNotice
          tone={admin ? 'warn' : 'info'}
          testId="sandbox-no-provisioner"
          action={admin ? <Link className="orgs-link" to="/desktop/devices">{translate('sandboxes.yourDevices')}<ArrowRight size={12} aria-hidden /></Link> : undefined}
        >
          {translate(admin ? 'sandboxes.noProvisionerAdmin' : 'sandboxes.noProvisionerMember')}
        </SandboxNotice>
      )}
    </section>
  );
}

export function SettingsTab({ data, sandboxes }: { data: OrgData; sandboxes: SandboxList | null }) {
  useI18n();
  const navigate = useNavigate();
  const admin = data.trust.admin;
  const writable = data.org.state === 'active' || data.org.state === 'frozen';
  const frozen = data.trust.forkedAt !== null;
  const iAmAdmin = data.trust.chain?.head.admins.some((a) => a.userId === data.me.userId) ?? false;
  const lastAdmin = iAmAdmin && (data.trust.chain?.head.admins.length ?? 0) <= 1;

  const [name, setName] = useState(data.org.name);
  const [nameBusy, setNameBusy] = useState(false);
  const [nameSaved, setNameSaved] = useState(false);
  const [nameError, setNameError] = useState<string>();

  const [safetyBusy, setSafetyBusy] = useState(false);
  const [safetyError, setSafetyError] = useState<string>();

  const [leaveBusy, setLeaveBusy] = useState(false);
  const [leaveError, setLeaveError] = useState<string>();

  const [closeBusy, setCloseBusy] = useState(false);
  const [closeError, setCloseError] = useState<string>();

  const saveName = (event: FormEvent) => {
    event.preventDefault();
    const trimmed = name.trim();
    if (!trimmed || trimmed === data.org.name) return;
    setNameBusy(true); setNameError(undefined); setNameSaved(false);
    void updateOrgSettings(data.org.id, { name: trimmed })
      .then(() => setNameSaved(true))
      .catch((e: unknown) => setNameError(orgErrorText(e)))
      .finally(() => setNameBusy(false));
  };

  const toggleSafetyCode = (checked: boolean) => {
    setSafetyBusy(true); setSafetyError(undefined);
    void updateOrgSettings(data.org.id, { requireSafetyCode: checked })
      .catch((e: unknown) => setSafetyError(orgErrorText(e)))
      .finally(() => setSafetyBusy(false));
  };

  const handleLeave = () => {
    setLeaveBusy(true); setLeaveError(undefined);
    void (async () => {
      const ok = await confirmAsync({
        title: translate('orgs.leaveTitle', { org: data.org.name }),
        description: translate(iAmAdmin ? 'orgs.leaveBodyAdmin' : 'orgs.leaveBody'),
        confirmLabel: translate('orgs.leave'),
      });
      if (!ok) return;
      await leaveOrg(data.org.id);
      navigate('/desktop/orgs');
    })().catch((e: unknown) => setLeaveError(orgErrorText(e))).finally(() => setLeaveBusy(false));
  };

  const handleClose = () => {
    setCloseBusy(true); setCloseError(undefined);
    void (async () => {
      const ok = await confirmAsync({
        title: translate('orgs.settings.closeOrgTitle', { org: data.org.name }),
        description: translate('orgs.settings.closeOrgBody'),
        confirmLabel: translate('orgs.settings.closeOrg'),
      });
      if (!ok) return;
      await closeOrganization(data.org.id);
    })().catch((e: unknown) => setCloseError(orgErrorText(e))).finally(() => setCloseBusy(false));
  };

  return (
    <div className="orgs-settings-stack" data-testid="org-settings-tab">
      <section className="orgs-settings-card" data-testid="org-settings-info">
        <div className="orgs-settings-card-head">
          <h3><Building2 size={16} aria-hidden />{translate('orgs.settings.infoTitle')}</h3>
          {admin ? <p>{translate('orgs.settings.infoLead')}</p> : null}
        </div>
        {admin && writable ? (
          <form className="orgs-settings-inline-form" onSubmit={saveName}>
            <label>
              <span>{translate('orgs.settings.nameLabel')}</span>
              <input
                type="text"
                className="relay-input"
                maxLength={80}
                value={name}
                onChange={(e) => { setName(e.target.value); setNameSaved(false); }}
              />
            </label>
            <button
              type="submit"
              className="relay-button-primary min-h-10 px-4 text-sm"
              disabled={nameBusy || !name.trim() || name.trim() === data.org.name}
            >
              {translate('orgs.settings.saveName')}
            </button>
            {nameSaved ? <span className="orgs-saved" role="status">{translate('orgs.settings.saved')}</span> : null}
            {nameError ? <ErrorMark message={nameError} /> : null}
          </form>
        ) : (
          <div className="orgs-settings-row">
            <div className="orgs-settings-row-text">
              <span className="orgs-settings-row-title">{data.org.name}</span>
              <span className="orgs-settings-row-desc">{translate('orgsAdmin.atRevision', { revision: data.org.rosterRevision })}</span>
            </div>
          </div>
        )}
      </section>

      <section className="orgs-settings-card" data-testid="org-settings-security">
        <div className="orgs-settings-card-head">
          <h3><Shield size={16} aria-hidden />{translate('orgs.settings.securityTitle')}</h3>
        </div>
        {admin && writable ? (
          <label className={`orgs-switch-row${safetyBusy ? ' is-disabled' : ''}`}>
            <span className="orgs-switch-copy">
              <span className="orgs-switch-label">{translate('orgs.settings.requireSafetyCode')}</span>
              <span className="orgs-switch-hint">{translate('orgs.settings.requireSafetyCodeHint')}</span>
            </span>
            <input
              type="checkbox"
              className="orgs-checkbox-box"
              disabled={safetyBusy}
              checked={data.org.requireSafetyCode}
              onChange={(e) => toggleSafetyCode(e.target.checked)}
            />
          </label>
        ) : (
          <p className="orgs-text">
            {translate(data.org.requireSafetyCode ? 'orgs.settings.safetyCodeReadOnlyOn' : 'orgs.settings.safetyCodeReadOnlyOff')}
          </p>
        )}
        {safetyError ? <ErrorMark message={safetyError} /> : null}
        <details className="orgs-disclosure">
          <summary><KeyRound size={14} aria-hidden />{translate('orgs.settings.mySafetyCodeTitle')}</summary>
          <div className="orgs-disclosure-body">
            <AccountSafetyCode hint={translate('orgs.yourCodeForInvitees')} />
          </div>
        </details>
      </section>

      {admin ? <ProvisionerSettingsCard data={data} provisioner={sandboxes?.provisioner ?? null} admin={admin && writable} /> : null}

      <section className="orgs-settings-card is-danger" data-testid="org-danger-zone">
        <div className="orgs-settings-card-head">
          <h3><AlertTriangle size={16} aria-hidden />{translate('orgs.settings.dangerTitle')}</h3>
        </div>

        <div className="orgs-settings-row">
          <div className="orgs-settings-row-text">
            <span className="orgs-settings-row-title">{translate('orgs.leave')}</span>
            <span className="orgs-settings-row-desc">
              {translate(lastAdmin ? 'orgs.settings.leaveLastAdminHint' : 'orgs.settings.leaveDescription')}
            </span>
            {leaveError ? <ErrorMark message={leaveError} /> : null}
          </div>
          <button
            type="button"
            className="ui-action-danger min-h-10 rounded-md px-3.5 text-sm font-semibold inline-flex items-center gap-2 disabled:cursor-not-allowed disabled:opacity-50"
            disabled={leaveBusy || lastAdmin}
            onClick={handleLeave}
          >
            <LogOut size={14} aria-hidden />
            {translate('orgs.leave')}
          </button>
        </div>

        {admin && data.org.state !== 'closed' ? (
          <div className="orgs-settings-row">
            <div className="orgs-settings-row-text">
              <span className="orgs-settings-row-title">{translate('orgs.settings.closeOrg')}</span>
              <span className="orgs-settings-row-desc">{translate('orgs.settings.closeOrgDescription')}</span>
              {closeError ? <ErrorMark message={closeError} /> : null}
            </div>
            <button
              type="button"
              className="ui-action-danger min-h-10 rounded-md px-3.5 text-sm font-semibold inline-flex items-center gap-2 disabled:cursor-not-allowed disabled:opacity-50"
              disabled={closeBusy || frozen}
              onClick={handleClose}
            >
              <Lock size={14} aria-hidden />
              {closeBusy ? translate('orgs.signing') : translate('orgs.settings.closeOrg')}
            </button>
          </div>
        ) : null}
      </section>
    </div>
  );
}
