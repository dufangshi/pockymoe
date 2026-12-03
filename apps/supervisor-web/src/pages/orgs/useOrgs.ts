import { useCallback, useEffect, useState } from 'react';
import { currentAccount } from '../../lib/accountVault';
import { fetchRelaySession, relayModeActive } from '../../lib/api';
import { loadOrgTrust, type OrgTrust } from '../../lib/orgActions';
import { orgApi, orgErrorText, ORGS_CHANGED, type MyInvitation, type OrgChannel, type OrgDeviceItem, type OrgInvitation, type OrgMember, type OrgProject, type OrgSummary } from '../../lib/orgApi';

/** Loads again whenever an org view announces a change. */
function useOrgsChanged(reload: () => void) {
  useEffect(() => {
    window.addEventListener(ORGS_CHANGED, reload);
    return () => window.removeEventListener(ORGS_CHANGED, reload);
  }, [reload]);
}

export interface OrgList { orgs: OrgSummary[]; invitations: MyInvitation[] }

/**
 * The account's orgs and waiting invitations. `null` until known, and for an
 * account the org routes refuse (no account key, operator): such accounts see
 * nothing of orgs.
 */
export function useOrgList() {
  const [data, setData] = useState<OrgList | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [revision, setRevision] = useState(0);
  const reload = useCallback(() => setRevision((r) => r + 1), []);
  useOrgsChanged(reload);
  useEffect(() => {
    if (!relayModeActive()) return;
    let active = true;
    Promise.resolve().then(() => orgApi.list()).then((next) => { if (active) { setData(next); setError(null); } })
      .catch((e: unknown) => { if (active) setError(orgErrorText(e)); });
    return () => { active = false; };
  }, [revision]);
  return { data, error, reload };
}

/** What waits for me: invitations to answer and orgs waiting for the genesis I sign. */
export const orgAttention = (list: OrgList | null) =>
  (list?.invitations.filter((i) => i.status === 'sent').length ?? 0) + (list?.orgs.filter((o) => o.awaitingGenesis && o.namedFirstAdmin).length ?? 0);

export interface OrgData {
  org: OrgSummary;
  trust: OrgTrust;
  members: OrgMember[];
  projects: OrgProject[];
  invitations: OrgInvitation[] | null;
  /** Channels between projects as the relay lists them for me (names and status). */
  channels: OrgChannel[];
  /** Regular devices attached directly to the organization. */
  orgDevices: OrgDeviceItem[];
  me: { userId: string; accountKeyId: string | null; username: string };
}

export function useOrg(orgId: string) {
  const [data, setData] = useState<OrgData | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [revision, setRevision] = useState(0);
  const reload = useCallback(() => setRevision((r) => r + 1), []);
  useOrgsChanged(reload);
  useEffect(() => {
    let active = true;
    void (async () => {
      const [org, session, account] = await Promise.all([orgApi.org(orgId), fetchRelaySession(), currentAccount()]);
      const me = { userId: session.user?.id ?? account?.userId ?? '', accountKeyId: account?.accountKeyId ?? null, username: session.user?.username ?? '' };
      if (org.awaitingGenesis) {
        const empty: OrgTrust = { chain: null, pin: null, pinStatus: 'unpinned', forkedAt: null, revocations: [], pendingRevocations: [], admin: false, channels: [] };
        return { org, trust: empty, members: [], projects: [], invitations: null, channels: [], orgDevices: [], me };
      }
      const [{ trust }, members, projects, channels, orgDevices] = await Promise.all([loadOrgTrust(orgId), orgApi.members(orgId), orgApi.projects(orgId),
        // An older relay has no channels or org devices yet: the page shows none.
        orgApi.channels(orgId).then((r) => r.channels, () => [] as OrgChannel[]),
        orgApi.orgDevices(orgId).then((r) => r.devices, () => [] as OrgDeviceItem[])]);
      const invitations = org.role === 'admin' ? (await orgApi.invitations(orgId)).invitations : null;
      return { org, trust, members: members.members, projects: projects.projects, invitations, channels, orgDevices, me };
    })().then((next) => { if (active) { setData(next); setError(null); } })
      .catch((e: unknown) => { if (active) setError(orgErrorText(e)); });
    return () => { active = false; };
  }, [orgId, revision]);
  return { data, error, reload };
}
