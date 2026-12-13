import { expect, test, type APIRequestContext } from '@playwright/test';
import { randomUUID } from 'node:crypto';
import { mkdir, mkdtemp, readFile, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { pathToFileURL } from 'node:url';

const api = `http://127.0.0.1:${process.env.E2E_API_PORT ?? 8787}/api`;
type Turn = { ordinal: number; items: { kind: string; text: string }[] };

async function start(request: APIRequestContext, absPath: string) {
  const workspace = await (await request.post(`${api}/workspaces`, { data: { absPath } })).json();
  const response = await request.post(`${api}/threads/start`, { data: {
    workspaceId: workspace.id, title: 'Thread files', provider: 'acp', agentId: 'claude', model: 'ios-e2e-stream', approvalMode: 'yolo',
  } });
  expect(response.ok()).toBeTruthy();
  const value = await response.json();
  return value.id ?? value.thread.id;
}

function seed(thread: string, turns: Turn[]) {
  const database = path.resolve(process.env.E2E_DATABASE_URL!);
  expect(database).toContain('.temp/workbench/');
  const db = new DatabaseSync(database);
  db.function('search_fold', { deterministic: true }, value => typeof value === 'string' ? value.toLowerCase() : value);
  db.function('search_body', { deterministic: true }, (text, kind, _source) => kind === 'agentMessage' ? text : null);
  const now = new Date().toISOString();
  try {
    db.exec('BEGIN');
    for (const turn of turns) {
      const turnId = randomUUID();
      db.prepare('INSERT INTO thread_turns(id,thread_id,status,started_at,completed_at,ordinal,display_prompt) VALUES (?,?,?,?,?,?,?)').run(turnId, thread, 'completed', now, now, turn.ordinal, 'Report');
      for (const item of turn.items) {
        const id = randomUUID();
        db.prepare('INSERT INTO thread_history_items(id,thread_id,turn_id,item_id,item_json,created_at,updated_at) VALUES (?,?,?,?,?,?,?)').run(randomUUID(), thread, turnId, id, JSON.stringify({ ...item, id, createdAt: now, status: 'completed' }), now, now);
      }
    }
    db.exec('COMMIT');
  } finally { db.close(); }
}

test('HTML export keeps the selected turn offline when optional styles fail', async ({ page, request, browser }, testInfo) => {
  const thread = await start(request, await mkdtemp(path.join(tmpdir(), 'thread-export-')));
  const items = [
    { kind: 'userMessage', text: 'What is the final result?' },
    { kind: 'agentMessage', text: 'Selected answer' },
  ];
  seed(thread, [
    { ordinal: 1, items: [{ kind: 'agentMessage', text: 'Unselected answer' }] },
    { ordinal: 2, items },
  ]);
  await page.goto(`/threads/${thread}`);
  await page.getByRole('button', { name: 'Thread tools', exact: true }).click();
  await page.getByRole('button', { name: 'Download transcript', exact: true }).click();
  await page.locator('.matter-actions-dialog').getByRole('combobox').click();
  await page.getByRole('option', { name: 'Custom' }).click();
  const rows = page.locator('.thread-export-dialog-turn-row');
  await expect(rows).toHaveCount(2);
  await page.getByRole('button', { name: 'Clear', exact: true }).click();
  await rows.filter({ hasText: 'Turn 2' }).getByRole('checkbox').check();
  await page.route('**/missing-export.woff2', route => route.fulfill({ status: 404 }));
  await page.route('**/missing-export.png', route => route.abort());
  await page.addStyleTag({ content: `
    @font-face { font-family: MissingExport; src: url('/missing-export.woff2'); }
    .unused-decoration { background-image: url('/missing-export.png'); }
  ` });
  const downloaded = page.waitForEvent('download', { timeout: 12000 });
  await page.getByRole('button', { name: 'Export HTML', exact: true }).click();
  const html = testInfo.outputPath('selected.html');
  await (await downloaded).saveAs(html);
  const offline = await browser.newPage({ offline: true });
  try {
    await offline.goto(pathToFileURL(html).href);
    const text = await offline.locator('body').innerText();
    expect(text).toContain('What is the final result?');
    expect(text).toContain('Selected answer');
    expect(text).not.toContain('Unselected answer');
    const styles = await offline.locator('style').first().textContent();
    expect(styles).not.toContain('missing-export.');
    expect(styles).toMatch(/url\("data:[^"]+;base64,/);
  } finally { await offline.close(); }
});

async function fixture() {
  const root = await mkdtemp(path.join(tmpdir(), 'thread-files-'));
  const workspace = path.join(root, 'course');
  const source = path.join(root, 'simulation');
  const report = path.join(root, 'paper');
  const pdf = path.join(report, 'report/main.pdf');
  for (const dir of [workspace, path.join(source, '.git'), path.join(report, '.git'), path.dirname(pdf)]) await mkdir(dir, { recursive: true });
  await writeFile(pdf, '%PDF-1.4\n%%EOF');
  return { workspace, source, report, pdf, turns: [{ ordinal: 1, items: [
    { kind: 'commandExecution', text: `cd ${source} && git status` },
    { kind: 'fileChange', text: path.join(report, 'report/main.tex') },
    { kind: 'agentMessage', text: `Final report: \`${pdf}\`` },
  ] }] };
}

test.beforeEach(async ({ page }) => {
  await page.addInitScript(() => localStorage.setItem(`pockymoe.onboarding.v1:${JSON.stringify([location.origin, 'local:owner'])}`, JSON.stringify({ welcomeDismissed: true, completed: [], resume: {} })));
});

test('Explorer discovers sibling repositories, previews and downloads the report, and gates external edits', async ({ page, request }) => {
  const replay = process.env.E2E_FILES_REPLAY;
  const sample: Awaited<ReturnType<typeof fixture>> = replay ? JSON.parse(await readFile(replay, 'utf8')) : await fixture();
  const expected = await readFile(sample.pdf);
  const thread = await start(request, sample.workspace);
  seed(thread, sample.turns);
  await page.goto(`/threads/${thread}`);
  await page.getByRole('button', { name: 'Toggle Explorer', exact: true }).first().click();
  const bar = page.locator('.thread-files');
  const switcher = bar.locator(':scope > .tf-row > .tf-name');
  await expect(switcher).toBeVisible();
  expect((await bar.boundingBox())!.height).toBeLessThanOrEqual(48);
  await switcher.click();
  await expect(bar.getByTitle(sample.source, { exact: true })).toBeVisible();
  await bar.getByTitle(sample.report, { exact: true }).click();
  await expect(switcher.getByLabel('Read only')).toBeVisible();
  await expect(page.getByRole('treeitem', { name: 'report', exact: true })).toBeVisible();
  await switcher.click();
  await bar.locator('.tf-list').getByTitle(sample.workspace, { exact: true }).first().click();
  await expect(switcher).toHaveAttribute('title', sample.workspace);
  await bar.getByTitle('Recent outputs').click();
  const result = bar.getByTitle(sample.pdf, { exact: true });
  const download = page.waitForEvent('download');
  await result.locator('..').getByTitle('Download').click();
  expect((await readFile(await (await download).path())).equals(expected)).toBe(true);
  await result.click();
  const preview = page.getByTestId('workspace-panel').locator('iframe[src^="blob:"], [data-testid="workspace-pdf-actions"] a[target="_blank"][href^="blob:"]');
  await expect(preview).toBeVisible();
  expect(await preview.evaluate(async element => {
    const blob = await (await fetch(element.getAttribute('src') ?? element.getAttribute('href')!)).blob();
    return [blob.type, blob.size];
  })).toEqual(['application/pdf', expected.length]);
  await expect(switcher).toHaveAttribute('title', sample.report);
  const root = await mkdtemp(path.join(tmpdir(), 'draft-'));
  await writeFile(path.join(root, 'draft.md'), 'original');
  await bar.getByTitle('Add folder').click();
  await bar.getByRole('textbox').fill(root);
  await bar.getByRole('textbox').press('Enter');
  await expect(switcher).toHaveAttribute('title', root);
  const url = `${api}/threads/${thread}/file-locations`;
  const archive = await request.get(`${url}/archive`, { params: { root } });
  expect((await archive.body()).subarray(0, 2).toString()).toBe('PK');
  const document = await (await request.get(`${url}/document`, { params: { root, path: 'draft.md' } })).json();
  const save = () => request.post(`${url}/save`, { params: { root }, data: {
    path: 'draft.md', content: 'revised', fileIdentity: document.fileIdentity, workspaceRevision: document.workspaceRevision,
    expectedHash: document.contentHash, operationId: randomUUID(), operationCreatedAt: Date.now(), draftRevision: 1,
  } });
  expect(await (await save()).text()).toContain('externalFolderReadOnly');
  await switcher.click();
  const row = bar.locator('.tf-list > .tf-row').filter({ has: page.locator('button.tf-name[aria-pressed="true"]') });
  await expect(row.locator('button.tf-name')).toHaveAttribute('title', root);
  await row.getByTitle('Allow editing').click();
  await page.locator('[role="dialog"], [role="alertdialog"]').getByRole('button', { name: 'Allow editing', exact: true }).click();
  await expect(switcher.getByLabel('Read only')).toHaveCount(0);
  expect((await save()).ok()).toBe(true);
  expect(await readFile(path.join(root, 'draft.md'), 'utf8')).toBe('revised');
  await switcher.click();
  await row.getByTitle('Make read only').click();
  await expect(switcher.getByLabel('Read only')).toBeVisible();
  expect(await (await save()).text()).toContain('externalFolderReadOnly');
  await switcher.click();
  await row.getByTitle('Hide folder').click();
  await expect(switcher).toHaveAttribute('title', sample.workspace);
  await switcher.click();
  await expect(bar.getByTitle(root, { exact: true })).toHaveCount(0);
});

test('native drag of a photo and file onto the prompt preserves text and inserts both attachments', async ({ page, request, browserName }) => {
  test.skip(browserName !== 'chromium', 'Native file drag source requires CDP');
  const root = await mkdtemp(path.join(tmpdir(), 'prompt-'));
  const files = [path.join(root, 'photo.png'), path.join(root, 'notes.txt')];
  await writeFile(files[0], Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+aQ1sAAAAASUVORK5CYII=', 'base64'));
  await writeFile(files[1], 'test attachment');
  await page.goto(`/threads/${await start(request, root)}`);
  const editor = page.getByRole('textbox', { name: 'Prompt', exact: true });
  await editor.fill('Keep this');
  const rect = (await editor.boundingBox())!;
  const session = await page.context().newCDPSession(page);
  for (const type of ['dragEnter', 'dragOver', 'drop'] as const) {
    await session.send('Input.dispatchDragEvent', { type, x: rect.x + rect.width / 2, y: rect.y + rect.height / 2, data: { items: [], files, dragOperationsMask: 1 } });
  }
  await expect(editor.locator('[data-segment-type="attachment"]')).toHaveCount(2);
  await expect(editor.locator('[data-segment-type="attachment"] img')).toBeVisible();
  await expect(editor).toContainText('Keep this');
});
