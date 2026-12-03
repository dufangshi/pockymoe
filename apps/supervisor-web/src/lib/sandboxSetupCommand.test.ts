import { expect, it } from 'vitest';
import { relaySupervisorCommand } from './deviceSetupCommands';
import { parseSandboxSetupCommand } from './sandboxSetupCommand';

const token = 'rcd_0123456789abcdef0123';
const binding = { accountPublicKey: 'BKey-public_1', enrollSecret: 'secret-value_1' };

it('reads the relay, token, Web origin and account binding from the Add device command', () => {
  const unix = relaySupervisorCommand(token, 'unix', binding, 'https://web.example.test', 'https://relay.example.test');
  expect(parseSandboxSetupCommand(unix)).toEqual({
    relayServerUrl: 'https://relay.example.test',
    relayAgentToken: token,
    webOrigin: 'https://web.example.test',
    accountKey: 'BKey-public_1',
    enrollSecret: 'secret-value_1',
  });
  const windows = relaySupervisorCommand(token, 'windows', binding, 'https://web.example.test', 'https://relay.example.test');
  expect(parseSandboxSetupCommand(windows)).toEqual(parseSandboxSetupCommand(unix));
});

it('accepts a command without an account binding and refuses incomplete or foreign text', () => {
  expect(parseSandboxSetupCommand(`sh -s -- --relay https://relay.example.test --token ${token}`)).toEqual({
    relayServerUrl: 'https://relay.example.test',
    relayAgentToken: token,
  });
  expect(parseSandboxSetupCommand('echo hello')).toBeNull();
  expect(parseSandboxSetupCommand(`--relay https://relay.example.test --token short`)).toBeNull();
  expect(parseSandboxSetupCommand(`--relay not-a-url --token ${token}`)).toBeNull();
  // Half a binding is refused rather than silently dropped.
  expect(parseSandboxSetupCommand(`--relay https://relay.example.test --token ${token} --account-key K`)).toBeNull();
});
