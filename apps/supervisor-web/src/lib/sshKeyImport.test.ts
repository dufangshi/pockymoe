import { expect, it } from 'vitest';
import { fakeOpenSshKey } from '../test/sshKeyFixtures';
import { privateKeyFileName } from './sshKeyImport';

it('names the ~/.ssh file a pasted key would take, by its type', () => {
  expect(privateKeyFileName(fakeOpenSshKey('ssh-ed25519'))).toBe('id_ed25519');
  expect(privateKeyFileName(fakeOpenSshKey('ssh-rsa').replace(/\n/g, '\r\n'))).toBe('id_rsa');
  expect(privateKeyFileName(`\n  ${fakeOpenSshKey('ecdsa-sha2-nistp256')}  \n`)).toBe('id_ecdsa');
  expect(privateKeyFileName('-----BEGIN RSA PRIVATE KEY-----\nAAAA\n-----END RSA PRIVATE KEY-----')).toBe('id_rsa');
  expect(privateKeyFileName('-----BEGIN EC PRIVATE KEY-----\nAAAA\n-----END EC PRIVATE KEY-----')).toBe('id_ecdsa');
});

it('cannot tell garbage, other types or truncated keys', () => {
  expect(privateKeyFileName('')).toBeNull();
  expect(privateKeyFileName('ssh-ed25519 AAAA me')).toBeNull();
  expect(privateKeyFileName(fakeOpenSshKey('sk-ssh-ed25519@openssh.com'))).toBeNull();
  expect(privateKeyFileName('-----BEGIN OPENSSH PRIVATE KEY-----\n!!!\n-----END OPENSSH PRIVATE KEY-----')).toBeNull();
  const lines = fakeOpenSshKey('ssh-ed25519').split('\n');
  expect(privateKeyFileName([lines[0], lines[1]!.slice(0, 20), lines.at(-2)].join('\n'))).toBeNull();
});
