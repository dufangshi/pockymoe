import type { AuthSessionDto } from '@pockymoe/shared';
import { translate, useI18n } from '@pockymoe/thread-ui/i18n';
import { confirmAsync, ErrorMark } from '@pockymoe/thread-ui';
import { type FormEvent, useState } from 'react';

import { ApiError, fetchAuthSession, relayModeActive, removeLocalPasscode, setLocalPasscode } from '../lib/api';
import { preferencesText } from '../lib/preferencesI18n';
import { useDeviceResource } from '../lib/useDeviceResource';

/**
 * The optional passcode of a Supervisor in local mode. It starts open; the owner
 * can require a passcode here so others on the network cannot just walk in.
 */
export function LocalPasscodeSettings() {
  useI18n();
  const relay = relayModeActive();
  const resource = useDeviceResource<AuthSessionDto>(
    null,
    'auth/session',
    fetchAuthSession,
    { enabled: !relay },
  );
  const session = resource.data ?? null;
  const [draft, setDraft] = useState('');
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  // A too-short draft is a hint of the field being typed; a refusal is a mark.
  const [tooShort, setTooShort] = useState(false);

  if (!session || session.mode !== 'local') return null;
  const enabled = session.passcode === true;

  async function run(work: () => Promise<void>, done: string) {
    setBusy(true); setError(null); setTooShort(false); setMessage(null);
    try { await work(); setDraft(''); setMessage(done); }
    catch (caught) { setError(caught instanceof ApiError ? caught.payload.message : translate('auth.unableToSignIn')); }
    finally { setBusy(false); }
  }

  function save(event: FormEvent) {
    event.preventDefault();
    if ([...draft].length < 4) { setError(null); setTooShort(true); return; }
    void run(async () => {
      const result = await setLocalPasscode(draft);
      resource.set(result.session);
    }, translate('settings.passcodeSaved'));
  }

  async function disable() {
    if (!(await confirmAsync({ title: translate('settings.passcodeDisableTitle'), description: translate('settings.passcodeDisableConfirm'), confirmLabel: translate('settings.passcodeDisableAction') }))) return;
    void run(async () => { resource.set(await removeLocalPasscode()); }, translate('settings.passcodeRemoved'));
  }

  return (
    <section className="local-passcode-settings settings-section" aria-labelledby="local-passcode-title">
      <div className="settings-section-head">
        <h3 className="settings-section-title" id="local-passcode-title">{translate('settings.passcodeTitle')}</h3>
        <p className="settings-section-desc">
          {translate(enabled ? 'settings.passcodeOnDescription' : 'settings.passcodeOffDescription')}
        </p>
      </div>
      <form className="settings-card" onSubmit={save}>
        <div className="settings-card-body">
          <div className="settings-form-field">
            <div className="settings-form-label">
              <label htmlFor="local-passcode-input">{translate(enabled ? 'settings.passcodeNewLabel' : 'settings.passcodeLabel')}</label>
              {enabled && <span className="settings-secret-badge">{translate('files.saved_c0ae8f')}</span>}
            </div>
            <input
              id="local-passcode-input"
              autoComplete="new-password"
              className="host-input h-10 w-full rounded-md border px-3 text-sm"
              disabled={busy}
              aria-describedby="local-passcode-rule"
              aria-invalid={tooShort || undefined}
              onChange={event => { setDraft(event.target.value); setError(null); setTooShort(false); }}
              type="password"
              value={draft}
            />
          </div>
          {/* The rule is shown before it is broken; a too-short submit turns the same line red (§11). */}
          <p id="local-passcode-rule" className={`text-xs ${tooShort ? 'text-[var(--status-danger-fg)]' : 'settings-note text-[var(--theme-fg-muted)]'}`} role={tooShort ? 'alert' : undefined}>
            {tooShort ? translate('settings.passcodeTooShort') : preferencesText('passcodeMinimum')}
          </p>
          {enabled && <p className="settings-note text-xs text-[var(--theme-fg-muted)]">{translate('settings.passcodeForgot')}</p>}
        </div>
        <div className="settings-form-footer">
          {message && <span className="settings-form-footer-note is-success" role="status">{message}</span>}
          {error && <ErrorMark message={error} />}
          {enabled && (
            <button className="host-secondary-button min-h-9 rounded-md border px-3 text-xs font-medium transition disabled:cursor-not-allowed disabled:opacity-50" disabled={busy} onClick={disable} type="button">
              {translate('settings.passcodeDisable')}
            </button>
          )}
          <button className="relay-button-primary min-h-9 rounded-md px-4" disabled={busy || !draft} type="submit">
            {translate(enabled ? 'settings.passcodeChange' : 'settings.passcodeEnable')}
          </button>
        </div>
      </form>
    </section>
  );
}
