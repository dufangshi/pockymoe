import { test, expect, type Locator, type Page } from '@playwright/test';
import { mkdir, readFile } from 'node:fs/promises';
import { fixture, ok, sendPrompt, UNLOCK_DIALOG, unlock, type Account, type Fixture } from './helpers/account-key-fixture';
import { selectControl } from './selectControl';

// No auth material enters traces, videos or automatic failure screenshots.
test.use({ trace: 'off', video: 'off', screenshot: 'off', actionTimeout: 15_000 });

/** Wait for `done`; on the way, answer the account-key prompt once if it opens. */
async function signed(page: Page, account: Account, done: Locator) {
  const prompt = page.getByRole('dialog', { name: UNLOCK_DIALOG });
  await expect(prompt.or(done).first()).toBeVisible({ timeout: 30_000 });
  if (await prompt.isVisible()) await unlock(page, account.password);
  await expect(done).toBeVisible({ timeout: 30_000 });
}

const THEMES = [['classic', 'light'], ['classic', 'dark'], ['plum-pocket', 'light'], ['plum-pocket', 'dark'], ['terminal', 'light'], ['terminal', 'dark']] as const;
async function shots(page: Page, name: string, ready: () => Promise<void>, sizes: readonly (readonly [number, number, string])[] = [[1280, 860, 'desktop'], [390, 844, 'phone']]) {
  const dir = process.env.E2E_SCREENS;
  if (!dir) return;
  for (const [width, height, size] of sizes) {
    await page.setViewportSize({ width, height });
    for (const [pack, mode] of THEMES) {
      await page.evaluate(({ pack, mode }) => { localStorage.setItem('pockymoe-theme-preset', pack); localStorage.setItem('remote-codex-theme-mode', mode); }, { pack, mode });
      await page.reload();
      await ready();
      await page.screenshot({ path: `${dir}/projects-${name}-${size}-${pack}-${mode}.png`, fullPage: true, mask: [page.locator('.signed-share-own-code')] });
    }
  }
  await page.setViewportSize({ width: 1280, height: 860 });
  await page.evaluate(() => { localStorage.setItem('pockymoe-theme-preset', 'classic'); localStorage.setItem('remote-codex-theme-mode', 'light'); });
  await page.reload();
}

/** The org as PR 5's pages make it: the operator names the founder, who signs the first admin list and invites the member with safety codes. */
async function orgWithMember(f: Fixture, founder: Account, member: Account & { username: string }) {
  const { page: operator } = await f.context();
  await operator.goto(f.base + '/relay-admin?tab=orgs');
  await operator.getByLabel('Username', { exact: true }).fill('sharing-admin');
  await operator.getByLabel('Password', { exact: true }).fill(f.password);
  await operator.getByRole('button', { name: 'Sign in', exact: true }).click();
  const orgsTable = operator.getByTestId('admin-orgs');
  await orgsTable.getByRole('button', { name: 'Create organization', exact: true }).click();
  const create = operator.getByTestId('admin-create-org');
  await create.getByLabel('Name', { exact: true }).fill('Acme');
  await create.getByLabel('First admin', { exact: true }).fill(founder.username!);
  await create.getByRole('button', { name: 'Create organization', exact: true }).click();
  await expect(orgsTable.getByText('Acme', { exact: true }).first()).toBeVisible();

  await founder.page.goto(f.base + '/desktop/orgs');
  await founder.page.getByTestId('org-genesis').getByRole('button', { name: 'Sign as first admin', exact: true }).click();
  await signed(founder.page, founder, founder.page.getByRole('link', { name: /Acme/ }));
  const orgId: string = ok(await f.api('/relay/orgs', 'GET', undefined, founder.cookie), 'Founder orgs').orgs.find((o: any) => o.name === 'Acme').id;

  await founder.page.goto(`${f.base}/desktop/orgs/${orgId}?tab=members`);
  const form = founder.page.getByTestId('org-invite-form');
  await form.getByLabel('Username or email', { exact: true }).fill(member.username);
  await form.getByRole('radio', { name: 'Member', exact: true }).click();
  await form.getByRole('button', { name: 'Invite', exact: true }).click();
  await member.page.goto(f.base + '/desktop/orgs');
  const card = member.page.getByTestId('org-invitation');
  await expect(card.locator('.signed-share-code-confirmation code')).toHaveText(founder.code);
  await card.getByRole('button', { name: 'They match, confirm', exact: true }).click();
  await signed(member.page, member, card.locator('[data-state="accepted"]'));
  await founder.page.reload();
  const row = founder.page.locator(`[data-testid="org-invitation-row"][data-login="${member.username}"]`);
  await expect(row.locator('.signed-share-code-confirmation code')).toHaveText(member.code);
  await row.getByRole('button', { name: 'They match, confirm', exact: true }).click();
  await signed(founder.page, founder, founder.page.locator(`[data-testid="org-member"][data-member="${member.username}"]`));

  // A project with the member as a contributor.
  await founder.page.goto(`${f.base}/desktop/orgs/${orgId}`);
  await founder.page.getByRole('button', { name: 'New project', exact: true }).click();
  const dialog = founder.page.getByRole('dialog', { name: 'New project' });
  await dialog.getByLabel('Project name', { exact: true }).fill('Web');
  await dialog.getByRole('button', { name: 'Create', exact: true }).click();
  const project = founder.page.locator('[data-testid="org-project"][data-project="Web"]');
  const add = project.getByTestId('add-project-member');
  await selectControl(founder.page, add.getByRole('combobox', { name: 'Member to add to Web' }).or(add.locator('button[aria-haspopup="listbox"]')).first(), { label: member.username });
  await add.getByRole('radio', { name: 'Contributor', exact: true }).click();
  await add.getByRole('button', { name: 'Add', exact: true }).click();
  await signed(founder.page, founder, project.locator(`[data-testid="project-member"][data-member="${member.username}"]`));
  const projectId: string = ok(await f.api(`/relay/orgs/${orgId}/projects`, 'GET', undefined, founder.cookie), 'Projects').projects.find((p: any) => p.name === 'Web').id;
  return { orgId, projectId };
}

test('projects: the owner attaches a bound device with approval, approves the member, who works on it through the project until it is detached', async ({ browser }, info) => {
  test.skip(info.project.name !== 'desktop-chromium', 'One browser project (focused E2E)');
  test.setTimeout(600_000);
  const f = await fixture(browser, info);
  try {
    const owner = await f.account('proj-owner');
    const member = await f.account('proj-member');
    const { orgId, projectId } = await orgWithMember(f, owner, member);
    const device = await f.device(owner, 1);
    await f.bind(owner, device);
    const name = 'Signed device 1';

    // The owner adds the device to Web from its Access tab: Work, approval required.
    const page = owner.page;
    const accessTab = `${f.base}/desktop/devices/${device.id}?tab=access`;
    await page.goto(accessTab);
    const panel = page.getByTestId('device-projects');
    await expect(panel.getByTestId('device-projects-empty')).toBeVisible();
    const openDialog = async () => {
      await page.getByTestId('device-projects').getByRole('button', { name: 'Add to project…', exact: true }).click();
      const dialog = page.getByRole('dialog', { name: `Add ${name} to a project` });
      await expect(dialog.getByTestId('attach-choose')).toBeVisible();
      return dialog;
    };
    const choose = async (dialog: Locator) => {
      await selectControl(page, dialog.getByRole('combobox', { name: 'Project' }).or(dialog.locator('button[aria-haspopup="listbox"]')).first(), { label: 'Web' });
      await dialog.getByRole('radio', { name: 'Work', exact: true }).click();
      await dialog.getByRole('checkbox', { name: /New members need my approval/ }).check();
    };
    let dialog = await openDialog();
    await choose(dialog);
    await shots(page, 'attach-choose', async () => { await choose(await openDialog()); });
    dialog = page.getByRole('dialog', { name: `Add ${name} to a project` });
    if (!await dialog.isVisible()) { dialog = await openDialog(); await choose(dialog); }
    await dialog.getByRole('button', { name: 'Review', exact: true }).click();
    const review = dialog.getByTestId('attach-review');
    await expect(review).toContainText('Everyone the admins of Acme add to Web, now 1 person, can read and work in the conversations of every workspace on Signed device 1.');
    await expect(review).toContainText('Attaching means trusting the admins of Acme: proj-owner. They can add anyone to Web, themselves included, and those people then get this access.');
    await expect(review).toContainText('Previews and terminals follow the existing rules');
    await expect(review).toContainText('this device can no longer reach your other devices');
    await shots(page, 'attach-review', async () => {
      const d = await openDialog(); await choose(d);
      await d.getByRole('button', { name: 'Review', exact: true }).click();
      await expect(d.getByTestId('attach-review')).toContainText('Attaching means trusting');
    });
    dialog = page.getByRole('dialog', { name: `Add ${name} to a project` });
    if (!await dialog.getByTestId('attach-review').isVisible()) {
      dialog = await openDialog(); await choose(dialog);
      await dialog.getByRole('button', { name: 'Review', exact: true }).click();
    }
    await dialog.getByRole('button', { name: 'Sign and attach', exact: true }).click();
    const card = page.locator('[data-testid="device-attachment"][data-project="Web"]');
    await signed(page, owner, card);
    await expect(dialog).toHaveCount(0);
    // The device holds the same record: the card shows no difference to install or remove.
    await expect(card.locator('[data-state^="device-"]')).toHaveCount(0);

    // Relay and device both hold the owner-signed record.
    const relayView = ok(await f.api(`/relay/devices/${device.id}/attachments`, 'GET', undefined, owner.cookie), 'Device attachments');
    const stored = relayView.attachments.find((a: any) => a.projectId === projectId);
    expect(stored).toMatchObject({ status: 'live', scope: 'device', requireApproval: true, ceiling: { threadAccess: 'control', workspaceAccess: 'read', canCreateThreads: false } });
    expect(stored.record.ownerAccountKeyId).toBe(owner.accountKeyId);
    const pending = card.locator(`[data-testid="attachment-member"][data-member="${member.username}"]`);
    await expect(pending).toHaveAttribute('data-state', 'pending');
    await expect(pending).toContainText('Waiting for your approval');
    await shots(page, 'access-pending', () => expect(page.locator(`[data-testid="attachment-member"][data-member="${member.username}"]`)).toHaveAttribute('data-state', 'pending'));

    // The member sees only that a device waits for its owner.
    await member.page.goto(`${f.base}/desktop/devices`);
    const entry = member.page.getByTestId('project-device-entry');
    await expect(entry).toHaveAttribute('data-state', 'pending');
    await expect(entry).not.toContainText(name);
    const access = await f.api(`/relay/access?deviceId=${device.id}`, 'GET', undefined, member.cookie);
    expect(access.status).toBe(403);
    expect(access.data?.code).toBe('owner_approval_pending');
    await shots(member.page, 'member-pending', () => expect(member.page.getByTestId('project-device-entry')).toHaveAttribute('data-state', 'pending'));

    // The owner approves the exact certificate.
    await page.goto(accessTab);
    await page.locator(`[data-testid="attachment-member"][data-member="${member.username}"]`).getByRole('button', { name: 'Approve', exact: true }).click();
    await signed(page, owner, page.locator(`[data-testid="attachment-member"][data-member="${member.username}"][data-state="live"]`));
    const approved = ok(await f.api(`/relay/devices/${device.id}/attachments`, 'GET', undefined, owner.cookie), 'After approval').attachments.find((a: any) => a.id === stored.id);
    expect(approved.members.find((m: any) => m.username === member.username)).toMatchObject({ approved: true, live: true });

    // The member now reaches the device through the project and opens its thread.
    await expect.poll(async () => (await f.api(`/relay/access?deviceId=${device.id}`, 'GET', undefined, member.cookie)).data?.source, { timeout: 20_000 }).toBe('project');
    await member.page.goto(`${f.base}/desktop/devices`);
    const live = member.page.locator(`[data-testid="project-device-entry"][data-device="${name}"]`);
    await expect(live).toContainText('via Web · Acme');
    await expect(live).toContainText('Owner proj-owner');
    await shots(member.page, 'member-devices', () => expect(member.page.locator(`[data-testid="project-device-entry"][data-device="${name}"]`)).toBeVisible());
    await member.page.goto(`${f.base}/desktop/projects/${projectId}`);
    const projectDevice = member.page.locator(`[data-testid="project-device"][data-device="${name}"]`);
    await expect(projectDevice.getByTestId('project-device-access')).toContainText('You: Work');
    await expect(member.page.locator(`[data-testid="project-page-member"][data-member="${member.username}"]`)).toBeVisible();
    await shots(member.page, 'project-page', () => expect(member.page.getByTestId('project-device-access')).toBeVisible());
    await member.page.goto(device.url);
    const prompt = member.page.getByRole('textbox', { name: 'Prompt', exact: true });
    const memberUnlock = member.page.getByRole('dialog', { name: UNLOCK_DIALOG });
    await expect(prompt.or(memberUnlock).first()).toBeVisible({ timeout: 40_000 });
    if (await memberUnlock.isVisible()) await unlock(member.page, member.password);
    await expect(prompt).toBeVisible({ timeout: 40_000 });
    await expect(member.page.getByTestId('thread-project-badge').first()).toContainText('Web');
    await expect(member.page.getByText('Signed thread 1').first()).toBeVisible();
    await shots(member.page, 'member-thread', () => expect(member.page.getByTestId('thread-project-badge').first()).toBeVisible());
    // The computer's device switcher lists the device in its project's group (no switcher on a phone).
    await shots(member.page, 'switcher', async () => {
      await member.page.locator('.device-switcher').first().click();
      await expect(member.page.getByRole('menuitemradio', { name: /Signed device 1/ })).toContainText('Web · Acme · proj-owner');
    }, [[1280, 860, 'desktop']]);
    // The owner's own thread header says the project reaches it too.
    await page.goto(device.url);
    await expect(page.getByTestId('thread-project-badge').first()).toContainText('Web', { timeout: 30_000 });

    // The owner detaches: relay and device both drop it, and the member loses access.
    await page.goto(accessTab);
    await page.locator('[data-testid="device-attachment"][data-project="Web"]').getByRole('button', { name: 'More actions for Web', exact: true }).click();
    await page.getByRole('menuitem', { name: 'Detach…', exact: true }).click();
    const confirm = page.getByRole('dialog', { name: `Detach ${name} from Web?` }).or(page.getByRole('alertdialog', { name: `Detach ${name} from Web?` })).first();
    await confirm.getByRole('button', { name: 'Detach', exact: true }).click();
    await expect(page.locator('[data-testid="device-attachment"][data-status="live"]')).toHaveCount(0, { timeout: 30_000 });
    const after = await f.api(`/relay/access?deviceId=${device.id}`, 'GET', undefined, member.cookie);
    expect(after.status).toBeGreaterThanOrEqual(400);
    expect(ok(await f.api('/relay/devices', 'GET', undefined, member.cookie), 'Member devices').projectDevices ?? []).toEqual([]);
    const relayAfter = ok(await f.api(`/relay/devices/${device.id}/attachments`, 'GET', undefined, owner.cookie), 'After detach').attachments.find((a: any) => a.id === stored.id);
    expect(relayAfter.status).toBe('revoked');
    await member.page.reload();
    await expect(prompt).toHaveCount(0, { timeout: 30_000 });
    void orgId;
  } finally {
    await f.close();
  }
});

test('projects: a workspace attachment lets the member work in that workspace only', async ({ browser }, info) => {
  test.skip(info.project.name !== 'desktop-chromium', 'One browser project (focused E2E)');
  test.setTimeout(600_000);
  const f = await fixture(browser, info);
  try {
    const owner = await f.account('ws-owner');
    const member = await f.account('ws-member');
    const { projectId } = await orgWithMember(f, owner, member);
    // Two workspaces with a thread each; only the second goes into the project.
    const device = await f.device(owner, 1);
    const path = `${f.root}/workspace-1-api`;
    await mkdir(path, { recursive: true });
    const api = ok(await f.api(device.api + '/workspaces', 'POST', { label: 'API workspace', absPath: path }, owner.cookie), 'Second workspace');
    const started = ok(await f.api(device.api + '/threads/start', 'POST', { workspaceId: api.id, model: 'fake', title: 'API thread' }, owner.cookie), 'Second thread');
    const apiThread: string = started.thread?.id ?? started.id;
    const other = ok(await f.api(device.api + '/workspaces', 'GET', undefined, owner.cookie), 'Workspaces').find((w: any) => w.id !== api.id);
    await f.bind(owner, device);
    const name = 'Signed device 1';

    const page = owner.page;
    await page.goto(`${f.base}/desktop/devices/${device.id}?tab=access`);
    await page.getByTestId('device-projects').getByRole('button', { name: 'Add to project…', exact: true }).click();
    const dialog = page.getByRole('dialog', { name: `Add ${name} to a project` });
    await selectControl(page, dialog.getByRole('combobox', { name: 'Project' }).or(dialog.locator('button[aria-haspopup="listbox"]')).first(), { label: 'Web' });
    await dialog.getByRole('radio', { name: 'Workspaces', exact: true }).click();
    await dialog.getByRole('checkbox', { name: 'API workspace', exact: true }).check();
    await dialog.getByRole('radio', { name: 'Work', exact: true }).click();
    await dialog.getByRole('button', { name: 'Review', exact: true }).click();
    await expect(dialog.getByTestId('attach-review')).toContainText('can read and work in the conversations of API workspace on Signed device 1.');
    await dialog.getByRole('button', { name: 'Sign and attach', exact: true }).click();
    const card = page.locator('[data-testid="device-attachment"][data-project="Web"]');
    await signed(page, owner, card);
    await expect(card).toContainText('Workspace API workspace');
    await expect(card.locator('[data-state^="device-"]')).toHaveCount(0);
    await expect(card.locator(`[data-testid="attachment-member"][data-member="${member.username}"]`)).toHaveAttribute('data-state', 'live');

    // The owner changes the access (screenshot of the change window), keeping it as it is.
    if (process.env.E2E_SCREENS) {
      for (const mode of ['light', 'dark'] as const) {
        await page.evaluate((mode) => localStorage.setItem('remote-codex-theme-mode', mode), mode);
        await page.reload();
        await page.locator('[data-testid="device-attachment"][data-project="Web"]').getByRole('button', { name: 'More actions for Web', exact: true }).click();
        await page.getByRole('menuitem', { name: 'Change access…', exact: true }).click();
        const change = page.getByRole('dialog', { name: `Change access of Web on ${name}` });
        await expect(change.getByTestId('attach-choose')).toBeVisible();
        await expect(change.getByRole('radio', { name: 'API workspace' })).toBeChecked();
        await page.screenshot({ path: `${process.env.E2E_SCREENS}/projects-change-access-desktop-classic-${mode}.png`, fullPage: true });
        await change.getByRole('button', { name: 'Cancel', exact: true }).click();
      }
      await page.evaluate(() => localStorage.setItem('remote-codex-theme-mode', 'light'));
    }

    // The fork choice, as the Access tab shows it when the relay serves fork evidence
    // (screenshots only: the shared interop vectors' org, whose revision 3 was signed twice).
    if (process.env.E2E_SCREENS) {
      const vectors = JSON.parse(await readFile('apps/supervisor-web/src/lib/fixtures/accountKeyVectors.json', 'utf8')).org;
      const rosters = vectors.rosters.map((r: any) => r.record);
      const forkOrg = rosters[0].orgId;
      await page.route(`**/relay/devices/${device.id}/attachments`, async (route) => {
        const response = await route.fetch();
        const body = await response.json();
        const live = body.attachments.find((a: any) => a.status === 'live');
        await route.fulfill({ response, json: { ...body, orgId: forkOrg, attachments: [{ ...live, orgId: forkOrg, record: undefined, members: [] }] } });
      });
      await page.route(`**/relay/orgs/${forkOrg}/state`, (route) => route.fulfill({ json: { orgId: forkOrg, state: 'frozen', frozenAtRevision: 3, rosters, forks: [vectors.fork.record], revocations: [], memberships: [] } }));
      for (const mode of ['light', 'dark'] as const) {
        await page.evaluate((mode) => localStorage.setItem('remote-codex-theme-mode', mode), mode);
        await page.reload();
        const fork = page.getByTestId('attachment-fork');
        await expect(fork.getByTestId('fork-branch')).toHaveCount(2);
        await page.screenshot({ path: `${process.env.E2E_SCREENS}/projects-fork-choice-desktop-classic-${mode}.png`, fullPage: true });
        await fork.getByTestId('fork-branch').nth(1).getByRole('button', { name: 'Follow this list', exact: true }).click();
        const confirm = page.getByRole('dialog', { name: /Follow this admin list/ }).or(page.getByRole('alertdialog', { name: /Follow this admin list/ })).first();
        await expect(confirm).toBeVisible();
        await page.screenshot({ path: `${process.env.E2E_SCREENS}/projects-fork-confirm-desktop-classic-${mode}.png`, fullPage: true });
        await confirm.getByRole('button', { name: 'Cancel', exact: true }).click();
      }
      await page.unrouteAll({ behavior: 'ignoreErrors' });
      await page.evaluate(() => localStorage.setItem('remote-codex-theme-mode', 'light'));
    }

    // The member opens the attached workspace from the Devices page and prompts its thread.
    await expect.poll(async () => (await f.api(`/relay/access?deviceId=${device.id}&workspaceId=${api.id}`, 'GET', undefined, member.cookie)).data?.source, { timeout: 20_000 }).toBe('project');
    await member.page.goto(`${f.base}/desktop/devices`);
    const entry = member.page.locator(`[data-testid="project-device-entry"][data-device="${name}"]`);
    await expect(entry).toContainText('Workspace API workspace');
    await entry.getByRole('link', { name: 'Open', exact: true }).click();
    await expect(member.page).toHaveURL(new RegExp(`/devices/${device.id}/threads\\?workspaceId=${api.id}`));
    const unlockDialog = member.page.getByRole('dialog', { name: UNLOCK_DIALOG });
    const threadLink = member.page.getByRole('link', { name: /API thread/ }).first();
    await expect(threadLink.or(unlockDialog).first()).toBeVisible({ timeout: 40_000 });
    if (await unlockDialog.isVisible()) await unlock(member.page, member.password);
    await expect(threadLink).toBeVisible({ timeout: 40_000 });
    await expect(member.page.getByText('Signed thread 1')).toHaveCount(0);
    await threadLink.click();
    await expect(member.page).toHaveURL(new RegExp(`/devices/${device.id}/threads/${apiThread}`));
    await expect(member.page.getByTestId('thread-project-badge').first()).toContainText('Web');
    await sendPrompt(member.page, 'WS-MEMBER-OK');

    // The device's other workspace and its thread stay closed to the member.
    const outside = await f.api(`/relay/access?deviceId=${device.id}&workspaceId=${other.id}`, 'GET', undefined, member.cookie);
    expect(outside.status).toBeGreaterThanOrEqual(400);
    const outsideThread = await f.api(`/relay/access?deviceId=${device.id}&threadId=${device.thread}`, 'GET', undefined, member.cookie);
    expect(outsideThread.status).toBeGreaterThanOrEqual(400);
    await member.page.goto(device.url);
    await expect(member.page.getByRole('textbox', { name: 'Prompt', exact: true })).toHaveCount(0, { timeout: 30_000 });
    await expect(member.page.getByText('Signed thread 1', { exact: true })).toHaveCount(0);
    await member.page.goto(`${f.base}/devices/${device.id}/workspaces`);
    await expect(member.page.getByText('Signed workspace 1', { exact: true })).toHaveCount(0, { timeout: 30_000 });
    await member.page.goto(`${f.base}/devices/${device.id}/threads?workspaceId=${other.id}`);
    await expect(member.page.getByText('Signed thread 1', { exact: true })).toHaveCount(0, { timeout: 30_000 });
    void projectId;
  } finally {
    await f.close();
  }
});
