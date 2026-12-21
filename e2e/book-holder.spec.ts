import { type BackendMocks, bookSettings, expect, mockBackend, pnlReport, test } from './fixtures';

const summary = (readOnly: boolean) => ({
  currency: 'EUR',
  totalAccounts: 3,
  totalTransactions: 0,
  earliestDate: null,
  latestDate: null,
  netWorth: 0,
  readOnly,
  minWriterVersion: null
});

const BOOK: BackendMocks = {
  fetch_active_book: { path: '/tmp/test.spendo' },
  fetch_nav_badges: { dueSchedules: 0, unclearedTransactions: 0 },
  fetch_pnl_report: pnlReport(),
  fetch_pnl_trend: [],
  fetch_net_worth_trend: [],
  fetch_transactions: { transactions: [], total: 0, page: 1, pageSize: 8, totalPages: 1 },
  post_due_schedules: { posted: 0, failed: [] }
};

test('a book open on another device is read-only until taken over', async ({ page }) => {
  await mockBackend(page, {
    ...BOOK,
    fetch_home_data: { hasData: true, bookGeneration: 0, summary: summary(true) },
    fetch_book_holder: { deviceName: 'Laptop', since: '2026-11-29T09:42:00Z' },
    take_over_book: {
      hasData: true,
      bookGeneration: 0,
      summary: summary(false),
      settings: bookSettings(),
      bookHolder: null
    },
    get_book_settings: bookSettings()
  });
  await page.goto('/');

  const banner = page.getByRole('status').filter({ hasText: 'Open on Laptop since' });
  await expect(banner).toBeVisible();
  await expect(page.getByText('A newer Spendo saved this book')).toHaveCount(0);

  // Taking over reopens it writable, so the banner goes.
  await banner.getByRole('button', { name: 'Take over' }).click();
  await expect(page.getByText('You can edit this book here now')).toBeVisible();
  await expect(banner).toHaveCount(0);
});

test('a book from a newer Spendo keeps its own banner', async ({ page }) => {
  await mockBackend(page, {
    ...BOOK,
    fetch_home_data: { hasData: true, bookGeneration: 0, summary: summary(true) }
  });
  await page.goto('/');

  await expect(
    page.getByRole('status').filter({ hasText: 'A newer Spendo saved this book' })
  ).toBeVisible();
  await expect(page.getByRole('button', { name: 'Take over' })).toHaveCount(0);
});
