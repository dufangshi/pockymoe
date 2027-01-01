import { Fixture } from './helpers/account-key-fixture';
import { test, expect } from '@playwright/test';
import { mkdtemp, mkdir } from 'node:fs/promises';
import { resolve, join } from 'node:path';
import { randomBytes } from 'node:crypto';
import { createServer, request as httpRequest } from 'node:http';
import { Readable } from 'node:stream';
import { WebSocketServer } from 'ws';

test.use({ actionTimeout: 15_000 });
async function freePort() {
  const server = createServer();
  await new Promise<void>(done => server.listen(0, '127.0.0.1', done));
  const port = (server.address() as { port: number }).port;
  await new Promise<void>(done => server.close(() => done()));
  return port;
}

async function isolatedRelay(browser: import('@playwright/test').Browser, info: import('@playwright/test').TestInfo, secure: boolean) {
  const root = await mkdtemp(resolve('.local/port-preview-'));
  await mkdir(join(root, 'home'));
  const fixture = new Fixture(root, browser, info);
  const port = await freePort();
  Object.defineProperty(fixture, 'base', { value: `http://localhost:${port}` });
  fixture.start('relay', { PORT: String(port), POCKYMOE_RELAY_DATA_DIR: join(root, 'relay'),
    POCKYMOE_RELAY_REGISTRATION_ENABLED: 'true', POCKYMOE_RELAY_WEB_DIST_DIR: resolve('apps/supervisor-web/dist'),
    POCKYMOE_PUBLIC_BASE_URL: fixture.base, POCKYMOE_PORT_PREVIEW_BASE_URL: secure ? 'https://preview.example.test' : `http://preview.localhost:${port}` });
  return fixture;
}

test('device settings and CLI share the same revocable guest link on a protected device', async ({ browser }, info) => {
  const fixture = await isolatedRelay(browser, info, true);
  const service = createServer((_request, response) => response.end('isolated guest site'));
  await new Promise<void>(done => service.listen(0, '127.0.0.1', done));
  const port = (service.address() as { port: number }).port;
  const visit = (link: string, cookie = '') => new Promise<number>((done, fail) => {
    const request = httpRequest(fixture.base, { headers: { host: new URL(link).host, cookie }, signal: AbortSignal.timeout(10_000) }, response => {
      response.resume();
      done(response.statusCode!);
    });
    request.on('error', fail); request.end();
  });
  try {
    await expect.poll(() => fixture.api('/healthz').then(result => result.status).catch(() => 0)).toBe(200);
    const owner = await fixture.account('guest-test');
    const supervisorPort = String(await freePort());
    const device = await fixture.device(owner, 1, { PORT: supervisorPort, POCKYMOE_RELAY_SUPERVISOR_PORT: supervisorPort });
    await fixture.bind(owner, device);
    const cli = async (...args: string[]) => {
      const result = await fixture.cli(['--cli-config', device.cli, 'preview', ...args]);
      expect(result.code).toBe(0);
      return result.data;
    };
    const mapping = await cli('create', '--port', String(port), '--label', 'Guest site');
    const { page } = owner;
    await page.goto(`${fixture.base}/desktop/devices/${device.id}?tab=settings&section=ports`);
    const panel = page.locator('.port-manager');
    await panel.getByRole('button', { name: 'Private', exact: true }).click();
    await panel.getByRole('button', { name: 'Passphrase' }).click();
    const passphrase = randomBytes(20).toString('hex');
    fixture.secrets.push(passphrase);
    await panel.getByLabel(/at least 8/).fill(passphrase);
    await panel.getByRole('button', { name: 'Create guest link' }).click();
    const protectedUrl = await panel.getByRole('link').getAttribute('href');
    expect(protectedUrl).not.toBe(mapping.url);
    expect((await cli('list')).mappings[0].sharing.url).toBe(protectedUrl);
    expect(await visit(protectedUrl!)).toBe(401);
    const guestCookie = await new Promise<string>((done, fail) => {
      const address = new URL(protectedUrl!);
      const request = httpRequest(fixture.base + '/.pockymoe/preview-unlock', {
        method: 'POST', signal: AbortSignal.timeout(10_000),
        headers: { host: address.host, origin: address.origin, 'content-type': 'application/x-www-form-urlencoded' },
      }, response => {
        response.resume();
        const cookie = response.headers['set-cookie']?.[0]?.split(';')[0];
        if (response.statusCode !== 303 || !cookie) fail(new Error('The guest could not unlock the service'));
        else done(cookie);
      });
      request.on('error', fail); request.end(new URLSearchParams({ password: passphrase }).toString());
    });
    expect(await visit(protectedUrl!, guestCookie)).toBe(200);
    const shared = await cli('share', String(port), '--mode', 'public');
    await expect.poll(() => visit(shared.sharing.url)).toBe(200);
    expect(await visit(protectedUrl!, guestCookie)).toBe(404);
    expect(await visit(mapping.url)).toBe(401);
    await page.reload();
    await panel.getByRole('button', { name: 'Public' }).click();
    await panel.getByRole('button', { name: 'Private', exact: true }).click();
    await panel.getByRole('button', { name: 'Revoke guest link' }).click();
    await expect.poll(() => visit(shared.sharing.url)).toBe(404);
    expect((await cli('list')).mappings[0].sharing.mode).toBe('private');
    await page.setViewportSize({ width: 390, height: 844 });
    await page.evaluate(() => localStorage.setItem('pockymoe.phoneDock', 'on'));
    await page.goto(device.url);
    await page.getByRole('navigation', { name: 'Thread navigation' }).getByRole('button', { name: 'More actions' }).click();
    const more = page.getByRole('dialog', { name: 'More actions' });
    await more.getByRole('button', { name: /^Port mappings/ }).click();
    await expect(more).toBeHidden();
    const dock = page.getByTestId('workbench-inspector');
    await expect(dock.getByTestId('thread-ports')).toContainText('Guest site');
    await dock.locator('[data-dock-view="web"]').click();
    await dock.getByRole('button', { name: 'Port mappings', exact: true }).click();
    await expect(dock.getByTestId('thread-ports')).toContainText('Guest site');
    await dock.getByTestId('workbench-close-inspector').click();
    await expect(page.getByRole('textbox', { name: 'Prompt', exact: true })).toBeVisible();
  } finally {
    await fixture.close();
    service.closeAllConnections(); service.close();
  }
});

test('a long-term guest link survives restarts and never shows the service that took its port', async ({ browser }, info) => {
  const fixture = await isolatedRelay(browser, info, true);
  // Every process can be started again with what it was started with.
  const started: [string, Record<string, string>][] = [];
  const start = fixture.start.bind(fixture);
  fixture.start = (mode, extra) => { started.push([mode, extra]); start(mode, extra); };
  const site = (body: string) => createServer((_request, response) => response.end(body));
  const listen = (server: ReturnType<typeof site>, port: number) => new Promise<void>((done, fail) => {
    server.once('error', fail); server.listen(port, '127.0.0.1', done);
  });
  const first = site('first site');
  const second = site('second site');
  await listen(first, 0);
  const port = (first.address() as { port: number }).port;
  const visit = (link: string) => new Promise<string>((done, fail) => {
    const request = httpRequest(fixture.base, { headers: { host: new URL(link).host }, signal: AbortSignal.timeout(10_000) }, async response => {
      let body = ''; for await (const part of response) body += String(part);
      done(`${response.statusCode} ${response.headers['x-pockymoe-gateway'] ?? body}`);
    });
    request.on('error', fail); request.end();
  }).catch(() => 'unreachable');
  try {
    await expect.poll(() => fixture.api('/healthz').then(result => result.status).catch(() => 0)).toBe(200);
    const owner = await fixture.account('long-term');
    const supervisorPort = String(await freePort());
    const device = await fixture.device(owner, 1, { PORT: supervisorPort, POCKYMOE_RELAY_SUPERVISOR_PORT: supervisorPort });
    await fixture.bind(owner, device);
    const supervisor = fixture.processes.at(-1)!;
    const cli = async (...args: string[]) => {
      const result = await fixture.cli(['--cli-config', device.cli, 'preview', ...args]);
      expect(result.code, args[0]).toBe(0);
      return result.data;
    };
    const mapping = await cli('create', '--port', String(port), '--label', 'Long site');
    expect(mapping).toMatchObject({ persistent: false, sharing: { mode: 'private' } });
    const shared = await cli('share', String(port), '--mode', 'public');
    expect(shared).toMatchObject({ id: mapping.id, persistent: true, promoted: true, sharing: { mode: 'public', expiresAt: null } });
    const link: string = shared.sharing.url;
    await expect.poll(() => visit(link)).toBe('200 first site');

    // The device restarts: same address, same access.
    await new Promise<void>(done => { supervisor.once('exit', () => done()); supervisor.kill('SIGTERM'); });
    start(...started.find(([mode]) => mode === 'relay-supervisor')!);
    await expect.poll(() => visit(link), { timeout: 30_000 }).toBe('200 first site');

    // The thread's tool rail counts what can be used.
    const { page } = owner;
    await page.goto(device.url);
    const rail = page.getByRole('button', { name: /^Port mappings/ });
    await expect(rail).toHaveAccessibleName('Port mappings · 1 available');

    // Another service takes the port. No visitor ever sees it.
    first.closeAllConnections();
    await new Promise<void>(done => first.close(() => done()));
    await listen(second, port);
    const seen = new Set<string>();
    await expect.poll(async () => { const answer = await visit(link); seen.add(answer); return answer; }).toBe('503 paused');
    expect([...seen].join()).not.toContain('second site');
    expect((await cli('list')).mappings[0]).toMatchObject({ id: mapping.id, forwarding: 'paused', sharing: { url: link } });
    await expect(rail).toHaveAccessibleName('Port mappings');

    await rail.click();
    const panel = page.locator('.port-manager');
    await panel.getByRole('button', { name: 'Bind again' }).click();
    const dialog = page.getByRole('dialog', { name: 'Bind to the service running now?' });
    await expect(dialog).toContainText(`127.0.0.1:${port} is now served by`);
    await expect(dialog).not.toContainText('without a readable name');
    await expect(dialog).toContainText('(Public, until revoked)');
    expect(await visit(link)).toBe('503 paused');
    await dialog.getByRole('button', { name: 'Bind again' }).click();
    await expect.poll(() => visit(link)).toBe('200 second site');
    await expect(rail).toHaveAccessibleName('Port mappings · 1 available');

    // A new kind of access replaces the address, with the end that was chosen.
    await panel.getByRole('button', { name: 'Public' }).click();
    await panel.getByRole('button', { name: 'Passphrase' }).click();
    const passphrase = randomBytes(20).toString('hex');
    fixture.secrets.push(passphrase);
    await panel.getByLabel(/at least 8/).fill(passphrase);
    await panel.getByRole('combobox', { name: 'Lasts' }).click();
    await page.getByRole('option', { name: '1 day' }).click();
    await panel.getByRole('button', { name: 'Replace guest link' }).click();
    await expect.poll(() => visit(link)).toBe('404 not-mapped');
    const { sharing } = (await cli('list')).mappings[0];
    expect(sharing.mode).toBe('password');
    expect(Math.abs(sharing.expiresAt - Date.now() - 86_400_000)).toBeLessThan(60_000);
    expect(await visit(sharing.url)).toMatch(/^401 /);
    await cli('share', String(port), '--mode', 'private');
    await expect.poll(() => visit(sharing.url)).toBe('404 not-mapped');
    expect((await cli('list')).mappings[0]).toMatchObject({ persistent: true, sharing: { mode: 'private' } });
  } finally {
    await fixture.close();
    for (const server of [first, second]) { server.closeAllConnections(); server.close(); }
  }
});

test('private device ports support browser links, HTTP streaming, WebSocket and immediate revocation', async ({ browser }, testInfo) => {
  const fixture = await isolatedRelay(browser, testInfo, false);
  const { base, password } = fixture;
  const api = fixture.api.bind(fixture);
  let streamClosed = false;
  let observedCookies = '';
  const service = createServer(async (req, res) => {
    if (req.method !== 'HEAD') observedCookies = req.headers.cookie ?? '';
    if (req.url === '/blocked') { res.writeHead(403); res.end('Blocked request. This host is not allowed.'); return; }
    if (req.url === '/forbidden') { res.writeHead(403); res.end('Login required'); return; }
    if (req.url === '/sse') {
      res.writeHead(200, { 'content-type': 'text/event-stream' });
      res.write('data: immediate\n\n');
      req.on('close', () => { streamClosed = true; });
      return;
    }
    if (req.url === '/echo') {
      const parts: Buffer[] = []; for await (const part of req) parts.push(part);
      res.writeHead(201, { 'content-type': 'application/octet-stream' }); res.end(Buffer.concat(parts)); return;
    }
    if (req.url === '/redirect') {
      res.writeHead(302, { location: `http://localhost:${(service.address() as { port: number }).port}/app?q=1` }); res.end(); return;
    }
    if (req.url === '/asset.bin') { res.end(Buffer.from([0, 255, 12, 0, 128])); return; }
    res.writeHead(200, { 'content-type': 'text/html', 'set-cookie': 'app=value; Domain=localhost; Path=/; HttpOnly' });
    res.end(`<!doctype html><html><body><h1>Device web preview</h1><p id="ws">Connecting</p><script>
      const socket=new WebSocket('ws://'+location.host+'/ws');
      socket.onopen=()=>socket.send('hot reload');
      socket.onmessage=e=>document.querySelector('#ws').textContent=e.data;
      socket.onclose=()=>document.querySelector('#ws').textContent='Disconnected';
    </script></body></html>`);
  });
  const wsServer = new WebSocketServer({ server: service, path: '/ws' });
  wsServer.on('connection', socket => socket.on('message', data => socket.send(data.toString())));
  const port = await freePort();
  // Native fetch in Node 24 ignores an explicitly supplied Host header. Use
  // node:http to reach the isolated listener with the actual preview authority.
  const fetchPreview = (url: URL, cookie?: string, init: RequestInit = {}) => new Promise<Response>((done, reject) => {
    const req = httpRequest(base + url.pathname + url.search, {
      method: init.method ?? 'GET', headers: { host: url.host, ...(cookie ? { cookie } : {}), ...init.headers },
      signal: init.signal ?? AbortSignal.timeout(10_000),
    }, res => {
      const headers = new Headers();
      for (const [name, value] of Object.entries(res.headers)) {
        for (const item of Array.isArray(value) ? value : [value]) if (item !== undefined) headers.append(name, item);
      }
      done(new Response(Readable.toWeb(res) as ReadableStream<Uint8Array>, { status: res.statusCode!, headers }));
    });
    req.on('error', reject); req.end(init.body);
  });
  try {
    await expect.poll(() => api('/healthz').then(result => result.status).catch(() => 0)).toBe(200);
    const account = await fixture.account('owner');
    const { page, context, cookie: owner } = account;
    const recipient = await fixture.account('other');
    const other = recipient.cookie;
    const sp = await freePort();
    const device = await fixture.device(account, 1, { PORT: String(sp), POCKYMOE_RELAY_SUPERVISOR_PORT: String(sp) });
    const { api: deviceApi, id: deviceId } = device;
    async function cli(...args: string[]) {
      const result = await fixture.cli(['--cli-config', device.cli, 'preview', ...args]);
      expect(result.code).toBe(0);
      return result.data;
    }
    // Real local CLI reserves a stable address while nothing is listening yet.
    const reserved = await cli('create', '--port', String(port), '--label', 'Test website');
    expect(reserved.hostname).toBe(`p-${reserved.id}.preview.localhost`);
    expect(reserved.url).not.toContain('__rc_launch');
    expect((await cli('create', '--port', String(port))).id).toBe(reserved.id);
    expect((await cli('check', String(port))).check.status).toBe('serviceNotRunning');
    await new Promise<void>(done => service.listen(port, '127.0.0.1', done));
    const ready = await cli('check', String(port), '--websocket-path', '/ws');
    expect(ready.check.status).toBe('httpReady');
    expect(ready.check.websocket).toBe('handshakeAccepted');
    expect((await cli('check', String(port), '--path', '/blocked')).check.status).toBe('hostRejected');
    expect((await cli('check', String(port), '--path', '/forbidden')).check.status).toBe('httpError');
    expect((await cli('check', String(port), '--websocket-path', '/missing-ws')).check.websocket).toBe('handshakeFailed');
    expect((await cli('list')).mappings[0].id).toBe(reserved.id);
    await page.goto(device.url);
    const managerButton = page.getByRole('button', { name: /^Port mappings/, pressed: false });
    await expect(managerButton.getByTestId('ports-count')).toHaveText('1');
    await managerButton.click();
    const manager = page.getByTestId('workbench-inspector').getByTestId('thread-ports');
    await expect(page.getByRole('textbox', { name: 'Prompt', exact: true })).toBeEditable();
    await expect(manager.getByRole('button', { name: 'Enable', exact: true })).toBeEnabled();
    const bounds = (await manager.boundingBox())!;
    expect(bounds.x).toBeGreaterThanOrEqual(0);
    expect(bounds.x + bounds.width).toBeLessThanOrEqual(page.viewportSize()!.width);
    await manager.getByRole('spinbutton', { name: 'HTTP port' }).fill(String(port));
    await manager.getByRole('textbox', { name: 'Port label' }).fill('Test website');
    const enableResponse = page.waitForResponse(r => r.url().includes('/api/port-mappings') && r.request().method() === 'POST');
    await manager.getByRole('button', { name: 'Enable', exact: true }).click();
    expect((await enableResponse).headers()['x-rcd-encrypted']).toBeTruthy();
    await expect(manager.getByText('Test website', { exact: true })).toBeVisible();
    await expect(manager.getByText(`127.0.0.1:${port}`, { exact: true })).toBeVisible();
    await manager.getByRole('button', { name: 'Check now' }).click();
    await expect(manager.getByText('Online', { exact: true })).toBeVisible();
    await page.screenshot({ path: testInfo.outputPath('port-mappings-manager.png') });
    await page.getByTestId('workbench-close-inspector').click();
    await expect(manager).toBeHidden();
    const mapping = (await api(deviceApi + '/port-mappings', 'GET', undefined, owner)).data.mappings[0];
    // Idempotent enabling, validation and owner-only control.
    expect((await api(deviceApi + '/port-mappings', 'POST', { port }, owner)).data.id).toBe(mapping.id);
    expect((await api(deviceApi + '/port-mappings', 'POST', { port: sp }, owner)).status).toBe(400);
    expect((await api(deviceApi + '/port-mappings', 'POST', { port: 0 }, owner)).status).toBe(400);
    expect((await api(deviceApi + '/port-mappings', 'POST', { port }, other)).status).toBe(401);
    expect((await api('/relay/grants', 'POST', { deviceId, targetIdentifier: 'other', scope: 'device', threadAccess: 'control', workspaceAccess: 'write', canCreateThreads: true }, owner)).status).toBe(200);
    expect((await api(deviceApi + '/port-mappings', 'POST', { port }, other)).status).toBe(403);
    const openPath = `/relay/devices/${deviceId}/port-mappings/${mapping.id}/open`;
    expect((await api(openPath, 'POST', { path: '/' }, other)).status).toBe(403);
    expect((await api(openPath, 'POST', { path: '//evil.test' }, owner)).status).toBe(400);
    await fixture.bind(account, device);
    await managerButton.click();
    // Real browser navigation through the public-style distinct origin, including WS.
    const direct = await context.newPage();
    await direct.goto(reserved.url + 'app?q=1');
    await expect(direct.getByRole('heading', { name: 'Device web preview' })).toBeVisible();
    await expect(direct.locator('#ws')).toHaveText('hot reload');
    expect(new URL(direct.url()).pathname).toBe('/app');
    expect(new URL(direct.url()).search).toBe('?q=1');
    await direct.close();
    // A fresh browser must enter sign-in; a different owner cannot redeem the link.
    const fresh = await context.browser()!.newContext();
    try {
      const anonymous = await fresh.newPage();
      await anonymous.goto(reserved.openUrl);
      await expect(anonymous).toHaveURL(/\/relay-portal\?returnTo=/);
      expect(decodeURIComponent(new URL(anonymous.url()).searchParams.get('returnTo')!)).toContain(`/devices/${deviceId}/ports/${reserved.id}`);
      await anonymous.getByRole('textbox', { name: 'Email or username', exact: true }).fill('owner');
      await anonymous.getByLabel('Password', { exact: true }).fill(password);
      await anonymous.getByRole('button', { name: 'Sign in', exact: true }).click();
      await expect(anonymous.getByRole('heading', { name: 'Device web preview' })).toBeVisible();
      await expect(anonymous.locator('#ws')).toHaveText('hot reload');
      await fresh.clearCookies();
      await fresh.addCookies(recipient.cookies);
      const refused = anonymous.waitForResponse(response => new URL(response.url()).pathname === openPath && response.request().method() === 'POST');
      await anonymous.goto(reserved.openUrl);
      expect((await refused).status()).toBe(403);
      expect(new URL(anonymous.url()).host).toBe(new URL(base).host);
    } finally { await fresh.close(); }
    const popupPromise = page.waitForEvent('popup');
    await manager.getByRole('button', { name: 'Open', exact: true }).click();
    const preview = await popupPromise;
    await expect(preview.getByRole('heading', { name: 'Device web preview' })).toBeVisible();
    await expect(preview.locator('#ws')).toHaveText('hot reload');
    expect(new URL(preview.url()).hostname).toBe(`p-${mapping.id}.preview.localhost`);
    expect(new URL(preview.url()).searchParams.has('__rc_launch')).toBe(false);
    const browserCookie = (await context.cookies(preview.url())).find(c => c.name === 'rc_port_preview')!;
    expect(browserCookie.httpOnly).toBe(true);
    const url = new URL(preview.url());
    const cookie = `rc_port_preview=${browserCookie.value}; remote_codex_relay_session=NEVER_FORWARD; app=value`;
    expect((await fetchPreview(url)).status).toBe(401);
    expect((await fetchPreview(url, undefined, { method: 'POST', headers: { accept: 'text/html', 'sec-fetch-mode': 'navigate' } })).status).toBe(401);
    const payload = randomBytes(512 * 1024 + 37);
    url.pathname = '/echo';
    const echo = await fetchPreview(url, cookie, { method: 'POST', body: payload });
    expect(echo.status).toBe(201); expect(Buffer.from(await echo.arrayBuffer()).equals(payload)).toBe(true);
    expect(observedCookies).toBe('app=value');
    url.pathname = '/asset.bin';
    // Short responses can finish before the WS handshake/control frame settles;
    // exercise that ordering repeatedly without retries masking lost bytes.
    for (let n = 0; n < 20; n++) {
      const asset = await fetchPreview(url, cookie);
      const bytes = Buffer.from(await asset.arrayBuffer());
      expect(asset.status, bytes.toString()).toBe(200);
      expect(bytes).toEqual(Buffer.from([0, 255, 12, 0, 128]));
    }
    url.pathname = '/redirect';
    expect((await fetchPreview(url, cookie)).headers.get('location')).toBe(`${url.origin}/app?q=1`);
    url.pathname = '/echo';
    expect((await fetchPreview(url, cookie, { method: 'POST', headers: { origin: 'https://evil.test' } })).status).toBe(403);
    url.pathname = '/sse';
    const abort = new AbortController();
    const streaming = await fetchPreview(url, cookie, { signal: abort.signal });
    const reader = streaming.body!.getReader();
    expect(new TextDecoder().decode((await reader.read()).value)).toContain('data: immediate');
    abort.abort(); await expect.poll(() => streamClosed).toBe(true);
    // A launch ticket is single-use and cannot authorize another mapping/owner.
    const handoff = new URL((await api(`${openPath}?lease=${reserved.leaseId}`, 'POST', { path: '/' }, owner)).data.url);
    expect((await fetchPreview(handoff)).status).toBe(303);
    expect((await fetchPreview(handoff)).status).toBe(401);
    await manager.getByRole('button', { name: 'Stop', exact: true }).click();
    await page.getByRole('dialog', { name: /Stop mapping/ }).getByRole('button', { name: 'Stop', exact: true }).click();
    await expect(manager.getByText('No enabled ports.')).toBeVisible();
    await expect(preview.locator('#ws')).toHaveText('Disconnected');
    url.pathname = '/'; expect((await fetchPreview(url, cookie)).status).toBe(404);
    // A chat-localhost link prompts; cancelling cannot re-enable the stopped port.
    await page.getByTestId('workbench-close-inspector').click();
    await expect(managerButton).toBeVisible();
    await expect(managerButton.getByTestId('ports-count')).toHaveCount(0);
    await page.locator('.thread-graph-scroll-content').evaluate((node, port) => {
      const link = document.createElement('a'); link.href = `http://localhost:${port}/app?q=1#section`;
      link.textContent = 'Open local test app'; node.prepend(link);
    }, port);
    await page.getByRole('link', { name: 'Open local test app' }).click();
    const confirm = page.getByRole('dialog', { name: 'Open device web service?' });
    await expect(confirm).toBeVisible();
    await confirm.getByRole('button', { name: 'Cancel', exact: true }).click();
    expect((await cli('list')).mappings).toEqual([]);
    await page.getByRole('link', { name: 'Open local test app' }).click();
    await expect(confirm.getByRole('button', { name: 'Enable and open' })).toBeEnabled();
    const linkedPromise = page.waitForEvent('popup');
    await confirm.getByRole('button', { name: 'Enable and open' }).click();
    const linked = await linkedPromise;
    await expect(linked.getByRole('heading', { name: 'Device web preview' })).toBeVisible();
    await expect(linked.locator('#ws')).toHaveText('hot reload');
    expect(new URL(linked.url()).pathname + new URL(linked.url()).search + new URL(linked.url()).hash).toBe('/app?q=1#section');
    expect((await fetchPreview(new URL(linked.url()), cookie)).status).toBe(401);
    const newCookie = (await context.cookies(linked.url())).find(c => c.name === 'rc_port_preview')!;
    expect((await api('/relay/auth/logout', 'POST', {}, owner)).status).toBe(200);
    expect((await fetchPreview(new URL(linked.url()), `rc_port_preview=${newCookie.value}`)).status).toBe(401);
    await expect(linked.locator('#ws')).toHaveText('Disconnected');
    await linked.reload();
    await expect(linked).toHaveURL(/\/relay-portal\?returnTo=/);
    expect((await cli('stop', String(port))).stopped).toBe(true);
    expect((await cli('list')).mappings).toEqual([]);
    await page.screenshot({ path: testInfo.outputPath('port-preview-toolbar.png') });
    await linked.close(); await preview.close();
  } finally {
    await fixture.close();
    for (const client of wsServer.clients) client.terminate();
    wsServer.close(); service.closeAllConnections();
    await new Promise<void>(done => service.close(() => done()));
  }
});
