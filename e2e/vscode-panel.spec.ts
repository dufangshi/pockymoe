// VS Code in a thread's dock (#179, PR B): a real Relay serving the Web, a
// relay-mode Supervisor, and openvscode-server installed by the plugin itself
// from the pinned release archive (served locally; the pinned checksum still
// has to match). Same-site topology as preview-embed.spec.ts.
//
// Set E2E_OPENVSCODE_ARCHIVE to openvscode-server-v1.109.5-linux-x64.tar.gz.
// E2E_VSCODE_SCREENSHOTS=1 also saves the dock and the plugin settings in every
// theme, light and dark, at a desktop and a phone width.
import { test, expect, type Page } from '@playwright/test';
import dns from 'node:dns';
import { createReadStream, statSync } from 'node:fs';
import { createServer, type Server } from 'node:http';
import { mkdir, mkdtemp, readFile, writeFile } from 'node:fs/promises';
import { join, resolve } from 'node:path';
import { Fixture, type Account } from './helpers/account-key-fixture';

const lookup = dns.lookup;
(dns as any).lookup = (host: string, options: any, callback: any) => {
  if (typeof options === 'function') { callback = options; options = {}; }
  if (/\.localhost$/i.test(host)) return options?.all ? callback(null, [{ address: '127.0.0.1', family: 4 }]) : callback(null, '127.0.0.1', 4);
  return (lookup as any)(host, options, callback);
};

const RELAY_PORT = Number(process.env.E2E_API_PORT ?? 19991);
const SITE = 'pm.localhost';
const WEB = process.env.E2E_VSCODE_WEB ?? `http://remote.${SITE}:${RELAY_PORT}`;
const ARCHIVE = process.env.E2E_OPENVSCODE_ARCHIVE;
const ARCHIVE_PORT = 19996;
const SHOTS = process.env.E2E_VSCODE_SCREENSHOTS === '1';

async function plugin(f: Fixture, cli: string) {
  const result = await f.cli(['--cli-config', cli, 'plugin', 'list']);
  return (result.data?.plugins ?? []).find((p: { id: string }) => p.id === 'pockymoe.vscode');
}

async function openEditor(page: Page) {
  await page.getByRole('button', { name: 'VS Code', exact: true }).click({ timeout: 60_000 });
  const dock = page.getByRole('complementary', { name: 'VS Code' });
  await expect(dock).toBeVisible();
  const editor = page.frameLocator('iframe[title="VS Code"]');
  await expect(editor.locator('.monaco-workbench')).toBeVisible({ timeout: 90_000 });
  return { dock, editor };
}

test('the owner edits a thread\'s file in VS Code in the dock', async ({ browser }, info) => {
  test.skip(!ARCHIVE, 'E2E_OPENVSCODE_ARCHIVE is not set');
  test.setTimeout(SHOTS ? 900_000 : 420_000);
  const root = await mkdtemp(join(resolve('.scratch'), 'vscode-panel-e2e-'));
  await mkdir(join(root, 'home'));
  const f = new Fixture(root, browser, info);
  Object.defineProperty(f, 'base', { value: WEB });
  let downloads = 0;
  const archive: Server = createServer((_request, response) => {
    downloads += 1;
    response.writeHead(200, { 'content-type': 'application/gzip', 'content-length': String(statSync(ARCHIVE!).size) });
    createReadStream(ARCHIVE!).pipe(response);
  });
  await new Promise<void>(done => archive.listen(ARCHIVE_PORT, '127.0.0.1', done));
  try {
    f.start('relay', { PORT: String(RELAY_PORT), POCKYMOE_RELAY_DATA_DIR: join(root, 'relay'),
      POCKYMOE_RELAY_REGISTRATION_ENABLED: 'true', POCKYMOE_PUBLIC_BASE_URL: WEB,
      POCKYMOE_PORT_PREVIEW_BASE_URL: `http://${SITE}:${RELAY_PORT}`, POCKYMOE_RELAY_WEB_DIST_DIR: resolve('apps/supervisor-web/dist') });
    await expect.poll(() => fetch(WEB + '/healthz').then(r => r.status).catch(() => 0)).toBe(200);
    const owner: Account = await f.account('vscode-owner');
    const device = await f.device(owner, 1, { POCKYMOE_RELAY_SERVER_URL: `http://127.0.0.1:${RELAY_PORT}`,
      POCKYMOE_OPENVSCODE_SERVER_URL: `http://127.0.0.1:${ARCHIVE_PORT}/openvscode-server.tar.gz` });
    // A protected device, as in production: the panel's lease is the owner browser's.
    // The CLI's resolver does not know *.localhost: it reaches the Relay by address.
    const cli = f.cli.bind(f);
    f.cli = (args, env) => cli(args.map(arg => arg.split(WEB).join(`http://127.0.0.1:${RELAY_PORT}`)), env);
    await f.bind(owner, device);
    const workspace = join(root, 'workspace-1');
    await writeFile(join(workspace, 'hello.txt'), 'hello from the device\n');

    // Off until the owner enables it; enabling downloads and verifies the server.
    expect((await plugin(f, device.cli))?.enabled).toBe(false);
    const enabled = await f.cli(['--cli-config', device.cli, 'plugin', 'enable', 'pockymoe.vscode']);
    expect(enabled.code, enabled.output.slice(0, 300)).toBe(0);
    await expect.poll(async () => (await plugin(f, device.cli))?.capabilities?.service?.state, { timeout: 180_000, intervals: [1_000] }).toBe('stopped');
    expect(downloads).toBe(1);

    const web = owner.page;
    await web.setViewportSize({ width: 1440, height: 900 });
    await web.goto(device.url);
    const opened: string[] = [];
    web.on('request', request => { if (request.resourceType() === 'document' || request.url().startsWith(WEB)) opened.push(request.url()); });
    const { editor } = await openEditor(web);
    expect((await plugin(f, device.cli))?.capabilities?.service?.state).toBe('running');
    // The connection token is in no address the Web opens: not the frame's
    // launch or page address, nor any request to the Web. (The editor's own
    // scripts add it to their resource requests to the preview origin.)
    const loaded: string[] = [];
    web.on('request', request => { if (request.resourceType() === 'document' || request.url().startsWith(WEB)) loaded.push(request.url()); });

    const trust = editor.getByRole('button', { name: /Yes, I trust the authors/ });
    if (await trust.waitFor({ timeout: 15_000 }).then(() => true, () => false)) await trust.click({ timeout: 10_000 });
    const command = async (name: string) => {
      await web.keyboard.press('F1');
      await expect(editor.locator('.quick-input-widget')).toBeVisible();
      await web.keyboard.type(name);
      await expect(editor.locator('.quick-input-list .monaco-list-row').first()).toContainText(name.split(': ')[1]!);
      await web.keyboard.press('Enter');
    };
    await editor.locator('.statusbar').click({ position: { x: 200, y: 5 }, timeout: 10_000 });
    await command('View: Show Explorer');
    // The thread's own folder is open.
    await editor.getByRole('treeitem', { name: 'hello.txt' }).click();
    const text = editor.locator('.monaco-editor .view-lines').first();
    await expect(text).toContainText('hello from the device');
    await text.click();
    await web.keyboard.press('Control+End');
    await web.keyboard.type(' EDITED_IN_DOCK');
    await web.keyboard.press('Control+S');
    await expect.poll(() => readFile(join(workspace, 'hello.txt'), 'utf8'), { timeout: 15_000 }).toContain('EDITED_IN_DOCK');
    const token = (await readFile(join(root, 'device-1.plugin-data/pockymoe.vscode/connection-token'), 'utf8')).trim();
    f.secrets.push(token);
    expect(token).toMatch(/^[0-9a-f]{64}$/);
    expect([...opened, ...loaded].filter(url => url.includes(token))).toEqual([]);
    expect(opened.some(url => url.includes('/launch') || url.includes('folder='))).toBe(true);

    if (SHOTS) {
      const shots = resolve('.scratch/screens/vscode-panel');
      await mkdir(shots, { recursive: true });
      for (const theme of ['classic', 'plum-pocket', 'terminal']) for (const mode of ['light', 'dark']) {
        await web.addInitScript(({ theme, mode }) => { localStorage.setItem('pockymoe-theme-preset', theme); localStorage.setItem('remote-codex-theme-mode', mode); }, { theme, mode });
        await web.setViewportSize({ width: 1440, height: 900 });
        await web.goto(device.url);
        await openEditor(web);
        await web.waitForTimeout(1_500);
        await web.screenshot({ path: `${shots}/${theme}-${mode}-1440-dock.png` });
        // Settings → Plugins → VS Code: state, install/remove, idle period.
        for (const width of [1440, 390]) {
          await web.setViewportSize({ width, height: 900 });
          await web.goto(`${WEB}/relay-settings`);
          await web.getByRole('tab', { name: 'Plugins', exact: true }).click();
          await web.getByRole('button', { name: 'VS Code settings' }).click();
          const dialog = web.getByTestId('pluginSettingsDialog');
          await expect(dialog.getByText('Running', { exact: true })).toBeVisible();
          await expect(dialog.getByLabel('Stop after idle (minutes)')).toHaveValue('15');
          await web.screenshot({ path: `${shots}/${theme}-${mode}-${width}-settings.png` });
        }
        // A phone keeps the file browser: no VS Code entry anywhere.
        await web.setViewportSize({ width: 390, height: 844 });
        await web.goto(device.url);
        await expect(web.getByRole('textbox', { name: 'Prompt', exact: true })).toBeVisible({ timeout: 30_000 });
        await expect(web.getByRole('button', { name: 'VS Code', exact: true })).toHaveCount(0);
        // Nor among the phone's thread tools (the one-handed dock's More sheet).
        const more = web.getByRole('button', { name: /^More/ }).last();
        await more.click();
        await expect(web.getByRole('dialog').last()).toBeVisible();
        await expect(web.getByText('VS Code', { exact: true })).toHaveCount(0);
        await web.screenshot({ path: `${shots}/${theme}-${mode}-390-tools.png` });
        await web.keyboard.press('Escape');
      }
    }
  } finally {
    archive.close();
    await f.close();
  }
});
