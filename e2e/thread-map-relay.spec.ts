import { expect, test } from '@playwright/test';
import { fixture } from './helpers/account-key-fixture';

// Account enrolment uses a disposable Relay and two real Supervisors.
test.use({ trace: 'off', video: 'off', screenshot: 'off' });
test.skip(({ isMobile, browserName }) => Boolean(isMobile) || browserName !== 'chromium', 'Opens the map from the desktop rail');

test('a slow Supervisor has a named place before it sends threads, then fills in before activity', async ({ browser }, info) => {
  const f = await fixture(browser, info);
  let sendList!: () => void, sendActivity!: () => void;
  const list = new Promise<void>(resolve => { sendList = resolve; });
  const activity = new Promise<void>(resolve => { sendActivity = resolve; });
  try {
    const owner = await f.account('map-progress');
    const fast = await f.device(owner, 1);
    const slow = await f.device(owner, 2);
    const { page } = owner;
    const isList = (url: URL) => url.pathname === slow.api + '/threads';
    const isActivity = (url: URL) => url.pathname === slow.api + '/thread-activity';
    let unavailable = true;
    await page.route(isList, async route => {
      await list;
      if (unavailable) await route.abort('failed');
      else await route.continue();
    });
    await page.route(isActivity, async route => { await activity; await route.continue(); });
    const reading = page.waitForRequest(req => isList(new URL(req.url())));
    await page.goto(fast.url);
    await page.locator('[data-desktop-map-link]').click();
    await reading;
    const map = page.locator('.thread-map:visible');
    const device = map.locator(`[data-map-id="device:${slow.id}"]`);
    const thread = (id: string) => map.locator(`.thread-map-tile-link[href*="${id}"]`).first();
    await expect(thread(fast.thread)).toBeVisible({ timeout: 7000 });
    await expect(device).toBeVisible({ timeout: 2000 });
    await expect(device).toContainText('Signed device 2');
    await expect(device.locator('.thread-map-device-shell[data-state="loading"]')).toBeVisible();
    sendList();
    const retry = device.locator('.thread-map-shell-retry');
    await expect(retry).toBeVisible();
    await expect(thread(fast.thread)).toBeVisible();
    unavailable = false;
    await retry.click();
    await expect(thread(slow.thread)).toBeVisible({ timeout: 5000 });
    await expect(device.locator('.thread-map-device-shell')).toHaveCount(0);
    const loaded = page.waitForResponse(res => isActivity(new URL(res.url())) && res.ok());
    sendActivity();
    await loaded;
    await expect(thread(fast.thread)).toBeVisible();
    await thread(slow.thread).click();
    await expect(page).toHaveURL(slow.url);
  } finally {
    sendList(); sendActivity();
    await f.close();
  }
});
