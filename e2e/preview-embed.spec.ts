// Port previews in frames of the Pockymoe Web (#179): a real Relay and a
// relay-mode Supervisor, apps on the device's loopback, a real browser.
//
// Same-site topology, as in production (app./relay. and p-*.example.com):
//   Relay and its Web   http://remote.pm.localhost:<relay port>
//   previews            http://p-<id>.pm.localhost:<relay port>
//   foreign same-site   http://evil.pm.localhost:19994  (not the Web)
//   cross-site page     http://127.0.0.1:19995
//
// Set E2E_OPENVSCODE_SERVER to an openvscode-server directory (the pinned
// release) to also edit, save and use the terminal in an embedded editor.
import { test, expect, type Page, type FrameLocator } from '@playwright/test';
import dns from 'node:dns';
import { spawn, type ChildProcess } from 'node:child_process';
import { createServer, type Server } from 'node:http';
import { mkdir, mkdtemp, readFile, writeFile } from 'node:fs/promises';
import { join, resolve } from 'node:path';
import { Fixture, ok, type Account, type Device } from './helpers/account-key-fixture';

// Chromium resolves *.localhost to loopback; the test process's resolver may
// not. Only this process's own requests (fixture API calls) use this.
const lookup = dns.lookup;
(dns as any).lookup = (host: string, options: any, callback: any) => {
  if (typeof options === 'function') { callback = options; options = {}; }
  if (/\.localhost$/i.test(host)) return options?.all ? callback(null, [{ address: '127.0.0.1', family: 4 }]) : callback(null, '127.0.0.1', 4);
  return (lookup as any)(host, options, callback);
};

const RELAY_PORT = Number(process.env.E2E_API_PORT ?? 19991);
const SITE = 'pm.localhost';
const WEB = `http://remote.${SITE}:${RELAY_PORT}`;
const EVIL = `http://evil.${SITE}:19994`;
const CROSS = 'http://127.0.0.1:19995';
const EMBED_PORT = 18093, PLAIN_PORT = 18094, EDITOR_PORT = 18095;
const OVS = process.env.E2E_OPENVSCODE_SERVER;
const COOKIE = 'rc_port_preview';

type Mapping = { id: string; leaseId: string; embed: boolean; origin: string; url: string };
const servers: Server[] = [];
function listen(port: number, handler: Parameters<typeof createServer>[1]) {
  const server = createServer(handler!);
  servers.push(server);
  return new Promise<void>(done => server.listen(port, '127.0.0.1', done));
}
/** A page on another origin that frames the address in its fragment. */
function framingPage(port: number) {
  return listen(port, (_request, response) => {
    response.writeHead(200, { 'content-type': 'text/html' });
    response.end('<!doctype html><title>framing page</title><iframe id="preview" style="width:90vw;height:80vh"></iframe>'
      + '<script>document.getElementById("preview").src = decodeURIComponent(location.hash.slice(1));</script>');
  });
}
/** An app that forbids every frame, as many do. */
function app(port: number) {
  return listen(port, (_request, response) => {
    response.writeHead(200, { 'content-type': 'text/html', 'x-frame-options': 'DENY',
      'content-security-policy': "default-src 'self'; frame-ancestors 'none'" });
    response.end('<!doctype html><title>Embed probe</title><h1 id="probe">probe ok</h1>');
  });
}

async function previewMapping(f: Fixture, device: Device, port: number, extra: string[] = []): Promise<Mapping> {
  const result = await f.cli(['--cli-config', device.cli, 'preview', 'create', '--port', String(port), '--label', `Port ${port}`, ...extra]);
  expect(result.code, result.output.slice(0, 300)).toBe(0);
  f.secrets.push(result.data.leaseId);
  return result.data;
}
/** What `EmbeddedPreview` does: POST open, then the frame goes to the launch address. */
async function launch(page: Page, device: Device, mapping: Mapping, path = '/') {
  const result = await page.evaluate(async ({ url, path }) => {
    const response = await fetch(url, { method: 'POST', credentials: 'same-origin', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ path }) });
    return { status: response.status, url: response.ok ? (await response.json()).url as string : null };
  }, { url: `/relay/devices/${device.id}/port-mappings/${mapping.id}/open?lease=${encodeURIComponent(mapping.leaseId)}`, path });
  expect(result.status, 'open').toBe(200);
  return result.url!;
}
async function frame(page: Page, src: string): Promise<FrameLocator> {
  await page.evaluate(src => {
    document.getElementById('preview')?.remove();
    const frame = document.createElement('iframe');
    frame.id = 'preview'; frame.title = 'Preview'; frame.src = src;
    frame.style.cssText = 'position:fixed;left:0;top:0;width:100vw;height:100vh;z-index:2147483647;border:0;background:#fff';
    document.body.appendChild(frame);
  }, src);
  return page.frameLocator('#preview');
}
const refusedToFrame = (page: Page, origin: string) => page.waitForEvent('console', {
  // Chromium: "Framing '<url>' violates the following Content Security Policy directive: …".
  predicate: message => message.text().includes(`'${origin}/`) && message.text().includes('frame-ancestors'), timeout: 20_000 });

test('the thread dock opens a mapped site only after selection', async ({ browser }, info) => {
  const root = await mkdtemp(join(resolve('.scratch'), 'site-dock-'));
  await mkdir(join(root, 'home'));
  const fixture = new Fixture(root, browser, info);
  Object.defineProperty(fixture, 'base', { value: WEB });
  try {
    fixture.start('relay', { PORT: String(RELAY_PORT), POCKYMOE_RELAY_DATA_DIR: join(root, 'relay'),
      POCKYMOE_RELAY_REGISTRATION_ENABLED: 'true', POCKYMOE_PUBLIC_BASE_URL: WEB,
      POCKYMOE_PORT_PREVIEW_BASE_URL: `http://${SITE}:${RELAY_PORT}`, POCKYMOE_RELAY_WEB_DIST_DIR: resolve('apps/supervisor-web/dist') });
    await expect.poll(() => fetch(WEB + '/healthz').then(response => response.status).catch(() => 0)).toBe(200);
    const owner = await fixture.account('studio-owner');
    const device = await fixture.device(owner, 1, { POCKYMOE_RELAY_SERVER_URL: `http://127.0.0.1:${RELAY_PORT}` });
    const cli = fixture.cli.bind(fixture);
    fixture.cli = (args, env) => cli(args.map(arg => arg.split(WEB).join(`http://127.0.0.1:${RELAY_PORT}`)), env);
    await fixture.bind(owner, device);
    await previewMapping(fixture, device, EMBED_PORT, ['--embed']);
    await app(EMBED_PORT);
    const page = owner.page;
    await page.goto(device.url);
    await page.getByRole('button', { name: 'Thread panel', exact: true }).click();
    const dock = page.getByTestId('workbench-inspector');
    await dock.locator('[data-dock-view="web"]').click();
    const site = dock.getByRole('button', { name: new RegExp(`Port ${EMBED_PORT}`) });
    await expect(site).toBeVisible();
    await expect(dock.locator('iframe')).toHaveCount(0);
    await site.click();
    await expect(dock.frameLocator('iframe').locator('#probe')).toHaveText('probe ok');
    await dock.locator('[data-dock-view="files"]').click();
    await expect(page.locator('[data-embedded-preview]')).toHaveCount(0);
  } finally {
    for (const server of servers.splice(0)) server.close();
    await fixture.close();
  }
});

test('embeddable previews open in a frame of the Web, and only there', async ({ browser }, info) => {
  test.setTimeout(OVS ? 420_000 : 180_000);
  const root = await mkdtemp(join(resolve('.scratch'), 'preview-embed-e2e-'));
  await mkdir(join(root, 'home'));
  const f = new Fixture(root, browser, info);
  Object.defineProperty(f, 'base', { value: WEB });
  let editor: ChildProcess | undefined;
  try {
    f.start('relay', { PORT: String(RELAY_PORT), POCKYMOE_RELAY_DATA_DIR: join(root, 'relay'),
      POCKYMOE_RELAY_REGISTRATION_ENABLED: 'true', POCKYMOE_PUBLIC_BASE_URL: WEB,
      POCKYMOE_PORT_PREVIEW_BASE_URL: `http://${SITE}:${RELAY_PORT}`, POCKYMOE_RELAY_WEB_DIST_DIR: resolve('apps/supervisor-web/dist') });
    await expect.poll(() => fetch(WEB + '/healthz').then(r => r.status).catch(() => 0)).toBe(200);
    await Promise.all([app(EMBED_PORT), app(PLAIN_PORT), framingPage(19994), framingPage(19995)]);
    const owner: Account = await f.account('embed-owner');
    for (const origin of [EVIL, CROSS]) await owner.context.grantPermissions(['local-network-access'], { origin }).catch(() => {});
    // The device reaches the Relay by address; links use the public origin.
    const device = await f.device(owner, 1, { POCKYMOE_RELAY_SERVER_URL: `http://127.0.0.1:${RELAY_PORT}` });
    const embedded = await previewMapping(f, device, EMBED_PORT, ['--embed']);
    const plain = await previewMapping(f, device, PLAIN_PORT);
    expect([embedded.embed, plain.embed]).toEqual([true, false]);

    const web = owner.page;
    const document = await web.goto(`${WEB}/desktop/devices/${device.id}`);
    expect(document!.headers()['content-security-policy']).toContain(`frame-src 'self' blob: http://*.${SITE}:${RELAY_PORT};`);
    await expect(web.getByTestId('desktop-devices').getByRole('heading', { level: 1 })).toBeVisible();

    // 1. The launch address signs the frame in: the cookie is set inside it.
    const documents: Promise<{ xfo: string[]; csp: string[] }>[] = [];
    web.on('response', response => {
      if (response.url().startsWith(embedded.origin) && response.request().resourceType() === 'document' && response.status() === 200)
        documents.push(Promise.all([response.headerValues('x-frame-options'), response.headerValues('content-security-policy')]).then(([xfo, csp]) => ({ xfo, csp })));
    });
    let preview = await frame(web, await launch(web, device, embedded));
    await expect(preview.locator('#probe')).toHaveText('probe ok');
    expect((await owner.context.cookies(embedded.origin)).find(c => c.name === COOKIE)?.sameSite).toBe('Lax');
    // The app's X-Frame-Options and frame-ancestors are replaced; its other directives stay.
    expect(await documents.at(-1)).toEqual({ xfo: [], csp: ["default-src 'self'", `frame-ancestors 'self' ${WEB}`] });

    // 2. An ordinary mapping keeps the app's own refusal to be framed.
    const kept = refusedToFrame(web, plain.origin);
    await frame(web, await launch(web, device, plain));
    expect((await kept).text()).toContain("frame-ancestors 'none'");
    await expect(web.frameLocator('#preview').locator('#probe')).toHaveCount(0);

    // 3. Without a session the frame gets the gateway's page, which tells the Web why.
    await web.evaluate(() => {
      (window as any).gatewayMessages = [];
      addEventListener('message', event => (window as any).gatewayMessages.push({ origin: event.origin, data: event.data }));
    });
    await owner.context.clearCookies({ domain: new URL(embedded.origin).hostname });
    preview = await frame(web, `${embedded.origin}/`);
    await expect(preview.getByRole('heading', { name: 'Open this preview again' })).toBeVisible();
    await expect.poll(() => web.evaluate(() => (window as any).gatewayMessages)).toEqual([
      { origin: embedded.origin, data: { type: 'pockymoe-preview-gateway', code: 'sign-in-required' } }]);
    preview = await frame(web, await launch(web, device, embedded));
    await expect(preview.locator('#probe')).toHaveText('probe ok');

    // 4. A same-site page that is not the Web cannot frame the signed-in preview,
    //    although the browser sends it the SameSite=Lax preview cookie.
    const evil = await owner.context.newPage();
    const sent: string[] = [];
    evil.on('request', request => { if (request.url().startsWith(embedded.origin)) void request.allHeaders().then(h => sent.push(h.cookie ?? '')); });
    const refused = refusedToFrame(evil, embedded.origin);
    await evil.goto(`${EVIL}/#${encodeURIComponent(embedded.origin + '/')}`);
    expect((await refused).text()).toContain(`frame-ancestors 'self' ${WEB}`);
    expect(sent.some(cookie => cookie.includes(COOKIE)), 'the same-site frame carried the session').toBe(true);
    await expect(evil.frameLocator('#preview').locator('#probe')).toHaveCount(0);
    await evil.close();

    // 5. A launch address framed by another page: on the same site the browser
    //    keeps the preview cookie (frame-ancestors still refuses the page); cross
    //    site it does not, so a Web on another site cannot embed previews.
    const launchedFrom = async (origin: string) => {
      const context = await browser.newContext(info.project.use);
      await context.addCookies(owner.cookies);
      await context.grantPermissions(['local-network-access'], { origin }).catch(() => {});
      const page = await context.newPage();
      const ticket = ok(await f.api(`/relay/devices/${device.id}/port-mappings/${embedded.id}/open?lease=${encodeURIComponent(embedded.leaseId)}`, 'POST', { path: '/' }, owner.cookie), 'launch').url as string;
      const refused = refusedToFrame(page, embedded.origin);
      await page.goto(`${origin}/#${encodeURIComponent(ticket)}`);
      await refused;
      const names = (await context.cookies(embedded.origin)).map(c => c.name);
      await context.close();
      return names;
    };
    expect(await launchedFrom(EVIL)).toContain(COOKIE);
    expect(await launchedFrom(CROSS)).not.toContain(COOKIE);

    // 6. The editor PR B embeds: open, edit and save a file, run a terminal command.
    if (OVS) {
      const workspace = join(root, 'workspace-1');
      await writeFile(join(workspace, 'hello.txt'), 'hello from the device\n');
      const token = 'tkn' + Math.random().toString(36).slice(2) + Math.random().toString(36).slice(2);
      f.secrets.push(token);
      editor = spawn(join(OVS, 'bin/openvscode-server'), ['--host', '127.0.0.1', '--port', String(EDITOR_PORT), '--connection-token', token,
        '--server-data-dir', join(root, 'ovs/server'), '--user-data-dir', join(root, 'ovs/user'), '--extensions-dir', join(root, 'ovs/ext'),
        '--default-folder', workspace], { stdio: 'ignore', detached: true, env: { PATH: process.env.PATH!, HOME: join(root, 'home') } });
      await expect.poll(() => fetch(`http://127.0.0.1:${EDITOR_PORT}/`).then(r => r.status).catch(() => 0), { timeout: 30_000 }).toBe(403);
      const code = await previewMapping(f, device, EDITOR_PORT, ['--embed']);
      const vscode = await frame(web, await launch(web, device, code, `/?tkn=${token}`));
      await expect(vscode.locator('.monaco-workbench')).toBeVisible({ timeout: 60_000 });
      // Workspace trust asks once for a new folder.
      const trust = vscode.getByRole('button', { name: /Yes, I trust the authors/ });
      if (await trust.waitFor({ timeout: 15_000 }).then(() => true, () => false)) await trust.click({ timeout: 10_000 });
      const command = async (name: string) => {
        await web.keyboard.press('F1');
        await expect(vscode.locator('.quick-input-widget')).toBeVisible();
        await web.keyboard.type(name);
        await expect(vscode.locator('.quick-input-list .monaco-list-row').first()).toContainText(name.split(': ')[1]!);
        await web.keyboard.press('Enter');
      };
      await vscode.locator('.statusbar').click({ position: { x: 400, y: 5 }, timeout: 10_000 });
      await command('View: Show Explorer');
      await vscode.getByRole('treeitem', { name: 'hello.txt' }).click();
      const text = vscode.locator('.monaco-editor .view-lines').first();
      await expect(text).toContainText('hello from the device');
      await text.click();
      await web.keyboard.press('Control+End');
      await web.keyboard.type(' EDITED_IN_FRAME');
      await web.keyboard.press('Control+S');
      await expect.poll(() => readFile(join(workspace, 'hello.txt'), 'utf8'), { timeout: 15_000 }).toContain('EDITED_IN_FRAME');
      await command('Terminal: Create New Terminal');
      await expect(vscode.locator('.xterm').first()).toBeVisible();
      // The first keystrokes can reach a shell that is still starting.
      await expect.poll(async () => {
        await web.keyboard.type('echo TERM_$((6*7)) > term.txt');
        await web.keyboard.press('Enter');
        return readFile(join(workspace, 'term.txt'), 'utf8').catch(() => '');
      }, { timeout: 45_000, intervals: [3_000] }).toContain('TERM_42');
    }
  } finally {
    if (editor?.pid) { try { process.kill(-editor.pid, 'SIGKILL'); } catch { /* exited */ } }
    for (const server of servers) server.close();
    await f.close();
  }
});
