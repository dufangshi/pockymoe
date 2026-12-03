// What a sandbox window's review step says before anything is signed
// (design §6, worded like the attach review in attachReview.ts).
import { getLocale, translate } from '@pockymoe/thread-ui/i18n';
import type { Ceiling, SandboxPreset, SandboxPrivilegeProfile } from '../../lib/orgProtocol';
import type { ReviewLine } from '../projects/attachReview';
import { sizeLabel } from './parts';
import { sandboxSpec, type ReassignBase, type SandboxCaps } from '../../lib/sandboxActions';

const list = (items: string[]) => new Intl.ListFormat(getLocale(), { style: 'long', type: 'conjunction' }).format(items);

export interface CreateReviewInput {
  name: string; assignee: string; org: string;
  projects: { name: string; ceiling: Ceiling; requireApproval: boolean }[];
  preset: SandboxPreset; image: string;
  profile?: SandboxPrivilegeProfile; allowTun?: boolean;
  /** The connection's caps, where known: the size is signed within them. */
  caps?: SandboxCaps | null;
  provisioner: string; connection: string;
}

function profileReviewLine(profile?: SandboxPrivilegeProfile, allowTun?: boolean): ReviewLine {
  const effective = profile ?? 'standard';
  if (effective === 'locked') return { id: 'profile', text: translate('sandboxes.review.profileLocked') };
  if (allowTun) return { id: 'profile', text: translate('sandboxes.review.profileStandardTun'), tone: 'warn' };
  return { id: 'profile', text: translate('sandboxes.review.profileStandard') };
}

/** The ceiling as one of the two choices the window offers. */
export const accessKind = (c: Ceiling) => c.threadAccess === 'control' ? 'work' : 'view';

export function createReview(input: CreateReviewInput): ReviewLine[] {
  const lines: ReviewLine[] = [
    { id: 'who', text: translate('sandboxes.review.who', { assignee: input.assignee, name: input.name }) },
  ];
  if (!input.projects.length) lines.push({ id: 'projects', text: translate('sandboxes.review.noProjects', { assignee: input.assignee }) });
  for (const p of input.projects) {
    const access = translate(accessKind(p.ceiling) === 'work'
      ? p.ceiling.canCreateThreads ? 'sandboxes.review.projectWorkCreate' : 'sandboxes.review.projectWork'
      : 'sandboxes.review.projectView', { project: p.name });
    lines.push({ id: `project:${p.name}`, text: p.requireApproval ? `${access} ${translate('sandboxes.review.projectApproval', { assignee: input.assignee })}` : access });
  }
  lines.push({ id: 'size', text: translate('sandboxes.review.size', { size: sizeLabel(sandboxSpec(input.preset, '', input.caps)), provisioner: input.provisioner, connection: input.connection }) });
  lines.push(profileReviewLine(input.profile, input.allowTun));
  lines.push({ id: 'image', text: translate('sandboxes.review.image', { image: input.image }) });
  lines.push({ id: 'authority', text: translate('sandboxes.localAuthority'), tone: 'warn' });
  lines.push({ id: 'admins', text: translate('sandboxes.review.admins', { org: input.org }) });
  lines.push({ id: 'setup', text: translate('sandboxes.review.setup', { assignee: input.assignee }) });
  return lines;
}

export function reassignReview(input: { name: string; from: string | null; to: string; keepWorkspace: boolean; handOff: boolean }): ReviewLine[] {
  const lines: ReviewLine[] = [
    { id: 'who', text: translate('sandboxes.review.reassignWho', { name: input.name, to: input.to }) },
    { id: 'fresh', text: translate('sandboxes.review.fresh', { from: input.from ?? translate('orgs.someone') }) },
    { id: 'workspace', text: translate(input.keepWorkspace ? 'sandboxes.review.keepRepositories' : 'sandboxes.review.dropRepositories'), ...(input.keepWorkspace ? { tone: 'warn' as const } : {}) },
    { id: 'access', text: translate(input.handOff ? 'sandboxes.review.handOffAccess' : 'sandboxes.review.reassignAccess', { from: input.from ?? translate('orgs.someone') }) },
    { id: 'setup', text: translate('sandboxes.review.setup', { assignee: input.to }) },
  ];
  return lines;
}

export const listNames = list;

/**
 * What the next revision keeps from the base it signs over: its projects with
 * their access, size and image, and a warning when only the signatures of that
 * base verify (its signing admin has left; design review #1).
 */
export function baseReview(base: ReassignBase, projectNames: Record<string, string>): ReviewLine[] {
  const head = base.head;
  const lines: ReviewLine[] = [];
  if (base.source === 'signatures') lines.push({ id: 'base', text: translate('sandboxes.review.baseUnverified'), tone: 'warn' });
  if (!head.projects.length) lines.push({ id: 'base-projects', text: translate('sandboxes.review.baseNoProjects') });
  for (const p of head.projects) {
    const name = projectNames[p.projectId] ?? p.projectId.slice(0, 8);
    lines.push({ id: `base-project:${p.projectId}`, text: translate(accessKind(p.ceiling) === 'work'
      ? p.ceiling.canCreateThreads ? 'sandboxes.review.projectWorkCreate' : 'sandboxes.review.projectWork' : 'sandboxes.review.projectView', { project: name }) });
  }
  if (head.spec) {
    lines.push({ id: 'base-size', text: translate('sandboxes.review.baseSize', { size: sizeLabel(head.spec) }) });
    if (head.spec.profile !== undefined) lines.push(profileReviewLine(head.spec.profile, head.spec.allowTun));
    lines.push({ id: 'base-image', text: translate('sandboxes.review.image', { image: head.spec.image }) });
  }
  return lines;
}
