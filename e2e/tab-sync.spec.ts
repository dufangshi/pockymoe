import { randomUUID } from 'node:crypto';
import { test, expect, type Browser, type Page, type TestInfo } from '@playwright/test';
import { fixture, ok, type Account, type Device, type Fixture } from './helpers/account-key-fixture';

// No auth material enters traces, videos or automatic failure screenshots.
test.use({ trace: 'off', video: 'off', screenshot: 'off', actionTimeout: 15_000 });
test.skip(({ isMobile, browserName }) => Boolean(isMobile) || browserName !== 'chromium', 'Two desktop tab strips of one account');

type CloudTab = { key: string; title: string; subtitle: string; agent?: string };
type CloudFolder = { folder: string; name: string; tabs: CloudTab[] };
type CloudItem = CloudTab | CloudFolder;
type CloudDoc = { userId: string; revision: number; items: CloudItem[]; deleted: string[]; browsers: Record<string, CloudTab[]> };
type Thread = { key: string; title: string; href: string };

const ENDPOINT = '/relay/account/workbench/tabs';
/** Long enough for the other browser's next periodic read. */
const SYNCED = { timeout: 45_000 };

const isFolder = (item: CloudItem): item is CloudFolder => 'folder' in item;
const tabsOf = (items: CloudItem[]) => items.flatMap(item => isFolder(item) ? item.tabs : [item]);
const keysOf = (items: CloudItem[]) => tabsOf(items).map(tab => tab.key);
const foldersOf = (items: CloudItem[]) => items.filter(isFolder).map(item => ({ name: item.name, keys: item.tabs.map(tab => tab.key) }));

const strip = (page: Page) => page.getByRole('navigation', { name: 'Open threads', exact: true });
const tab = (page: Page, thread: Thread) => strip(page).locator(`a[href="${thread.href}"]`);
const folder = (page: Page) => strip(page).locator('.matter-tab-folder-button');
const folderCount = (page: Page) => folder(page).locator('.matter-tab-folder-count');
const folderRow = (page: Page, thread: Thread) => page.locator('.matter-tab-folder-menu').locator(`a[href="${thread.href}"]`);
const action = (page: Page, name: string) => page.getByRole('menuitem', { name, exact: true });

async function nameFolder(page: Page, name: string) {
  const dialog = page.getByRole('dialog', { name: /^(New|Rename) folder/i });
  await dialog.getByRole('textbox').fill(name);
  await dialog.getByRole('textbox').press('Enter');
  await expect(dialog).toHaveCount(0);
}
async function renameFolder(page: Page, name: string) {
  await folder(page).click();
  await action(page, 'Rename folder').click();
  await nameFolder(page, name);
  await expect(folder(page)).toContainText(name);
}
async function closeTab(page: Page, thread: Thread) {
  await strip(page).getByRole('button', { name: `Close ${thread.title}`, exact: true }).click();
  await expect(tab(page, thread)).toHaveCount(0);
}
/** A reload that also waits for the page to read the account's tabs again. */
async function reload(page: Page, current: Thread) {
  const read = page.waitForResponse(response => new URL(response.url()).pathname === ENDPOINT
    && response.request().method() === 'GET' && response.ok());
  await page.reload();
  await (await read).finished();
  await expect(tab(page, current)).toBeVisible();
}

async function cloud(f: Fixture, account: Account): Promise<CloudDoc> {
  const doc = ok(await f.api(ENDPOINT, 'GET', undefined, account.cookie), 'Read the account tabs') as CloudDoc;
  expect(doc.userId).toBe(account.userId);
  return doc;
}
type Write = { operationId: string; items: CloudItem[]; browserId?: string; browserTabs?: CloudTab[] };
const put = (f: Fixture, account: Account, expectedRevision: number, write: Write) =>
  f.api(ENDPOINT, 'PUT', { userId: account.userId, expectedRevision, deleted: [], ...write }, account.cookie);

/** One account signed in to two separate browsers, both showing `current`, with
    `first` and `second` in the folder Experiments and `loose` beside it. */
async function twoBrowsers(f: Fixture, username: string) {
  const owner = await f.account(username);
  const device: Device = await f.device(owner, 1);
  const detail = ok(await f.api(`${device.api}/threads/${device.thread}`, 'GET', undefined, owner.cookie), 'Seeded thread');
  const thread = (id: string, title: string): Thread => ({ key: `${device.id}:${id}`, title, href: `/devices/${device.id}/threads/${id}` });
  const start = async (title: string) => {
    const made = ok(await f.api(`${device.api}/threads/start`, 'POST', { workspaceId: detail.thread.workspaceId, model: 'fake', title }, owner.cookie), 'Start a thread');
    return thread(made.thread?.id ?? made.id, title);
  };
  const first = thread(device.thread, 'Signed thread 1');
  const second = await start('Materials'), loose = await start('Index'), current = await start('Field work');
  const all = [first, second, loose, current];

  const a = owner.page;
  for (const item of all) {
    await a.goto(f.base + item.href);
    await expect(tab(a, item)).toBeVisible();
  }
  await expect.poll(async () => keysOf((await cloud(f, owner)).items).sort(), SYNCED).toEqual(all.map(item => item.key).sort());

  // A context of its own: no storage, cookie or storage event is shared with A.
  const other = await f.login(owner);
  expect(other.browserId).not.toBe(owner.browserId);
  const b = other.page;
  await b.goto(f.base + current.href);
  for (const item of all) await expect(tab(b, item), 'Tabs are shared by default').toBeVisible(SYNCED);

  await tab(a, first).click({ button: 'right' });
  await action(a, 'New folder').click();
  await nameFolder(a, 'Experiments');
  await tab(a, second).click({ button: 'right' });
  await action(a, 'Add to folder').click();
  await a.getByRole('menuitemradio', { name: /Experiments/ }).click();
  await expect(folderCount(a)).toHaveText('2');
  await expect(folder(b), 'The other browser shows the folder').toContainText('Experiments', SYNCED);
  await expect(folderCount(b)).toHaveText('2', SYNCED);
  await expect(tab(b, first)).toHaveCount(0);
  await expect.poll(async () => foldersOf((await cloud(f, owner)).items), SYNCED)
    .toEqual([{ name: 'Experiments', keys: [first.key, second.key] }]);
  return { owner, device, other, a, b, first, second, loose, current };
}

async function withFixture(browser: Browser, info: TestInfo, run: (f: Fixture) => Promise<void>) {
  const f = await fixture(browser, info);
  try { await run(f); } finally { await f.close(); }
}

test('folders follow the account and an ungrouped one stays gone', async ({ browser }, info) => {
  test.setTimeout(300_000);
  await withFixture(browser, info, async f => {
    const { owner, device, a, b, other, first, second, loose, current } = await twoBrowsers(f, 'folder-sync');
    await renameFolder(b, 'Field notes');
    await expect(folder(a), 'Changes travel in both directions').toContainText('Field notes', SYNCED);

    // B keeps its old folder and changes it while A ungroups it.
    await other.context.setOffline(true);
    await renameFolder(b, 'Stale name');
    await closeTab(b, loose);
    await folder(a).click();
    await action(a, 'Ungroup folder').click();
    await expect(folder(a)).toHaveCount(0);
    await expect.poll(async () => foldersOf((await cloud(f, owner)).items), SYNCED).toEqual([]);
    await expect(folder(b), 'B has not heard of it yet').toContainText('Stale name');
    await other.context.setOffline(false);

    // The tab B closed offline shows that its waiting changes were sent and merged.
    await expect(tab(a, loose)).toHaveCount(0, SYNCED);
    await expect(folder(b)).toHaveCount(0, SYNCED);
    const settled = async () => {
      for (const page of [a, b]) {
        await expect(folder(page)).toHaveCount(0);
        await expect(tab(page, loose)).toHaveCount(0);
        for (const item of [first, second, current]) await expect(tab(page, item), 'Ungrouping keeps the threads open').toBeVisible();
      }
      const doc = await cloud(f, owner);
      expect(foldersOf(doc.items)).toEqual([]);
      expect(keysOf(doc.items).sort()).toEqual([first, second, current].map(item => item.key).sort());
      expect(doc.deleted, 'Closing a tab and ungrouping delete nothing').toEqual([]);
    };
    await settled();
    await reload(b, current);
    await reload(a, current);
    await settled();
    const closed = await f.api(`${device.api}/threads/${loose.key.slice(device.id.length + 1)}`, 'GET', undefined, owner.cookie);
    expect(closed.status, 'The closed conversation still exists').toBe(200);
  });
});

test('a deleted thread is not brought back by an offline browser, an old write or a restore', async ({ browser }, info) => {
  test.setTimeout(300_000);
  await withFixture(browser, info, async f => {
    const { owner, a, b, other, first, second, loose, current } = await twoBrowsers(f, 'delete-sync');
    const before = await cloud(f, owner);

    // Offline, B takes the thread out of the folder: its waiting change names it.
    await other.context.setOffline(true);
    await folder(b).click();
    await folderRow(b, first).click({ button: 'right' });
    await action(b, 'Remove from folder').click();
    await expect(tab(b, first)).toBeVisible();
    await closeTab(b, loose);

    await folder(a).click();
    await folderRow(a, first).click({ button: 'right' });
    await action(a, 'Delete thread').click();
    const confirm = a.getByRole('dialog', { name: 'Delete thread?', exact: true });
    await confirm.getByRole('button', { name: 'Delete', exact: true }).click();
    await expect(confirm).toHaveCount(0);
    await expect(folderCount(a)).toHaveText('1');
    await expect.poll(async () => (await cloud(f, owner)).deleted, SYNCED).toEqual([first.key]);
    await expect(tab(b, first), 'B has not heard of it yet').toBeVisible();
    await other.context.setOffline(false);

    await expect(tab(a, loose), 'B sent its waiting changes').toHaveCount(0, SYNCED);
    await expect(tab(b, first)).toHaveCount(0, SYNCED);
    const gone = async () => {
      for (const page of [a, b]) {
        await expect(tab(page, first)).toHaveCount(0);
        await expect(folderCount(page), 'Its neighbour stays in the folder').toHaveText('1');
        await folder(page).click();
        await expect(folderRow(page, second)).toBeVisible();
        await expect(folderRow(page, first)).toHaveCount(0);
        await page.keyboard.press('Escape');
      }
      const doc = await cloud(f, owner);
      expect(keysOf(doc.items)).not.toContain(first.key);
      expect(doc.deleted).toEqual([first.key]);
    };
    await gone();

    // A browser still at the old revision is refused and given the latest list.
    const stale = await put(f, other, before.revision, { operationId: randomUUID(), items: before.items });
    expect(stale.status).toBe(409);
    expect(stale.data.revision).toBeGreaterThan(before.revision);
    expect(keysOf(stale.data.items)).not.toContain(first.key);

    // Restoring is an ordinary write of an earlier layout, here one that still has
    // the thread, both in the shared list and in an independent browser's own.
    const { history } = ok(await f.api(`${ENDPOINT}/history`, 'GET', undefined, owner.cookie), 'Read the layout history') as
      { history: { revision: number; savedAt: string; items: CloudItem[] }[] };
    const layout = history.find(entry => keysOf(entry.items).includes(first.key))?.items ?? before.items;
    const independent = randomUUID();
    const write: Write = { operationId: randomUUID(), items: layout, browserId: independent, browserTabs: tabsOf(before.items) };
    let restored = await put(f, other, (await cloud(f, owner)).revision, write);
    // An open page may have written in between; only then is the revision read again.
    for (let retry = 0; restored.status === 409 && retry < 4; retry++) restored = await put(f, other, restored.data.revision, write);
    const doc = ok(restored, 'Restore an earlier layout') as CloudDoc;
    expect(keysOf(doc.items)).not.toContain(first.key);
    expect(keysOf(doc.items), 'The rest of the layout is restored').toContain(current.key);
    expect(doc.browsers[independent]!.map(item => item.key)).not.toContain(first.key);
    expect(doc.browsers[independent]!.map(item => item.key)).toContain(second.key);
    expect(doc.deleted).toEqual([first.key]);

    await reload(b, current);
    await reload(a, current);
    for (const page of [a, b]) await expect(tab(page, first)).toHaveCount(0);
    const last = await cloud(f, owner);
    expect(keysOf(last.items)).not.toContain(first.key);
    expect(last.deleted).toEqual([first.key]);
  });
});
