import { ErrorMark, formatRelativeTime, useVisibleClock } from '@pockymoe/thread-ui';
import { translate, useI18n, type TranslationKey } from '@pockymoe/thread-ui/i18n';
import { Box, FolderKanban, Monitor, Shield, Users } from 'lucide-react';
import { useCallback, useEffect, useMemo, useState } from 'react';
import { orgApi, orgErrorText, ORGS_CHANGED, type AuditItem } from '../../lib/orgApi';
import { UserAvatar } from './parts';
import type { OrgData } from './useOrgs';

type ActivityCategory = 'all' | 'members' | 'devices' | 'sandboxes' | 'projects';

const EVENTS = new Set([
  'org.created', 'org.updated', 'org.disabled', 'org.enabled', 'org.closed',
  'roster.genesis', 'roster.revision', 'roster.fork',
  'invitation.sent', 'invitation.accepted', 'invitation.declined', 'invitation.cancelled', 'invitation.approved',
  'member.added', 'member.removed', 'member.left', 'member.key_confirmed',
  'project.created', 'project.renamed', 'project.closed', 'project.member_added', 'project.member_role_changed', 'project.member_removed',
  'revocation.stored', 'attachment.created', 'attachment.changed', 'attachment.detached', 'attachment.approved',
  'org_device.added', 'org_device.updated', 'org_device.policy_updated', 'org_device.removed',
  'sandbox.created', 'sandbox.reassigned', 'sandbox.closed', 'sandbox.deleted',
  'provisioner.designated', 'provisioner.removed',
  'channel.opened', 'channel.revoked',
]);

function eventCategory(event: string): Exclude<ActivityCategory, 'all'> {
  if (event.startsWith('org_device.') || event.startsWith('attachment.')) return 'devices';
  if (event.startsWith('sandbox.') || event.startsWith('provisioner.')) return 'sandboxes';
  if (event.startsWith('project.') || event.startsWith('channel.')) return 'projects';
  return 'members';
}

function CategoryIcon({ event }: { event: string }) {
  const cat = eventCategory(event);
  if (cat === 'devices') return <Monitor size={14} aria-hidden />;
  if (cat === 'sandboxes') return <Box size={14} aria-hidden />;
  if (cat === 'projects') return <FolderKanban size={14} aria-hidden />;
  if (event.startsWith('roster.') || event.startsWith('org.') || event.startsWith('revocation.')) return <Shield size={14} aria-hidden />;
  return <Users size={14} aria-hidden />;
}

/** One audit entry in words; names come from the member list (the audit holds IDs only). */
export function auditText(item: AuditItem, data: Pick<OrgData, 'members' | 'projects'>) {
  const user = (id: unknown) => typeof id === 'string' ? data.members.find((m) => m.userId === id)?.username ?? translate('orgs.someone') : translate('orgs.someone');
  const project = (id: unknown) => typeof id === 'string' ? data.projects.find((p) => p.id === id)?.name ?? translate('orgs.aProject') : translate('orgs.aProject');
  const d = item.detail ?? {};
  const actor = item.actorUsername ?? translate('orgs.someone');
  const names = (ids: unknown) => Array.isArray(ids) ? ids.map(user).join(', ') : '';
  const values: Record<string, string | number> = {
    actor, subject: item.event.startsWith('member.') ? user(item.subject) : project(item.subject),
    member: user(d.userId), role: typeof d.role === 'string' ? translate(d.role === 'contributor' ? 'orgs.contributor' : d.role === 'viewer' ? 'orgs.viewer' : d.role === 'admin' ? 'orgs.roleAdmin' : 'orgs.roleMember') : '',
    revision: typeof d.revision === 'number' ? d.revision : Number(item.subject ?? 0),
    added: names(d.addedAdmins), removed: names(d.removedAdmins), kind: typeof d.kind === 'string' ? d.kind : '',
    project: project(d.projectId ?? item.subject),
  };
  let key = EVENTS.has(item.event) ? `orgs.audit.${item.event.replace(/\./g, '_')}` : 'orgs.audit.other';
  if (item.event === 'roster.revision') key = values.added && values.removed ? 'orgs.audit.roster_changed' : values.added ? 'orgs.audit.roster_added' : values.removed ? 'orgs.audit.roster_removed' : key;
  if (item.event === 'project.member_added' && d.self) key = 'orgs.audit.project_member_self';
  if (item.event === 'project.member_role_changed' && d.previousRole === d.role) key = 'orgs.audit.project_member_resigned';
  return translate(key as TranslationKey, { ...values, event: item.event });
}

export function ActivityTab({ data }: { data: OrgData }) {
  const { locale } = useI18n();
  const [items, setItems] = useState<AuditItem[] | null>(null);
  const [category, setCategory] = useState<ActivityCategory>('all');
  const [more, setMore] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [revision, setRevision] = useState(0);
  // Relative times move on every minute while the list is on screen (ui-principles §7).
  const now = useVisibleClock(true, 60_000);
  const reload = useCallback(() => setRevision((r) => r + 1), []);
  useEffect(() => { window.addEventListener(ORGS_CHANGED, reload); return () => window.removeEventListener(ORGS_CHANGED, reload); }, [reload]);
  useEffect(() => {
    let active = true;
    orgApi.audit(data.org.id).then((next) => { if (active) { setItems(next.items); setMore(next.items.length >= 100); setError(null); } })
      .catch((e: unknown) => { if (active) setError(orgErrorText(e)); });
    return () => { active = false; };
  }, [data.org.id, revision]);
  const loadMore = () => {
    const last = items?.at(-1);
    if (!last) return;
    void orgApi.audit(data.org.id, last.id).then((next) => { setItems((current) => [...(current ?? []), ...next.items]); setMore(next.items.length >= 100); })
      .catch((e: unknown) => setError(orgErrorText(e)));
  };
  const filtered = useMemo(() => {
    if (!items) return [];
    if (category === 'all') return items;
    return items.filter((item) => eventCategory(item.event) === category);
  }, [items, category]);

  if (!items) return error ? <p className="orgs-note">{translate('orgs.unavailable')}<ErrorMark message={error} onRetry={reload} /></p> : <div className="product-skeleton h-24 w-full" role="status" aria-busy="true" />;
  const format = new Intl.DateTimeFormat(locale, { dateStyle: 'medium', timeStyle: 'short' });
  const filters: { id: ActivityCategory; label: TranslationKey }[] = [
    { id: 'all', label: 'orgs.activity.filterAll' },
    { id: 'members', label: 'orgs.activity.filterMembers' },
    { id: 'devices', label: 'orgs.activity.filterDevices' },
    { id: 'sandboxes', label: 'orgs.activity.filterSandboxes' },
    { id: 'projects', label: 'orgs.activity.filterProjects' },
  ];

  return <div className="orgs-tab" data-testid="org-activity-tab">
    <div className="orgs-toolbar">
      <div className="orgs-toolbar-left">
        <span className="product-segmented is-compact" role="radiogroup" aria-label={translate('orgs.tabActivity')}>
          {filters.map((f) => (
            <button key={f.id} type="button" role="radio" className="product-segment" aria-checked={category === f.id} onClick={() => setCategory(f.id)}>
              {translate(f.label)}
            </button>
          ))}
        </span>
      </div>
      <p className="orgs-muted">{translate('orgs.activityLead')}</p>
    </div>

    {filtered.length > 0 ? (
      <ol className="orgs-timeline">
        {filtered.map((item) => (
          <li key={item.id} className="orgs-timeline-item" data-event={item.event}>
            <UserAvatar name={item.actorUsername ?? 'S'} size="sm" />
            <span className="orgs-timeline-cat"><CategoryIcon event={item.event} /></span>
            <div className="orgs-timeline-body">
              <span className="orgs-timeline-text">{auditText(item, data)}</span>
            </div>
            <time className="orgs-timeline-time" dateTime={item.at} title={format.format(new Date(item.at))}>{formatRelativeTime(item.at, now)}</time>
          </li>
        ))}
      </ol>
    ) : (
      <div className="orgs-empty-card">
        <Shield size={24} aria-hidden />
        <p>{translate(items.length > 0 ? 'orgs.activity.noMatches' : 'orgs.noActivity')}</p>
      </div>
    )}

    {more ? (
      <div className="orgs-actions">
        <button type="button" className="relay-button-secondary min-h-10 px-3 text-sm" onClick={loadMore}>{translate('orgs.loadMore')}</button>
        {error ? <ErrorMark message={error} /> : null}
      </div>
    ) : null}
  </div>;
}
