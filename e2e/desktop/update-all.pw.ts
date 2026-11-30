import { expect, test, type Page } from '@playwright/test';
import { hardware, summary } from './fixtures';

const account = {
  id: 'batch-update-test',
  username: 'Alex',
  role: 'user',
  enabled: true,
  createdAt: '2026-10-01T00:00:00Z',
};

interface MockDeviceSpec {
  id: string;
  name: string;
  connected: boolean;
  runningVersion: string;
  latestVersion: string;
  canUpdate: boolean;
  reason?: string;
  legacy404?: boolean;
  runningTurns?: number;
  outcome?: 'succeed' | 'rollback';
}

interface FleetHarness {
  startedOrder: string[];
  maxInFlight: number;
  checkCalls: string[];
  updateCalls: string[];
}

async function setupFleet(
  page: Page,
  options: {
    locale?: 'en' | 'zh-CN';
    pack?: 'classic' | 'plum-pocket' | 'terminal';
    dark?: boolean;
    mobile?: boolean;
    selfDeviceId?: string | null;
    devices: MockDeviceSpec[];
    sharedDevicesWithMe?: Array<Record<string, unknown>>;
    projectDevices?: Array<Record<string, unknown>>;
    /** When true, updates pause at mid-flight phases until released so screenshots show live states. */
    holdPhases?: boolean;
  },
): Promise<{ harness: FleetHarness; advance: (deviceId: string) => void; completeAll: () => void }> {
  const locale = options.locale ?? 'en';
  const pack = options.pack ?? 'classic';
  const dark = options.dark ?? false;
  const host = !options.mobile;

  const harness: FleetHarness = {
    startedOrder: [],
    maxInFlight: 0,
    checkCalls: [],
    updateCalls: [],
  };

  let inFlight = 0;
  const phases = new Map<string, number>(); // 0 = idle, 1 = installing, 2 = 503 restarting, 3 = verifying, 4 = done/rolled-back
  const deviceState = new Map<string, MockDeviceSpec>(
    options.devices.map((d) => [d.id, { ...d }]),
  );

  const advance = (deviceId: string) => {
    const current = phases.get(deviceId) ?? 0;
    const next = current + 1;
    phases.set(deviceId, next);
    if (next >= 4) {
      const spec = deviceState.get(deviceId);
      if (spec && spec.outcome !== 'rollback') {
        spec.runningVersion = spec.latestVersion;
      }
      inFlight = Math.max(0, inFlight - 1);
    }
  };

  const completeAll = () => {
    for (const [id, step] of phases.entries()) {
      if (step > 0 && step < 4) {
        phases.set(id, 4);
        const spec = deviceState.get(id);
        if (spec && spec.outcome !== 'rollback') {
          spec.runningVersion = spec.latestVersion;
        }
        inFlight = Math.max(0, inFlight - 1);
      }
    }
  };

  await page.addInitScript(
    ({ pack, dark, locale, host, selfDeviceId, accountId }) => {
      localStorage.setItem('remote-codex-theme-mode', dark ? 'dark' : 'light');
      localStorage.setItem('pockymoe-theme-preset', pack);
      localStorage.setItem('remote-codex.locale', locale);
      localStorage.setItem('remote-codex-relay-mode', 'true');
      if (selfDeviceId) localStorage.setItem('remote-codex-relay-device-id', selfDeviceId);
      else localStorage.removeItem('remote-codex-relay-device-id');
      localStorage.setItem(
        `pockymoe.onboarding.v1:${JSON.stringify([location.origin, `relay:${accountId}`])}`,
        JSON.stringify({ welcomeDismissed: true, completed: [], resume: {} }),
      );
      if (host) {
        const url = new URL(location.href);
        url.searchParams.set('desktopMockHost', '1');
        history.replaceState(null, '', url);
      }
    },
    { pack, dark, locale, host, selfDeviceId: options.selfDeviceId ?? null, accountId: account.id },
  );

  await page.routeWebSocket(/^ws:\/\/127\.0\.0\.1:\d+\/\?token=/, (socket) =>
    socket.onMessage(() => undefined),
  );
  await page.route('**/src/components/AccountSessionGate.tsx*', (route) =>
    route.fulfill({
      contentType: 'application/javascript',
      body: 'export function AccountSessionGate({children}) { return children; }',
    }),
  );
  await page.route('**/api/auth/session', (route) =>
    route.fulfill({ json: { authenticated: true, authRequired: false, username: 'Alex', mode: 'relay' } }),
  );
  await page.route('**/api/config/runtime', (route) =>
    route.fulfill({ json: { defaultBackend: 'acp', mode: 'relay' } }),
  );
  await page.route('**/relay/auth/session', (route) =>
    route.fulfill({ json: { authenticated: true, user: account } }),
  );
  await page.route('**/relay/portal', (route) =>
    route.fulfill({
      json: {
        user: account,
        devices: options.devices.map((d) => ({
          id: d.id,
          ownerUserId: account.id,
          name: d.name,
          connected: d.connected,
          lastHeartbeatAt: new Date().toISOString(),
        })),
        sharedWithMe: [],
        sharedDevicesWithMe: options.sharedDevicesWithMe ?? [],
        sharedByMe: [],
        projectDevices: options.projectDevices ?? [],
      },
    }),
  );
  await page.route('**/relay/devices/*/healthz', (route) => {
    const id = new URL(route.request().url()).pathname.split('/')[3]!;
    const spec = deviceState.get(id);
    return route.fulfill({
      json: { version: spec?.runningVersion ?? '0.14.9', capabilities: { statsSummary: true } },
    });
  });
  await page.route('**/relay/devices/*/presence', (route) => {
    const id = new URL(route.request().url()).pathname.split('/')[3]!;
    const spec = deviceState.get(id);
    return route.fulfill({ json: { connected: Boolean(spec?.connected) } });
  });
  await page.route('**/relay/devices/*/api/**', async (route) => {
    const url = new URL(route.request().url());
    const deviceId = url.pathname.split('/')[3]!;
    const spec = deviceState.get(deviceId);
    const method = route.request().method();

    if (url.pathname.endsWith('/transport/key')) {
      await route.fulfill({ status: 404, json: { code: 'not_found' } });
      return;
    }

    if (url.pathname.endsWith('/api/version')) {
      await route.fulfill({ json: { name: 'pockymoe', version: spec?.runningVersion ?? '0.11.5' } });
      return;
    }

    if (url.pathname.endsWith('/management/supervisor/check') && method === 'POST') {
      harness.checkCalls.push(deviceId);
      if (spec?.legacy404) {
        await route.fulfill({ status: 404, json: { code: 'not_found', message: 'Not found' } });
        return;
      }
      await route.fulfill({
        json: {
          runningVersion: spec?.runningVersion ?? '0.14.9',
          installedVersion: spec?.runningVersion ?? '0.14.9',
          latestVersion: spec?.latestVersion ?? '0.14.10',
          canUpdate: spec?.canUpdate ?? true,
          ...(spec?.reason ? { reason: spec.reason } : {}),
        },
      });
      return;
    }

    if (url.pathname.endsWith('/management/supervisor/update') && method === 'POST') {
      harness.updateCalls.push(deviceId);
      harness.startedOrder.push(deviceId);
      inFlight += 1;
      harness.maxInFlight = Math.max(harness.maxInFlight, inFlight);
      phases.set(deviceId, 1);
      await route.fulfill({
        status: 202,
        json: {
          runningVersion: spec?.runningVersion ?? '0.14.9',
          installedVersion: spec?.runningVersion ?? '0.14.9',
          latestVersion: spec?.latestVersion ?? '0.14.10',
          canUpdate: true,
          job: { phase: 'preparing', action: 'update', targetVersion: spec?.latestVersion ?? '0.14.10' },
        },
      });
      return;
    }

    if (url.pathname.endsWith('/management/supervisor')) {
      if (spec?.legacy404) {
        await route.fulfill({ status: 404, json: { code: 'not_found', message: 'Not found' } });
        return;
      }
      const step = phases.get(deviceId) ?? 0;
      if (step === 0) {
        // Real Supervisor GET omits latestVersion until POST /check runs.
        await route.fulfill({
          json: {
            runningVersion: spec?.runningVersion ?? '0.14.9',
            installedVersion: spec?.runningVersion ?? '0.14.9',
            canUpdate: spec?.canUpdate ?? true,
            ...(spec?.reason ? { reason: spec.reason } : {}),
          },
        });
        return;
      }

      if (!options.holdPhases && step < 4) {
        phases.set(deviceId, step + 1);
      }
      const activeStep = phases.get(deviceId) ?? step;

      if (spec?.outcome === 'rollback' && activeStep >= 2) {
        if (activeStep === 2 && !options.holdPhases) {
          phases.set(deviceId, 4);
          inFlight = Math.max(0, inFlight - 1);
        }
        await route.fulfill({
          json: {
            runningVersion: spec.runningVersion,
            installedVersion: spec.runningVersion,
            latestVersion: spec.latestVersion,
            canUpdate: true,
            job: {
              phase: 'rolled-back',
              action: 'update',
              targetVersion: spec.latestVersion,
              error: 'Checksum mismatch for release asset',
            },
          },
        });
        return;
      }

      if (activeStep === 1) {
        await route.fulfill({
          json: {
            runningVersion: spec?.runningVersion ?? '0.14.9',
            latestVersion: spec?.latestVersion ?? '0.14.10',
            canUpdate: true,
            job: { phase: 'installing', action: 'update', targetVersion: spec?.latestVersion ?? '0.14.10' },
          },
        });
        return;
      }
      if (activeStep === 2) {
        // Simulate Supervisor restart dropping the relay tunnel with 503.
        await route.fulfill({
          status: 503,
          json: { code: 'device_offline', message: 'Device offline during restart' },
        });
        return;
      }
      if (activeStep === 3) {
        await route.fulfill({
          json: {
            runningVersion: spec?.latestVersion ?? '0.14.10',
            latestVersion: spec?.latestVersion ?? '0.14.10',
            canUpdate: true,
            job: { phase: 'verifying', action: 'update', targetVersion: spec?.latestVersion ?? '0.14.10' },
          },
        });
        return;
      }
      // Step >= 4: verified on new running version!
      if (spec) spec.runningVersion = spec.latestVersion;
      if (!options.holdPhases && step < 4) {
        inFlight = Math.max(0, inFlight - 1);
      }
      await route.fulfill({
        json: {
          runningVersion: spec?.latestVersion ?? '0.14.10',
          installedVersion: spec?.latestVersion ?? '0.14.10',
          latestVersion: spec?.latestVersion ?? '0.14.10',
          canUpdate: true,
          job: { phase: 'completed', action: 'update', targetVersion: spec?.latestVersion ?? '0.14.10' },
        },
      });
      return;
    }

    if (url.pathname.endsWith('/stats/summary')) {
      await route.fulfill({ json: summary((url.searchParams.get('range') as 'today') || 'today', 0) });
      return;
    }
    if (url.pathname.endsWith('/api/workspaces')) {
      await route.fulfill({
        json: [{ id: 'w-0', hostId: 'host', absPath: '/work', label: 'Pockymoe', isFavorite: true, createdAt: new Date().toISOString(), lastOpenedAt: null }],
      });
      return;
    }
    if (url.pathname.endsWith('/device/metrics')) {
      await route.fulfill({ json: hardware(0) });
      return;
    }
    if (url.pathname.endsWith('/api/threads')) {
      const runningCount = spec?.runningTurns ?? 0;
      const threads = Array.from({ length: runningCount }, (_, i) => ({
        id: `t-${deviceId}-${i}`,
        workspaceId: 'w-0',
        title: `Active task ${i + 1}`,
        provider: 'acp',
        agentId: 'codex',
        providerSessionId: null,
        source: 'supervisor',
        model: 'gpt-6.1',
        reasoningEffort: 'high',
        collaborationMode: 'default',
        approvalMode: 'yolo',
        isLoaded: true,
        summaryText: '',
        lastError: null,
        status: 'running',
        isPinned: false,
        createdAt: new Date().toISOString(),
        updatedAt: new Date().toISOString(),
        lastTurnStartedAt: new Date().toISOString(),
        lastTurnCompletedAt: null,
        activeTurnId: `turn-${i}`,
      }));
      await route.fulfill({ json: threads });
      return;
    }
    if (url.pathname.includes('/threads/t-')) {
      await route.fulfill({ json: { thread: { id: 't-0', status: 'running', updatedAt: new Date().toISOString() }, turns: [], pendingRequests: [], pendingSteers: [] } });
      return;
    }
    await route.fulfill({ json: {} });
  });
  await page.route('**/api/plugins*', (route) => route.fulfill({ json: [] }));
  await page.routeWebSocket(/\/relay\/devices\/.*\/ws/, (socket) =>
    socket.onMessage(() => undefined),
  );

  await page.goto(host ? '/desktop/devices?desktopMockHost=1' : '/desktop/devices');
  await expect(page.getByTestId('desktop-devices')).toBeVisible();
  return { harness, advance, completeAll };
}

test('batch update checks versions, confirms with reasons & unticking, enforces concurrency 2 + last-device ordering, isolates failure, and verifies new version', async ({ page }) => {
  const { harness } = await setupFleet(page, {
    locale: 'en',
    selfDeviceId: 'dev-0',
    devices: [
      { id: 'dev-0', name: 'Mac Studio', connected: true, runningVersion: '0.14.9', latestVersion: '0.14.10', canUpdate: true, runningTurns: 2 },
      { id: 'dev-1', name: 'Linux Server', connected: true, runningVersion: '0.14.8', latestVersion: '0.14.10', canUpdate: true },
      { id: 'dev-2', name: 'Build Box', connected: true, runningVersion: '0.14.9', latestVersion: '0.14.10', canUpdate: true, outcome: 'rollback' },
      { id: 'dev-3', name: 'Windows Studio', connected: true, runningVersion: '0.14.9', latestVersion: '0.14.10', canUpdate: true },
      { id: 'dev-4', name: 'Old Mini', connected: true, runningVersion: '0.11.5', latestVersion: '0.14.10', canUpdate: false, legacy404: true },
      { id: 'dev-5', name: 'Source Dev', connected: true, runningVersion: '0.14.9', latestVersion: '0.14.10', canUpdate: false, reason: 'This is a source or unmanaged executable.' },
      { id: 'dev-6', name: 'Already Current', connected: true, runningVersion: '0.14.10', latestVersion: '0.14.10', canUpdate: true },
      { id: 'dev-7', name: 'Offline Laptop', connected: false, runningVersion: '0.14.8', latestVersion: '0.14.10', canUpdate: true },
    ],
    sharedDevicesWithMe: [
      {
        id: 'grant-1',
        scope: 'device',
        ownerUserId: 'alice',
        ownerUsername: 'Alice',
        targetUserId: account.id,
        targetUsername: account.username,
        deviceId: 'shared-alice',
        deviceName: 'Alice Mac',
        deviceConnected: true,
        workspaceId: null,
        workspaceLabel: null,
        threadId: null,
        threadTitle: null,
        threadAccess: 'read',
        workspaceAccess: 'none',
        canCreateThreads: false,
        label: null,
        createdAt: '2026-11-01T00:00:00Z',
        expiresAt: null,
        lastAccessedAt: null,
        revokedAt: null,
      },
    ],
    projectDevices: [
      {
        attachmentId: 'att-1',
        deviceId: 'proj-ci',
        deviceName: 'CI Runner',
        deviceConnected: true,
        ownerUsername: 'Bob',
        scope: 'device',
        via: { projectId: 'p1', projectName: 'Web', orgId: 'o1', orgName: 'Acme' },
      },
    ],
  });

  // 1. Header automatically checks real-Supervisor-style GET -> POST /check and shows Update all (4).
  const headerBtn = page.getByRole('button', { name: 'Update all (4)', exact: true });
  await expect(headerBtn).toBeVisible();
  expect(harness.checkCalls.length).toBeGreaterThanOrEqual(4);

  // 2. Open confirmation dialog: verify fresh check, versions, running turns, last-device tag, and non-updatable reasons.
  await headerBtn.click();
  const dialog = page.getByRole('dialog', { name: 'Update online devices', exact: true });
  await expect(dialog).toBeVisible();
  await expect(dialog.getByText('0.14.9 → 0.14.10').first()).toBeVisible();
  await expect(dialog.getByText('0.14.8 → 0.14.10')).toBeVisible();
  await expect(dialog.getByText('2 turns will pause and resume')).toBeVisible();
  await expect(dialog.getByText('Updates last (current connection)')).toBeVisible();

  await expect(dialog.getByText('Offline Laptop')).toBeVisible();
  await expect(dialog.getByText('Alice Mac')).toBeVisible();
  await expect(dialog.getByText(/Shared by Alice/)).toBeVisible();
  await expect(dialog.getByText('CI Runner')).toBeVisible();
  await expect(dialog.getByText(/Web · Acme/)).toBeVisible();
  await expect(dialog.getByText('Old Mini')).toBeVisible();
  await expect(dialog.getByText('Source Dev')).toBeVisible();
  await expect(dialog.getByText('Already Current')).toBeVisible();

  // 3. Untick Windows Studio before confirming.
  const winCheckbox = dialog.locator('label', { hasText: 'Windows Studio' }).getByRole('checkbox');
  await expect(winCheckbox).toBeChecked();
  await winCheckbox.click();
  await expect(winCheckbox).not.toBeChecked();

  const confirmBtn = dialog.getByRole('button', { name: 'Update 3 devices', exact: true });
  await expect(confirmBtn).toBeEnabled();
  await confirmBtn.click();
  await expect(dialog).toHaveCount(0);

  // 4. Wait for the batch to settle: Linux Server + Mac Studio succeed, Build Box fails with rollback reason,
  // Windows Studio is never touched, concurrency <= 2, and Mac Studio (current connection) ran strictly last!
  const summarySection = page.locator('#pd-batch-update-summary');
  await expect(summarySection).toBeVisible();
  await expect(summarySection.getByText('Updated 2 of 3 devices · 1 failed')).toBeVisible({ timeout: 25_000 });

  // Inline card statuses reflect final verified version and failure reason.
  await expect(page.getByRole('article', { name: 'Linux Server', exact: true }).getByText('Updated to 0.14.10')).toBeVisible();
  await expect(page.getByRole('article', { name: 'Mac Studio', exact: true }).getByText('Updated to 0.14.10')).toBeVisible();
  const failedCard = page.getByRole('article', { name: 'Build Box', exact: true });
  await expect(failedCard.getByText('Update failed')).toBeVisible();
  await expect(failedCard.locator('.pd-card-update-error-snippet')).toContainText('Checksum mismatch');

  // Verify execution invariants.
  expect(harness.updateCalls).not.toContain('dev-3');
  expect(harness.maxInFlight).toBeLessThanOrEqual(2);
  expect(harness.startedOrder.at(-1)).toBe('dev-0');
});

test('shows disabled Update all with unavailable reason when all online devices are up to date', async ({ page }) => {
  await setupFleet(page, {
    locale: 'en',
    devices: [
      { id: 'dev-0', name: 'Mac Studio', connected: true, runningVersion: '0.14.10', latestVersion: '0.14.10', canUpdate: true },
      { id: 'dev-1', name: 'Offline Box', connected: false, runningVersion: '0.14.8', latestVersion: '0.14.10', canUpdate: true },
    ],
  });

  const btn = page.getByRole('button', { name: 'Update all', exact: true });
  await expect(btn).toBeVisible();
  await expect(btn).toBeDisabled();

  const unavailableMark = page.locator('.pd-update-all-unavailable .error-mark');
  await expect(unavailableMark).toBeVisible();
  await unavailableMark.click();
  await expect(page.locator('.error-mark-bubble')).toContainText('All online devices are already up to date.');
});

if (process.env.CAPTURE_SHOTS === '1') {
  const shotDir = process.env.DESKTOP_EVIDENCE_DIR ?? '.scratch/shots';
  const packs = ['classic', 'plum-pocket', 'terminal'] as const;
  const modes = [false, true] as const;
  const viewports = [
    { name: 'desktop', width: 1440, height: 900, mobile: false },
    { name: 'phone', width: 390, height: 844, mobile: true },
  ] as const;

  for (const pack of packs) {
    for (const dark of modes) {
      for (const vp of viewports) {
        test(`capture ${pack}-${dark ? 'dark' : 'light'}-${vp.name}`, async ({ page }) => {
          await page.setViewportSize({ width: vp.width, height: vp.height });
          const { harness, advance } = await setupFleet(page, {
            locale: dark ? 'zh-CN' : 'en',
            pack,
            dark,
            mobile: vp.mobile,
            selfDeviceId: 'dev-0',
            holdPhases: true,
            devices: [
              { id: 'dev-0', name: 'Mac Studio', connected: true, runningVersion: '0.14.9', latestVersion: '0.14.10', canUpdate: true, runningTurns: 2 },
              { id: 'dev-1', name: 'Linux Server', connected: true, runningVersion: '0.14.8', latestVersion: '0.14.10', canUpdate: true },
              { id: 'dev-2', name: 'Build Box', connected: true, runningVersion: '0.14.9', latestVersion: '0.14.10', canUpdate: true, outcome: 'rollback' },
              { id: 'dev-3', name: 'Offline Laptop', connected: false, runningVersion: '0.14.8', latestVersion: '0.14.10', canUpdate: true },
            ],
            sharedDevicesWithMe: [
              {
                id: 'grant-1',
                scope: 'device',
                ownerUserId: 'alice',
                ownerUsername: 'Alice',
                targetUserId: account.id,
                targetUsername: account.username,
                deviceId: 'shared-alice',
                deviceName: 'Alice Mac',
                deviceConnected: true,
                workspaceId: null,
                workspaceLabel: null,
                threadId: null,
                threadTitle: null,
                threadAccess: 'read',
                workspaceAccess: 'none',
                canCreateThreads: false,
                label: null,
                createdAt: '2026-11-01T00:00:00Z',
                expiresAt: null,
                lastAccessedAt: null,
                revokedAt: null,
              },
            ],
            projectDevices: [
              {
                attachmentId: 'att-1',
                deviceId: 'proj-ci',
                deviceName: 'CI Runner',
                deviceConnected: true,
                ownerUsername: 'Bob',
                scope: 'device',
                via: { projectId: 'p1', projectName: 'Web', orgId: 'o1', orgName: 'Acme' },
              },
            ],
          });

          const headerBtn = page.locator('.pd-update-all-button.is-available');
          await expect(headerBtn).toBeVisible();
          await headerBtn.click();
          const dialog = page.getByRole('dialog');
          await expect(dialog).toBeVisible();
          await expect(dialog.locator('.pd-batch-list input[type="checkbox"]').first()).toBeChecked();
          const confirmBtn = dialog.locator('.form-dialog-actions .relay-button-primary');
          await expect(confirmBtn).toBeEnabled();
          await page.screenshot({
            path: `${shotDir}/dialog-${pack}-${dark ? 'dark' : 'light'}-${vp.name}.png`,
            animations: 'disabled',
          });

          // Confirm and capture live progress (downloading/restarting + queued last + rolled-back failure).
          await confirmBtn.click();
          await expect(dialog).toHaveCount(0);
          const summaryEl = page.locator('#pd-batch-update-summary');
          await expect(summaryEl).toBeVisible();
          // Wait until both initial concurrency-2 devices have received POST /update before advancing phases.
          await expect.poll(() => harness.updateCalls.includes('dev-1') && harness.updateCalls.includes('dev-2')).toBe(true);
          advance('dev-1');
          advance('dev-2');
          await expect(page.getByRole('article', { name: 'Build Box', exact: true }).locator('.pd-card-update-status.is-failed')).toBeVisible({ timeout: 10_000 });
          await page.screenshot({
            path: `${shotDir}/progress-${pack}-${dark ? 'dark' : 'light'}-${vp.name}.png`,
          });
        });
      }
    }
  }
}
