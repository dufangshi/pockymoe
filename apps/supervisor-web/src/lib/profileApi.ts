// Personal setups on a shared device (docs/device-profiles.md).
//
// `profileApi` is the setup panel's API bound to the caller-scoped
// `/api/profile/*` routes: a recipient with their own sign-ins acts on their
// own setup, the owner on the device's. The pasted GitHub token and an imported
// SSH private key go only through `encryptedDeviceRequest`, as for the owner's
// routes (`gitStateApi`). The owner's list and delete are under
// `/api/transport/profiles`, owner-only over the encrypted device channel.
import { deviceRequest, encryptedDeviceRequest } from './api';
import type { DeviceSetupApi, GitState, GitStateSshKey } from './gitStateApi';

/** The coarse git summary a device reports for a setup: no names, emails, accounts or keys. */
export interface ProfileGitSummary { identity: boolean; credentials: ('githubCli' | 'ssh' | 'credentialHelper' | 'savedToken')[]; repositories: number }

/** A sign-in result the device keeps for the setup (`management_jobs`). */
export interface ProfileSignInJob { state?: string; action?: string; signedIn?: boolean; message?: string; error?: string }

export interface ProfileHarness {
  id: string;
  name: string;
  /** May this harness run with the setup at all (Cursor and Copilot may not). */
  supported: boolean;
  /** Is its sign-in offered here (Gemini's is not). */
  signInAvailable: boolean;
  signIn: 'signedIn' | 'needed' | 'unknown';
  job?: ProfileSignInJob | null;
}

/** `GET /api/profile`: the caller's own setup on the device. */
export interface ProfileSummary {
  kind: 'owner' | 'person';
  userId?: string;
  label?: string;
  state: 'active' | 'disabled';
  harnesses: ProfileHarness[];
  githubCliJob?: ProfileSignInJob | null;
  git: ProfileGitSummary;
}

/** One person's setup as the owner sees it (`GET /api/transport/profiles`). */
export interface OwnedProfile {
  userId: string;
  label: string;
  state: 'active' | 'disabled';
  keyMismatch: boolean;
  /** Unix milliseconds. */
  createdAt: number;
  lastUsedAt: number | null;
  sizeBytes: number;
  /** Harness and tool homes that exist; not proof of a sign-in. */
  harnessHomes: string[];
  pinnedThreads: number;
  git?: ProfileGitSummary;
}

const json = (method: string, body: unknown): RequestInit => ({ method, body: JSON.stringify(body) });

/** The setup panel's calls on the caller's own setup (`DeviceSetupPanel`, `GitSetupSection`). */
export const profileApi: DeviceSetupApi = {
  get: (deviceId: string) => deviceRequest<GitState>(deviceId, 'api/profile/git-state', { cache: 'no-store' }),
  setIdentity: (deviceId: string, identity: { name?: string; email?: string }) => deviceRequest<unknown>(deviceId, 'api/profile/identity', json('PUT', identity)),
  generateSshKey: (deviceId: string, input: { comment?: string; replace?: boolean }) =>
    deviceRequest<{ publicKey: string; fingerprint: string; comment?: string | null }>(deviceId, 'api/profile/ssh-key', json('POST', input)),
  /** Encrypted device channel only; gh keeps it in the setup's own `hosts.yml`. */
  saveGitHubToken: (deviceId: string, token: string, hostname?: string) =>
    encryptedDeviceRequest<unknown>(deviceId, 'api/profile/github-token', json('POST', hostname ? { token, hostname } : { token })),
  /** Encrypted device channel only; answers the public half only. */
  importSshKey: (deviceId: string, privateKey: string, replace: boolean) =>
    encryptedDeviceRequest<GitStateSshKey>(deviceId, 'api/profile/ssh-key/import', json('POST', replace ? { privateKey, replace } : { privateKey })),
};

export const fetchProfile = (deviceId: string) => deviceRequest<ProfileSummary>(deviceId, 'api/profile', { cache: 'no-store' });
/** The holder deletes their own setup (409 `profile_busy` while one of its threads runs). */
export const deleteOwnProfile = (deviceId: string) => deviceRequest<unknown>(deviceId, 'api/profile', { method: 'DELETE' });

export const fetchOwnedProfiles = (deviceId: string) =>
  deviceRequest<{ profiles: OwnedProfile[] }>(deviceId, 'api/transport/profiles', { cache: 'no-store' }).then((r) => r.profiles);
/** `force` while the person's grant still gives them the setup (else 409 `profile_enabled`). */
export const deleteOwnedProfile = (deviceId: string, userId: string, force: boolean) =>
  deviceRequest<unknown>(deviceId, `api/transport/profiles/${encodeURIComponent(userId)}${force ? '?force=true' : ''}`, { method: 'DELETE' });

/** Where a sign-in window starts, ends and reads its result. */
export type SignInRoute = 'device' | 'profile';
