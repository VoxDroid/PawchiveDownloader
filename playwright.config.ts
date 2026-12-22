import { defineConfig } from '@playwright/test';

// UI_PORT runs a second copy beside one that is running already.
const url = `http://localhost:${process.env.UI_PORT ?? 1420}`;

// The interface runs against its demo backend (src/lib/mock.ts) in a normal
// browser. Set PW_CHANNEL=msedge to use an installed Edge instead of
// Playwright's own Chromium.
export default defineConfig({
  testDir: 'tests/e2e',
  timeout: 60_000,
  retries: process.env.CI ? 1 : 0,
  // Each test has a page of its own, so they can run side by side.
  fullyParallel: true,
  workers: 3,
  reporter: process.env.CI ? [['github'], ['html', { open: 'never' }]] : 'list',
  use: {
    baseURL: url,
    viewport: { width: 1280, height: 800 },
    trace: 'retain-on-failure',
    ...(process.env.PW_CHANNEL ? { channel: process.env.PW_CHANNEL } : {}),
  },
  webServer: {
    command: 'pnpm dev',
    url,
    reuseExistingServer: !process.env.CI,
    timeout: 60_000,
  },
});
