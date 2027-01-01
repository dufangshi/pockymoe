// A relay and devices for the cross-device acceptance scripts: real binaries with
// the fake runtime, loopback ports and a temporary HOME; nothing on the host is touched.
import assert from 'node:assert/strict';
import { randomBytes, randomUUID } from 'node:crypto';
import { spawn, execFile } from 'node:child_process';
import { once } from 'node:events';
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { createServer } from 'node:net';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';

export const binary = resolve(process.argv[2] ?? 'target/debug/pockymoe');
assert(existsSync(binary), `missing ${binary}; run cargo build -p pockymoe`);
export const root = mkdtempSync(join(tmpdir(), 'peer-e2e-'));
if (process.env.PEER_E2E_KEEP) console.log(JSON.stringify({ stage: 'root', root }));
const password = randomBytes(24).toString('hex');
const children = new Map();
export const sleep = ms => new Promise(r => setTimeout(r, ms));
const freePort = () => new Promise(done => {
  const server = createServer().listen(0, '127.0.0.1', () => {
    const { port } = server.address();
    server.close(() => done(port));
  });
});
const baseEnv = {
  PATH: process.env.PATH, HOME: join(root, 'home'), HOST: '127.0.0.1',
  POCKYMOE_E2E_FAKE_RUNTIME: '1',
  POCKYMOE_ADMIN_USERNAME: 'testadmin', POCKYMOE_ADMIN_PASSWORD: password,
  POCKYMOE_SESSION_SECRET: randomBytes(32).toString('hex'),
  POCKYMOE_RELAY_SESSION_SECRET: randomBytes(32).toString('hex'),
};
mkdirSync(baseEnv.HOME, { recursive: true });

function start(name, mode, extra, program = binary) {
  const child = spawn(program, [mode], { stdio: ['ignore', 'ignore', 'pipe'], env: { ...baseEnv, ...extra } });
  let log = '';
  child.stderr.on('data', chunk => { log = (log + chunk).slice(-20000); });
  child.log = () => log;
  children.set(name, child);
  return child;
}
export async function stop(name) {
  const child = children.get(name);
  if (!child || child.exitCode !== null || child.signalCode !== null) return;
  const exit = once(child, 'exit');
  child.kill('SIGTERM');
  await exit;
}
export async function until(fn, timeout = 15000, what = 'condition') {
  const deadline = Date.now() + timeout;
  let last;
  while (Date.now() < deadline) {
    try { const value = await fn(); if (value) return value; } catch (error) { last = error; }
    await sleep(150);
  }
  assert.fail(`${what} timed out${last ? `: ${last.message}` : ''}`);
}

const relayPort = await freePort();
const relay = `http://127.0.0.1:${relayPort}`;
export async function api(token, path, body, method) {
  const response = await fetch(`${relay}${path}`, {
    method: method ?? (body ? 'POST' : 'GET'),
    headers: { ...(body && !(body instanceof FormData) ? { 'content-type': 'application/json' } : {}), ...(token ? { authorization: `Bearer ${token}` } : {}) },
    ...(body ? { body: body instanceof FormData ? body : JSON.stringify(body) } : {}),
    signal: AbortSignal.timeout(60000),
  });
  const text = await response.text();
  assert(response.ok, `HTTP ${response.status} at ${path}: ${text.slice(0, 300)}`);
  return text ? JSON.parse(text) : null;
}
// The relay stores a key vault it cannot open, so the published test vectors serve
// as one. The browser encryption they belong to is not part of these scripts.
const vectors = JSON.parse(readFileSync(new URL('../crates/relay/test-fixtures/account-key-v2.json', import.meta.url)));
export async function account(username) {
  const userId = randomUUID();
  const email = `${username}@example.test`;
  const vault = { ...vectors.vault.vault, userId, revision: 1 };
  const { authKey, recoveryAuthKey } = vectors.derivation;
  await api(null, '/relay/auth/register', { userId, username, email, authKey, recoveryAuthKey, vault });
  return (await api(null, '/relay/auth/login', { identifier: username, authKey })).token;
}
export async function device(token, name) {
  const created = await api(token, '/relay/devices', { name });
  const port = await freePort();
  const db = join(root, `${name}.sqlite`);
  const spec = {
    name, id: created.device.id, token, prefix: `/relay/devices/${created.device.id}`,
    program: binary, cli: db.replace(/\.sqlite$/, '.cli.json'), workspace: join(root, `${name}-workspace`),
    env: {
      PORT: String(port), POCKYMOE_RELAY_SUPERVISOR_PORT: String(port),
      POCKYMOE_RELAY_SERVER_URL: relay, POCKYMOE_RELAY_AGENT_TOKEN: created.token,
      POCKYMOE_DATABASE_PATH: db, POCKYMOE_WORKSPACE_ROOT: join(root, `${name}-workspaces`),
    },
  };
  mkdirSync(spec.workspace, { recursive: true });
  return spec;
}
export async function boot(spec) {
  start(spec.name, 'relay-supervisor', spec.env, spec.program);
  await until(async () => (await api(spec.token, `${spec.prefix}/presence`)).connected, 20000, `${spec.name} presence`);
  await until(() => existsSync(spec.cli), 10000, `${spec.name} cli config`);
}
export const owner = (spec, path, body, method) => api(spec.token, `${spec.prefix}${path}`, body, method);

export function rc(spec, args, { from, allowFailure = false } = {}) {
  const argv = ['--cli-config', spec.cli, ...(from ? ['--from', from] : []), ...args];
  return new Promise(done => execFile(spec.program, argv, { env: { ...baseEnv }, maxBuffer: 64 << 20 }, (error, stdout, stderr) => {
    let json = null;
    try { json = JSON.parse(stdout); } catch { /* text output */ }
    if (error && !allowFailure) assert.fail(`pockymoe ${args.join(' ')} failed: ${stderr || stdout}`);
    done({ ok: !error, json, stdout, stderr });
  }));
}
export const step = (stage, detail = {}) => console.log(JSON.stringify({ stage, ...detail }));

/** Starts the relay, runs `scenario`, and cleans up; prints every log on a failure. */
export async function lab(scenario) {
  try {
    start('relay', 'relay', { PORT: String(relayPort), POCKYMOE_RELAY_DATA_DIR: join(root, 'relay'), POCKYMOE_RELAY_REGISTRATION_ENABLED: 'true' });
    await until(() => api(null, '/healthz'), 20000, 'relay health');
    await scenario();
    console.log(JSON.stringify({ ok: true }));
  } catch (error) {
    for (const [name, child] of children) console.error(`--- ${name} stderr tail ---\n${child.log?.() ?? ''}`);
    throw error;
  } finally {
    for (const name of [...children.keys()].reverse()) await stop(name);
    if (!process.env.PEER_E2E_KEEP) rmSync(root, { recursive: true, force: true });
  }
}
