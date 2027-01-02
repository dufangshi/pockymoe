import { randomUUID } from 'node:crypto';
import { mkdir } from 'node:fs/promises';
import path from 'node:path';
import { expect, test, type APIRequestContext, type Locator, type Page } from '@playwright/test';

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
    tabs.push({ workspaceId, key: `local:${id}`, title, subtitle: 'Research', href: `/threads/${id}` });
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

test.describe('desktop tab actions', () => {
  test.skip(({ isMobile }) => isMobile, 'Desktop pointer and tab strip');

  test('a slow thread summary never changes the open menu layout', async ({ page, request }) => {
    const [first] = await sample(page, request, 2);
    const target = tab(page, first!.href);
    await expect(target).toBeVisible();
    const summary = (url: URL) => url.pathname === '/api' + first!.href && url.searchParams.get('view') === 'summary';
    let release!: () => void;
    const gate = new Promise<void>(resolve => { release = resolve; });
    await page.route(summary, async route => {
      await gate;
      await route.continue();
    });
    const popup = page.getByRole('menu', { name: /Field work/ });
    try {
      const started = page.waitForRequest(req => summary(new URL(req.url())), { timeout: 5000 });
      await target.click({ button: 'right' });
      await started;
      await expect(popup).toBeVisible();
      const rows = popup.getByRole('menuitem');
      const positions = () => rows.evaluateAll(items => items.map(item => [item.textContent, item.getBoundingClientRect().top]));
      const before = await positions();
      const delivered = page.waitForResponse(response => summary(new URL(response.url())), { timeout: 5000 });
      release();
      await (await delivered).finished();
      await page.evaluate(() => new Promise<void>(done => requestAnimationFrame(() => requestAnimationFrame(() => done()))));
      await expect(action(page, /Delete thread/i)).toBeEnabled();
      await expect(action(page, /Copy Codex deeplink/i)).toBeEnabled();
      await expect(action(page, /Rename thread/i)).toBeVisible();
      expect(await positions()).toEqual(before);
    } finally {
      release();
      await page.unrouteAll({ behavior: 'wait' });
    }
  });

  async function point(item: Locator, fraction = 0.5) {
    await expect(item).toBeInViewport();
    const box = (await item.boundingBox())!;
    return { x: box.x + box.width * fraction, y: box.y + box.height / 2 };
  }

  async function drag(page: Page, from: Locator, to: Locator, fraction = 0.5) {
    const start = await point(from);
    const end = await point(to, fraction);
    await page.mouse.move(start.x, start.y);
    await page.mouse.down();
    await page.mouse.move(end.x, end.y, { steps: 10 });
  }

  test('drop to create or join a folder and keep draft marks aligned', async ({ page, request }) => {
    const [first, second, third] = await sample(page, request, 4);
    const endpoint = `http://127.0.0.1:${process.env.E2E_API_PORT ?? '8787'}/api`;
    const child = await request.post(endpoint + '/threads/start', {
      data: { workspaceId: first!.workspaceId, parentThreadId: first!.key.slice(6), title: 'Child', provider: 'codex', model: 'default' },
    });
    expect(child.ok()).toBeTruthy();
    const data = await child.json();
    await page.evaluate(keys => sessionStorage.setItem('pockymoe.threadDrafts.v1',
      JSON.stringify(Object.fromEntries(keys.map(key => [key, 'draft'])))), [first!.key, 'local:' + (data.thread?.id ?? data.id)]);
    await page.reload();
    const a = tab(page, first!.href);
    const b = tab(page, second!.href);
    const look = (element: Element) => {
      const { width, height, color } = getComputedStyle(element);
      return { width, height, color };
    };
    const ordinary = await a.locator('.matter-tab-draft').evaluate(look);
    expect(ordinary).toMatchObject({ width: '12px', height: '12px' });
    const create = async () => {
      await drag(page, a, b);
      await expect(page.locator('.matter-group-drop[data-kind="create"]')).toBeVisible();
      await page.mouse.up();
    };
    await create();
    await page.getByRole('dialog', { name: /New folder/i }).getByRole('textbox').press('Escape');
    await expect(folder(page)).toHaveCount(0);
    await expect(strip(page).locator('a.matter-group-tab').first()).toHaveAttribute('href', first!.href);
    await create();
    await nameFolder(page, 'Notes');
    const count = folder(page).locator('.matter-tab-folder-count');
    await expect(count).toHaveText('2');
    await drag(page, tab(page, third!.href), folder(page));
    await expect(page.locator('.matter-group-drop[data-kind="join"]')).toBeVisible();
    await page.mouse.up();
    await expect(count).toHaveText('3');
    await page.reload();
    await expect(count).toHaveText('3');
    await folder(page).click();
    await menu(page).locator('.matter-tab-folder-agents').click();
    const marks = menu(page).locator('.matter-tab-draft');
    await expect(marks).toHaveCount(2);
    for (const mark of await marks.all()) expect(await mark.evaluate(look)).toEqual(ordinary);
  });

  test('edge drops reorder and leaving the strip for the chat still splits', async ({ page, request }) => {
    const [first, second] = await sample(page, request, 3);
    const a = tab(page, first!.href);
    const b = tab(page, second!.href);
    await drag(page, a, b, 0.96);
    await page.mouse.up();
    await expect(strip(page).locator('a.matter-group-tab').first()).toHaveAttribute('href', second!.href);
    await drag(page, b, a);
    await expect(page.locator('.matter-group-drop[data-kind="create"]')).toBeVisible();
    const main = await point(page.locator('.matter-main').first(), 0.8);
    await page.mouse.move(main.x, main.y, { steps: 8 });
    await expect(page.locator('.matter-group-drop')).toHaveCount(0);
    await expect(page.locator('.matter-split-drop-zone[data-side="right"][data-active]')).toBeVisible();
    await page.mouse.up();
    await expect(page.getByRole('button', { name: 'Close split', exact: true })).toBeVisible();
    await expect(folder(page)).toHaveCount(0);
    await expect(page.getByRole('dialog', { name: 'New folder' })).toHaveCount(0);
  });
});
