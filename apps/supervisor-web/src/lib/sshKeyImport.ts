// What a pasted SSH private key would replace (docs/source-control.md#git-identity-keys-and-sign-in).
// The device decides for itself; this only lets the import window name the key
// it would replace before sending. Nothing here keeps or sends the key.

/** The file under `~/.ssh` the device installs a key of this type at. */
export type SshKeyFileName = 'id_ed25519' | 'id_ecdsa' | 'id_rsa';

const MAGIC = 'openssh-key-v1\0';

/** The `~/.ssh` name a pasted private key would take, or `null` when it cannot be told here. */
export function privateKeyFileName(text: string): SshKeyFileName | null {
  const lines = text.trim().split(/\r?\n/).map((line) => line.trim());
  const header = lines[0];
  if (header === '-----BEGIN RSA PRIVATE KEY-----') return 'id_rsa';
  if (header === '-----BEGIN EC PRIVATE KEY-----') return 'id_ecdsa';
  if (header !== '-----BEGIN OPENSSH PRIVATE KEY-----') return null;
  const body = lines.slice(1).filter((line) => !line.startsWith('-----')).join('');
  let bytes: Uint8Array;
  try { bytes = Uint8Array.from(atob(body), (c) => c.charCodeAt(0)); } catch { return null; }
  // openssh-key-v1: magic, cipher, kdf, kdf options, key count, then the first public key blob.
  if (String.fromCharCode(...bytes.subarray(0, MAGIC.length)) !== MAGIC) return null;
  let at = MAGIC.length;
  const u32 = () => {
    if (at + 4 > bytes.length) throw new Error('short');
    const value = ((bytes[at]! << 24) >>> 0) + (bytes[at + 1]! << 16) + (bytes[at + 2]! << 8) + bytes[at + 3]!;
    at += 4;
    return value;
  };
  const chunk = () => {
    const length = u32();
    if (at + length > bytes.length) throw new Error('short');
    const value = bytes.subarray(at, at + length);
    at += length;
    return value;
  };
  try {
    chunk(); chunk(); chunk();
    if (u32() < 1) return null;
    const blob = chunk();
    at = 0;
    bytes = blob;
    const kind = String.fromCharCode(...chunk());
    if (kind === 'ssh-ed25519') return 'id_ed25519';
    if (kind === 'ssh-rsa') return 'id_rsa';
    if (kind.startsWith('ecdsa-sha2-')) return 'id_ecdsa';
    return null;
  } catch { return null; }
}
