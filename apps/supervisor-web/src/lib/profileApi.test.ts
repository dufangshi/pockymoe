// A person's own setup goes only to the caller-scoped `/api/profile/*` routes,
// and its secrets only through the encrypted device channel (docs/device-profiles.md).
import { beforeEach, expect, it, vi } from 'vitest';
import { deviceRequest, encryptedDeviceRequest } from './api';
import { deleteOwnProfile, deleteOwnedProfile, fetchOwnedProfiles, fetchProfile, profileApi } from './profileApi';

vi.mock('./api', () => ({ deviceRequest: vi.fn(), encryptedDeviceRequest: vi.fn() }));

beforeEach(() => {
  vi.mocked(deviceRequest).mockReset().mockResolvedValue({ profiles: [] });
  vi.mocked(encryptedDeviceRequest).mockReset().mockResolvedValue({});
});

it('binds every setup call to /api/profile', async () => {
  await profileApi.get('dev');
  await profileApi.setIdentity('dev', { name: 'Bob', email: 'bob@example.com' });
  await profileApi.generateSshKey('dev', { comment: 'pockymoe' });
  await profileApi.saveGitHubToken('dev', 'ghp_secret');
  await profileApi.importSshKey('dev', '-----BEGIN OPENSSH PRIVATE KEY-----', true);
  await fetchProfile('dev');
  await deleteOwnProfile('dev');
  const paths = [...vi.mocked(deviceRequest).mock.calls, ...vi.mocked(encryptedDeviceRequest).mock.calls].map((call) => call[1] as string);
  expect(paths.every((path) => path === 'api/profile' || path.startsWith('api/profile/'))).toBe(true);
  expect(vi.mocked(deviceRequest).mock.calls.map((call) => [call[1], call[2]?.method ?? 'GET'])).toEqual([
    ['api/profile/git-state', 'GET'],
    ['api/profile/identity', 'PUT'],
    ['api/profile/ssh-key', 'POST'],
    ['api/profile', 'GET'],
    ['api/profile', 'DELETE'],
  ]);
});

it('sends the token and an imported key only through the encrypted channel', async () => {
  await profileApi.saveGitHubToken('dev', 'ghp_secret', 'github.example');
  await profileApi.importSshKey('dev', 'KEY', false);
  expect(vi.mocked(encryptedDeviceRequest).mock.calls.map((call) => [call[1], JSON.parse(String(call[2].body))])).toEqual([
    ['api/profile/github-token', { token: 'ghp_secret', hostname: 'github.example' }],
    ['api/profile/ssh-key/import', { privateKey: 'KEY' }],
  ]);
  // No plain request ever carries them.
  expect(JSON.stringify(vi.mocked(deviceRequest).mock.calls)).not.toMatch(/ghp_secret|KEY/);
});

it('lists and deletes people\'s setups through the owner\'s transport routes, forcing only when asked', async () => {
  await fetchOwnedProfiles('dev');
  await deleteOwnedProfile('dev', 'user/1', false);
  await deleteOwnedProfile('dev', 'user/1', true);
  expect(vi.mocked(deviceRequest).mock.calls.map((call) => [call[1], call[2]?.method ?? 'GET'])).toEqual([
    ['api/transport/profiles', 'GET'],
    ['api/transport/profiles/user%2F1', 'DELETE'],
    ['api/transport/profiles/user%2F1?force=true', 'DELETE'],
  ]);
});
