import type { RelayProjectDeviceDto } from '@pockymoe/shared';
import { translate, useI18n } from '@pockymoe/thread-ui/i18n';
import { ArrowRight, Hourglass } from 'lucide-react';
import { Link } from 'react-router-dom';
import { DeviceStateMark } from '../DeviceStateMark';
import { projectDeviceHref } from '../DeviceSwitcher';
import { accessText, scopeText } from './format';
import './projects.css';

/**
 * Devices the reader reaches through projects, each "via Web · Acme" with its
 * owner and the reader's access; listed apart from shares (docs/orgs-and-projects.md#project-access).
 */
export function ProjectDevicesList({ entries }: { entries: readonly RelayProjectDeviceDto[] | undefined }) {
  useI18n();
  if (!entries?.length) return null;
  return <section className="orgs-section" aria-labelledby="project-devices-title" data-testid="project-devices">
    <h2 className="orgs-section-head" id="project-devices-title">{translate('projects.throughProjects')}</h2>
    <ul className="projects-list">{entries.map((e) => {
      const via = translate('projects.via', { project: e.via.projectName, org: e.via.orgName });
      const project = <Link className="orgs-link" to={`/desktop/projects/${encodeURIComponent(e.via.projectId)}`}>{via}</Link>;
      if (e.approvalPending || !e.deviceId) return <li key={e.attachmentId} className="projects-device-row" data-testid="project-device-entry" data-state="pending">
        <span className="projects-device-name"><Hourglass size={14} aria-hidden /><span>{translate('projects.waitingForOwner')}</span></span>
        <span className="projects-via">{project}</span>
      </li>;
      return <li key={e.attachmentId} className="projects-device-row" data-testid="project-device-entry" data-device={e.deviceName}>
        <span className="projects-device-name"><DeviceStateMark showLabel={false} state={e.deviceConnected ? 'online' : 'offline'} /><span>{e.deviceName}</span></span>
        <span className="projects-via">{project} · {[translate('projects.ownedBy', { owner: e.ownerUsername ?? '' }), scopeText(e), accessText({ threadAccess: e.threadAccess ?? 'read', workspaceAccess: e.workspaceAccess ?? 'none', canCreateThreads: e.canCreateThreads ?? false })].join(' · ')}</span>
        <Link className="relay-button-primary min-h-9 px-3 text-sm projects-open" to={projectDeviceHref({ id: e.deviceId, workspaceId: e.scope === 'workspace' ? e.workspaceId : null })}><ArrowRight size={14} aria-hidden />{translate('devices.manageOpen')}</Link>
      </li>;
    })}</ul>
  </section>;
}
