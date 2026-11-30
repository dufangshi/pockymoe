import { useId, useState } from 'react';
import { ErrorMark } from '@pockymoe/thread-ui';
import { translate, useI18n } from '@pockymoe/thread-ui/i18n';
import { saveEnvironmentConnection, type EnvironmentConnectionDto } from '../../lib/environmentApi';
import { environmentText as t, type EnvironmentMessage } from '../../lib/environmentI18n';
import { EnvironmentWindow } from './EnvironmentWindow';
import { GIB, environmentError, positive } from './model';

/** A registry path without tag or digest (the provider's `valid_repository`). */
export function validImageRepository(repository: string) {
  if (!repository || repository.length > 256 || repository.includes('@') || !/^[a-z0-9._/:-]+$/.test(repository)) return false;
  const colon = repository.lastIndexOf(':');
  return colon < 0 || repository.slice(colon).includes('/');
}

export function ConnectionEditor({ connection, deviceId, onClose, onSaved }: {
  connection: EnvironmentConnectionDto | null; deviceId: string | null;
  onClose(): void; onSaved(connection: EnvironmentConnectionDto): void;
}) {
  useI18n();
  const [initial] = useState(() => ({
    name: connection?.name ?? '', baseUrl: connection?.baseUrl ?? '', apiKey: '',
    dokployEnvironmentId: connection?.dokployEnvironmentId ?? '', image: connection?.image ?? '',
    dockerHost: connection?.dockerHost ?? '', allowedRoots: connection?.allowedRoots.join('\n') ?? '',
    allowedEgressHosts: connection?.allowedEgressHosts?.join('\n') ?? '',
    sandboxImageRepositories: connection?.sandboxImageRepositories?.join('\n') ?? '',
    cpu: String(connection?.cpuLimit ?? 1), memory: String((connection?.memoryLimitBytes ?? GIB) / GIB),
    pids: String(connection?.pidsLimit ?? 512), nofile: String(connection?.nofileLimit ?? 1024),
  }));
  const [draft, setDraft] = useState(initial);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [attempted, setAttempted] = useState(false);
  const formId = useId();
  const dirty = Object.keys(initial).some(key => draft[key as keyof typeof draft] !== initial[key as keyof typeof initial]);
  const change = (field: keyof typeof draft, value: string) => { setDraft(current => ({ ...current, [field]: value })); setError(null); };
  const roots = draft.allowedRoots.split('\n').map(value => value.trim()).filter(Boolean);
  const egressHosts = draft.allowedEgressHosts.split('\n').map(value => value.trim().toLowerCase()).filter(Boolean);
  const validEgress = egressHosts.every(host => host.length <= 253 && host.includes('.') && /[a-z]/.test(host) && host.split('.').every(label => /^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?$/.test(label)));
  // Image repositories a sandbox provisioner may deploy besides the published one (docs/sandboxes.md#the-provisioner).
  const imageRepositories = draft.sandboxImageRepositories.split('\n').map(value => value.trim()).filter(Boolean);
  const validRepositories = imageRepositories.length <= 32 && imageRepositories.every(validImageRepository);
  let validUrl = false;
  try { const url = new URL(draft.baseUrl); validUrl = ['http:', 'https:'].includes(url.protocol) && !url.username && !url.password && !url.search && !url.hash; } catch { /* Field validation below. */ }
  const valid = !!draft.name.trim() && validUrl && !!draft.dokployEnvironmentId.trim() && !!draft.image.trim()
    && (!!connection?.configured || !!draft.apiKey) && roots.length > 0 && roots.every(root => root.startsWith('/') && !root.includes('\0'))
    && positive(draft.cpu) && positive(draft.memory) && positive(draft.pids, true) && positive(draft.nofile, true)
    && Number.isSafeInteger(Number(draft.memory) * GIB) && validEgress && validRepositories;
  const save = async () => {
    setAttempted(true);
    if (!valid || busy) return;
    setBusy(true); setError(null);
    try {
      const next = await saveEnvironmentConnection(connection?.id ?? 'new', {
        name: draft.name.trim(), baseUrl: draft.baseUrl.trim(), ...(draft.apiKey ? { apiKey: draft.apiKey } : {}),
        dokployEnvironmentId: draft.dokployEnvironmentId.trim(), image: draft.image.trim(), storageNode: 'local',
        ...(draft.dockerHost.trim() ? { dockerHost: draft.dockerHost.trim() } : {}), allowedRoots: roots,
        allowedEgressHosts: [...new Set(egressHosts)],
        // Only sent when it changed, so saving never touches a list another field did not concern.
        ...(draft.sandboxImageRepositories !== initial.sandboxImageRepositories ? { sandboxImageRepositories: [...new Set(imageRepositories)] } : {}),
        cpuLimit: Number(draft.cpu), memoryLimitBytes: Number(draft.memory) * GIB, pidsLimit: Number(draft.pids), nofileLimit: Number(draft.nofile),
      }, deviceId);
      setDraft(current => ({ ...current, apiKey: '' }));
      onSaved(next);
    } catch (cause) { setError(environmentError(cause)); }
    finally { setBusy(false); }
  };
  const textField = (field: keyof typeof draft, label: EnvironmentMessage, type = 'text', hint?: EnvironmentMessage, wide = false) => {
    const savedSecret = field === 'apiKey' && Boolean(connection?.configured);
    const inputId = `${formId}-${field}`;
    return <div className={`grid min-w-0 gap-[5px] text-[12.5px] text-[var(--theme-fg-soft)]${wide ? ' is-wide' : ''}`}>
      <div className="settings-form-label">
        <label htmlFor={inputId}>{t(label)}</label>
        {savedSecret && <span className="settings-secret-badge">{translate('files.saved_c0ae8f')}</span>}
      </div>
      <input id={inputId} className="relay-input" type={type} value={draft[field]} disabled={busy}
        placeholder={savedSecret ? translate('settings.connApiKeyKeep') : undefined}
        autoComplete={field === 'apiKey' ? 'new-password' : 'off'} spellCheck={false} onChange={event => change(field, event.target.value)} />
      {hint && <small className="env-note">{t(hint)}</small>}
    </div>;
  };
  return <EnvironmentWindow wide title={t(connection ? 'editConnection' : 'addConnection')} dirty={dirty} busy={busy} onClose={onClose}
    footer={close => <div className="env-form-actions">
      {attempted && !valid && <p className="env-validation" role="status">{t('invalidConnection')}</p>}
      {error && <ErrorMark message={error} onRetry={() => void save()} />}
      <button type="button" className="relay-button-secondary" onClick={close} disabled={busy}>{t('cancel')}</button>
      <button type="submit" form={formId} className="relay-button-primary" disabled={busy}>{t(busy ? 'saving' : 'save')}</button>
    </div>}>
    <form id={formId} className="env-form" noValidate onSubmit={event => { event.preventDefault(); void save(); }}>
      <fieldset disabled={busy} className="env-fieldset"><legend>{t('groupDokploy')}</legend>
        {textField('name', 'name')}{textField('baseUrl', 'baseUrl', 'url')}
        {textField('apiKey', 'apiKey', 'password', 'keyHint')}{textField('dokployEnvironmentId', 'dokployEnvironmentId')}
      </fieldset>
      <fieldset disabled={busy} className="env-fieldset"><legend>{t('groupContainer')}</legend>
        {textField('image', 'image', 'text', 'imageHint')}{textField('dockerHost', 'dockerHost')}
      </fieldset>
      <fieldset disabled={busy} className="env-fieldset"><legend>{t('groupAccess')} <span className="env-dim">· {t('localStorage')}</span></legend>
        <label><span>{t('allowedRoots')}</span><textarea className="relay-input" spellCheck={false} value={draft.allowedRoots} onChange={event => change('allowedRoots', event.target.value)} /><small className="env-note">{t('rootsHint')}</small></label>
        <label><span>{t('allowedEgressHosts')}</span><textarea className="relay-input" spellCheck={false} value={draft.allowedEgressHosts} aria-invalid={!validEgress || undefined} onChange={event => change('allowedEgressHosts', event.target.value)} />
          {!validEgress ? <small className="env-validation">{t('egressInvalid')}</small> : <small className="env-note">{t('egressHint')}</small>}</label>
        <label><span>{translate('sandboxes.imageRepositories')}</span><textarea className="relay-input" spellCheck={false} value={draft.sandboxImageRepositories} placeholder="registry.example.com/team/pockymoe-sandbox" aria-invalid={!validRepositories || undefined} onChange={event => change('sandboxImageRepositories', event.target.value)} data-testid="sandbox-image-repositories" />
          {!validRepositories ? <small className="env-validation">{translate('sandboxes.imageRepositoriesInvalid')}</small> : <small className="env-note">{translate('sandboxes.imageRepositoriesHint')}</small>}</label>
      </fieldset>
      <fieldset disabled={busy} className="env-fieldset is-limits"><legend>{t('defaultLimits')}</legend>
        {(['cpu', 'memory', 'pids', 'nofile'] as const).map(field => <label key={field}><span>{t(field)}</span>
          <input type="number" className="relay-input" min={field === 'cpu' || field === 'memory' ? '0.01' : '1'} step={field === 'cpu' || field === 'memory' ? 'any' : '1'} value={draft[field]}
            onChange={event => change(field, event.target.value)} aria-invalid={!positive(draft[field], field === 'pids' || field === 'nofile') || undefined} />
        </label>)}
      </fieldset>
    </form>
  </EnvironmentWindow>;
}
