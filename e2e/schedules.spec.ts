import { test, expect } from '@playwright/test';
import { randomUUID } from 'node:crypto';
import { mkdir } from 'node:fs/promises';
import path from 'node:path';

// The browser's zone is the new rule's default zone.
test.use({ timezoneId: 'Europe/Berlin' });

test('Schedules view creates a schedule, previews its runs, expands details, toggles switch, and duplicates', async ({ page, request }) => {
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

  await page.getByRole('button', { name: 'New schedule' }).first().click();
  const dialog = page.getByRole('dialog', { name: 'New schedule' });
  await expect(dialog).toBeVisible();

  // Default trigger is Daily 09:00 in the browser's zone; local mode hides Device.
  await expect(dialog.getByRole('combobox', { name: 'Device' })).toHaveCount(0);
  await expect(dialog.getByRole('button', { name: 'Daily', pressed: true })).toBeVisible();
  await expect(dialog.getByLabel('Time', { exact: true })).toHaveValue('09:00');
  await expect(dialog.getByRole('combobox', { name: 'Time zone' })).toContainText('Europe/Berlin');

  // Choose the target thread (labelled "workspace · title") and fill the prompt.
  await dialog.getByRole('combobox', { name: 'Thread' }).click();
  await page.getByRole('option', { name: title }).click();
  await dialog.getByLabel('Prompt').fill('Check the open GitHub issues.');

  const nextRuns = dialog.getByTestId('schedule-next-runs');
  await expect(dialog.getByTestId('schedule-summary-sentence')).toContainText('Every day at 09:00');
  await expect(nextRuns.locator('li')).toHaveCount(5);

  // Switch to Cron, verify invalid expression feedback, then set */30 * * * *.
  await dialog.getByRole('button', { name: 'Cron' }).click();
  await dialog.getByLabel('Cron expression').fill('*/30 * * *');
  await expect(nextRuns).toContainText('expected 5 fields');
  await expect(dialog.getByRole('button', { name: 'Create' })).toBeDisabled();
  await dialog.getByLabel('Cron expression').fill('*/30 * * * *');
  await expect(nextRuns.locator('li')).toHaveCount(5);

  await dialog.getByLabel('Name').fill('Watch issues');
  await expect(dialog.getByLabel('Pin after creating')).toBeChecked();
  await dialog.getByRole('button', { name: 'Create' }).click();
  await expect(dialog).toBeHidden();

  const pinned = page.getByTestId('schedules-pinned');
  const row = pinned.locator('.schedule-row', { hasText: 'Watch issues' });
  await expect(row).toBeVisible();
  await expect(row).toContainText('Every 30 minutes · Europe/Berlin');
  await expect(row.getByTestId('schedule-next')).not.toContainText('No upcoming run');
  await expect(row.getByRole('link', { name: title })).toHaveAttribute('href', `/threads/${threadId}`);
  await expect(row.getByRole('button', { name: 'Unpin Watch issues' })).toHaveAttribute('aria-pressed', 'true');

  // Expand row details in place to see prompt text, Copy button, and upcoming runs.
  await row.getByRole('button', { name: 'Watch issues', exact: true }).click();
  const details = row.getByTestId('schedule-details');
  await expect(details).toBeVisible();
  await expect(details).toContainText('Check the open GitHub issues.');
  await expect(details.getByRole('button', { name: 'Copy prompt' })).toBeVisible();

  // Pause and resume via the always-visible enable switch.
  const sw = row.getByRole('switch', { name: 'Enable Watch issues' });
  await expect(sw).toHaveAttribute('aria-checked', 'true');
  await sw.click();
  await expect(sw).toHaveAttribute('aria-checked', 'false');
  await expect(row.getByTestId('schedule-next')).toContainText('Paused');
  await expect(sw).not.toHaveAttribute('aria-busy', 'true');
  await sw.click();
  await expect(sw).toHaveAttribute('aria-checked', 'true');

  // Duplicate opens the New-schedule window prefilled from the row.
  await row.getByRole('button', { name: 'More actions for Watch issues' }).click();
  await page.getByRole('menuitem', { name: 'Duplicate as new schedule' }).click();
  const dupDialog = page.getByRole('dialog', { name: 'New schedule' });
  await expect(dupDialog).toBeVisible();
  await expect(dupDialog.getByLabel('Name')).toHaveValue('Watch issues copy');
  await expect(dupDialog.getByLabel('Prompt')).toHaveValue('Check the open GitHub issues.');
  await expect(dupDialog.getByLabel('Cron expression')).toHaveValue('*/30 * * * *');
  await dupDialog.getByRole('button', { name: 'Cancel' }).click();
  await expect(dupDialog).toBeHidden();

  // The device holds it as a cron rule on that thread.
  const listed = await (await request.get(`${base}/api/automations`)).json();
  const saved = listed.automations.find((item: { definition: { name: string } }) => item.definition.name === 'Watch issues');
  expect(saved.definition.trigger).toEqual({ kind: 'cron', expression: '*/30 * * * *', timeZone: 'Europe/Berlin' });
  expect(saved.thread.id).toBe(threadId);
  expect(saved.upcomingRuns).toHaveLength(3);

  // The pin stays after a reload.
  await page.reload();
  await expect(page.getByTestId('schedules-pinned').locator('.schedule-row', { hasText: 'Watch issues' })).toBeVisible();

  // Create a second thread with two schedules, delete that thread, then clean up via single-row + bulk cancel.
  const tempThreadRes = await request.post(`${base}/api/threads/start`, {
    data: { workspaceId: workspace.id, provider: 'codex', model: 'ios-e2e-stream', approvalMode: 'yolo', title: 'Disposable thread' },
  });
  expect(tempThreadRes.ok()).toBeTruthy();
  const tempThreadJson = await tempThreadRes.json();
  const tempThreadId = tempThreadJson.id ?? tempThreadJson.thread.id;

  for (const name of ['Orphan one', 'Orphan two']) {
    const created = await request.post(`${base}/api/threads/${encodeURIComponent(tempThreadId)}/automations`, {
      data: {
        definition: {
          name,
          trigger: { kind: 'interval', everySeconds: 3600 },
          action: { kind: 'notifyInbox', subject: name, text: 'Ping', messageKind: 'status' },
        },
      },
    });
    expect(created.ok()).toBeTruthy();
  }
  const del = await request.delete(`${base}/api/threads/${encodeURIComponent(tempThreadId)}`);
  expect(del.ok()).toBeTruthy();

  await page.reload();
  const orphanOne = page.locator('.schedule-row', { hasText: 'Orphan one' });
  const orphanTwo = page.locator('.schedule-row', { hasText: 'Orphan two' });
  await expect(orphanOne).toBeVisible();
  await expect(orphanTwo).toBeVisible();
  await expect(orphanOne).toContainText('Thread deleted');
  await expect(orphanOne.getByRole('switch')).toBeDisabled();

  // Deleted-thread banner lists both orphans.
  await expect(page.getByTestId('schedules-orphan-banner')).toContainText("2 schedules' threads no longer exist");

  // Single-row cancel on an orphaned schedule uses POST /api/automations/cancel and removes it.
  await orphanOne.getByRole('button', { name: 'More actions for Orphan one' }).click();
  await expect(page.getByRole('menuitem', { name: 'Run now' })).toBeDisabled();
  await page.getByRole('menuitem', { name: 'Cancel schedule…' }).click();
  const singleConfirm = page.getByRole('alertdialog').or(page.getByRole('dialog')).last();
  await singleConfirm.getByRole('button', { name: 'Cancel schedule' }).click();
  await expect(orphanOne).toHaveCount(0);

  // Bulk select mode: cancel the remaining orphan and verify the live schedule stays untouched.
  await page.getByTestId('schedules-select-toggle').click();
  await expect(page.getByRole('toolbar', { name: 'Bulk schedule actions' })).toBeVisible();
  await page.getByRole('checkbox', { name: 'Select Orphan two' }).check();
  await expect(page.getByTestId('schedules-selected-count')).toContainText('1 selected');
  await page.getByRole('toolbar', { name: 'Bulk schedule actions' }).getByRole('button', { name: 'Cancel schedules…' }).click();
  const bulkConfirm = page.getByRole('alertdialog').or(page.getByRole('dialog')).last();
  await bulkConfirm.getByRole('button', { name: 'Cancel 1 schedule' }).click();
  await expect(orphanTwo).toHaveCount(0);
  await expect(page.getByTestId('schedules-orphan-banner')).toHaveCount(0);
  await expect(page.getByTestId('schedules-pinned').locator('.schedule-row', { hasText: 'Watch issues' })).toBeVisible();
});
