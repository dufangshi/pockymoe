// A device's git identity, keys and repositories (docs/source-control.md#git-identity-keys-and-sign-in).
// Owner-only device routes. The pasted GitHub token and an imported SSH private
// key go only through `encryptedDeviceRequest`: never a plain relay or network request.
import { deviceRequest, encryptedDeviceRequest } from './api';

export interface GitStateAccount { host: string; login: string; active: boolean; state: string; gitProtocol?: string | null; tokenSource?: 'keyring' | 'file' | 'environment' | string | null }
export interface GitStateSshKey { type: string; comment: string | null; fingerprint: string; publicKey: string; hasPrivateKey: boolean; path?: string }
export interface GitStateRepository {
  path: string; label?: string | null; workspaceId?: string | null; branch: string | null; upstream: string | null;
  ahead: number | null; behind: number | null; dirty: number | null; lastCommitAt: string | null; readable?: boolean; timedOut?: boolean;
}
export interface GitState {
  identity: { name: string | null; email: string | null };
  githubCli: { installed: boolean; signInAgentId?: string | null; environment?: string[]; accounts: GitStateAccount[] };
  credentialHelpers: { url: string | null; kind: string }[];
  savedTokens: { host: string; kind: string }[];
  sshKeys: GitStateSshKey[];
  repositories: GitStateRepository[];
  repositoriesTruncated?: boolean;
}

const json = (method: string, body: unknown): RequestInit => ({ method, body: JSON.stringify(body) });

export const gitStateApi = {
  get: (deviceId: string) => deviceRequest<GitState>(deviceId, 'api/source-control/git-state', { cache: 'no-store' }),
  /** An absent field is left alone, an empty one unset (`git config --global`). */
  setIdentity: (deviceId: string, identity: { name?: string; email?: string }) => deviceRequest<unknown>(deviceId, 'api/source-control/identity', json('PUT', identity)),
  generateSshKey: (deviceId: string, input: { comment?: string; replace?: boolean }) =>
    deviceRequest<{ publicKey: string; fingerprint: string; comment?: string | null }>(deviceId, 'api/source-control/ssh-key', json('POST', input)),
  /** Encrypted device channel only (`encryption_required` otherwise); the device pipes it to `gh auth login --with-token`. */
  saveGitHubToken: (deviceId: string, token: string, hostname?: string) =>
    encryptedDeviceRequest<unknown>(deviceId, 'api/source-control/github-token', json('POST', hostname ? { token, hostname } : { token })),
  /** Encrypted device channel only, like the token; answers the public half only (`ssh_key_exists` without `replace`, `ssh_key_passphrase`). */
  importSshKey: (deviceId: string, privateKey: string, replace: boolean) =>
    encryptedDeviceRequest<GitStateSshKey>(deviceId, 'api/source-control/ssh-key/import', json('POST', replace ? { privateKey, replace } : { privateKey })),
};

/** The git-state calls the setup panel makes (`gitStateApi` for the owner's device; a profile API later). */
export type DeviceSetupApi = typeof gitStateApi;
