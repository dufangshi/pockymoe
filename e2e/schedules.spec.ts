import { test, expect } from '@playwright/test';
import { randomUUID } from 'node:crypto';
import { mkdir } from 'node:fs/promises';
import path from 'node:path';

// The browser's zone is the new cron rule's default zone.
test.use({ timezoneId: 'Europe/Berlin' });

test('Schedules view creates a cron automation, previews its runs and pins it', async ({ page, request }) => {
  const base = `http://127.0.0.1:${process.env.E2E_API_PORT ?? 8787}`;
  const absPath = path.resolve(process.env.E2E_WORKSPACE_ROOT!, `schedules-${randomUUID()}`);
  await mkdir(absPath, { recursive: true });
  const workspace = await (await request.post(`${base}/api/workspaces`, { data: { absPath } })).json();
  const title = `Schedules target ${randomUUID().slice(0, 8)}`;
  const started = await request.post(`${base}/api/threads/start`, {
    data: { workspaceId: workspace.id, provider: 'codex', model: 'ios-e2e-stream', approvalMode: 'yolo', title },
  });
  expect(started.ok()).toBeTruthy();
  const thread = await started.json();
  const threadId = thread.id ?? thread.thread.id;

  await page.addInitScript(() => localStorage.setItem('remote-codex.locale', 'en'));
  await page.goto('/schedules');
  await expect(page.getByRole('heading', { name: 'Schedules' }).first()).toBeVisible();

  await page.getByRole('button', { name: 'New schedule' }).click();
  const dialog = page.getByRole('dialog', { name: 'New schedule' });
  await expect(dialog).toBeVisible();
  await dialog.getByRole('combobox', { name: 'Thread' }).click();
  await page.getByRole('option', { name: title }).click();
  await dialog.getByLabel('Prompt').fill('Check the open GitHub issues.');
  // Cron is the default kind; the zone defaults to the browser's.
  await expect(dialog.getByRole('button', { name: 'Cron', pressed: true })).toBeVisible();
  await expect(dialog.getByRole('combobox', { name: 'Time zone' })).toContainText('Europe/Berlin');
  await dialog.getByLabel('Cron expression').fill('*/30 * * * *');
  await dialog.getByLabel('Name').fill('Watch issues');
  const nextRuns = dialog.getByTestId('schedule-next-runs');
  await expect(nextRuns.locator('li')).toHaveCount(5);
  // A wrong expression is explained by the device before anything is saved.
  await dialog.getByLabel('Cron expression').fill('*/30 * * *');
  await expect(nextRuns).toContainText('expected 5 fields');
  await expect(dialog.getByRole('button', { name: 'Create' })).toBeDisabled();
  await dialog.getByLabel('Cron expression').fill('*/30 * * * *');
  await expect(nextRuns.locator('li')).toHaveCount(5);
  await expect(dialog.getByLabel('Pin to the top')).toBeChecked();
  await dialog.getByRole('button', { name: 'Create' }).click();
  await expect(dialog).toBeHidden();

  const pinned = page.getByTestId('schedules-pinned');
  const row = pinned.locator('.schedule-row', { hasText: 'Watch issues' });
  await expect(row).toBeVisible();
  await expect(row).toContainText('Every 30 minutes (Europe/Berlin)');
  await expect(row.getByTestId('schedule-next')).toContainText('Next');
  await expect(row.getByTestId('schedule-next')).toContainText('then');
  await expect(row.getByRole('link', { name: title })).toHaveAttribute('href', `/threads/${threadId}`);
  await expect(row.getByRole('button', { name: 'Unpin Watch issues' })).toHaveAttribute('aria-pressed', 'true');

  // The device holds it as a cron rule on that thread.
  const listed = await (await request.get(`${base}/api/automations`)).json();
  const saved = listed.automations.find((item: { definition: { name: string } }) => item.definition.name === 'Watch issues');
  expect(saved.definition.trigger).toEqual({ kind: 'cron', expression: '*/30 * * * *', timeZone: 'Europe/Berlin' });
  expect(saved.thread.id).toBe(threadId);
  expect(saved.upcomingRuns).toHaveLength(3);

  // The pin stays after a reload.
  await page.reload();
  await expect(page.getByTestId('schedules-pinned').locator('.schedule-row', { hasText: 'Watch issues' })).toBeVisible();
});
