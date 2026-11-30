import { expect, test, type Page } from '@playwright/test';
import { mkdirSync } from 'node:fs';
import { seed } from './fixtures';

const shotsDir = process.env.HARNESS_ICON_SHOTS || '';

interface SeedThreadSpec {
  id: string;
  title: string;
  agentId: string;
  model: string;
  status: 'idle' | 'running' | 'failed' | 'interrupted';
  unread?: boolean;
  waiting?: boolean;
  parentThreadId?: string;
  rootThreadId?: string;
}

const MIXED_THREADS: SeedThreadSpec[] = [
  { id: 't-ag', title: 'Antigravity orbital planner', agentId: 'antigravity', model: 'gemini-3-pro', status: 'idle' },
  { id: 't-cl', title: 'improve interactive', agentId: 'claude', model: 'claude-sonnet-4-6', status: 'running' },
  { id: 't-cx', title: 'Codex compiler pass', agentId: 'codex', model: 'gpt-5.4', status: 'idle', unread: true },
  { id: 't-ds', title: '联网深度查找一下社会研究与资料汇总', agentId: 'deepseek', model: 'deepseek-r2', status: 'idle' },
  { id: 't-ds-child', title: 'Qwen subagent draft', agentId: 'qwen', model: 'qwen-3-coder', status: 'running', parentThreadId: 't-ds', rootThreadId: 't-ds' },
  { id: 't-qw', title: 'Qwen very long workspace thread title that must truncate cleanly before shrinking the tile', agentId: 'qwen', model: 'qwen-3-coder', status: 'idle' },
  { id: 't-km', title: 'Kimi night review', agentId: 'kimi', model: 'kimi-k2', status: 'interrupted' },
  { id: 't-gm', title: 'Gemini layout check', agentId: 'gemini', model: 'gemini-2.5-pro', status: 'failed' },
  { id: 't-uk', title: 'Custom harness fallback', agentId: 'custom-bot', model: 'custom-1', status: 'idle' },
];

const MOCK_ACP_AGENTS = [
  { id: 'antigravity', model: 'antigravity', displayName: 'Antigravity', isDefault: true, hidden: false, description: '', supportedReasoningEfforts: [{ reasoningEffort: 'medium', description: 'Medium' }, { reasoningEffort: 'high', description: 'High' }], defaultReasoningEffort: 'high', acpAgent: { id: 'antigravity', name: 'Antigravity', availability: 'ready' } },
  { id: 'claude', model: 'claude', displayName: 'Claude Code', isDefault: false, hidden: false, description: '', supportedReasoningEfforts: [], acpAgent: { id: 'claude', name: 'Claude Code', availability: 'ready' } },
  { id: 'codex', model: 'codex', displayName: 'Codex', isDefault: false, hidden: false, description: '', supportedReasoningEfforts: [], acpAgent: { id: 'codex', name: 'Codex', availability: 'ready' } },
  { id: 'deepseek', model: 'deepseek', displayName: 'DeepSeek', isDefault: false, hidden: false, description: '', supportedReasoningEfforts: [], acpAgent: { id: 'deepseek', name: 'DeepSeek', availability: 'ready' } },
  { id: 'gemini', model: 'gemini', displayName: 'Gemini CLI', isDefault: false, hidden: false, description: '', supportedReasoningEfforts: [], acpAgent: { id: 'gemini', name: 'Gemini CLI', availability: 'ready' } },
  { id: 'qwen', model: 'qwen', displayName: 'Qwen', isDefault: false, hidden: false, description: '', supportedReasoningEfforts: [], acpAgent: { id: 'qwen', name: 'Qwen', availability: 'ready' } },
  { id: 'kimi', model: 'kimi', displayName: 'Kimi', isDefault: false, hidden: false, description: '', supportedReasoningEfforts: [], acpAgent: { id: 'kimi', name: 'Kimi', availability: 'ready' } },
  { id: 'opencode', model: 'opencode', displayName: 'OpenCode', isDefault: false, hidden: false, description: '', supportedReasoningEfforts: [], acpAgent: { id: 'opencode', name: 'OpenCode', availability: 'ready' } },
];

const MOCK_MODELS = [
  { id: 'gemini-3-pro', model: 'gemini-3-pro', displayName: 'Gemini 3 Pro', isDefault: true, hidden: false, description: 'Flagship reasoning model', supportedReasoningEfforts: [{ reasoningEffort: 'low', description: 'Low' }, { reasoningEffort: 'medium', description: 'Medium' }, { reasoningEffort: 'high', description: 'High' }], defaultReasoningEffort: 'high' },
  { id: 'gemini-3-flash', model: 'gemini-3-flash', displayName: 'Gemini 3 Flash', isDefault: false, hidden: false, description: 'Fast model', supportedReasoningEfforts: [{ reasoningEffort: 'low', description: 'Low' }, { reasoningEffort: 'medium', description: 'Medium' }], defaultReasoningEffort: 'medium' },
];

async function setupMixedWorkbench(
  page: Page,
  { pack = 'classic', dark = false, phoneDockOff = false, host = true }: { pack?: string; dark?: boolean; phoneDockOff?: boolean; host?: boolean } = {},
) {
  const now = Date.now();
  const rootSpecs = MIXED_THREADS.filter(t => !t.rootThreadId);
  const threadDtos = MIXED_THREADS.map((spec, index) => ({
    id: spec.id,
    workspaceId: 'w-0',
    title: spec.title,
    provider: 'acp',
    agentId: spec.agentId,
    providerSessionId: null,
    source: 'supervisor',
    model: spec.model,
    reasoningEffort: 'high',
    collaborationMode: 'default',
    approvalMode: 'yolo',
    isLoaded: true,
    summaryText: '',
    lastError: spec.status === 'failed' ? 'Tool exited with code 1' : null,
    status: spec.status,
    isPinned: false,
    parentThreadId: spec.parentThreadId ?? null,
    rootThreadId: spec.rootThreadId ?? null,
    createdAt: new Date(now - (MIXED_THREADS.length - index) * 600_000).toISOString(),
    updatedAt: new Date(now - index * 30_000).toISOString(),
    lastTurnStartedAt: spec.status === 'running' ? new Date(now - 90_000).toISOString() : null,
    lastTurnCompletedAt: spec.unread ? new Date(now - 5_000).toISOString() : new Date(now - 3_600_000).toISOString(),
    activeTurnId: spec.status === 'running' ? `turn-${spec.id}` : null,
  }));

  const openTabs = rootSpecs.map(spec => ({
    key: `device-0:${spec.id}`,
    title: spec.title,
    subtitle: 'Pockymoe',
    href: `/devices/device-0/threads/${spec.id}`,
    agent: spec.agentId === 'custom-bot' ? 'custom-bot' : spec.agentId,
  }));

  await page.addInitScript(({ phoneDockOff: dockOff }) => {
    const scope = JSON.stringify([location.origin, 'relay:devices-test']);
    localStorage.setItem(`pockymoe.onboarding.v1:${scope}`, JSON.stringify({ welcomeDismissed: true, completed: [], resume: {} }));
    localStorage.setItem('remote-codex-relay-device-id', 'device-0');
    if (dockOff) localStorage.setItem('pockymoe.phoneDock', 'off');
    else localStorage.removeItem('pockymoe.phoneDock');
  }, { phoneDockOff });

  await seed(page, pack, dark, false, false, host);

  // Write open tabs after seed()'s /desktop/devices visit so the device page cannot prune them.
  await page.evaluate((tabs) => {
    localStorage.setItem('pockymoe.open-tabs.v1', JSON.stringify(tabs));
  }, openTabs);

  // Override thread, workbench, activity, and model picker endpoints with mixed harnesses.
  await page.route('**/relay/access*', route => route.fulfill({ json: { kind: 'owner' } }));
  await page.route('**/relay/account/workbench', route => route.fulfill({
    json: {
      threads: rootSpecs.map(spec => ({
        deviceId: 'device-0',
        threadId: spec.id,
        title: spec.title,
        workspaceId: 'w-0',
        workspaceLabel: 'Pockymoe',
        deviceName: 'MacBook Pro',
        favorite: spec.id === 't-ag',
        visitedAt: new Date(now - 120_000).toISOString(),
        readCompletedAt: spec.unread ? new Date(now - 600_000).toISOString() : new Date(now).toISOString(),
      })),
      notifications: [],
    },
  }));
  await page.route('**/relay/devices/device-0/api/threads', route => route.fulfill({ json: threadDtos }));
  await page.route('**/relay/devices/device-0/api/threads?*', route => route.fulfill({ json: threadDtos }));
  await page.route('**/relay/devices/device-0/api/thread-activity*', route => route.fulfill({
    json: {
      since: new Date(now - 86_400_000).toISOString(),
      hours: 24,
      threads: rootSpecs.map((spec, i) => ({
        threadId: spec.id,
        turns: 14 + i * 7,
        activeMs: (i + 1) * 900_000,
        totalMs: (i + 2) * 1_800_000,
        hourlyMs: Array.from({ length: 24 }, (_, h) => ((h + i) % 5 === 0 ? 600_000 : 120_000)),
        tokenUsage: { totalTokens: 45_000 + i * 12_000, inputTokens: 30_000, cachedInputTokens: 8_000, outputTokens: 15_000, reasoningOutputTokens: 0 },
        pricePartial: false,
      })),
    },
  }));
  await page.route(/\/relay\/devices\/device-0\/api\/threads\/([^/?]+)(\?.*)?$/, async route => {
    const id = route.request().url().match(/\/api\/threads\/([^/?]+)/)?.[1] ?? 't-ag';
    const spec = MIXED_THREADS.find(t => t.id === id) ?? MIXED_THREADS[0]!;
    const dto = threadDtos.find(t => t.id === spec.id) ?? threadDtos[0]!;
    await route.fulfill({
      json: {
        workspace: { id: 'w-0', hostId: 'host', absPath: '/fixture/pockymoe', label: 'Pockymoe', isFavorite: true, createdAt: new Date(now - 86_400_000).toISOString(), lastOpenedAt: null },
        thread: dto,
        turns: [
          {
            id: 'turn-1',
            threadId: dto.id,
            status: 'completed',
            startedAt: new Date(now - 180_000).toISOString(),
            completedAt: new Date(now - 120_000).toISOString(),
            items: [
              { id: 'u-1', kind: 'userMessage', text: 'Inspect the harness icon tiles in Classic, Terminal, and Plum Pocket.' },
              { id: 'a-1', kind: 'agentMessage', text: 'All harness tiles are rendered crisp at 16px in tabs and aligned with their titles.' },
            ],
          },
        ],
        totalTurnCount: 1,
        pendingRequests: spec.waiting ? [{ id: 'req-wait', kind: 'requestUserInput', title: 'Confirm plan', description: 'Ready to continue?' }] : [],
        pendingSteers: [],
      },
    });
  });
  await page.route('**/api/threads/*/capabilities*', route => route.fulfill({
    json: {
      availability: 'available',
      effectiveCapabilities: {
        controls: { modelSelection: true, reasoningEffort: true },
        turns: {},
        sessions: {},
        branching: {},
        management: {},
        usage: {},
      },
    },
  }));
  await page.route('**/api/threads/*/models*', route => route.fulfill({ json: MOCK_MODELS }));
  await page.route('**/api/threads/*/environment*', route => route.fulfill({ json: { environment: null } }));
  await page.route('**/api/threads/*/checkpoints*', route => route.fulfill({ json: { turns: [] } }));
  await page.route('**/api/threads/*/git/status*', route => route.fulfill({ json: { workingCopies: [] } }));
  await page.route('**/api/threads/*/pull-requests*', route => route.fulfill({ json: { links: [] } }));
  await page.route('**/api/threads/*/source-control/*', route => route.fulfill({ json: { state: {} } }));
  await page.route('**/api/threads/*/plugins*', route => route.fulfill({ json: [] }));
  await page.route('**/api/environment-requests*', route => route.fulfill({ json: [] }));
  await page.route('**/api/agent-runtimes/acp/agents*', route => route.fulfill({ json: MOCK_ACP_AGENTS }));
  await page.route('**/api/agent-runtimes/acp/models*', route => route.fulfill({ json: MOCK_MODELS }));
  await page.route('**/api/config/model-pricing*', route => route.fulfill({ json: { models: {} } }));
}

for (const pack of ['classic', 'terminal', 'plum-pocket'] as const) {
  test(`${pack}: tabs, grouped children, model picker rail, thread map, and phone tab strip show harness icons`, async ({ browser }) => {
    if (shotsDir) mkdirSync(shotsDir, { recursive: true });

    for (const dark of [false, true]) {
      const context = await browser.newContext({ viewport: { width: 1440, height: 960 } });
      const page = await context.newPage();
      try {
      await setupMixedWorkbench(page, { pack, dark, host: true });
      await page.goto('/devices/device-0/threads/t-ag?desktopMockHost=1');

      const tabStrip = page.locator('.matter-thread-tabs:visible').first();
      await expect(tabStrip).toBeVisible();
      await expect(tabStrip.locator('.matter-group-tab')).toHaveCount(8);
      // Wait for live thread list hydration (grouped child toggle + statuses) before inspecting tiles.
      await expect(tabStrip.locator('.matter-group-toggle')).toHaveCount(1);
      await expect(tabStrip.locator('.matter-group-tab > .matter-thread-avatar')).toHaveCount(8);

      // Every tab shows its decorative harness avatar with aria-hidden="true" and non-zero size.
      const avatars = await tabStrip.locator('.matter-group-tab > .matter-thread-avatar').evaluateAll(nodes =>
        nodes.map(el => {
          const rect = el.getBoundingClientRect();
          const style = getComputedStyle(el);
          return {
            agent: el.getAttribute('data-agent'),
            ariaHidden: el.getAttribute('aria-hidden'),
            width: Math.round(rect.width),
            height: Math.round(rect.height),
            avatarVar: style.getPropertyValue('--theme-agent-avatar').trim(),
          };
        }),
      );
      expect(avatars.map(a => a.agent)).toEqual(['antigravity', 'claude', 'codex', 'deepseek', 'qwen', 'kimi', 'gemini', 'custom-bot']);
      for (const item of avatars) {
        expect(item.ariaHidden).toBe('true');
        if (pack === 'plum-pocket') {
          expect(item.width).toBe(20);
          expect(item.height).toBe(20);
        } else {
          expect(item.width).toBe(16);
          expect(item.height).toBe(16);
        }
      }

      // Verify exact art precedence per theme pack.
      const byAgent = Object.fromEntries(avatars.map(a => [a.agent!, a.avatarVar]));
      if (pack === 'classic') {
        expect(byAgent.antigravity).toContain('data:image/svg+xml');
        expect(byAgent.qwen).toContain('data:image/svg+xml');
        expect(byAgent.kimi).toContain('data:image/svg+xml');
        expect(byAgent['custom-bot']).toContain('data:image/svg+xml');
        expect(byAgent.antigravity).not.toBe(byAgent['custom-bot']);
      } else if (pack === 'terminal') {
        expect(byAgent.antigravity).toContain('/themes/terminal/assets/agents/antigravity.svg');
        expect(byAgent.qwen).toContain('/themes/terminal/assets/agents/qwen.svg');
        expect(byAgent.kimi).toContain('/themes/terminal/assets/agents/kimi.svg');
        expect(byAgent['custom-bot']).toContain('/themes/terminal/assets/agents/agent.svg');
      } else {
        expect(byAgent.claude).toContain('/themes/plum-pocket/assets/agents/claude.webp');
        expect(byAgent.antigravity).toContain('/themes/plum-pocket/assets/agents/antigravity.webp');
        expect(byAgent.qwen).toContain('/themes/plum-pocket/assets/agents/qwen.webp');
        expect(byAgent.kimi).toContain('/themes/plum-pocket/assets/agents/kimi.webp');
      }

      // Verify narrow truncating tab keeps full avatar width while its title truncates.
      const truncating = tabStrip.locator('.matter-group-tab', { hasText: 'Qwen very long' });
      const truncMetrics = await truncating.evaluate(tab => {
        const avatar = tab.querySelector<HTMLElement>('.matter-thread-avatar')!.getBoundingClientRect();
        const title = tab.querySelector<HTMLElement>('.matter-tab-title')!;
        return { avatarW: Math.round(avatar.width), avatarH: Math.round(avatar.height), scrollW: title.scrollWidth, clientW: title.clientWidth };
      });
      expect(truncMetrics.avatarW).toBe(pack === 'plum-pocket' ? 20 : 16);
      expect(truncMetrics.avatarH).toBe(pack === 'plum-pocket' ? 20 : 16);
      expect(truncMetrics.scrollW).toBeGreaterThan(truncMetrics.clientW);

      // Verify running tab wears the steady ring + halo in all themes.
      const runningAvatar = tabStrip.locator('.matter-group-tab', { hasText: 'improve interactive' }).locator('.matter-thread-avatar');
      const runningShadow = await runningAvatar.evaluate(el => getComputedStyle(el).boxShadow);
      expect(runningShadow).toContain('2px');
      expect(runningShadow).toContain('4.5px');

      // Hover an inactive tab (Codex) to verify hover visuals in desktop screenshot.
      const hoverTab = tabStrip.locator('.matter-group-tab', { hasText: 'Codex compiler pass' });
      await hoverTab.hover();

      const mode = dark ? 'dark' : 'light';
      if (shotsDir) {
        await page.locator('.matter-tabs-row:visible').first().screenshot({ path: `${shotsDir}/tabs-${pack}-${mode}-1440.png` });
        await page.screenshot({ path: `${shotsDir}/workbench-${pack}-${mode}-1440.png` });
      }

      // Open grouped tab children popup and verify child harness avatars.
      const groupToggle = tabStrip.locator('.matter-group-toggle').first();
      await groupToggle.click();
      const groupMenu = page.locator('#matter-agent-threads');
      await expect(groupMenu).toBeVisible();
      const childAgents = await groupMenu.locator('.matter-thread-avatar').evaluateAll(nodes =>
        nodes.map(el => ({ agent: el.getAttribute('data-agent'), w: Math.round(el.getBoundingClientRect().width) })),
      );
      expect(childAgents.map(c => c.agent)).toEqual(['deepseek', 'qwen']);
      for (const child of childAgents) expect(child.w).toBeGreaterThanOrEqual(16);
      if (shotsDir && pack === 'classic' && !dark) {
        await groupMenu.screenshot({ path: `${shotsDir}/grouped-menu-classic-light.png` });
      }
      await page.keyboard.press('Escape');

      // Expand composer and open the model picker to verify its agent rail.
      const composerInput = page.locator('[role="textbox"]').first();
      await composerInput.click();
      const modelButton = page.getByTestId('composer-model-label');
      await expect(modelButton).toBeVisible();
      await modelButton.click();
      const rail = page.locator('.model-picker-rail');
      await expect(rail).toBeVisible();
      const railButtons = await rail.locator('.model-picker-agent-tab').evaluateAll(buttons =>
        buttons.map(button => {
          const chip = button.querySelector<HTMLElement>('.thread-map-agent')!;
          return {
            label: button.getAttribute('aria-label'),
            agent: chip.getAttribute('data-agent'),
            hasArt: chip.hasAttribute('data-art'),
            avatarVar: getComputedStyle(chip).getPropertyValue('--theme-agent-avatar').trim(),
          };
        }),
      );
      expect(railButtons.length).toBeGreaterThanOrEqual(7);
      for (const btn of railButtons) {
        expect(btn.label).toBeTruthy();
        expect(btn.hasArt).toBe(true);
        expect(btn.avatarVar).toContain('url(');
      }
      if (shotsDir) {
        await page.locator('.model-picker-surface').screenshot({ path: `${shotsDir}/model-picker-${pack}-${mode}.png` });
      }
      await page.keyboard.press('Escape');

      // Open Thread Map and verify mixed harness chips render with data-art.
      await page.goto('/?desktopMockHost=1');
      const map = page.locator('.thread-map[data-presentation="page"]:visible').first();
      await expect(map).toBeVisible();
      await expect(map.locator('.thread-map-agent').first()).toBeVisible();
      await expect.poll(() =>
        map.locator('.thread-map-agent').evaluateAll(chips => chips.length > 0 && chips.every(c => c.hasAttribute('data-art'))),
      ).toBe(true);
      if (shotsDir) {
        await map.screenshot({ path: `${shotsDir}/thread-map-${pack}-${mode}.png` });
      }
      } finally {
        await context.close();
      }

      // Phone width (390px) tab strip (normal phone layout with tabs visible).
      const phoneContext = await browser.newContext({ viewport: { width: 390, height: 844 } });
      const phonePage = await phoneContext.newPage();
      try {
        await setupMixedWorkbench(phonePage, { pack, dark, phoneDockOff: true, host: false });
        await phonePage.goto('/devices/device-0/threads/t-ag');
        const phoneTabs = phonePage.locator('.matter-thread-tabs:visible').first();
        await expect(phoneTabs).toBeVisible();
        await expect(phoneTabs.locator('.matter-group-tab')).toHaveCount(8);
        await expect(phoneTabs.locator('.matter-group-toggle')).toHaveCount(1);
        await expect(phoneTabs.locator('.matter-group-tab > .matter-thread-avatar')).toHaveCount(8);
        const phoneFirstAvatar = await phoneTabs.locator('.matter-group-tab > .matter-thread-avatar').first().boundingBox();
        expect(Math.round(phoneFirstAvatar!.width)).toBe(pack === 'plum-pocket' ? 20 : 16);
        if (shotsDir) {
          const mode = dark ? 'dark' : 'light';
          await phonePage.locator('.matter-tabs-row:visible').first().screenshot({ path: `${shotsDir}/tabs-${pack}-${mode}-phone.png` });
          await phonePage.screenshot({ path: `${shotsDir}/workbench-${pack}-${mode}-phone.png` });
        }
      } finally {
        await phoneContext.close();
      }
    }
  });
}
