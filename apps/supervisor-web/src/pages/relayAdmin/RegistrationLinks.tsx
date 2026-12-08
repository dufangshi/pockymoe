import { confirmAsync, CopyButton } from '@pockymoe/thread-ui';
import { getLocale } from '@pockymoe/thread-ui/i18n';
import { useState } from 'react';
import { appUrl } from '../../lib/webBase';
import { adminApi, type RegistrationLink } from './adminApi';
import type { AdminPageProps } from './RelayAdminConsole';
import { Card, errorText, LoadFailure, Skeleton, useAdminResource } from './ui';

export function registrationLinksLabel() {
  return getLocale().startsWith('zh') ? '注册链接' : 'Registration links';
}

export function RegistrationLinks({ refreshKey, onUnauthorized }: AdminPageProps) {
  const { data, error, loading, reload } = useAdminResource(adminApi.registrationLinks, String(refreshKey), onUnauthorized);
  const [newLink, setNewLink] = useState<{ id: string; url: string }>();
  const [busy, setBusy] = useState(false);
  const [actionError, setActionError] = useState<string>();
  const zh = getLocale().startsWith('zh');
  const words = zh
    ? { create: '生成注册链接', copy: '复制注册链接', hint: '每条链接有效 24 小时，仅能注册一个普通账号。', empty: '还没有注册链接。', available: '未使用', used: '已使用', revoked: '已撤销', expired: '已过期', revoke: '撤销链接', confirm: '撤销后，收到链接的人将无法用它注册。', created: '创建于', expires: '到期于' }
    : { create: 'Create registration link', copy: 'Copy registration link', hint: 'Each link is valid for 24 hours and creates one regular account.', empty: 'No registration links yet.', available: 'Unused', used: 'Used', revoked: 'Revoked', expired: 'Expired', revoke: 'Revoke link', confirm: 'Anyone with this link will lose the ability to register with it.', created: 'Created', expires: 'Expires' };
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
    <Card title={registrationLinksLabel()} subtitle={words.hint}>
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
