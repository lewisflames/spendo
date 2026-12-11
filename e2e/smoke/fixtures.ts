import { test as base } from '@playwright/test';
import { App, type LaunchOptions } from './app';

/**
 * `launch` starts the app in a new temporary folder (see `app.ts`); every app
 * a test launched is closed afterwards, with a screenshot and its logs
 * attached when the test failed.
 */
export const test = base.extend<{ launch: (options?: LaunchOptions) => Promise<App> }>({
  // Playwright reads the fixtures a function uses from its first parameter.
  // eslint-disable-next-line no-empty-pattern
  launch: async ({}, use, testInfo) => {
    const apps: App[] = [];
    await use(async (options) => {
      const app = await App.launch(options);
      apps.push(app);
      return app;
    });
    for (const app of apps) {
      if (testInfo.status !== testInfo.expectedStatus) await app.saveArtifacts(testInfo);
      await app.close();
    }
  }
});

export { expect } from '@playwright/test';
