import { expect, it } from 'vitest';
import { scopeFromPage, workspaceFromPage } from './relayTransportCrypto';
it('uses the page thread for its own device and never as a cross-device handshake scope', () => {
  const page = 'https://remote.example/devices/device-a/threads/thread-a';
  expect(scopeFromPage(page)).toBe('thread-a');
  expect(scopeFromPage(page, 'device-a')).toBe('thread-a');
  expect(scopeFromPage(page, 'device-b')).toBeUndefined();
  expect(
    scopeFromPage('https://remote.example/devices/a%20b/threads/thread', 'a b'),
  ).toBe('thread');
});

it('asks for the device key under the workspace a conversation page is about', () => {
  const page = 'https://remote.example/devices/device-a/threads?workspaceId=web%20app';
  expect(scopeFromPage(page, 'device-a')).toBeUndefined();
  expect(workspaceFromPage(page, 'device-a')).toBe('web app');
  expect(workspaceFromPage(page, 'device-b')).toBeNull();
  // Starting a thread is a page too, not a thread called "new".
  const create = 'https://remote.example/devices/device-a/threads/new?workspaceId=web';
  expect(scopeFromPage(create, 'device-a')).toBeUndefined();
  expect(workspaceFromPage(create, 'device-a')).toBe('web');
  // A thread's own page keeps its thread, whatever its address carries.
  expect(workspaceFromPage('https://remote.example/devices/device-a/threads/t1?workspaceId=web', 'device-a')).toBeNull();
});
