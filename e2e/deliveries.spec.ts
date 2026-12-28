import { test, expect, type APIRequestContext, type Page } from '@playwright/test';
import { randomUUID } from 'node:crypto';
import { mkdir, writeFile, readFile } from 'node:fs/promises';
import path from 'node:path';

async function deliveryFixture(page: Page, request: APIRequestContext) {
  const api = `http://127.0.0.1:${process.env.E2E_API_PORT ?? 8787}/api`;
  const absPath = path.resolve(process.env.E2E_WORKSPACE_ROOT ?? '.local/e2e-playwright', randomUUID());
  await mkdir(absPath, { recursive: true });
  const post = async (route: string, data: object) => {
    const response = await request.post(`${api}/${route}`, { data });
    expect(response.ok(), await response.text()).toBe(true);
    return response.json();
  };
  const workspace = await post('workspaces', { absPath, label: 'Delivery QA' });
  const created = await post('threads/start', {
    workspaceId: workspace.id,
    title: 'Delivery',
    provider: 'acp',
    agentId: 'codex',
    model: 'ios-e2e-stream',
  });
  const thread = `threads/${created.thread?.id ?? created.id}`;
  const filename = path.join(absPath, 'design.html');
  await page.addInitScript(() => {
    if (window !== window.top) return;
    localStorage.setItem('remote-codex.locale', 'en');
    localStorage.setItem(
      `pockymoe.onboarding.v1:${JSON.stringify([location.origin, 'local:owner'])}`,
      JSON.stringify({ welcomeDismissed: true, completed: [] })
    );
  });
  const publish = async (version: number, show?: string) => {
    await writeFile(filename, `<h1>Version ${version}</h1><script>document.body.remove()</script>`);
    const response = await post(`${thread}/file-locations/publish`, { path: filename, snapshot: true, show });
    expect(response.delivery.snapshot).toBe(true);
    return response.delivery;
  };
  return { api, post, thread, filename, publish };
}

test('a live delivery stays with its turn after interruption and reload', async ({ page, request, isMobile }) => {
  const { post, thread, publish } = await deliveryFixture(page, request);
  await post(`${thread}/prompt`, { prompt: '[remote-codex fixture: hold until controlled]' });
  await page.goto(`/${thread}`);
  const turn = page.locator('[data-timeline-turn]');
  try {
    await expect(turn).toHaveCount(1);
    const item = await publish(1, 'card');
    expect(item.turnId).toBeTruthy();
    await expect(turn).toHaveAttribute('data-turn-id', item.turnId);
    await expect(turn.locator('.delivery-name')).toContainText('design.html');
    await expect(page.locator('.artifact-view')).toHaveCount(0);
    await publish(2);
    await expect(turn.locator('.delivery-history')).toHaveText('2 updates');
    await expect(turn.locator('.delivery-row')).toHaveCount(1);
    if (isMobile) {
      await expect(page.locator('.artifact-view')).toHaveCount(0);
      await turn.locator('.delivery-name').first().click();
    }
    await expect(page.locator('.artifact-document iframe:visible')).toHaveAttribute('srcdoc', /Version 2/);
  } finally {
    await post(`${thread}/interrupt`, {});
  }
  await expect(turn).toHaveAttribute('data-settled-turn', 'true');
  await page.getByTestId('workbench-close-files').click();
  await page.reload();
  await expect(turn.locator('.delivery-history')).toHaveText('2 updates');
  await expect(turn.locator('.delivery-row')).toHaveCount(1);
  await expect(page.locator('.artifact-view')).toHaveCount(0);
});

test('new deliveries respect the reader, refresh one file, and retain earlier snapshots', async ({
  page,
  request,
  isMobile,
}) => {
  const { api, thread, publish, filename } = await deliveryFixture(page, request);
  await publish(0);
  await page.goto(`/${thread}`);
  // One file keeps one row; publishing it again counts up on that row.
  const cards = page.locator('.delivery-row');
  const updates = page.locator('.delivery-history');
  const frame = page.locator('.artifact-document iframe:visible');
  await expect(cards).toHaveCount(1);
  await expect(frame).toHaveCount(0);
  const editor = page.getByTestId('chat-composer').getByRole('textbox').first();
  await editor.fill('unsent');
  const first = await publish(1, 'canvas');
  await expect(updates).toHaveText('2 updates');
  if (isMobile) {
    await expect(frame).toHaveCount(0);
    await expect(editor).toContainText('unsent');
    await cards.first().locator('.delivery-name').click();
  }
  await expect(frame).toHaveAttribute('srcdoc', /Version 1/);
  await expect(frame).toHaveAttribute('sandbox', '');
  await page.locator('.artifact-view').getByRole('button', { name: 'Phone', exact: true }).click();
  const next = await publish(2);
  expect(next.revision).toBeGreaterThan(first.revision);
  await expect(frame).toHaveAttribute('srcdoc', /Version 2/);
  await expect(page.locator('.artifact-view')).toContainText('390 × 844');
  await page.getByTestId('workbench-close-files').click();
  await publish(3, 'preview');
  await expect(updates).toHaveText('4 updates');
  await expect(cards).toHaveCount(1);
  await expect(frame).toHaveCount(0);
  await expect(editor).toContainText('unsent');
  await updates.click();
  const earlier = page.getByRole('group', { name: 'Earlier versions' }).getByRole('button');
  await expect(earlier).toHaveCount(3);
  await earlier.nth(1).click();
  await expect(page.locator('.delivery-pair iframe').first()).toHaveAttribute('srcdoc', /Version 1/);
  await expect(page.locator('.delivery-pair iframe').last()).toHaveAttribute('srcdoc', /Version 3/);
  await page.getByRole('button', { name: 'Restore this version' }).click();
  await page.getByRole('button', { name: 'Restore this version' }).last().click();
  await expect.poll(() => readFile(filename, 'utf8')).toContain('Version 1');
  await expect(frame).toHaveAttribute('srcdoc', /Version 1/);
  const dock = page.locator('.artifact-view');
  const action = (name: string) => dock.getByRole('button', { name, exact: true });
  await action('Mark a point').click();
  await action('Box').click();
  const mark = page.locator('.artifact-mark');
  await mark.click({ position: { x: 20, y: 20 } });
  await mark.click({ position: { x: 95, y: 66 } });
  await action('Arrow').click();
  await mark.click({ position: { x: 105, y: 70 } });
  await mark.click({ position: { x: 25, y: 35 } });
  await expect(mark.locator('svg circle')).toHaveCount(2);
  await action('Attach annotated image').click();
  await action('Add to draft').click();
  await expect(editor).toContainText('1. Box');
  await expect(editor).toContainText('2. Arrow');
  await expect(editor.locator('[data-segment-type=attachment]')).toHaveCount(1);
  if (isMobile) {
    await cards.first().getByRole('button', { name: /More actions/ }).click();
    await page.getByRole('menuitem', { name: 'Canvas' }).click();
  }
  await action('Inspect HTML').click();
  const text = dock.getByRole('textbox', { name: 'Edit text' });
  await expect(text).toHaveValue('Version 1');
  await text.fill('Review <change>');
  await expect(dock.locator('iframe')).toHaveAttribute('srcdoc', /Review &lt;change&gt;/);
  await action('Review in editor').click();
  const save = page.getByRole('button', { name: 'Save', exact: true });
  await expect(save).toBeEnabled();
  expect(await readFile(filename, 'utf8')).toContain('Version 1');
  await publish(4, 'canvas');
  await expect(updates).toHaveText('5 updates');
  await expect(save).toBeEnabled();
  await save.click();
  await expect(page.getByTestId('workspace-document-conflict')).toBeVisible();
  expect(await readFile(filename, 'utf8')).toContain('Version 4');
  await expect(frame).toHaveCount(0);
  expect((await (await request.get(`${api}/${thread}`)).json()).turns).toHaveLength(0);
});
