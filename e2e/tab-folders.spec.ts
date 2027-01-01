import { randomUUID } from 'node:crypto';
import { mkdir } from 'node:fs/promises';
import path from 'node:path';
import { expect, test, type APIRequestContext, type Page } from '@playwright/test';

async function sample(page: Page, request: APIRequestContext, count: number) {
  const endpoint = `http://127.0.0.1:${process.env.E2E_API_PORT ?? '8787'}/api`;
  const absPath = path.resolve(process.env.E2E_WORKSPACE_ROOT ?? '.local/e2e-playwright', randomUUID());
  await mkdir(absPath, { recursive: true });
  const ws = await request.post(`${endpoint}/workspaces`, { data: { absPath, label: 'Research' } });
  expect(ws.ok()).toBeTruthy();
  const workspaceId = (await ws.json()).id;
  const tabs = [];
  for (let i = 0; i < count; i++) {
    const title = ['Field work', 'Materials', 'Index'][i] ?? `Review ${i}`;
    const response = await request.post(`${endpoint}/threads/start`, {
      data: { workspaceId, title, provider: 'codex', model: 'default' },
    });
    expect(response.ok()).toBeTruthy();
    const data = await response.json();
    const id = data.thread?.id ?? data.id;
    tabs.push({ key: `local:${id}`, title, subtitle: 'Research', href: `/threads/${id}` });
  }
  await page.addInitScript(saved => {
    localStorage.setItem('pockymoe.onboarding.v1:' + JSON.stringify([location.origin, 'local:owner']),
      JSON.stringify({ welcomeDismissed: true, completed: [], resume: {} }));
    if (!localStorage.getItem('pockymoe.open-tabs.v1')) {
      localStorage.setItem('pockymoe.open-tabs.v1', JSON.stringify(saved));
    }
  }, tabs.slice(0, -1));
  await page.goto(tabs[count - 1]!.href);
  return tabs;
}

const strip = (page: Page) => page.getByRole('navigation', { name: 'Open threads', exact: true });
const tab = (page: Page, href: string) => strip(page).locator(`a[href="${href}"]`);

const folder = (page: Page) => strip(page).locator('.matter-tab-folder-button');
const menu = (page: Page) => page.locator('.matter-tab-folder-menu');
const action = (page: Page, name: RegExp) => page.getByRole('menuitem', { name });

async function nameFolder(page: Page, title: string) {
  const dialog = page.getByRole('dialog', { name: /^(New|Rename) folder/i });
  await dialog.getByRole('textbox').fill(title);
  await dialog.getByRole('textbox').press('Enter');
  await expect(dialog).toHaveCount(0);
}

test('organize and reopen conversations from tab folders', async ({ page, request, context }, testInfo) => {
  const [first, second, third] = await sample(page, request, 3);
  if (testInfo.project.name.startsWith('mobile')) {
    const showThreads = async () => {
      await page.getByRole('button', { name: /Tap for threads/i }).click();
      const open = page.getByRole('button', { name: /^Open threads/i });
      if (await open.getAttribute('aria-expanded') === 'false') await open.click();
    };
    await showThreads();
    const list = page.getByTestId('open-conversations');
    await list.getByRole('button', { name: 'Actions for Field work' }).click();
    await action(page, /New folder/i).click();
    await nameFolder(page, 'Experiments');
    await page.reload();
    await showThreads();
    const section = list.locator('.matter-sheet-folder');
    const header = section.getByRole('button', { name: /^Experiments/ });
    await expect(header).toBeVisible();
    if (await header.getAttribute('aria-expanded') === 'false') await header.click();
    await section.locator(`a[href="${first!.href}"]`).click();
    await expect(page).toHaveURL(new RegExp(first!.href + '$'));
    return;
  }
  await tab(page, first!.href).click({ button: 'right' });
  await action(page, /New folder/i).click();
  await nameFolder(page, 'Experiments');
  await expect(folder(page)).toContainText('Experiments');
  await expect(tab(page, first!.href)).toHaveCount(0);
  const other = await context.newPage();
  await other.goto(third!.href);
  await expect(folder(other)).toContainText('Experiments');
  await tab(page, second!.href).click({ button: 'right' });
  await action(page, /Add to folder/i).click();
  await page.getByRole('menuitemradio', { name: /Experiments/ }).click();
  await expect(folder(other).locator('.matter-tab-folder-count')).toHaveText('2');
  await folder(other).click();
  await action(other, /Rename folder/i).click();
  await nameFolder(other, 'Field notes');
  await expect(folder(page)).toContainText('Field notes');
  await other.close();
  await page.reload();
  await expect(folder(page)).toContainText('Field notes');
  await folder(page).click();
  const center = (element: HTMLElement) => {
    const box = element.getBoundingClientRect();
    return box.top + box.height / 2;
  };
  const offset = await folder(page).evaluate(center) - await tab(page, third!.href).evaluate(center);
  expect(Math.abs(offset)).toBeLessThanOrEqual(2);
  await menu(page).locator(`a[href="${second!.href}"]`).click();
  await expect(page).toHaveURL(new RegExp(second!.href + '$'));
  await expect(tab(page, second!.href)).toBeInViewport();
  await tab(page, third!.href).click();
  await expect(tab(page, second!.href)).toHaveCount(0);
  await folder(page).click();
  await action(page, /Ungroup folder/i).click();
  await expect(folder(page)).toHaveCount(0);
  for (const t of [first!, second!, third!]) await expect(tab(page, t.href)).toBeVisible();
});
