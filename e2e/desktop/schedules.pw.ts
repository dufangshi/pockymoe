import { expect, test, type Page } from '@playwright/test';
import { mkdirSync } from 'node:fs';
import type { DeviceAutomationDto } from '@pockymoe/shared';
import { seed } from './fixtures';

const SHOTS_DIR = '.scratch/shots/review';
const CAPTURE = process.env.SCHEDULES_SCREENSHOTS === '1';

const go = (page: Page, path: string) =>
  page.evaluate(target => {
    history.pushState({}, '', target);
    dispatchEvent(new PopStateEvent('popstate'));
  }, path);

function isoOffset(minutes: number): string {
  return new Date(Date.now() + minutes * 60_000).toISOString();
}

function makeFixtures() {
  const now = new Date().toISOString();
  const baseStats = {
    triggerCount: 18, runCount: 16, executedActionCount: 15, runningActionCount: 0,
    promptTurnCount: 15, ambiguousTurnCount: 0, missingTurnCount: 0, unattributedRunCount: 0,
    usageTurnCount: 15, pricedTurnCount: 15, tokenUsage: null, priceEstimate: null,
  };

  const device0: DeviceAutomationDto[] = [
    {
      id: 'mac-daily',
      threadId: 't-0',
      state: 'enabled',
      definition: {
        name: '每日晨间代码巡检',
        trigger: { kind: 'cron', expression: '0 9 * * 1-5', timeZone: 'Asia/Shanghai' },
        action: { kind: 'prompt', text: '检查昨夜提交与待处理评论，整理 3 条优先事项。' },
      },
      nextRunAt: isoOffset(18),
      upcomingRuns: [isoOffset(18), isoOffset(1458), isoOffset(2898)],
      lastRun: {
        id: 'run-mac-1', automationId: 'mac-daily', occurrenceKey: 'k1', state: 'completed',
        scheduledAt: isoOffset(-120), observedAt: isoOffset(-120),
        missedCount: 0, pendingSteerId: null, turnId: 'turn-1', commandId: null,
        startedAt: isoOffset(-120), completedAt: isoOffset(-118),
        deliveryReceipt: null, error: null, attemptCount: 1,
      },
      error: null,
      createdAt: now,
      updatedAt: now,
      thread: { id: 't-0', workspaceId: 'w-0', workspaceLabel: 'Pockymoe', title: '自动化调度与工作区同步', closed: false },
      statistics: baseStats,
    },
    {
      id: 'mac-long',
      threadId: 't-1',
      state: 'enabled',
      definition: {
        name: 'Weekly dependency review and security audit digest',
        trigger: { kind: 'cron', expression: '0 9 * * 1,3,5', timeZone: 'America/New_York' },
        action: { kind: 'prompt', text: 'Audit direct dependency updates and summarize breaking changes.' },
      },
      nextRunAt: isoOffset(1320),
      upcomingRuns: [isoOffset(1320), isoOffset(4200)],
      lastRun: {
        id: 'run-mac-2', automationId: 'mac-long', occurrenceKey: 'k2', state: 'completed',
        scheduledAt: isoOffset(-1440), observedAt: isoOffset(-1440),
        missedCount: 0, pendingSteerId: null, turnId: 'turn-2', commandId: null,
        startedAt: isoOffset(-1440), completedAt: isoOffset(-1436),
        deliveryReceipt: null, error: null, attemptCount: 1,
      },
      error: null,
      createdAt: now,
      updatedAt: now,
      thread: {
        id: 't-1',
        workspaceId: 'w-0',
        workspaceLabel: 'remoteCodex-monorepo',
        title: 'Long running release readiness review and dependency changelog triage',
        closed: false,
      },
      statistics: baseStats,
    },
    {
      id: 'mac-failed',
      threadId: 't-2',
      state: 'enabled',
      definition: {
        name: '夜间构建回归检查',
        trigger: { kind: 'cron', expression: '@daily', timeZone: 'Asia/Shanghai' },
        action: { kind: 'prompt', text: '复核夜间 CI 失败用例并归类。' },
      },
      nextRunAt: isoOffset(360),
      upcomingRuns: [isoOffset(360), isoOffset(1800)],
      lastRun: {
        id: 'run-mac-3', automationId: 'mac-failed', occurrenceKey: 'k3', state: 'failed',
        scheduledAt: isoOffset(-300), observedAt: isoOffset(-300),
        missedCount: 0, pendingSteerId: null, turnId: null, commandId: null,
        startedAt: isoOffset(-300), completedAt: isoOffset(-299),
        deliveryReceipt: null, error: 'upstream provider timed out after 120s', attemptCount: 1,
      },
      error: null,
      createdAt: now,
      updatedAt: now,
      thread: { id: 't-2', workspaceId: 'w-0', workspaceLabel: 'Pockymoe', title: '发布门禁与回归', closed: false },
      statistics: baseStats,
    },
    {
      id: 'mac-paused',
      threadId: 't-3',
      state: 'paused',
      definition: {
        name: 'CVE advisory scan',
        trigger: { kind: 'interval', everySeconds: 86400 },
        action: { kind: 'notifyInbox', subject: 'CVE 巡检摘要', text: '检查新增高危通告。', messageKind: 'status' },
      },
      nextRunAt: null,
      upcomingRuns: [],
      lastRun: null,
      error: null,
      createdAt: now,
      updatedAt: now,
      thread: { id: 't-3', workspaceId: 'w-0', workspaceLabel: 'Security', title: '漏洞通告跟踪', closed: false },
      statistics: baseStats,
    },
  ];

  const device1: DeviceAutomationDto[] = [
    {
      id: 'win-weekly',
      threadId: 't-0',
      state: 'enabled',
      definition: {
        name: 'Windows 打包产物签名核对',
        trigger: { kind: 'cron', expression: '30 18 * * 1,4', timeZone: 'Asia/Shanghai' },
        action: { kind: 'prompt', text: '校验最新构建的安装包签名和校验和。' },
      },
      nextRunAt: isoOffset(240),
      upcomingRuns: [isoOffset(240), isoOffset(4560)],
      lastRun: {
        id: 'run-win-1', automationId: 'win-weekly', occurrenceKey: 'k4', state: 'completed',
        scheduledAt: isoOffset(-4320), observedAt: isoOffset(-4320),
        missedCount: 0, pendingSteerId: null, turnId: 'turn-4', commandId: null,
        startedAt: isoOffset(-4320), completedAt: isoOffset(-4318),
        deliveryReceipt: null, error: null, attemptCount: 1,
      },
      error: null,
      createdAt: now,
      updatedAt: now,
      thread: { id: 't-0', workspaceId: 'w-0', workspaceLabel: 'Desktop App', title: 'Windows Device Manager 发布流', closed: false },
      statistics: baseStats,
    },
    {
      id: 'win-raw',
      threadId: 't-1',
      state: 'enabled',
      definition: {
        name: '季度归档清理',
        trigger: { kind: 'cron', expression: '0 3 1 1,4,7,10 *', timeZone: 'UTC' },
        action: { kind: 'prompt', text: '清理过期构建缓存并汇报磁盘剩余空间。' },
      },
      nextRunAt: isoOffset(7200),
      upcomingRuns: [isoOffset(7200)],
      lastRun: null,
      error: null,
      createdAt: now,
      updatedAt: now,
      thread: { id: 't-1', workspaceId: 'w-0', workspaceLabel: 'Desktop App', title: '构建机维护', closed: false },
      statistics: baseStats,
    },
    {
      id: 'win-reason',
      threadId: 't-2',
      state: 'paused',
      definition: {
        name: '旧分支同步',
        trigger: { kind: 'cron', expression: '0 10 * * *', timeZone: 'Asia/Shanghai' },
        action: { kind: 'prompt', text: '同步 release 分支改动。' },
      },
      nextRunAt: null,
      upcomingRuns: [],
      lastRun: null,
      error: 'userStop',
      createdAt: now,
      updatedAt: now,
      thread: { id: 't-2', workspaceId: 'w-0', workspaceLabel: 'Desktop App', title: '发布分支维护', closed: false },
      statistics: baseStats,
    },
  ];

  // Offline device cached snapshot (no prompt text, matching cacheable()).
  const device2Cached: DeviceAutomationDto[] = [
    {
      id: 'linux-hourly',
      threadId: 't-0',
      state: 'enabled',
      definition: {
        name: '每小时指标采样',
        trigger: { kind: 'cron', expression: '@hourly', timeZone: 'UTC' },
        action: { kind: 'prompt', text: '' },
      },
      nextRunAt: isoOffset(35),
      upcomingRuns: [isoOffset(35)],
      lastRun: {
        id: 'run-lnx-1', automationId: 'linux-hourly', occurrenceKey: 'k5', state: 'completed',
        scheduledAt: isoOffset(-210), observedAt: isoOffset(-210),
        missedCount: 0, pendingSteerId: null, turnId: 'turn-5', commandId: null,
        startedAt: isoOffset(-210), completedAt: isoOffset(-209),
        deliveryReceipt: null, error: null, attemptCount: 1,
      },
      error: null,
      createdAt: now,
      updatedAt: now,
      thread: { id: 't-0', workspaceId: 'w-0', workspaceLabel: 'Infra', title: '集群监控告警', closed: false },
      statistics: baseStats,
    },
    {
      id: 'linux-daily',
      threadId: 't-1',
      state: 'enabled',
      definition: {
        name: '生产日志巡检',
        trigger: { kind: 'cron', expression: '@daily', timeZone: 'Asia/Shanghai' },
        action: { kind: 'prompt', text: '' },
      },
      nextRunAt: isoOffset(480),
      upcomingRuns: [isoOffset(480)],
      lastRun: null,
      error: null,
      createdAt: now,
      updatedAt: now,
      thread: { id: 't-1', workspaceId: 'w-0', workspaceLabel: 'Infra', title: '线上错误日志汇总', closed: false },
      statistics: baseStats,
    },
  ];

  return { device0, device1, device2Cached };
}

async function prepareSchedules(page: Page, pack = 'classic', dark = false, host = true) {
  const { device0, device1, device2Cached } = makeFixtures();
  let pins = [
    { deviceId: 'device-0', automationId: 'mac-daily' },
    { deviceId: 'device-1', automationId: 'win-weekly' },
  ];
  const byDevice: Record<string, DeviceAutomationDto[]> = {
    'device-0': device0,
    'device-1': device1,
  };
  const cachedAt = isoOffset(-180);

  await page.addInitScript(({ cached, at }) => {
    localStorage.setItem('remote-codex-relay-mode', 'true');
    localStorage.setItem(
      `pockymoe.onboarding.v1:${JSON.stringify([location.origin, 'relay:devices-test'])}`,
      JSON.stringify({ welcomeDismissed: true, completed: [], resume: {} }),
    );
    localStorage.setItem(
      'pockymoe.schedules.lastSeen.v1',
      JSON.stringify({ 'devices-test': { 'device-2': { at, automations: cached } } }),
    );
  }, { cached: device2Cached, at: cachedAt });

  await seed(page, pack, dark, false, false, host);

  await page.route('**/relay/account/preferences', async route => {
    if (route.request().method() === 'PATCH') {
      pins = route.request().postDataJSON().pinnedSchedules ?? pins;
    }
    await route.fulfill({ json: { pinnedSchedules: pins } });
  });

  await page.route('**/relay/devices/*/api/automations', async route => {
    const deviceId = new URL(route.request().url()).pathname.split('/')[3]!;
    await route.fulfill({ json: { automations: byDevice[deviceId] ?? [] } });
  });

  await page.route('**/relay/devices/*/api/automations/*', async route => {
    const url = new URL(route.request().url());
    const deviceId = url.pathname.split('/')[3]!;
    const op = url.pathname.split('/').pop()!;
    const body = (route.request().postDataJSON() ?? {}) as { ids?: string[] };
    const ids = body.ids ?? [];
    if (op === 'cancel') {
      const existing = new Set((byDevice[deviceId] ?? []).map(a => a.id));
      byDevice[deviceId] = (byDevice[deviceId] ?? []).filter(a => !ids.includes(a.id));
      await route.fulfill({ json: { results: ids.map(id => ({ id, status: existing.has(id) ? 'cancelled' : 'notFound' })) } });
      return;
    }
    if (op === 'pause') {
      byDevice[deviceId] = (byDevice[deviceId] ?? []).map(a =>
        ids.includes(a.id) ? { ...a, state: 'paused', nextRunAt: null } : a,
      );
      await route.fulfill({ json: { results: ids.map(id => ({ id, status: 'paused' })) } });
      return;
    }
    if (op === 'resume') {
      const results = ids.map(id => {
        const row = (byDevice[deviceId] ?? []).find(a => a.id === id);
        if (!row) return { id, status: 'notFound' };
        if (!row.thread) return { id, status: 'refused', errorCode: 'threadDeleted', error: 'thread not found' };
        if (row.thread.closed) return { id, status: 'refused', errorCode: 'threadClosed', error: 'targetUnavailable: thread is closed' };
        row.state = 'enabled';
        row.nextRunAt = isoOffset(60);
        return { id, status: 'resumed' };
      });
      await route.fulfill({ json: { results } });
      return;
    }
    await route.fulfill({ status: 404, json: { message: 'Not Found' } });
  });

  await page.route('**/relay/devices/*/api/threads/*/automations/**', async route => {
    const url = new URL(route.request().url());
    const deviceId = url.pathname.split('/')[3]!;
    if (url.pathname.endsWith('/runs')) {
      const id = url.pathname.split('/automations/')[1]!.split('/')[0]!;
      const item = (byDevice[deviceId] ?? []).find(a => a.id === id);
      await route.fulfill({ json: { runs: item?.lastRun ? [item.lastRun] : [] } });
      return;
    }
    if (url.pathname.endsWith('/preview')) {
      await route.fulfill({
        json: {
          nextRuns: [
            isoOffset(60),
            isoOffset(1500),
            isoOffset(2940),
            isoOffset(4380),
            isoOffset(5820),
          ],
        },
      });
      return;
    }
    if (url.pathname.endsWith('/pause') || url.pathname.endsWith('/resume')) {
      const id = url.pathname.split('/automations/')[1]!.split('/')[0]!;
      const nextState = url.pathname.endsWith('/pause') ? 'paused' : 'enabled';
      byDevice[deviceId] = (byDevice[deviceId] ?? []).map(a =>
        a.id === id ? { ...a, state: nextState, nextRunAt: nextState === 'paused' ? null : isoOffset(60) } : a,
      );
      await route.fulfill({ json: byDevice[deviceId]!.find(a => a.id === id) });
      return;
    }
    await route.fulfill({ json: {} });
  });

  if (host) {
    await page.getByRole('button', { name: '定时任务', exact: true }).click();
  } else {
    await go(page, '/schedules');
  }
  await expect(page.getByTestId('schedules-page')).toBeVisible();
  await expect(page.getByTestId('schedules-pinned')).toBeVisible();
  await expect(page.locator('[data-device="device-0"]')).toContainText('Weekly dependency review');
  await expect(page.locator('[data-device="device-1"]')).toContainText('季度归档清理');
  await expect(page.locator('[data-device="device-2"]')).toContainText('生产日志巡检');
  await expect(page.getByRole('button', { name: '新建定时任务', exact: true })).toBeEnabled();
  if (CAPTURE) await page.waitForTimeout(250);
}

async function assertRowLine2SingleLineAndNoOverflow(page: Page) {
  const metrics = await page.evaluate(() => {
    const rows = [...document.querySelectorAll<HTMLElement>('.schedule-row')];
    const rowChecks = rows.map(row => {
      const sub = row.querySelector<HTMLElement>('.schedule-row-sub')!;
      const trigger = row.querySelector<HTMLElement>('.schedule-row-trigger');
      const next = row.querySelector<HTMLElement>('.schedule-cell-next');
      const subRect = sub.getBoundingClientRect();
      const nextRect = next?.getBoundingClientRect();
      const sameHorizontalBand = Boolean(nextRect && subRect.top < nextRect.bottom - 1 && nextRect.top < subRect.bottom - 1);
      return {
        text: sub.textContent?.trim() ?? '',
        height: Math.round(subRect.height),
        subOverflowX: sub.scrollWidth > sub.clientWidth + 1,
        triggerClipped: trigger ? trigger.scrollWidth > trigger.clientWidth + 1 : false,
        overlapsNext: sameHorizontalBand && nextRect ? subRect.right > nextRect.left + 1 : false,
      };
    });
    const wraps = [...document.querySelectorAll<HTMLElement>('.schedules-list-wrap')];
    const wrapOverflows = wraps.map(el => el.scrollWidth > el.clientWidth + 1);
    const listHeadVisible = [...document.querySelectorAll<HTMLElement>('.schedules-list-head')]
      .some(el => getComputedStyle(el).display !== 'none');
    const nameWidths = [...document.querySelectorAll<HTMLElement>('.schedule-cell-name')]
      .map(el => Math.round(el.getBoundingClientRect().width));
    const pageWidth = Math.round(document.querySelector<HTMLElement>('.schedules-page')?.getBoundingClientRect().width ?? 0);
    return { rowChecks, wrapOverflows, listHeadVisible, nameWidths, pageWidth };
  });

  expect(metrics.rowChecks.length).toBeGreaterThanOrEqual(7);
  for (const row of metrics.rowChecks) {
    // Strictly one line (line-height 1.45 * 12px ≈ 17.4px; allow small font metrics headroom up to 24px).
    expect(row.height, `line 2 wrapped: ${row.text}`).toBeLessThanOrEqual(24);
    expect(row.subOverflowX, `line 2 overflowed horizontally: ${row.text}`).toBe(false);
    expect(row.triggerClipped, `rule · zone clipped: ${row.text}`).toBe(false);
    expect(row.overlapsNext, `line 2 overlapped Next column: ${row.text}`).toBe(false);
  }
  expect(metrics.wrapOverflows.every(v => !v)).toBe(true);
  if (metrics.listHeadVisible) {
    // In 4-column table mode, Name column must never collapse.
    for (const width of metrics.nameWidths) {
      expect(width).toBeGreaterThanOrEqual(240);
    }
  }
  return metrics;
}

test('renders Relay DesktopSchedulesPage inside WorkspacesFrame with pinned rows, offline cache, single-line meta, and container fallback', async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 1000 });
  await prepareSchedules(page, 'classic', true, true);

  // Mounted inside WorkspacesFrame (desktop rail + sidebar present).
  await expect(page.locator('.matter-rail').and(page.locator(':visible')).first()).toBeVisible();
  await expect(page.locator('.desktop-workspaces-content[data-page="schedules"]')).toBeVisible();

  // Pinned section holds rows from both online devices, showing each device name on the row.
  const pinned = page.getByTestId('schedules-pinned');
  await expect(pinned).toContainText('每日晨间代码巡检');
  await expect(pinned).toContainText('MacBook Pro');
  await expect(pinned).toContainText('Windows 打包产物签名核对');
  await expect(pinned).toContainText('Windows Studio');

  // Offline device renders heading, DeviceStateMark, cached timestamp note, and greyed stale rows with disabled switches.
  const offlineGroup = page.locator('[data-device="device-2"]');
  await expect(offlineGroup).toContainText('Linux Server');
  await expect(offlineGroup).toContainText('离线');
  await expect(offlineGroup).toContainText('看到的记录');
  const staleRows = offlineGroup.locator('.schedule-row[data-stale]');
  await expect(staleRows).toHaveCount(2);
  await expect(staleRows.first().getByRole('switch')).toBeDisabled();

  // Daily midnight cron always shows its time ("每天 00:00"); 24h interval shows "每 24 小时", never bare "每天".
  await expect(page.locator('[data-schedule-id="mac-failed"]')).toContainText('每天 00:00');
  await expect(page.locator('[data-schedule-id="linux-daily"]')).toContainText('每天 00:00');
  await expect(page.locator('[data-schedule-id="mac-paused"]')).toContainText('每 24 小时');

  // Long thread link exposes full text in title attribute.
  const longLink = page.locator('[data-schedule-id="mac-long"] .schedule-thread-link');
  await expect(longLink).toHaveAttribute('title', /remoteCodex-monorepo · Long running release readiness/);

  // 1440x1000: 4-column table mode, line 2 strictly single line, Name never collapses.
  const wide = await assertRowLine2SingleLineAndNoOverflow(page);
  expect(wide.listHeadVisible).toBe(true);

  // Resize to 1024x768 beside the sidebar: falls back cleanly by container width with no overflow or collapsed Name.
  await page.setViewportSize({ width: 1024, height: 768 });
  await page.waitForTimeout(100);
  await assertRowLine2SingleLineAndNoOverflow(page);

  // Expand a row and verify details open, then toggle a switch.
  const longToggle = page.locator('[data-schedule-id="mac-long"] .schedule-row-toggle');
  await longToggle.click();
  await expect(longToggle).toHaveAttribute('aria-expanded', 'true');
  await expect(page.locator('[data-schedule-id="mac-long"]').getByTestId('schedule-details')).toBeVisible();
});

test('keeps New-schedule window header and actions fixed at 1280x720 for every rule kind and on phone keyboard-safe sheet', async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 720 });
  await prepareSchedules(page, 'terminal', false, true);

  await page.getByRole('button', { name: '新建定时任务', exact: true }).click();
  const dialog = page.getByRole('dialog', { name: '新建定时任务' });
  await expect(dialog).toBeVisible();

  const kinds = ['每天', '每周', '间隔', '一次', 'Cron'] as const;
  for (const kind of kinds) {
    await dialog.getByRole('button', { name: kind, exact: true }).click();
    const layout = await page.evaluate(() => {
      const dlg = document.querySelector<HTMLElement>('.schedule-create-dialog')!;
      const header = dlg.querySelector<HTMLElement>('[data-slot="dialog-header"]')!;
      const scroll = dlg.querySelector<HTMLElement>('.schedule-form-scroll')!;
      const actions = dlg.querySelector<HTMLElement>('.form-dialog-actions')!;
      const cancelBtn = actions.querySelector<HTMLElement>('[data-dialog-cancel]')!;
      const submitBtn = actions.querySelector<HTMLElement>('button[type="submit"]')!;
      const dRect = dlg.getBoundingClientRect();
      const hRect = header.getBoundingClientRect();
      const aRect = actions.getBoundingClientRect();
      const cRect = cancelBtn.getBoundingClientRect();
      const sRect = submitBtn.getBoundingClientRect();
      // Scroll body to bottom and confirm actions & header do not move.
      scroll.scrollTop = scroll.scrollHeight;
      const hAfter = header.getBoundingClientRect();
      const aAfter = actions.getBoundingClientRect();
      scroll.scrollTop = 0;
      return {
        vh: window.innerHeight,
        dlgBottom: Math.round(dRect.bottom),
        headerTop: Math.round(hRect.top),
        actionsBottom: Math.round(aRect.bottom),
        cancelBottom: Math.round(cRect.bottom),
        submitBottom: Math.round(sRect.bottom),
        headerDelta: Math.abs(hAfter.top - hRect.top),
        actionsDelta: Math.abs(aAfter.bottom - aRect.bottom),
      };
    });
    expect(layout.headerTop, `${kind}: header above viewport`).toBeGreaterThanOrEqual(0);
    expect(layout.actionsBottom, `${kind}: actions below fold`).toBeLessThanOrEqual(layout.vh);
    expect(layout.cancelBottom, `${kind}: Cancel below fold`).toBeLessThanOrEqual(layout.vh);
    expect(layout.submitBottom, `${kind}: Create below fold`).toBeLessThanOrEqual(layout.vh);
    expect(layout.actionsBottom, `${kind}: actions outside dialog`).toBeLessThanOrEqual(layout.dlgBottom + 2);
    expect(layout.headerDelta, `${kind}: header scrolled`).toBeLessThanOrEqual(1);
    expect(layout.actionsDelta, `${kind}: actions scrolled`).toBeLessThanOrEqual(1);
    if (CAPTURE) {
      if (kind !== '一次') {
        await expect(dialog.locator('.schedule-preview-list > li').first()).toBeVisible();
      }
      mkdirSync(SHOTS_DIR, { recursive: true });
      const slug = kind === '每天' ? 'daily' : kind === '每周' ? 'weekly' : kind === '间隔' ? 'interval' : kind === '一次' ? 'at' : 'cron';
      await page.screenshot({ path: `${SHOTS_DIR}/dialog-1280x720-${slug}.png` });
    }
  }

  // Cleanly close dialog before finishing.
  await dialog.getByRole('button', { name: '取消', exact: true }).click();
});

test('keeps New-schedule phone sheet header and actions fixed on 390x844 and keyboard-shrunk 390x480', async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await prepareSchedules(page, 'classic', false, false);
  await page.getByRole('button', { name: '新建定时任务', exact: true }).click();
  const phoneDialog = page.getByRole('dialog', { name: '新建定时任务' });
  await expect(phoneDialog).toBeVisible();
  await phoneDialog.getByRole('button', { name: '每周', exact: true }).click();

  const readPhoneSheet = () =>
    page.evaluate(() => {
      const dlg = document.querySelector<HTMLElement>('.schedule-create-dialog')!;
      const body = dlg.querySelector<HTMLElement>('.host-secondary-window-body')!;
      const form = dlg.querySelector<HTMLElement>('.schedule-form')!;
      const header = dlg.querySelector<HTMLElement>('[data-slot="dialog-header"]')!;
      const actions = dlg.querySelector<HTMLElement>('.form-dialog-actions')!;
      const scroll = dlg.querySelector<HTMLElement>('.schedule-form-scroll')!;
      const cancelBtn = actions.querySelector<HTMLElement>('[data-dialog-cancel]')!;
      const submitBtn = actions.querySelector<HTMLElement>('button[type="submit"]')!;
      const r = (el: HTMLElement) => {
        const b = el.getBoundingClientRect();
        return { l: Math.round(b.left), r: Math.round(b.right), w: Math.round(b.width), sw: el.scrollWidth, cw: el.clientWidth, sl: el.scrollLeft };
      };
      return {
        headerTop: Math.round(header.getBoundingClientRect().top),
        actionsBottom: Math.round(actions.getBoundingClientRect().bottom),
        scrollOverflow: scroll.scrollHeight > scroll.clientHeight,
        dlg: r(dlg),
        body: r(body),
        form: r(form),
        scroll: r(scroll),
        actions: r(actions),
        cancel: r(cancelBtn),
        submit: r(submitBtn),
      };
    });

  const checkPhoneSheet = async (visibleHeight: number) => {
    // DialogContent has duration-200; wait for sheet height transition to settle.
    await expect.poll(async () => {
      const box = await readPhoneSheet();
      return box.headerTop >= 0 && box.actionsBottom <= visibleHeight && box.scrollOverflow;
    }).toBe(true);
    const box = await readPhoneSheet();
    expect(box.cancel.l, JSON.stringify(box)).toBeGreaterThanOrEqual(box.dlg.l + 12);
    expect(box.submit.r, JSON.stringify(box)).toBeLessThanOrEqual(box.dlg.r - 12);
    expect(box.body.sl, JSON.stringify(box)).toBe(0);
    expect(box.scroll.sl, JSON.stringify(box)).toBe(0);
  };

  await checkPhoneSheet(844);
  if (CAPTURE) {
    await expect(phoneDialog.locator('.schedule-preview-list > li').first()).toBeVisible();
    mkdirSync(SHOTS_DIR, { recursive: true });
    await page.screenshot({ path: `${SHOTS_DIR}/dialog-phone-390x844-weekly.png` });
  }

  // Simulate an on-screen keyboard shrinking visualViewport height to 480px.
  await page.setViewportSize({ width: 390, height: 480 });
  await checkPhoneSheet(480);
  if (CAPTURE) {
    await page.screenshot({ path: `${SHOTS_DIR}/dialog-phone-390x480-keyboard.png` });
  }
});

test('supports orphaned deleted-thread rows, bulk cancel across two devices, and old-device 404 handling', async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 1000 });
  const { device0, device1, device2Cached } = makeFixtures();
  const now = new Date().toISOString();

  // Add an orphaned deleted-thread row and a pluginSettingsDisabled row on device-0,
  // and an orphaned row on device-1 (which we will also test with a 404 response).
  device0.push(
    {
      ...device0[0]!,
      id: 'mac-orphan',
      threadId: 't-deleted',
      state: 'paused',
      nextRunAt: null,
      upcomingRuns: [],
      error: 'targetUnavailable',
      thread: null,
      definition: {
        name: 'Content Quality reply polishing',
        trigger: { kind: 'threadEnded', sourceThreadId: 't-deleted' },
        action: { kind: 'pluginAction', pluginId: 'content-quality', action: 'polish' },
      },
    },
    {
      ...device0[0]!,
      id: 'mac-plugin-off',
      threadId: 't-0',
      state: 'paused',
      nextRunAt: null,
      upcomingRuns: [],
      error: 'pluginSettingsDisabled',
      definition: {
        name: '回复自动润色',
        trigger: { kind: 'threadEnded', sourceThreadId: 't-0' },
        action: { kind: 'pluginAction', pluginId: 'content-quality', action: 'polish' },
      },
    },
  );
  device1.push({
    ...device1[0]!,
    id: 'win-orphan',
    threadId: 't-gone-win',
    state: 'paused',
    nextRunAt: null,
    upcomingRuns: [],
    error: 'targetUnavailable',
    thread: null,
    createdAt: now,
    updatedAt: now,
    definition: {
      name: '旧任务清理',
      trigger: { kind: 'threadEnded', sourceThreadId: 't-gone-win' },
      action: { kind: 'pluginAction', pluginId: 'content-quality', action: 'polish' },
    },
  });

  const byDevice: Record<string, DeviceAutomationDto[]> = { 'device-0': device0, 'device-1': device1 };
  let failDevice1With404 = true;
  const cachedAt = isoOffset(-180);

  await page.addInitScript(({ cached, at }) => {
    localStorage.setItem('remote-codex-relay-mode', 'true');
    localStorage.setItem(
      `pockymoe.onboarding.v1:${JSON.stringify([location.origin, 'relay:devices-test'])}`,
      JSON.stringify({ welcomeDismissed: true, completed: [], resume: {} }),
    );
    localStorage.setItem(
      'pockymoe.schedules.lastSeen.v1',
      JSON.stringify({ 'devices-test': { 'device-2': { at, automations: cached } } }),
    );
  }, { cached: device2Cached, at: cachedAt });

  await seed(page, 'classic', true, false, false, true);
  await page.route('**/relay/account/preferences', async route => {
    await route.fulfill({ json: { pinnedSchedules: [] } });
  });
  await page.route('**/relay/devices/*/api/automations', async route => {
    const deviceId = new URL(route.request().url()).pathname.split('/')[3]!;
    await route.fulfill({ json: { automations: byDevice[deviceId] ?? [] } });
  });
  await page.route('**/relay/devices/*/api/automations/cancel', async route => {
    const deviceId = new URL(route.request().url()).pathname.split('/')[3]!;
    if (deviceId === 'device-1' && failDevice1With404) {
      await route.fulfill({ status: 404, json: { message: 'Not Found' } });
      return;
    }
    const { ids = [] } = (route.request().postDataJSON() ?? {}) as { ids?: string[] };
    byDevice[deviceId] = (byDevice[deviceId] ?? []).filter(a => !ids.includes(a.id));
    await route.fulfill({ json: { results: ids.map(id => ({ id, status: 'cancelled' })) } });
  });

  await page.getByRole('button', { name: '定时任务', exact: true }).click();
  await expect(page.getByTestId('schedules-page')).toBeVisible();

  // pluginSettingsDisabled shows translated Chinese text, never the raw code.
  await expect(page.locator('[data-schedule-id="mac-plugin-off"]')).toContainText('已暂停：插件设置已关闭');
  await expect(page.locator('[data-schedule-id="mac-plugin-off"]')).not.toContainText('pluginSettingsDisabled');

  // Orphan row has disabled switch and deleted-thread banner appears for both devices.
  await expect(page.locator('[data-schedule-id="mac-orphan"]').getByRole('switch')).toBeDisabled();
  await expect(page.getByTestId('schedules-orphan-banner')).toContainText('有 2 个定时任务的线程已不存在');

  // Enter selection mode, verify offline cached rows cannot be selected, and select rows across both devices.
  await page.getByTestId('schedules-select-toggle').click();
  const bulkBar = page.getByRole('toolbar', { name: '批量操作定时任务' });
  await expect(bulkBar).toBeVisible();
  await expect(page.getByRole('checkbox', { name: '选择 每小时指标采样' })).toBeDisabled();

  await page.getByRole('checkbox', { name: '选择 Content Quality reply polishing' }).check();
  await page.getByRole('checkbox', { name: '选择 旧任务清理' }).check();
  await expect(page.getByTestId('schedules-selected-count')).toContainText('已选 2 项');

  // Bulk cancel: confirmation names both devices; device-0 succeeds while old device-1 returns 404 and stays selected with ErrorMark.
  await bulkBar.getByRole('button', { name: '取消定时任务…' }).click();
  const dlg = page.getByRole('alertdialog').or(page.getByRole('dialog')).last();
  await expect(dlg).toContainText('2 台设备上的 2 个定时任务');
  await expect(dlg).toContainText('MacBook Pro：1 个');
  await expect(dlg).toContainText('Windows Studio：1 个');
  await dlg.getByRole('button', { name: '取消 2 个定时任务' }).click();

  await expect(page.locator('[data-schedule-id="mac-orphan"]')).toHaveCount(0);
  const failedWin = page.locator('[data-schedule-id="win-orphan"]');
  await expect(failedWin).toBeVisible();
  await expect(page.getByRole('checkbox', { name: '选择 旧任务清理' })).toBeChecked();
  await expect(failedWin.getByRole('button', { name: '旧任务清理：失败原因' })).toBeVisible();

  // Now simulate device-1 upgraded: retrying bulk cancel clears it cleanly.
  failDevice1With404 = false;
  await bulkBar.getByRole('button', { name: '取消定时任务…' }).click();
  const dlg2 = page.getByRole('alertdialog').or(page.getByRole('dialog')).last();
  await dlg2.getByRole('button', { name: '取消 1 个定时任务' }).click();
  await expect(failedWin).toHaveCount(0);
  await expect(page.getByTestId('schedules-bulk-bar')).toHaveCount(0);
});

if (CAPTURE) {
  test('captures Relay DesktopSchedulesPage across all 3 themes, light and dark, at 1440x1000 and 1024x768', async ({ page }) => {
    test.setTimeout(240_000);
    mkdirSync(SHOTS_DIR, { recursive: true });
    for (const pack of ['classic', 'plum-pocket', 'terminal'] as const) {
      for (const dark of [false, true]) {
        await page.setViewportSize({ width: 1440, height: 1000 });
        await prepareSchedules(page, pack, dark, true);
        await assertRowLine2SingleLineAndNoOverflow(page);
        await page.screenshot({ path: `${SHOTS_DIR}/relay-${pack}-${dark ? 'dark' : 'light'}-1440x1000.png` });

        // Also capture scrolled bottom (offline Linux Server + cached rows) in classic dark & light + terminal dark.
        if ((pack === 'classic') || (pack === 'terminal' && dark) || (pack === 'plum-pocket' && !dark)) {
          await page.locator('[data-device="device-2"]').scrollIntoViewIfNeeded();
          await page.screenshot({ path: `${SHOTS_DIR}/relay-${pack}-${dark ? 'dark' : 'light'}-1440x1000-offline.png` });
          await page.locator('[data-page="schedules"] h1').scrollIntoViewIfNeeded();
        }

        await page.setViewportSize({ width: 1024, height: 768 });
        await page.waitForTimeout(100);
        await assertRowLine2SingleLineAndNoOverflow(page);
        await page.screenshot({ path: `${SHOTS_DIR}/relay-${pack}-${dark ? 'dark' : 'light'}-1024x768.png` });
      }
    }
  });
}
