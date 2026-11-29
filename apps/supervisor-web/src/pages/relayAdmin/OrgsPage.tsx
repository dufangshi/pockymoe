// Organizations, for the relay operator: list them, create one naming its
// first admin, disable and enable. The operator has no account key and signs
// nothing: the named admin signs the first admin list in their own browser
// (docs/orgs-and-projects.md#creating-an-org, docs/relay-admin.md#organizations).
import { confirmAsync, ErrorMark } from '@pockymoe/thread-ui';
import { translate, useI18n } from '@pockymoe/thread-ui/i18n';
import { Ban, Building2, CircleCheck, Plus } from 'lucide-react';
import { useEffect, useMemo, useState, type FormEvent } from 'react';
import { FormDialog } from '../../components/FormDialog';
import { adminApi } from './adminApi';
import { formatCount, formatDate, formatDateTime, formatRelative } from './format';
import type { AdminPageProps } from './RelayAdminConsole';
import type { AdminOrg } from './types';
import { AdminTable, useTableSettings, useUrlSort, type TableColumn } from './table';
import { Badge, Card, errorText, LoadFailure, Pagination, RowMenu, SearchField, Skeleton, useAdminResource, useDebounced } from './ui';

const PAGE_SIZE = 25;

export function orgStateLabel(state: AdminOrg['state']) {
  switch (state) {
    case 'awaitingGenesis': return translate('orgs.stateAwaitingGenesis');
    case 'frozen': return translate('orgs.stateFrozen');
    case 'closed': return translate('orgs.stateClosed');
    case 'disabled': return translate('orgs.stateDisabled');
    default: return translate('orgsAdmin.stateActive');
  }
}
const stateTone = (state: AdminOrg['state']) => state === 'active' ? 'success' : state === 'awaitingGenesis' ? 'info' : state === 'closed' ? 'neutral' : 'warning';

function CreateOrgDialog({ onClose, onCreated }: { onClose: () => void; onCreated: () => void }) {
  useI18n();
  const [name, setName] = useState('');
  const [firstAdmin, setFirstAdmin] = useState('');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string>();
  const valid = name.trim().length > 0 && [...name.trim()].length <= 80 && firstAdmin.trim().length > 0;
  const submit = (event: FormEvent) => {
    event.preventDefault();
    if (!valid) return;
    setBusy(true); setError(undefined);
    void adminApi.createOrg({ name: name.trim(), firstAdmin: firstAdmin.trim() }).then(() => { onCreated(); onClose(); })
      .catch((caught: unknown) => { setError(errorText(caught)); setBusy(false); });
  };
  return <FormDialog secondary className="sm:!max-w-lg" title={translate('orgsAdmin.createTitle')} description={translate('orgsAdmin.createLead')} onClose={onClose} busy={busy}>
    <form className="admin-form" onSubmit={submit} data-testid="admin-create-org">
      <label>{translate('orgsAdmin.name')}<input className="relay-input" autoFocus value={name} maxLength={80} onChange={(event) => setName(event.target.value)} /></label>
      <label>{translate('orgsAdmin.firstAdmin')}<input className="relay-input" value={firstAdmin} placeholder={translate('orgsAdmin.firstAdminPlaceholder')} autoComplete="off" onChange={(event) => setFirstAdmin(event.target.value)} /></label>
      <p className="settings-note">{translate('orgsAdmin.firstAdminNote')}</p>
      <div className="form-dialog-actions">
        <button type="button" className="relay-button-secondary min-h-10 px-4 text-sm" data-dialog-cancel disabled={busy} onClick={onClose}>{translate('orgs.cancel')}</button>
        {error ? <ErrorMark message={error} /> : null}
        <button type="submit" className="relay-button-primary min-h-10 px-4 text-sm" disabled={!valid || busy}>{translate('orgsAdmin.create')}</button>
      </div>
    </form>
  </FormDialog>;
}

export function OrgsPage(props: AdminPageProps) {
  useI18n();
  const { refreshKey, onLoaded, onUnauthorized } = props;
  const urlSort = useUrlSort(props);
  const settings = useTableSettings('orgs', { urlSort });
  const [text, setText] = useState('');
  const q = useDebounced(text.trim());
  const [page, setPage] = useState(1);
  const [creating, setCreating] = useState(false);
  const query = useMemo(() => ({ q, sort: settings.sort?.key, dir: settings.sort?.dir }), [q, settings.sort?.key, settings.sort?.dir]);
  const queryKey = JSON.stringify(query);
  useEffect(() => setPage(1), [queryKey]);
  const { data, error, loading, reload } = useAdminResource(() => adminApi.orgs({ ...query, page, pageSize: PAGE_SIZE }), `${queryKey}:${page}:${refreshKey}`, onUnauthorized);
  useEffect(() => { if (data) onLoaded(); }, [data, onLoaded]);
  const [failure, setFailure] = useState<{ id: string; message: string } | null>(null);
  const toggle = async (org: AdminOrg) => {
    const disable = !org.disabledAt;
    const confirmed = await confirmAsync({
      title: translate(disable ? 'orgsAdmin.disableTitle' : 'orgsAdmin.enableTitle', { org: org.name }),
      description: translate(disable ? 'orgsAdmin.disableBody' : 'orgsAdmin.enableBody'),
      confirmLabel: translate(disable ? 'orgsAdmin.disable' : 'orgsAdmin.enable'),
      tone: disable ? 'danger' : 'primary',
    });
    if (!confirmed) return;
    setFailure(null);
    try { await adminApi.setOrgDisabled(org.id, disable); reload(); props.onChanged(); }
    catch (caught) { setFailure({ id: org.id, message: errorText(caught) }); }
  };
  const menu = (org: AdminOrg) => <span className="admin-inline">
    <RowMenu label={translate('orgsAdmin.actionsFor', { org: org.name })} items={[org.disabledAt
      ? { key: 'enable', label: translate('orgsAdmin.enable'), icon: <CircleCheck aria-hidden className="h-4 w-4" />, onSelect: () => void toggle(org) }
      : { key: 'disable', label: translate('orgsAdmin.disable'), icon: <Ban aria-hidden className="h-4 w-4" />, danger: true, onSelect: () => void toggle(org) }]} />
    {failure?.id === org.id ? <ErrorMark message={failure.message} /> : null}
  </span>;
  const person = (org: AdminOrg) => org.firstAdminUserId ? <button className="admin-text-link" type="button" onClick={() => props.go('users', { id: org.firstAdminUserId })}>{org.firstAdminUsername ?? org.firstAdminUserId}</button> : <span className="admin-muted">—</span>;
  const columns: Array<TableColumn<AdminOrg>> = [
    { key: 'name', label: translate('orgsAdmin.name'), sortable: true, hideable: false, width: 220, render: (org) => <span className="admin-scope"><Building2 aria-hidden className="h-4 w-4" /><span className="admin-truncate" title={org.name}>{org.name}</span></span> },
    { key: 'state', label: translate('orgsAdmin.state'), width: 220, render: (org) => <Badge tone={stateTone(org.state)}>{orgStateLabel(org.state)}{org.state === 'frozen' && org.frozenAtRevision ? ` · ${translate('orgsAdmin.atRevision', { revision: org.frozenAtRevision })}` : ''}</Badge> },
    { key: 'firstAdmin', label: translate('orgsAdmin.firstAdmin'), width: 150, render: person },
    { key: 'members', label: translate('orgsAdmin.members'), sortable: true, firstDir: 'desc', numeric: true, width: 100, render: (org) => formatCount(org.memberCount) },
    { key: 'admins', label: translate('orgsAdmin.admins'), numeric: true, width: 90, render: (org) => formatCount(org.adminCount) },
    { key: 'projects', label: translate('orgsAdmin.projects'), numeric: true, width: 100, render: (org) => formatCount(org.projectCount) },
    { key: 'invitations', label: translate('orgsAdmin.invitations'), numeric: true, defaultHidden: true, width: 110, render: (org) => formatCount(org.pendingInvitations) },
    { key: 'revision', label: translate('orgsAdmin.revision'), numeric: true, defaultHidden: true, width: 100, render: (org) => org.rosterRevision || '—' },
    { key: 'lastActive', label: translate('orgsAdmin.lastActive'), sortable: true, firstDir: 'desc', width: 150, render: (org) => org.lastActiveAt ? <span title={formatDateTime(org.lastActiveAt)}>{formatRelative(org.lastActiveAt)}</span> : <span className="admin-muted">—</span> },
    { key: 'created', label: translate('orgsAdmin.created'), sortable: true, firstDir: 'desc', width: 130, render: (org) => <time dateTime={org.createdAt} title={formatDateTime(org.createdAt)}>{formatDate(org.createdAt)}</time> },
    { key: 'menu', label: translate('admin.actions'), header: <span className="sr-only">{translate('admin.actions')}</span>, className: 'is-menu', hideable: false, fixed: true, width: 64, render: menu },
  ];
  return <div className="admin-page" data-testid="admin-orgs">
    <div className="admin-toolbar">
      <SearchField label={translate('orgsAdmin.search')} onChange={setText} placeholder={translate('orgsAdmin.search')} value={text} />
      <button type="button" className="relay-button-primary inline-flex min-h-10 items-center gap-2 px-3 text-sm" onClick={() => setCreating(true)}><Plus aria-hidden className="h-4 w-4" />{translate('orgsAdmin.create')}</button>
    </div>
    {error && !data ? <LoadFailure message={error} onRetry={reload} /> : null}
    {!data && !error ? <Skeleton lines={6} /> : null}
    {data ? <Card className="admin-table-card">
      <AdminTable busy={loading} columns={columns} empty={translate('orgsAdmin.empty')} grow="name" id="orgs" label={translate('orgsAdmin.title')}
        phoneRow={(org) => <>
          <span className="admin-scope-icon"><Building2 aria-hidden className="h-4 w-4" /></span>
          <span className="admin-two-line">
            <b>{org.name}</b>
            <span>{orgStateLabel(org.state)} · {org.firstAdminUsername ?? '—'} · {translate('orgsAdmin.membersCell', { members: formatCount(org.memberCount), admins: formatCount(org.adminCount) })}</span>
          </span>
          {menu(org)}
        </>}
        rowKey={(org) => org.id} rows={data.items} settings={settings} total={data.total} />
      <Pagination onPage={setPage} page={data.page} pageSize={data.pageSize} total={data.total} />
    </Card> : null}
    <p className="admin-footnote">{translate('orgsAdmin.footnote')}</p>
    {creating ? <CreateOrgDialog onClose={() => setCreating(false)} onCreated={() => { reload(); props.onChanged(); }} /> : null}
  </div>;
}
