// Fake private keys in the right armour for the import window's tests. They
// only have the shape ssh-keygen writes (openssh-key-v1 with the public key's
// type); none of them is a usable key.
const u32 = (n: number) => [(n >>> 24) & 255, (n >>> 16) & 255, (n >>> 8) & 255, n & 255];
const str = (bytes: number[]) => [...u32(bytes.length), ...bytes];
const ascii = (text: string) => [...text].map((c) => c.charCodeAt(0));

/** An OpenSSH private key whose public half has type `kind` (`cipher` other than `none` means a passphrase). */
export function fakeOpenSshKey(kind: string, cipher = 'none') {
  const publicBlob = [...str(ascii(kind)), ...str(new Array(32).fill(7))];
  const bytes = [...ascii('openssh-key-v1\0'), ...str(ascii(cipher)), ...str(ascii(cipher === 'none' ? 'none' : 'bcrypt')), ...str([]),
    ...u32(1), ...str(publicBlob), ...str(new Array(64).fill(9))];
  const base64 = btoa(String.fromCharCode(...bytes));
  const lines = base64.match(/.{1,70}/g) ?? [];
  return ['-----BEGIN OPENSSH PRIVATE KEY-----', ...lines, '-----END OPENSSH PRIVATE KEY-----', ''].join('\n');
}
