import { execFileSync } from 'node:child_process';
import { randomUUID } from 'node:crypto';
import { mkdir } from 'node:fs/promises';
import path from 'node:path';
import { expect, test } from '@playwright/test';

test('a workspace can find visiting agents and opening a closed one keeps the full conversation', async ({ page, request }, testInfo) => {
  const port = process.env.E2E_API_PORT ?? '8787';
  const api = `http://127.0.0.1:${port}/api`;
  const db = path.resolve(process.env.E2E_DATABASE_URL ?? `.local/e2e-${port}.sqlite`);
  const workspace = async (label: string) => {
    const absPath = path.resolve(process.env.E2E_WORKSPACE_ROOT ?? '.local/e2e-playwright', randomUUID());
    await mkdir(absPath, { recursive: true });
    const response = await request.post(`${api}/workspaces`, { data: { label, absPath } });
    expect(response.ok()).toBeTruthy();
    return (await response.json()).id as string;
  };
  const source = await workspace('Source');
  const target = await workspace('Destination');
  const response = await request.post(`${api}/threads/start`, { data: {
    workspaceId: source, title: 'Release review', provider: 'codex', model: 'default',
  } });
  expect(response.ok()).toBeTruthy();
  const data = await response.json();
  const root = data.thread?.id ?? data.id;
  const config = path.join(path.dirname(db), path.parse(db).name + '.cli.json');
  // Only the isolated Playwright Supervisor receives CLI calls.
  const thread = (...args: string[]) => JSON.parse(execFileSync('./target/debug/pockymoe',
    ['--cli-config', config, '--from', root, 'thread', ...args],
    { env: { HOME: path.dirname(db), PATH: process.env.PATH }, encoding: 'utf8', timeout: 15000 }));
  thread('create', '--workspace', source, '--name', 'build', '--title', 'Build');
  const visitor = thread('create', '--workspace', target, '--name', 'audit', '--title', 'Audit');
  thread('close', 'audit');
  expect(thread('list', '--workspace', target).threads.map((t: { id: string }) => t.id)).toContain(visitor.threadId);
  expect(thread('list', '--children', '--all').total).toBe(2);
  await page.addInitScript(() => localStorage.setItem(
    'pockymoe.onboarding.v1:' + JSON.stringify([location.origin, 'local:owner']),
    JSON.stringify({ welcomeDismissed: true, completed: [], resume: {} })));
  await page.goto(`/threads?workspaceId=${target}`);
  const mobile = testInfo.project.name.startsWith('mobile');
  const openSheet = async () => {
    await page.getByRole('button', { name: /Tap for threads/i }).click({ timeout: 5000 });
    const workspaceButton = page.getByRole('button', { name: /This workspace/i });
    if (await workspaceButton.getAttribute('aria-expanded') === 'false') await workspaceButton.click();
  };
  if (mobile) await openSheet();
  const group = page.getByTestId(mobile ? 'sheet-workspace-threads' : 'workspace-threads');
  await group.getByRole('button', { name: /2 agent threads/ }).click();
  await group.locator(`a[href="/threads/${visitor.threadId}"]`).click();
  await expect(page).toHaveURL(new RegExp(`/threads/${visitor.threadId}$`));
  if (mobile) {
    await page.reload();
    await openSheet();
    await expect(group.getByRole('button', { name: /2 agent threads/ })).toBeVisible();
    await expect(group.getByRole('link', { name: /Build/ })).toBeVisible();
    return;
  }
  const tabs = page.getByRole('navigation', { name: 'Open threads' });
  const toggle = tabs.getByRole('button', { name: /^Release review: 2 agent threads/ });
  await expect(toggle).toBeVisible();
  await page.reload();
  await expect(toggle).toBeVisible();
  await toggle.click();
  const list = page.getByRole('region', { name: 'Release review agent threads' });
  await expect(list.locator(`a[href="/threads/${visitor.threadId}"]`)).toBeVisible();
  const sibling = list.getByRole('link', { name: 'Build' });
  await expect(sibling).toBeVisible();
  await sibling.click({ button: 'right' });
  const menu = page.getByRole('menu', { name: /Build/ });
  await expect(menu).toBeVisible();
  await expect(menu.getByRole('menuitem', { name: /Close.*tab/i })).toHaveCount(0);
  await expect(page).toHaveURL(new RegExp(`/threads/${visitor.threadId}$`));
  await page.keyboard.press('Escape');
  await expect(toggle).toBeFocused();

  // Removing the source must leave the foreign thread reachable on its own.
  expect((await request.delete(`${api}/workspaces/${source}`)).ok()).toBeTruthy();
  const roots = await (await request.get(`${api}/threads?workspaceId=${target}`)).json();
  expect(roots.map((t: { id: string }) => t.id)).toContain(visitor.threadId);
  const surviving = roots.find((t: { id: string }) => t.id === visitor.threadId);
  expect(surviving.parentThreadId ?? null).toBeNull();
  expect(surviving.rootThreadId ?? null).toBeNull();
  await page.goto(`/threads?workspaceId=${target}`);
  const others = page.getByTestId('other-agent-threads');
  await others.getByRole('button', { name: /Other agent threads/i }).click();
  await expect(others.locator(`a[href="/threads/${visitor.threadId}"]`)).toBeVisible();
  expect((await request.delete(`${api}/workspaces/${target}`)).ok()).toBeTruthy();
  const remaining = await (await request.get(`${api}/threads?includeAgentThreads=true`)).json();
  expect(remaining.map((t: { id: string }) => t.id)).not.toContain(visitor.threadId);
});
