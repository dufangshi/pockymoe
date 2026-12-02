import { expect, test, type Page } from '@playwright/test';

// Settings → Harnesses → Sign in runs the harness's catalog sign-in command in
// a real PTY on the device. The Supervisor under test must point at the fake
// fixtures (never real accounts or tokens):
//   CODEX_COMMAND=$PWD/e2e/fixtures/fake-harness-login.sh
//   CLAUDE_COMMAND=$PWD/e2e/fixtures/fake-claude-login.sh
//   OPENCODE_COMMAND=$PWD/e2e/fixtures/fake-opencode-login.sh
test.skip(
  !process.env.CODEX_COMMAND?.endsWith('fake-harness-login.sh'),
  'needs CODEX_COMMAND=<repo>/e2e/fixtures/fake-harness-login.sh for the Supervisor',
);

async function openHarnesses(page: Page) {
  await page.goto('/workspaces');
  const later = page.getByRole('button', { name: 'Later', exact: true });
  await later.waitFor({ timeout: 3_000 }).catch(() => {});
  if (await later.isVisible()) await later.click();
  const settingsBtn = page.getByRole('button', { name: 'Settings', exact: true });
  if (!(await settingsBtn.isVisible().catch(() => false))) {
    await page.getByRole('button', { name: 'Open Navigation' }).click();
  }
  await settingsBtn.click();
  await page.getByRole('tab', { name: 'Harnesses', exact: true }).click();
}

test('guides Codex device-code sign-in as a card with folded Details, then checks when it ends', async ({ page }) => {
  await openHarnesses(page);
  const start = page.waitForRequest(
    (request) => request.url().endsWith('/api/shells/sign-in') && request.method() === 'POST',
  );
  await page.getByRole('button', { name: 'Sign in to OpenAI Codex' }).click();
  // Only the harness id goes to the device.
  expect((await start).postDataJSON()).toEqual({ agentId: 'codex' });

  const dialog = page.getByRole('dialog', { name: 'Sign in to OpenAI Codex' });
  const openLink = dialog.getByRole('link', { name: 'Open sign-in page' });
  await expect(openLink).toBeVisible();
  await expect(openLink).toHaveAttribute('href', 'https://auth.openai.com/codex/device');
  await expect(openLink).toHaveAttribute('target', '_blank');
  await expect(dialog.getByRole('button', { name: 'Copy link' })).toBeVisible();

  await expect(dialog.getByTestId('harness-sign-in-code')).toHaveText('EG5M-8MQVY');
  await expect(dialog.getByRole('button', { name: 'Copy code' })).toBeVisible();
  await expect(dialog.getByTestId('harness-sign-in-countdown')).toContainText(/Expires in 1[45]:\d\d/);

  // Raw terminal stays folded under Details while the card steps are recognized.
  const detailsToggle = dialog.getByRole('button', { name: /Details/i });
  await expect(detailsToggle).toHaveAttribute('aria-expanded', 'false');
  await expect(dialog.getByTestId('single-shell-terminal')).toHaveCount(0);

  // Expanding Details shows the live terminal; Esc belongs to the program, not the dialog.
  await detailsToggle.click();
  await expect(detailsToggle).toHaveAttribute('aria-expanded', 'true');
  const terminal = dialog.getByTestId('single-shell-terminal');
  await expect(terminal.locator('.xterm-rows')).toContainText('Fake device login (--device-auth)');
  await expect(terminal.locator('.xterm-rows')).toContainText('EG5M-8MQVY');
  await terminal.locator('.xterm').click();
  await page.keyboard.type('confirm-42');
  await page.keyboard.press('Escape');
  await expect(dialog).toBeVisible();
  await page.keyboard.press('Enter');

  // The command exited: the device checked the harness again and shows the success card.
  await expect(dialog.getByTestId('harness-sign-in-success')).toContainText(
    'Signed in to OpenAI Codex',
  );
  await dialog.getByRole('button', { name: 'Done', exact: true }).click();
  await expect(dialog).toBeHidden();
  await expect(page.locator('.settings-harness-row').getByRole('status')).toHaveText('Signed in');
});

test('supports wrapped OAuth URL and Paste/Submit into the PTY for Claude Code', async ({ page }) => {
  test.skip(
    !process.env.CLAUDE_COMMAND?.endsWith('fake-claude-login.sh'),
    'needs CLAUDE_COMMAND=<repo>/e2e/fixtures/fake-claude-login.sh',
  );

  await openHarnesses(page);
  await page.getByRole('button', { name: 'Claude Agent', exact: true }).click();
  await page.getByRole('button', { name: 'Sign in to Claude Agent' }).click();

  const dialog = page.getByRole('dialog', { name: 'Sign in to Claude Agent' });
  const openLink = dialog.getByRole('link', { name: 'Open sign-in page' });
  await expect(openLink).toBeVisible();
  await expect(openLink).toHaveAttribute(
    'href',
    'https://claude.ai/oauth/authorize?code=true&client_id=00000000-e2e-fake&response_type=code&redirect_uri=https%3A%2F%2Fconsole.anthropic.com%2Foauth%2Fcode%2Fcallback&state=fake-state-e2e',
  );

  const input = dialog.getByRole('textbox', { name: 'Paste the code from the browser' });
  await expect(input).toBeVisible();
  await expect(dialog.getByRole('button', { name: 'Paste', exact: true })).toBeVisible();
  await input.fill('fake-e2e-code-42');
  await dialog.getByRole('button', { name: 'Submit', exact: true }).click();

  // The fake Claude script received the code over shell.input and exited cleanly.
  await expect(dialog.getByTestId('harness-sign-in-success')).toContainText(
    'Signed in to Claude Agent',
  );
  // Expanding Details after exit shows the read-only captured log containing the receipt.
  await dialog.getByRole('button', { name: /Details/i }).click();
  await expect(dialog.getByTestId('harness-sign-in-log')).toContainText(
    'Received authorization code: fake-e2e-code-42',
  );
  await dialog.getByRole('button', { name: 'Done', exact: true }).click();
  await expect(dialog).toBeHidden();
});

test('keeps the terminal open as fallback and never promotes untrusted URLs', async ({ page }) => {
  test.skip(
    !process.env.OPENCODE_COMMAND?.endsWith('fake-opencode-login.sh'),
    'needs OPENCODE_COMMAND=<repo>/e2e/fixtures/fake-opencode-login.sh',
  );

  await openHarnesses(page);
  await page.getByRole('button', { name: 'OpenCode', exact: true }).click();
  await page.getByRole('button', { name: 'Sign in to OpenCode' }).click();

  const dialog = page.getByRole('dialog', { name: 'Sign in to OpenCode' });
  await expect(dialog.getByTestId('harness-sign-in-untrusted-warning')).toBeVisible();
  await expect(dialog.getByRole('link', { name: 'Open sign-in page' })).toHaveCount(0);
  // Details opens automatically so the user can inspect the raw terminal.
  const terminal = dialog.getByTestId('single-shell-terminal');
  await expect(terminal.locator('.xterm-rows')).toContainText('http://evil-phish.invalid/login');

  const terminate = page.waitForRequest((request) =>
    /\/api\/shells\/[^/]+\/terminate$/.test(request.url()),
  );
  await dialog.locator('[data-dialog-cancel]').click();
  await terminate;
  await expect(dialog).toBeHidden();
});

test('closing the window ends a sign-in that is still running', async ({ page }) => {
  await openHarnesses(page);
  await page.getByRole('button', { name: 'Sign in to OpenAI Codex' }).click();
  const dialog = page.getByRole('dialog', { name: 'Sign in to OpenAI Codex' });
  await expect(dialog.getByTestId('harness-sign-in-code')).toHaveText('EG5M-8MQVY');
  const terminate = page.waitForRequest((request) =>
    /\/api\/shells\/[^/]+\/terminate$/.test(request.url()),
  );
  await dialog.locator('[data-dialog-cancel]').click();
  await terminate;
  await expect(dialog).toBeHidden();
});

test('renders as a full-screen sheet with >= 40px controls and readable code on a 390px phone', async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await openHarnesses(page);
  await page.getByRole('button', { name: 'Sign in to OpenAI Codex' }).click();

  const dialog = page.getByRole('dialog', { name: 'Sign in to OpenAI Codex' });
  await expect(dialog.getByTestId('harness-sign-in-code')).toHaveText('EG5M-8MQVY');

  const dialogBox = await dialog.boundingBox();
  expect(dialogBox).not.toBeNull();
  expect(dialogBox!.width).toBeGreaterThanOrEqual(389);
  expect(dialogBox!.height).toBeGreaterThanOrEqual(840);

  // Every visible interactive button/link inside the sheet is at least 40px tall.
  const targets = dialog.locator('a:visible, button:visible');
  const count = await targets.count();
  expect(count).toBeGreaterThanOrEqual(5);
  for (let i = 0; i < count; i++) {
    const box = await targets.nth(i).boundingBox();
    expect(box, `control #${i} should have a bounding box`).not.toBeNull();
    expect(box!.height, `control #${i} height`).toBeGreaterThanOrEqual(40);
  }

  // The one-time code is readable without zooming and stays inside the viewport.
  const code = dialog.getByTestId('harness-sign-in-code');
  const codeBox = await code.boundingBox();
  const fontSize = await code.evaluate((el) => parseFloat(getComputedStyle(el).fontSize));
  expect(fontSize).toBeGreaterThanOrEqual(22);
  expect(codeBox!.x + codeBox!.width).toBeLessThanOrEqual(390);

  const terminate = page.waitForRequest((request) =>
    /\/api\/shells\/[^/]+\/terminate$/.test(request.url()),
  );
  await dialog.locator('[data-dialog-cancel]').click();
  await terminate;
  await expect(dialog).toBeHidden();
});
