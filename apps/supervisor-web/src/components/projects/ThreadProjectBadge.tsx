import type { RelayEffectiveAccessDto } from '@pockymoe/shared';
import { translate, useI18n } from '@pockymoe/thread-ui/i18n';
import { FolderKanban } from 'lucide-react';
import { useEffect, useState } from 'react';
import { Link } from 'react-router-dom';
import { PROJECTS_CHANGED, projectApi, type StoredAttachment } from '../../lib/projectApi';
import { useInOrg } from './useProjects';
import './projects.css';

// The owner's attachments per device, read at most once a minute for thread headers.
const cache = new Map<string, { at: number; value: Promise<StoredAttachment[]> }>();
function deviceAttachments(deviceId: string) {
  const held = cache.get(deviceId);
  if (held && Date.now() - held.at < 60_000) return held.value;
  const value = projectApi.deviceAttachments(deviceId).then((r) => r.attachments.filter((a) => a.status === 'live'), () => []);
  cache.set(deviceId, { at: Date.now(), value });
  return value;
}
if (typeof window !== 'undefined') window.addEventListener(PROJECTS_CHANGED, () => cache.clear());

interface Badge { projectId: string; projectName: string; orgName: string }

/**
 * The thread header's project mark (design §3.3, "visibility markers"): a
 * member sees the project they reach the conversation through; the owner sees
 * each project whose members reach it, so they always know others can read it.
 */
export function ThreadProjectBadge({ access, deviceId, workspaceId }: { access: RelayEffectiveAccessDto | null; deviceId: string | null; workspaceId: string | null }) {
  useI18n();
  // Only an account in an org can have attached the device: others ask nothing.
  const inOrg = useInOrg();
  const owner = access?.kind === 'owner' && inOrg;
  const [owned, setOwned] = useState<Badge[]>([]);
  useEffect(() => {
    if (!owner || !deviceId) { setOwned([]); return; }
    let active = true;
    void deviceAttachments(deviceId).then((list) => {
      if (!active) return;
      const seen = new Map<string, Badge>();
      for (const a of list) if (a.scope === 'device' || a.workspaceId === workspaceId) seen.set(a.projectId, { projectId: a.projectId, projectName: a.projectName ?? '', orgName: a.orgName ?? '' });
      setOwned([...seen.values()]);
    });
    return () => { active = false; };
  }, [owner, deviceId, workspaceId]);
  const via = access?.kind === 'shared' && access.via && 'projectId' in access.via ? [{ projectId: access.via.projectId, projectName: access.via.projectName, orgName: access.via.orgName }] : [];
  const badges = owner ? owned : via;
  if (!badges.length) return null;
  return <>{badges.map((b) => {
    const label = translate(owner ? 'projects.threadBadgeOwner' : 'projects.threadBadgeMember', { project: b.projectName, org: b.orgName });
    return <Link key={b.projectId} to={`/desktop/projects/${encodeURIComponent(b.projectId)}`} data-testid="thread-project-badge" aria-label={label} title={label}
      className="thread-project-badge host-secondary-button rounded-full border px-2.5 py-1 text-[11px] font-medium">
      <FolderKanban size={12} aria-hidden /><span>{b.projectName}</span>
    </Link>;
  })}</>;
}
