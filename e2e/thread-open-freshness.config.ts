import { defineConfig, devices } from '@playwright/test';

// Owns its real local Relay and bound Supervisor via account-key-fixture.
process.env.PLAYWRIGHT_NO_COPY_PROMPT = '1';
export default defineConfig({
  testDir: '.',
  testMatch: 'thread-open-freshness.spec.ts',
  timeout: 180_000,
  expect: { timeout: 20_000 },
  workers: 1,
  retries: 0,
  reporter: 'list',
  outputDir: '../.scratch/thread-open-freshness/playwright',
  use: { actionTimeout: 15_000, navigationTimeout: 30_000, trace: 'off', screenshot: 'off', video: 'off' },
  projects: [{ name: 'desktop-chromium', use: { ...devices['Desktop Chrome'] } }],
});
