import { randomUUID } from 'node:crypto';
import { mkdir } from 'node:fs/promises';
import path from 'node:path';
import { expect, test, type APIRequestContext, type Page } from '@playwright/test';

async function workspace(page: Page, request: APIRequestContext) {
  const api = `http://127.0.0.1:${process.env.E2E_API_PORT ?? '8787'}/api`;
  const absPath = path.resolve(process.env.E2E_WORKSPACE_ROOT ?? '.local/e2e-playwright', randomUUID());
  await mkdir(absPath, { recursive: true });
  const created = await request.post(api + '/workspaces', { data: { absPath, label: 'Atlas' } });
  expect(created.ok()).toBeTruthy();
  const workspaceId = (await created.json()).id;
  const start = async (title: string) => {
    const result = await request.post(api + '/threads/start', { data: { workspaceId, title, provider: 'codex', model: 'default' } });
    expect(result.ok()).toBeTruthy();
    const data = await result.json();
    return (data.thread?.id ?? data.id) as string;
  };
  const first = await start('Choosing a site');
  const second = await start('Site measurements');
  await page.addInitScript(() => localStorage.setItem('pockymoe.onboarding.v1:' + JSON.stringify([location.origin, 'local:owner']),
    JSON.stringify({ welcomeDismissed: true, completed: [], resume: {} })));
  return { first, second, workspaceId };
}

test('the workspace shows a pending list and does not wait for harness capabilities', async ({ page, request, isMobile }) => {
  test.skip(isMobile, 'Persistent desktop sidebar');
  const { first, second } = await workspace(page, request);
  const list = (url: URL) => url.pathname === '/api/threads' && url.searchParams.get('includeAgentThreads') === 'true';
  let sendList!: () => void, sendCapabilities!: () => void;
  const waiting = new Promise<void>(resolve => { sendList = resolve; });
  const capabilities = new Promise<void>(resolve => { sendCapabilities = resolve; });
  await page.route(list, async route => { await waiting; await route.continue(); });
  await page.route(url => url.pathname === `/api/threads/${first}/capabilities`, async route => {
    await capabilities;
    await route.continue();
  });
  try {
    const started = page.waitForRequest(req => list(new URL(req.url())));
    const blocked = page.waitForRequest(req => new URL(req.url()).pathname === `/api/threads/${first}/capabilities`);
    await page.goto('/threads/' + first);
    await Promise.all([started, blocked]);
    const heading = page.getByRole('button', { name: /This workspace/i });
    await expect(heading).toBeVisible();
    const pending = heading.locator('.matter-section-count[data-state="loading"]');
    await expect(pending).toBeVisible();
    await expect(pending.getByRole('img')).toBeVisible();
    await expect(page.locator('.matter-workspace-list[aria-busy="true"]')).toBeVisible();
    await expect(heading).not.toHaveText(/This workspace\s*1$/i);
    sendList();
    await expect(pending).toHaveCount(0);
    await expect(heading).toHaveText(/This workspace\s*2$/i, { timeout: 4000 });
    await expect(page.getByTestId('workspace-threads').locator(`a[href="/threads/${second}"]`)).toBeVisible();
  } finally {
    sendList(); sendCapabilities();
    await page.unrouteAll({ behavior: 'wait' });
  }
});

test('a legacy child without its root stays reachable outside the workspace count', async ({ page, request, isMobile }) => {
  const { first, second } = await workspace(page, request);
  const missing = randomUUID();
  await page.route(url => url.pathname === '/api/threads' && url.searchParams.get('includeAgentThreads') === 'true', async route => {
    const response = await route.fetch();
    const rows = (await response.json()) as { id: string }[];
    await route.fulfill({ response, json: rows.map(row => row.id !== second ? row : {
      ...row, parentThreadId: missing, rootThreadId: missing, closedAt: '2026-10-10T10:00:00Z',
    }) });
  });
  await page.goto('/threads/' + first);
  if (isMobile) await page.getByRole('button', { name: /Tap for threads/i }).click();
  const heading = page.getByRole('button', { name: /This workspace/i });
  await expect(heading.locator('.matter-section-count')).toHaveText('1');
  if (await heading.getAttribute('aria-expanded') === 'false') await heading.click();
  const others = page.getByTestId('other-agent-threads');
  const toggle = others.getByRole('button', { name: /Other agent threads/i });
  await expect(toggle).toHaveAttribute('aria-expanded', 'false');
  await toggle.click();
  const link = others.getByRole('link', { name: /Site measurements/ });
  await expect(link).toHaveAttribute('href', '/threads/' + second);
  await link.click();
  await expect(page).toHaveURL(new RegExp(`/threads/${second}$`));
});
