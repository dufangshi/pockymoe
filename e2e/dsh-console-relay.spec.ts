import { expect, test, type Page } from '@playwright/test';
import { execFileSync, spawn, type ChildProcess } from 'node:child_process';
import { randomBytes } from 'node:crypto';
import dns from 'node:dns';
import { existsSync, readFileSync, writeFileSync } from 'node:fs';
import { mkdir, mkdtemp, rm } from 'node:fs/promises';
import { createServer } from 'node:net';
import { homedir } from 'node:os';
import path from 'node:path';

// Native Node fetch does not resolve *.localhost subdomains on all Linux setups;
// Chromium resolves *.localhost natively to 127.0.0.1 per RFC 6761.
const origLookup = dns.lookup;
(dns as unknown as { lookup: unknown }).lookup = (
  host: string,
  options: unknown,
  callback: unknown,
) => {
  if (typeof options === 'function') {
    callback = options;
    options = {};
  }
  const cb = callback as (...args: unknown[]) => void;
  if (/\.localhost$/i.test(host)) {
    return (options as { all?: boolean })?.all
      ? cb(null, [{ address: '127.0.0.1', family: 4 }])
      : cb(null, '127.0.0.1', 4);
  }
  return (origLookup as (...args: unknown[]) => unknown)(host, options, callback);
};

// Embedded DSH console opened inside Pockymoe over a same-site Relay:
// - Boots DSH with `--profile web --patch <dsh-acp-app>`
// - Keeps DSH's login cookie strictly device-side (zero DSH cookies in browser,
//   zero ?token= in iframe URL)
// - Refuses non-owner controllers (403) and guests (401)
// - Saves first-run Preview Notice and official plugin settings into
//   profiles/web/cordis.patch.yml without locking.
test.skip(
  process.env.E2E_REAL_DSH !== '1' || process.env.E2E_DSH_SCRIPTED !== '1',
  'Use E2E_REAL_DSH=1 E2E_DSH_SCRIPTED=1 with an isolated E2E_DSH_HOME and dsh on PATH',
);

const dshHome = path.resolve(process.env.E2E_DSH_HOME ?? '.local/missing-dsh-home');
const model = '["e2e-scripted","scripted"]';

function prepareWebProfile() {
  if (dshHome === path.join(homedir(), '.dsh')) {
    throw new Error('E2E_DSH_HOME must not be the working DSH home');
  }
  const profile = path.join(dshHome, 'profiles', 'web');
  if (!existsSync(path.join(profile, 'package.json'))) {
    execFileSync('dsh', ['--profile', 'web', '--dump-config'], {
      env: { ...process.env, DSH_HOME: dshHome, DSH_TELEMETRY_DISABLED: '1' },
      stdio: 'ignore',
    });
  }
  const patch = path.join(profile, 'cordis.patch.yml');
  const row = `- insert:\n    - id: pockymoe-e2e-scripted-llm\n      name: ${JSON.stringify(path.resolve('e2e/fixtures/dsh-scripted-llm.mjs'))}\n`;
  writeFileSync(patch, row);
  return patch;
}

async function freePort(preferred?: number): Promise<number> {
  if (preferred) return preferred;
  const server = createServer();
  await new Promise<void>((done) => server.listen(0, '127.0.0.1', done));
  const port = (server.address() as { port: number }).port;
  await new Promise<void>((done) => server.close(() => done()));
  return port;
}

async function registerAccount(
  page: Page,
  base: string,
  username: string,
  password: string,
) {
  await page.goto(`${base}/relay-portal?returnTo=%2Frelay-account`);
  await page.getByRole('button', { name: 'Create account', exact: true }).click();
  await page.getByLabel('Email', { exact: true }).fill(`${username}@example.test`);
  await page.getByLabel('Username', { exact: true }).fill(username);
  await page.getByLabel('Password', { exact: true }).fill(password);
  await page.getByLabel('Confirm password', { exact: true }).fill(password);
  await page.locator('form button[type="submit"]').click();
  const group = page.getByRole('group', { name: 'Save your recovery code', exact: true });
  await expect(group).toBeVisible({ timeout: 30_000 });
  const recovery = await group.evaluate((el) =>
    [...el.querySelectorAll('span')].map((span) => span.textContent?.trim()).join('-'),
  );
  await page
    .getByLabel('Type the last 4 characters to confirm', { exact: true })
    .fill(recovery.slice(-4));
  await page
    .getByRole('button', { name: 'I\u2019ve saved it', exact: true })
    .or(page.getByRole('button', { name: "I've saved it", exact: true }))
    .click();
  await expect(
    page.getByRole('heading', { name: /^(Security|Sign-in and security)$/, exact: true }),
  ).toBeVisible({ timeout: 30_000 });
  const session = (await page.context().cookies(base)).find(
    (c) => c.name === 'remote_codex_relay_session',
  );
  expect(session, 'Relay session cookie must exist after sign-in').toBeTruthy();
  return `remote_codex_relay_session=${session!.value}`;
}

test('embeds the native DSH console over Relay, enforces owner-only access, and saves plugin settings', async ({
  browser,
}, testInfo) => {
  test.skip(
    testInfo.project.name !== 'desktop-chromium',
    'Relay DSH console E2E runs on desktop-chromium',
  );
  test.setTimeout(240_000);
  const patchPath = prepareWebProfile();
  await mkdir(path.resolve('.local'), { recursive: true });
  const root = await mkdtemp(path.resolve('.local/dsh-console-relay-'));
  await mkdir(path.join(root, 'home'), { recursive: true });
  const processes: ChildProcess[] = [];
  const logs: string[] = [];
  const env = Object.fromEntries(
    Object.entries(process.env).filter(([key]) => !/^(POCKYMOE|REMOTE_CODEX)_/.test(key)),
  );
  const password = randomBytes(24).toString('hex');
  const rp = await freePort(Number(process.env.E2E_RELAY_PORT) || undefined);
  const sp = await freePort(Number(process.env.E2E_SUPERVISOR_PORT) || undefined);
  const site = 'pm.localhost';
  const base = `http://remote.${site}:${rp}`;
  const binary = path.resolve(process.env.E2E_SECURITY_BINARY ?? 'target/debug/pockymoe');

  const start = (command: string, extra: Record<string, string>) => {
    const proc = spawn(binary, [command], {
      env: {
        ...env,
        HOME: path.join(root, 'home'),
        HOST: '127.0.0.1',
        RUST_LOG: 'info',
        POCKYMOE_ADMIN_USERNAME: 'admin',
        POCKYMOE_ADMIN_PASSWORD: password,
        POCKYMOE_SESSION_SECRET: randomBytes(32).toString('hex'),
        POCKYMOE_RELAY_SESSION_SECRET: randomBytes(32).toString('hex'),
        ...extra,
      },
      stdio: ['ignore', 'pipe', 'pipe'],
    });
    for (const output of [proc.stdout, proc.stderr]) {
      output!.on('data', (data) => logs.push(String(data)));
    }
    processes.push(proc);
  };

  const api = async (route: string, method = 'GET', data?: unknown, cookie?: string) => {
    const response = await fetch(base + route, {
      method,
      headers: {
        origin: base,
        ...(cookie ? { cookie } : {}),
        ...(data !== undefined ? { 'content-type': 'application/json' } : {}),
      },
      ...(data !== undefined ? { body: JSON.stringify(data) } : {}),
      signal: AbortSignal.timeout(60_000),
    });
    const text = await response.text();
    let parsed: unknown = null;
    try {
      parsed = text ? JSON.parse(text) : null;
    } catch {
      parsed = text;
    }
    return { status: response.status, data: parsed as Record<string, any> };
  };

  const ownerCtx = await browser.newContext({
    viewport: { width: 1440, height: 900 },
    locale: 'en-US',
  });
  const memberCtx = await browser.newContext({
    viewport: { width: 1440, height: 900 },
    locale: 'en-US',
  });
  await ownerCtx.grantPermissions(['local-network-access'], { origin: base });
  await memberCtx.grantPermissions(['local-network-access'], { origin: base });
  await ownerCtx.addInitScript(() => localStorage.setItem('remote-codex.locale', 'en'));
  await memberCtx.addInitScript(() => localStorage.setItem('remote-codex.locale', 'en'));

  try {
    start('relay', {
      PORT: String(rp),
      POCKYMOE_RELAY_DATA_DIR: path.join(root, 'relay'),
      POCKYMOE_RELAY_REGISTRATION_ENABLED: 'true',
      POCKYMOE_RELAY_WEB_DIST_DIR: path.resolve('apps/supervisor-web/dist'),
      POCKYMOE_PUBLIC_BASE_URL: base,
      POCKYMOE_PORT_PREVIEW_BASE_URL: `http://${site}:${rp}`,
    });
    await expect.poll(() => api('/healthz').then((r) => r.status).catch(() => 0)).toBe(200);

    const page = await ownerCtx.newPage();
    const ownerCookie = await registerAccount(page, base, 'dshowner', password);
    const memberPage = await memberCtx.newPage();
    const memberCookie = await registerAccount(memberPage, base, 'dshmember', password);
    await memberCtx.close();

    const ownerUserId = (await api('/relay/auth/session', 'GET', undefined, ownerCookie)).data.user.id;
    await ownerCtx.addInitScript(
      (id) =>
        localStorage.setItem(
          `pockymoe.onboarding.v1:${JSON.stringify([location.origin, `relay:${id}`])}`,
          JSON.stringify({ welcomeDismissed: true, completed: [], resume: {} }),
        ),
      ownerUserId,
    );
    expect(
      (await api('/relay/account/preferences', 'PATCH', { requireSafetyCode: false }, ownerCookie))
        .status,
    ).toBe(200);

    const created = await api('/relay/devices', 'POST', { name: 'DSH device' }, ownerCookie);
    expect(created.status).toBe(200);
    const deviceId = created.data.device.id as string;

    start('relay-supervisor', {
      PORT: String(sp),
      POCKYMOE_RELAY_SUPERVISOR_PORT: String(sp),
      POCKYMOE_RELAY_SERVER_URL: `http://127.0.0.1:${rp}`,
      POCKYMOE_RELAY_AGENT_TOKEN: created.data.token,
      POCKYMOE_DATABASE_PATH: path.join(root, 'device.sqlite'),
      POCKYMOE_WORKSPACE_ROOT: path.join(root, 'workspaces'),
      POCKYMOE_ENABLED_AGENT_PROVIDERS: 'acp',
      DSH_HOME: dshHome,
      DSH_TELEMETRY_DISABLED: '1',
    });
    await expect.poll(() => api('/healthz').then((r) => r.data.connectedSupervisors)).toBe(1);

    const deviceApi = `/relay/devices/${deviceId}/api`;
    const work = path.join(root, 'workspace');
    await mkdir(work, { recursive: true });
    const workspace = await api(
      `${deviceApi}/workspaces`,
      'POST',
      { absPath: work, label: 'DSH relay' },
      ownerCookie,
    );
    expect(workspace.status).toBe(200);
    const thread = await api(
      `${deviceApi}/threads/start`,
      'POST',
      {
        workspaceId: workspace.data.id,
        provider: 'acp',
        agentId: 'deepseek',
        model,
        title: 'DSH over Relay',
        approvalMode: 'guarded',
      },
      ownerCookie,
    );
    expect(thread.status, JSON.stringify(thread.data)).toBe(200);
    const threadId = (thread.data.thread?.id ?? thread.data.id) as string;

    // Non-owner device controller and guest are refused on both console endpoints.
    expect(
      (
        await api(
          '/relay/grants',
          'POST',
          {
            deviceId,
            targetIdentifier: 'dshmember',
            scope: 'device',
            threadAccess: 'control',
            workspaceAccess: 'write',
            canCreateThreads: true,
          },
          ownerCookie,
        )
      ).status,
    ).toBe(200);
    expect(
      (await api(`${deviceApi}/threads/${threadId}/harness`, 'POST', { kind: 'console' }, memberCookie))
        .status,
    ).toBe(403);
    expect(
      (await api(`${deviceApi}/management/harnesses/deepseek/console`, 'POST', {}, memberCookie))
        .status,
    ).toBe(403);
    expect(
      (await api(`${deviceApi}/threads/${threadId}/harness`, 'POST', { kind: 'console' })).status,
    ).toBe(401);
    expect(
      (await api(`${deviceApi}/management/harnesses/deepseek/console`, 'POST', {})).status,
    ).toBe(401);

    // Open embedded DSH console from the thread's DSH panel without spawning a popup tab.
    let popupOpened = false;
    ownerCtx.on('page', () => {
      popupOpened = true;
    });
    await page.goto(`${base}/devices/${deviceId}/threads/${threadId}`);
    await page.getByRole('button', { name: 'DeepSeek Harness', exact: true }).click();
    const panel = page.getByTestId('dsh-plugin-panel');
    await expect(panel.getByRole('combobox', { name: 'Run mode' })).toBeEnabled({ timeout: 60_000 });
    await panel.getByRole('button', { name: 'Open console' }).click();

    const dock = page.locator('[data-testid="workbench-inspector"][data-inspector="dsh-console"]');
    await expect(dock).toBeVisible({ timeout: 20_000 });
    const iframeEl = dock.locator('[data-testid="dsh-console-embed"] iframe');
    await expect(iframeEl).toBeVisible({ timeout: 30_000 });
    const iframeSrc = await iframeEl.getAttribute('src');
    expect(popupOpened).toBe(false);
    expect(iframeSrc).toMatch(/^http:\/\/p-[0-9a-f]{32}\.pm\.localhost:\d+\//);
    expect(iframeSrc).not.toContain('token=');

    const frame = page.frameLocator('[data-testid="dsh-console-embed"] iframe');
    const continueBtn = frame.getByRole('button', { name: 'Continue', exact: true });
    await expect(continueBtn).toBeVisible({ timeout: 30_000 });

    // No DSH cookie reaches the browser; the proxy holds and injects it device-side.
    const browserCookies = (await ownerCtx.cookies()).map((c) => c.name);
    expect(
      browserCookies.filter(
        (name) =>
          name !== 'remote_codex_relay_session' &&
          name !== 'rc_port_preview' &&
          name !== '__Host-rc_port_preview',
      ),
    ).toEqual([]);

    const mappings = (await api(`${deviceApi}/port-mappings`, 'GET', undefined, ownerCookie)).data
      .mappings;
    expect(
      mappings.find((m: { label: string; embed?: boolean }) => m.label === `DSH console ${threadId.slice(0, 8)}`),
    ).toMatchObject({ embed: true });

    // First-run Preview Notice -> Continue saves cleanly and stays dismissed across reload.
    await continueBtn.click();
    await expect(continueBtn).toBeHidden({ timeout: 15_000 });
    await expect.poll(() => readFileSync(patchPath, 'utf8')).toContain('welcomeNoticeVersion');
    await dock.getByRole('button', { name: 'Reload console' }).click();
    await expect(
      frame.getByRole('button', { name: /Standard mode|Open sidebar/i }).first(),
    ).toBeVisible({ timeout: 30_000 });
    await expect(continueBtn).toBeHidden();

    // Open an official plugin settings screen (Subagent), save a setting, and verify persistence.
    const pluginsBtn = frame.getByRole('button', { name: 'Plugins', exact: true });
    if (!(await pluginsBtn.isVisible().catch(() => false))) {
      await frame.getByRole('button', { name: 'Open sidebar' }).first().click();
    }
    await pluginsBtn.click();
    await frame.getByRole('button', { name: 'View Subagent' }).click();
    const depthInput = frame.locator('#plugin-config-subagent-depth');
    await expect(depthInput).toBeVisible({ timeout: 15_000 });
    await depthInput.fill('3');
    await frame.getByRole('button', { name: 'Save', exact: true }).click();
    await expect.poll(() => readFileSync(patchPath, 'utf8')).toContain('maxDepth: 3');

    await dock.getByRole('button', { name: 'Reload console' }).click();
    await expect(
      frame.getByRole('button', { name: /Standard mode|Open sidebar/i }).first(),
    ).toBeVisible({ timeout: 30_000 });
    if (!(await pluginsBtn.isVisible().catch(() => false))) {
      await frame.getByRole('button', { name: 'Open sidebar' }).first().click();
    }
    await pluginsBtn.click();
    await frame.getByRole('button', { name: 'View Subagent' }).click();
    await expect(frame.locator('#plugin-config-subagent-depth')).toHaveValue('3', {
      timeout: 15_000,
    });

    // Settings -> Harnesses -> DeepSeek Harness opens the embedded console sheet.
    await page.goto(`${base}/desktop/devices/${deviceId}?tab=settings`);
    await page.getByRole('tab', { name: 'Harnesses', exact: true }).click();
    await page.getByRole('button', { name: 'DeepSeek Harness', exact: true }).click();
    await page.getByRole('button', { name: 'Open console', exact: true }).click();
    const sheet = page.getByTestId('dsh-console-sheet');
    await expect(sheet).toBeVisible({ timeout: 20_000 });
    await expect(
      page
        .frameLocator('[data-testid="dsh-console-sheet"] iframe')
        .getByRole('button', { name: /Standard mode|Open sidebar|New Session/i })
        .first(),
    ).toBeVisible({ timeout: 30_000 });
    await sheet.getByRole('button', { name: 'Close console' }).click();
    await expect(sheet).toBeHidden({ timeout: 10_000 });
  } finally {
    await ownerCtx.close().catch(() => {});
    await testInfo.attach('isolated-services.log', {
      body: logs.join(''),
      contentType: 'text/plain',
    });
    await Promise.all(
      processes.map(
        (proc) =>
          new Promise<void>((done) => {
            if (proc.exitCode !== null || proc.signalCode !== null) return done();
            proc.once('exit', () => done());
            proc.kill('SIGTERM');
            setTimeout(() => proc.kill('SIGKILL'), 2000).unref();
          }),
      ),
    );
    await rm(root, { recursive: true, force: true });
  }
});
