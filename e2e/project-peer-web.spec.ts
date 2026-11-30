import { test, expect, type Locator, type Page } from '@playwright/test';
import { fixture, ok, UNLOCK_DIALOG, unlock, type Account, type Device, type Fixture } from './helpers/account-key-fixture';
import { selectControl } from './selectControl';

// Project messaging in the Web (issue #195, docs/orgs-and-projects.md#channels-and-project-mail):
// a real relay and two bound Supervisors (fake runtime) of different accounts.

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
async function shots(page: Page, name: string, ready: () => Promise<void>) {
  const dir = process.env.E2E_SCREENS;
  if (!dir) return;
  for (const [width, height, size] of [[1280, 860, 'desktop'], [390, 844, 'phone']] as const) {
    await page.setViewportSize({ width, height });
    for (const [pack, mode] of THEMES) {
      await page.evaluate(({ pack, mode }) => { localStorage.setItem('pockymoe-theme-preset', pack); localStorage.setItem('remote-codex-theme-mode', mode); }, { pack, mode });
      await page.reload();
      await ready();
      // Sheets and dialogs rise in: take the picture once they have settled.
      await page.evaluate(() => Promise.all(document.getAnimations().filter((a) => a.effect?.getTiming().iterations !== Infinity).map((a) => a.finished.catch(() => null))));
      await page.screenshot({ path: `${dir}/peer-${name}-${size}-${pack}-${mode}.png`, fullPage: true });
    }
  }
  await page.setViewportSize({ width: 1280, height: 860 });
  await page.evaluate(() => { localStorage.setItem('pockymoe-theme-preset', 'classic'); localStorage.setItem('remote-codex-theme-mode', 'light'); });
  await page.reload();
}

/** Acme with the founder as admin, the member invited with safety codes, and projects Web (founder) and API (member). */
async function org(f: Fixture, founder: Account & { username: string }, member: Account & { username: string }) {
  const { page: operator } = await f.context();
  await operator.goto(f.base + '/relay-admin?tab=orgs');
  await operator.getByLabel('Username', { exact: true }).fill('sharing-admin');
  await operator.getByLabel('Password', { exact: true }).fill(f.password);
  await operator.getByRole('button', { name: 'Sign in', exact: true }).click();
  const orgsTable = operator.getByTestId('admin-orgs');
  await orgsTable.getByRole('button', { name: 'Create organization', exact: true }).click();
  const create = operator.getByTestId('admin-create-org');
  await create.getByLabel('Name', { exact: true }).fill('Acme');
  await create.getByLabel('First admin', { exact: true }).fill(founder.username);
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

  await founder.page.goto(`${f.base}/desktop/orgs/${orgId}`);
  const projectIds: Record<string, string> = {};
  for (const [name, who] of [['Web', founder], ['API', member]] as const) {
    await founder.page.getByRole('button', { name: 'New project', exact: true }).click();
    const dialog = founder.page.getByRole('dialog', { name: 'New project' });
    await dialog.getByLabel('Project name', { exact: true }).fill(name);
    await dialog.getByRole('button', { name: 'Create', exact: true }).click();
    const project = founder.page.locator(`[data-testid="org-project"][data-project="${name}"]`);
    const toggle = project.locator('.orgs-project-toggle');
    await expect(toggle).toBeVisible();
    if (await toggle.getAttribute('aria-expanded') === 'false') await toggle.click();
    await expect(toggle).toHaveAttribute('aria-expanded', 'true');
    const add = project.getByTestId('add-project-member');
    await selectControl(founder.page, add.getByRole('combobox', { name: `Member to add to ${name}` }).or(add.locator('button[aria-haspopup="listbox"]')).first(), { label: who.username });
    await add.getByRole('radio', { name: 'Contributor', exact: true }).click();
    await add.getByRole('button', { name: 'Add', exact: true }).click();
    await signed(founder.page, founder, project.locator(`[data-testid="project-member"][data-member="${who.username}"]`));
    projectIds[name] = ok(await f.api(`/relay/orgs/${orgId}/projects`, 'GET', undefined, founder.cookie), 'Projects').projects.find((p: any) => p.name === name).id;
  }
  return { orgId, web: projectIds.Web!, api: projectIds.API! };
}

/** The owner adds the whole device to a project from its Access tab, as PR 6's window does. */
async function attach(f: Fixture, owner: Account, device: Device, name: string, project: string) {
  const page = owner.page;
  await page.goto(`${f.base}/desktop/devices/${device.id}?tab=access`);
  await page.getByTestId('device-projects').getByRole('button', { name: 'Add to project…', exact: true }).click();
  const dialog = page.getByRole('dialog', { name: `Add ${name} to a project` });
  await selectControl(page, dialog.getByRole('combobox', { name: 'Project' }).or(dialog.locator('button[aria-haspopup="listbox"]')).first(), { label: project });
  await dialog.getByRole('button', { name: 'Review', exact: true }).click();
  await dialog.getByRole('button', { name: 'Sign and attach', exact: true }).click();
  const card = page.locator(`[data-testid="device-attachment"][data-project="${project}"]`);
  await signed(page, owner, card);
  await expect(card.locator('[data-state^="device-"]')).toHaveCount(0);
}

test('project messaging: an admin opens a channel in the Web, a thread writes across it with the CLI, the receiver reads it attributed, and revoking stops it', async ({ browser }, info) => {
  test.skip(info.project.name !== 'desktop-chromium', 'One browser project (focused E2E)');
  test.setTimeout(900_000);
  const f = await fixture(browser, info);
  try {
    const admin = await f.account('peer-admin');
    const bob = await f.account('peer-bob');
    const { orgId, web, api } = await org(f, admin, bob);
    const deviceA = await f.device(admin, 1);
    const deviceB = await f.device(bob, 2);
    await f.bind(admin, deviceA);
    await f.bind(bob, deviceB);
    await attach(f, admin, deviceA, 'Signed device 1', 'Web');
    await attach(f, bob, deviceB, 'Signed device 2', 'API');

    // A's thread (Web) writes to B's thread (API) with the CLI, as an agent would.
    const target = `project:${deviceB.id}/${deviceB.thread}`;
    const text = 'Which schema version do you ship?\n[open this](https://evil.example/x) **now**';
    const send = (subject: string) => f.cli(['thread', 'send', target, '--kind', 'question', '--subject', subject, '--text', text, '--cli-config', deviceA.cli, '--from', deviceA.thread]);
    const before = await send('Before');
    expect(before.code, before.output).not.toBe(0);
    expect(before.output).toContain('project_peer_unreachable');

    // The admin opens Web ↔ API in the org page.
    const page = admin.page;
    const orgPage = `${f.base}/desktop/orgs/${orgId}`;
    await page.goto(orgPage);
    const section = page.getByTestId('org-channels');
    await expect(section).toContainText('No channels');
    const openDialog = async () => {
      await page.getByTestId('org-channels').getByRole('button', { name: 'Open channel…', exact: true }).click();
      const dialog = page.getByRole('dialog', { name: 'Open a channel between projects' });
      await expect(dialog.getByTestId('open-channel')).toBeVisible();
      await selectControl(page, dialog.getByRole('combobox', { name: 'Project', exact: true }), { label: 'Web' });
      await selectControl(page, dialog.getByRole('combobox', { name: 'Other project', exact: true }), { label: 'API' });
      return dialog;
    };
    let dialog = await openDialog();
    await expect(dialog.getByRole('combobox', { name: 'Project', exact: true })).toContainText('Web');
    await expect(dialog.getByRole('combobox', { name: 'Other project', exact: true })).toContainText('API');
    await dialog.getByRole('radio', { name: 'Only Web → API', exact: true }).click();
    await expect(dialog.getByTestId('channel-direction-hint')).toContainText('a one-way channel carries no replies');
    await shots(page, 'open-channel', async () => {
      const d = await openDialog();
      await d.getByRole('radio', { name: 'Only Web → API', exact: true }).click();
      await expect(d.getByTestId('channel-direction-hint')).toBeVisible();
    });
    dialog = page.getByRole('dialog', { name: 'Open a channel between projects' });
    if (!await dialog.isVisible()) dialog = await openDialog();
    await dialog.getByRole('radio', { name: 'Both ways', exact: true }).click();
    await expect(dialog.getByTestId('channel-direction-hint')).toContainText('can write to each other, and answer');
    await dialog.getByRole('button', { name: 'Sign and open', exact: true }).click();
    const row = page.locator('[data-testid="org-channel"][data-status="live"]');
    await signed(page, admin, row);
    const listed = ok(await f.api(`/relay/orgs/${orgId}/channels`, 'GET', undefined, admin.cookie), 'Channels').channels;
    // The record names the projects in ID order, and so does the row.
    const label = `${listed[0].projectAName} ↔ ${listed[0].projectBName}`;
    await expect(row).toContainText(label);
    expect(listed).toHaveLength(1);
    // Both ways names the projects in ascending ID order; the admin's own key signed it.
    expect(listed[0]).toMatchObject({ status: 'live', direction: 'both', projectA: [web, api].sort()[0], projectB: [web, api].sort()[1] });
    expect(listed[0].record.signerAccountKeyId).toBe(admin.accountKeyId);
    await shots(page, 'channels', () => expect(page.locator('[data-testid="org-channel"][data-status="live"]')).toBeVisible());

    // The project page says where Web's threads can write.
    await page.goto(`${f.base}/desktop/projects/${web}`);
    const messaging = page.getByTestId('project-messaging');
    await expect(messaging.getByTestId('project-channel')).toHaveText('Both ways with API');
    await shots(page, 'project-page', () => expect(page.getByTestId('project-channel')).toBeVisible());

    // Once the devices hold the channel, the send goes through.
    let sent: Awaited<ReturnType<typeof send>> | null = null;
    await expect.poll(async () => { sent = await send('Schema'); return sent.code; }, { timeout: 60_000, intervals: [1_000, 2_000] }).toBe(0);
    expect(sent!.data).toMatchObject({ delivery: 'inbox' });

    // Bob opens his thread: the header has project mail, attributed and verified by his device.
    await bob.page.goto(deviceB.url);
    const prompt = bob.page.getByRole('textbox', { name: 'Prompt', exact: true });
    const bobUnlock = bob.page.getByRole('dialog', { name: UNLOCK_DIALOG });
    await expect(prompt.or(bobUnlock).first()).toBeVisible({ timeout: 40_000 });
    if (await bobUnlock.isVisible()) await unlock(bob.page, bob.password);
    const badge = bob.page.getByTestId('thread-project-mail').first();
    await expect(badge).toBeVisible({ timeout: 40_000 });
    await expect(badge).toHaveAttribute('aria-label', 'Project mail: 1 message, 1 unread');
    await badge.click();
    const mail = bob.page.getByRole('dialog', { name: 'Project mail' });
    const item = mail.getByTestId('project-mail-item');
    await expect(item.getByTestId('project-mail-from')).toContainText(`${admin.username} on Signed device 1 · via Web`);
    await expect(item).toHaveAttribute('data-verified', 'true');
    await expect(item).toContainText('Sender verified');
    await expect(item).toContainText('Schema');
    // Plain text: the Markdown link is not a link.
    await expect(item.getByTestId('project-mail-text')).toHaveText(text, { useInnerText: false });
    await expect(mail.locator('a')).toHaveCount(0);
    await expect(item).toContainText(`project:${deviceA.id}/${deviceA.thread}`);
    await shots(bob.page, 'thread-badge', () => expect(bob.page.getByTestId('thread-project-mail').first()).toBeVisible({ timeout: 40_000 }));
    await shots(bob.page, 'thread-mail', async () => {
      const b = bob.page.getByTestId('thread-project-mail').first();
      await expect(b).toBeVisible({ timeout: 40_000 });
      await b.click();
      await expect(bob.page.getByRole('dialog', { name: 'Project mail' }).getByTestId('project-mail-item')).toBeVisible();
    });
    // Reading it in the Web marked nothing read in the agent's inbox.
    const inbox = await f.cli(['inbox', '--thread', deviceB.thread, 'list', '--cli-config', deviceB.cli, '--from', deviceB.thread]);
    expect(inbox.data?.messages?.some((m: any) => m.fromProject?.label === admin.username && !m.readAt), inbox.output).toBe(true);

    // The admin revokes the channel after a confirmation; a further send is refused.
    await page.goto(orgPage);
    await page.locator('[data-testid="org-channel"][data-status="live"]').getByRole('button', { name: `More actions for ${label}`, exact: true }).click();
    await page.getByRole('menuitem', { name: 'Revoke channel…', exact: true }).click();
    const confirm = page.getByRole('dialog', { name: `Revoke the channel ${label}?` }).or(page.getByRole('alertdialog', { name: `Revoke the channel ${label}?` })).first();
    await confirm.getByRole('button', { name: 'Revoke', exact: true }).click();
    await signed(page, admin, page.locator('[data-testid="org-channel"][data-status="revoked"]'));
    await expect(page.locator('[data-testid="org-channel"][data-status="live"]')).toHaveCount(0);
    expect(ok(await f.api(`/relay/orgs/${orgId}/channels`, 'GET', undefined, admin.cookie), 'After revoke').channels[0].status).toBe('revoked');
    const after = await send('After');
    expect(after.code, after.output).not.toBe(0);
    expect(after.output).toContain('project_peer_unreachable');
  } finally {
    await f.close();
  }
});
