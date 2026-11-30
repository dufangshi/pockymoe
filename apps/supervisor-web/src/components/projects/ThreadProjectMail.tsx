// Project mail in the owner's thread view (docs/orgs-and-projects.md#in-the-inbox):
// what other accounts' threads left in this thread's inbox through a project.
// It never starts a turn and its text never enters a prompt, so its owner
// sees it here: attributed to the project, the sender and the device, marked
// when the device could not verify the sender, and always as plain text.
import type { RelayEffectiveAccessDto } from '@pockymoe/shared';
import { CopyButton } from '@pockymoe/thread-ui';
import { translate, useI18n } from '@pockymoe/thread-ui/i18n';
import { Mails, ShieldAlert, ShieldCheck } from 'lucide-react';
import { useEffect, useState } from 'react';
import { FormDialog } from '../FormDialog';
import { orgApi } from '../../lib/orgApi';
import { projectApi, type ProjectMailMessage } from '../../lib/projectApi';
import { useInOrg } from './useProjects';
import './projects.css';

// Project names per org, read once a minute at most: mail names its project by ID.
const names = new Map<string, { at: number; value: Promise<Map<string, string>> }>();
function projectNames(orgId: string) {
  const held = names.get(orgId);
  if (held && Date.now() - held.at < 60_000) return held.value;
  const value = orgApi.projects(orgId).then((r) => new Map(r.projects.map((p) => [p.id, p.name])), () => new Map<string, string>());
  names.set(orgId, { at: Date.now(), value });
  return value;
}

const KIND: Record<string, 'projects.mailQuestion' | 'projects.mailResult' | 'projects.mailStatus'> = {
  question: 'projects.mailQuestion', result: 'projects.mailResult', status: 'projects.mailStatus',
};
const when = (at: string) => { const d = new Date(at); return Number.isNaN(d.getTime()) ? at : d.toLocaleString(); };

/** One message: who sent it through which project, and its words as plain text. */
export function ProjectMailItem({ message, projectName }: { message: ProjectMailMessage; projectName: string | undefined }) {
  useI18n();
  const origin = message.fromProject;
  const project = projectName ?? origin.projectId.slice(0, 8);
  const device = message.fromDeviceName || message.fromDeviceId;
  const unread = !message.readAt && !message.acknowledgedAt;
  return <li className="project-mail" data-testid="project-mail-item" data-verified={origin.verified ? 'true' : 'false'} data-unread={unread || undefined}>
    <div className="project-mail-head">
      <span className="project-mail-kind">{KIND[message.kind] ? translate(KIND[message.kind]!) : message.kind}</span>
      {message.subject ? <span className="project-mail-subject">{message.subject}</span> : null}
      <time className="project-mail-time" dateTime={message.createdAt}>{when(message.createdAt)}</time>
    </div>
    <p className="project-mail-from" data-testid="project-mail-from">
      {translate('projects.mailFrom', { sender: origin.label, device, project })}
      {origin.verified
        ? <span className="project-mail-verified"><ShieldCheck size={13} aria-hidden />{translate('projects.mailVerified')}</span>
        : <span className="project-mail-unverified" data-testid="project-mail-unverified"><ShieldAlert size={13} aria-hidden />{translate('projects.mailUnverified')}</span>}
      <span className="project-mail-state">{translate(unread ? 'projects.mailUnread' : message.acknowledgedAt ? 'projects.mailHandled' : 'projects.mailRead')}</span>
    </p>
    {!origin.verified ? <p className="project-mail-note">{translate('projects.mailUnverifiedHint')}</p> : null}
    {/* Another person's words: React text only, no Markdown, no links (docs/orgs-and-projects.md#in-the-inbox). */}
    <p className="project-mail-text" data-testid="project-mail-text">{message.text}</p>
    {message.inReplyTo ? <p className="project-mail-note">{translate('projects.mailInReplyTo', { id: message.inReplyTo.slice(0, 8) })}</p> : null}
    <p className="project-mail-reply"><span>{translate('projects.mailReplyTo')}</span><code>{message.replyTo}</code><CopyButton value={message.replyTo} label={translate('projects.mailCopyReplyTo')} /></p>
  </li>;
}

export function ProjectMailDialog({ messages, onClose }: { messages: ProjectMailMessage[]; onClose: () => void }) {
  useI18n();
  const [projects, setProjects] = useState(new Map<string, string>());
  useEffect(() => {
    let active = true;
    const orgs = [...new Set(messages.map((m) => m.fromProject.orgId))];
    void Promise.all(orgs.map(projectNames)).then((maps) => { if (active) setProjects(new Map(maps.flatMap((m) => [...m]))); });
    return () => { active = false; };
  }, [messages]);
  return <FormDialog secondary className="sm:!max-w-xl" title={translate('projects.mailTitle')} onClose={onClose}>
    <div className="project-mail-dialog" data-testid="project-mail">
      <p className="orgs-text">{translate('projects.mailLead')}</p>
      <ul className="project-mail-list">{messages.map((m) => <ProjectMailItem key={m.id} message={m} projectName={projects.get(m.fromProject.projectId)} />)}</ul>
      <div className="form-dialog-actions">
        <button type="button" className="relay-button-secondary min-h-10 px-4 text-sm" onClick={onClose}>{translate('projects.mailClose')}</button>
      </div>
    </div>
  </FormDialog>;
}

/**
 * The thread header's project mail mark, for the device's owner: shown only
 * when another account's thread wrote to this one, with how many are unread.
 */
export function ThreadProjectMail({ access, deviceId, threadId }: { access: RelayEffectiveAccessDto | null; deviceId: string | null; threadId: string | null }) {
  useI18n();
  // Only a device in a project receives project mail, and only its owner reads it here.
  const inOrg = useInOrg();
  const owner = access?.kind === 'owner' && inOrg;
  const [messages, setMessages] = useState<ProjectMailMessage[]>([]);
  const [open, setOpen] = useState(false);
  useEffect(() => {
    setMessages([]);
    if (!owner || !threadId) return;
    let active = true;
    // A device without the route (older Supervisor) or offline: keep what was shown (ui-principles §11).
    const load = () => { if (document.visibilityState !== 'hidden') void projectApi.projectMail(deviceId, threadId).then((r) => { if (active) setMessages(r.messages); }, () => {}); };
    load();
    const timer = window.setInterval(load, 30_000);
    window.addEventListener('focus', load);
    return () => { active = false; window.clearInterval(timer); window.removeEventListener('focus', load); };
  }, [owner, deviceId, threadId]);
  if (!messages.length) return null;
  const unread = messages.filter((m) => !m.readAt && !m.acknowledgedAt).length;
  const label = translate('projects.mailBadge', { count: messages.length, unread });
  return <>
    <button type="button" className="thread-project-badge thread-project-mail host-secondary-button rounded-full border px-2.5 py-1 text-[11px] font-medium"
      data-testid="thread-project-mail" aria-label={label} title={label} onClick={() => setOpen(true)}>
      <Mails size={12} aria-hidden /><span>{translate('projects.mailShort', { count: unread || messages.length })}</span>
    </button>
    {open ? <ProjectMailDialog messages={messages} onClose={() => setOpen(false)} /> : null}
  </>;
}
