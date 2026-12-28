import { randomUUID } from 'node:crypto';
import { mkdir } from 'node:fs/promises';
import path from 'node:path';
import { expect, test, type APIRequestContext, type Page } from '@playwright/test';

const api = `http://127.0.0.1:${process.env.E2E_API_PORT ?? 8787}`;

test.afterEach(async ({ page }) => { await page.unrouteAll({ behavior: 'ignoreErrors' }); });

async function openComposer(page: Page, request: APIRequestContext, mode: 'light' | 'dark' = 'light', running = false, preset: 'studio' | 'terminal' = 'studio') {
  // A subscription and a reported context window, so the usage meter and the bar render.
  const reportedContext = { availability: 'available', remainingPercent: 60, tokensInContextWindow: 1000, modelContextWindow: 2500, updatedAt: new Date().toISOString() };
  let usageAvailable = true;
  await page.route('**/api/agent-runtimes/*/subscription-usage*', (route) => route.fulfill({ json: { usage: usageAvailable ? {
    provider: 'claude', authKind: 'subscription', observedAt: new Date().toISOString(), stale: false,
    windows: [
      { id: '5h', durationMinutes: 300, label: '5h', usedPercent: 20, resetsAt: new Date(Date.now() + 3_600_000).toISOString() },
      { id: '7d', durationMinutes: 10_080, label: '7d', usedPercent: 40, resetsAt: new Date(Date.now() + 86_400_000).toISOString() },
    ] } : null } }));
  await page.route(/\/api\/threads\/[0-9a-f-]+\?/, async (route) => {
    const response = await route.fetch();
    const detail = await response.json();
    detail.thread.contextUsage = reportedContext;
    if (running) Object.assign(detail.thread, { status: 'running', activeTurnId: 'turn-running' });
    await route.fulfill({ response, json: detail });
  });
  // Setting responses return the same persisted reading as thread GETs.
  await page.route(/\/api\/threads\/[0-9a-f-]+\/settings$/, async route => {
    const response = await route.fetch();
    const thread = await response.json();
    thread.contextUsage = reportedContext;
    await route.fulfill({ response, json: thread });
  });
  const absPath = path.resolve(process.env.E2E_WORKSPACE_ROOT!, `composer-${randomUUID()}`);
  await mkdir(absPath, { recursive: true });
  const workspace = await (await request.post(`${api}/api/workspaces`, { data: { absPath, label: 'composer' } })).json();
  const started = await (await request.post(`${api}/api/threads/start`, {
    data: { workspaceId: workspace.id, title: 'Theme composer', provider: 'acp', agentId: 'claude', model: 'ios-e2e-stream', approvalMode: 'yolo' },
  })).json();
  const thread = started.thread ?? started;
  await page.addInitScript(({ mode, preset }) => {
    localStorage.setItem('pockymoe-theme-preset', preset);
    localStorage.setItem('remote-codex-theme-mode', mode);
    localStorage.setItem('remote-codex.locale', 'en');
    localStorage.setItem(`pockymoe.onboarding.v1:${JSON.stringify([window.location.origin, 'local:owner'])}`, JSON.stringify({ welcomeDismissed: true, completed: [], resume: {} }));
  }, { mode, preset });
  await page.goto(`/threads/${thread.id}`);
  const later = page.getByRole('button', { name: 'Later' });
  if (await later.isVisible({ timeout: 3000 }).catch(() => false)) await later.click();
  const composer = page.getByTestId('chat-composer');
  await expect(composer).toBeVisible();
  return { composer, editor: composer.getByRole('textbox', { name: 'Prompt', exact: true }), hideUsage: async () => { usageAvailable = false; await page.reload(); await expect(composer).toBeVisible(); await expect(composer.locator('.thread-composer-usage-tag')).toHaveCount(0); } };
}

// Close an open menu with an outside click on the empty conversation; the page corner
// holds the phone drawer button in some themes.
async function dismiss(page: Page) {
  const viewport = page.viewportSize()!;
  await page.mouse.click(viewport.width / 2, viewport.height / 3);
}

for (const preset of ['studio', 'terminal'] as const) test(`${preset} menus open by pointer and keyboard and keep their items`, async ({ page, request }, info) => {
  const mobile = info.project.name === 'mobile-chromium';
  await page.route(/\/api\/threads\/[0-9a-f-]+\/models(?:\?|$)/, route => route.fulfill({ json: [{
    id: 'ios-e2e-stream', model: 'ios-e2e-stream', displayName: 'Stream', description: '', isDefault: true, hidden: false,
    defaultReasoningEffort: 'medium', supportedReasoningEfforts: ['low', 'medium', 'high'].map(reasoningEffort => ({ reasoningEffort, description: '' })),
  }] }));
  const { composer, editor } = await openComposer(page, request, 'dark', false, preset);
  await expect(page.locator('html')).toHaveAttribute('data-theme-preset', preset);
  await expect(editor).toBeEditable();
  if (mobile) await editor.tap(); else await editor.click();
  const slash = composer.getByRole('button', { name: 'Open slash toolbox', exact: true });
  if (mobile) await slash.tap(); else await slash.click();
  const goal = page.locator('[data-toolbox-action="goal"]');
  await expect(goal).toBeVisible();
  // Studio asks for the rich menus (docs/theme-packs.md, capability flags); Terminal keeps the plain ones.
  if (preset === 'studio') await expect(goal.locator('.composer-toolbox-icon')).toBeVisible();
  await expect(page.locator('[data-toolbox-action="plan"]')).toHaveAttribute('aria-checked', 'false');
  await expect(page.locator('[data-toolbox-action="plan"] .composer-toolbox-switch:not([data-on])')).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(goal).toBeHidden();

  await editor.focus();
  const attach = composer.getByRole('button', { name: 'Add attachment', exact: true });
  await attach.focus();
  await page.keyboard.press('Enter');
  await expect(page.getByRole('menuitem', { name: 'Photo' })).toBeVisible();
  await expect(page.locator('.composer-attach-icon')).toHaveCount(preset === 'studio' ? 2 : 0);
  await dismiss(page);

  await editor.focus();
  const model = composer.getByTestId('composer-model-label');
  await model.click();
  await expect(model).toHaveAttribute('aria-expanded', 'true');
  await expect(page.getByRole('slider', { name: 'Effort' })).toHaveAttribute('aria-valuetext', 'medium');
  await expect(page.getByRole('menuitemradio', { checked: true })).toBeVisible();
  if (mobile) await page.getByRole('dialog', { name: 'Model', exact: true }).getByRole('button', { name: 'Close model picker' }).tap();
  else await dismiss(page);
  await expect(model).toHaveAttribute('aria-expanded', 'false');

  await editor.click();
  await page.keyboard.type(`hello from ${preset}`);
  const send = composer.locator('.thread-graph-composer-send-button');
  await expect(send).toBeEnabled();
  await expect(send.locator('svg')).toBeVisible();
  const sent = page.waitForResponse(response => response.url().endsWith('/prompt') && response.request().method() === 'POST');
  if (mobile) await send.tap();
  else await page.keyboard.press('Control+Enter');
  expect((await sent).ok()).toBe(true);
  await expect(editor).toHaveText('');
});

test('the composer respects reduced motion', async ({ page, request }) => {
  await page.emulateMedia({ reducedMotion: 'reduce' });
  const { composer } = await openComposer(page, request);
  const transition = await composer.locator('.thread-graph-composer-send-button').evaluate((el) => getComputedStyle(el).transitionDuration);
  expect(transition.split(',').every((value) => parseFloat(value) === 0)).toBe(true);
});

for (const preset of ['studio', 'terminal'] as const)
for (const mode of ['light', 'dark'] as const) test(`${preset} usage meter replaces the border without shifting controls (${mode})`, async ({ page, request }, info) => {
  const { composer, editor, hideUsage } = await openComposer(page, request, mode, false, preset);
  const usage = composer.locator('.thread-graph-composer-shell .thread-composer-usage-tag .thread-subscription-usage');
  await expect(usage).toBeVisible();
  await expect(composer.locator('.thread-composer-usage-footer')).toHaveCount(0);
  const g = await composer.evaluate((node) => {
    const r = (s: string) => node.querySelector(s)!.getBoundingClientRect();
    return { shell: r('.thread-graph-composer-shell'), usage: r('.thread-subscription-usage'), chip: r('.composer-model-label'), meter: r('.composer-context-meter'), bar: r('.composer-context-meter .thread-context-bar'), size: getComputedStyle(node.querySelector('.thread-subscription-usage')!).fontSize };
  });
  // A legend centred on the bottom border, with no separate row or pill.
  expect(Math.abs((g.usage.top + g.usage.bottom) / 2 - g.shell.bottom)).toBeLessThanOrEqual(1.5);
  expect(g.usage.bottom).toBeLessThan(page.viewportSize()!.height - 4);
  expect(g.usage.right).toBeLessThan(g.shell.right - 15);
  expect(g.usage.left).toBeGreaterThan(g.shell.left + 15);
  await expect(usage).toHaveCSS('border-top-width', '0px');
  await expect(usage).toHaveCSS('background-color', 'rgba(0, 0, 0, 0)');
  expect(await usage.evaluate((el) => getComputedStyle(el).backgroundImage)).toContain('rgba(0, 0, 0, 0)');
  expect(parseFloat(g.size)).toBeLessThanOrEqual(9);
  await editor.click();
  const focused = await composer.locator('.thread-graph-composer-shell').boundingBox();
  await usage.click();
  await expect(usage).toHaveAttribute('aria-expanded', 'true');
  const details = page.getByRole('tooltip');
  await expect(details).toBeVisible();
  await expect(details).toContainText('80% remaining');
  await expect(details).toContainText('60% remaining');
  const surface = await details.evaluate((el) => {
    const bounds = el.getBoundingClientRect();
    const style = getComputedStyle(el);
    const topmost = document.elementFromPoint(bounds.left + bounds.width / 2, bounds.top + bounds.height / 2);
    return { topLayer: el.matches(':popover-open'), bg: style.backgroundColor, opacity: style.opacity, topmost: !!topmost && el.contains(topmost), bounds };
  });
  expect(surface.topLayer).toBe(true);
  expect(surface.opacity).toBe('1');
  expect(surface.bg).not.toMatch(/rgba|transparent|\/\s*0[.]/);
  expect(surface.topmost).toBe(true);
  expect(surface.bounds.left).toBeGreaterThanOrEqual(0);
  expect(surface.bounds.right).toBeLessThanOrEqual(page.viewportSize()!.width);
  expect(surface.bounds.bottom).toBeLessThan(focused!.y);
  // Opening the usage panel keeps the prompt geometry stable.
  expect(await composer.locator('.thread-graph-composer-shell').boundingBox()).toEqual(focused);
  await page.screenshot({ path: info.outputPath(`usage-${preset}-${mode}-open.png`), scale: 'css' });
  await page.keyboard.press('Escape');
  await expect(details).toHaveCount(0);
  await expect(usage).toHaveAttribute('aria-expanded', 'false');
  await dismiss(page);
  await expect(composer).toHaveAttribute('data-composer-layout', 'collapsed');
  await page.screenshot({ path: info.outputPath(`usage-${preset}-${mode}-closed.png`), scale: 'css' });
  const geometry = () => composer.evaluate((node) =>
    ['.thread-graph-composer-shell', '.thread-graph-composer-toolbar', '.composer-model-label', '.thread-graph-composer-send-button']
      .map((selector) => node.querySelector(selector)!.getBoundingClientRect().toJSON()));
  const withUsage = await geometry();
  await hideUsage();
  // Adding allowance data must never add padding, raise buttons, or move a pane.
  expect(await geometry()).toEqual(withUsage);
});

for (const preset of ['studio', 'terminal'] as const) test(`${preset} model settings and context open separately`, async ({ page, request }, info) => {
  await page.route(/\/api\/(agent-runtimes\/[^/]+|threads\/[0-9a-f-]+)\/models(?:\?|$)/, route => route.fulfill({ json:
    ['Opus 5.5', '6.1 Sol', '6 Astra', '6 Sol', '6 Luna', '5.6 Sol'].map((displayName, index) => ({
      id: index ? `model-${index}` : 'ios-e2e-stream', model: index ? `model-${index}` : 'ios-e2e-stream', displayName,
      description: '', hidden: false, isDefault: index === 0, defaultReasoningEffort: 'medium',
      supportedReasoningEfforts: ['low', 'medium', 'high', 'xhigh', 'max', 'ultra'].map(reasoningEffort => ({ reasoningEffort, description: '' })),
    }))
  }));
  const { composer, editor } = await openComposer(page, request, 'dark', false, preset);
  await expect(page.locator('html')).toHaveAttribute('data-theme-preset', preset);
  await expect(editor).toBeEditable();
  // The page may still be settling its focus just after it loads, which folds the composer again.
  await expect(async () => {
    await editor.focus();
    await composer.getByTestId('composer-model-label').click({ timeout: 1000 });
  }).toPass();
  const menu = page.locator('.composer-model-menu');
  await expect(menu).toBeVisible();
  await expect(menu.getByRole('menuitemradio')).toHaveCount(6);
  await expect(menu.locator('.composer-context-summary')).toHaveCount(0);
  await expect(composer.getByTestId('composer-context-meter')).toBeVisible();
  await expect(menu.getByRole('slider', { name: 'Effort' })).toBeVisible();
  await expect(menu).toHaveCSS('opacity', '1');
  const background = await menu.evaluate(element => getComputedStyle(element).backgroundColor);
  expect(background).not.toMatch(/(?:\/|,)\s*0\.\d+\s*\)$/);
  const geometry = await menu.evaluate(element => {
    const rect = element.getBoundingClientRect();
    const last = [...element.querySelectorAll('[role=menuitemradio]')].at(-1)!.getBoundingClientRect();
    return { top: rect.top, bottom: rect.bottom, height: rect.height, left: rect.left, right: rect.right,
      lastBottom: last.bottom,
      rowHeights: [...element.querySelectorAll('[role=menuitemradio]')].map(button => button.getBoundingClientRect().height) };
  });
  expect(geometry.lastBottom).toBeLessThanOrEqual(geometry.bottom);
  if (info.project.name === 'mobile-chromium') {
    // Phones get a bottom sheet with finger-sized rows (docs/ui-principles.md §4, §10).
    expect(Math.min(...geometry.rowHeights)).toBeGreaterThanOrEqual(44);
    expect(geometry.bottom).toBeLessThanOrEqual(page.viewportSize()!.height + 1);
  } else {
    // Six models, the search, the labelled Context / price header and the effort slider row.
    expect(geometry.height, JSON.stringify(geometry)).toBeLessThanOrEqual(360);
    expect(geometry.top).toBeGreaterThanOrEqual(8);
    expect(geometry.left).toBeGreaterThanOrEqual(8);
    expect(geometry.right).toBeLessThanOrEqual(page.viewportSize()!.width - 8);
    expect(Math.max(...geometry.rowHeights)).toBeLessThanOrEqual(32);
  }
  await page.screenshot({ path: info.outputPath(`model-menu-${preset}.png`), scale: 'css' });
  await menu.getByRole('slider', { name: 'Effort' }).focus();
  await page.keyboard.press('Home');
  await expect(composer.getByTestId('composer-model-label')).toContainText('low');
  await page.keyboard.press('Escape');
  await expect(menu).toBeHidden();
  await composer.getByTestId('composer-model-label').click();
  await expect(menu.getByRole('slider', { name: 'Effort' })).toHaveAttribute('aria-valuetext', 'low');
  await page.keyboard.press('Escape');
  await composer.getByTestId('composer-context-meter').click();
  await expect(menu).toBeHidden();
  await expect(page.getByRole('dialog', { name: 'Context', exact: true })).toBeVisible();
  await expect(page.locator('.thread-context-amount')).toContainText('1k');
  await page.keyboard.press('Escape');
  await expect(composer.getByTestId('composer-context-meter')).toBeFocused();
});
