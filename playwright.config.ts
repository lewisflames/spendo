import { defineConfig, devices } from '@playwright/test';

// Headless UI checks against the Vite dev server. There is no Rust backend in
// a plain browser, so specs stub IPC through `e2e/fixtures.ts`. WebKit is the
// engine Tauri ships on (WKWebView, WebKitGTK) and the one CI runs; Chromium is
// for systems Playwright's WebKit build doesn't start on.
export default defineConfig({
  testDir: 'e2e',
  fullyParallel: true,
  forbidOnly: !!process.env.CI,
  retries: process.env.CI ? 2 : 0,
  reporter: process.env.CI ? 'github' : 'list',
  use: {
    baseURL: 'http://localhost:5173',
    trace: 'retain-on-failure'
  },
  projects: [
    { name: 'webkit', use: { ...devices['Desktop Safari'] } },
    { name: 'chromium', use: { ...devices['Desktop Chrome'] } }
  ],
  webServer: {
    command: 'bun run dev',
    url: 'http://localhost:5173',
    reuseExistingServer: !process.env.CI
  }
});
