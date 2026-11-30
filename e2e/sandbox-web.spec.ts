import { test, expect, type Locator, type Page } from '@playwright/test';
import { writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import { browserRequest, fixture, ok, UNLOCK_DIALOG, unlock, type Account, type Fixture } from './helpers/account-key-fixture';
import { FakeDokploy } from './helpers/fake-dokploy';
import { selectControl } from './selectControl';

// Org sandboxes in the Web (issue #194, docs/sandboxes.md#web): a real relay, the
// admin's bound Supervisor as the provisioner with a fake Dokploy that runs the
// sandbox's `pockymoe container-run` as a local process, and three browsers.

// No auth material enters traces, videos or automatic failure screenshots.
test.use({ trace: 'off', video: 'off', screenshot: 'off', actionTimeout: 15_000 });

type Member = Account & { username: string };

/** Wait for `done`; on the way, answer the account-key prompt once if it opens. */
async function signed(page: Page, account: Account, done: Locator, timeout = 30_000) {
  const prompt = page.getByRole('dialog', { name: UNLOCK_DIALOG });
  await expect(prompt.or(done).first()).toBeVisible({ timeout });
  if (await prompt.isVisible()) await unlock(page, account.password);
  await expect(done).toBeVisible({ timeout });
}

/** Wait until `check` holds, answering the account-key prompt whenever it opens. */
async function until(page: Page, account: Account, check: () => Promise<boolean>, timeout = 60_000) {
  const prompt = page.getByRole('dialog', { name: UNLOCK_DIALOG });
  await expect.poll(async () => {
    if (await prompt.isVisible().catch(() => false)) await unlock(page, account.password);
    return check();
  }, { timeout, intervals: [500, 1_000] }).toBe(true);
}

/** A full relay device token anywhere in a response the browser can read. */
const FULL_TOKEN = /rcd_[A-Za-z0-9_-]{20,}/;
function watchTokens(account: Account, leaks: string[]) {
  account.context.on('response', async (response) => {
    const type = response.headers()['content-type'] ?? '';
    if (!/json|text|javascript/.test(type)) return;
    const body = await response.text().catch(() => '');
    if (FULL_TOKEN.test(body)) leaks.push(`${response.request().method()} ${new URL(response.url()).pathname}`);
  });
}

/** Acme: the founder as admin, the others as members (safety codes on both sides), and project Web. */
async function org(f: Fixture, founder: Member, members: Member[]) {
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

  for (const member of members) {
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
  }

  await founder.page.goto(`${f.base}/desktop/orgs/${orgId}`);
  await founder.page.getByRole('button', { name: 'New project', exact: true }).click();
  const dialog = founder.page.getByRole('dialog', { name: 'New project' });
  await dialog.getByLabel('Project name', { exact: true }).fill('Web');
  await dialog.getByRole('button', { name: 'Create', exact: true }).click();
  await expect(founder.page.locator('[data-testid="org-project"][data-project="Web"]')).toBeVisible();
  return orgId;
}

test('org sandboxes: designate, create, finish setup, git, stop/start, reassign fresh, close and delete the data', async ({ browser }, info) => {
  test.skip(info.project.name !== 'desktop-chromium', 'One browser project (focused E2E)');
  test.setTimeout(1_200_000);
  const f = await fixture(browser, info);
  const dokploy = new FakeDokploy(join(f.root, 'dokploy'), f.binary, f.env, (line) => f.logs.push(line), (child) => f.processes.push(child));
  const leaks: string[] = [];
  try {
    await dokploy.start();
    const admin = await f.account('sbx-admin');
    const bob = await f.account('sbx-bob');
    const carol = await f.account('sbx-carol');
    for (const account of [admin, bob, carol]) watchTokens(account, leaks);
    const orgId = await org(f, admin, [bob, carol]);

    // The admin's device, with a sandbox-only Dokploy connection to the fake (a signed owner request).
    const provisioner = await f.device(admin, 1);
    await f.bind(admin, provisioner);
    const connection = ok(await browserRequest(admin.page, `${provisioner.api}/environments/connections/new`, 'PUT', {
      name: 'dokploy-e2e', baseUrl: dokploy.url, apiKey: dokploy.apiKey, dokployEnvironmentId: dokploy.environmentId,
      image: '', storageNode: 'local', allowedRoots: [], allowedEgressHosts: [], cpuLimit: 8, memoryLimitBytes: 16 * 2 ** 30,
      pidsLimit: 4096, nofileLimit: 65536, purposes: ['sandboxes'],
    }), 'Sandbox connection');

    // Designate it in Settings → Isolated environments.
    const page = admin.page;
    await page.goto(`${f.base}/desktop/devices/${provisioner.id}?tab=settings&section=environments`);
    await page.getByRole('button', { name: 'Use for sandboxes of Acme…', exact: true }).click();
    const designate = page.getByRole('dialog', { name: `Use ${connection.name} for sandboxes` });
    await expect(designate.getByTestId('sandbox-designate-lines')).toContainText('Signed device 1 will provision the sandboxes of Acme');
    await designate.getByRole('button', { name: 'Sign and designate', exact: true }).click();
    await until(page, admin, async () => await designate.count() === 0);
    await expect.poll(async () => ok(await f.api(`/relay/orgs/${orgId}/sandboxes`, 'GET', undefined, admin.cookie), 'Sandboxes').provisioner?.deviceId).toBe(provisioner.id);

    // New sandbox for bob, in project Web with view access.
    const tab = `${f.base}/desktop/orgs/${orgId}?tab=sandboxes`;
    await page.goto(tab);
    await expect(page.getByTestId('sandbox-provisioner')).toContainText('Signed device 1');
    await page.getByRole('button', { name: 'New sandbox', exact: true }).click();
    const create = page.getByTestId('sandbox-create-choose');
    await create.getByLabel('Name', { exact: true }).fill('api-bob');
    await selectControl(page, create.getByRole('combobox', { name: 'Assignee' }), { label: 'sbx-bob' });
    await create.getByRole('checkbox', { name: 'Web' }).check();
    // The provisioner is the admin's own device: the image of its runtime version.
    await expect(create.getByLabel(/^Image/)).toHaveValue(/^ghcr\.io\/dufangshi\/pockymoe-sandbox:\d/);
    await create.getByRole('button', { name: 'Review', exact: true }).click();
    await expect(page.getByTestId('sandbox-review-lines')).toContainText('sbx-bob will own sandbox api-bob');
    await page.getByRole('button', { name: 'Sign and create', exact: true }).click();
    await signed(page, admin, page.getByTestId('sandbox-create-progress').getByText('Waiting for sbx-bob to finish setup.'), 60_000);
    await page.getByRole('button', { name: 'Done', exact: true }).click();

    const view = async (cookie = admin.cookie) => ok(await f.api(`/relay/orgs/${orgId}/sandboxes`, 'GET', undefined, cookie), 'Sandboxes').sandboxes.find((s: any) => s.name === 'api-bob');
    const first = await view();
    const sandboxId: string = first.id, deviceId: string = first.deviceId;
    expect(first.record.keepWorkspace).toBe(false);
    // P takes the token from the relay and deploys: the sandbox connects.
    await expect.poll(async () => (await view()).online, { timeout: 120_000, intervals: [1_000, 2_000] }).toBe(true);
    const compose = () => dokploy.bySandbox(Buffer.from(sandboxId, 'base64url').toString('hex'))!;
    expect(compose(), 'P created the Compose resource').toBeTruthy();
    const volumes = dokploy.volumesOf(compose().composeId)!;

    // bob: the bell and his device say Finish setup; the Sandbox tab finishes it.
    await bob.page.goto(`${f.base}/desktop/devices/${deviceId}?tab=sandbox`);
    const panel = bob.page.getByTestId('sandbox-panel');
    await expect(panel.getByTestId('sandbox-setup-notice')).toContainText('Acme assigned you sandbox api-bob.', { timeout: 30_000 });
    await panel.getByTestId('sandbox-finish-setup').click();
    await until(bob.page, bob, async () => (await view()).enrolled);
    const trust = ok(await browserRequest(bob.page, `/relay/devices/${deviceId}/api/transport/trust`), 'Sandbox trust');
    expect(trust).toMatchObject({ bound: true, strict: true, deviceId });
    expect(trust.certificate.accountKeyId).toBe(bob.accountKeyId);

    // bob's sign-ins and git state: identity, then an SSH key.
    await bob.page.reload();
    await expect(panel.getByTestId('sandbox-setup-notice')).toHaveCount(0);
    await expect(panel.getByTestId('sandbox-signins')).toBeVisible();
    const git = panel.getByTestId('sandbox-git-live');
    await expect(git).toBeVisible({ timeout: 30_000 });
    const identity = git.getByTestId('sandbox-git-identity');
    await identity.getByLabel('Name (user.name)').fill('Bob Builder');
    await identity.getByLabel('Email (user.email)').fill('bob@example.test');
    await identity.getByRole('button', { name: 'Save', exact: true }).click();
    await expect(identity.getByRole('status')).toHaveText('Saved');
    await git.getByRole('button', { name: 'Generate SSH key', exact: true }).click();
    await expect(git.getByTestId('sandbox-ssh-key')).toBeVisible({ timeout: 30_000 });
    await expect(git.getByRole('button', { name: 'Copy public key', exact: true })).toBeVisible();
    // Something of bob's in the work volume, to see that a fresh start drops it.
    await writeFile(join(dokploy.volume(volumes.work), 'bob-was-here.txt'), 'uncommitted');

    // The admin stops and starts it from the org's sandbox page.
    await page.goto(`${f.base}/desktop/orgs/${orgId}/sandboxes/${encodeURIComponent(sandboxId)}`);
    const adminPanel = page.getByTestId('sandbox-panel');
    await expect(adminPanel).toHaveAttribute('data-role', 'admin');
    await expect(adminPanel.getByTestId('sandbox-git-summary')).toBeVisible();
    await adminPanel.getByTestId('sandbox-lifecycle').getByRole('button', { name: 'Stop', exact: true }).click();
    await expect.poll(async () => (await view()).providerState, { timeout: 60_000 }).toBe('stopped');
    await expect.poll(async () => (await view()).online, { timeout: 30_000 }).toBe(false);
    await page.reload();
    await adminPanel.getByTestId('sandbox-lifecycle').getByRole('button', { name: 'Start', exact: true }).click();
    await expect.poll(async () => (await view()).providerState, { timeout: 60_000 }).toBe('running');
    await expect.poll(async () => (await view()).online, { timeout: 60_000 }).toBe(true);

    // Reassign to carol, starting fresh (the default).
    await page.reload();
    await adminPanel.getByTestId('sandbox-reassign').click();
    const reassign = page.getByRole('dialog', { name: 'Reassign api-bob' });
    await selectControl(page, reassign.getByRole('combobox', { name: 'New assignee' }), { label: 'sbx-carol' });
    await expect(reassign.getByRole('radio', { name: /Start fresh/ })).toBeChecked();
    await reassign.getByRole('button', { name: 'Review', exact: true }).click();
    await expect(reassign.getByTestId('sandbox-reassign-lines')).toContainText('Repositories are deleted too.');
    await reassign.getByRole('button', { name: 'Sign and reassign', exact: true }).click();
    await signed(page, admin, reassign.getByTestId('sandbox-reassign-done'), 60_000);
    const reassigned = await view();
    expect(reassigned.assignee.userId).toBe(carol.userId);
    expect(reassigned.record).toMatchObject({ revision: 2, keepWorkspace: false });

    // bob has lost the device and the sandbox.
    await expect.poll(async () => (await f.api(`/relay/devices/${deviceId}/api/version`, 'GET', undefined, bob.cookie)).status).not.toBe(200);
    expect(await view(bob.cookie)).toBeUndefined();

    // carol's sandbox restarts with a fresh state and work volume; she finishes setup.
    await expect.poll(async () => { const v = await view(); return v.online && !v.tokenPending; }, { timeout: 120_000, intervals: [1_000, 2_000] }).toBe(true);
    expect(await dokploy.files(volumes.work)).not.toContain('bob-was-here.txt');
    await carol.page.goto(`${f.base}/desktop/devices/${deviceId}?tab=sandbox`);
    const carolPanel = carol.page.getByTestId('sandbox-panel');
    await carolPanel.getByTestId('sandbox-finish-setup').click();
    await until(carol.page, carol, async () => (await view()).enrolled);
    expect(ok(await browserRequest(carol.page, `/relay/devices/${deviceId}/api/transport/trust`), 'Carol trust').certificate.accountKeyId).toBe(carol.accountKeyId);
    // The state volume is new too: no identity of bob's.
    await carol.page.reload();
    await expect(carolPanel.getByTestId('sandbox-git-identity').getByLabel('Name (user.name)')).toHaveValue('', { timeout: 30_000 });
    await writeFile(join(dokploy.volume(volumes.work), 'carol-work.txt'), 'kept');

    // carol closes it: it stops, the data stays.
    await carolPanel.getByTestId('sandbox-delete').click();
    const close = carol.page.getByRole('alertdialog', { name: 'Close sandbox api-bob?' }).or(carol.page.getByRole('dialog', { name: 'Close sandbox api-bob?' })).first();
    await expect(close).toContainText('Its data stays');
    await close.getByRole('button', { name: 'Close', exact: true }).click();
    // Closing signs a revocation with carol's key: her password, if the window has closed.
    await until(carol.page, carol, async () => !!(await view())?.deletedAt);
    // P stopped the container and kept both volumes, and told the relay so.
    await expect.poll(() => dokploy.running.size, { timeout: 60_000 }).toBe(0);
    await expect.poll(async () => (await view()).providerState, { timeout: 60_000 }).toBe('closed');
    expect(await dokploy.files(volumes.work)).toContain('carol-work.txt');
    expect(await dokploy.files(volumes.state)).not.toBeNull();

    // The admin deletes the data.
    await page.goto(`${f.base}/desktop/orgs/${orgId}/sandboxes/${encodeURIComponent(sandboxId)}`);
    await expect(adminPanel.getByTestId('sandbox-state')).toContainText('Closed');
    await adminPanel.getByTestId('sandbox-delete-data').click();
    const confirm = page.getByRole('alertdialog', { name: 'Delete the data of api-bob?' }).or(page.getByRole('dialog', { name: 'Delete the data of api-bob?' })).first();
    await confirm.getByRole('button', { name: 'Delete data', exact: true }).click();
    await until(page, admin, async () => (await dokploy.files(volumes.work)) === null && (await dokploy.files(volumes.state)) === null);
    await expect.poll(async () => (await view()).providerState, { timeout: 60_000 }).toBe('deleted');
    await page.reload();
    await expect(adminPanel.getByTestId('sandbox-state')).toContainText('Deleted');
    await expect(adminPanel.getByTestId('sandbox-delete-data')).toHaveCount(0, { timeout: 30_000 });

    // No browser ever read a device token.
    expect(leaks, 'No full rcd_ token in any browser-visible response').toEqual([]);
  } finally {
    f.events.push(...dokploy.calls.map((call) => `[fake-dokploy] ${call}`));
    await dokploy.close();
    await f.close();
  }
});
