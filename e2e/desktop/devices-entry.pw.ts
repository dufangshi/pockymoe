import { expect, test, type Page } from '@playwright/test';
import { seed } from './fixtures';

// Sign-in and device entry states from the 2026-12 devices audit: readable
// disabled sign-in, an offline device that says since when, an empty list with
// one first step.

async function webDevices(page: Page) {
  await page.addInitScript(() => localStorage.setItem(`pockymoe.onboarding.v1:${JSON.stringify([location.origin, 'relay:devices-test'])}`, JSON.stringify({ welcomeDismissed: true, completed: [], resume: {} })));
  await page.route('**/relay/account/workbench', route => route.fulfill({ json: { threads: [], notifications: [] } }));
  await seed(page, 'classic', false, false, false, false);
}

/** WCAG contrast of an element's text against its own background colour. */
async function contrast(page: Page, selector: string) {
  return page.locator(selector).evaluate((element) => {
    const canvas = document.createElement('canvas').getContext('2d')!;
    const paint = (color: string) => {
      canvas.fillStyle = color;
      canvas.fillRect(0, 0, 1, 1);
      return [...canvas.getImageData(0, 0, 1, 1).data].slice(0, 3);
    };
    const style = getComputedStyle(element);
    paint('white');
    const card = paint(getComputedStyle(element.closest('section')!).backgroundColor);
    const background = paint(style.backgroundColor);
    const foreground = paint(style.color);
    const alpha = Number(style.opacity);
    const luminance = (value: number[]) => {
      const [red, green, blue] = value.map((channel, index) => {
        const blended = (channel * alpha + card[index]! * (1 - alpha)) / 255;
        return blended <= 0.04045 ? blended / 12.92 : ((blended + 0.055) / 1.055) ** 2.4;
      });
      return 0.2126 * red! + 0.7152 * green! + 0.0722 * blue!;
    };
    const text = luminance(foreground);
    const surface = luminance(background);
    return (Math.max(text, surface) + 0.05) / (Math.min(text, surface) + 0.05);
  });
}

for (const pack of ['classic', 'terminal'] as const) {
  test(`the passcode sign-in keeps its disabled button readable: ${pack} light`, async ({ page }) => {
    await page.addInitScript((pack) => { localStorage.setItem('remote-codex-theme-mode', 'light'); localStorage.setItem('pockymoe-theme-preset', pack); localStorage.setItem('remote-codex.locale', 'zh-CN'); }, pack);
    await page.routeWebSocket(/^ws:\/\/127\.0\.0\.1:\d+\/\?token=/, socket => socket.onMessage(() => undefined));
    await page.route('**/api/config/runtime', route => route.fulfill({ json: { defaultBackend: 'acp' } }));
    await page.route('**/api/auth/session', route => route.fulfill({ json: { authenticated: false, authRequired: true, mode: 'local', passcode: true } }));
    await page.goto('/');
    const submit = page.getByRole('button', { name: '登录', exact: true });
    await expect(submit).toBeDisabled();
    await expect.poll(() => contrast(page, '[data-page="login"] button[type="submit"]')).toBeGreaterThanOrEqual(3);
    await page.getByLabel('访问口令').fill('passcode');
    await expect(submit).toBeEnabled();
    await expect.poll(() => contrast(page, '[data-page="login"] button[type="submit"]')).toBeGreaterThan(3);
  });
}

test('an offline device says since when on its card and on its page', async ({ page }) => {
  await webDevices(page);
  const card = page.getByRole('article', { name: 'Linux Server', exact: true });
  await expect(card.locator('.pd-last-seen')).toHaveText('离线 · 3 小时前');
  // This browser never read the device: no "0 threads" claim.
  await expect(card.locator('.pd-counts b')).toHaveText(['—', '—', '—', '—']);
  await expect(page.getByRole('article', { name: 'MacBook Pro', exact: true }).locator('.pd-last-seen')).toHaveCount(0);
  await page.goto('/desktop/devices/device-2');
  await expect(page.locator('.device-status-line')).toContainText('最后在线 3 小时前');
  await page.goto('/desktop/devices/device-0');
  await expect(page.locator('.device-status-line')).toContainText('在线');
  await expect(page.locator('.device-status-line')).not.toContainText('连接时间不可用');
});

test('a phone ends the wrapped device toolbar at the right edge, Add device included', async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await webDevices(page);
  const actions = page.locator('.pd-page-header > .pd-header-actions');
  const add = actions.locator('.pd-add-device');
  await expect(add).toBeVisible();
  const [row, button, last] = await Promise.all([actions.boundingBox(), add.boundingBox(), actions.locator('> *').last().boundingBox()]);
  // The row wraps; its last line (Add device and the small marks) ends where the first does.
  expect(button!.y).toBeGreaterThan(row!.y + 20);
  expect(Math.abs(last!.x + last!.width - (row!.x + row!.width))).toBeLessThanOrEqual(1);
  expect(button!.x).toBeGreaterThan(row!.x + row!.width / 3);
});

test('an empty shared list shows the direction switch and its reason, without search or filters', async ({ page }) => {
  await webDevices(page);
  await page.goto('/desktop/devices?tab=shared');
  const panel = page.locator('.shared-panel');
  await expect(panel.locator('.shared-panel-empty')).toBeVisible();
  await expect(panel.getByRole('group', { name: /方向|Direction/ })).toBeVisible();
  await expect(panel.getByRole('searchbox')).toHaveCount(0);
  await expect(panel.locator('.shared-panel-filters')).toHaveCount(0);
});

test('a device that cannot be found says why and has one way back', async ({ page }) => {
  await webDevices(page);
  await page.goto('/desktop/devices/no-such-device');
  const empty = page.locator('.pd-empty');
  await expect(empty.getByRole('heading', { name: '找不到这台设备' })).toBeVisible();
  await expect(empty).toContainText('可能已被移除');
  // The breadcrumb is the only link back to the list.
  await expect(page.getByTestId('desktop-devices').locator('a[href="/desktop/devices"]')).toHaveCount(1);
  await page.locator('.pd-breadcrumb a').click();
  await expect(page).toHaveURL(/\/desktop\/devices$/);
});

test('an empty device list has one Add device, stacked under its reason, on a phone and a computer', async ({ page }) => {
  const account = { id: 'devices-test', username: 'Alex', role: 'user', enabled: true, createdAt: '2026-10-01T00:00:00Z' };
  await page.addInitScript(() => { localStorage.setItem('remote-codex.locale', 'zh-CN'); localStorage.setItem(`pockymoe.onboarding.v1:${JSON.stringify([location.origin, 'relay:devices-test'])}`, JSON.stringify({ welcomeDismissed: true, completed: [], resume: {} })); });
  await page.routeWebSocket(/^ws:\/\/127\.0\.0\.1:\d+\/\?token=/, socket => socket.onMessage(() => undefined));
  await page.route('**/src/components/AccountSessionGate.tsx*', route => route.fulfill({ contentType: 'application/javascript', body: 'export function AccountSessionGate({children}) { return children; }' }));
  await page.route('**/api/auth/session', route => route.fulfill({ json: { authenticated: true, authRequired: false, username: 'Alex', mode: 'local' } }));
  await page.route('**/api/config/runtime', route => route.fulfill({ json: { defaultBackend: 'acp' } }));
  await page.route('**/relay/auth/session', route => route.fulfill({ json: { authenticated: true, user: account } }));
  await page.route('**/relay/account/workbench', route => route.fulfill({ json: { threads: [], notifications: [] } }));
  await page.route('**/relay/portal', route => route.fulfill({ json: { user: account, devices: [], sharedWithMe: [], sharedByMe: [] } }));
  for (const [width, height] of [[1440, 900], [390, 844]] as const) {
    await page.setViewportSize({ width, height });
    await page.goto('/desktop/devices');
    const empty = page.locator('.pd-empty');
    await expect(empty.getByRole('heading', { name: '还没有设备' })).toBeVisible();
    await expect(page.getByRole('button', { name: '添加设备', exact: true })).toHaveCount(1);
    // The tour's "Add device" step still finds its control.
    await expect(empty.locator('button[aria-controls="add-device-form"]')).toBeVisible();
    const [title, button] = await Promise.all([empty.getByRole('heading').boundingBox(), empty.getByRole('button').boundingBox()]);
    expect(button!.y).toBeGreaterThan(title!.y + title!.height);
    if (width < 640) expect(button!.height).toBeGreaterThanOrEqual(44);
    await empty.getByRole('button', { name: '添加设备' }).click();
    const dialog = page.getByRole('dialog', { name: '添加设备' });
    await expect(dialog.getByLabel('设备名称')).toBeFocused();
    const actions = dialog.locator('.form-dialog-actions button');
    await expect(actions).toHaveText(['取消', '创建令牌']);
    if (width < 640) {
      const [cancel, create] = await Promise.all([actions.nth(0).boundingBox(), actions.nth(1).boundingBox()]);
      expect(Math.abs(cancel!.width - create!.width)).toBeLessThanOrEqual(1);
    }
    await actions.nth(0).click();
    await expect(dialog).toHaveCount(0);
  }
});

test('the tour points its Add device step at the empty list\'s only button', async ({ page }) => {
  const account = { id: 'devices-test', username: 'Alex', role: 'user', enabled: true, createdAt: '2026-10-01T00:00:00Z' };
  await page.addInitScript(() => { localStorage.setItem('remote-codex.locale', 'en'); localStorage.setItem(`pockymoe.onboarding.v1:${JSON.stringify([location.origin, 'relay:devices-test'])}`, JSON.stringify({ welcomeDismissed: true, completed: [], resume: {} })); });
  await page.routeWebSocket(/^ws:\/\/127\.0\.0\.1:\d+\/\?token=/, socket => socket.onMessage(() => undefined));
  await page.route('**/src/components/AccountSessionGate.tsx*', route => route.fulfill({ contentType: 'application/javascript', body: 'export function AccountSessionGate({children}) { return children; }' }));
  await page.route('**/api/auth/session', route => route.fulfill({ json: { authenticated: true, authRequired: false, username: 'Alex', mode: 'local' } }));
  await page.route('**/api/config/runtime', route => route.fulfill({ json: { defaultBackend: 'acp' } }));
  await page.route('**/relay/auth/session', route => route.fulfill({ json: { authenticated: true, user: account } }));
  await page.route('**/relay/account/workbench', route => route.fulfill({ json: { threads: [], notifications: [] } }));
  await page.route('**/relay/portal', route => route.fulfill({ json: { user: account, devices: [], sharedWithMe: [], sharedByMe: [] } }));
  await page.goto('/desktop/devices');
  await expect(page.locator('.pd-empty h2')).toHaveText('No devices yet');
  await page.locator('button[aria-label^="Relay account menu"]').first().click();
  await page.getByRole('menuitem', { name: 'Tutorial' }).click();
  await page.locator('#pockymoe-tour-root .pm-tour-hub').getByRole('button', { name: /Devices & workspaces/ }).click();
  await expect(page.locator('#pockymoe-tour-root .pm-tour-card[data-step="relay-add-device"]')).toBeVisible();
  // One match (the header copy is gone), inside the empty list.
  await page.locator('.pd-empty button[aria-controls="add-device-form"]').click();
  await expect(page.locator('#add-device-form')).toBeVisible();
  await expect(page.locator('#pockymoe-tour-root .pm-tour-card')).toHaveCount(0);
  await page.keyboard.press('Escape');
  await expect(page.locator('#pockymoe-tour-root .pm-tour-card[data-step="relay-device-list"]')).toBeVisible();
});

// Safari in landscape put Help under the sensor housing: the sign-in and Help pages ignored
// env(safe-area-inset-*). Chromium emulates the insets; a page without them keeps its 16px edge.
test('sign-in and Help keep their top bar inside the safe area, and add nothing without one', async ({ page }) => {
  await page.addInitScript(() => { localStorage.setItem('remote-codex.locale', 'en'); localStorage.setItem('remote-codex-relay-mode', '1'); });
  await page.route('**/api/config/runtime', route => route.fulfill({ json: { defaultBackend: 'acp' } }));
  await page.route('**/relay/auth/session', route => route.fulfill({ json: { authenticated: false, registrationEnabled: true, registrationSettings: {} } }));
  const cdp = await page.context().newCDPSession(page);
  const cases = [
    { w: 874, h: 402, insets: { top: 0, bottom: 20, left: 62, right: 62 } },
    { w: 860, h: 400, insets: { top: 0, bottom: 0, left: 0, right: 48 } },
    { w: 402, h: 874, insets: { top: 62, bottom: 34, left: 0, right: 0 } },
    { w: 390, h: 844, insets: { top: 0, bottom: 0, left: 0, right: 0 } },
  ];
  for (const path of ['/relay-portal', '/help/account']) for (const { w, h, insets } of cases) {
    await page.setViewportSize({ width: w, height: h });
    await cdp.send('Emulation.setSafeAreaInsetsOverride' as never, { insets } as never);
    await page.goto(path);
    const bar = page.locator('.auth-topbar');
    await expect(bar).toBeVisible({ timeout: 20000 });
    const box = await bar.evaluate(element => {
      const items = [...element.querySelectorAll('a, select')].map(item => item.getBoundingClientRect()).filter(r => r.width);
      return { left: Math.min(...items.map(r => r.left)), right: innerWidth - Math.max(...items.map(r => r.right)), top: Math.min(...items.map(r => r.top)) };
    });
    const where = `${path} ${w}x${h} ${JSON.stringify(insets)}`;
    // The 16px page edge (plus each link's own padding) is added inside the inset, never instead of it.
    expect(box.left, where).toBeGreaterThanOrEqual(insets.left + 16);
    expect(box.left, where).toBeLessThanOrEqual(insets.left + 24);
    expect(box.right, where).toBeGreaterThanOrEqual(insets.right + 16);
    expect(box.right, where).toBeLessThanOrEqual(insets.right + 24);
    expect(box.top, where).toBeGreaterThanOrEqual(insets.top);
    expect(box.top, where).toBeLessThanOrEqual(insets.top + 24);
  }
});
