import type { Page } from '@playwright/test';
import { type BackendMocks, expect, mockBackend, pnlReport, test } from './fixtures';
import { DEMO, DEMO_PAGES, DEMO_READ_ONLY } from './demo-pages';
import { TODAY } from './screenshots/demo-book';

const summary = (readOnly: boolean, minWriterVersion: number | null = null) => ({
  currency: 'EUR',
  totalAccounts: 3,
  totalTransactions: 0,
  earliestDate: null,
  latestDate: null,
  netWorth: 0,
  readOnly,
  minWriterVersion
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

const BANNER = 'A newer Spendo saved this book; update to edit it';

test('a book from a newer Spendo shows the read-only banner', async ({ page }) => {
  await mockBackend(page, {
    ...BOOK,
    fetch_home_data: { hasData: true, bookGeneration: 0, summary: summary(true, 7) }
  });
  await page.goto('/');

  await expect(
    page.getByRole('status').filter({
      hasText: `${BANNER} (book format 7)`
    })
  ).toBeVisible();
  await expect(page.getByRole('link', { name: 'Check for updates' })).toHaveAttribute(
    'href',
    '/about'
  );
});

test('a writable book shows no banner', async ({ page }) => {
  await mockBackend(page, {
    ...BOOK,
    fetch_home_data: { hasData: true, bookGeneration: 0, summary: summary(false) }
  });
  await page.goto('/');

  await expect(page.getByText('Net worth over time')).toBeVisible();
  await expect(page.getByText(BANNER)).toHaveCount(0);
});

test('a read-only book without a needed version says only to update', async ({ page }) => {
  await mockBackend(page, {
    ...BOOK,
    fetch_home_data: { hasData: true, bookGeneration: 0, summary: summary(true) }
  });
  await page.goto('/');

  const banner = page.getByRole('status').filter({ hasText: BANNER });
  await expect(banner).toContainText(BANNER);
  await expect(banner).not.toContainText('book format');
});

// ── Write entry points ──
// The demo book, opened read-only: every page has data, so each write button
// it would show is on screen.

// Without the conflict copy and journal warning DEMO_READ_ONLY adds.
const readOnlyDemo = (holder: BackendMocks = {}): BackendMocks => ({
  ...DEMO_READ_ONLY,
  list_sync_conflicts: [],
  check_journal_ignore: null,
  ...holder
});
const REASON = 'Read-only: a newer Spendo saved this book';

test.beforeEach(async ({ page }) => {
  await page.clock.setFixedTime(new Date(`${TODAY}T10:30:00`));
});

test('the sidebar, the Overview and the palette offer no writes', async ({ page }) => {
  await mockBackend(page, readOnlyDemo());
  await page.goto('/');
  await expect(page.getByRole('heading', { name: 'Overview', level: 1 })).toBeVisible();

  // New transaction stays in place, disabled, and says why.
  const add = page.getByRole('button', { name: 'New transaction' });
  await expect(add).toHaveAttribute('aria-disabled', 'true');
  await expect(page.getByRole('link', { name: 'New transaction' })).toHaveCount(0);
  await add.hover();
  await expect(page.getByRole('tooltip')).toHaveText(REASON);
  await add.click({ force: true });
  await expect(page).toHaveURL(/\/$/);

  // The demo book has a schedule due: Upcoming lists it, but posting it would write.
  await expect(page.getByText('Electricity', { exact: true })).toBeVisible();
  await expect(page.getByRole('button', { name: 'Post Electricity' })).toHaveCount(0);

  await page.keyboard.press('ControlOrMeta+k');
  await page.getByPlaceholder('Search or jump to…').fill('new');
  await expect(page.getByRole('option', { name: /New book/ })).toBeVisible();
  for (const name of ['New transaction', 'New account', 'New schedule']) {
    await expect(page.getByRole('option', { name })).toHaveCount(0);
  }
  await page.getByPlaceholder('Search or jump to…').fill('import');
  await expect(page.getByRole('option', { name: /Import bank CSV/ })).toHaveCount(0);
});

test('a writable demo book offers the same entry points', async ({ page }) => {
  await mockBackend(page, DEMO_PAGES);
  await page.goto('/');

  await expect(page.getByRole('link', { name: 'New transaction' })).toBeVisible();
  await expect(page.getByRole('button', { name: 'Post Electricity' })).toBeVisible();
  await page.goto('/accounts');
  await expect(page.getByRole('button', { name: 'New account' })).not.toHaveAttribute(
    'aria-disabled'
  );
});

/** A write button that stays on screen, disabled, with the read-only reason as its hint. */
async function expectDisabled(page: Page, name: string) {
  const button = page.getByRole('button', { name, exact: true });
  await expect(button).toHaveAttribute('aria-disabled', 'true');
  await button.hover();
  await expect(page.getByRole('tooltip')).toHaveText(REASON);
}

// One test per group of pages: WebKit on CI takes a second or two per page,
// so a single walk through all of them outgrows the test timeout.
test('account and transaction pages disable or hide their write buttons', async ({ page }) => {
  await mockBackend(page, readOnlyDemo());
  const disabled = (name: string) => expectDisabled(page, name);

  await page.goto('/accounts');
  await disabled('New account');
  await page.getByRole('button', { name: 'New account' }).click({ force: true });
  await expect(page.getByRole('dialog')).toHaveCount(0);

  await page.goto(`/accounts/${DEMO.account}`);
  await disabled('Add transaction');
  await expect(page.getByRole('button', { name: 'Edit', exact: true })).toHaveCount(0);
  await expect(page.getByRole('button', { name: 'More actions' })).toHaveCount(0);

  await page.goto('/transactions');
  await expect(page.getByRole('table')).toBeVisible();
  await expect(page.getByRole('checkbox')).toHaveCount(0);

  await page.goto(`/transactions/${DEMO.transaction}`);
  await disabled('Edit');
  await page.getByRole('button', { name: 'More actions' }).click();
  await expect(page.getByRole('menuitem', { name: 'Copy GUID' })).toBeVisible();
  await expect(page.getByRole('menuitem', { name: 'Duplicate' })).toHaveCount(0);
  await page.keyboard.press('Escape');
  await expect(page.getByRole('button', { name: 'Add files' })).toHaveCount(0);
});

test('planning pages disable or hide their write buttons', async ({ page }) => {
  await mockBackend(page, readOnlyDemo());
  const disabled = (name: string) => expectDisabled(page, name);

  await page.goto('/scheduled');
  await disabled('New schedule');
  await expect(page.getByRole('table')).toBeVisible();
  // Neither Post nor the row menu that holds Skip, Pause and Edit.
  await expect(page.getByRole('button', { name: /^Post / })).toHaveCount(0);
  await expect(page.getByRole('button', { name: /^Actions for / })).toHaveCount(0);
  // Rows don't lead to the edit form either.
  await expect(page.locator('main a[href*="/edit"]')).toHaveCount(0);

  // Reconcile rows open the account's register instead of a reconciliation.
  await page.goto('/reconcile');
  await expect(page.getByRole('table')).toBeVisible();
  await expect(page.locator('main a[href^="/reconcile/"]')).toHaveCount(0);
  await expect(page.locator(`main a[href="/accounts/${DEMO.account}"]`)).toBeVisible();

  await page.goto('/budgets');
  await disabled('New budget');
});

test('manage pages and the portfolio disable or hide their write buttons', async ({ page }) => {
  await mockBackend(page, readOnlyDemo());
  const disabled = (name: string) => expectDisabled(page, name);

  await page.goto('/import-rules');
  await expect(page.getByText('GREENS')).toBeVisible();
  await disabled('Add rule');
  await expect(
    page.getByRole('button', { name: /^(Edit|Delete) import rule|^Move rule/ })
  ).toHaveCount(0);

  await page.goto('/payees');
  await expect(page.getByRole('link', { name: 'Northwind Studio' })).toBeVisible();
  await expect(page.getByRole('button', { name: /^(Rename|Delete) payee/ })).toHaveCount(0);

  await page.goto('/portfolio');
  await disabled('Refresh prices');
  await expect(page.getByRole('button', { name: 'Edit targets' })).toHaveCount(0);
});

test('form pages say the book is read-only instead of offering a save', async ({ page }) => {
  await mockBackend(page, readOnlyDemo());

  for (const [path, title] of [
    ['/transactions/new', 'New transaction'],
    [`/transactions/${DEMO.transaction}/edit`, 'Edit transaction'],
    ['/scheduled/new', 'New schedule'],
    [`/scheduled/${DEMO.schedule}/edit`, 'Edit schedule'],
    ['/import/csv', 'Import CSV'],
    [`/reconcile/${DEMO.account}`, 'Reconcile']
  ]) {
    await page.goto(path);
    await expect(page.getByRole('heading', { name: title, level: 1 })).toBeVisible();
    await expect(page.getByText('This book is read-only')).toBeVisible();
    await expect(page.getByRole('button', { name: /^(Save|Create|Import)/ })).toHaveCount(0);
  }
});

test('a book another device holds names it in the hint', async ({ page }) => {
  await mockBackend(
    page,
    readOnlyDemo({ fetch_book_holder: { deviceName: 'Laptop', since: `${TODAY}T09:42:00Z` } })
  );
  await page.goto('/');

  const add = page.getByRole('button', { name: 'New transaction' });
  await expect(page.getByRole('status').filter({ hasText: 'Open on Laptop since' })).toBeVisible();
  await add.hover();
  await expect(page.getByRole('tooltip')).toHaveText('Read-only while Laptop has this book open');
});
