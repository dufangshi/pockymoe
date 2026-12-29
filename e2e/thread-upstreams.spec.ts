import { expect, test } from '@playwright/test';
import { randomUUID } from 'node:crypto';
import { mkdir } from 'node:fs/promises';
import path from 'node:path';

const api = `http://127.0.0.1:${process.env.E2E_API_PORT ?? 8787}`;
const shots = process.env.THREAD_UPSTREAM_SHOTS;

test('thread upstream rail stays vertical and only a model pick changes the source', async ({ page, request }, info) => {
  const mobile = info.project.name.startsWith('mobile');
  await page.setViewportSize(mobile ? { width: 390, height: 844 } : { width: 1344, height: 900 });
  const absPath = path.resolve(process.env.E2E_WORKSPACE_ROOT ?? '.local/e2e-playwright', randomUUID());
  await mkdir(absPath, { recursive: true });
  const workspace = await (await request.post(`${api}/api/workspaces`, { data: { absPath, label: 'Thread upstreams' } })).json();
  const result = await (await request.post(`${api}/api/threads/start`, { data: { workspaceId: workspace.id, provider: 'acp', agentId: 'codex', model: 'gpt-5.4' } })).json();
  const thread = result.thread ?? result;
  const agentIds = ['codex', 'claude', 'acp:codex', 'acp:claude', 'deepseek', 'opencode', 'gemini', 'grok', 'cursor', 'copilot'];
  const longName = '研发平台统一模型服务网关华东01';
  const englishName = 'EngineeringProductionModelGateway-us-02';
  const sources = ['North', 'South', longName, englishName, ...Array.from({ length: 11 }, (_, index) => `Lab ${index + 1}`)];
  const ids = sources.map(() => randomUUID());
  const models = ['gpt-5.4', 'gpt-5.4-mini', 'gpt-5.3-codex'].map((model, index) => ({
    id: model, model, displayName: model, isDefault: !index, description: '', hidden: false, contextWindow: 400000,
    supportedReasoningEfforts: ['low', 'medium', 'high'].map((reasoningEffort) => ({ reasoningEffort, description: '' })), defaultReasoningEffort: 'medium',
    upstream: { id: 'device', kind: 'oauth' },
  }));
  const choices = sources.map((name, index) => ({ ...models[0], id: ids[index], model: `pmthread-${ids[index]}-gpt-5.4`, displayName: `${name} · gpt-5.4`, upstream: { id: ids[index], name, kind: 'connection' } }));
  const patches: string[] = [];
  await page.route('**/api/agent-runtimes/acp/agents*', (route) => route.fulfill({ json: agentIds.map((model) => ({ id: model, model, displayName: model, selectionKind: 'agent', acpAgent: { availability: 'ready' } })) }));
  await page.route(`**/api/threads/${thread.id}/models*`, (route) => route.fulfill({ json: [...models, ...choices] }));
  await page.route(`**/api/threads/${thread.id}/settings`, (route) => {
    const body = route.request().postDataJSON();
    patches.push(body.model);
    return route.fulfill({ json: { ...thread, ...body } });
  });
  await page.route('**/api/management/harnesses', (route) => route.fulfill({ json: [{ id: 'codex', name: 'Codex', base: { installed: true } }] }));
  await page.route('**/api/management/connections', (route) => route.fulfill({ json: {
    connections: sources.slice(0, 3).map((name, index) => ({ id: ids[index], name, model: 'gpt-5.4', protocol: 'openai_responses', revision: 'r1', hasApiKey: true, local: true, sources: [] })),
    bindings: {}, native: { codex: { available: true, active: true, kind: 'oauth' } }, threadSources: { codex: { [ids[0]!]: 'r1' } },
  } }));
  const variants = shots ? ['studio-light', 'studio-dark', 'terminal-light', 'terminal-dark'] : ['studio-light'];
  for (const variant of variants) {
    await page.addInitScript((style) => {
      const [preset, mode] = style.split('-');
      localStorage.setItem('pockymoe-theme-preset', preset!);
      localStorage.setItem('remote-codex-theme-mode', mode!);
      localStorage.setItem('remote-codex.locale', 'en');
      localStorage.setItem(`pockymoe.onboarding.v1:${JSON.stringify([location.origin, 'local:owner'])}`, JSON.stringify({ welcomeDismissed: true, completed: [] }));
    }, variant);
    const start = patches.length;
    await page.goto(`/threads/${thread.id}`);
    await expect(page.locator('html')).toHaveAttribute('data-theme-preset', variant.split('-')[0]!);
    await expect(async () => {
      await page.getByTestId('primary-pane').getByRole('textbox').first().focus();
      await page.getByTestId('composer-model-label').first().click({ timeout: 1000 });
    }).toPass({ timeout: 10000 });
    const rail = page.locator('.model-picker-rail');
    await expect(rail.getByTitle('Native sign-in')).toHaveAttribute('aria-pressed', 'true');
    await expect(rail).toHaveCSS('touch-action', 'pan-y');
    expect(await rail.evaluate((element) => element.scrollWidth <= element.clientWidth && element.scrollHeight > element.clientHeight)).toBe(true);
    const capture = (name: string) => page.locator('.model-picker').screenshot({ path: `${shots}/${info.project.name}-${variant}-${name}.png`, scale: 'css' });
    for (const [name, suffix] of [[englishName, 'us-02'], [longName, '华东01']] as const) {
      const source = rail.getByTitle(name);
      await expect(source.locator('.model-picker-source-name > span:last-child')).toHaveText(suffix);
      await source.click();
      const heading = page.locator('.model-picker-head-name');
      await expect(heading).toHaveText(name);
      expect(await heading.evaluate(element => element.scrollWidth <= element.clientWidth && element.scrollHeight <= element.clientHeight)).toBe(true);
      expect(await rail.evaluate(element => element.scrollWidth <= element.clientWidth)).toBe(true);
    }
    if (shots) await capture('picker');
    await page.locator('.model-picker-swap').click();
    await expect(rail.locator('button')).toHaveCount(agentIds.length - 2);
    expect(await rail.evaluate((element) => element.scrollWidth <= element.clientWidth)).toBe(true);
    await page.locator('.model-picker-swap').click();
    await rail.getByTitle('South').click();
    await expect(page.locator('.model-picker-row')).toHaveCount(1);
    expect(patches.length).toBe(start);
    await page.locator('.model-picker-row').click();
    await expect.poll(() => patches.slice(start)).toEqual([choices[1]!.model]);
    await page.goto('/workspaces');
    await page.getByRole('button', { name: 'Open Navigation' }).click();
    await page.getByRole('button', { name: 'Settings', exact: true }).click();
    await page.getByRole('tab', { name: 'Upstreams', exact: true }).click();
    const row = page.getByRole('listitem', { name: 'Codex', exact: true });
    await row.getByRole('combobox', { name: 'Add upstream' }).click();
    await page.getByRole('option', { name: longName }).click();
    const remove = row.getByRole('button', { name: `Remove ${longName} from thread upstreams` });
    await expect(remove).toBeVisible();
    expect(await row.evaluate(element => element.scrollWidth <= element.clientWidth)).toBe(true);
    if (shots) await row.screenshot({ path: `${shots}/${info.project.name}-${variant}-settings.png`, scale: 'css' });
    await remove.click();
    await expect(row.getByRole('button', { name: 'Save upstreams' })).toBeDisabled();
  }
});
