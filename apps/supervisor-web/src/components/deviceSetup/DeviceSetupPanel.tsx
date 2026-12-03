// A device's setup: its harness sign-ins and its git state (identity, GitHub,
// SSH keys, repositories). Shared by the places a person sets up a device they
// hold: the Sandbox tab of a sandbox's page (`SandboxPanel`) and a recipient's
// own setup on a shared device (`MySetupPage`, `profileApi`). Whoever may
// change it gets the controls; whoever may only look gets the state, a hint and
// a coarse git summary. Sign-ins open the existing sign-in window.
import { ErrorMark, agentDisplayName } from '@pockymoe/thread-ui';
import { translate, useI18n } from '@pockymoe/thread-ui/i18n';
import { useState, type ReactNode } from 'react';
import { gitStateApi, type DeviceSetupApi } from '../../lib/gitStateApi';
import type { SignInRoute } from '../../lib/profileApi';
import { HarnessSignInDialog } from '../HarnessSignInDialog';
import { GitSetupSection } from './GitSetupSection';
import '../sandboxes/sandboxes.css';

export type HarnessSignInState = {
  id: string;
  signIn: 'signedIn' | 'needed' | 'unknown' | string;
  /** A personal setup: may the harness run in it at all (Cursor and Copilot may not). */
  supported?: boolean;
  /** A personal setup: is its sign-in offered here (Gemini's is not). */
  signInAvailable?: boolean;
};

/** Why a harness has no sign-in here, or null when it has one. */
export function signInUnavailableReason(h: HarnessSignInState) {
  if (h.supported === false) return translate('profiles.signInUnsupported');
  if (h.signInAvailable === false) return translate(h.id === 'gemini' ? 'profiles.signInGemini' : 'profiles.signInUnavailable');
  return null;
}

/** Which page the panel is on: the words for a sandbox or for a person's own setup. */
export type DeviceSetupVariant = 'sandbox' | 'profile';

/**
 * What the reader may do here:
 * - `live`: sign in and change the git state;
 * - `blocked`: they could, but not now; `reason` says why, once for each section;
 * - `readOnly`: they see the sign-in state, `hint` (if any) and `gitSummary` only.
 */
export type DeviceSetupAccess =
  | { kind: 'live' }
  | { kind: 'blocked'; reason: string }
  | { kind: 'readOnly'; hint?: string; gitSummary: ReactNode };

/** A titled section of a setup or sandbox page. */
export function SetupSection({ title, children, testId }: { title: string; children: ReactNode; testId?: string }) {
  return <section className="sandbox-section" aria-label={title} data-testid={testId}>
    <h3 className="sandbox-section-head">{title}</h3>
    {children}
  </section>;
}

/** One row per harness with its sign-in state, and **Sign in** for whoever may. */
export function SignInsSection({ harnesses, access, onSignIn }: {
  /** `null` when the device has not reported them yet. */
  harnesses: HarnessSignInState[] | null;
  access: DeviceSetupAccess;
  onSignIn: (agentId: string) => void;
}) {
  useI18n();
  // Sign-ins that are offered first; the order is the device's otherwise.
  const list = [...(harnesses ?? [])].sort((a, b) => Number(!!signInUnavailableReason(a)) - Number(!!signInUnavailableReason(b)));
  return <SetupSection title={translate('sandboxes.sectionSignIns')} testId="sandbox-signins">
    {!list.length ? <p className="orgs-muted">{translate(harnesses ? 'sandboxes.noHarnesses' : 'sandboxes.statusUnknown')}</p>
      : <ul className="sandbox-list">{list.map((h) => {
        const unavailable = signInUnavailableReason(h);
        return <li key={h.id} className="sandbox-list-row" data-harness={h.id} data-sign-in={unavailable ? 'unavailable' : h.signIn}>
          <span className="sandbox-list-name">{agentDisplayName(h.id)}</span>
          {unavailable ? <span className="sandbox-signin" data-state="unknown">{translate('profiles.unavailableTag')}</span>
            : <span className="sandbox-signin" data-state={h.signIn}>{translate(h.signIn === 'signedIn' ? 'sandboxes.signedIn' : h.signIn === 'needed' ? 'sandboxes.signInNeeded' : 'sandboxes.signInUnknown')}</span>}
          {/* A sign-in this setup does not offer stays in place, greyed, with the reason after it (ui-principles §11). */}
          {access.kind === 'live' && unavailable ? <span className="sandbox-signin-unavailable">
            <button type="button" className="relay-button-secondary min-h-9 px-3 text-xs" disabled>{translate('sandboxes.signIn')}</button>
            <ErrorMark kind="unavailable" message={unavailable} />
          </span> : access.kind === 'live' ? <button type="button" className={h.signIn === 'needed' ? 'relay-button-primary min-h-9 px-3 text-xs' : 'relay-button-secondary min-h-9 px-3 text-xs'}
            onClick={() => onSignIn(h.id)}>{translate('sandboxes.signIn')}</button> : null}
        </li>;
      })}</ul>}
    {/* Signing in is not possible now: one line for the whole list (ui-principles §11). */}
    {access.kind === 'blocked' && list.length ? <p className="orgs-muted">{access.reason}</p> : null}
    {access.kind === 'readOnly' && access.hint ? <p className="settings-hint">{access.hint}</p> : null}
  </SetupSection>;
}

/** The sign-ins and git sections together, with the sign-in window they open. */
export function DeviceSetupPanel({ deviceId, harnesses, access, api = gitStateApi, onSignInClosed, signInRoute = 'device', variant = 'sandbox' }: {
  deviceId: string;
  harnesses: HarnessSignInState[] | null;
  access: DeviceSetupAccess;
  api?: DeviceSetupApi;
  /** Where the sign-in window runs: the device's own (`/api/shells/sign-in`) or the caller's setup (`/api/profile/sign-in`). */
  signInRoute?: SignInRoute;
  variant?: DeviceSetupVariant;
  /** After the sign-in window closes (the page reloads what it reported). */
  onSignInClosed?: () => void;
}) {
  useI18n();
  const [signingIn, setSigningIn] = useState<string | null>(null);
  return <>
    <SignInsSection harnesses={harnesses} access={access} onSignIn={setSigningIn} />
    <SetupSection title={translate('sandboxes.sectionGit')} testId="sandbox-git">
      {access.kind === 'live' ? <GitSetupSection deviceId={deviceId} api={api} variant={variant} onSignIn={() => setSigningIn('github-cli')} />
        : access.kind === 'blocked' ? <p className="orgs-muted">{access.reason}</p>
          : access.gitSummary}
    </SetupSection>
    {signingIn ? <HarnessSignInDialog deviceId={deviceId} agentId={signingIn} route={signInRoute} name={signingIn === 'github-cli' ? translate('sandboxes.githubCli') : agentDisplayName(signingIn)}
      onClose={() => { setSigningIn(null); onSignInClosed?.(); }} /> : null}
  </>;
}
