// Test-only stand-in for the Dokploy v0.30.6 REST procedures that the
// provisioner's SandboxManager calls (crates/runtime/src/dokploy.rs). Instead
// of Docker it runs the Compose service's `pockymoe container-run` as a local
// process with the Compose environment, and the two named volumes are
// directories. Docker isolation itself is tested by containers/sandbox/test/run.sh.
import { spawn, type ChildProcess } from 'node:child_process';
import { randomBytes } from 'node:crypto';
import { createServer, type IncomingMessage, type Server, type ServerResponse } from 'node:http';
import { mkdir, readdir, rm } from 'node:fs/promises';
import { join } from 'node:path';

interface Compose {
  composeId: string; name: string; appName: string; environmentId: string; serverId: string | null;
  composeFile: string; command: string; composeStatus: 'idle' | 'running' | 'done' | 'error';
}

const STATE = '/pockymoe/state';
const WORK = '/pockymoe/workspace';

/** The service's `environment:` mapping from the rendered YAML (serde_yaml output, one `KEY: value` per line). */
export function composeEnvironment(yaml: string) {
  const lines = yaml.split('\n');
  const start = lines.findIndex((line) => /^\s+environment:\s*$/.test(line));
  if (start < 0) throw new Error('compose has no environment');
  const indent = lines[start + 1]!.match(/^\s*/)![0].length;
  const env: Record<string, string> = {};
  for (const line of lines.slice(start + 1)) {
    if (line.match(/^\s*/)![0].length !== indent || !line.trim()) break;
    const match = /^\s*([A-Z0-9_]+):\s?(.*)$/.exec(line);
    if (!match) break;
    let value = match[2]!;
    if (value.startsWith("'")) value = value.slice(1, -1).replace(/''/g, "'");
    else if (value.startsWith('"')) value = JSON.parse(value) as string;
    // Compose interpolation: the renderer wrote `$` as `$$`.
    env[match[1]!] = value.replace(/\$\$/g, '$');
  }
  return env;
}

/** The named volumes, `pmsbx-<id>-state` and `pmsbx-<id>-work`. */
const volumeNames = (yaml: string) => ({
  state: /name:\s*'?(pmsbx-[a-z0-9-]+-state)'?/.exec(yaml)![1]!,
  work: /name:\s*'?(pmsbx-[a-z0-9-]+-work)'?/.exec(yaml)![1]!,
});

export class FakeDokploy {
  readonly apiKey = randomBytes(16).toString('hex');
  readonly environmentId = 'env-e2e';
  readonly composes = new Map<string, Compose>();
  readonly running = new Map<string, ChildProcess>();
  readonly calls: string[] = [];
  private server: Server | null = null;
  port = 0;

  constructor(readonly root: string, readonly binary: string, readonly baseEnv: Record<string, string | undefined>,
    readonly log: (line: string) => void, readonly track: (child: ChildProcess) => void) {}

  get url() { return `http://127.0.0.1:${this.port}`; }
  volume(name: string) { return join(this.root, 'volumes', name); }
  volumesOf(composeId: string) { const c = this.composes.get(composeId); return c ? volumeNames(c.composeFile) : null; }
  /** The one Compose resource of a sandbox (by its `pmsbx-<id>` name prefix). */
  bySandbox(resourceId: string) { return [...this.composes.values()].find((c) => c.name === `pmsbx-${resourceId}`) ?? null; }

  async start() {
    await mkdir(join(this.root, 'volumes'), { recursive: true });
    this.server = createServer((request, response) => { void this.handle(request, response); });
    await new Promise<void>((done) => this.server!.listen(0, '127.0.0.1', done));
    this.port = (this.server.address() as { port: number }).port;
  }

  async close() {
    for (const id of [...this.running.keys()]) await this.stopProcess(id);
    await new Promise<void>((done) => this.server ? this.server.close(() => done()) : done());
  }

  private async handle(request: IncomingMessage, response: ServerResponse) {
    const url = new URL(request.url ?? '/', this.url);
    const procedure = url.pathname.replace(/^\/api\//, '');
    const send = (status: number, body: unknown) => { response.writeHead(status, { 'content-type': 'application/json' }); response.end(JSON.stringify(body)); };
    if (request.headers['x-api-key'] !== this.apiKey) return send(401, { message: 'unauthorized' });
    let body: Record<string, unknown> = Object.fromEntries(url.searchParams);
    if (request.method === 'POST') {
      const chunks: Buffer[] = [];
      for await (const chunk of request) chunks.push(chunk as Buffer);
      body = chunks.length ? JSON.parse(Buffer.concat(chunks).toString()) : {};
    }
    this.calls.push(`${request.method} ${procedure}${body.command ? ` ${String(body.command)}` : ''}`);
    try {
      switch (procedure) {
        case 'project.all': return send(200, [{ projectId: 'project-e2e', name: 'e2e', environments: [{ environmentId: this.environmentId, name: 'production' }] }]);
        case 'environment.one':
          if (body.environmentId !== this.environmentId) return send(404, { message: 'not found' });
          return send(200, { environmentId: this.environmentId, name: 'production', compose: [...this.composes.values()].map((c) => ({ composeId: c.composeId, name: c.name })) });
        case 'deployment.queueList': return send(200, []);
        case 'compose.one': {
          const c = this.composes.get(String(body.composeId));
          return c ? send(200, { ...c, sourceType: 'raw', composeType: 'docker-compose' }) : send(404, { message: 'not found' });
        }
        case 'compose.create': {
          const id = `compose-${randomBytes(6).toString('hex')}`;
          const name = String(body.name);
          this.composes.set(id, { composeId: id, name, appName: `${name}-${randomBytes(3).toString('hex')}`, environmentId: String(body.environmentId),
            serverId: (body.serverId as string | null) ?? null, composeFile: String(body.composeFile), command: '', composeStatus: 'idle' });
          return send(200, { composeId: id });
        }
        case 'compose.update': {
          const c = this.composes.get(String(body.composeId));
          if (!c) return send(404, { message: 'not found' });
          // A full update replaces the spec and clears the command; a fixed run sets only the command.
          if (typeof body.composeFile === 'string') c.composeFile = body.composeFile;
          c.command = typeof body.command === 'string' ? body.command : '';
          return send(200, true);
        }
        case 'compose.deploy': {
          const c = this.composes.get(String(body.composeId));
          if (!c) return send(404, { message: 'not found' });
          c.composeStatus = 'running';
          try { await this.deploy(c); c.composeStatus = 'done'; } catch (error) { c.composeStatus = 'error'; this.log(`[fake-dokploy] deploy failed: ${String(error)}`); }
          return send(200, true);
        }
        case 'compose.cleanQueues': return send(200, true);
        case 'compose.delete': {
          const c = this.composes.get(String(body.composeId));
          if (!c) return send(404, { message: 'not found' });
          await this.stopProcess(c.composeId);
          if (body.deleteVolumes) for (const name of Object.values(volumeNames(c.composeFile))) await rm(this.volume(name), { recursive: true, force: true });
          this.composes.delete(c.composeId);
          return send(200, true);
        }
        default: return send(404, { message: `unknown procedure ${procedure}` });
      }
    } catch (error) {
      this.log(`[fake-dokploy] ${procedure}: ${String(error)}`);
      return send(500, { message: 'fake Dokploy failure' });
    }
  }

  /** A deployment: the fixed lifecycle command when one is set, otherwise (re)start the service. */
  private async deploy(c: Compose) {
    const command = c.command;
    if (command) {
      const fixed = /^compose -p ([a-z0-9-]+) -f docker-compose\.yml (stop|down --remove-orphans)$/.exec(command);
      const volumes = /^volume rm -f ((?:[a-z0-9_-]+ ?)+)$/.exec(command);
      if (fixed) { if (fixed[1] !== c.appName) throw new Error('project name differs'); await this.stopProcess(c.composeId); return; }
      if (volumes) { for (const name of volumes[1]!.trim().split(' ')) await rm(this.volume(name), { recursive: true, force: true }); return; }
      throw new Error(`unexpected fixed command ${command}`);
    }
    await this.stopProcess(c.composeId);
    const { state, work } = volumeNames(c.composeFile);
    const stateDir = this.volume(state), workDir = this.volume(work);
    await mkdir(stateDir, { recursive: true }); await mkdir(workDir, { recursive: true });
    const mapped = (value: string) => value.replace(STATE, stateDir).replace(WORK, workDir);
    const env = Object.fromEntries(Object.entries(composeEnvironment(c.composeFile)).map(([k, v]) => [k, mapped(v)]));
    const child = spawn(this.binary, ['container-run'], {
      env: {
        ...Object.fromEntries(Object.entries(this.baseEnv).filter(([key, value]) => value !== undefined && !/^(POCKYMOE|REMOTE_CODEX)_/.test(key))) as Record<string, string>,
        // What the sandbox image sets (containers/sandbox), under the state volume.
        XDG_CONFIG_HOME: join(stateDir, '.config'), XDG_CACHE_HOME: join(stateDir, '.cache'), CODEX_HOME: join(stateDir, '.codex'),
        CLAUDE_CONFIG_DIR: join(stateDir, '.claude'), NPM_CONFIG_PREFIX: join(stateDir, '.local'),
        POCKYMOE_E2E_FAKE_RUNTIME: '1',
        ...env,
      },
      stdio: ['ignore', 'pipe', 'pipe'],
    });
    child.stdout?.on('data', (data) => this.log(`[sandbox ${c.name}] ${String(data)}`));
    child.stderr?.on('data', (data) => this.log(`[sandbox ${c.name}] ${String(data)}`));
    this.running.set(c.composeId, child);
    this.track(child);
  }

  private async stopProcess(composeId: string) {
    const child = this.running.get(composeId);
    this.running.delete(composeId);
    if (!child || child.exitCode !== null || child.signalCode !== null) return;
    await new Promise<void>((done) => {
      const timer = setTimeout(() => child.kill('SIGKILL'), 10_000);
      child.once('exit', () => { clearTimeout(timer); done(); });
      child.kill('SIGTERM');
    });
  }

  /** Files in a volume directory, or `null` when the volume does not exist. */
  async files(name: string) { return readdir(this.volume(name)).catch(() => null); }
}
