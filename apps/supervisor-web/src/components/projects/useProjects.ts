import { useCallback, useEffect, useState } from 'react';
import { relayModeActive } from '../../lib/api';
import { orgApi, ORGS_CHANGED } from '../../lib/orgApi';
import { PROJECTS_CHANGED, projectApi, projectErrorText, type ProjectDeviceEntry } from '../../lib/projectApi';

/** Loads again whenever an org or project view announces a change. */
export function useProjectsChanged(reload: () => void) {
  useEffect(() => {
    window.addEventListener(ORGS_CHANGED, reload);
    window.addEventListener(PROJECTS_CHANGED, reload);
    return () => { window.removeEventListener(ORGS_CHANGED, reload); window.removeEventListener(PROJECTS_CHANGED, reload); };
  }, [reload]);
}

let inOrg: Promise<boolean> | null = null;
const readInOrg = () => {
  inOrg ??= orgApi.list().then(({ orgs }) => orgs.some((o) => !o.awaitingGenesis && o.state !== 'closed'), () => false);
  return inOrg;
};
if (typeof window !== 'undefined') window.addEventListener(ORGS_CHANGED, () => { inOrg = null; });

/**
 * Whether the account is in an org whose projects a device could join: only
 * then do device menus offer "Add to project…" (most accounts are in none,
 * docs/ui-principles.md §3).
 */
export function useInOrg() {
  const [value, setValue] = useState(false);
  const [revision, setRevision] = useState(0);
  useProjectsChanged(useCallback(() => setRevision((r) => r + 1), []));
  useEffect(() => {
    if (!relayModeActive()) return;
    let active = true;
    void readInOrg().then((next) => { if (active) setValue(next); });
    return () => { active = false; };
  }, [revision]);
  return value;
}

/** The devices the reader reaches through projects (`projectDevices`), for pages outside the computer's index. */
export function useProjectDevices(enabled = true) {
  const [devices, setDevices] = useState<ProjectDeviceEntry[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [revision, setRevision] = useState(0);
  const reload = useCallback(() => setRevision((r) => r + 1), []);
  useProjectsChanged(reload);
  useEffect(() => {
    if (!enabled || !relayModeActive()) return;
    let active = true;
    projectApi.devices().then((next) => { if (active) { setDevices(next.projectDevices ?? []); setError(null); } })
      .catch((e: unknown) => { if (active) setError(projectErrorText(e)); });
    return () => { active = false; };
  }, [enabled, revision]);
  return { devices, error, reload };
}
