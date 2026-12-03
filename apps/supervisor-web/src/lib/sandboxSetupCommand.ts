/** Relay registration a standalone sandbox boots with, read from the command
 *  that Devices → Add device shows (`relaySupervisorCommand`). Pasting the
 *  owner's own command, or one a friend generated in their account, makes the
 *  sandbox that account's device. */
export interface SandboxRelaySetup {
  relayServerUrl: string;
  relayAgentToken: string;
  webOrigin?: string;
  accountKey?: string;
  enrollSecret?: string;
}

const value = (text: string, names: string[]) => {
  for (const name of names) {
    const match = new RegExp(`(?:^|\\s)${name}(?:\\s*=\\s*|\\s+)(?:'([^']*)'|"([^"]*)"|([^\\s;'"|]+))`, 'i').exec(text);
    const found = match?.[1] ?? match?.[2] ?? match?.[3];
    if (found) return found;
  }
  return undefined;
};

/** `null` when the text is not an Add device command (no relay or token). */
export function parseSandboxSetupCommand(text: string): SandboxRelaySetup | null {
  const relayServerUrl = value(text, ['--relay', '-Relay']);
  const relayAgentToken = value(text, ['--token', '-Token']);
  if (!relayServerUrl || !relayAgentToken || !/^[A-Za-z0-9_-]{16,512}$/.test(relayAgentToken)) return null;
  try {
    const url = new URL(relayServerUrl);
    if (!['https:', 'wss:', 'http:', 'ws:'].includes(url.protocol)) return null;
  } catch {
    return null;
  }
  const webOrigin = value(text, ['--web-origin', '-WebOrigin']);
  const accountKey = value(text, ['--account-key', '-AccountKey']);
  const enrollSecret = value(text, ['POCKYMOE_ENROLL_SECRET', '\\$env:POCKYMOE_ENROLL_SECRET']);
  // Binding needs both halves; a command with one of them is incomplete.
  if (Boolean(accountKey) !== Boolean(enrollSecret)) return null;
  return {
    relayServerUrl,
    relayAgentToken,
    ...(webOrigin ? { webOrigin } : {}),
    ...(accountKey && enrollSecret ? { accountKey, enrollSecret } : {}),
  };
}
