// The Plane plugin (#217) against the real local Supervisor (fake runtime) and
// a fake Plane REST API: connect from the plugin settings, write two rules in
// the form, let Plane change, and see inbox mail and a queued task arrive, with
// the counts in the status. E2E_PLANE_SCREENSHOTS=1 also saves the settings in
// every theme, light and dark, at a desktop and a phone width.
import { randomUUID } from 'node:crypto';
import { createServer, type Server } from 'node:http';
import { mkdir, readFile } from 'node:fs/promises';
import path from 'node:path';
import { expect, test, type APIRequestContext, type Page } from '@playwright/test';
import { selectControl } from './selectControl';

test.use({ actionTimeout: 15_000 });

const base = () => `http://127.0.0.1:${process.env.E2E_API_PORT ?? 8787}`;
const PLANE_PORT = Number(process.env.E2E_PLANE_PORT ?? 19987);
const KEY = 'plane_api_e2e_0123456789';
const PROJECT = '11111111-0000-0000-0000-00000000000a';
const SHOTS = process.env.E2E_PLANE_SCREENSHOTS === '1';
// Counters live under rule names in the device's state; each run has its own names.
const RUN = randomUUID().slice(0, 6);
const NEW_WORK = `new work ${RUN}`;
const AGENT = `agent label ${RUN}`;

type Row = Record<string, unknown>;
const plane = { items: [] as Row[], activities: {} as Record<string, Row[]>, comments: {} as Record<string, Row[]> };
const user = (id: string, name: string) => ({ id, display_name: name, email: `${name}@example.com` });
function item(id: string, seq: number, updated: string, labels: string[]) {
  return { id, sequence_id: seq, name: `Crash ${seq} when saving`, description_html: '<p>Steps: open a draft.</p>', priority: 'high',
    created_at: '2026-11-28T09:00:00Z', updated_at: updated, state: { id: 's1', name: 'Todo', group: 'unstarted' },
    labels: labels.map(name => ({ id: name, name })), assignees: [user('u2', 'grace')],
    project: { id: PROJECT, identifier: 'PROJ', name: 'Project' }, created_by: user('u1', 'ada') };
}

function servePlane(): Promise<Server> {
  const server = createServer((request, response) => {
    const url = new URL(request.url ?? '/', 'http://x');
    const send = (status: number, body: unknown) => {
      response.writeHead(status, { 'content-type': 'application/json' });
      response.end(JSON.stringify(body));
    };
    if (request.headers['x-api-key'] !== KEY) return send(401, { error: 'Invalid API key' });
    const page = (rows: Row[]) => ({ results: rows, next_cursor: '100:1:0', next_page_results: false });
    const p = url.pathname.replace('/api/v1/workspaces/acme', '');
    const newest = (rows: Row[]) => [...rows].sort((a, b) => String(b.created_at).localeCompare(String(a.created_at)));
    if (url.pathname === '/api/v1/users/me/') return send(200, user('u1', 'ada'));
    if (p === '/projects/') return send(200, page([{ id: PROJECT, identifier: 'PROJ', name: 'Project' }]));
    if (p === '/members/') return send(200, [user('u1', 'ada'), user('u2', 'grace')]);
    if (p === `/projects/${PROJECT}/work-items/`)
      return send(200, page([...plane.items].sort((a, b) => String(b.updated_at).localeCompare(String(a.updated_at)))));
    const rows = p.match(/\/work-items\/([^/]+)\/(activities|comments)\/$/);
    if (rows) return send(200, page(newest((rows[2] === 'activities' ? plane.activities : plane.comments)[rows[1]!] ?? [])));
    return send(404, { error: 'not found' });
  });
  return new Promise(done => server.listen(PLANE_PORT, '127.0.0.1', () => done(server)));
}

async function startThread(request: APIRequestContext, label: string) {
  const absPath = path.resolve(process.env.E2E_WORKSPACE_ROOT!, randomUUID());
  await mkdir(absPath, { recursive: true });
  const workspace = await (await request.post(`${base()}/api/workspaces`, { data: { absPath, label } })).json();
  const response = await request.post(`${base()}/api/threads/start`, {
    data: { workspaceId: workspace.id, provider: 'acp', agentId: 'codex', model: 'ios-e2e-stream', approvalMode: 'yolo' },
  });
  expect(response.ok()).toBeTruthy();
  return ((await response.json()) as { id: string }).id;
}

/** A local CLI call with the machine credential the Supervisor writes beside its database. */
async function cliResponse(request: APIRequestContext, input: Record<string, unknown>) {
  const database = path.resolve(process.env.E2E_DATABASE_URL ?? `.local/e2e-${process.env.E2E_API_PORT ?? 8787}.sqlite`);
  const { token } = JSON.parse(await readFile(database.replace(/\.sqlite$/, '.cli.json'), 'utf8')) as { token: string };
  return request.post(`${base()}/api/cli`, { data: input, headers: { authorization: `Bearer ${token}` } });
}

async function cli(request: APIRequestContext, input: Record<string, unknown>) {
  const response = await cliResponse(request, input);
  expect(response.ok(), await response.text()).toBeTruthy();
  return response.json();
}

async function openPlaneSettings(page: Page) {
  await page.goto('/workspaces');
  const later = page.getByRole('button', { name: 'Later', exact: true });
  await later.waitFor({ timeout: 3_000 }).catch(() => {});
  if (await later.isVisible()) await later.click();
  await page.getByRole('button', { name: 'Open Navigation' }).click();
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  await page.getByRole('tab', { name: 'Plugins', exact: true }).click();
  await page.getByRole('button', { name: 'Plane settings' }).click();
  return page.getByTestId('pluginSettingsDialog');
}

test('connect, write rules in the form, and deliver Plane changes as mail and a task', async ({ page, request }, testInfo) => {
  test.setTimeout(SHOTS ? 600_000 : 180_000);
  const server = await servePlane();
  try {
    const mail = await startThread(request, 'Plane mail');
    const work = await startThread(request, 'Plane work');
    const old = '33333333-0000-0000-0000-000000000001';
    plane.items = [item(old, 1, '2026-11-28T10:00:00Z', ['bug'])];
    // A reused test database keeps an earlier run's rules: start from none.
    const current = await (await request.get(`${base()}/api/plugins/pockymoe.plane/settings`)).json();
    expect((await request.put(`${base()}/api/plugins/pockymoe.plane/settings`, {
      data: { revision: current.revision, values: { ...current.values, connectionId: '', rules: [] } },
    })).ok()).toBeTruthy();

    const dialog = await openPlaneSettings(page);
    await expect(dialog.getByRole('radio', { name: 'Plane API (recommended)' })).toHaveAttribute('aria-checked', 'true');
    // The connection is a saved upstream connection: the key never enters the settings.
    await dialog.getByRole('button', { name: 'Add connection' }).click();
    const nested = page.getByRole('dialog', { name: 'Add connection' });
    await expect(nested.getByLabel('Model')).toHaveCount(0);
    await nested.getByLabel('Name', { exact: true }).fill(`Plane ${randomUUID().slice(0, 6)}`);
    await nested.getByLabel('Base URL').fill(`http://127.0.0.1:${PLANE_PORT}`);
    await nested.getByLabel('API key').fill(KEY);
    await nested.getByRole('button', { name: 'Test connection' }).click();
    await expect(nested.getByText(/^Connection works/)).toBeVisible();
    await nested.getByRole('button', { name: 'Save connection' }).click();
    await expect(nested).toBeHidden();
    await dialog.getByLabel('Workspace').fill('acme');
    await dialog.getByRole('button', { name: 'Load projects' }).click();
    await dialog.getByRole('checkbox', { name: 'PROJ · Project' }).check();
    await dialog.getByLabel('Poll interval (seconds)').fill('10');
    // Agents on this device may query the work-item index.
    await dialog.getByRole('checkbox', { name: 'Let agents on this device query Plane' }).check();

    // Rule 1: new items and comments to the mail thread's inbox.
    await dialog.getByRole('button', { name: 'Add', exact: true }).click();
    await dialog.getByLabel('Name', { exact: true }).fill(NEW_WORK);
    await dialog.getByRole('checkbox', { name: 'commented' }).check();
    await dialog.getByRole('button', { name: 'Done' }).click();
    await expect(dialog.getByText('Enter a thread ID or name.')).toBeVisible();
    await dialog.getByLabel('Thread', { exact: true }).fill(mail);
    await dialog.getByRole('button', { name: 'Done' }).click();
    // Rule 2: adding the agent label queues a task for the work thread.
    await dialog.getByRole('button', { name: 'Add', exact: true }).click();
    await dialog.getByLabel('Name', { exact: true }).fill(AGENT);
    await dialog.getByRole('checkbox', { name: 'created' }).uncheck();
    await dialog.getByRole('checkbox', { name: 'updated' }).check();
    await dialog.getByLabel('Only when one of these labels is added').fill('agent');
    await dialog.getByRole('radio', { name: 'Task' }).click();
    await dialog.getByLabel('Thread', { exact: true }).fill(work);
    await dialog.getByLabel('Subject').fill('Work on {identifier}: {title}');
    await dialog.getByRole('button', { name: 'Done' }).click();
    await expect(dialog.getByRole('listitem').filter({ hasText: AGENT })).toBeVisible();
    await dialog.getByRole('button', { name: 'Save', exact: true }).click();
    await expect(dialog.getByText('Saved', { exact: true })).toBeVisible();
    const saved = await (await request.get(`${base()}/api/plugins/pockymoe.plane/settings`)).json();
    expect(JSON.stringify(saved)).not.toContain(KEY);
    expect(saved.values.rules.map((r: { name: string }) => r.name)).toEqual([NEW_WORK, AGENT]);
    expect(saved.values.agentQuery).toBe(true);

    await selectControl(page, dialog.getByLabel('Start from'), 'now');
    await dialog.getByRole('button', { name: 'Connect', exact: true }).click();
    await expect(dialog.getByText('Connected; new changes from now on are sent.')).toBeVisible();
    expect((await request.patch(`${base()}/api/plugins/pockymoe.plane`, { data: { enabled: true } })).ok()).toBeTruthy();
    // The first poll only records where Plane is now: nothing old is sent.
    await expect.poll(async () => (await cli(request, { operation: 'inbox', threadId: mail, all: true })).messages.length, { timeout: 20_000 }).toBe(0);
    await page.waitForTimeout(3_000);

    // Plane changes: a new item with a comment, and the old one gets the agent label.
    const at = (s: number) => new Date(Date.now() + s * 1000).toISOString();
    const fresh = '22222222-0000-0000-0000-000000000002';
    plane.items.push(item(fresh, 2, at(3), ['bug']));
    plane.activities[fresh] = [{ id: randomUUID(), verb: 'created', field: null, created_at: at(1), epoch: 1, actor: user('u1', 'ada') }];
    plane.comments[fresh] = [{ id: randomUUID(), comment_html: '<p>Please look.</p>', created_at: at(2), updated_at: at(2), created_by: user('u2', 'grace') }];
    plane.items[0] = item(old, 1, at(4), ['bug', 'agent']);
    plane.activities[old] = [{ id: randomUUID(), verb: 'updated', field: 'labels', old_value: '', new_value: 'agent', created_at: at(4), epoch: 4, actor: user('u1', 'ada') }];

    await expect.poll(async () => (await cli(request, { operation: 'inbox', threadId: mail, all: true })).messages.length, { timeout: 60_000 }).toBe(2);
    const messages = (await cli(request, { operation: 'inbox', threadId: mail, all: true })).messages as Array<Record<string, string>>;
    expect(messages.map(m => m.subject).sort()).toEqual(['Plane PROJ-2: commented', 'Plane PROJ-2: created']);
    expect(messages.every(m => m.fromPlugin === 'pockymoe.plane')).toBe(true);
    // The task started a turn in the work thread, with the provenance preface.
    await page.goto(`/threads/${work}`);
    await expect(page.getByText(`[Plane issue-push, rule "${AGENT}"]`).first()).toBeVisible({ timeout: 60_000 });

    // The index answers queries without the key; both items are in it.
    await expect.poll(async () => {
      const answer = await cliResponse(request, { operation: 'planeQuery', labels: { any: ['bug'] } });
      return answer.ok() ? ((await answer.json()) as { total: number }).total : -1;
    }, { timeout: 60_000 }).toBe(2);
    const answer = await cli(request, { operation: 'planeQuery', labels: { all: ['agent'] } }) as { text: string };
    expect(answer.text).toContain('PROJ-1 | Crash 1 when saving | Todo (unstarted) | grace | bug, agent | —');

    const status = await openPlaneSettings(page);
    await status.getByRole('button', { name: 'Refresh' }).click();
    await expect(status.getByText(/2 items · synced/)).toBeVisible();
    await expect(status.getByText('ada <ada@example.com>')).toBeVisible();
    const counts = status.getByRole('list', { name: 'Rule counts' });
    await expect(counts.getByRole('listitem').filter({ hasText: NEW_WORK })).toContainText('2 matched · 2 delivered');
    await expect(counts.getByRole('listitem').filter({ hasText: AGENT })).toContainText('1 matched · 1 delivered');
    // The dry run shows that event 1 for PROJ-2 was already delivered.
    await status.getByLabel('Work item or Slack ref', { exact: true }).fill('PROJ-2');
    await status.getByRole('button', { name: 'Try', exact: true }).click();
    await expect(status.getByText(/matches, but would not send: already delivered/).first()).toBeVisible();
    await page.screenshot({ path: testInfo.outputPath('plane-settings.png'), fullPage: true });

    if (SHOTS) {
      const shots = path.resolve('.scratch/screens/plane-plugin');
      await mkdir(shots, { recursive: true });
      for (const theme of ['classic', 'plum-pocket', 'terminal']) for (const mode of ['light', 'dark']) {
        await page.addInitScript(({ theme, mode }) => { localStorage.setItem('pockymoe-theme-preset', theme); localStorage.setItem('remote-codex-theme-mode', mode); }, { theme, mode });
        for (const [width, height] of [[1440, 900], [390, 844]] as const) {
          await page.setViewportSize({ width, height });
          const d = await openPlaneSettings(page);
          await expect(d.getByRole('list', { name: 'Rule counts' })).toBeVisible();
          await expect(d.getByText('PROJ · Project')).toBeVisible();
          const shot = async (name: string) => page.screenshot({ path: `${shots}/${theme}-${mode}-${width}-${name}.png` });
          await shot('top');
          await d.getByRole('heading', { name: 'Agent queries', exact: true }).scrollIntoViewIfNeeded();
          await shot('queries');
          await d.getByRole('heading', { name: 'Rules', exact: true }).scrollIntoViewIfNeeded();
          await shot('rules');
          await d.getByRole('button', { name: 'Edit' }).nth(1).click();
          await d.getByRole('heading', { name: 'Delivery', exact: true }).scrollIntoViewIfNeeded();
          await shot('rule');
          await d.getByRole('button', { name: 'Cancel' }).click();
          await d.getByRole('heading', { name: 'Status', exact: true }).scrollIntoViewIfNeeded();
          await shot('status');
          await d.getByLabel('Work item or Slack ref', { exact: true }).fill('PROJ-2');
          await d.getByRole('button', { name: 'Try', exact: true }).click();
          await d.locator('.plane-dry-results li').first().scrollIntoViewIfNeeded();
          await shot('dryrun');
        }
      }
    }
  } finally {
    await request.patch(`${base()}/api/plugins/pockymoe.plane`, { data: { enabled: false } });
    server.close();
  }
});

test('a Slack report rule and the agent write switch are saved from the form', async ({ page, request }) => {
  test.setTimeout(SHOTS ? 600_000 : 120_000);
  const triage = await startThread(request, 'Slack triage');
  const current = await (await request.get(`${base()}/api/plugins/pockymoe.plane/settings`)).json();
  expect((await request.put(`${base()}/api/plugins/pockymoe.plane/settings`, {
    data: { revision: current.revision, values: { ...current.values, source: 'bridge', connectionId: '', agentCreate: false, rules: [] } },
  })).ok()).toBeTruthy();
  const name = `slack bugs ${RUN}`;
  const dialog = await openPlaneSettings(page);
  await expect(dialog.getByRole('heading', { name: 'Agent writes', exact: true })).toBeVisible();
  await expect(dialog.getByText('Plane API connection for writes')).toBeVisible();
  await dialog.getByRole('checkbox', { name: 'Let agents create Plane work items' }).check();
  await dialog.getByRole('button', { name: 'Add', exact: true }).click();
  await dialog.getByLabel('Name', { exact: true }).fill(name);
  await dialog.getByRole('radio', { name: 'Slack reports' }).click();
  await expect(dialog.getByText('Projects (identifiers)')).toHaveCount(0);
  await dialog.getByLabel('Channels').fill('bugs, C0123ABCD');
  await dialog.getByRole('checkbox', { name: '[bug] in the message' }).check();
  await dialog.getByRole('radio', { name: 'Private only' }).click();
  await dialog.getByLabel('Thread', { exact: true }).fill(triage);
  await dialog.getByRole('checkbox', { name: 'Send each work item to this thread only once' }).check();
  await dialog.getByRole('button', { name: 'Done' }).click();
  await expect(dialog.getByRole('listitem').filter({ hasText: name })).toContainText('Slack report → Inbox · once');
  await dialog.getByRole('button', { name: 'Save', exact: true }).click();
  await expect(dialog.getByText('Saved', { exact: true })).toBeVisible();
  const saved = await (await request.get(`${base()}/api/plugins/pockymoe.plane/settings`)).json();
  expect(saved.values.agentCreate).toBe(true);
  expect(saved.values.rules[0]).toEqual({ name, enabled: true, events: ['slack.report'],
    match: { slackChannels: ['bugs', 'C0123ABCD'], triggers: ['bug_tag'], slackPrivate: true },
    deliver: { thread: triage, mode: 'inbox', kind: 'status', once: true } });
  if (SHOTS) await shots(page);
});

/** The write switch and the Slack rule form in every theme, light and dark, desktop and phone width. */
async function shots(page: Page) {
  const dir = path.resolve('.scratch/screens/plane-triage');
  await mkdir(dir, { recursive: true });
  for (const theme of ['classic', 'plum-pocket', 'terminal']) for (const mode of ['light', 'dark']) {
    await page.addInitScript(({ theme, mode }) => { localStorage.setItem('pockymoe-theme-preset', theme); localStorage.setItem('remote-codex-theme-mode', mode); }, { theme, mode });
    for (const [width, height] of [[1440, 900], [390, 844]] as const) {
      await page.setViewportSize({ width, height });
      const d = await openPlaneSettings(page);
      await expect(page.locator('html')).toHaveAttribute('data-theme-preset', theme);
      const shot = (name: string) => page.screenshot({ path: `${dir}/${theme}-${mode}-${width}-${name}.png` });
      await d.getByRole('heading', { name: 'Agent writes', exact: true }).evaluate(e => e.scrollIntoView({ block: 'start' }));
      await shot('writes');
      await d.getByRole('listitem').filter({ hasText: 'slack bugs' }).getByRole('button', { name: 'Edit', exact: true }).click();
      await d.getByText('Rule for', { exact: true }).evaluate(e => e.scrollIntoView({ block: 'start' }));
      await shot('slack-rule');
      await d.getByText('Channels', { exact: true }).evaluate(e => e.scrollIntoView({ block: 'start' }));
      await shot('slack-rule-2');
    }
  }
}
