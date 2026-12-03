// Import an existing SSH private key (docs/source-control.md#git-identity-keys-and-sign-in).
// The key is pasted or read from a file, sent only through the encrypted device
// channel (`api.importSshKey`), and kept only in this window's state: cleared on
// success, on close and when the window goes away. It is always sent without
// `replace` first: only when the device answers that a key of that type exists
// (`ssh_key_exists`, naming the file in `details.name`) does the window ask,
// naming that key, and then replace it. Nothing is guessed from the pasted text.
import { ErrorMark, confirmAsync } from '@pockymoe/thread-ui';
import { translate, useI18n } from '@pockymoe/thread-ui/i18n';
import { FileUp } from 'lucide-react';
import { useId, useRef, useState, type ChangeEvent, type FormEvent } from 'react';
import type { DeviceSetupApi, GitStateSshKey } from '../../lib/gitStateApi';
import { errorCodeOf, sandboxErrorText } from '../../lib/sandboxApi';
import { FormDialog } from '../FormDialog';
import '../sandboxes/sandboxes.css';

/**
 * A device whose Supervisor predates key import has no such route: it answers
 * 404 (no route) or 405. The Web reaches users before the runtime release
 * reaches every device, so that says to update rather than showing a generic error.
 * A 404 that names another reason (a relay `device_not_found`) is shown as it is.
 */
export function importErrorText(error: unknown) {
  const status = (error as { statusCode?: unknown } | null)?.statusCode;
  const code = errorCodeOf(error);
  if (status === 405 || (status === 404 && (!code || code === 'not_found'))) return translate('sandboxes.importKeyUpdateDevice');
  return sandboxErrorText(error);
}

/** A key type as people say it: ed25519, ECDSA, RSA. */
function keyTypeLabel(type: string) {
  if (type === 'ssh-ed25519') return 'ed25519';
  if (type === 'ssh-rsa') return 'RSA';
  if (type.startsWith('ecdsa-')) return 'ECDSA';
  return type;
}

/** The largest file read as a key; the device refuses more than this too. */
const MAX_KEY_BYTES = 16 * 1024;

export function ImportSshKeyDialog({ deviceId, api, keys, onClose }: {
  deviceId: string;
  api: Pick<DeviceSetupApi, 'importSshKey'>;
  /** The device's keys now: the one an import would replace is named before it is sent. */
  keys: GitStateSshKey[];
  /** `imported` is true once a key is installed. */
  onClose: (imported: boolean) => void;
}) {
  useI18n();
  const [key, setKey] = useState('');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string>();
  const file = useRef<HTMLInputElement>(null);
  const fieldId = useId();
  const noteId = useId();

  const close = async (imported: boolean) => {
    if (busy) return;
    if (!imported && key.trim() && !await confirmAsync({ title: translate('sandboxes.importDiscardTitle'), description: translate('sandboxes.importDiscardBody'), confirmLabel: translate('sandboxes.importDiscard') })) return;
    setKey('');
    onClose(imported);
  };

  /** Ask before replacing the key the device named (`details.name`), or a generic question without a name. */
  const confirmReplace = (name: unknown) => {
    const existing = typeof name === 'string' && /^id_[a-z0-9]+$/.test(name) ? keys.find((k) => k.path?.endsWith(`/${name}.pub`)) : undefined;
    return confirmAsync({
      title: translate('sandboxes.replaceKeyTitle'),
      description: existing
        ? translate('sandboxes.importReplaceBody', { type: keyTypeLabel(existing.type), name: name as string, fingerprint: existing.fingerprint })
        : translate('sandboxes.importReplaceBodyUnknown'),
      confirmLabel: translate('sandboxes.replaceKey'),
      tone: 'danger',
    });
  };

  const submit = async (event: FormEvent) => {
    event.preventDefault();
    if (!key.trim() || busy) return;
    setBusy(true); setError(undefined);
    try {
      try { await api.importSshKey(deviceId, key, false); }
      catch (e) {
        if (errorCodeOf(e) !== 'ssh_key_exists') throw e;
        setBusy(false);
        const details = (e as { payload?: { details?: Record<string, unknown> } }).payload?.details;
        if (!await confirmReplace(details?.name)) return;
        setBusy(true);
        await api.importSshKey(deviceId, key, true);
      }
      setKey('');
      setBusy(false);
      onClose(true);
    } catch (e) {
      setError(importErrorText(e));
      setBusy(false);
    }
  };

  const pick = async (event: ChangeEvent<HTMLInputElement>) => {
    const chosen = event.target.files?.[0];
    event.target.value = '';
    if (!chosen) return;
    setError(undefined);
    if (chosen.size > MAX_KEY_BYTES) { setError(translate('sandboxes.importKeyTooLarge')); return; }
    try { setKey(await chosen.text()); }
    catch { setError(translate('sandboxes.importKeyUnreadable')); }
  };

  return <FormDialog secondary className="sm:!max-w-lg" title={translate('sandboxes.importKeyTitle')} busy={busy} onClose={() => void close(false)}>
    <form className="sandbox-import-key" onSubmit={(e) => void submit(e)} autoComplete="off" data-testid="ssh-key-import">
      <label htmlFor={fieldId}>{translate('sandboxes.importKeyLabel')}</label>
      <textarea id={fieldId} className="relay-input sandbox-import-key-field" value={key} rows={8} autoFocus
        autoComplete="off" autoCorrect="off" autoCapitalize="off" spellCheck={false} data-1p-ignore data-lpignore="true" data-form-type="other"
        placeholder="-----BEGIN OPENSSH PRIVATE KEY-----" aria-describedby={noteId} disabled={busy}
        onChange={(e) => { setKey(e.target.value); setError(undefined); }} />
      <div className="sandbox-actions">
        <button type="button" className="relay-button-secondary min-h-10 px-4 text-sm" disabled={busy} onClick={() => file.current?.click()}>
          <FileUp size={14} aria-hidden />{translate('sandboxes.importKeyFile')}</button>
        <input ref={file} type="file" hidden data-testid="ssh-key-import-file" onChange={(e) => void pick(e)} />
      </div>
      <p id={noteId} className="settings-note">{translate('sandboxes.importKeyNote')}</p>
      <div className="form-dialog-actions">
        {error ? <ErrorMark message={error} /> : null}
        <button type="button" className="relay-button-secondary min-h-10 px-4 text-sm" data-dialog-cancel disabled={busy} onClick={() => void close(false)}>{translate('orgs.cancel')}</button>
        <button type="submit" className="relay-button-primary min-h-10 px-4 text-sm" disabled={busy || !key.trim()}>{translate(busy ? 'sandboxes.importingKey' : 'sandboxes.importKey')}</button>
      </div>
    </form>
  </FormDialog>;
}
