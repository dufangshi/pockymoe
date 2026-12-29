import { randomUUID } from 'node:crypto';
import { mkdir } from 'node:fs/promises';
import path from 'node:path';
import { expect, test, type APIRequestContext, type Page } from '@playwright/test';

// The fake Codex reviews approvals itself with gpt-5.4 only (`bootstrap_runtimes`).
const api = `http://127.0.0.1:${process.env.E2E_API_PORT ?? 8787}`;
const REVIEWING = 'gpt-5.4';
const PLAIN = 'ios-e2e-stream';

async function json(response: Awaited<ReturnType<APIRequestContext['get']>>) {
  expect(response.ok(), `${response.url()} ${response.status()}`).toBeTruthy();
  return response.json();
}

async function startThread(request: APIRequestContext, approvalMode?: string) {
  const absPath = path.resolve(process.env.E2E_WORKSPACE_ROOT ?? '.local/e2e-playwright', `auto-approval-${randomUUID()}`);
  await mkdir(absPath, { recursive: true });
  const workspace = await json(await request.post(`${api}/api/workspaces`, { data: { absPath, label: 'Automatic approval' } }));
  const started = await json(await request.post(`${api}/api/threads/start`, {
    data: { workspaceId: workspace.id, title: 'Automatic approval', provider: 'codex', model: REVIEWING, ...(approvalMode ? { approvalMode } : {}) },
  }));
  return { workspace, thread: started.thread ?? started };
}

test.beforeEach(async ({ page }) => {
  // The first-visit invitation covers the composer on a phone.
  const invitation = page.locator('.pm-tour-welcome');
  await page.addLocatorHandler(invitation, () => invitation.getByRole('button', { name: 'Later' }).click());
});

const permission = async (request: APIRequestContext, id: string) => {
  const { thread } = await json(await request.get(`${api}/api/threads/${id}`));
  return [thread.approvalMode, thread.sandboxMode];
};
const options = (page: Page) => page.getByRole('menuitemradio');

async function openPermissionMenu(page: Page) {
  const composer = page.getByTestId('chat-composer');
  await composer.getByRole('textbox').click();
  await composer.getByRole('button', { name: /^Permissions: / }).click();
}

test('offers automatic approval only with a model that reviews, and asks first when that ends', async ({ page, request, isMobile }) => {
  const { workspace, thread } = await startThread(request);
  expect(await permission(request, thread.id)).toEqual(['yolo', 'danger-full-access']);
  await page.goto(`/threads/${thread.id}`);
  await openPermissionMenu(page);
  await expect(options(page)).toHaveText([/^Full access/, /^Auto-approve/, /^Ask first/]);
  await expect(page.getByRole('menuitemradio', { name: /^Full access/ })).toBeChecked();
  await page.getByRole('menuitemradio', { name: /^Auto-approve/ }).click();
  await expect.poll(() => permission(request, thread.id)).toEqual(['auto', 'workspace-write']);
  const modes = page.getByRole('group', { name: 'Current mode' });
  await expect(modes).toContainText('Auto-approve');

  if (isMobile) {
    await page.locator('.composer-model-name').click();
    await expect(page.getByRole('radio', { name: /^Auto-approve/ }).or(page.getByRole('menuitemradio', { name: /^Auto-approve/ }))).toBeChecked();
    await page.keyboard.press('Escape');
  }

  // The next model cannot review: never wider, and the page says so.
  await json(await request.patch(`${api}/api/threads/${thread.id}/settings`, { data: { model: PLAIN } }));
  await expect(modes).toContainText('Ask first');
  await expect(page.getByText('cannot approve automatically, so it asks you first')).toBeVisible();
  expect(await permission(request, thread.id)).toEqual(['guarded', 'workspace-write']);
  await openPermissionMenu(page);
  await expect(options(page)).toHaveText([/^Full access/, /^Ask first/]);

  await page.goto(`/threads/new?workspaceId=${workspace.id}`);
  const create = page.getByRole('dialog', { name: 'New thread' });
  await create.getByRole('button', { name: 'Permissions: Full access' }).click();
  await expect(page.getByRole('menuitemradio', { name: /^Full access/ })).toBeChecked();
  await expect(page.getByRole('menuitemradio', { name: /^Auto-approve/ })).toHaveCount(0);
  await page.keyboard.press('Escape');
  await create.getByRole('button', { name: /E2E Stream/ }).click();
  await page.getByRole('menuitemradio', { name: /5\.4/ }).click();
  await page.keyboard.press('Escape');
  await create.getByRole('button', { name: 'Permissions: Full access' }).click();
  await expect(page.getByRole('menuitemradio', { name: /^Auto-approve/ })).toBeVisible();
});

test('shows what the reviewer approved, stopped or left open, and allows a stopped command once', async ({ page, request }) => {
  const { thread } = await startThread(request, 'auto');
  const event = async (type: string, text?: string) => json(await request.post(`${api}/api/e2e/events`, { data: { type, threadId: thread.id, ...(text ? { text } : {}) } }));
  await page.goto(`/threads/${thread.id}`);
  await event('start');
  for (const verdict of ['approved', 'denied', 'unchecked']) await event('review', verdict);

  await expect(page.getByRole('img', { name: 'Approved automatically' })).toHaveCount(1);
  const stopped = page.locator('.auto-review-note[data-review=denied]');
  await expect(stopped).toContainText('Stopped by automatic review: Fixture: outside the workspace.');
  await expect(page.locator('.tlog-tag', { hasText: 'Not run' })).toHaveCount(2);

  // No verdict: the owner's question, answered in the dock.
  const card = page.locator('.request-card');
  await expect(card).toContainText('make unchecked');
  await expect(card).toContainText('Automatic review gave no verdict');
  // A card that has just appeared ignores presses for a moment.
  await expect(async () => {
    await card.getByRole('button', { name: 'Allow once' }).click({ timeout: 1000 });
    await expect(card).toHaveCount(0, { timeout: 1000 });
  }).toPass();
  // The approval reaches the agent as a new message, so the finished commands fold away.
  const commands = page.getByRole('button', { name: /^3 commands/ });
  await expect(page.getByText('Run it once more, exactly as before:')).toBeVisible();
  await expect(commands).toHaveAttribute('aria-expanded', 'false');
  await commands.click();
  await expect(page.getByText('You allowed this')).toHaveCount(1);

  await stopped.getByRole('button', { name: 'Allow anyway' }).click();
  const confirm = page.getByRole('dialog', { name: 'Allow this anyway?' });
  await expect(confirm).toContainText('make denied');
  await confirm.getByRole('button', { name: 'Allow anyway' }).click();
  await expect(stopped.getByRole('button')).toHaveCount(0);
  await expect(page.getByText('You allowed this')).toHaveCount(2);
  await event('complete');
  const { turns } = await json(await request.get(`${api}/api/threads/${thread.id}`));
  const outcomes = turns.flatMap((turn: { answeredRequests?: { subject: string; outcome: string }[] }) => turn.answeredRequests ?? []);
  expect(outcomes.map((answer: { subject: string; outcome: string }) => `${answer.subject}: ${answer.outcome}`)).toEqual(['make unchecked: allowed', 'make denied: allowed']);
});
