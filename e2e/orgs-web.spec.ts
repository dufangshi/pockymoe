import { test, expect, type Locator, type Page } from '@playwright/test';
import { fixture, ok, UNLOCK_DIALOG, unlock, type Account } from './helpers/account-key-fixture';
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
async function shots(page: Page, info: { outputPath: (name: string) => string }, name: string, ready: () => Promise<void>) {
  const dir = process.env.E2E_SCREENS;
  if (!dir) return;
  for (const [width, height, size] of [[1280, 860, 'desktop'], [390, 844, 'phone']] as const) {
    await page.setViewportSize({ width, height });
    for (const [pack, mode] of THEMES) {
      await page.evaluate(({ pack, mode }) => { localStorage.setItem('pockymoe-theme-preset', pack); localStorage.setItem('remote-codex-theme-mode', mode); }, { pack, mode });
      await page.reload();
      await ready();
      await page.screenshot({ path: `${dir}/${name}-${size}-${pack}-${mode}.png`, fullPage: true, mask: [page.locator('.signed-share-own-code')] });
    }
  }
  await page.setViewportSize({ width: 1280, height: 860 });
  await page.evaluate(() => { localStorage.setItem('pockymoe-theme-preset', 'classic'); localStorage.setItem('remote-codex-theme-mode', 'light'); });
  void info;
}

test('orgs: operator creates, first admin signs, invitations with safety codes, project membership, and removing an admin keeps what they added', async ({ browser }, info) => {
  test.skip(info.project.name !== 'desktop-chromium', 'One browser project (focused E2E)');
  test.setTimeout(420_000);
  const f = await fixture(browser, info);
  try {
    const founder = await f.account('org-founder');
    const second = await f.account('org-second');
    const member = await f.account('org-member');

    // The relay operator creates the org in the admin console, naming its first admin.
    const { page: operator } = await f.context();
    await operator.goto(f.base + '/relay-admin?tab=orgs');
    await operator.getByLabel('Username', { exact: true }).fill('sharing-admin');
    await operator.getByLabel('Password', { exact: true }).fill(f.password);
    await operator.getByRole('button', { name: 'Sign in', exact: true }).click();
    const orgsTable = operator.getByTestId('admin-orgs');
    await orgsTable.getByRole('button', { name: 'Create organization', exact: true }).click();
    const create = operator.getByTestId('admin-create-org');
    await create.getByLabel('Name', { exact: true }).fill('Acme');
    await create.getByLabel('First admin', { exact: true }).fill('org-founder');
    await create.getByRole('button', { name: 'Create organization', exact: true }).click();
    await expect(orgsTable.getByText('Acme', { exact: true }).first()).toBeVisible();
    await expect(orgsTable.getByText('Waiting for its first admin').first()).toBeVisible();
    await shots(operator, info, 'operator-orgs', () => expect(operator.getByTestId('admin-orgs').getByText('Acme').first()).toBeVisible());

    // Only the named first admin sees it; they sign revision 1 in this browser.
    await founder.page.goto(f.base + '/desktop/orgs');
    const genesis = founder.page.getByTestId('org-genesis');
    await expect(genesis).toContainText('Acme is waiting for its first admin list');
    await shots(founder.page, info, 'genesis', () => expect(founder.page.getByTestId('org-genesis')).toBeVisible());
    await genesis.getByRole('button', { name: 'Sign as first admin', exact: true }).click();
    await signed(founder.page, founder, founder.page.getByRole('link', { name: /Acme/ }));
    const orgs = ok(await f.api('/relay/orgs', 'GET', undefined, founder.cookie), 'Founder orgs').orgs;
    const orgId: string = orgs.find((o: any) => o.name === 'Acme').id;
    expect(orgs.find((o: any) => o.id === orgId)).toMatchObject({ role: 'admin', state: 'active', rosterRevision: 1 });
    const outsider = ok(await f.api('/relay/orgs', 'GET', undefined, member.cookie), 'Member orgs before the invitation');
    expect(outsider.orgs).toEqual([]);

    // The founder invites the member; both sides compare safety codes.
    const invite = async (account: Account, role: 'Member' | 'Admin') => {
      await founder.page.goto(`${f.base}/desktop/orgs/${orgId}?tab=members`);
      const form = founder.page.getByTestId('org-invite-form');
      await form.getByLabel('Username or email', { exact: true }).fill(account.username!);
      await form.getByRole('radio', { name: role, exact: true }).click();
      await form.getByRole('button', { name: 'Invite', exact: true }).click();
      await expect(founder.page.locator(`[data-testid="org-invitation-row"][data-login="${account.username}"]`)).toContainText('Waiting for them to accept');
      await account.page.goto(f.base + '/desktop/orgs');
      const card = account.page.getByTestId('org-invitation');
      await expect(card).toContainText('org-founder invited you to Acme');
      // The code shown is the founder's, computed in the invitee's browser from the key the relay sent.
      await expect(card.locator('.signed-share-code-confirmation code')).toHaveText(founder.code);
      if (role === 'Member') await shots(account.page, info, 'invitation', () => expect(account.page.getByTestId('org-invitation')).toBeVisible());
      await card.getByRole('button', { name: 'They match, confirm', exact: true }).click();
      // Accepted and pinned; the invitee joins once an admin has checked their code.
      await signed(account.page, account, card.locator('[data-state="accepted"]'));
      await founder.page.reload();
      const row = founder.page.locator(`[data-testid="org-invitation-row"][data-login="${account.username}"]`);
      await expect(row).toContainText('Accepted, waiting for you');
      await expect(row.locator('.signed-share-code-confirmation code')).toHaveText(account.code);
      if (role === 'Member') await shots(founder.page, info, 'approve-invitation', () => expect(founder.page.locator('[data-testid="org-invitation-row"]').first()).toBeVisible());
      await row.getByRole('button', { name: 'They match, confirm', exact: true }).click();
      await signed(founder.page, founder, founder.page.locator(`[data-testid="org-member"][data-member="${account.username}"]`));
      await account.page.reload();
      await expect(account.page.getByRole('link', { name: /Acme/ })).toBeVisible();
      await expect(account.page.getByTestId('org-invitation')).toHaveCount(0);
    };
    await invite(member, 'Member');
    await invite(second, 'Admin');
    // The invited admin was promoted by a roster revision the founder signed.
    await expect.poll(async () => ok(await f.api(`/relay/orgs/${orgId}/state`, 'GET', undefined, founder.cookie), 'State').rosters.length).toBe(2);
    let state = ok(await f.api(`/relay/orgs/${orgId}/state`, 'GET', undefined, founder.cookie), 'State after promotion');
    expect(state.rosters[1].admins.map((a: any) => a.accountKeyId).sort()).toEqual([founder.accountKeyId, second.accountKeyId].sort());
    expect(state.rosters[1].signerAccountKeyId).toBe(founder.accountKeyId);

    // The second admin creates a project and adds the member as a contributor.
    await second.page.goto(`${f.base}/desktop/orgs/${orgId}`);
    await second.page.getByRole('button', { name: 'New project', exact: true }).click();
    const dialog = second.page.getByRole('dialog', { name: 'New project' });
    await dialog.getByLabel('Project name', { exact: true }).fill('Web');
    await dialog.getByRole('button', { name: 'Create', exact: true }).click();
    const project = second.page.locator('[data-testid="org-project"][data-project="Web"]');
    await expect(project).toBeVisible();
    const add = project.getByTestId('add-project-member');
    await selectControl(second.page, add.getByRole('combobox', { name: 'Member to add to Web' }).or(add.locator('button[aria-haspopup="listbox"]')).first(), { label: 'org-member' });
    await add.getByRole('radio', { name: 'Contributor', exact: true }).click();
    await add.getByRole('button', { name: 'Add', exact: true }).click();
    await signed(second.page, second, project.locator('[data-testid="project-member"][data-member="org-member"]'));
    state = ok(await f.api(`/relay/orgs/${orgId}/state`, 'GET', undefined, founder.cookie), 'State with the membership');
    const before = state.memberships.find((c: any) => c.member.accountKeyId === member.accountKeyId);
    expect(before).toMatchObject({ role: 'contributor', signerAccountKeyId: second.accountKeyId, rosterRevision: 2 });

    // The founder removes the second admin, keeping what they added: the member's certificate is signed again.
    await founder.page.goto(`${f.base}/desktop/orgs/${orgId}?tab=members`);
    const openRemoval = async () => {
      await founder.page.getByRole('button', { name: 'More actions for org-second', exact: true }).click();
      await founder.page.getByRole('menuitem', { name: 'Remove as admin…', exact: true }).click();
      await expect(founder.page.getByTestId('remove-admin-dialog')).toBeVisible();
    };
    await openRemoval();
    await expect(founder.page.getByTestId('remove-admin-dialog').getByRole('radio', { name: /Keep them/ })).toBeChecked();
    if (process.env.E2E_SCREENS) {
      await shots(founder.page, info, 'remove-admin', openRemoval);
      // Back at desktop width the page lays out again: open the window once more.
      await founder.page.reload();
      await openRemoval();
    }
    await founder.page.getByTestId('remove-admin-dialog').getByRole('button', { name: 'Remove as admin', exact: true }).click();
    await signed(founder.page, founder, founder.page.locator('[data-testid="org-member"][data-member="org-second"]').getByText('Member', { exact: true }));
    await expect(founder.page.getByTestId('remove-admin-dialog')).toHaveCount(0);
    state = ok(await f.api(`/relay/orgs/${orgId}/state`, 'GET', undefined, founder.cookie), 'State after the removal');
    expect(state.rosters).toHaveLength(3);
    expect(state.rosters[2].admins.map((a: any) => a.accountKeyId)).toEqual([founder.accountKeyId]);
    const after = state.memberships.find((c: any) => c.member.accountKeyId === member.accountKeyId);
    expect(after, 'The kept membership is still delivered: its signer counts').toBeTruthy();
    expect(after).toMatchObject({ role: 'contributor', signerAccountKeyId: founder.accountKeyId, rosterRevision: 2 });
    expect(after.issuedAt).toBeGreaterThan(before.issuedAt);
    const members = ok(await f.api(`/relay/projects/${state.memberships[0].projectId}/members`, 'GET', undefined, founder.cookie), 'Project members');
    expect(members.members.find((m: any) => m.username === 'org-member')).toMatchObject({ signerCurrent: true, role: 'contributor' });

    // The member's view: projects and members, no admin controls; the activity tab is the founder's.
    await member.page.goto(`${f.base}/desktop/orgs/${orgId}`);
    await expect(member.page.locator('[data-testid="org-project"][data-project="Web"]')).toBeVisible();
    await expect(member.page.getByRole('tab')).toHaveText(['Projects', 'Members']);
    await expect(member.page.getByRole('button', { name: 'New project' })).toHaveCount(0);
    await shots(member.page, info, 'member-projects', async () => {
      const web = member.page.locator('[data-testid="org-project"][data-project="Web"]');
      await expect(web).toBeVisible();
      // A single project opens by itself.
      await expect(web.locator('.orgs-project-toggle')).toHaveAttribute('aria-expanded', 'true');
      await expect(web.locator('[data-testid="project-member"]').first()).toBeVisible();
    });
    await founder.page.goto(`${f.base}/desktop/orgs/${orgId}?tab=activity`);
    await expect(founder.page.locator('.orgs-audit')).toContainText('org-founder removed org-second as admin');
    await expect(founder.page.locator('.orgs-audit')).toContainText("org-founder signed org-member's membership of Web again");
    await shots(founder.page, info, 'activity', () => expect(founder.page.locator('.orgs-audit')).toBeVisible());
    await founder.page.goto(`${f.base}/desktop/orgs/${orgId}`);
    await shots(founder.page, info, 'admin-projects', () => expect(founder.page.locator('[data-testid="project-member"]').first()).toBeVisible());
    await founder.page.goto(`${f.base}/desktop/orgs/${orgId}?tab=members`);
    await shots(founder.page, info, 'admin-members', () => expect(founder.page.getByTestId('org-invite-form')).toBeVisible());
    // The frozen banner, as the browser shows it when the relay reports a fork (screenshots only).
    if (process.env.E2E_SCREENS) {
      await founder.page.route(`**/relay/orgs/${orgId}/state`, async (route) => {
        const response = await route.fetch();
        await route.fulfill({ response, json: { ...(await response.json()), state: 'frozen', frozenAtRevision: 3 } });
      });
      await founder.page.goto(`${f.base}/desktop/orgs/${orgId}`);
      await shots(founder.page, info, 'frozen', () => expect(founder.page.getByTestId('org-frozen')).toBeVisible());
      await founder.page.unroute(`**/relay/orgs/${orgId}/state`);
    }
  } finally {
    await f.close();
  }
});
