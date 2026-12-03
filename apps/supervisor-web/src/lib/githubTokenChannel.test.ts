// A pasted GitHub token and an imported SSH private key travel only inside the
// encrypted device channel (docs/source-control.md#git-identity-keys-and-sign-in):
// no code path may send them in plain text, to the relay or anywhere else.
import { readdirSync, readFileSync, statSync } from 'node:fs';
import { join } from 'node:path';
import { afterEach, expect, it, vi } from 'vitest';
import { exchange, requireEncryption } from './relayTransportCrypto';
import { encryptedDeviceRequest } from './api';

afterEach(() => { vi.restoreAllMocks(); });

const sources = (dir: string): string[] => readdirSync(dir).flatMap((name) => {
  const path = join(dir, name);
  return statSync(path).isDirectory() ? sources(path) : /\.(ts|tsx)$/.test(name) && !/\.test\.tsx?$/.test(name) ? [path] : [];
});

// The owner's routes (`gitStateApi`) and a person's own setup (`profileApi`, docs/device-profiles.md).
const SECRET_USERS: [file: string, prefix: string][] = [['lib/gitStateApi.ts', 'api/source-control'], ['lib/profileApi.ts', 'api/profile']];

it('only the setup APIs name the token routes, and only through encryptedDeviceRequest', () => {
  const root = join(__dirname, '..');
  const users = sources(root).filter((path) => readFileSync(path, 'utf8').includes('github-token'));
  expect(users.map((p) => p.slice(root.length + 1)).sort()).toEqual(SECRET_USERS.map(([file]) => file));
  for (const [file, prefix] of SECRET_USERS) {
    const text = readFileSync(join(root, file), 'utf8');
    const call = text.slice(text.indexOf('saveGitHubToken'));
    expect(call.slice(0, call.indexOf('\n', call.indexOf('github-token')))).toMatch(new RegExp(`encryptedDeviceRequest<[^>]*>\\(deviceId, '${prefix}/github-token'`));
  }
});

it('only the setup APIs name the key import routes, and only through encryptedDeviceRequest', () => {
  const root = join(__dirname, '..');
  const users = sources(root).filter((path) => readFileSync(path, 'utf8').includes('ssh-key/import'));
  expect(users.map((p) => p.slice(root.length + 1)).sort()).toEqual(SECRET_USERS.map(([file]) => file));
  for (const [file, prefix] of SECRET_USERS) {
    const text = readFileSync(join(root, file), 'utf8');
    const call = text.slice(text.indexOf('importSshKey:'));
    expect(call.slice(0, call.indexOf('\n', call.indexOf('ssh-key/import')))).toMatch(new RegExp(`encryptedDeviceRequest<[^>]*>\\(deviceId, '${prefix}/ssh-key/import'`));
  }
});

it('local mode has no encrypted channel: the key is not sent at all', async () => {
  const fetch = vi.spyOn(globalThis, 'fetch');
  await expect(encryptedDeviceRequest('local', 'api/source-control/ssh-key/import', { method: 'POST', body: '{"privateKey":"-----BEGIN OPENSSH PRIVATE KEY-----"}' }))
    .rejects.toMatchObject({ code: 'encryption_required' });
  expect(fetch).not.toHaveBeenCalled();
});

it('an encrypted-only request that is not a device route fails before anything is sent', async () => {
  const fetch = vi.spyOn(globalThis, 'fetch');
  const request = requireEncryption(new Request(new URL('/relay/account/x', window.location.href), { method: 'POST', body: '{"token":"ghp_secret"}' }));
  await expect(exchange(request)).rejects.toMatchObject({ code: 'encryption_required' });
  expect(fetch).not.toHaveBeenCalled();
});

it('an encrypted-only request with its own transport headers is refused too', async () => {
  const fetch = vi.spyOn(globalThis, 'fetch');
  const request = requireEncryption(new Request(new URL('/relay/devices/dev/api/source-control/github-token', window.location.href),
    { method: 'POST', headers: { 'x-rcd-key': 'k' }, body: '{"token":"ghp_secret"}' }));
  await expect(exchange(request)).rejects.toMatchObject({ code: 'encryption_required' });
  expect(fetch).not.toHaveBeenCalled();
});

it('local mode has no encrypted channel: the token is not sent at all', async () => {
  const fetch = vi.spyOn(globalThis, 'fetch');
  await expect(encryptedDeviceRequest('local', 'api/source-control/github-token', { method: 'POST', body: '{"token":"ghp_secret"}' }))
    .rejects.toMatchObject({ code: 'encryption_required' });
  expect(fetch).not.toHaveBeenCalled();
});
