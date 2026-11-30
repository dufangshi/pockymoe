import { getLocale, translate } from '@pockymoe/thread-ui/i18n';
import type { Ceiling } from '../../lib/orgProtocol';

export interface ReviewInput {
  device: string; org: string; project: string;
  /** People in the project now, when the reader may see that. */
  memberCount: number | null;
  /** The admins of the verified head, by label. */
  admins: string[];
  scope: 'device' | 'workspace'; workspaces: string[];
  ceiling: Ceiling; requireApproval: boolean; expiresAt: number | null;
  /** The device checks the records itself (bound to the owner's account key). */
  bound: boolean;
  /** Changing an attachment: what it does to approvals. */
  change?: { widens: boolean; approvalsBefore: boolean } | undefined;
}

export interface ReviewLine { id: string; text: string; tone?: 'warn' }

const list = (items: string[]) => new Intl.ListFormat(getLocale(), { style: 'long', type: 'conjunction' }).format(items);

/**
 * The review before "Sign and attach", worded like the device grant review
 * (docs/orgs-and-projects.md#the-web): who gets in (whoever the org's admins
 * add, including themselves), what they reach, and what follows from it.
 */
export function attachReview(input: ReviewInput): ReviewLine[] {
  const where = input.scope === 'device' ? translate('projects.review.whereDevice') : list(input.workspaces);
  const what = translate(input.ceiling.threadAccess === 'read' ? 'projects.review.whatRead'
    : input.ceiling.canCreateThreads ? 'projects.review.whatCreate' : 'projects.review.whatControl', { where });
  const names = { org: input.org, project: input.project, device: input.device, what };
  const lines: ReviewLine[] = [
    { id: 'who', text: input.memberCount === null ? translate('projects.review.who', names) : translate('projects.review.whoCount', { ...names, count: input.memberCount }) },
    { id: 'files', text: translate(input.ceiling.workspaceAccess === 'none' ? 'projects.review.filesNone' : input.ceiling.workspaceAccess === 'read' ? 'projects.review.filesRead' : 'projects.review.filesWrite') },
    { id: 'trust', text: translate('projects.review.trust', { org: input.org, project: input.project, admins: input.admins.length ? list(input.admins) : translate('projects.review.noAdmins') }), tone: 'warn' },
    { id: 'approval', text: translate(input.requireApproval ? 'projects.review.approvalOn' : 'projects.review.approvalOff') },
    { id: 'rules', text: translate('projects.review.rules') },
  ];
  if (input.ceiling.threadAccess === 'control') lines.push({ id: 'control', text: translate('projects.review.control'), tone: 'warn' });
  lines.push({ id: 'org', text: translate('projects.review.oneOrg', { org: input.org }) });
  lines.push({ id: 'expiry', text: input.expiresAt === null ? translate('projects.review.noExpiry')
    : translate('projects.review.expiry', { date: new Date(input.expiresAt).toLocaleString(getLocale(), { dateStyle: 'medium', timeStyle: 'short' }) }) });
  if (!input.bound) lines.push({ id: 'unbound', text: translate('projects.review.unbound'), tone: 'warn' });
  if (input.change?.widens && input.requireApproval && input.change.approvalsBefore) lines.push({ id: 'reapprove', text: translate('projects.review.reapprove'), tone: 'warn' });
  return lines;
}
