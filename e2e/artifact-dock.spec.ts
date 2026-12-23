import { expect, test } from '@playwright/test';
import { mkdir, writeFile } from 'node:fs/promises';
import { randomUUID } from 'node:crypto';
import path from 'node:path';

test('the file dock previews, scales and annotates an isolated document without sending the draft', async ({ page, request }) => {
  const base = `http://127.0.0.1:${process.env.E2E_API_PORT ?? 8787}/api`;
  const absPath = path.resolve(process.env.E2E_WORKSPACE_ROOT ?? '.local/e2e-playwright', randomUUID());
  await mkdir(absPath, { recursive: true });
  await writeFile(path.join(absPath, 'design.html'), '<h1>Design</h1><script>document.title="unsafe"</script>');
  const workspace = await (await request.post(`${base}/workspaces`, { data: { absPath, label: 'Design' } })).json();
  const created = await (await request.post(`${base}/threads/start`, {
    data: { workspaceId: workspace.id, title: 'Review', provider: 'acp', agentId: 'codex', model: 'ios-e2e-stream' },
  })).json();
  await page.addInitScript(() => {
    if (window !== window.top) return;
    localStorage.setItem('remote-codex.locale', 'en');
    localStorage.setItem(`pockymoe.onboarding.v1:${JSON.stringify([location.origin, 'local:owner'])}`, JSON.stringify({ welcomeDismissed: true, completed: [] }));
  });
  await page.goto(`/threads/${created.thread?.id ?? created.id}`);
  const editor = page.getByTestId('chat-composer').getByRole('textbox').first();
  await editor.fill('Keep my draft');
  await page.getByRole('button', { name: 'Toggle Explorer' }).click();
  await page.getByText('design.html', { exact: true }).first().click();
  const view = (name: string) => page.locator(`[data-dock-view="${name}"]:visible`);
  await expect(view('web')).toHaveCount(0);
  await view('preview').click();
  const frame = page.locator('.artifact-document iframe');
  await expect(frame).toHaveAttribute('sandbox', '');
  await expect(frame).toHaveAttribute('srcdoc', /<h1>Design<\/h1>/);
  await expect(frame).not.toHaveAttribute('srcdoc', /<script/);
  await view('canvas').click();
  await expect.poll(() => frame.evaluate(element => element.clientWidth)).toBe(1440);
  const canvas = page.locator('.artifact-view');
  await canvas.getByRole('button', { name: 'Phone' }).click();
  await expect.poll(() => frame.evaluate(element => element.clientWidth)).toBe(390);
  await canvas.getByRole('button', { name: 'Mark a point' }).click();
  await page.keyboard.press('ArrowRight');
  await page.keyboard.press('Enter');
  await expect(editor).toContainText('Keep my draft');
  await expect(editor).toContainText('Please adjust design.html · 390 × 844 · (199, 422) near this point');
  if (page.viewportSize()!.width >= 640) {
    await view('canvas').press('ArrowRight');
    await expect(view('git')).toBeFocused();
    await view('git').press('ArrowLeft');
    await expect(view('canvas')).toBeFocused();
    await expect(frame).toBeVisible();
  }
});
