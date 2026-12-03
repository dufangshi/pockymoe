import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { setLocale } from '@pockymoe/thread-ui/i18n';
import {
  actOnStandaloneSandbox,
  allowEnvironmentRoot,
  connectDokploy,
  createStandaloneSandbox,
  deleteStandaloneSandbox,
  fetchDokployStatus,
  fetchSignInOptions,
  installDokploy,
  pullDokployImage,
  saveEnvironmentConnection,
  updateDokploy,
  validateEnvironmentPath,
} from './environmentApi';
import { environmentConnection } from '../test/environmentFixtures';
import { fetchWorkspaceDocument, saveWorkspaceDocument, fetchWorkspaceSaveOperation, createWorkspaceFile, fetchWorkspaceFileTree, fetchWorkspaceFilePreview, uploadWorkspaceFile, renameWorkspaceNode, deleteWorkspaceNode, downloadWorkspaceFile, buildWorkspaceRawFileUrl } from './api';

const calls: { url: string; init?: RequestInit }[] = [];
beforeEach(() => {
  localStorage.clear(); calls.length = 0; setLocale('en', false);
  vi.stubGlobal('fetch', vi.fn(async (url: string, init?: RequestInit) => {
    calls.push({ url: String(url), ...(init ? { init } : {}) });
    return new Response(JSON.stringify({ id: 'redacted', configured: true }), { headers: { 'content-type': 'application/json' } });
  }));
});
afterEach(() => { vi.unstubAllGlobals(); localStorage.clear(); });
it('omits a blank write-only key and sends a replacement only in the PUT body', async () => {
  const { id, configured, ...input } = environmentConnection;
  await saveEnvironmentConnection(id, { ...input, apiKey: '' }, null);
  expect(JSON.parse(String(calls[0]!.init!.body))).not.toHaveProperty('apiKey');
  await saveEnvironmentConnection(id, { ...input, apiKey: 'synthetic-key-only' }, null);
  expect(JSON.parse(String(calls[1]!.init!.body)).apiKey).toBe('synthetic-key-only');
  expect(calls[1]!.url).not.toContain('synthetic-key-only');
  expect(JSON.stringify(localStorage)).not.toContain('synthetic-key-only');
});
it('creates and drives standalone sandboxes on the device without leaking write-only secrets into the URL', async () => {
  await createStandaloneSandbox({ name: 'dev box', profile: 'standard', allowTun: true, relayAgentToken: 'synthetic-token', enrollSecret: 'synthetic-secret', start: true }, null);
  await actOnStandaloneSandbox('sbx one', 'stop', null);
  await actOnStandaloneSandbox('sbx one', 'rebuild', null, 'ghcr.io/dufangshi/pockymoe-sandbox:1.2.3');
  await deleteStandaloneSandbox('sbx one', null);
  const paths = calls.map(call => decodeURIComponent(new URL(call.url, location.origin).pathname));
  expect(paths.every(path => path.endsWith('/api/sandboxes') || path.includes('/api/sandboxes/sbx one'))).toBe(true);
  expect(paths.slice(1)).toEqual(expect.arrayContaining([expect.stringMatching(/sbx one\/stop$/), expect.stringMatching(/sbx one\/rebuild$/)]));
  expect(calls.map(call => call.init?.method)).toEqual(['POST', 'POST', 'POST', 'DELETE']);
  expect(JSON.parse(String(calls[0]!.init!.body))).toMatchObject({ name: 'dev box', profile: 'standard', allowTun: true, start: true });
  expect(JSON.parse(String(calls[2]!.init!.body))).toEqual({ image: 'ghcr.io/dufangshi/pockymoe-sandbox:1.2.3' });
  for (const call of calls) expect(call.url).not.toMatch(/synthetic-(token|secret)/);
});
it('preserves thread context on every workspace file endpoint without changing the submitted save', async () => {
  const save = { path: 'a.md', operationId: 'op', draftRevision: 1, content: 'hello' } as Parameters<typeof saveWorkspaceDocument>[1];
  await fetchWorkspaceFileTree('w', {}, null, 'thread one');
  await fetchWorkspaceFilePreview('w', { path: 'a.md' }, null, 'thread one');
  await fetchWorkspaceDocument('w', 'a.md', undefined, null, 'thread one');
  await saveWorkspaceDocument('w', save, null, 'thread one');
  await fetchWorkspaceSaveOperation('w', 'op', null, 'thread one');
  await createWorkspaceFile('w', 'b.md', null, 'thread one');
  await renameWorkspaceNode('w', { fromPath: 'a.md', toPath: 'b.md' }, null, 'thread one');
  await deleteWorkspaceNode('w', 'b.md', null, 'thread one');
  await uploadWorkspaceFile('w', { file: new File(['a'], 'a.txt') }, null, 'thread one');
  await downloadWorkspaceFile('w', { path: 'a.md' }, null, undefined, 'thread one');
  expect(calls).toHaveLength(10);
  for (const call of calls) expect(new URL(call.url, location.origin).searchParams.get('threadId')).toBe('thread one');
  expect(new URL(buildWorkspaceRawFileUrl('w', { path: 'a.md' }, null, 'thread one'), location.origin).searchParams.get('threadId')).toBe('thread one');
  expect(JSON.parse(String(calls[3]!.init!.body))).toEqual(save);
});
it('calls Dokploy detection, one-step connect, jobs, path validation, allow-root and sign-in options endpoints', async () => {
  await fetchDokployStatus(null);
  await connectDokploy({ apiKey: 'synthetic-connect-key', baseUrl: 'http://127.0.0.1:3000' }, null);
  await installDokploy(null);
  await updateDokploy('v0.30.6', null);
  await pullDokployImage('ghcr.io/dufangshi/pockymoe-sandbox:0.14.23', null);
  await validateEnvironmentPath('/srv/data', 'dokploy-local', null);
  await allowEnvironmentRoot('dokploy-local', '/srv/data', null);
  await fetchSignInOptions(null);
  expect(calls.map(call => new URL(call.url, location.origin).pathname)).toEqual([
    '/api/environments/dokploy/status',
    '/api/environments/dokploy/connect',
    '/api/environments/dokploy/install',
    '/api/environments/dokploy/update',
    '/api/environments/dokploy/pull-image',
    '/api/environments/validate-path',
    '/api/environments/connections/dokploy-local/allow-root',
    '/api/sandboxes/sign-ins',
  ]);
  expect(JSON.parse(String(calls[1]!.init!.body))).toEqual({
    apiKey: 'synthetic-connect-key',
    baseUrl: 'http://127.0.0.1:3000',
  });
  expect(calls[1]!.url).not.toContain('synthetic-connect-key');
  expect(JSON.stringify(localStorage)).not.toContain('synthetic-connect-key');
  expect(JSON.parse(String(calls[5]!.init!.body))).toEqual({
    path: '/srv/data',
    connectionId: 'dokploy-local',
  });
  expect(JSON.parse(String(calls[6]!.init!.body))).toEqual({ path: '/srv/data' });
});
