import { expect, test, type Page } from '@playwright/test';
import { mkdirSync } from 'node:fs';
import { seed } from './fixtures';

const shotsDir = process.env.SETTINGS_SHOTS_DIR || '';
const captureOnly = process.env.SETTINGS_CAPTURE_ONLY === '1';

const MOCK_SOURCE_CONTROL = {
  hosts: [
    { host: 'github.com', kind: 'github', enabled: true, hasToken: false, authenticated: true },
    { host: 'gitlab.company.com', kind: 'gitlab', enabled: true, hasToken: true, authenticated: true },
    { host: 'git.internal.dev', kind: 'forgejo', enabled: false, hasToken: false, authenticated: false },
  ],
  writingInstructions: 'Keep PR titles concise and in imperative mood.',
  generation: { source: 'auto' },
  review: {
    removeAgentCredits: true,
    guideInstructions: 'Focus on security boundaries first.',
    guideWorkspaceInstructions: {},
    guideSource: 'auto',
    guideModel: '',
  },
};

const MOCK_PLUGINS = [
  {
    id: 'remote-codex.terminal',
    name: 'Terminal',
    description: 'Interactive terminal',
    enabled: true,
    defaultEnabled: true,
    source: 'builtin',
    capabilities: { artifactTypes: [], threadPanels: [{ id: 'terminal', kind: 'terminal' }] },
  },
  {
    id: 'plane.sync',
    name: 'Plane',
    description: 'Sync work items and comments with Plane',
    enabled: false,
    source: 'builtin',
    capabilities: { artifactTypes: [], threadPanels: [] },
  },
];

async function prepareSettings(page: Page, pack: string, dark: boolean, host: boolean) {
  await page.addInitScript(() => {
    localStorage.setItem(
      `pockymoe.onboarding.v1:${JSON.stringify([location.origin, 'relay:devices-test'])}`,
      JSON.stringify({ welcomeDismissed: true, completed: [], resume: {} }),
    );
    localStorage.setItem('remote-codex-relay-device-id', 'device-0');
  });
  await seed(page, pack, dark, false, false, host);

  await page.route('**/relay/account/preferences', route =>
    route.fulfill({ json: { sendShortcut: 'ctrlEnter', showReasoningSummaries: true } }),
  );
  await page.route('**/relay/account/notification-settings', route =>
    route.fulfill({ json: { scope: 'selected', devices: [{ deviceId: 'device-0', name: 'MacBook Pro' }], workspaces: [] } }),
  );
  await page.route('**/relay/account/notifications*', route => route.fulfill({ json: { enabled: false, supported: false } }));
  await page.route('**/relay/devices/device-0/api/plugins*', route => route.fulfill({ json: MOCK_PLUGINS }));
  await page.route('**/relay/devices/device-0/api/config/agent-isolation', route =>
    route.fulfill({ json: { device: true, workspaces: {} } }),
  );
  await page.route('**/relay/devices/device-0/api/source-control/settings', async route => {
    if (route.request().method() === 'PUT') {
      const patch = route.request().postDataJSON() as Record<string, unknown>;
      await route.fulfill({ json: { ...MOCK_SOURCE_CONTROL, ...patch } });
      return;
    }
    await route.fulfill({ json: MOCK_SOURCE_CONTROL });
  });
  await page.route('**/relay/devices/device-0/api/source-control/scan', route =>
    route.fulfill({ json: MOCK_SOURCE_CONTROL }),
  );
  await page.route('**/relay/devices/device-0/api/harness-resources/settings', route =>
    route.fulfill({ json: { idleReleaseMinutes: 10, maxLoadedThreads: 12, maxHarnessMemoryBytes: 4 * 2 ** 30 } }),
  );
  await page.route('**/relay/devices/device-0/api/context-inspection/settings', route =>
    route.fulfill({ json: { enabled: true } }),
  );
  await page.route('**/relay/devices/device-0/api/storage/overview*', route =>
    route.fulfill({ json: { deviceName: 'MacBook Pro', scan: null, job: null } }),
  );
  await page.route('**/relay/devices/device-0/api/storage/settings', route =>
    route.fulfill({ json: { retentionDays: 30, commandOutput: true, commandText: 'keep', commandTextChars: 512, fileDiffs: false } }),
  );
  await page.route('**/relay/devices/device-0/api/config/workspace-settings', route =>
    route.fulfill({ json: { workspaceRoot: '/Users/alex/pockymoe', devHome: '/Users/alex/dev' } }),
  );
  await page.route('**/relay/devices/device-0/api/management/connections*', route =>
    route.fulfill({
      json: {
        deviceId: 'device-0',
        connections: [
          {
            id: 'c-1',
            name: 'OpenAI Prod',
            protocol: 'openai_responses',
            baseUrl: 'https://api.openai.com/v1',
            model: 'gpt-5.4',
            local: true,
            hasApiKey: true,
            revision: 1,
            sources: [{ deviceId: 'device-0', name: 'MacBook Pro' }],
          },
        ],
        bindings: { codex: { connectionId: 'c-1', revision: 1, model: 'gpt-5.4' } },
        harnessProtocols: { codex: ['openai_responses'], claude: ['anthropic'] },
      },
    }),
  );
  await page.route('**/relay/devices/device-0/api/environments', route =>
    route.fulfill({
      json: {
        connections: [],
        environments: [],
        budget: { maxRunning: 3, maxCpu: 8, maxMemoryBytes: 8 * 2 ** 30, reservedCpu: 0, reservedMemoryBytes: 0 },
      },
    }),
  );
  await page.route('**/relay/devices/device-0/api/environment-requests*', route => route.fulfill({ json: [] }));
  await page.route('**/relay/devices/device-0/api/mcp/clients', route =>
    route.fulfill({ json: { endpoint: 'https://relay.example.com/mcp', clients: [], calls: [] } }),
  );
  await page.route('**/relay/devices/device-0/api/management/vscode-tunnel', route =>
    route.fulfill({ json: { supported: true, installed: null, state: 'notInstalled', enabled: false, licenseUrl: 'https://code.visualstudio.com/license', privacyUrl: 'https://privacy.microsoft.com' } }),
  );
}

const go = (page: Page, path: string) =>
  page.evaluate(target => {
    history.pushState({}, '', target);
    dispatchEvent(new PopStateEvent('popstate'));
  }, path);

async function openSettings(page: Page) {
  await page.getByRole('button', { name: /账号菜单/ }).and(page.locator(':visible')).first().click();
  await page.getByRole('menuitem', { name: '设置', exact: true }).click();
  const dialog = page.getByTestId('settingsDialog').or(page.getByTestId('settings-dialog'));
  await expect(dialog).toBeVisible();
  return dialog;
}

for (const pack of ['classic', 'plum-pocket', 'terminal'] as const) {
  test(`${pack}: settings checkbox states, contrast, and panel polish across light/dark and desktop/phone`, async ({ browser }) => {
    test.setTimeout(180_000);
    if (shotsDir) mkdirSync(shotsDir, { recursive: true });

    for (const dark of [false, true]) {
      const mode = dark ? 'dark' : 'light';
      const tag = `${pack}-${mode}`;

      // Desktop 1280x860
      const ctx = await browser.newContext({ viewport: { width: 1280, height: 860 } });
      try {
        const page = await ctx.newPage();
        page.setDefaultTimeout(15_000);
        await prepareSettings(page, pack, dark, true);
        await go(page, '/desktop/devices/device-0');

        const dialog = await openSettings(page);
        if (shotsDir) {
          await dialog.screenshot({ path: `${shotsDir}/account-prefs-${tag}-desktop.png` });
        }

        await dialog.getByRole('tab', { name: /^通知/ }).click();
        await expect(dialog.locator('input[type="radio"]').first()).toBeVisible();
        if (shotsDir) {
          await dialog.screenshot({ path: `${shotsDir}/account-notif-${tag}-desktop.png` });
        }

        await dialog.getByRole('tab', { name: '插件', exact: true }).click();
        await expect(dialog.getByText('Plane').first()).toBeVisible();
        if (shotsDir) {
          await dialog.screenshot({ path: `${shotsDir}/account-plugins-${tag}-desktop.png` });
        }

        await dialog.getByTestId('settings-device-link').click();
        const deviceDialog = page.getByTestId('deviceSettingsDialog');
        await expect(deviceDialog).toBeVisible();
        await expect(deviceDialog.getByRole('button', { name: '替换设备令牌', exact: true })).toBeVisible();
        if (shotsDir) {
          await deviceDialog.screenshot({ path: `${shotsDir}/device-general-${tag}-desktop.png` });
        }

        await deviceDialog.getByRole('tab', { name: '源代码管理', exact: true }).click();
        await expect(deviceDialog.getByRole('button', { name: /github\.com/ })).toBeVisible();
        const reviewCheck = deviceDialog.getByRole('checkbox', { name: /合并时默认去掉智能体署名/ });
        await expect(reviewCheck).toBeVisible();
        if (!captureOnly) {
          // Two-line intro stays visible in every theme (including Plum Pocket).
          await expect(deviceDialog.getByText(/Git 面板中的 PR 浏览与创建/)).toBeVisible();
          await expect(deviceDialog.getByText(/Git 的 push \/ pull 仍使用你本机 Git 自身的凭据/)).toBeVisible();
          await expect(deviceDialog.getByText('gh 登录', { exact: true })).toBeVisible();
          await expect(deviceDialog.getByText('已存令牌', { exact: true })).toBeVisible();
          await expect(deviceDialog.getByText('未登录', { exact: true })).toBeVisible();
          await expect(deviceDialog.getByText(/Forgejo \/ Gitea 需要保存令牌/)).toBeVisible();

          // Selecting gitlab.company.com shows saved secret badge & GitLab PAT link + scope.
          await deviceDialog.getByRole('button', { name: /gitlab\.company\.com/ }).click();
          await expect(deviceDialog.locator('.settings-secret-badge')).toHaveText('已保存');
          const glLink = deviceDialog.getByRole('link', { name: /在 gitlab\.company\.com 创建个人访问令牌/ });
          await expect(glLink).toHaveAttribute('href', 'https://gitlab.company.com/-/user_settings/personal_access_tokens');
          await expect(deviceDialog.getByText(/所需权限：api/)).toBeVisible();

          // Switch back to github.com for consistent screenshots.
          await deviceDialog.getByRole('button', { name: /github\.com/ }).click();
          await expect(deviceDialog.getByRole('link', { name: /在 github\.com 创建细粒度令牌/ })).toHaveAttribute(
            'href',
            'https://github.com/settings/personal-access-tokens/new',
          );

          // Long textarea height & live character counters.
          const writingArea = deviceDialog.locator('.pr-long-textarea').first();
          const areaHeight = await writingArea.evaluate(el => Math.round(el.getBoundingClientRect().height));
          expect(areaHeight).toBeGreaterThanOrEqual(112);
          await expect(deviceDialog.getByText(`${MOCK_SOURCE_CONTROL.writingInstructions.length} / 16,000`)).toBeVisible();
          await expect(deviceDialog.getByText(`${MOCK_SOURCE_CONTROL.review.guideInstructions.length} / 4,000`)).toBeVisible();

          // Verify checked switch is NOT stretched by bare input padding/min-height and has >= 3:1 contrast against panel.
          const metrics = await reviewCheck.evaluate(el => {
            const toRgb = (cssColor: string): [number, number, number] => {
              const canvas = document.createElement('canvas');
              canvas.width = 1;
              canvas.height = 1;
              const ctx = canvas.getContext('2d')!;
              ctx.fillStyle = cssColor;
              ctx.fillRect(0, 0, 1, 1);
              const [r, g, b] = ctx.getImageData(0, 0, 1, 1).data;
              return [r, g, b];
            };
            const lum = ([r, g, b]: [number, number, number]) => {
              const lin = [r, g, b].map(c => {
                const s = c / 255;
                return s <= 0.04045 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4;
              });
              return 0.2126 * lin[0] + 0.7152 * lin[1] + 0.0722 * lin[2];
            };
            const box = el.getBoundingClientRect();
            const cs = getComputedStyle(el);
            const panel = el.closest('.settings-card, .settings-panel') as HTMLElement;
            const bgRgb = toRgb(cs.backgroundColor);
            const panelRgb = toRgb(getComputedStyle(panel).backgroundColor);
            const ratio = (Math.max(lum(bgRgb), lum(panelRgb)) + 0.05) / (Math.min(lum(bgRgb), lum(panelRgb)) + 0.05);
            return {
              w: Math.round(box.width),
              h: Math.round(box.height),
              bg: cs.backgroundColor,
              paddingLeft: parseFloat(cs.paddingLeft),
              checked: (el as HTMLInputElement).checked,
              contrast: Number(ratio.toFixed(2)),
            };
          });
          expect(metrics.checked).toBe(true);
          expect(metrics.paddingLeft).toBe(0);
          expect(metrics.h).toBeLessThanOrEqual(24);
          expect(metrics.w).toBeLessThanOrEqual(38);
          expect(metrics.bg).not.toBe('rgba(0, 0, 0, 0)');
          expect(metrics.contrast).toBeGreaterThanOrEqual(3);
        }
        if (shotsDir) {
          await deviceDialog.screenshot({ path: `${shotsDir}/device-source-top-${tag}-desktop.png` });
          await reviewCheck.scrollIntoViewIfNeeded();
          await deviceDialog.screenshot({ path: `${shotsDir}/device-source-review-${tag}-desktop.png` });
        }

        await deviceDialog.getByRole('tab', { name: '资源', exact: true }).click();
        await expect(deviceDialog.getByTestId('context-inspection-setting')).toBeVisible();
        if (shotsDir) {
          await deviceDialog.screenshot({ path: `${shotsDir}/device-resources-${tag}-desktop.png` });
        }

        await deviceDialog.getByRole('tab', { name: '工作区', exact: true }).click();
        await expect(deviceDialog.getByLabel('开发目录')).toBeVisible();
        if (shotsDir) {
          await deviceDialog.screenshot({ path: `${shotsDir}/device-workspace-${tag}-desktop.png` });
        }

        // Verify all checkbox/radio/switch states inside settings panel AND outside settings panel (regular checkboxes).
        if (!captureOnly) {
          const stateCheck = await deviceDialog.evaluate(root => {
            const panel = root.querySelector('.settings-panel')!;
            const box = document.createElement('div');
            box.id = 'checkbox-state-matrix';
            box.style.cssText = 'display:flex;flex-wrap:wrap;align-items:center;gap:14px;padding:12px;margin-top:12px;border:1px solid var(--theme-border);border-radius:8px;background:var(--theme-panel);';
            const mk = (type: string, label: string, props: Partial<HTMLInputElement>, attrs: Record<string, string> = {}) => {
              const l = document.createElement('label');
              l.style.cssText = 'display:inline-flex;align-items:center;gap:6px;font-size:12px;';
              const i = document.createElement('input');
              i.type = type;
              Object.assign(i, props);
              for (const [k, v] of Object.entries(attrs)) i.setAttribute(k, v);
              l.append(i, document.createTextNode(label));
              return { l, i };
            };
            const u = mk('checkbox', 'Unchecked', { checked: false });
            const c = mk('checkbox', 'Checked', { checked: true });
            const ind = mk('checkbox', 'Indeterminate', { indeterminate: true });
            const dc = mk('checkbox', 'Disabled+Checked', { checked: true, disabled: true });
            const so = mk('checkbox', 'Switch Off', { checked: false }, { 'data-switch': '' });
            const sn = mk('checkbox', 'Switch On', { checked: true }, { 'data-switch': '' });
            const r0 = mk('radio', 'Radio Off', { name: 'm-r', checked: false });
            const r1 = mk('radio', 'Radio On', { name: 'm-r', checked: true });
            box.append(u.l, c.l, ind.l, dc.l, so.l, sn.l, r0.l, r1.l);
            panel.append(box);
            const snap = (el: HTMLInputElement) => {
              const cs = getComputedStyle(el);
              return { bg: cs.backgroundColor, img: cs.backgroundImage, border: cs.borderColor, opacity: Number(cs.opacity), radius: cs.borderRadius };
            };
            return {
              unchecked: snap(u.i),
              checked: snap(c.i),
              indeterminate: snap(ind.i),
              disabledChecked: snap(dc.i),
              switchOff: snap(so.i),
              switchOn: snap(sn.i),
              radioOff: snap(r0.i),
              radioOn: snap(r1.i),
            };
          });
          expect(stateCheck.checked.bg).not.toBe(stateCheck.unchecked.bg);
          expect(stateCheck.indeterminate.bg).not.toBe(stateCheck.unchecked.bg);
          expect(stateCheck.disabledChecked.bg).toBe(stateCheck.checked.bg);
          expect(stateCheck.disabledChecked.opacity).toBeLessThan(0.6);
          expect(stateCheck.switchOn.bg).not.toBe(stateCheck.switchOff.bg);
          // Radio stays round in EVERY theme (including Terminal!)
          expect(stateCheck.radioOn.radius).not.toBe('0px');
          expect(
            stateCheck.radioOn.border !== stateCheck.radioOff.border ||
            stateCheck.radioOn.img !== stateCheck.radioOff.img,
          ).toBe(true);

          if (shotsDir) {
            await deviceDialog.locator('#checkbox-state-matrix').scrollIntoViewIfNeeded();
            await deviceDialog.locator('#checkbox-state-matrix').screenshot({ path: `${shotsDir}/states-${tag}.png` });
          }
        }

        // Also check the Device Page Settings tab itself.
        await page.keyboard.press('Escape');
        await page.keyboard.press('Escape');
        await page.getByRole('tab', { name: '设置', exact: true }).click();
        await expect(page.getByRole('button', { name: '替换设备令牌', exact: true })).toBeVisible();
        if (shotsDir) {
          await page.screenshot({ path: `${shotsDir}/device-page-settings-${tag}-desktop.png` });
        }
      } finally {
        await ctx.close();
      }

      // Phone 390x844
      const phoneCtx = await browser.newContext({ viewport: { width: 390, height: 844 }, hasTouch: true });
      try {
        const page = await phoneCtx.newPage();
        page.setDefaultTimeout(15_000);
        await prepareSettings(page, pack, dark, false);
        await go(page, '/devices/device-0/workspaces');
        const dialog = await openSettings(page);
        if (!captureOnly) {
          const overflow = await dialog.locator('.settings-panel').evaluate(el => el.scrollWidth - el.clientWidth);
          expect(overflow).toBeLessThanOrEqual(1);
        }
        if (shotsDir) {
          await dialog.screenshot({ path: `${shotsDir}/account-prefs-${tag}-phone.png` });
        }
        await dialog.getByTestId('settings-device-link').click();
        const deviceDialog = page.getByTestId('deviceSettingsDialog');
        await expect(deviceDialog).toBeVisible();
        await deviceDialog.getByRole('tab', { name: '源代码管理', exact: true }).click();
        await expect(deviceDialog.getByRole('button', { name: /github\.com/ })).toBeVisible();
        if (!captureOnly) {
          const overflow = await deviceDialog.locator('.settings-panel').evaluate(el => el.scrollWidth - el.clientWidth);
          expect(overflow).toBeLessThanOrEqual(1);
        }
        if (shotsDir) {
          await deviceDialog.screenshot({ path: `${shotsDir}/device-source-${tag}-phone.png` });
        }
      } finally {
        await phoneCtx.close();
      }
    }
  });
}
