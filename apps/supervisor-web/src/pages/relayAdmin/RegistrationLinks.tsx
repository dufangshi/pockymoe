import { confirmAsync, CopyButton } from '@pockymoe/thread-ui';
import { getLocale } from '@pockymoe/thread-ui/i18n';
import { useState } from 'react';
import { registrationLinkText, registrationLinkWords } from '../../lib/registrationLinkI18n';
import { appUrl } from '../../lib/webBase';
import { adminApi, type RegistrationLink } from './adminApi';
import type { AdminPageProps } from './RelayAdminConsole';
import { Card, errorText, LoadFailure, Skeleton, useAdminResource } from './ui';

export function RegistrationLinks({ refreshKey, onUnauthorized }: AdminPageProps) {
  const { data, error, loading, reload } = useAdminResource(adminApi.registrationLinks, String(refreshKey), onUnauthorized);
  const [newLink, setNewLink] = useState<{ id: string; url: string }>();
  const [busy, setBusy] = useState(false);
  const [actionError, setActionError] = useState<string>();
  const words = registrationLinkWords();
  const date = (value: number) => new Date(value).toLocaleString(getLocale());

  async function create() {
    setBusy(true);
    setActionError(undefined);
    try {
      const { id, token } = await adminApi.createRegistrationLink();
      const url = new URL(appUrl('/relay-portal'), window.location.origin);
      url.hash = new URLSearchParams({ register: token }).toString();
      setNewLink({ id, url: url.href });
      reload();
    } catch (caught) {
      setActionError(errorText(caught));
    } finally {
      setBusy(false);
    }
  }

  async function revoke(link: RegistrationLink) {
    if (!await confirmAsync({ title: words.revoke, description: words.confirm, confirmLabel: words.revoke })) return;
    setBusy(true);
    setActionError(undefined);
    try {
      await adminApi.revokeRegistrationLink(link.id);
      setNewLink((previous) => previous?.id === link.id ? undefined : previous);
    } catch (caught) {
      setActionError(errorText(caught));
    } finally {
      reload();
      setBusy(false);
    }
  }

  return (
    <Card title={registrationLinkText('title')} subtitle={words.hint}>
      <div className="flex flex-wrap items-center gap-3">
        <button className="relay-button-primary" disabled={busy} onClick={() => void create()} type="button">{words.create}</button>
        {newLink && <CopyButton label={words.copy} value={newLink.url} />}
      </div>
      {actionError && <p className="admin-field-hint" role="alert">{actionError}</p>}
      {error && <LoadFailure message={error} onRetry={reload} />}
      {!data && loading && <Skeleton lines={3} />}
      {data?.items.length === 0 && <p className="admin-muted">{words.empty}</p>}
      {data && data.items.length > 0 && (
        <ul className="space-y-2">
          {data.items.map((link) => (
            <li className="admin-setting flex flex-wrap items-center justify-between gap-2" key={link.id}>
              <div className="admin-setting-text">
                <b>{link.username ? `${words[link.status]} · ${link.username}` : words[link.status]} · <code>{link.id.slice(0, 8)}</code></b>
                <span>{words.created} {date(link.createdAt)} · {words.expires} {date(link.expiresAt)}</span>
              </div>
              {link.status === 'available' && <button className="relay-button-secondary" disabled={busy || loading} onClick={() => void revoke(link)} type="button">{words.revoke}</button>}
            </li>
          ))}
        </ul>
      )}
    </Card>
  );
}
