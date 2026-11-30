import { useId, useState } from 'react';
import { ExternalLink } from 'lucide-react';
import { ErrorMark } from '@pockymoe/thread-ui';
import { useI18n } from '@pockymoe/thread-ui/i18n';
import { connectDokploy, type EnvironmentConnectionDto } from '../../lib/environmentApi';
import { environmentText as et } from '../../lib/environmentI18n';
import { EnvironmentWindow } from './EnvironmentWindow';
import { environmentError } from './model';

/** Minimal one-step connection dialog for a locally detected Dokploy instance. */
export function OneClickConnectDialog({
  localUrl,
  deviceId,
  onClose,
  onConnected,
}: {
  localUrl: string;
  deviceId: string | null | undefined;
  onClose(): void;
  onConnected(connection: EnvironmentConnectionDto): void;
}) {
  const { t } = useI18n();
  const [apiKey, setApiKey] = useState('');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const formId = useId();
  const trimmedUrl = localUrl.replace(/\/+$/, '');
  const profileUrl = /^https?:\/\//.test(trimmedUrl)
    ? `${trimmedUrl}/dashboard/settings/profile`
    : null;
  const canSubmit = apiKey.trim().length > 0 && !busy;

  const submit = async () => {
    if (!canSubmit) return;
    setBusy(true);
    setError(null);
    const submittedKey = apiKey.trim();
    try {
      const connection = await connectDokploy(
        { apiKey: submittedKey, baseUrl: trimmedUrl },
        deviceId,
      );
      setApiKey('');
      onConnected(connection);
    } catch (cause) {
      setError(environmentError(cause, 'operationFailed'));
    } finally {
      setBusy(false);
    }
  };

  return (
    <EnvironmentWindow
      title={t('environments.connect.title')}
      subtitle={t('environments.connect.subtitle', { value1: trimmedUrl })}
      dirty={apiKey.trim().length > 0}
      busy={busy}
      onClose={onClose}
      footer={close => (
        <div className="env-form-actions">
          {error && <ErrorMark message={error} onRetry={() => void submit()} />}
          <button
            type="button"
            className="relay-button-secondary"
            onClick={close}
            disabled={busy}
          >
            {et('cancel')}
          </button>
          <button
            type="submit"
            form={formId}
            className="relay-button-primary"
            disabled={!canSubmit}
          >
            {busy ? t('environments.connect.connecting') : t('environments.connect.submit')}
          </button>
        </div>
      )}
    >
      <form
        id={formId}
        className="env-form env-connect-form"
        noValidate
        onSubmit={event => {
          event.preventDefault();
          void submit();
        }}
      >
        <p className="env-note env-connect-lead">{t('environments.connect.description')}</p>
        <label className="env-connect-field">
          <span className="env-connect-field-head">
            <span>{t('environments.connect.apiKeyLabel')}</span>
            {profileUrl && (
              <a
                className="env-external-link"
                href={profileUrl}
                target="_blank"
                rel="noopener noreferrer"
              >
                {t('environments.connect.createKeyLink')}
                <ExternalLink size={12} aria-hidden="true" />
              </a>
            )}
          </span>
          <input
            className="relay-input"
            type="password"
            autoComplete="new-password"
            spellCheck={false}
            placeholder={t('environments.connect.apiKeyPlaceholder')}
            value={apiKey}
            disabled={busy}
            autoFocus
            onChange={event => {
              setApiKey(event.target.value);
              setError(null);
            }}
          />
          <small className="env-note">{t('environments.connect.apiKeyHint')}</small>
        </label>
      </form>
    </EnvironmentWindow>
  );
}
