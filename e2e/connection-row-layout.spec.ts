import { expect, test, type Page } from '@playwright/test';

// Settings → Upstreams with synthetic connections and every API read answered here:
// the row layout and the row menu need no Supervisor data.
const models = Array.from({ length: 45 }, (_, i) => ({ id: `lab-model-${i + 1}`, contextWindow: 200000 }));
const connections = [
  { id: 'gw', name: 'Lab Gateway', protocol: 'openai_chat', baseUrl: 'https://gateway.example.test/v1', catalog: { protocols: ['openai_responses', 'anthropic', 'gemini'], models } },
  { id: 'msg', name: 'Lab Messages', protocol: 'anthropic', baseUrl: 'https://messages.example.test:19433', catalog: { protocols: ['openai_chat', 'openai_responses', 'gemini'], models } },
].map((c, i) => ({ ...c, model: `lab-model-${i + 1}`, hasApiKey: true, revision: 'r1', local: true, sources: [] }));

async function openUpstreams(page: Page) {
  await page.addInitScript(() => {
    localStorage.setItem('remote-codex.locale', 'en');
    localStorage.setItem(`pockymoe.onboarding.v1:${JSON.stringify([location.origin, 'local:owner'])}`, JSON.stringify({ welcomeDismissed: true, completed: [] }));
  });
  await page.routeWebSocket(/\/ws(?:\?.*)?$/, socket => {
    socket.send(JSON.stringify({ type: 'supervisor.connected' }));
    socket.onMessage(() => socket.send(JSON.stringify({ type: 'supervisor.pong' })));
  });
  await page.route(/\/api\//, route => {
    const path = new URL(route.request().url()).pathname;
    const answers: Record<string, unknown> = {
      '/api/auth/session': { authenticated: true, authRequired: false, mode: 'local' },
      '/api/config/runtime': { workspaceRoot: '/lab/workspaces' },
      '/api/management/connections': { connections, bindings: {}, deviceId: 'lab-device', catalogAvailable: true, modelPoliciesSupported: true },
      '/api/management/harnesses': [{ id: 'codex', name: 'Codex', base: { installed: true } }],
      '/api/workspaces': [],
      '/api/threads': [],
    };
    return path in answers ? route.fulfill({ json: answers[path] }) : route.fulfill({ status: 404, json: { message: 'not in this test' } });
  });
  await page.goto('/workspaces');
  await page.getByRole('button', { name: 'Open Navigation' }).click();
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  const settings = page.getByTestId('settingsDialog');
  await settings.getByRole('tab', { name: 'Upstreams', exact: true }).click();
  await expect(settings.getByRole('listitem', { name: 'Lab Gateway' })).toBeVisible();
  return settings;
}

test('phone: a row with several formats keeps its line clear of the actions, and Esc closes only its menu', async ({ page }, info) => {
  test.skip(info.project.name !== 'mobile-chromium', 'phone layout');
  const settings = await openUpstreams(page);
  for (const name of ['Lab Gateway', 'Lab Messages']) {
    const row = settings.getByRole('listitem', { name });
    const line = row.getByRole('button', { expanded: false }).first();
    const actions = row.getByTestId('connection-actions');
    // The line ends inside its own box and above or before the actions.
    expect(await line.evaluate(el => el.scrollWidth - el.clientWidth)).toBeLessThanOrEqual(0);
    const [text, buttons] = [(await line.boundingBox())!, (await actions.boundingBox())!];
    expect(text.y + text.height <= buttons.y || text.x + text.width <= buttons.x).toBe(true);
  }
  const more = settings.getByRole('button', { name: 'More actions for Lab Gateway' });
  await more.click();
  const menu = page.getByRole('menu', { name: 'More actions for Lab Gateway' });
  await expect(menu.getByRole('menuitem').first()).toBeFocused();
  await page.keyboard.press('Escape');
  await expect(menu).toHaveCount(0);
  await expect(settings).toBeVisible();
  await expect(more).toBeFocused();
  await page.keyboard.press('Escape');
  await expect(settings).toHaveCount(0);
});

test('wide form: the API format note sits under the API format field', async ({ page }, info) => {
  test.skip(info.project.name !== 'desktop-chromium', 'two-column form');
  const settings = await openUpstreams(page);
  await settings.getByRole('button', { name: 'Add connection', exact: true }).click();
  const format = page.getByRole('combobox', { name: /^API format/ });
  const note = page.locator(`#${await format.getAttribute('aria-describedby')}`);
  const [field, hint] = [(await format.boundingBox())!, (await note.boundingBox())!];
  expect(Math.abs(hint.x - field.x)).toBeLessThan(4);
  expect(hint.y).toBeGreaterThanOrEqual(field.y + field.height - 1);
});

test('removing a connection in use lists what changes and sends exactly that plan', async ({ page }) => {
  const settings = await openUpstreams(page);
  const removed: string[] = [];
  // Real HTTP errors on purpose: the plan has to survive the page's own error parsing.
  await page.route(/\/api\/management\/connections\/gw(\/removal)?(\?.*)?$/, route => {
    const url = new URL(route.request().url());
    const plan = {
      name: 'Lab Gateway', inUse: true, plugins: [], templates: [], moreThreads: 0, impact: 'first',
      dependencies: [{ kind: 'default', harness: 'codex', action: 'restoreNative', signInRequired: true, blocking: true }],
      threads: [{ threadId: 't', title: 'Fix the login page', harness: 'codex', status: 'idle', pinned: false }],
    };
    if (route.request().method() !== 'DELETE') return route.fulfill({ json: plan });
    removed.push(url.search);
    return removed.length === 1
      ? route.fulfill({ status: 409, json: { code: 'impact_changed', message: 'changed', details: { plan: { ...plan, impact: 'second' } } } })
      : route.fulfill({ json: { ok: true } });
  });
  await settings.getByRole('button', { name: 'More actions for Lab Gateway' }).click();
  await page.getByRole('menuitem', { name: 'Remove from this device' }).click();
  const dialog = page.getByRole('dialog', { name: 'Remove connection from this device?' });
  await expect(dialog.getByText('Back to its own default; sign-in needed')).toBeVisible();
  await expect(dialog.getByText('Fix the login page')).toBeVisible();
  await expect(dialog.getByRole('button', { name: 'Cancel' })).toBeFocused();
  const force = dialog.getByRole('button', { name: 'Force remove and restore defaults' });
  await force.click();
  await expect(dialog.getByRole('alert')).toContainText('What uses it changed.');
  await force.click();
  await expect(dialog).toHaveCount(0);
  await expect(settings.getByText('Lab Gateway was removed from this device. Codex needs sign-in.')).toBeVisible();
  expect(removed).toEqual(['?force=true&impact=first', '?force=true&impact=second']);
});
