// "My setup on <device>" (docs/device-profiles.md#web): a recipient whose grant
// gives them their own sign-ins sets them up here. The shared setup panel
// (`DeviceSetupPanel`) runs against the caller-scoped `/api/profile/*` routes
// (`profileApi`): sign-ins open the profile sign-in window, the token and an
// imported key go only through the encrypted device channel.
import { ErrorMark, confirmAsync } from '@pockymoe/thread-ui';
import { translate, useI18n } from '@pockymoe/thread-ui/i18n';
import { ArrowLeft, Trash2 } from 'lucide-react';
import { useCallback, useEffect, useState } from 'react';
import { Link, Navigate } from 'react-router-dom';
import { devicePageHref, devicesHref } from '../../lib/devicesRoute';
import { deleteOwnProfile, fetchProfile, profileApi, type ProfileSummary } from '../../lib/profileApi';
import { errorCodeOf, sandboxErrorText } from '../../lib/sandboxApi';
import { DeviceSetupPanel, SetupSection, type DeviceSetupAccess } from './DeviceSetupPanel';
import '../sandboxes/sandboxes.css';

export function MySetupPage({ deviceId, deviceName, connected }: {
  deviceId: string;
  /** The shared device's name, as the share names it. */
  deviceName: string;
  /** `false` when the relay says the device is offline. */
  connected: boolean | undefined;
}) {
  useI18n();
  const [summary, setSummary] = useState<ProfileSummary | null>(null);
  const [error, setError] = useState<{ code: string | null; message: string } | null>(null);
  const [revision, setRevision] = useState(0);
  const [busy, setBusy] = useState(false);
  const [deleteError, setDeleteError] = useState<string>();
  const [deleted, setDeleted] = useState(false);
  const reload = useCallback(() => setRevision((value) => value + 1), []);
  useEffect(() => {
    let active = true;
    fetchProfile(deviceId).then(
      (next) => { if (active) { setSummary(next); setError(null); } },
      // A failed reload says so; it never keeps showing a setup it could not read.
      (caught: unknown) => { if (active) { setSummary(null); setError({ code: errorCodeOf(caught) ?? null, message: sandboxErrorText(caught) }); } },
    );
    return () => { active = false; };
  }, [deviceId, revision]);

  // The owner's own setup is the device itself: its Settings tab.
  if (summary?.kind === 'owner') return <Navigate to={devicePageHref(deviceId, 'settings')} replace />;

  const remove = async () => {
    if (!await confirmAsync({
      title: translate('profiles.deleteMineTitle', { device: deviceName }),
      description: translate('profiles.deleteMineBody', { device: deviceName }),
      confirmLabel: translate('profiles.deleteMineConfirm'),
      tone: 'danger',
    })) return;
    setBusy(true); setDeleteError(undefined); setDeleted(false);
    try { await deleteOwnProfile(deviceId); setDeleted(true); reload(); }
    catch (caught) { setDeleteError(sandboxErrorText(caught)); }
    finally { setBusy(false); }
  };

  const disabled = summary?.state === 'disabled';
  const access: DeviceSetupAccess = disabled
    ? { kind: 'blocked', reason: translate('profiles.mySetupDisabled') }
    : connected === false ? { kind: 'blocked', reason: translate('profiles.mySetupOffline') } : { kind: 'live' };

  return <div className="pd-page pd-device-page" data-page="my-setup" data-testid="my-setup">
    <nav className="pd-breadcrumb"><Link to={devicesHref('?tab=shared')}><ArrowLeft size={14} aria-hidden />{translate('sharing.tabSharing')}</Link></nav>
    <header className="pd-device-page-header"><h1 title={deviceName}>{translate('profiles.mySetupTitle', { device: deviceName })}</h1></header>
    <div className="sandbox-panel" data-role="holder">
      <p className="orgs-muted" data-testid="my-setup-lead">{translate('profiles.mySetupLead', { device: deviceName })}</p>
      {/* Safety and platform facts stay visible (settings-note), never only in a tooltip. */}
      <p className="settings-note">{translate('profiles.mySetupLinux')}</p>
      {!summary ? error
        ? <p className="orgs-note" data-testid="my-setup-error">{error.code === 'profile_required' || error.code === 'grant_denied' ? translate('profiles.mySetupNone') : translate('sandboxes.unavailable')}<ErrorMark message={error.message} onRetry={reload} /></p>
        : <div className="product-skeleton h-40 w-full" role="status" aria-busy="true" />
        : <>
          <DeviceSetupPanel deviceId={deviceId} access={access} api={profileApi} signInRoute="profile" variant="profile"
            harnesses={summary.harnesses.map((h) => ({ id: h.id, signIn: h.signIn, supported: h.supported, signInAvailable: h.signInAvailable }))}
            onSignInClosed={reload} />
          <SetupSection title={translate('profiles.deleteMineConfirm')} testId="my-setup-delete">
            <p className="orgs-muted">{translate('profiles.deleteMineBody', { device: deviceName })}</p>
            <div className="sandbox-actions">
              <button type="button" className="sandbox-danger-button min-h-10 px-4 text-sm" disabled={busy} onClick={() => void remove()} data-testid="my-setup-delete-button">
                <Trash2 size={14} aria-hidden />{translate('profiles.deleteMine')}</button>
              {deleteError ? <ErrorMark message={deleteError} /> : null}
              {deleted ? <span className="orgs-saved" role="status">{translate('profiles.deletedMine')}</span> : null}
            </div>
          </SetupSection>
        </>}
    </div>
  </div>;
}
