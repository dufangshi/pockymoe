// The owner's view of the personal setups on their device (Access tab,
// docs/device-profiles.md#owner-endpoints): who has one, whether it is active,
// coarse git and harness state, and Delete. Never names, emails, accounts or
// keys from the files. A device from before profiles answers no list: the
// section stays away, as it does while nobody has a setup.
import { ErrorMark, agentDisplayName, confirmAsync, formatFileSize } from '@pockymoe/thread-ui';
import { translate, useI18n } from '@pockymoe/thread-ui/i18n';
import { Trash2 } from 'lucide-react';
import { useCallback, useEffect, useState } from 'react';
import { deleteOwnedProfile, fetchOwnedProfiles, type OwnedProfile } from '../../lib/profileApi';
import { sandboxErrorText } from '../../lib/sandboxApi';
import { GitSummaryFacts } from '../sandboxes/SandboxGitSection';
import { SetupSection } from './DeviceSetupPanel';
import { forgetOwnedProfiles } from './ThreadProfile';
import '../../pages/orgs/orgs.css';
import '../sandboxes/sandboxes.css';
import './profiles.css';

const HOME_NAMES: Record<string, () => string> = {
  'github-cli': () => translate('profiles.homeGithubCli'),
  ssh: () => translate('profiles.homeSsh'),
};
const homeName = (id: string) => HOME_NAMES[id]?.() ?? agentDisplayName(id);
const day = (ms: number) => new Date(ms).toLocaleDateString();

/** Active ones first; within each, the most recently used. */
function order(list: OwnedProfile[]) {
  const rank = (p: OwnedProfile) => (p.state === 'active' && !p.keyMismatch ? 0 : 1);
  return [...list].sort((a, b) => rank(a) - rank(b) || (b.lastUsedAt ?? b.createdAt) - (a.lastUsedAt ?? a.createdAt) || a.label.localeCompare(b.label));
}

export function PersonalSetupsPanel({ deviceId, connected }: { deviceId: string; connected: boolean }) {
  useI18n();
  const [profiles, setProfiles] = useState<OwnedProfile[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [revision, setRevision] = useState(0);
  const [busy, setBusy] = useState<string | null>(null);
  const [rowError, setRowError] = useState<{ userId: string; message: string } | null>(null);
  const reload = useCallback(() => setRevision((value) => value + 1), []);
  useEffect(() => {
    if (!connected) return;
    let active = true;
    fetchOwnedProfiles(deviceId).then(
      (next) => { if (active) { setProfiles(next); setError(null); } },
      (caught: unknown) => {
        if (!active) return;
        const status = (caught as { statusCode?: unknown } | null)?.statusCode;
        // No such route: a Supervisor from before personal setups has none.
        if (status === 404 || status === 405) { setProfiles([]); setError(null); }
        else setError(sandboxErrorText(caught));
      },
    );
    return () => { active = false; };
  }, [deviceId, connected, revision]);

  const remove = async (profile: OwnedProfile) => {
    const live = profile.state === 'active' && !profile.keyMismatch;
    const values = { name: profile.label, size: formatFileSize(profile.sizeBytes), count: profile.pinnedThreads };
    if (!await confirmAsync({
      title: translate('profiles.deleteTitle', { name: profile.label }),
      // While their grant still gives them the setup, the delete is forced and says what that means.
      description: translate(live ? 'profiles.deleteBodyLive' : 'profiles.deleteBody', values),
      confirmLabel: translate('profiles.delete'),
      tone: 'danger',
    })) return;
    setBusy(profile.userId); setRowError(null);
    try { await deleteOwnedProfile(deviceId, profile.userId, live); forgetOwnedProfiles(deviceId); reload(); }
    catch (caught) { setRowError({ userId: profile.userId, message: sandboxErrorText(caught) }); }
    finally { setBusy(null); }
  };

  if (!connected || (!error && (!profiles || !profiles.length))) return null;
  return <div className="personal-setups-section"><SetupSection title={translate('profiles.ownerTitle')} testId="personal-setups">
    <p className="orgs-muted">{translate('profiles.ownerHint')}</p>
    {error ? <p className="orgs-note">{translate('profiles.loadFailed')}<ErrorMark message={error} onRetry={reload} /></p> : null}
    {profiles?.length ? <ul className="sandbox-list personal-setups">{order(profiles).map((p) => {
      const state = p.keyMismatch ? 'keyMismatch' : p.state;
      return <li key={p.userId} className="sandbox-repo" data-testid="personal-setup" data-user={p.userId} data-state={state}>
        <div className="sandbox-repo-head">
          <span className="sandbox-list-name">{p.label}</span>
          {/* A state chip with words, not a thread status mark (ui-principles §6). */}
          <span className="orgs-state" data-state={state === 'active' ? 'active' : 'disabled'}>
            {translate(state === 'keyMismatch' ? 'profiles.stateKeyMismatch' : state === 'active' ? 'profiles.stateActive' : 'profiles.stateDisabled')}</span>
          <span className="orgs-muted">{[
            translate('profiles.created', { date: day(p.createdAt) }),
            p.lastUsedAt ? translate('profiles.lastUsed', { date: day(p.lastUsedAt) }) : translate('profiles.neverUsed'),
            translate('profiles.conversations', { count: p.pinnedThreads }),
            formatFileSize(p.sizeBytes),
          ].join(' · ')}</span>
        </div>
        {p.keyMismatch ? <p className="settings-note" data-testid="personal-setup-key-mismatch">{translate('profiles.keyMismatchHint', { name: p.label })}</p> : null}
        {/* One list, so the values line up. */}
        <GitSummaryFacts git={p.git ?? { identity: false, credentials: [], repositories: 0 }} before={
          <div className="sandbox-fact"><dt>{translate('profiles.signIns')}</dt><dd>{p.harnessHomes.length ? p.harnessHomes.map(homeName).join(translate('sandboxes.listSeparator')) : translate('profiles.signInsNone')}</dd></div>} />
        <div className="sandbox-actions">
          <span className="sandbox-actions-gap" />
          <button type="button" className="sandbox-danger-button min-h-10 px-4 text-sm" disabled={busy !== null} onClick={() => void remove(p)} data-testid="personal-setup-delete">
            <Trash2 size={14} aria-hidden />{translate('profiles.deleteMenu')}</button>
          {rowError?.userId === p.userId ? <ErrorMark message={rowError.message} /> : null}
        </div>
      </li>;
    })}</ul> : null}
  </SetupSection></div>;
}
