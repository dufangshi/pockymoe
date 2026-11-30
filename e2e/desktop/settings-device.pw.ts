import { expect, test, type Page } from '@playwright/test';
import { mkdirSync } from 'node:fs';
import { seed } from './fixtures';

// Issue #112: on a device's own page the settings window read and saved the
// device remembered in localStorage, and never named the device it acted on.
const evidence = '.scratch/screens/settings-device';
const shots = '.scratch/shots';
const go = (page: Page, path: string) => page.evaluate(target => { history.pushState({}, '', target); dispatchEvent(new PopStateEvent('popstate')); }, path);
const where = (page: Page) => page.evaluate(() => location.pathname + location.search.replace(/[?&]desktopMockHost=1/, '').replace(/^&/, '?'));

const MOCK_HARNESSES = [
  { id: 'codex', name: 'Codex', transport: 'adapter', baseCommand: 'codex', base: { installed: true, path: '/usr/local/bin/codex', resolvedPath: '/usr/local/bin/codex', version: '0.118.0', manager: 'npm', canUpdate: true, updateCommand: 'npm i -g @openai/codex@latest' }, adapter: { installed: true, path: '/home/u/.local/share/remote-codex/adapters/bin/codex-acp', resolvedPath: '/home/u/.local/share/remote-codex/adapters/bin/codex-acp', version: '0.11.4', manager: 'pockymoe', canUpdate: false } },
  { id: 'claude', name: 'Claude Code', transport: 'adapter', baseCommand: 'claude', base: { installed: true, path: '/usr/local/bin/claude', resolvedPath: '/usr/local/bin/claude', version: '2.1.14', manager: 'npm', canUpdate: true, updateCommand: 'npm i -g @anthropic-ai/claude-code@latest' }, adapter: { installed: true, path: '/home/u/.local/share/remote-codex/adapters/bin/claude-acp', resolvedPath: '/home/u/.local/share/remote-codex/adapters/bin/claude-acp', version: '0.9.2', manager: 'pockymoe', canUpdate: false } },
  { id: 'gemini', name: 'Gemini CLI', transport: 'acp', baseCommand: 'gemini', base: { installed: true, path: '/usr/local/bin/gemini', resolvedPath: '/usr/local/bin/gemini', version: '0.8.0', manager: 'npm', canUpdate: false }, adapter: null },
  { id: 'grok', name: 'Grok Build', transport: 'acp', baseCommand: 'grok', base: { installed: false, path: null, resolvedPath: null, version: null, manager: null, canUpdate: false }, adapter: null },
  { id: 'deepseek', name: 'DeepSeek Harness', transport: 'native', baseCommand: 'dsh', base: { installed: true, path: '/home/u/.local/share/remote-codex/harnesses/bin/dsh', resolvedPath: '/home/u/.local/share/remote-codex/harnesses/bin/dsh', version: '0.2.1', manager: 'pockymoe', canUpdate: true }, adapter: null },
  { id: 'opencode', name: 'OpenCode', transport: 'acp', baseCommand: 'opencode', base: { installed: true, path: '/usr/local/bin/opencode', resolvedPath: '/usr/local/bin/opencode', version: '1.0.5', manager: 'npm', canUpdate: false }, adapter: null },
];

async function prepare(page: Page, pack = 'classic', dark = false, host = true, options: { harnessDelayMs?: number } = {}) {
  await page.addInitScript(() => {
    localStorage.setItem(`pockymoe.onboarding.v1:${JSON.stringify([location.origin, 'relay:devices-test'])}`, JSON.stringify({ welcomeDismissed: true, completed: [], resume: {} }));
    // The device this browser opened last, as "Open" leaves it.
    localStorage.setItem('remote-codex-relay-device-id', 'device-1');
  });
  await seed(page, pack, dark, false, false, host);
  // Each device answers with its own values, so a wrong target is visible.
  await page.route('**/api/config/workspace-settings', async route => {
    const device = new URL(route.request().url()).pathname.split('/')[3]!;
    const saved = route.request().method() === 'PATCH' ? route.request().postDataJSON() : {};
    await route.fulfill({ json: { workspaceRoot: `/root-of-${device}`, devHome: `/dev-of-${device}`, ...saved } });
  });
  await page.route('**/api/environments', route => route.fulfill({ json: { connections: [], environments: [], budget: { maxRunning: 3, maxCpu: 8, maxMemoryBytes: 8 * 2 ** 30, reservedCpu: 0, reservedMemoryBytes: 0 } } }));
  await page.route('**/api/environment-requests*', route => route.fulfill({ json: [] }));
  await page.route('**/api/management/harnesses', async route => {
    if (options.harnessDelayMs) await new Promise(resolve => setTimeout(resolve, options.harnessDelayMs));
    await route.fulfill({ json: MOCK_HARNESSES });
  });
  await page.route('**/api/harness-resources/settings', route => route.fulfill({ json: { maxActiveThreads: 8, maxMemoryBytes: 4 * 2 ** 30, idleTtlSeconds: 600, autoPause: true } }));
  await page.route('**/api/device/processes', route => route.fulfill({ json: { metric: 'pss', totalBytes: 2 * 2 ** 30, harnessBytes: 512 * 2 ** 20, overThreadLimit: false, overMemoryLimit: false, threads: [], other: [] } }));
  await page.route(/\/relay\/devices\/device-\d+\/api\/threads\/t-0(\?.*)?$/, route => route.fulfill({ json: {
    workspace: { id: 'w-0', hostId: 'host', absPath: '/fixture', label: 'Pockymoe', isFavorite: true, createdAt: new Date().toISOString(), lastOpenedAt: null },
    thread: { id: 't-0', workspaceId: 'w-0', title: 'Device statistics task 0', provider: 'acp', agentId: 'codex', status: 'idle', isPinned: false, createdAt: new Date().toISOString(), updatedAt: new Date().toISOString() },
    turns: [], totalTurnCount: 0, pendingRequests: [], pendingSteers: [],
  } }));
  await page.route('**/api/threads/*/capabilities*', route => route.fulfill({ json: { availability: 'available', effectiveCapabilities: { controls: {}, turns: {}, sessions: {}, branching: {}, management: {}, usage: {} } } }));
  await page.route('**/api/agent-runtimes/**', route => route.fulfill({ status: 404, json: { code: 'not_found' } }));
  await page.route('**/api/threads/*/models*', route => route.fulfill({ json: [] }));
}
function deviceRequests(page: Page) {
  const seen: string[] = [];
  page.on('request', request => {
    // What only the settings window asks a device (the cards behind it poll management/supervisor for every device).
    const match = /\/relay\/devices\/([^/]+)\/api\/(config\/workspace-settings|management\/(?:harnesses|connections|jobs|upstreams|templates)|harness-resources\/settings|environments|plugins)/.exec(new URL(request.url()).pathname);
    if (match) seen.push(`${request.method()} ${match[1]} ${match[2]}`);
  });
  return seen;
}
async function openSettings(page: Page) {
  // The rail's avatar on a computer, the header's on a phone: the same account menu.
  await page.getByRole('button', { name: /账号菜单/ }).and(page.locator(':visible')).first().click();
  await page.getByRole('menuitem', { name: '设置', exact: true }).click();
  const dialog = page.getByTestId('settingsDialog').or(page.getByTestId('settings-dialog'));
  await expect(dialog).toBeVisible();
  return dialog;
}

test('a device page\'s settings read and save that device, not the remembered one', async ({ page }) => {
  await prepare(page);
  const seen = deviceRequests(page);
  // Issue #115: a device's own settings are its page's Settings tab.
  await go(page, '/desktop/devices/device-0?tab=settings&section=workspace');
  const content = page.getByTestId('desktop-devices');
  const devHome = content.getByLabel('开发目录');
  await expect(devHome).toHaveValue('/dev-of-device-0');
  await devHome.fill('/elsewhere');
  await content.getByRole('button', { name: '保存工作区默认设置', exact: true }).click();
  await expect(content.getByText('已保存工作区默认设置。', { exact: true })).toBeVisible();
  // Development renders effects twice; what matters is where each request went.
  expect([...new Set(seen.filter(entry => entry.includes('workspace-settings')))]).toEqual(['GET device-0 config/workspace-settings', 'PATCH device-0 config/workspace-settings']);
  for (const tab of ['Harness', '上游', '资源', '隔离环境', 'Supervisor']) {
    await content.getByRole('tab', { name: tab, exact: true }).click();
    await expect(content).not.toContainText('请打开设备');
  }
  // The window keeps the device's plugins, named.
  const dialog = await openSettings(page);
  await dialog.getByRole('tab', { name: '插件', exact: true }).click();
  const bar = dialog.getByRole('group', { name: '这些设置作用的设备', exact: true });
  await expect(bar).toContainText('MacBook Pro');
  await expect(bar).toContainText('在线');
  await expect.poll(() => seen).toContain('GET device-0 plugins');
  expect(seen.some(entry => entry.includes('management/'))).toBe(true);
  expect([...new Set(seen.map(entry => entry.split(' ')[1]))]).toEqual(['device-0']);
});

test('plugins on a page without a device ask which one instead of a dead end', async ({ page }) => {
  await prepare(page);
  const seen = deviceRequests(page);
  const dialog = await openSettings(page);
  await dialog.getByRole('tab', { name: '插件', exact: true }).click();
  const bar = dialog.getByRole('group', { name: '这些设置作用的设备', exact: true });
  const choice = bar.getByRole('combobox');
  await expect(choice).toHaveText('选择设备');
  await expect(dialog).toContainText('请选择要管理的设备');
  expect(seen).toEqual([]);
  await choice.click();
  await page.getByRole('option', { name: 'Windows Studio', exact: true }).click();
  await expect(choice).toHaveText('Windows Studio');
  await expect.poll(() => seen).toContain('GET device-1 plugins');
  expect([...new Set(seen.map(entry => entry.split(' ')[1]))]).toEqual(['device-1']);
});

// One page per width: a seeded page keeps its host (addInitScript adds up); a
// phone is a plain browser on the same device pages.
for (const width of [1440, 390]) test(`the device bar in every theme, light and dark, at ${width}px`, async ({ page }) => {
  test.setTimeout(240_000); page.setDefaultTimeout(15_000);
  mkdirSync(evidence, { recursive: true });
  const phone = width < 640;
  await page.setViewportSize({ width, height: 900 });
  for (const pack of ['classic', 'plum-pocket', 'terminal']) for (const dark of [false, true]) {
    await prepare(page, pack, dark, !phone);
    const name = `${pack}-${dark ? 'dark' : 'light'}-${width}`;
    await go(page, phone ? '/devices/device-0/workspaces' : '/desktop/devices/device-0');
    let dialog = await openSettings(page);
    await dialog.getByRole('tab', { name: '插件', exact: true }).click();
    const bar = dialog.getByRole('group', { name: '这些设置作用的设备', exact: true });
    await expect(bar).toContainText('MacBook Pro');
    // The mark is drawn, not just named: a dot of its own size beside the state word.
    expect(await bar.locator('.admin-device-state-mark').evaluate(mark => mark.getBoundingClientRect().width)).toBeGreaterThan(6);
    const box = (await bar.boundingBox())!, panel = (await dialog.boundingBox())!;
    expect(box.x).toBeGreaterThanOrEqual(panel.x); expect(box.x + box.width).toBeLessThanOrEqual(panel.x + panel.width + 1);
    await page.screenshot({ path: `${evidence}/named-${name}.png` });
    await page.keyboard.press('Escape');
    await go(page, '/desktop/devices');
    dialog = await openSettings(page);
    await dialog.getByRole('tab', { name: '插件', exact: true }).click();
    await expect(dialog.getByRole('group', { name: '这些设置作用的设备', exact: true }).getByRole('combobox')).toHaveText('选择设备');
    await page.screenshot({ path: `${evidence}/choose-${name}.png` });
    await page.keyboard.press('Escape');
  }
});

test('device settings window stacks over a conversation, switches devices, and returns focus on Escape', async ({ page }) => {
  await prepare(page);
  const seen = deviceRequests(page);
  await go(page, '/devices/device-0/threads/t-0');
  await expect(page.getByTestId('thread-scroll-container')).toBeVisible();

  const dialog = await openSettings(page);
  const row = dialog.getByTestId('settings-device-link');
  await expect(row).toHaveText(/设备设置 · MacBook Pro$/);
  await row.click();

  const deviceDialog = page.getByTestId('deviceSettingsDialog');
  await expect(deviceDialog).toBeVisible();
  // Both windows stay mounted and the conversation URL does not change.
  await expect(dialog).toBeVisible();
  expect(await where(page)).toBe('/devices/device-0/threads/t-0');
  await expect(deviceDialog.locator('[data-slot="dialog-title"]')).toHaveText('设备设置 · MacBook Pro');
  await expect(deviceDialog).toContainText('在线');
  expect(await deviceDialog.locator('[data-slot="dialog-description"] .admin-device-state-mark').evaluate(mark => mark.getBoundingClientRect().width)).toBeGreaterThan(6);

  // Reading and saving act on the named device, never the remembered one (device-1).
  await deviceDialog.getByRole('tab', { name: '工作区', exact: true }).click();
  const devHome = deviceDialog.getByLabel('开发目录');
  await expect(devHome).toHaveValue('/dev-of-device-0');
  await devHome.fill('/window-saved');
  await deviceDialog.getByRole('button', { name: '保存工作区默认设置', exact: true }).click();
  await expect(deviceDialog.getByText('已保存工作区默认设置。', { exact: true })).toBeVisible();
  expect([...new Set(seen.filter(entry => entry.includes('workspace-settings')))]).toEqual([
    'GET device-0 config/workspace-settings',
    'PATCH device-0 config/workspace-settings',
  ]);

  // The header device Select switches device in place and requests go to that device.
  const choice = deviceDialog.getByRole('combobox');
  await expect(choice).toHaveText('MacBook Pro');
  await choice.click();
  await page.getByRole('option', { name: 'Windows Studio', exact: true }).click();
  await expect(deviceDialog.locator('[data-slot="dialog-title"]')).toHaveText('设备设置 · Windows Studio');
  await expect(deviceDialog.getByLabel('开发目录')).toHaveValue('/dev-of-device-1');
  await expect.poll(() => seen).toContain('GET device-1 config/workspace-settings');

  // Switching to an offline device updates the state mark in the description.
  await choice.click();
  await page.getByRole('option', { name: 'Linux Server', exact: true }).click();
  await expect(deviceDialog.locator('[data-slot="dialog-title"]')).toHaveText('设备设置 · Linux Server');
  await expect(deviceDialog.locator('[data-slot="dialog-description"]')).toContainText('离线');

  // Escape closes ONLY the top window; the settings window stays open and focus returns to the row.
  await page.keyboard.press('Escape');
  await expect(deviceDialog).toHaveCount(0);
  await expect(dialog).toBeVisible();
  expect(await where(page)).toBe('/devices/device-0/threads/t-0');
  await expect(row).toBeFocused();

  // "Open device page" closes both windows and navigates to the device's Settings tab.
  await row.click();
  await expect(deviceDialog).toBeVisible();
  await deviceDialog.getByTestId('device-settings-open-page').click();
  await expect(deviceDialog).toHaveCount(0);
  await expect(dialog).toHaveCount(0);
  expect(await where(page)).toBe('/desktop/devices/device-0?tab=settings');
});

test('a device-level openSettingsSection opens the device settings window directly at that tab', async ({ page }) => {
  await prepare(page);
  await go(page, '/devices/device-0/threads/t-0');
  await expect(page.getByTestId('thread-scroll-container')).toBeVisible();

  await page.locator('button.device-monitor-button').and(page.locator(':visible')).first().click();
  const monitorDialog = page.locator('.device-monitor-dialog');
  await expect(monitorDialog).toBeVisible();
  await monitorDialog.locator('button.dm-head').filter({ hasText: '内存' }).click();
  await monitorDialog.locator('button.dm-harness-settings').click();

  const deviceDialog = page.getByTestId('deviceSettingsDialog');
  await expect(deviceDialog).toBeVisible();
  // Account settings window was not opened first and the conversation URL did not change.
  await expect(page.getByTestId('settingsDialog')).toHaveCount(0);
  await expect(page.getByTestId('settings-dialog')).toHaveCount(0);
  expect(await where(page)).toBe('/devices/device-0/threads/t-0');
  const resourcesTab = deviceDialog.getByRole('tab', { name: '资源', exact: true });
  const generalTab = deviceDialog.getByRole('tab', { name: '通用', exact: true });
  const supervisorTab = deviceDialog.getByRole('tab', { name: 'Supervisor', exact: true });
  await expect(resourcesTab).toHaveAttribute('aria-selected', 'true');
  await expect(resourcesTab).toBeFocused();
  await expect(deviceDialog.locator('[role="tablist"] [role="tab"][aria-selected="true"]')).toHaveCount(1);
  await expect(generalTab).toHaveAttribute('aria-selected', 'false');
  await expect(generalTab).toHaveAttribute('tabindex', '-1');
  // Visually only the selected tab looks selected: "通用" matches inactive "Supervisor", not active "资源".
  const tabStyle = (el: HTMLElement) => { const s = getComputedStyle(el); return { bg: s.backgroundColor, color: s.color }; };
  expect(await generalTab.evaluate(tabStyle)).toEqual(await supervisorTab.evaluate(tabStyle));
  expect(await resourcesTab.evaluate(tabStyle)).not.toEqual(await generalTab.evaluate(tabStyle));

  await page.keyboard.press('Escape');
  await expect(deviceDialog).toHaveCount(0);
  expect(await where(page)).toBe('/devices/device-0/threads/t-0');
});

test('delayed management/harnesses shows a skeleton with no hard-coded chips, then cached list immediately on reopening', async ({ page }) => {
  await prepare(page, 'classic', false, true, { harnessDelayMs: 2000 });
  await go(page, '/devices/device-0/threads/t-0');
  await expect(page.getByTestId('thread-scroll-container')).toBeVisible();

  const dialog = await openSettings(page);
  await dialog.getByTestId('settings-device-link').click();
  const deviceDialog = page.getByTestId('deviceSettingsDialog');
  await expect(deviceDialog).toBeVisible();

  await deviceDialog.getByRole('tab', { name: 'Harness', exact: true }).click();
  // During the 2s delay: skeleton is shown and none of the old 4 hard-coded chips appear.
  await expect(deviceDialog.getByTestId('settings-skeleton')).toBeVisible();
  for (const fake of ['Codex', 'Claude Code', 'Gemini CLI', 'Grok Build']) {
    await expect(deviceDialog.getByRole('button', { name: fake, exact: true })).toHaveCount(0);
  }

  // Once the response arrives, the real inventory renders and skeleton disappears.
  await expect(deviceDialog.getByRole('button', { name: 'OpenCode', exact: true })).toBeVisible();
  await expect(deviceDialog.getByTestId('settings-skeleton')).toHaveCount(0);
  await expect(deviceDialog.getByRole('button', { name: 'Codex', exact: true })).toHaveAttribute('aria-pressed', 'true');

  // Switch selection to DeepSeek Harness; it is remembered per device for the session.
  await deviceDialog.getByRole('button', { name: 'DeepSeek Harness', exact: true }).click();
  await expect(deviceDialog.getByRole('button', { name: 'DeepSeek Harness', exact: true })).toHaveAttribute('aria-pressed', 'true');

  // Close and reopen: cached harness chips and remembered selection appear at once even though refresh takes 2s.
  await page.keyboard.press('Escape');
  await expect(deviceDialog).toHaveCount(0);
  await dialog.getByTestId('settings-device-link').click();
  await expect(deviceDialog).toBeVisible();
  await deviceDialog.getByRole('tab', { name: 'Harness', exact: true }).click();
  await expect(deviceDialog.getByRole('button', { name: 'DeepSeek Harness', exact: true })).toBeVisible({ timeout: 500 });
  await expect(deviceDialog.getByRole('button', { name: 'DeepSeek Harness', exact: true })).toHaveAttribute('aria-pressed', 'true');
  await expect(deviceDialog.getByRole('button', { name: 'OpenCode', exact: true })).toBeVisible({ timeout: 500 });
  await expect(deviceDialog.getByTestId('settings-skeleton')).toHaveCount(0);
});

test('with 800ms device latency, prefetch warms Harness with no skeleton, switching away and back is instant, and each endpoint is requested once', async ({ page }) => {
  await prepare(page);

  // Delay every device API answer on device-0 by 800ms and count GETs per endpoint.
  let latencyActive = false;
  const counts = new Map<string, number>();
  await page.route('**/relay/devices/device-0/api/**', async route => {
    const url = new URL(route.request().url());
    const endpoint = url.pathname.replace(/^\/relay\/devices\/device-0\/api\//, '');
    if (latencyActive) {
      if (route.request().method() === 'GET') {
        counts.set(endpoint, (counts.get(endpoint) ?? 0) + 1);
      }
      await new Promise(resolve => setTimeout(resolve, 800));
    }
    if (endpoint === 'management/harnesses') {
      await route.fulfill({ json: MOCK_HARNESSES });
      return;
    }
    if (endpoint === 'management/supervisor') {
      await route.fulfill({ json: { runningVersion: '0.14.6', installedVersion: '0.14.6', latestVersion: '0.14.6', canUpdate: true } });
      return;
    }
    if (endpoint === 'config/workspace-settings') {
      await route.fulfill({ json: { workspaceRoot: '/root-of-device-0', devHome: '/dev-of-device-0' } });
      return;
    }
    if (endpoint === 'harness-resources/settings') {
      await route.fulfill({ json: { maxActiveThreads: 8, maxMemoryBytes: 4 * 2 ** 30, idleTtlSeconds: 600, autoPause: true } });
      return;
    }
    if (endpoint === 'context-inspection/settings') {
      await route.fulfill({ json: { enabled: false } });
      return;
    }
    if (endpoint === 'source-control/settings') {
      await route.fulfill({ json: { hosts: [], writingInstructions: '' } });
      return;
    }
    await route.fallback();
  });

  // Full navigation starts with an empty in-memory resource cache on the conversation page.
  await page.goto('/devices/device-0/threads/t-0?desktopMockHost=1');
  await expect(page.getByTestId('thread-scroll-container')).toBeVisible();
  latencyActive = true;
  counts.clear();

  const harnessesPrefetch = page.waitForResponse(res => res.url().endsWith('/relay/devices/device-0/api/management/harnesses'));
  const supervisorPrefetch = page.waitForResponse(res => res.url().endsWith('/relay/devices/device-0/api/management/supervisor'));
  const workspacePrefetch = page.waitForResponse(res => res.url().endsWith('/relay/devices/device-0/api/config/workspace-settings'));

  const dialog = await openSettings(page);
  await dialog.getByTestId('settings-device-link').click();
  const deviceDialog = page.getByTestId('deviceSettingsDialog');
  await expect(deviceDialog).toBeVisible();

  // Wait for the low-priority background prefetch (800ms) to finish while still on General.
  await Promise.all([
    harnessesPrefetch.then(res => res.json()),
    supervisorPrefetch.then(res => res.json()),
    workspacePrefetch.then(res => res.json()),
  ]);
  await page.waitForTimeout(50);

  // Entering Harness after prefetch renders the full list immediately: no skeleton and no new 800ms wait.
  const harnessStart = Date.now();
  await deviceDialog.getByRole('tab', { name: 'Harness', exact: true }).click();
  await expect(deviceDialog.getByRole('button', { name: 'OpenCode', exact: true })).toBeVisible({ timeout: 350 });
  expect(Date.now() - harnessStart).toBeLessThan(400);
  await expect(deviceDialog.getByTestId('settings-skeleton')).toHaveCount(0);
  expect(await deviceDialog.locator('.settings-harness-picker button').count()).toBe(MOCK_HARNESSES.length);

  // Switch away to Supervisor (prefetched) and back to Harness: both show at once.
  const supervisorStart = Date.now();
  await deviceDialog.getByRole('tab', { name: 'Supervisor', exact: true }).click();
  await expect(deviceDialog.getByText('运行中 0.14.6')).toBeVisible({ timeout: 350 });
  expect(Date.now() - supervisorStart).toBeLessThan(400);

  const returnStart = Date.now();
  await deviceDialog.getByRole('tab', { name: 'Harness', exact: true }).click();
  await expect(deviceDialog.getByRole('button', { name: 'OpenCode', exact: true })).toBeVisible({ timeout: 350 });
  expect(Date.now() - returnStart).toBeLessThan(400);
  await expect(deviceDialog.getByTestId('settings-skeleton')).toHaveCount(0);

  // Workspace tab was also prefetched and opens with no new wait.
  const workspaceStart = Date.now();
  await deviceDialog.getByRole('tab', { name: '工作区', exact: true }).click();
  await expect(deviceDialog.getByLabel('开发目录')).toHaveValue('/dev-of-device-0', { timeout: 350 });
  expect(Date.now() - workspaceStart).toBeLessThan(400);

  // Each settings endpoint was requested exactly once for this entry.
  expect(counts.get('management/harnesses')).toBe(1);
  expect(counts.get('management/supervisor')).toBe(1);
  expect(counts.get('config/workspace-settings')).toBe(1);
  expect(counts.get('harness-resources/settings')).toBe(1);
  expect(counts.get('context-inspection/settings')).toBe(1);
  expect(counts.get('source-control/settings')).toBe(1);
  for (const [endpoint, count] of counts.entries()) {
    if (/^(management|config|harness-resources|context-inspection|source-control)\//.test(endpoint)) {
      expect(count, `expected ${endpoint} to be requested once`).toBe(1);
    }
  }
});

test('phone width shows device settings as a bottom sheet without horizontal overflow', async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await prepare(page, 'classic', false, false);
  await go(page, '/devices/device-0/workspaces');
  const dialog = await openSettings(page);
  await dialog.getByTestId('settings-device-link').click();
  const deviceDialog = page.getByTestId('deviceSettingsDialog');
  await expect(deviceDialog).toBeVisible();
  await expect(deviceDialog.locator('[data-slot="dialog-title"]')).toHaveText('设备设置 · MacBook Pro');
  await expect(deviceDialog.locator('[data-slot="dialog-description"]')).toContainText('在线');
  const box = (await deviceDialog.boundingBox())!;
  expect(box.width).toBeLessThanOrEqual(390);
  expect(box.y + box.height).toBeGreaterThanOrEqual(840);
  expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(390);
  await page.keyboard.press('Escape');
  await expect(deviceDialog).toHaveCount(0);
  await expect(dialog).toBeVisible();
});

test('device settings window and harness loading screenshots across all themes, light and dark', async ({ browser }) => {
  test.setTimeout(360_000);
  mkdirSync(shots, { recursive: true });
  for (const pack of ['classic', 'plum-pocket', 'terminal']) {
    for (const dark of [false, true]) {
      const tag = `${pack}-${dark ? 'dark' : 'light'}`;

      // Desktop 1280x860 over a conversation page.
      const desktopContext = await browser.newContext({ viewport: { width: 1280, height: 860 } });
      try {
        const page = await desktopContext.newPage();
        page.setDefaultTimeout(15_000);
        await prepare(page, pack, dark, true);
        let releaseHarnesses!: () => void;
        const harnessGate = new Promise<void>(resolve => { releaseHarnesses = resolve; });
        await page.route('**/api/management/harnesses', async route => {
          await harnessGate;
          await route.fulfill({ json: MOCK_HARNESSES });
        });
        await expect(page.locator('html')).toHaveAttribute('data-theme-preset', pack);
        await go(page, '/devices/device-0/threads/t-0');
        await expect(page.getByTestId('thread-scroll-container')).toBeVisible();

        const dialog = await openSettings(page);
        await expect(dialog.getByTestId('settings-device-link')).toBeVisible();
        await page.screenshot({ path: `${shots}/settings-row-${tag}-desktop.png` });

        await dialog.getByTestId('settings-device-link').click();
        const deviceDialog = page.getByTestId('deviceSettingsDialog');
        await expect(deviceDialog).toBeVisible();
        await expect(deviceDialog.getByRole('button', { name: '替换设备令牌', exact: true })).toBeVisible();
        await page.screenshot({ path: `${shots}/device-window-${tag}-desktop.png` });

        await deviceDialog.getByRole('tab', { name: 'Harness', exact: true }).click();
        await expect(deviceDialog.getByTestId('settings-skeleton')).toBeVisible();
        // Only "Harness" is selected; once the tab's 150 ms transition ends, "通用" looks like any inactive tab.
        await expect(deviceDialog.locator('[role="tablist"] [role="tab"][aria-selected="true"]')).toHaveCount(1);
        const tabPaint = (el: HTMLElement) => { const s = getComputedStyle(el); return { bg: s.backgroundColor, color: s.color }; };
        await expect.poll(async () => deviceDialog.getByRole('tab', { name: '通用', exact: true }).evaluate(tabPaint)).toEqual(
          await deviceDialog.getByRole('tab', { name: 'Supervisor', exact: true }).evaluate(tabPaint),
        );
        await page.screenshot({ path: `${shots}/harness-skeleton-${tag}-desktop.png` });

        releaseHarnesses();
        await expect(deviceDialog.getByRole('button', { name: 'OpenCode', exact: true })).toBeVisible();
        await expect(deviceDialog.getByTestId('settings-skeleton')).toHaveCount(0);
        await page.screenshot({ path: `${shots}/harness-loaded-${tag}-desktop.png` });
      } finally {
        await desktopContext.close();
      }

      // Phone 390x844 bottom sheet.
      const phoneContext = await browser.newContext({ viewport: { width: 390, height: 844 }, hasTouch: true });
      try {
        const page = await phoneContext.newPage();
        page.setDefaultTimeout(15_000);
        await prepare(page, pack, dark, false);
        await expect(page.locator('html')).toHaveAttribute('data-theme-preset', pack);
        await go(page, '/devices/device-0/workspaces');
        const dialog = await openSettings(page);
        await dialog.getByTestId('settings-device-link').click();
        const deviceDialog = page.getByTestId('deviceSettingsDialog');
        await expect(deviceDialog).toBeVisible();
        await expect(deviceDialog.getByRole('button', { name: '替换设备令牌', exact: true })).toBeVisible();
        await page.screenshot({ path: `${shots}/device-window-${tag}-phone.png` });
      } finally {
        await phoneContext.close();
      }
    }
  }
});
