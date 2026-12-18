import type { Page } from '@playwright/test';
import type { TitleBarInfo } from '../src/lib/tauri';
import { DEMO_PAGES } from './demo-pages';
import { expect, mockBackend, test } from './fixtures';

/**
 * Run as the desktop app on Linux would: `isTauri()` holds, plugin calls
 * answer null and every call is recorded with its arguments.
 */
async function desktopShell(page: Page) {
  await page.addInitScript(() => {
    type Invoke = (cmd: string, args: Record<string, unknown>) => Promise<unknown>;
    const internals = (window as unknown as Record<string, { invoke: Invoke }>).__TAURI_INTERNALS__;
    const invoke = internals.invoke;
    const calls: { cmd: string; args: unknown }[] = [];
    Object.assign(window, { isTauri: true, __calls: calls });
    internals.invoke = async (cmd, args) => {
      calls.push({ cmd, args });
      if (cmd.startsWith('plugin:')) return null;
      return invoke(cmd, args);
    };
  });
}

function calls(page: Page, cmd: string) {
  return page.evaluate(
    (cmd) =>
      (window as unknown as { __calls: { cmd: string; args: unknown }[] }).__calls
        .filter((c) => c.cmd === cmd)
        .map((c) => c.args),
    cmd
  );
}

async function open(page: Page, path: string, info: TitleBarInfo, saved?: TitleBarInfo) {
  await mockBackend(page, {
    ...DEMO_PAGES,
    fetch_title_bar: info,
    ...(saved ? { set_title_bar_style: saved } : {})
  });
  await desktopShell(page);
  await page.goto(path);
}

// Linux's WebKitGTK; Playwright's WebKit otherwise reports macOS, which keeps
// its Overlay title bar.
test.use({
  userAgent: 'Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/605.1.15 (KHTML, like Gecko)'
});

const header = (page: Page) => page.locator('header[data-title-bar]');

test('a natively decorated window gets a toolbar without drag or window controls', async ({
  page
}) => {
  await open(page, '/', { configurable: true, style: 'native', current: 'native' });
  await expect(header(page)).toHaveAttribute('data-title-bar', 'toolbar');
  await expect(header(page)).not.toHaveAttribute('data-tauri-drag-region');
  await expect(page.getByRole('button', { name: 'Go back' })).toBeVisible();
  await expect(page.getByRole('button', { name: 'Close' })).toHaveCount(0);
  await expect(page.getByRole('button', { name: 'Minimize' })).toHaveCount(0);
});

test('Spendo’s own title bar drags the window and draws its controls', async ({ page }) => {
  await open(page, '/', { configurable: true, style: 'custom', current: 'custom' });
  await expect(header(page)).toHaveAttribute('data-title-bar', 'custom');
  await expect(header(page)).toHaveAttribute('data-tauri-drag-region', 'true');
  await expect(page.getByRole('button', { name: 'Minimize' })).toBeVisible();
  await expect(page.getByRole('button', { name: 'Close' })).toBeVisible();
});

test('choosing a title bar saves it and offers a restart', async ({ page }) => {
  await open(
    page,
    '/settings',
    { configurable: true, style: 'native', current: 'native' },
    { configurable: true, style: 'custom', current: 'native' }
  );
  const select = page.getByRole('button', { name: 'Title bar' });
  await expect(select).toHaveText('System');
  await expect(page.getByRole('button', { name: 'Restart now' })).toHaveCount(0);

  await select.click();
  await page.getByRole('option', { name: 'Spendo' }).click();
  await expect(select).toHaveText('Spendo');
  expect(await calls(page, 'set_title_bar_style')).toEqual([{ style: 'custom' }]);
  // This window keeps its decorations until then.
  await expect(header(page)).toHaveAttribute('data-title-bar', 'toolbar');

  await page.getByRole('button', { name: 'Restart now' }).click();
  await expect.poll(() => calls(page, 'plugin:process|restart')).toHaveLength(1);
});

test('the title bar setting only shows where it can be changed', async ({ page }) => {
  await open(page, '/settings', { configurable: false, style: 'custom', current: 'custom' });
  await expect(page.getByRole('button', { name: 'Sidebar', exact: true })).toBeVisible();
  await expect(page.getByRole('button', { name: 'Title bar' })).toHaveCount(0);
});
