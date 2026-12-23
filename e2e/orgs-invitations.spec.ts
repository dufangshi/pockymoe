import { test, expect, type Locator, type Page } from '@playwright/test';
import { fixture, ok, unlock, UNLOCK_DIALOG, type Account } from './helpers/account-key-fixture';

// No auth material enters traces, videos or automatic failure screenshots.
test.use({ trace: 'off', video: 'off', screenshot: 'off', actionTimeout: 15_000 });

async function signed(page: Page, account: Account, done: Locator) {
  const prompt = page.getByRole('dialog', { name: UNLOCK_DIALOG });
  await expect(prompt.or(done).first()).toBeVisible();
  if (await prompt.isVisible()) await unlock(page, account.password);
  await expect(done).toBeVisible();
}

// A member joins by accepting the card beside their avatar, with nothing left
// for the admin; an admin joins once an existing admin signs them on, in one click.
test('org invitations: a member joins by accepting, an admin after one approval', async ({ browser }, info) => {
  test.setTimeout(180_000);
  const f = await fixture(browser, info);
  try {
    const founder = await f.account('inv-founder'), member = await f.account('inv-member'), second = await f.account('inv-second');
    // The relay operator names Acme's first admin.
    const { page: operator } = await f.context();
    await operator.goto(f.base + '/relay-admin?tab=orgs');
    await operator.getByLabel('Username', { exact: true }).fill('sharing-admin');
    await operator.getByLabel('Password', { exact: true }).fill(f.password);
    await operator.getByRole('button', { name: 'Sign in', exact: true }).click();
    await operator.getByTestId('admin-orgs').getByRole('button', { name: 'Create organization', exact: true }).click();
    const create = operator.getByTestId('admin-create-org');
    await create.getByLabel('Name', { exact: true }).fill('Acme');
    await create.getByLabel('First admin', { exact: true }).fill(founder.username);
    await create.getByRole('button', { name: 'Create organization', exact: true }).click();
    await expect(operator.getByTestId('admin-orgs').getByText('Acme', { exact: true }).first()).toBeVisible();

    // The founder is asked beside their avatar too.
    await founder.page.goto(f.base + '/desktop/devices');
    const founderNotice = founder.page.getByTestId('site-inbox-notice');
    await founderNotice.getByRole('button', { name: 'Sign & become admin', exact: true }).click();
    await signed(founder.page, founder, founderNotice.getByRole('link', { name: 'Open organization', exact: true }));
    const orgId: string = ok(await f.api('/relay/orgs', 'GET', undefined, founder.cookie), 'Orgs').orgs[0].id;
    const members = async () => ok(await f.api(`/relay/orgs/${orgId}/members`, 'GET', undefined, founder.cookie), 'Members').members
      .map((m: any) => `${m.username}:${m.role}`).sort();

    for (const [account, role] of [[member, 'member'], [second, 'admin']] as const)
      ok(await f.api(`/relay/orgs/${orgId}/invitations`, 'POST', { login: account.username, role }, founder.cookie), 'Invite');

    await member.page.goto(f.base + '/desktop/devices');
    const notice = member.page.getByTestId('site-inbox-notice');
    await expect(notice).toContainText('inv-founder invited you to join “Acme”');
    await notice.getByRole('button', { name: 'Accept', exact: true }).click();
    await signed(member.page, member, notice.getByRole('link', { name: 'Open organization', exact: true }));
    expect(await members()).toEqual(['inv-founder:admin', 'inv-member:member']);

    await second.page.goto(f.base + '/desktop/devices');
    const adminNotice = second.page.getByTestId('site-inbox-notice');
    await expect(adminNotice).toContainText('Accepting means you agree to become an admin.');
    await adminNotice.getByRole('button', { name: 'Accept', exact: true }).click();
    await signed(second.page, second, adminNotice.getByText('Accepted · waiting for admin approval'));
    expect(await members()).toHaveLength(2);

    // Only that one waits for the founder; the member is news in their history.
    await founder.page.goto(f.base + '/desktop/devices');
    await expect(founderNotice).toContainText('Approve inv-second joining “Acme” as an admin');
    await founderNotice.getByRole('button', { name: 'Approve', exact: true }).click();
    const prompt = founder.page.getByRole('dialog', { name: UNLOCK_DIALOG });
    await prompt.waitFor({ state: 'visible', timeout: 4_000 }).then(() => unlock(founder.page, founder.password), () => {});
    await expect.poll(members).toEqual(['inv-founder:admin', 'inv-member:member', 'inv-second:admin']);
    const inbox = ok(await f.api('/relay/inbox', 'GET', undefined, founder.cookie), 'Founder inbox');
    expect(inbox.actionableCount).toBe(0);
    expect(inbox.items.find((item: any) => item.status === 'joined')).toMatchObject({ kind: 'org_invite_approve', actorUsername: 'inv-member', unread: true });
  } finally {
    await f.close();
  }
});
