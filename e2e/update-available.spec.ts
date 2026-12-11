import type { Page } from '@playwright/test';
import { type BackendMocks, expect, mockBackend, pnlReport, test } from './fixtures';

const BOOK: BackendMocks = {
  fetch_active_book: { path: '/tmp/test.spendo' },
  fetch_home_data: {
    hasData: true,
    bookGeneration: 0,
    summary: {
      currency: 'EUR',
      totalAccounts: 3,
      totalTransactions: 0,
      earliestDate: null,
      latestDate: null,
      netWorth: 0,
      readOnly: false,
      minWriterVersion: null
    }
  },
  fetch_nav_badges: { dueSchedules: 0, unclearedTransactions: 0 },
  fetch_pnl_report: pnlReport(),
  fetch_pnl_trend: [],
  fetch_net_worth_trend: [],
  fetch_transactions: { transactions: [], total: 0, page: 1, pageSize: 8, totalPages: 1 },
  post_due_schedules: { posted: 0, failed: [] }
};

/** What `plugin:updater|check` answers when a release is newer. */
const UPDATE = {
  rid: 7,
  currentVersion: '0.9.0',
  version: '0.10.0',
  date: '2026-12-01T00:00:00Z',
  body: 'Features\n- Background update checks',
  rawJson: {}
};

/** What a failed background check writes to the log. */
const LOGGED_FAILURE = 'background update check failed';

/**
 * Run as the desktop app would: `isTauri()` holds, so the layout starts the
 * update schedule; `plugin:updater|check` answers `update` (or fails while
 * `setOffline` says so), other plugin calls null, and every call is recorded.
 */
async function desktopShell(page: Page, update: typeof UPDATE) {
  await page.addInitScript(
    ({ update, failure }) => {
      type Invoke = (cmd: string, args: Record<string, unknown>) => Promise<unknown>;
      const internals = (window as unknown as Record<string, { invoke: Invoke }>)
        .__TAURI_INTERNALS__;
      const invoke = internals.invoke;
      const calls: string[] = [];
      const shell = { isTauri: true, __calls: calls, __offline: false };
      const win = Object.assign(window, shell);
      internals.invoke = async (cmd, args) => {
        calls.push(cmd);
        // Told apart from anything else the frontend may log meanwhile.
        if (cmd === 'plugin:log|log' && String(args.message).includes(failure)) calls.push(failure);
        if (cmd === 'plugin:updater|check') {
          if (win.__offline) throw 'error sending request for url';
          return structuredClone(update);
        }
        if (cmd === 'plugin:event|listen') return args.handler;
        if (cmd.startsWith('plugin:')) return null;
        return invoke(cmd, args);
      };
    },
    { update, failure: LOGGED_FAILURE }
  );
}

function callsTo(page: Page, cmd: string): Promise<number> {
  return page.evaluate(
    (cmd) => (window as unknown as { __calls: string[] }).__calls.filter((c) => c === cmd).length,
    cmd
  );
}

function setOffline(page: Page, offline: boolean): Promise<void> {
  return page.evaluate((offline) => {
    Object.assign(window, { __offline: offline });
  }, offline);
}

test('a release found in the background shows in the sidebar and leads to About', async ({
  page
}) => {
  await page.clock.install();
  await mockBackend(page, BOOK);
  await desktopShell(page, UPDATE);
  await page.goto('/');

  const entry = page.getByRole('link', { name: 'Update available' });
  await expect(page.getByRole('link', { name: 'Transactions' })).toBeVisible();
  // Nothing is asked at startup; the check waits a short while.
  expect(await callsTo(page, 'plugin:updater|check')).toBe(0);
  await expect(entry).toHaveCount(0);

  await page.clock.fastForward(20_000);
  await expect(entry).toBeVisible();
  expect(await callsTo(page, 'plugin:updater|check')).toBe(1);

  await entry.click();
  await expect(page).toHaveURL(/\/about#updates$/);
  const card = page.locator('#updates');
  await expect(card.getByText('Version 0.10.0 is available.')).toBeVisible();
  await expect(card.getByRole('button', { name: 'Download & install' })).toBeVisible();
  // Never installed without the user's action.
  expect(await callsTo(page, 'plugin:updater|download_and_install')).toBe(0);
  expect(await callsTo(page, 'plugin:updater|download')).toBe(0);

  // Once a day after that.
  await page.clock.fastForward('23:00:00');
  expect(await callsTo(page, 'plugin:updater|check')).toBe(1);
  await page.clock.fastForward('01:00:00');
  await expect.poll(() => callsTo(page, 'plugin:updater|check')).toBe(2);
});

test('an offline check keeps the update found earlier and retries within the hour', async ({
  page
}) => {
  await page.clock.install();
  await mockBackend(page, BOOK);
  await desktopShell(page, UPDATE);
  await page.goto('/');
  await expect(page.getByRole('link', { name: 'Transactions' })).toBeVisible();

  await page.clock.fastForward(20_000);
  const entry = page.getByRole('link', { name: 'Update available' });
  await entry.click();
  const card = page.locator('#updates');
  await expect(card.getByText('Version 0.10.0 is available.')).toBeVisible();

  // A day later the machine is offline: the failure is only logged.
  await setOffline(page, true);
  await page.clock.fastForward('24:00:00');
  await expect.poll(() => callsTo(page, 'plugin:updater|check')).toBe(2);
  await expect.poll(() => callsTo(page, LOGGED_FAILURE)).toBe(1);
  await expect(entry).toBeVisible();
  await expect(card.getByText('Version 0.10.0 is available.')).toBeVisible();
  await expect(card.getByRole('button', { name: 'Try again' })).toHaveCount(0);

  // The next try comes after an hour, not a day.
  await setOffline(page, false);
  await page.clock.fastForward('00:50:00');
  expect(await callsTo(page, 'plugin:updater|check')).toBe(2);
  await page.clock.fastForward('00:11:00');
  await expect.poll(() => callsTo(page, 'plugin:updater|check')).toBe(3);
  await expect(entry).toBeVisible();
});

test('a package-manager install says to update there', async ({ page }) => {
  await page.clock.install();
  await mockBackend(page, { ...BOOK, fetch_install_kind: 'packageManager' });
  await desktopShell(page, UPDATE);
  await page.goto('/');

  await expect(page.getByRole('link', { name: 'Transactions' })).toBeVisible();
  await page.clock.fastForward(20_000);
  await page.getByRole('link', { name: 'Update available' }).click();

  const card = page.locator('#updates');
  await expect(card.getByText('Update through your package manager')).toBeVisible();
  await expect(card.getByRole('button', { name: 'Download & install' })).toHaveCount(0);
});

test('turning automatic checks off stops them', async ({ page }) => {
  await page.clock.install();
  await page.addInitScript(() =>
    localStorage.setItem('spendo-settings', JSON.stringify({ autoUpdateCheck: false }))
  );
  await mockBackend(page, BOOK);
  await desktopShell(page, UPDATE);
  await page.goto('/about');

  await expect(page.getByRole('switch', { name: 'Check for updates automatically' })).toBeChecked({
    checked: false
  });
  await page.clock.fastForward('25:00:00');
  expect(await callsTo(page, 'plugin:updater|check')).toBe(0);
  await expect(page.getByRole('link', { name: 'Update available' })).toHaveCount(0);

  // Turned back on, the overdue first check runs at once.
  await page.getByRole('switch', { name: 'Check for updates automatically' }).click();
  await expect(page.getByRole('link', { name: 'Update available' })).toBeVisible();
  expect(await callsTo(page, 'plugin:updater|check')).toBe(1);
});
