import { expect, test } from '@playwright/test';

/** Long-lived marks, with the motion each has per theme. */
const motions = (theme: string) => ({
  '[data-audit="status"] .matter-status-dot[data-status="running"]': theme === 'terminal' ? 'status-blink' : 'status-turn',
  '[data-audit="status"] .matter-status-dot[data-status="agents-running"]': 'status-breathe',
  '[data-audit="badge"] [data-running] > svg': 'status-breathe',
  '[data-audit="map"] .thread-map-running-dot': 'status-breathe',
  '[data-audit="transcript"] .thread-turn-head-dot': 'status-breathe',
  '[data-audit="transcript"] .thread-room-running': 'status-turn',
  '[data-audit="agents"] .thread-background-agent-status svg': 'status-breathe',
  '[data-audit="agents"] .thread-wait-mark svg': 'status-flip',
  '[data-audit="host"] .status-arc': 'status-turn',
  '[data-audit="host"] .native-agents-running-count svg': 'status-turn',
  '[data-audit="host"] .env-state-mark': 'status-turn',
});

test('production bundle applies running rings, steady agent colour and request spinners', async ({ page }) => {
  for (const theme of ['studio', 'terminal']) for (const mode of ['light', 'dark']) {
    await page.goto(`/e2e/fixtures/built-status.html?theme=${theme}&mode=${mode}`);
    await expect(page.locator('html')).toHaveAttribute('data-audit-ready', 'true');
    await expect(page.locator('html')).toHaveAttribute('data-theme-preset', theme);
    const avatar = page.locator('[data-audit="tabs"] .matter-thread-avatar').first();
    await expect(avatar).toBeVisible();
    const ring = await avatar.evaluate(el => ({ shadow: getComputedStyle(el).boxShadow, token: getComputedStyle(el).getPropertyValue('--tab-ring').trim() }));
    expect(ring.token).not.toBe('');
    expect(ring.shadow).toContain('2px');
    await expect.poll(() => avatar.evaluate(el => getComputedStyle(el, '::after').animationName)).toBe('status-breathe');
    for (const [mark, motion] of Object.entries(motions(theme))) await expect(page.locator(mark), mark).toHaveCSS('animation-name', motion);
    for (const status of ['waiting', 'unread', 'idle', 'interrupted', 'failed', 'unknown']) {
      await expect(page.locator(`[data-audit="status"] .matter-status-dot[data-status="${status}"]`)).toHaveCSS('animation-name', 'none');
    }
    const running = page.locator('[data-audit="status"] .matter-status-dot[data-status="running"]');
    if (theme === 'terminal') await expect(running).toHaveCSS('border-top-width', '0px');
    else await expect(running).toHaveCSS('border-top-color', 'rgba(0, 0, 0, 0)');
    await expect(page.locator('[data-audit="thought"] .tlog-title')).toHaveCSS('background-image', 'none');
    for (const text of ['.tlog-title', '.thread-graph-history-group-verb']) {
      await expect(page.locator(`[data-audit="thought"] ${text}`)).not.toHaveCSS('color', 'rgba(0, 0, 0, 0)');
    }
    await expect(page.locator('[data-audit="map"] .thread-map-dense-tile')).not.toHaveCSS('box-shadow', 'none');
    const badge = page.locator('[data-audit="badge"] [data-running] > svg');
    const idle = page.locator('[data-audit="badge"] button:not([data-running]) > svg');
    const color = await badge.evaluate(el => getComputedStyle(el).color);
    expect(color).not.toBe(await idle.evaluate(el => getComputedStyle(el).color));
    expect(color).toBe(await badge.evaluate(el => {
      const probe = document.createElement('span'); probe.style.color = 'var(--matter-agents-glow, #20bc87)'; el.parentElement!.append(probe);
      const value = getComputedStyle(probe).color; probe.remove(); return value;
    }));
    const spinner = page.locator('[data-audit="busy"] .request-spin');
    await expect(spinner).toHaveCSS('animation-name', 'request-spin');
    const initial = await spinner.evaluate(el => getComputedStyle(el).transform);
    await expect.poll(() => spinner.evaluate(el => getComputedStyle(el).transform)).not.toBe(initial);

    await expect(badge).toHaveCSS('color', color);
    await page.emulateMedia({ reducedMotion: 'reduce' });
    await expect(avatar).not.toHaveCSS('box-shadow', 'none');
    await expect(badge).toHaveCSS('color', color);
    await expect(spinner).toHaveCSS('animation-name', 'none');
    // Reduced motion leaves every mark at rest in its full shape.
    for (const mark of Object.keys(motions(theme))) {
      await expect(page.locator(mark), mark).toHaveCSS('animation-name', 'none');
      await expect(page.locator(mark), mark).toHaveCSS('opacity', '1');
    }
    expect(await page.evaluate(() => document.getAnimations().length)).toBe(0);
    await page.emulateMedia({ reducedMotion: 'no-preference' });
  }
});


test('thirty running threads move on one beat and let the browser sleep between', async ({ page }) => {
  test.setTimeout(90_000);
  await page.addInitScript(() => {
    const stats = { scheduled: 0, fired: 0 };
    Object.assign(window, { auditTimers: stats });
    const interval = window.setInterval, timeout = window.setTimeout;
    window.setInterval = ((callback: TimerHandler, delay?: number, ...args: unknown[]) => {
      stats.scheduled++;
      return interval(() => { stats.fired++; if (typeof callback === 'function') callback(...args); }, delay);
    }) as typeof window.setInterval;
    window.setTimeout = ((callback: TimerHandler, delay?: number, ...args: unknown[]) => {
      stats.scheduled++;
      return timeout(() => { stats.fired++; if (typeof callback === 'function') callback(...args); }, delay);
    }) as typeof window.setTimeout;
  });
  for (const [theme, mode] of [['studio', 'light'], ['terminal', 'dark']] as const) {
    await page.goto(`/e2e/fixtures/built-status.html?idle=1&theme=${theme}&mode=${mode}`);
    await expect(page.locator('html')).toHaveAttribute('data-audit-ready', 'true');
    await expect(page.locator('html')).toHaveAttribute('data-theme-preset', theme);
    await expect(page.locator('.fixture-sidebar .matter-status-dot[data-status="running"]')).toHaveCount(30);
    const marks = () => page.evaluate(() => {
      const all = document.getAnimations() as CSSAnimation[];
      return { phase: performance.now() % 3000, count: all.length, states: [...new Set(all.map(animation => animation.playState))],
        times: [...new Set(all.map(animation => Math.round(Number(animation.currentTime) / 50)))].length,
        properties: [...new Set(all.flatMap(animation => (animation.effect as KeyframeEffect).getKeyframes()
          .flatMap(frame => Object.keys(frame).filter(key => !['offset', 'computedOffset', 'easing', 'composite'].includes(key)))))] };
    });
    /** Read the marks at a time within the 3 s beat. */
    const marksAt = async (time: number) => {
      const { phase } = await marks();
      await page.waitForTimeout((time - phase + 3000) % 3000);
      return marks();
    };
    // A running animation wakes the browser for every refresh of the display, so between movements none may run.
    const { states, count, properties } = await marksAt(1500);
    expect(states).toEqual(['paused']);
    expect(count).toBeGreaterThanOrEqual(30);
    expect(properties.filter(property => property !== 'transform' && property !== 'opacity')).toEqual([]);
    // They do move again, together.
    await expect(async () => {
      const move = await marksAt(150);
      expect(move.phase).toBeLessThan(300);
      expect(move.states).toEqual(['running']);
      expect(move.times).toBeLessThanOrEqual(2);
    }).toPass({ timeout: 10_000 });
    await expect(page.locator('[data-beat]')).toHaveCount(0);
    // Two timers a beat serve every mark on the page.
    const stats = () => page.evaluate(() => (window as unknown as { auditTimers: { scheduled: number; fired: number } }).auditTimers);
    const before = (await stats()).fired;
    await page.waitForTimeout(3000);
    expect((await stats()).fired - before).toBeLessThanOrEqual(4);
    // The desktop client pauses rendering through this attribute; the marks rest with it.
    await page.evaluate(() => { document.documentElement.dataset.pockymoeRendering = 'paused'; });
    await expect.poll(() => page.evaluate(() => document.getAnimations().length)).toBe(0);
    // Without a moving mark no timer is left either.
    await page.waitForTimeout(3200);
    const idle = await stats();
    await page.waitForTimeout(1300);
    expect(await stats()).toEqual(idle);
  }
});


test('terminal cursors and Mermaid edges stay static in the production bundle', async ({ page }) => {
  await page.goto('/e2e/fixtures/built-status.html?libraries=terminal&mode=dark');
  const input = page.locator('.xterm-helper-textarea');
  await expect(input).toBeAttached();
  await input.focus();
  await input.pressSequentially('echo steady');
  await expect.poll(() => page.evaluate(() => (window as unknown as { vendorInput: string }).vendorInput)).toContain('echo steady');
  // Programs can enable cursor blink after construction. Exercise DECSET 12 and
  // blinking block/underline/bar requests through the real shell adapter.
  for (const style of [1, 3, 5]) {
    await page.evaluate(style => (window as unknown as { vendorWrite(data: string): void }).vendorWrite(`\x1b[?12h\x1b[${style} q`), style);
    await expect.poll(() => page.evaluate(() => document.getAnimations().length)).toBe(0);
    await expect(page.locator('.xterm-cursor')).toBeVisible();
  }
  await page.locator('#vendor-blur').click();
  expect(await page.evaluate(() => document.getAnimations().length)).toBe(0);

  await page.goto('/e2e/fixtures/built-status.html?libraries=mermaid&mode=dark');
  await expect(page.locator('.thread-graph-mermaid')).toHaveAttribute('data-state', 'ready');
  const edge = page.locator('.thread-graph-mermaid-canvas .edge-animation-fast');
  await expect(page.locator('.thread-graph-mermaid-canvas > svg')).toBeVisible();
  await expect(edge).toBeAttached();
  await expect(edge).toHaveCSS('animation-name', 'none');
  await expect(edge).toHaveCSS('stroke-dashoffset', '0px');
  const svg = await page.locator('.thread-graph-mermaid-canvas > svg').evaluate(el => el.outerHTML);
  const expanded = await page.context().newPage();
  try {
    await expanded.goto(`data:image/svg+xml;charset=utf-8,${encodeURIComponent(svg)}`);
    await expect(expanded.locator('.edge-animation-fast')).toHaveCSS('animation-name', 'none');
    expect(await expanded.evaluate(() => document.getAnimations().length)).toBe(0);
  } finally { await expanded.close(); }

  await page.goto('/e2e/fixtures/built-status.html?libraries=mermaid-custom&mode=dark');
  await expect(page.locator('.thread-graph-mermaid')).toHaveAttribute('data-state', 'ready');
  await expect(page.locator('.thread-graph-mermaid-canvas .moving').first()).toHaveCSS('animation-name', 'none');
  expect(await page.evaluate(() => document.getAnimations().length)).toBe(0);

});
