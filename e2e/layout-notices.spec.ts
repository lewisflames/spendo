import { type BackendMocks, expect, mockBackend, pnlReport, test } from './fixtures';

const summary = (readOnly: boolean) => ({
  currency: 'EUR',
  totalAccounts: 3,
  totalTransactions: 0,
  earliestDate: null,
  latestDate: null,
  netWorth: 0,
  readOnly,
  minWriterVersion: 7
});

const COPY = {
  path: '/sync/home.sync-conflict-20261125-143022-ABCDEF7.spendo',
  fileName: 'home.sync-conflict-20261125-143022-ABCDEF7.spendo',
  savedAt: '2026-11-25T14:30:22',
  device: 'ABCDEF7'
};

// All three notices at once: a read-only book, a conflict copy next to it and
// a `.stignore` that doesn't ignore the journal.
const BOOK: BackendMocks = {
  fetch_home_data: { hasData: true, bookGeneration: 0, summary: summary(true) },
  fetch_active_book: { path: '/sync/home.spendo' },
  fetch_nav_badges: { dueSchedules: 0, unclearedTransactions: 0 },
  fetch_pnl_report: pnlReport(),
  fetch_pnl_trend: [],
  fetch_net_worth_trend: [],
  fetch_transactions: { transactions: [], total: 0, page: 1, pageSize: 8, totalPages: 1 },
  post_due_schedules: { posted: 0, failed: [] },
  list_sync_conflicts: [COPY],
  check_journal_ignore: { ignoreFile: '/sync/.stignore', line: '(?d)*.spendo-journal' }
};

const READ_ONLY = 'A newer Spendo saved this book';
const CONFLICT = 'A conflicting copy from';
const JOURNAL = 'Syncthing may sync';

test('three notices share one row and keep the title near the top', async ({ page }) => {
  await mockBackend(page, BOOK);
  await page.goto('/');

  // The most severe shows; the others wait behind "+2 more".
  await expect(page.getByRole('status').filter({ hasText: READ_ONLY })).toBeVisible();
  await expect(page.getByText(CONFLICT)).toHaveCount(0);
  await expect(page.getByText(JOURNAL)).toHaveCount(0);
  const more = page.getByRole('button', { name: '+2 more' });
  await expect(more).toHaveAttribute('aria-expanded', 'false');

  const title = page.getByRole('heading', { level: 1 });
  await expect(title).toBeVisible();
  const box = await title.boundingBox();
  expect(box).not.toBeNull();
  expect(box!.y).toBeLessThanOrEqual(150);

  await more.click();
  await expect(page.getByRole('status').filter({ hasText: CONFLICT })).toBeVisible();
  await expect(page.getByRole('status').filter({ hasText: JOURNAL })).toBeVisible();
  const less = page.getByRole('button', { name: 'Show less' });
  await expect(less).toHaveAttribute('aria-expanded', 'true');

  await less.click();
  await expect(page.getByText(CONFLICT)).toHaveCount(0);
  await expect(page.getByRole('button', { name: '+2 more' })).toBeVisible();
});

test('each notice keeps its actions and dismissal', async ({ page }) => {
  await mockBackend(page, BOOK);
  await page.goto('/');

  await expect(page.getByRole('link', { name: 'Check for updates' })).toHaveAttribute(
    'href',
    '/about'
  );
  await page.getByRole('button', { name: '+2 more' }).click();

  const conflict = page.getByRole('status').filter({ hasText: CONFLICT });
  await expect(conflict.getByRole('link', { name: 'Review' })).toHaveAttribute(
    'href',
    `/sync-conflict?file=${encodeURIComponent(COPY.fileName)}`
  );
  await expect(conflict.getByRole('button', { name: 'Open that copy' })).toBeVisible();
  await conflict.getByRole('button', { name: 'Dismiss' }).click();
  await expect(conflict).toHaveCount(0);
  expect(
    await page.evaluate(() => localStorage.getItem('spendo-dismissed-sync-conflicts'))
  ).toContain(COPY.path);

  // One notice left behind the top one: the toggle stays open and counts it.
  const journal = page.getByRole('status').filter({ hasText: JOURNAL });
  await expect(journal.getByRole('button', { name: 'Copy line' })).toBeVisible();
  await journal.getByRole('button', { name: 'Dismiss' }).click();
  await expect(journal).toHaveCount(0);

  // Only the read-only notice is left, with nothing to expand.
  await expect(page.getByRole('status').filter({ hasText: READ_ONLY })).toBeVisible();
  await expect(page.getByRole('button', { name: 'Show less' })).toHaveCount(0);
  await expect(page.getByRole('button', { name: /^\+\d+ more$/ })).toHaveCount(0);
});

test('dismissing the top notice brings the next one up', async ({ page }) => {
  await mockBackend(page, {
    ...BOOK,
    fetch_home_data: { hasData: true, bookGeneration: 0, summary: summary(false) }
  });
  await page.goto('/');

  const conflict = page.getByRole('status').filter({ hasText: CONFLICT });
  await expect(conflict).toBeVisible();
  await expect(page.getByText(JOURNAL)).toHaveCount(0);
  await expect(conflict.getByRole('button', { name: '+1 more' })).toBeVisible();

  await conflict.getByRole('button', { name: 'Dismiss' }).click();
  const journal = page.getByRole('status').filter({ hasText: JOURNAL });
  await expect(journal).toBeVisible();
  await expect(page.getByRole('button', { name: /^\+\d+ more$/ })).toHaveCount(0);
});
