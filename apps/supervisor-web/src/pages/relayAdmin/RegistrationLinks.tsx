// Users › Registration links: one-time links that register one regular
// account. Listed like the users (search, status filter, sortable columns,
// server-side pages); an active link can be copied again from its ⋯ menu,
// which opens the same window that shows a new link.
import { confirmAsync, CopyButton, ErrorMark } from '@pockymoe/thread-ui';
import { translate, useI18n } from '@pockymoe/thread-ui/i18n';
import { Ban, Clock, Copy, Plus, UserCheck } from 'lucide-react';
import { useCallback, useEffect, useMemo, useState } from 'react';
import { FormDialog } from '../../components/FormDialog';
import { ApiError } from '../../lib/api';
import { registrationLinkText as t } from '../../lib/registrationLinkI18n';
import { appUrl } from '../../lib/webBase';
import { adminApi, type RegistrationLink, type RegistrationLinkStatus } from './adminApi';
import { FilterBar, SelectFilter } from './filters';
import { formatDateTime, formatRelative } from './format';
import type { AdminPageProps } from './RelayAdminConsole';
import { AdminTable, useFilterValues, useTableSettings, useUrlSort, type TableColumn } from './table';
import { Badge, Card, errorText, LoadFailure, RowMenu, SearchField, Skeleton, useAdminResource, useDebounced, Pagination, type MenuItem } from './ui';

const PAGE_SIZE = 25;
const FILTER_KEYS = ['status'] as const;
const noLegacyFilter = () => ({});

/** The link a person opens to register. The token stays in the fragment, so it never reaches a server log. */
export function registrationLinkUrl(token: string) {
  const url = new URL(appUrl('/relay-portal'), window.location.origin);
  url.hash = new URLSearchParams({ register: token }).toString();
  return url.href;
}

function linkError(caught: unknown) {
  if (caught instanceof ApiError && caught.payload.code === 'registration_link_not_stored') return t('legacy');
  if (caught instanceof ApiError && caught.payload.code === 'invalid_registration_link') return t('invalid');
  return errorText(caught);
}

/** What the link window shows: a link just created (token known) or one to read again. */
type OpenLink = { id: string; expiresAt: number; created: boolean; token?: string };

export function RegistrationLinks(props: AdminPageProps) {
  useI18n();
  const { refreshKey, onUnauthorized, onLoaded, setParams } = props;
  const values = useFilterValues(props, FILTER_KEYS, noLegacyFilter);
  const urlSort = useUrlSort(props);
  const settings = useTableSettings('registration-links', { urlSort });
  const [text, setText] = useState('');
  const q = useDebounced(text.trim());
  const [page, setPage] = useState(1);
  const query = useMemo(() => ({ q, status: values.status, sort: settings.sort?.key, dir: settings.sort?.dir }), [q, values.status, settings.sort?.key, settings.sort?.dir]);
  const queryKey = JSON.stringify(query);
  useEffect(() => setPage(1), [queryKey]);
  const { data, error, loading, reload } = useAdminResource(
    () => adminApi.registrationLinks({ ...query, page, pageSize: PAGE_SIZE }),
    `${queryKey}:${page}:${refreshKey}`,
    onUnauthorized,
  );
  useEffect(() => {
    if (data) onLoaded();
  }, [data, onLoaded]);
  const [open, setOpen] = useState<OpenLink | null>(null);
  const [creating, setCreating] = useState(false);
  const [createError, setCreateError] = useState<string | null>(null);
  const [rowError, setRowError] = useState<{ id: string; message: string } | null>(null);

  const create = async () => {
    setCreating(true);
    setCreateError(null);
    try {
      const link = await adminApi.createRegistrationLink();
      setOpen({ id: link.id, token: link.token, expiresAt: link.expiresAt, created: true });
      reload();
    } catch (caught) {
      setCreateError(errorText(caught));
    } finally {
      setCreating(false);
    }
  };

  const revoke = async (link: RegistrationLink) => {
    if (!await confirmAsync({ title: t('revoke'), description: t('confirm'), confirmLabel: t('revoke') })) return;
    setRowError(null);
    try {
      await adminApi.revokeRegistrationLink(link.id);
    } catch (caught) {
      setRowError({ id: link.id, message: linkError(caught) });
    } finally {
      reload();
    }
  };

  const menu = (link: RegistrationLink): MenuItem[] => link.status !== 'available' ? [] : [
    ...(link.copyable ? [{ key: 'copy', label: t('copyMenu'), icon: <Copy aria-hidden className="h-4 w-4" />, onSelect: () => setOpen({ id: link.id, expiresAt: link.expiresAt, created: false }) }] : []),
    { key: 'revoke', label: t('revokeMenu'), icon: <Ban aria-hidden className="h-4 w-4" />, danger: true, onSelect: () => void revoke(link) },
  ];
  const rowMenu = (link: RegistrationLink) => {
    const items = menu(link);
    return (
      <span className="admin-inline">
        {rowError?.id === link.id ? <ErrorMark message={rowError.message} /> : null}
        {items.length ? <RowMenu items={items} label={t('rowActions', { id: link.id.slice(0, 8) })} /> : null}
      </span>
    );
  };
  const time = (value: number) => <time dateTime={new Date(value).toISOString()} title={formatDateTime(value)}>{formatDateTime(value)}</time>;
  const columns: Array<TableColumn<RegistrationLink>> = [
    { key: 'link', label: t('link'), hideable: false, width: 200, minWidth: 140, render: (link) => <LinkName link={link} /> },
    { key: 'status', label: translate('admin.status'), sortable: true, width: 130, render: (link) => <LinkStatus status={link.status} /> },
    { key: 'created', label: t('created'), sortable: true, firstDir: 'desc', width: 180, render: (link) => time(link.createdAt) },
    { key: 'expires', label: t('expires'), sortable: true, firstDir: 'desc', width: 180, render: (link) => time(link.expiresAt) },
    { key: 'usedBy', label: t('usedBy'), sortable: true, width: 170, render: (link) => link.username ?? <span className="admin-muted">—</span> },
    { key: 'menu', label: translate('admin.actions'), header: <span className="sr-only">{translate('admin.actions')}</span>, className: 'is-menu', hideable: false, fixed: true, width: 72, render: rowMenu },
  ];
  const filtered = Boolean(values.status || q);
  const counts = data?.counts;
  const statusOption = (value: RegistrationLinkStatus) => ({ value, label: t(value), count: counts?.[value] });
  return (
    <>
      <div className="admin-toolbar">
        <FilterBar active={values.status ? 1 : 0} label={t('filter')} onClear={() => setParams({ status: null })}>
          <SelectFilter
            label={translate('admin.status')}
            onChange={(value) => setParams({ status: value })}
            options={[statusOption('available'), statusOption('used'), statusOption('revoked'), statusOption('expired')]}
            value={values.status}
          />
        </FilterBar>
        <span className="admin-toolbar-end">
          <SearchField label={t('search')} onChange={setText} placeholder={t('search')} value={text} />
          <span className="admin-inline">
            <button className="relay-button-primary" disabled={creating} onClick={() => void create()} type="button">
              <Plus aria-hidden className="mr-1.5 h-4 w-4" />
              {t('create')}
            </button>
            {createError ? <ErrorMark message={createError} /> : null}
          </span>
        </span>
      </div>
      {error && !data ? <LoadFailure message={error} onRetry={reload} /> : null}
      {!data && !error ? <Skeleton lines={6} /> : null}
      {data ? (
        <Card className="admin-table-card">
          <AdminTable
            busy={loading}
            columns={columns}
            empty={filtered ? t('noMatch') : t('empty')}
            id="registration-links"
            label={t('title')}
            phoneRow={(link) => (
              <>
                <span className="admin-two-line">
                  <b><LinkName link={link} /></b>
                  <span>{link.username ?? (link.status === 'available' ? t('expiresRelative', { time: formatRelative(link.expiresAt) }) : t('createdRelative', { time: formatRelative(link.createdAt) }))}</span>
                </span>
                <span className="admin-list-mark">
                  <LinkStatus status={link.status} />
                  {rowMenu(link)}
                </span>
              </>
            )}
            rowKey={(link) => link.id}
            rows={data.items}
            settings={settings}
            total={data.total}
          />
          <Pagination onPage={setPage} page={data.page} pageSize={data.pageSize} total={data.total} />
        </Card>
      ) : null}
      {open ? <LinkWindow link={open} onClose={() => setOpen(null)} onUnauthorized={onUnauthorized} /> : null}
    </>
  );
}

/** The short id, with the reason an active link cannot be copied again. */
function LinkName({ link }: { link: RegistrationLink }) {
  return (
    <span className="admin-link-name">
      <code title={link.id}>{link.id.slice(0, 8)}</code>
      {link.status === 'available' && !link.copyable ? <ErrorMark kind="unavailable" message={t('legacy')} /> : null}
    </span>
  );
}

/** Each state by its own shape and word. */
function LinkStatus({ status }: { status: RegistrationLinkStatus }) {
  useI18n();
  switch (status) {
    case 'available': return <span className="admin-status-ok"><span aria-hidden className="admin-dot-mark" />{t('available')}</span>;
    case 'used': return <Badge icon={<UserCheck aria-hidden className="h-3.5 w-3.5" />} tone="neutral">{t('used')}</Badge>;
    case 'revoked': return <Badge icon={<Ban aria-hidden className="h-3.5 w-3.5" />} tone="neutral">{t('revoked')}</Badge>;
    case 'expired': return <Badge icon={<Clock aria-hidden className="h-3.5 w-3.5" />} tone="neutral">{t('expired')}</Badge>;
  }
}

/** Shows a link with Copy at the bottom: a new one, or an active one read again from the relay. */
function LinkWindow({ link, onClose, onUnauthorized }: { link: OpenLink; onClose: () => void; onUnauthorized: () => void }) {
  useI18n();
  const [token, setToken] = useState(link.token ?? null);
  const [failure, setFailure] = useState<string | null>(null);
  const load = useCallback(async () => {
    setFailure(null);
    try {
      setToken((await adminApi.revealRegistrationLink(link.id)).token);
    } catch (caught) {
      if (caught instanceof ApiError && caught.statusCode === 401) onUnauthorized();
      setFailure(linkError(caught));
    }
  }, [link.id, onUnauthorized]);
  useEffect(() => {
    if (!link.token) void load();
  }, [link.token, load]);
  const url = token ? registrationLinkUrl(token) : null;
  const description = t('validUntil', { time: formatDateTime(link.expiresAt) }) + (link.created ? ` ${t('copyAgainHint')}` : '');
  return (
    <FormDialog description={description} onClose={onClose} secondary title={link.created ? t('createdTitle') : t('linkTitle')}>
      <div className="admin-link-box" aria-busy={!url && !failure ? true : undefined}>
        {url ? <code>{url}</code> : failure ? (
          <span className="admin-inline">
            <span className="admin-muted">{t('unavailable')}</span>
            <ErrorMark message={failure} onRetry={() => void load()} />
          </span>
        ) : <span className="admin-muted">{t('loadingLink')}</span>}
      </div>
      <div className="form-dialog-actions">
        {url ? <CopyButton className="admin-link-copy" label={t('copy')} value={url} /> : (
          <button className="copy-button admin-link-copy" disabled title={t('copy')} type="button"><Copy aria-hidden /></button>
        )}
      </div>
    </FormDialog>
  );
}
