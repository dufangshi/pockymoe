import { expect, test, type Page } from '@playwright/test';
import { mkdir, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import { deflateSync } from 'node:zlib';
import { fixture } from './helpers/account-key-fixture';

function makePng(seedStart: number, width = 260, height = 150) {
  const chunk = (type: string, body: Buffer) => {
    const data = Buffer.concat([Buffer.from(type), body]);
    let crc = 0xffffffff;
    for (const byte of data) {
      crc ^= byte;
      for (let bit = 0; bit < 8; bit++) crc = (crc >>> 1) ^ (0xedb88320 & -(crc & 1));
    }
    const size = Buffer.alloc(4);
    const tail = Buffer.alloc(4);
    size.writeUInt32BE(body.length);
    tail.writeUInt32BE((crc ^ 0xffffffff) >>> 0);
    return Buffer.concat([size, data, tail]);
  };
  const rows = Buffer.alloc((width * 3 + 1) * height);
  let seed = seedStart || 1;
  for (let y = 0; y < height; y++) {
    for (let x = 1; x <= width * 3; x++) {
      seed ^= seed << 13;
      seed ^= seed >>> 17;
      seed ^= seed << 5;
      rows[y * (width * 3 + 1) + x] = seed & 255;
    }
  }
  const header = Buffer.alloc(13);
  header.writeUInt32BE(width);
  header.writeUInt32BE(height, 4);
  header[8] = 8;
  header[9] = 2;
  return Buffer.concat([
    Buffer.from('89504e470d0a1a0a', 'hex'),
    chunk('IHDR', header),
    chunk('IDAT', deflateSync(rows)),
    chunk('IEND', Buffer.alloc(0)),
  ]);
}

async function assertAllImagesLoaded(page: Page, expectedCount: number, timeout = 35_000) {
  await expect(page.locator('[data-role="assistant"]').last()).toBeVisible({ timeout });
  await expect
    .poll(
      async () =>
        page.evaluate(() => {
          const assistant = [...document.querySelectorAll('[data-role="assistant"]')].at(-1);
          if (!assistant) return { total: 0, ready: 0, failed: 0 };
          const nodes = [...assistant.querySelectorAll('.recoverable-image')];
          let ready = 0;
          let failed = 0;
          for (const node of nodes) {
            const state = node.getAttribute('data-image-state');
            const img = node.querySelector('img');
            if (state === 'ready' && img && img.naturalWidth > 0) ready++;
            if (state === 'failed') failed++;
          }
          return { total: nodes.length, ready, failed };
        }),
      { timeout, message: `All ${expectedCount} embedded images must finish loaded` },
    )
    .toEqual({ total: expectedCount, ready: expectedCount, failed: 0 });
}

test('embedded outside-workspace and workspace chat images load cold, warm, after worker restart, from map, and throttled', async ({ browser }, info) => {
  test.setTimeout(240_000);
  const f = await fixture(browser, info);
  try {
    const owner = await f.account('chatimgowner');
    const device = await f.device(owner, 1);
    await f.bind(owner, device);

    const outsideDir = join(f.root, 'outside-shots');
    const insideDir = join(f.root, 'workspace-1', 'inside-shots');
    await mkdir(outsideDir, { recursive: true });
    await mkdir(insideDir, { recursive: true });

    const images: Array<{ alt: string; path: string }> = [];
    for (let i = 1; i <= 6; i++) {
      const path = join(outsideDir, `outside-${i}.png`);
      await writeFile(path, makePng(100 + i * 31));
      images.push({ alt: `PR 评审 ${i}`, path });
    }
    for (let i = 1; i <= 2; i++) {
      const path = join(insideDir, `inside-${i}.png`);
      await writeFile(path, makePng(500 + i * 47));
      images.push({ alt: `Inside ${i}`, path });
    }

    const markdown = [
      'Embedded review screenshots:',
      ...images.map((item) => `![${item.alt}](${item.path})`),
      'All screenshots listed',
    ].join('\n\n');

    await owner.page.goto(device.url);
    const promptBox = owner.page.locator('[role="textbox"][aria-label="Prompt"][contenteditable]:not([contenteditable="false"])');
    await expect(promptBox).toBeVisible();
    await promptBox.fill(`Reply with exactly ${markdown}`);
    await owner.page.getByRole('button', { name: 'Send Prompt', exact: true }).click();
    await expect(owner.page.locator('[data-role="assistant"]').last()).toContainText('All screenshots listed', { timeout: 30_000 });
    await assertAllImagesLoaded(owner.page, images.length);

    // 1. Cold load in a fresh browser context: no raw-path 404 requests and all images load.
    {
      const cold = await f.login(owner, '/relay-account');
      const rawPathRequests: string[] = [];
      cold.page.on('request', (req) => {
        if (/outside-shots|inside-shots/.test(new URL(req.url()).pathname)) rawPathRequests.push(req.url());
      });
      await cold.page.goto(device.url);
      await assertAllImagesLoaded(cold.page, images.length);
      expect(rawPathRequests, 'Local image paths must wait for relay access instead of requesting raw web paths').toEqual([]);
    }

    // 2. Warm navigation: leave to device page and return.
    {
      const rawPathRequests: string[] = [];
      const onReq = (req: import('@playwright/test').Request) => {
        if (/outside-shots|inside-shots/.test(new URL(req.url()).pathname)) rawPathRequests.push(req.url());
      };
      owner.page.on('request', onReq);
      try {
        await owner.page.goto(`${f.base}/desktop/devices/${device.id}`);
        await expect(owner.page.getByTestId('desktop-devices')).toBeVisible();
        await owner.page.goto(device.url);
        await assertAllImagesLoaded(owner.page, images.length);
        expect(rawPathRequests).toEqual([]);
      } finally {
        owner.page.off('request', onReq);
      }
    }

    // 3. After Service Worker restart + cleared HTTP cache.
    {
      const cdp = await owner.context.newCDPSession(owner.page);
      try {
        await cdp.send('ServiceWorker.enable');
        await cdp.send('ServiceWorker.stopAllWorkers');
        await owner.page.waitForTimeout(300);
        await cdp.send('Network.clearBrowserCache');
        await owner.page.reload();
        await assertAllImagesLoaded(owner.page, images.length);
      } finally {
        await cdp.detach();
      }
    }

    // 4. Open from Desktop Thread Map under 450ms RTT (exercises the 200ms early route commit).
    {
      const mapUser = await f.login(owner, '/relay-account');
      await mapUser.page.goto(`${f.base}/desktop/devices/${device.id}`);
      await expect(mapUser.page.getByTestId('desktop-devices')).toBeVisible();
      await mapUser.page.locator('[data-desktop-map-link]').click();
      const tileLink = mapUser.page.locator(`.thread-map-tile-link[href*="${device.thread}"]`).first();
      await expect(tileLink).toBeVisible({ timeout: 25_000 });
      const rawPathRequests: string[] = [];
      mapUser.page.on('request', (req) => {
        if (/outside-shots|inside-shots/.test(new URL(req.url()).pathname)) rawPathRequests.push(req.url());
      });
      const cdp = await mapUser.context.newCDPSession(mapUser.page);
      try {
        await cdp.send('Network.enable');
        await cdp.send('Network.emulateNetworkConditions', {
          offline: false,
          latency: 450,
          downloadThroughput: 150 * 1024,
          uploadThroughput: 150 * 1024,
        });
        await tileLink.click();
        await expect(mapUser.page).toHaveURL(new RegExp(`/devices/${device.id}/threads/${device.thread}`), { timeout: 30_000 });
        await assertAllImagesLoaded(mapUser.page, images.length, 40_000);
        expect(rawPathRequests).toEqual([]);
      } finally {
        await cdp.send('Network.emulateNetworkConditions', {
          offline: false,
          latency: 0,
          downloadThroughput: -1,
          uploadThroughput: -1,
        });
        await cdp.detach();
      }
    }

    // 5. Throttled cold load with delayed /relay/access (1.8s) and a 2.5s partial transient 429 burst:
    // never shows unavailable while access is pending, and recovers all 8 images automatically.
    {
      const throttled = await f.login(owner, '/relay-account');
      const rawPathRequests: string[] = [];
      throttled.page.on('request', (req) => {
        if (/outside-shots|inside-shots/.test(new URL(req.url()).pathname)) rawPathRequests.push(req.url());
      });
      await throttled.page.route('**/relay/access**', async (route) => {
        await new Promise((done) => setTimeout(done, 1_800));
        await route.continue();
      });
      let firstLinkedAt = 0;
      let linkedSeen = 0;
      await throttled.context.route('**/linked-files/raw**', async (route) => {
        if (!firstLinkedAt) firstLinkedAt = Date.now();
        linkedSeen++;
        if (linkedSeen >= 5 && Date.now() - firstLinkedAt < 2_500) {
          await route.fulfill({
            status: 429,
            contentType: 'application/json',
            body: JSON.stringify({ code: 'gateway_unavailable', message: 'Device is busy; retry shortly' }),
          });
          return;
        }
        await route.continue();
      });
      const cdp = await throttled.context.newCDPSession(throttled.page);
      try {
        await cdp.send('Network.enable');
        await cdp.send('Network.emulateNetworkConditions', {
          offline: false,
          latency: 500,
          downloadThroughput: 120 * 1024,
          uploadThroughput: 120 * 1024,
        });
        await throttled.page.goto(device.url, { timeout: 60_000 });
        await assertAllImagesLoaded(throttled.page, images.length, 45_000);
        expect(rawPathRequests).toEqual([]);
      } finally {
        await cdp.send('Network.emulateNetworkConditions', {
          offline: false,
          latency: 0,
          downloadThroughput: -1,
          uploadThroughput: -1,
        });
        await cdp.detach();
      }
    }
  } finally {
    await f.close();
  }
});
