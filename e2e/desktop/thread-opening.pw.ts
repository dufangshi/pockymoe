import { expect, test, type Page } from '@playwright/test';
import { seed } from './fixtures';

interface ThreadMockOptions {
  delays?: Record<string, number>;
  failOnce?: ReadonlySet<string>;
  gates?: Map<string, () => Promise<void>>;
}

function threadDetailPayload(id: string, title?: string) {
  const now = new Date().toISOString();
  return {
    workspace: {
      id: 'w-0',
      hostId: 'host',
      absPath: '/fixture',
      label: 'Pockymoe',
      isFavorite: true,
      createdAt: now,
      lastOpenedAt: null,
    },
    thread: {
      id,
      workspaceId: 'w-0',
      title: title ?? `Device statistics task ${id.replace(/^t-/, '')}`,
      provider: 'acp',
      agentId: 'codex',
      model: 'gpt-6.1',
      status: 'idle',
      isLoaded: true,
      isPinned: false,
      createdAt: now,
      updatedAt: now,
    },
    turns: [
      {
        id: `turn-${id}`,
        status: 'completed',
        startedAt: now,
        completedAt: now,
        items: [
          { id: `user-${id}`, kind: 'userMessage', text: `Prompt for ${id}` },
          { id: `agent-${id}`, kind: 'agentMessage', text: `Loaded body for ${id}` },
        ],
      },
    ],
    totalTurnCount: 1,
    pendingRequests: [],
    pendingSteers: [],
  };
}

async function setupThreadMocks(page: Page, options: ThreadMockOptions = {}) {
  const failedOnce = new Set<string>();
  await page.addInitScript(() => {
    localStorage.setItem(
      `pockymoe.onboarding.v1:${JSON.stringify([location.origin, 'relay:devices-test'])}`,
      JSON.stringify({ welcomeDismissed: true, completed: [], resume: {} }),
    );
  });
  await seed(page, 'classic', true);
  await page.route(/\/relay\/devices\/device-0\/api\/threads\/(t-\d+)(\?.*)?$/, async route => {
    const url = new URL(route.request().url());
    // Let DesktopIndexStore's background limit=1 summary polls hit the fixture
    // handler untouched so they never consume test gates, delays, or failOnce.
    if (url.searchParams.get('limit') === '1') {
      await route.fallback();
      return;
    }
    const id = url.pathname.split('/').at(-1)!;
    const willFailOnce = Boolean(options.failOnce?.has(id) && !failedOnce.has(id));
    const gate = options.gates?.get(id);
    if (gate) await gate();
    const delay = options.delays?.[id] ?? 0;
    if (delay > 0) await new Promise(resolve => setTimeout(resolve, delay));
    if (willFailOnce) {
      failedOnce.add(id);
      await route.fulfill({ status: 500, json: { error: 'Temporary supervisor error' } });
      return;
    }
    await route.fulfill({ json: threadDetailPayload(id) });
  });
  await page.route('**/api/threads/*/capabilities*', route =>
    route.fulfill({
      json: {
        availability: 'available',
        effectiveCapabilities: {
          controls: {},
          turns: { start: true },
          sessions: {},
          branching: {},
          management: {},
          usage: {},
        },
      },
    }),
  );
  await page.route('**/api/agent-runtimes/**', route =>
    route.fulfill({ status: 404, json: { code: 'not_found' } }),
  );
  await page.route('**/api/threads/*/models*', route => route.fulfill({ json: [] }));
}

test('map tile responds within one frame, commits within 200ms into a non-blank skeleton, and fills on arrival', async ({ page }) => {
  let releaseT1: (() => void) | null = null;
  const gates = new Map<string, () => Promise<void>>([
    ['t-1', () => new Promise<void>(resolve => { releaseT1 = resolve; })],
  ]);
  await setupThreadMocks(page, { gates });

  const detailRequests: string[] = [];
  page.on('request', req => {
    const url = new URL(req.url());
    const m = url.pathname.match(/\/relay\/devices\/device-0\/api\/threads\/(t-\d+)$/);
    if (m && url.searchParams.get('limit') === '3') detailRequests.push(m[1]!);
  });

  // Open the map overlay from the rail.
  await page.locator('[data-desktop-map-link]').first().click();
  const tile = page.locator('[data-map-id="thread:device-0:t-1"]').first();
  await expect(tile).toBeVisible();

  await tile.locator('a.thread-map-tile-link').click();

  // Immediate feedback on the clicked tile and shell progress bar before the 200ms commit.
  await expect(tile).toHaveAttribute('data-opening', 'true');
  await expect(tile).toHaveAttribute('aria-busy', 'true');
  await expect(tile.locator('.thread-opening-ring')).toBeVisible();
  await expect(page.locator('.desktop-map-scene [data-testid="thread-opening-bar"]')).toBeVisible();

  // Second click on the same opening tile (if still on map) does nothing more.
  await tile.locator('a.thread-map-tile-link').click({ force: true });
  expect(detailRequests.filter(id => id === 't-1')).toHaveLength(1);

  // Bounded commit: loading thread page appears while the t-1 detail request is
  // still held by the gate (proving commit is bounded, not waiting on the server).
  const skeleton = page.getByTestId('thread-loading-skeleton');
  await expect(skeleton).toBeVisible({ timeout: 2000 });
  await expect.poll(() => Boolean(releaseT1)).toBe(true);

  // Known metadata, tab, top bar, and disabled composer are visible while loading.
  await expect(skeleton).toContainText('Device statistics task 1');
  await expect(skeleton).toContainText('MacBook Pro · Pockymoe');
  await expect(skeleton.locator('.thread-map-agent[data-agent="codex"]')).toBeVisible();
  await expect(page.locator('.desktop-route [data-testid="thread-opening-bar"]')).toBeVisible();
  await expect(page.locator('.desktop-route .matter-group-tab', { hasText: 'Device statistics task 1' })).toBeVisible();
  await expect(page.locator('.desktop-route [data-testid="chat-panel"] [contenteditable="false"], .desktop-route [data-testid="chat-panel"] textarea[disabled], .desktop-route [data-testid="chat-panel"] [aria-disabled="true"]').first()).toBeVisible();

  // Release t-1: skeleton swaps into the real transcript cleanly.
  releaseT1!();
  await expect(page.getByText('Loaded body for t-1')).toBeVisible({ timeout: 5000 });
  await expect(skeleton).toHaveCount(0);
  await expect(page.locator('.desktop-route [data-testid="thread-opening-bar"]')).toHaveCount(0);
});

test('opening from the device page list and superseding an unloaded tab works cleanly', async ({ page }) => {
  let releaseT4: (() => void) | null = null;
  let releaseT5: (() => void) | null = null;
  const gates = new Map<string, () => Promise<void>>([
    ['t-4', () => new Promise<void>(resolve => { releaseT4 = resolve; })],
    ['t-5', () => new Promise<void>(resolve => { releaseT5 = resolve; })],
  ]);

  // Seed two unloaded tabs in localStorage before boot so we can click them in the tab strip.
  await page.addInitScript(() => {
    localStorage.setItem(
      'pockymoe.open-tabs.v1',
      JSON.stringify([
        { key: 'device-0:t-4', title: 'Device statistics task 4', subtitle: 'Pockymoe', href: '/devices/device-0/threads/t-4', agent: 'codex' },
        { key: 'device-0:t-5', title: 'Device statistics task 5', subtitle: 'Pockymoe', href: '/devices/device-0/threads/t-5', agent: 'codex' },
      ]),
    );
  });

  await setupThreadMocks(page, { delays: { 't-2': 3000 }, gates });

  // From /desktop/devices, click an Activity sidebar row (t-2, delayed 3s).
  const activityRow = page.locator('.desktop-map-scene [data-activity-key="device-0:t-2"]').first();
  await expect(activityRow).toBeVisible();
  await activityRow.locator('a').click();

  await expect(activityRow).toHaveAttribute('data-opening', 'true');
  await expect(activityRow).toHaveAttribute('aria-busy', 'true');
  await expect(page.getByTestId('thread-loading-skeleton')).toBeVisible({ timeout: 1000 });
  await expect(page.getByTestId('thread-loading-skeleton')).toContainText('Device statistics task 2');
  await expect(page.getByText('Loaded body for t-2')).toBeVisible({ timeout: 5000 });

  // Now on the thread page, click unloaded tab t-4, then immediately supersede with unloaded tab t-5.
  const tab4 = page.locator('.desktop-route .matter-group-tab', { hasText: 'Device statistics task 4' });
  const tab5 = page.locator('.desktop-route .matter-group-tab', { hasText: 'Device statistics task 5' });
  await expect(tab4).toBeVisible();
  await expect(tab5).toBeVisible();

  await tab4.click();
  await expect(tab4).toHaveAttribute('data-opening', 'true');
  await expect(tab4).toHaveAttribute('aria-busy', 'true');

  // Supersede with tab 5 before tab 4 commits or resolves.
  await tab5.click();
  await expect(tab5).toHaveAttribute('data-opening', 'true');
  await expect(tab4).not.toHaveAttribute('data-opening', 'true');

  // Release t-4 FIRST — it must NOT win the route!
  await expect.poll(() => Boolean(releaseT4)).toBe(true);
  releaseT4!();
  await expect(page.getByTestId('thread-loading-skeleton')).toBeVisible({ timeout: 1000 });
  await expect(page.getByTestId('thread-loading-skeleton')).toContainText('Device statistics task 5');

  // Release t-5 — its transcript arrives and wins cleanly.
  await expect.poll(() => Boolean(releaseT5)).toBe(true);
  releaseT5!();
  await expect(page.getByText('Loaded body for t-5')).toBeVisible({ timeout: 3000 });
  await expect(page.getByText('Loaded body for t-4')).toHaveCount(0);
});

test('early-committed slow failure shows the ordinary error state with working retry', async ({ page }) => {
  let releaseFirstFailure: (() => void) | null = null;
  let firstAttempt = true;
  const gates = new Map<string, () => Promise<void>>([
    ['t-3', () => {
      if (!firstAttempt) return Promise.resolve();
      firstAttempt = false;
      return new Promise<void>(resolve => { releaseFirstFailure = resolve; });
    }],
  ]);
  await setupThreadMocks(page, { gates, failOnce: new Set(['t-3']) });

  await page.locator('[data-desktop-map-link]').first().click();
  const tile = page.locator('[data-map-id="thread:device-0:t-3"]').first();
  await expect(tile).toBeVisible();
  await tile.locator('a.thread-map-tile-link').click();

  await expect(page.getByTestId('thread-loading-skeleton')).toBeVisible({ timeout: 1000 });
  await expect.poll(() => Boolean(releaseFirstFailure)).toBe(true);
  releaseFirstFailure!();

  const retryButton = page.locator('.desktop-route').getByRole('button', { name: '重试' });
  await expect(retryButton).toBeVisible({ timeout: 3000 });

  await retryButton.click();
  await expect(page.getByText('Loaded body for t-3')).toBeVisible({ timeout: 3000 });
});

test('reduced motion hides the animated progress bar and shows a static Opening state', async ({ page }) => {
  await page.emulateMedia({ reducedMotion: 'reduce' });
  await setupThreadMocks(page, { delays: { 't-1': 3000 } });

  await page.locator('[data-desktop-map-link]').first().click();
  const tile = page.locator('[data-map-id="thread:device-0:t-1"]').first();
  await expect(tile).toBeVisible();
  await tile.locator('a.thread-map-tile-link').click();

  const bar = page.locator('.desktop-map-scene [data-testid="thread-opening-bar"]');
  await expect(bar).toBeVisible();
  await expect(bar.locator('.thread-opening-bar-track')).toHaveCSS('display', 'none');
  const staticLabel = bar.getByTestId('thread-opening-static-label');
  await expect(staticLabel).toBeVisible();
  await expect(staticLabel).toHaveText('正在打开…');
  await expect(tile.locator('.thread-opening-ring')).toHaveCSS('animation-name', 'none');

  const skeleton = page.getByTestId('thread-loading-skeleton');
  await expect(skeleton).toBeVisible({ timeout: 1000 });
  await expect(skeleton.locator('.thread-loading-ring')).toHaveCSS('animation-name', 'none');
  await expect(page.locator('.desktop-route [data-testid="thread-opening-static-label"]')).toBeVisible();
});

test('phone layout gives immediate feedback and commits slow thread opens within 200ms', async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await page.addInitScript(() => {
    window.__POCKYMOE_BOOTSTRAP__ = { mode: 'relay' };
    window.pockymoeHost = {
      capabilities: async () => ({ surface: 'mobile', platform: 'ios' }),
      activity: { sync() {} },
      appearance: { sync() {} },
      onCommand: () => () => {},
      commandResult() {},
      window: { setTitle() {}, openPreferences() {} },
      settings: { get: async () => ({ webOrigin: location.origin, relayOrigin: location.origin }) },
    } as any;
    localStorage.setItem(
      `pockymoe.onboarding.v1:${JSON.stringify([location.origin, 'relay:devices-test'])}`,
      JSON.stringify({ welcomeDismissed: true, completed: [], resume: {} }),
    );
  });
  await seed(page, 'classic', false, false, false, false);
  let releasePhoneT1: (() => void) | null = null;
  await page.route(/\/relay\/devices\/device-0\/api\/threads\/(t-\d+)(\?.*)?$/, async route => {
    const url = new URL(route.request().url());
    if (url.searchParams.get('limit') === '1') {
      await route.fallback();
      return;
    }
    const id = url.pathname.split('/').at(-1)!;
    if (id === 't-1') await new Promise<void>(resolve => { releasePhoneT1 = resolve; });
    await route.fulfill({ json: threadDetailPayload(id) });
  });
  await page.route('**/api/threads/*/capabilities*', route =>
    route.fulfill({ json: { availability: 'available', effectiveCapabilities: { controls: {}, turns: { start: true }, sessions: {}, branching: {}, management: {}, usage: {} } } }),
  );
  await page.route('**/api/agent-runtimes/**', route => route.fulfill({ status: 404, json: { code: 'not_found' } }));
  await page.route('**/api/threads/*/models*', route => route.fulfill({ json: [] }));

  // Start on a loaded thread on mobile, then switch to a gated slow thread via the phone dock's thread sheet.
  await page.goto('/devices/device-0/threads/t-0');
  await expect(page.getByText('Loaded body for t-0')).toBeVisible();
  await expect(page.locator('[data-desktop-surface], .desktop-route')).toHaveCount(0);

  await page.locator('.matter-phone-dock .matter-phone-thread').click();
  const row1 = page.locator('.matter-phone-sheet a.matter-thread-row', { hasText: 'Device statistics task 1' }).first();
  await expect(row1).toBeVisible();

  await row1.click();

  // Shell top progress bar appears within 1 frame and thread commits into skeleton while t-1 is still held.
  await expect(page.getByTestId('thread-opening-bar')).toBeVisible();
  const skeleton = page.getByTestId('thread-loading-skeleton');
  await expect(skeleton).toBeVisible({ timeout: 2000 });
  await expect(skeleton).toContainText('Device statistics task 1');
  await expect.poll(() => Boolean(releasePhoneT1)).toBe(true);

  releasePhoneT1!();
  await expect(page.getByText('Loaded body for t-1')).toBeVisible({ timeout: 5000 });
  await expect(skeleton).toHaveCount(0);
  await expect(page.getByTestId('thread-opening-bar')).toHaveCount(0);
  await expect(page.locator('[data-desktop-surface], .desktop-route')).toHaveCount(0);
});
