import { translate } from '@pockymoe/thread-ui/i18n';
import type { Ceiling } from '../../lib/orgProtocol';

/** "Work · Files: read · Can start threads": a ceiling, or what it leaves a member. */
export function accessText(access: Pick<Ceiling, 'threadAccess' | 'workspaceAccess' | 'canCreateThreads'>) {
  const parts = [
    translate(access.threadAccess === 'control' ? 'projects.threadControl' : 'projects.threadRead'),
    translate('projects.filesPart', { files: translate(access.workspaceAccess === 'write' ? 'projects.filesWrite' : access.workspaceAccess === 'read' ? 'projects.filesRead' : 'projects.filesNone') }),
  ];
  if (access.canCreateThreads && access.threadAccess === 'control') parts.push(translate('projects.canCreateShort'));
  return parts.join(' · ');
}

/** "Whole device" or "Workspace api". */
export const scopeText = (a: { scope?: 'device' | 'workspace' | undefined; workspaceLabel?: string | null | undefined; workspaceId?: string | null | undefined }) =>
  a.scope === 'workspace' ? translate('projects.scopeOneWorkspace', { workspace: a.workspaceLabel || a.workspaceId || '' }) : translate('projects.scopeDevice');
