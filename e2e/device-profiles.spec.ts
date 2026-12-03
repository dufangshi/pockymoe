import { test, expect, type Locator, type Page } from '@playwright/test';
import { mkdir } from 'node:fs/promises';
import { join, resolve } from 'node:path';
import { approveGrant, browserRequest, fixture, ok, shareDialog, unlock, UNLOCK_DIALOG, type Account } from './helpers/account-key-fixture';

// Personal setups on a shared device in the Web (docs/device-profiles.md#web):
// a real relay and a bound Supervisor (fake runtime). The owner shares the whole
// device with Bob, ticking "Their own sign-ins"; Bob opens My setup and sets his
// git identity; Bob's thread carries the chip, and the owner reads the notice
// when prompting it.

// No auth material enters traces, videos or automatic failure screenshots.
test.use({ trace: 'off', video: 'off', screenshot: 'off', actionTimeout: 15_000 });

/** Wait for `done`; on the way, answer the account-key prompt once if it opens. */
async function signed(page: Page, account: Account, done: Locator, timeout = 30_000) {
  const prompt = page.getByRole('dialog', { name: UNLOCK_DIALOG });
  await expect(prompt.or(done).first()).toBeVisible({ timeout });
  if (await prompt.isVisible()) await unlock(page, account.password);
  await expect(done).toBeVisible({ timeout });
}

// Screenshots of one surface in every theme, light and dark, phone and desktop
// width (CLAUDE.md "UI"), only when asked: POCKYMOE_E2E_SCREENS=<dir>.
const SCREENS = process.env.POCKYMOE_E2E_SCREENS ? resolve(process.env.POCKYMOE_E2E_SCREENS) : null;
/** `ready` waits for the surface; `prepare` opens it again when a width change remounted the page. */
async function everyTheme(page: Page, name: string, ready: () => Promise<unknown>, prepare?: () => Promise<void>) {
  if (!SCREENS) return;
  await mkdir(SCREENS, { recursive: true });
  const size = page.viewportSize()!;
  const theme = (id: string) => page.evaluate(value => { localStorage.setItem('pockymoe-theme-preset', value); dispatchEvent(new StorageEvent('storage', { key: 'pockymoe-theme-preset' })); }, id);
  for (const [width, height] of [[1280, 860], [390, 844]] as const) {
    await page.setViewportSize({ width, height });
    await page.waitForTimeout(500);
    if (prepare) await prepare();
    for (const id of ['classic', 'plum-pocket', 'terminal']) {
      await theme(id);
      for (const scheme of ['light', 'dark'] as const) {
        await page.emulateMedia({ colorScheme: scheme });
        await page.waitForTimeout(400);
        await ready();
        await page.screenshot({ path: join(SCREENS, `${name}-${id}-${scheme}-${width}.png`) });
      }
    }
  }
  await theme('classic');
  await page.emulateMedia({ colorScheme: 'light' });
  await page.setViewportSize(size);
  await page.waitForTimeout(500);
  if (prepare) await prepare();
}

test('a person\'s own sign-ins: share, My setup, the thread chip and the owner\'s notice', async ({ browser }, info) => {
  test.setTimeout(SCREENS ? 600_000 : 240_000);
  const f = await fixture(browser, info);
  try {
    const owner = await f.account('profile-owner'), bob = await f.account('profile-bob');
    const d1 = await f.device(owner, 1);
    await f.bind(owner, d1);
    ok(await f.api('/relay/account/preferences', 'PATCH', { requireSafetyCode: false }, owner.cookie), 'Safety-code check off');
    for (const account of [owner, bob]) await account.context.addInitScript(() => localStorage.setItem('remote-codex-theme-mode', 'system'));

    // The owner shares the whole device as a Collaborator who can start threads, with their own sign-ins.
    const dialog = owner.page.getByRole('dialog');
    const ownProfile = dialog.getByTestId('share-own-profile');
    const fill = async () => {
      if (owner.page.viewportSize()!.width >= 640) await shareDialog(owner.page, d1.url);
      else {
        // The phone keeps the thread's tools behind More actions.
        await owner.page.goto(d1.url);
        await owner.page.getByRole('button', { name: 'More actions', exact: true }).click();
        await owner.page.getByRole('button', { name: 'Sharing permissions', exact: true }).click();
        await expect(dialog.getByRole('button', { name: 'Share this thread', exact: true })).toBeVisible();
      }
      await dialog.getByRole('radio', { name: /Whole device/ }).check();
      await dialog.getByRole('radio', { name: 'Collaborator', exact: true }).check();
      await expect(ownProfile).toHaveCount(0);
      await dialog.getByRole('checkbox', { name: /Can create new threads/ }).check();
      await expect(ownProfile.getByRole('checkbox')).toBeEnabled({ timeout: 20_000 });
      await ownProfile.getByRole('checkbox').check();
      await dialog.getByPlaceholder('username or email').fill('profile-bob');
    };
    await fill();
    // A width change remounts the thread page and its window: open it again.
    await everyTheme(owner.page, 'share-dialog', () => expect(ownProfile).toBeVisible(), async () => { if (!await ownProfile.isVisible()) await fill(); });
    await dialog.getByRole('button', { name: 'Share device', exact: true }).click();
    const review = owner.page.getByRole('dialog', { name: 'Review device grant', exact: true });
    await expect(review.getByTestId('grant-review-own-profile')).toHaveText(/Yes\. Not a security boundary\./);
    await expect(review.getByTestId('grant-review-boundary')).toContainText('It is not a security boundary.');
    // Desktop width only: the review waits on the share in flight, which a remount would end.
    if (SCREENS) for (const id of ['classic', 'plum-pocket', 'terminal']) {
      await owner.page.evaluate(value => { localStorage.setItem('pockymoe-theme-preset', value); dispatchEvent(new StorageEvent('storage', { key: 'pockymoe-theme-preset' })); }, id);
      for (const scheme of ['light', 'dark'] as const) {
        await owner.page.emulateMedia({ colorScheme: scheme }); await owner.page.waitForTimeout(400);
        await owner.page.screenshot({ path: join(SCREENS, `grant-review-${id}-${scheme}-1280.png`) });
      }
    }
    await owner.page.evaluate(() => { localStorage.setItem('pockymoe-theme-preset', 'classic'); dispatchEvent(new StorageEvent('storage', { key: 'pockymoe-theme-preset' })); });
    await owner.page.emulateMedia({ colorScheme: 'light' });
    await approveGrant(owner.page, owner.password, true);
    const grant = ok(await browserRequest(owner.page, d1.api + '/transport/grants'), 'Owner grants').grants.find((g: any) => g.grantee.userId === bob.userId);
    expect(grant).toMatchObject({ version: 2, ownProfile: true, scope: 'device', threadAccess: 'control', canCreateThreads: true });
    const row = ok(await f.api('/relay/portal', 'GET', undefined, owner.cookie), 'Owner portal').grantsByMe.find((g: any) => g.targetUserId === bob.userId);
    if (row.acceptanceState === 'pending') ok(await f.api(`/relay/grants/${row.id}/accept`, 'POST', undefined, bob.cookie), 'Bob accepts');

    // Bob: My setup, from the share's details, then his git identity.
    await bob.page.goto(f.base + '/desktop/devices?tab=shared');
    await bob.page.getByRole('button', { name: /Signed device 1/ }).first().click();
    await bob.page.getByTestId('shared-my-setup').click();
    await expect(bob.page).toHaveURL(new RegExp(`/desktop/devices/${d1.id}/setup$`));
    const identity = bob.page.getByTestId('sandbox-git-identity');
    await signed(bob.page, bob, identity, 60_000);
    await expect(bob.page.getByRole('heading', { name: 'My setup on Signed device 1' })).toBeVisible();
    await identity.getByLabel('Name (user.name)').fill('Bob Builder');
    await identity.getByLabel('Email (user.email)').fill('bob@example.test');
    await identity.getByRole('button', { name: 'Save', exact: true }).click();
    await expect(identity.getByRole('status')).toHaveText('Saved');
    const state = ok(await browserRequest(bob.page, d1.api + '/profile/git-state'), 'Bob git state');
    expect(state.identity).toEqual({ name: 'Bob Builder', email: 'bob@example.test' });
    // The owner's own identity is untouched.
    expect(ok(await browserRequest(owner.page, d1.api + '/source-control/git-state'), 'Owner git state').identity.name).not.toBe('Bob Builder');
    await everyTheme(bob.page, 'my-setup', () => bob.page.getByRole('heading', { name: 'My setup on Signed device 1' }).scrollIntoViewIfNeeded());

    // Bob's thread is pinned to his setup and says so.
    const workspace = ok(await browserRequest(bob.page, d1.api + '/workspaces'), 'Workspaces')[0];
    const started = ok(await browserRequest(bob.page, d1.api + '/threads/start', 'POST', { workspaceId: workspace.id, provider: 'acp', agentId: 'codex', model: 'fake', title: 'Bob thread' }), 'Bob starts a thread');
    const thread = started.thread ?? started;
    expect(thread.profileUserId).toBe(bob.userId);
    const url = `${f.base}/devices/${d1.id}/threads/${thread.id}`;
    await bob.page.goto(url);
    await signed(bob.page, bob, bob.page.getByTestId('thread-profile-chip').first());
    await expect(bob.page.getByTestId('thread-profile-chip').first()).toHaveAttribute('aria-label', 'Your sign-ins');

    // The owner may drive it, on Bob's sign-ins, and is told so above the composer.
    await owner.page.goto(url);
    const chip = owner.page.getByTestId('thread-profile-chip').first();
    await signed(owner.page, owner, chip);
    await expect(chip).toHaveAttribute('aria-label', "profile-bob's sign-ins");
    await expect(owner.page.getByTestId('composer-notice')).toHaveText("You are prompting profile-bob's thread; it runs on profile-bob's sign-ins.");
    await everyTheme(owner.page, 'thread-owner', () => expect(owner.page.getByTestId('composer-notice')).toBeVisible());

    // The owner's Access tab lists Bob's setup.
    await owner.page.goto(`${f.base}/desktop/devices/${d1.id}?tab=access`);
    const setup = owner.page.getByTestId('personal-setup');
    await signed(owner.page, owner, setup, 60_000);
    await expect(setup).toHaveAttribute('data-user', bob.userId);
    await expect(setup).toContainText('Active');
    await everyTheme(owner.page, 'personal-setups', () => expect(owner.page.getByTestId('personal-setups')).toBeVisible());
  } finally {
    await f.close();
  }
});
