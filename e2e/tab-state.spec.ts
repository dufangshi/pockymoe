import { test, expect, type Page } from '@playwright/test';
import { mkdir } from 'node:fs/promises';
import { randomUUID } from 'node:crypto';
import { DatabaseSync } from 'node:sqlite';
import path from 'node:path';

const apiBase = `http://127.0.0.1:${process.env.E2E_API_PORT ?? 8787}`;
const shotDir = process.env.TAB_STATE_SHOT_DIR ?? '';
const themePreset = process.env.TAB_STATE_THEME ?? 'terminal';
const themeMode = process.env.TAB_STATE_MODE ?? 'dark';

function longMarkdownReport(heading: string) {
  const sections = Array.from({ length: 24 }, (_, idx) => {
    const n = idx + 1;
    return [
      `### Section ${n}: ${heading}`,
      `Detailed reading paragraph ${n} verifying that returning to this tab lands back on the exact paragraph the reader left off on, without folding the message or jumping to the bottom first.`,
      `- Checkpoint ${n}.1: anchor stays relative to the message element even when earlier turns load above.`,
      `- Checkpoint ${n}.2: manual Show more and command row choices survive tab switches and reload.`,
    ].join('\n\n');
  });
  return `## ${heading}\n\n${sections.join('\n\n')}`;
}

function seedThreadHistory(
  dbPath: string,
  threadId: string,
  turns: Array<{
    suffix: string;
    prompt: string;
    reply: string;
    command?: { id: string; text: string; detailText: string };
  }>,
) {
  const db = new DatabaseSync(dbPath);
  try {
    db.exec('PRAGMA busy_timeout = 5000;');
    db.function('search_body', { deterministic: true }, (text: unknown, _kind: unknown, _source: unknown) => (text as string | null) ?? '');
    db.function('search_fold', { deterministic: true }, (text: unknown) => ((text as string | null) ?? '').toLowerCase());
    const addTurn = db.prepare(
      "INSERT INTO thread_turns(id,thread_id,status,started_at,completed_at,ordinal) VALUES(?,?,'completed',?,?,?)",
    );
    const addItem = db.prepare(
      'INSERT INTO thread_history_items(id,thread_id,turn_id,item_id,item_json,created_at,updated_at) VALUES(?,?,?,?,?,?,?)',
    );
    const baseTime = Date.now() - (turns.length + 2) * 60_000;
    turns.forEach((entry, index) => {
      const turnId = `${threadId}-${entry.suffix}`;
      const startedAt = new Date(baseTime + index * 60_000).toISOString();
      const completedAt = new Date(baseTime + index * 60_000 + 25_000).toISOString();
      addTurn.run(turnId, threadId, startedAt, completedAt, index);
      const userItemId = `${turnId}-user`;
      addItem.run(
        userItemId,
        threadId,
        turnId,
        userItemId,
        JSON.stringify({ id: userItemId, kind: 'userMessage', text: entry.prompt, createdAt: startedAt }),
        startedAt,
        startedAt,
      );
      if (entry.command) {
        const cmdTime = new Date(baseTime + index * 60_000 + 10_000).toISOString();
        addItem.run(
          entry.command.id,
          threadId,
          turnId,
          entry.command.id,
          JSON.stringify({
            id: entry.command.id,
            kind: 'commandExecution',
            text: entry.command.text,
            detailText: entry.command.detailText,
            status: 'completed',
            createdAt: cmdTime,
          }),
          cmdTime,
          cmdTime,
        );
      }
      const agentItemId = `${turnId}-agent`;
      addItem.run(
        agentItemId,
        threadId,
        turnId,
        agentItemId,
        JSON.stringify({ id: agentItemId, kind: 'agentMessage', text: entry.reply, createdAt: completedAt }),
        completedAt,
        completedAt,
      );
    });
  } finally {
    db.close();
  }
}

async function dismissWelcome(page: Page) {
  const later = page.getByRole('button', { name: 'Later' });
  if (await later.isVisible({ timeout: 1500 }).catch(() => false)) {
    await later.click();
    await expect(later).toBeHidden();
  }
}

async function switchToThread(page: Page, isMobile: boolean, title: string, threadId: string) {
  await dismissWelcome(page);
  if (isMobile) {
    await page.locator('.matter-phone-dock .matter-phone-thread').click();
    const row = page.locator('.matter-phone-sheet a.matter-thread-row', { hasText: title }).first();
    await expect(row).toBeVisible();
    await row.click();
  } else {
    const tab = page.locator(`.matter-thread-tabs a[href$="/threads/${threadId}"]`).first();
    await expect(tab).toBeVisible();
    await tab.click();
  }
  await expect(page).toHaveURL(new RegExp(`/threads/${threadId}$`));
}

test('keeps reading anchor, Show more expansion, and opened command details across tab switches and reload', async ({
  page,
  request,
}, testInfo) => {
  const isMobile = testInfo.project.name.includes('mobile');
  if (isMobile) {
    await page.setViewportSize({ width: 390, height: 844 });
  } else {
    await page.setViewportSize({ width: 1440, height: 900 });
  }
  await page.addInitScript(
    ({ preset, mode }) => {
      localStorage.setItem('pockymoe-theme-preset', preset);
      localStorage.setItem('remote-codex-theme-mode', mode);
      localStorage.setItem(
        `pockymoe.onboarding.v1:${JSON.stringify([location.origin, 'local'])}`,
        JSON.stringify({ welcomeDismissed: true, completed: [], resume: {} }),
      );
    },
    { preset: themePreset, mode: themeMode },
  );

  const absPath = path.resolve(process.env.E2E_WORKSPACE_ROOT!, `tab-state-${randomUUID()}`);
  await mkdir(absPath, { recursive: true });
  const workspace = await (
    await request.post(`${apiBase}/api/workspaces`, { data: { absPath, label: 'Tab State Lab' } })
  ).json();

  const titleA = 'Tab A Architecture Notes';
  const titleB = 'Tab B Side Verification';
  const startedA = await (
    await request.post(`${apiBase}/api/threads/start`, {
      data: {
        workspaceId: workspace.id,
        title: titleA,
        provider: 'acp',
        agentId: 'codex',
        model: 'ios-e2e-stream',
        approvalMode: 'yolo',
      },
    })
  ).json();
  const startedB = await (
    await request.post(`${apiBase}/api/threads/start`, {
      data: {
        workspaceId: workspace.id,
        title: titleB,
        provider: 'acp',
        agentId: 'codex',
        model: 'ios-e2e-stream',
        approvalMode: 'yolo',
      },
    })
  ).json();
  const idA: string = startedA.id ?? startedA.thread.id;
  const idB: string = startedB.id ?? startedB.thread.id;
  const dbPath = path.resolve(process.env.E2E_DATABASE_URL!);

  // Seed 6 turns on Tab A so turn-1 sits on an earlier on-demand page behind "earlier turns".
  const targetTurnId = `${idA}-t1`;
  const targetMsgId = `${targetTurnId}-agent`;
  const targetCmdId = `${targetTurnId}-cmd`;
  seedThreadHistory(dbPath, idA, [
    { suffix: 't0', prompt: 'Turn 0 setup', reply: 'Initial workspace setup completed.' },
    {
      suffix: 't1',
      prompt: 'Write the complete rollout report and run runtime checks.',
      reply: longMarkdownReport('Rollout Report for Tab A'),
      command: {
        id: targetCmdId,
        text: 'cargo test -p runtime tab_state_check',
        detailText: 'running 4 tests\ntest tab_state_check::ok ... ok\ntest result: ok. 4 passed',
      },
    },
    { suffix: 't2', prompt: 'Turn 2 quick note', reply: 'Second note recorded.\n\n'.repeat(6) },
    { suffix: 't3', prompt: 'Turn 3 progress', reply: 'Third update on Tab A.\n\n'.repeat(8) },
    { suffix: 't4', prompt: 'Turn 4 verification', reply: 'Fourth update on Tab A.\n\n'.repeat(8) },
    { suffix: 't5', prompt: 'Turn 5 closing summary', reply: 'Latest bottom message on Tab A.\n\n'.repeat(6) },
  ]);

  seedThreadHistory(dbPath, idB, [
    { suffix: 'b0', prompt: 'Tab B start', reply: longMarkdownReport('Tab B Long Reply') },
    { suffix: 'b1', prompt: 'Tab B latest', reply: 'Bottom message on Tab B.' },
  ]);

  // Open Tab A, then Tab B so both threads are open tabs, then return to Tab A.
  await page.goto(`/threads/${idA}`);
  await dismissWelcome(page);
  await expect(page.locator(`[data-turn-id="${idA}-t5"]`)).toBeVisible();

  await page.goto(`/threads/${idB}`);
  await dismissWelcome(page);
  await expect(page.locator(`[data-turn-id="${idB}-b1"]`)).toBeVisible();

  await switchToThread(page, isMobile, titleA, idA);
  await expect(page.locator(`[data-turn-id="${idA}-t5"]`)).toBeVisible();

  // Load earlier turns so turn-1 (on the earlier page) enters the DOM.
  const earlierBtn = page.locator('.thread-history-earlier');
  await expect(earlierBtn).toBeVisible();
  await earlierBtn.click();

  const targetTurn = page.locator(`[data-turn-id="${targetTurnId}"]`);
  const targetMsg = page.locator(`[data-message-id="${targetMsgId}"]`);
  await expect(targetMsg).toBeVisible();

  // Unfold turn-1 work if folded, and open the command row by hand.
  const workToggle = targetTurn.locator('.thread-worked-toggle').first();
  if ((await workToggle.count()) > 0 && (await workToggle.getAttribute('aria-expanded')) === 'false') {
    await workToggle.click();
  }
  const cmdHead = targetTurn.locator(`[data-log-item-id="${targetCmdId}"] .tlog-row-head`);
  await expect(cmdHead).toBeVisible();
  await expect(cmdHead).toHaveAttribute('aria-expanded', 'false');
  await cmdHead.click();
  await expect(cmdHead).toHaveAttribute('aria-expanded', 'true');
  await expect(targetTurn.locator(`[data-log-item-id="${targetCmdId}"]`)).toContainText('test result: ok. 4 passed');
  // Wait for the command detail's Collapse animation above targetMsg to finish settling.
  await expect
    .poll(async () =>
      targetTurn.locator(`[data-log-item-id="${targetCmdId}"] .tlog-detail`).evaluate((el) => {
        const collapse = el.closest<HTMLElement>('.tlog-collapse');
        return collapse ? getComputedStyle(collapse).gridTemplateRows !== '0px' && el.getBoundingClientRect().height >= 20 : el.getBoundingClientRect().height >= 20;
      }),
    )
    .toBe(true);
  await expect
    .poll(async () =>
      targetTurn.locator(`[data-log-item-id="${targetCmdId}"]`).evaluate((el) => {
        const h1 = el.getBoundingClientRect().height;
        return new Promise<boolean>((resolve) =>
          requestAnimationFrame(() => requestAnimationFrame(() => resolve(Math.abs(el.getBoundingClientRect().height - h1) < 0.5))),
        );
      }),
    )
    .toBe(true);

  // Click "Show more" on turn-1's long message and scroll halfway down into it.
  const showMoreBtn = targetMsg.locator('.thread-graph-show-more');
  await expect(showMoreBtn).toBeVisible();
  await expect(showMoreBtn).toHaveAttribute('aria-expanded', 'false');
  await showMoreBtn.click();
  await expect(showMoreBtn).toHaveAttribute('aria-expanded', 'true');

  const scrollContainer = page.getByTestId('thread-scroll-container');
  const containerBox = (await scrollContainer.boundingBox())!;
  const msgBoxBeforeScroll = (await targetMsg.boundingBox())!;
  const desiredOffset = Math.min(420, Math.max(200, Math.round(msgBoxBeforeScroll.height * 0.35)));
  const scrollDelta = Math.round(msgBoxBeforeScroll.y - containerBox.y + desiredOffset);
  await page.mouse.move(
    containerBox.x + containerBox.width / 2,
    containerBox.y + containerBox.height / 2,
  );
  await page.mouse.wheel(0, scrollDelta);
  await expect
    .poll(async () =>
      page.evaluate(
        ({ msgId, target }) => {
          const container = document.querySelector<HTMLElement>('[data-testid="thread-scroll-container"]')!;
          const msg = document.querySelector<HTMLElement>(`[data-message-id="${msgId}"]`)!;
          const offset = Math.round(container.getBoundingClientRect().top - msg.getBoundingClientRect().top);
          return Math.abs(offset - target);
        },
        { msgId: targetMsgId, target: desiredOffset },
      ),
    )
    .toBeLessThanOrEqual(12);
  const expectedOffset = await page.evaluate(
    ({ msgId }) => {
      const container = document.querySelector<HTMLElement>('[data-testid="thread-scroll-container"]')!;
      const msg = document.querySelector<HTMLElement>(`[data-message-id="${msgId}"]`)!;
      return Math.round(container.getBoundingClientRect().top - msg.getBoundingClientRect().top);
    },
    { msgId: targetMsgId },
  );
  expect(expectedOffset).toBeGreaterThanOrEqual(150);

  // "Latest" jump affordance is visible because we are scrolled away from the bottom.
  const jumpLatestBtn = page.locator('[data-action="jump-latest"]');
  await expect(jumpLatestBtn).toBeVisible();

  // Switch to Tab B: verify it lands at the bottom and its own long message stays folded.
  await switchToThread(page, isMobile, titleB, idB);
  await expect(page.locator(`[data-turn-id="${idB}-b1"]`)).toBeVisible();
  await expect(jumpLatestBtn).toBeHidden();
  const tabBLongShowMore = page.locator(`[data-message-id="${idB}-b0-agent"] .thread-graph-show-more`);
  await expect(tabBLongShowMore).toHaveAttribute('aria-expanded', 'false');

  // Monitor every animation frame while returning to Tab A: it must NEVER jump to bottom first.
  await page.evaluate(
    ({ targetKey }) => {
      const w = window as unknown as {
        __tabReturnMonitor?: { stop: boolean; jumpedToBottom: boolean; maxDistanceFromTop: number; samples: number };
      };
      const state = { stop: false, jumpedToBottom: false, maxDistanceFromTop: 0, samples: 0 };
      w.__tabReturnMonitor = state;
      const tick = () => {
        if (state.stop) return;
        const c = document.querySelector<HTMLElement>('[data-testid="thread-scroll-container"]');
        if (c && c.dataset.readingStateKey === targetKey) {
          const distFromBottom = c.scrollHeight - c.scrollTop - c.clientHeight;
          state.samples += 1;
          state.maxDistanceFromTop = Math.max(state.maxDistanceFromTop, c.scrollTop);
          if (c.scrollHeight > c.clientHeight + 400 && distFromBottom < 80) {
            state.jumpedToBottom = true;
          }
        }
        requestAnimationFrame(tick);
      };
      requestAnimationFrame(tick);
    },
    { targetKey: `local:${idA}` },
  );

  // Switch BACK to Tab A!
  await switchToThread(page, isMobile, titleA, idA);
  await expect(targetMsg).toBeVisible();
  await expect(targetMsg.locator('.thread-graph-show-more')).toHaveAttribute('aria-expanded', 'true');
  await expect(targetTurn.locator(`[data-log-item-id="${targetCmdId}"] .tlog-row-head`)).toHaveAttribute(
    'aria-expanded',
    'true',
  );
  await expect(jumpLatestBtn).toBeVisible();

  // Verify exact reading offset inside the expanded message was restored.
  await expect
    .poll(async () =>
      page.evaluate(
        ({ msgId }) => {
          const container = document.querySelector<HTMLElement>('[data-testid="thread-scroll-container"]')!;
          const msg = document.querySelector<HTMLElement>(`[data-message-id="${msgId}"]`)!;
          return Math.round(container.getBoundingClientRect().top - msg.getBoundingClientRect().top);
        },
        { msgId: targetMsgId },
      ),
    )
    .toBeGreaterThanOrEqual(expectedOffset - 16);

  const restoredOffset = await page.evaluate(
    ({ msgId }) => {
      const container = document.querySelector<HTMLElement>('[data-testid="thread-scroll-container"]')!;
      const msg = document.querySelector<HTMLElement>(`[data-message-id="${msgId}"]`)!;
      return Math.round(container.getBoundingClientRect().top - msg.getBoundingClientRect().top);
    },
    { msgId: targetMsgId },
  );
  expect(Math.abs(restoredOffset - expectedOffset)).toBeLessThanOrEqual(16);

  const monitor = await page.evaluate(() => {
    const w = window as unknown as {
      __tabReturnMonitor?: { stop: boolean; jumpedToBottom: boolean; samples: number };
    };
    if (w.__tabReturnMonitor) w.__tabReturnMonitor.stop = true;
    return w.__tabReturnMonitor;
  });
  expect(monitor?.jumpedToBottom).toBe(false);

  if (shotDir) {
    await mkdir(shotDir, { recursive: true });
    const deviceLabel = isMobile ? 'phone-390' : 'desktop-1440';
    await page.screenshot({
      path: path.join(shotDir, `tab-a-restored-${themePreset}-${themeMode}-${deviceLabel}.png`),
    });
  }

  // Reload the page (cold detail cache, sessionStorage reading state): earlier page auto-loads
  // and restores both the Show more expansion and the reading anchor inside turn-1.
  await page.reload();
  await dismissWelcome(page);
  await expect(targetMsg).toBeVisible({ timeout: 15_000 });
  await expect(targetMsg.locator('.thread-graph-show-more')).toHaveAttribute('aria-expanded', 'true');
  await expect(jumpLatestBtn).toBeVisible();
  await expect
    .poll(async () =>
      page.evaluate(
        ({ msgId }) => {
          const container = document.querySelector<HTMLElement>('[data-testid="thread-scroll-container"]')!;
          const msg = document.querySelector<HTMLElement>(`[data-message-id="${msgId}"]`)!;
          return Math.round(container.getBoundingClientRect().top - msg.getBoundingClientRect().top);
        },
        { msgId: targetMsgId },
      ),
    )
    .toBeGreaterThanOrEqual(expectedOffset - 24);
  const reloadedOffset = await page.evaluate(
    ({ msgId }) => {
      const container = document.querySelector<HTMLElement>('[data-testid="thread-scroll-container"]')!;
      const msg = document.querySelector<HTMLElement>(`[data-message-id="${msgId}"]`)!;
      return Math.round(container.getBoundingClientRect().top - msg.getBoundingClientRect().top);
    },
    { msgId: targetMsgId },
  );
  expect(Math.abs(reloadedOffset - expectedOffset)).toBeLessThanOrEqual(24);

  // Clicking "Latest" returns to the bottom and resumes tail following on subsequent switches.
  await jumpLatestBtn.click();
  await expect(jumpLatestBtn).toBeHidden();
  await expect
    .poll(() =>
      scrollContainer.evaluate((el) => el.scrollHeight - el.scrollTop - el.clientHeight <= 80),
    )
    .toBe(true);

  await switchToThread(page, isMobile, titleB, idB);
  await switchToThread(page, isMobile, titleA, idA);
  await expect(jumpLatestBtn).toBeHidden();
  await expect
    .poll(() =>
      scrollContainer.evaluate((el) => el.scrollHeight - el.scrollTop - el.clientHeight <= 80),
    )
    .toBe(true);
});
