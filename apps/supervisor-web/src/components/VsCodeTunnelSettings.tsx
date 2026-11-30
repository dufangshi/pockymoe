import { useEffect, useState } from 'react';
import { Download, ExternalLink, LogIn, LogOut, Play, RefreshCw, Square, Trash2 } from 'lucide-react';
import { confirmAsync, CopyButton, ErrorMark } from '@pockymoe/thread-ui';
import { formatDate, translate, useI18n } from '@pockymoe/thread-ui/i18n';
import { ApiError } from '../lib/api';
import { useSettingsDevice } from '../lib/settingsDevice';
import { useDeviceResource } from '../lib/useDeviceResource';
import {
  fetchVsCodeTunnel,
  forgetVsCodeTunnel,
  vsCodeTunnelAction,
  type VsCodeTunnelStatus,
} from '../lib/vscodeTunnel';
import { HarnessSignInDialog } from './HarnessSignInDialog';
import { SettingsSkeleton } from './SettingsSkeleton';

const button =
  'host-secondary-button inline-flex min-h-9 items-center justify-center gap-1.5 rounded-md border px-2.5 text-xs disabled:opacity-50 max-sm:min-h-10';

/** `deviceId` names the device (null: this Supervisor); without it, the page's device or the one chosen in the settings window. */
export function VsCodeTunnelSettings({ deviceId: explicitDeviceId }: { deviceId?: string | null } = {}) {
  useI18n();
  const { deviceId, missing } = useSettingsDevice(explicitDeviceId);
  if (missing) return null;
  return <DeviceVsCodeTunnel key={deviceId ?? 'local'} deviceId={deviceId ?? null} />;
}

/** What the state reads as, in words (no mark: the tunnel is not a thread, device or environment). */
export function tunnelStateText(status: Pick<VsCodeTunnelStatus, 'state' | 'name'>) {
  switch (status.state) {
    case 'notInstalled': return translate('vscode.stateNotInstalled');
    case 'signedOut': return translate('vscode.stateSignedOut');
    case 'stopped': return translate('vscode.stateStopped');
    case 'starting': return translate('vscode.stateStarting');
    case 'running': return translate('vscode.stateRunning', { value1: status.name ?? '' });
    default: return translate('vscode.stateError');
  }
}

function DeviceVsCodeTunnel({ deviceId }: { deviceId: string | null }) {
  useI18n();
  const resource = useDeviceResource<VsCodeTunnelStatus>(
    deviceId,
    'management/vscode-tunnel',
    () => fetchVsCodeTunnel(deviceId),
  );
  const status = resource.data ?? null;
  const unavailable = resource.error instanceof SyntaxError || (resource.error instanceof ApiError && resource.error.statusCode === 404);
  const [accepted, setAccepted] = useState(false);
  const [busy, setBusy] = useState(false);
  // A failure shows by the control the reader used ('load' by the heading).
  const [actionError, setActionError] = useState<{ at: string; message: string } | null>(null);
  const [signIn, setSignIn] = useState<'github' | 'microsoft' | null>(null);

  const loadError = resource.error && !unavailable
    ? { at: 'load', message: resource.error instanceof Error ? resource.error.message : String(resource.error) }
    : null;
  const error = actionError ?? loadError;

  const { set: setStatusCache } = resource;
  const pending = status?.job?.state === 'running' || status?.state === 'starting';
  useEffect(() => {
    if (!pending) return;
    // Background refreshes keep the last reading on failure (§11).
    const timer = window.setInterval(() => {
      void fetchVsCodeTunnel(deviceId).then(next => setStatusCache(next), () => undefined);
    }, 2000);
    return () => window.clearInterval(timer);
  }, [pending, deviceId, setStatusCache]);

  async function act(action: 'install' | 'start' | 'stop' | 'signOut' | 'uninstall') {
    setBusy(true);
    setActionError(null);
    try {
      const value = await vsCodeTunnelAction(deviceId, action, accepted);
      forgetVsCodeTunnel(deviceId);
      if ('installed' in value) resource.set(value);
      else await resource.reload();
    } catch (failure) {
      setActionError({ at: action, message: failure instanceof Error ? failure.message : String(failure) });
      await resource.reload();
    } finally {
      setBusy(false);
    }
  }

  async function remove() {
    const confirmed = await confirmAsync({
      title: translate('vscode.removeTitle'),
      description: translate('vscode.removeDescription'),
      confirmLabel: translate('vscode.removeConfirm'),
    });
    if (confirmed) await act('uninstall');
  }

  const mark = (at: string) => error?.at === at ? <ErrorMark message={error.message} /> : null;
  const job = status?.job;
  const installing = job?.state === 'running' && job.action === 'install';
  const installFailed = job?.state === 'failed' && job.action === 'install' ? job.error ?? '' : null;

  return (
    <section className="vscode-tunnel-settings settings-section" aria-labelledby="vscode-tunnel-title" data-testid="vscode-tunnel-settings">
      <div className="settings-section-head">
        <div className="settings-section-head-row">
          <h3 id="vscode-tunnel-title" className="settings-section-title flex items-center gap-1">
            {translate('vscode.title')}{mark('load')}
          </h3>
          <button type="button" className={`${button} !w-9 !px-0 max-sm:!w-10`} aria-label={translate('files.refresh')} title={translate('files.refresh')} disabled={busy || resource.refreshing} onClick={() => { setActionError(null); void resource.reload(); }}>
            <RefreshCw data-icon="refresh" aria-hidden="true" className="h-3.5 w-3.5" />
          </button>
        </div>
        {/* A security statement, not help: theme packs may restyle it but not hide it. */}
        <p className="settings-note settings-section-desc">{translate('vscode.securityNote')}</p>
      </div>

      {resource.loading && !status && !unavailable ? <SettingsSkeleton rows={2} /> : null}
      {unavailable ? <p className="text-xs text-[var(--theme-fg-muted)]">{translate('vscode.olderDevice')}</p> : null}
      {status && !status.supported ? <p className="text-xs text-[var(--theme-fg-muted)]">{translate('vscode.unsupported')}</p> : null}

      {status?.supported ? (
        <div className="settings-card">
          <div className="settings-card-body">
          <p role="status" className="flex items-center gap-1 text-sm font-medium" data-testid="vscode-tunnel-state" data-state={status.state}>
            {tunnelStateText(status)}
            {status.state === 'error' && status.error ? <ErrorMark message={status.error} onRetry={() => void act('start')} /> : null}
          </p>

          {!status.installed ? (
            <div className="space-y-3">
              <p className="text-xs leading-5">
                {translate('vscode.licenseIntro')}{' '}
                <a className="underline" href={status.licenseUrl} target="_blank" rel="noopener noreferrer">{translate('vscode.licenseTerms')}</a>
                {' · '}
                <a className="underline" href={status.privacyUrl} target="_blank" rel="noopener noreferrer">{translate('vscode.privacyStatement')}</a>
              </p>
              {status.licenseAcceptedAt ? (
                <p className="text-xs text-[var(--theme-fg-muted)]">{translate('vscode.licenseAccepted', { value1: formatDate(status.licenseAcceptedAt) })}</p>
              ) : (
                <label className="flex min-h-11 items-center gap-3 text-xs">
                  <input type="checkbox" checked={accepted} onChange={event => setAccepted(event.currentTarget.checked)} data-testid="vscode-accept-license" />
                  <span>{translate('vscode.acceptLicense')}</span>
                </label>
              )}
              <span className="flex items-center gap-2">
                <button type="button" className={button} disabled={busy || installing || (!accepted && !status.licenseAcceptedAt)} onClick={() => void act('install')}>
                  <Download size={13} />{installing ? translate('vscode.installing') : translate('vscode.install')}
                </button>
                {mark('install')}
                {installFailed !== null && !installing ? <ErrorMark message={`${translate('vscode.installFailed')}: ${installFailed}`} /> : null}
              </span>
            </div>
          ) : (
            <>
              <dl className="grid grid-cols-[auto_minmax(0,1fr)] items-center gap-x-4 gap-y-1 text-xs">
                <dt className="text-[var(--theme-fg-muted)]">{translate('vscode.version')}</dt>
                <dd>{status.installed.version}</dd>
                <dt className="text-[var(--theme-fg-muted)]">{translate('vscode.checksum')}</dt>
                <dd className="flex min-w-0 items-center gap-1" title={translate('vscode.checksumNote')}>
                  {/* The whole value, wrapped: a checksum is compared, never read in part (§14). */}
                  <code className="min-w-0 break-all font-mono">{status.installed.sha256}</code>
                  <CopyButton value={status.installed.sha256} label={translate('vscode.checksumCopy')} />
                </dd>
              </dl>
              {status.licenseAcceptedAt ? (
                <p className="text-xs text-[var(--theme-fg-muted)]">
                  {translate('vscode.licenseAccepted', { value1: formatDate(status.licenseAcceptedAt) })}{' · '}
                  <a className="underline" href={status.licenseUrl} target="_blank" rel="noopener noreferrer">{translate('vscode.licenseTerms')}</a>
                </p>
              ) : null}

              {status.state === 'signedOut' ? (
                <div className="flex flex-wrap items-center gap-2">
                  {(['github', 'microsoft'] as const).map(provider => (
                    <button key={provider} type="button" className={button} disabled={busy || !status.signInAvailable} onClick={() => setSignIn(provider)}>
                      <LogIn size={13} />{translate(provider === 'github' ? 'vscode.signInGithub' : 'vscode.signInMicrosoft')}
                    </button>
                  ))}
                  {!status.signInAvailable ? (
                    <ErrorMark kind="unavailable" message={translate('vscode.signInNoTerminal', { value1: `code tunnel user login --cli-data-dir "${status.cliDataDir}"` })} />
                  ) : null}
                </div>
              ) : (
                <div className="flex flex-wrap items-center gap-2">
                  {status.state === 'running' && status.url ? (
                    <a className={button} href={status.url} target="_blank" rel="noopener noreferrer" data-testid="vscode-open-tunnel">
                      <ExternalLink size={13} />{translate('vscode.openTunnel')}
                    </a>
                  ) : null}
                  {status.state === 'running' || status.state === 'starting' ? (
                    <button type="button" className={button} disabled={busy} onClick={() => void act('stop')}>
                      <Square size={13} />{translate('vscode.stop')}
                    </button>
                  ) : (
                    <button type="button" className={button} disabled={busy} onClick={() => void act('start')}>
                      <Play size={13} />{translate('vscode.start')}
                    </button>
                  )}
                  {mark('start')}{mark('stop')}
                  <button type="button" className={button} disabled={busy} onClick={() => void act('signOut')}>
                    <LogOut size={13} />{translate('vscode.signOut')}
                  </button>
                  {mark('signOut')}
                </div>
              )}
              {status.account ? (
                <p className="text-xs text-[var(--theme-fg-muted)]">{translate('vscode.signedInWith', { value1: status.account === 'github' ? 'GitHub' : 'Microsoft' })}</p>
              ) : null}
              {status.enabled && status.state !== 'signedOut' ? (
                <p className="settings-hint text-xs text-[var(--theme-fg-muted)]">{translate('vscode.startsWithSupervisor')}</p>
              ) : null}
            </>
          )}
          </div>
          {status.installed ? (
            <div className="settings-form-footer">
              <button type="button" className={button} disabled={busy || installing} onClick={() => void act('install')}>
                <Download size={13} />{installing ? translate('vscode.installing') : translate('vscode.update')}
              </button>
              {mark('install')}
              {installFailed !== null && !installing ? <ErrorMark message={`${translate('vscode.installFailed')}: ${installFailed}`} /> : null}
              <button type="button" className={`${button} !border-[var(--status-danger-border,var(--status-danger-fg))] !text-[var(--status-danger-fg)]`} disabled={busy || installing} onClick={() => void remove()}>
                <Trash2 size={13} />{translate('vscode.remove')}
              </button>
              {mark('uninstall')}
            </div>
          ) : null}
        </div>
      ) : null}

      {signIn && (
        <HarnessSignInDialog
          deviceId={deviceId}
          agentId="vscode-tunnel"
          provider={signIn}
          name={translate('vscode.signInName')}
          onClose={() => {
            setSignIn(null);
            forgetVsCodeTunnel(deviceId);
            void resource.reload();
          }}
        />
      )}
    </section>
  );
}
