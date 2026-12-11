import { defineConfig } from '@playwright/test';

// The smoke suite drives a debug build of the real app (Rust backend and all)
// through tauri-driver and WebKitWebDriver: Linux only. Run it with
// `bun run test:smoke`, which builds the app and installs the driver first;
// `e2e/smoke/app.ts` explains how each launch is kept away from real books.
export default defineConfig({
  testDir: 'e2e/smoke',
  testMatch: '*.smoke.ts',
  // One app at a time: each brings its own WebKit and a window.
  workers: 1,
  forbidOnly: !!process.env.CI,
  retries: 0,
  timeout: 90_000,
  expect: { timeout: 15_000 },
  reporter: process.env.CI ? [['github'], ['list']] : 'list',
  outputDir: 'test-results/smoke'
});
