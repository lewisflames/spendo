import type { AccountNode, BudgetActualRow, Schedule } from '../src/lib/tauri';
import { toUnits, ZERO_UNITS } from '../src/lib/utils/units';
import {
  accountsResult,
  type BackendMocks,
  bookSettings,
  expect,
  mockBackend,
  pnlReport,
  test
} from './fixtures';

const point = (date: string, assets: number, liabilities: number) => ({
  date,
  assets,
  liabilities,
  netWorth: assets - liabilities
});

const OVERVIEW: BackendMocks = {
  fetch_active_book: { path: '/tmp/test.spendo' },
  fetch_home_data: {
    hasData: true,
    bookGeneration: 0,
    summary: {
      currency: 'EUR',
      totalAccounts: 3,
      totalTransactions: 2,
      earliestDate: '2024-01-10',
      latestDate: '2024-02-05',
      netWorth: 5,
      readOnly: false,
      minWriterVersion: null
    }
  },
  fetch_nav_badges: { dueSchedules: 0, unclearedTransactions: 0 },
  fetch_pnl_report: pnlReport(),
  fetch_transactions: { transactions: [], total: 0, page: 1, pageSize: 8, totalPages: 1 },
  fetch_accounts: accountsResult({}),
  fetch_budget_vs_actual: [],
  fetch_schedules: []
};

const account = (
  guid: string,
  name: string,
  accountType: string,
  balance: number
): AccountNode => ({
  guid,
  name,
  accountType,
  code: null,
  description: null,
  placeholder: false,
  commodity: 'EUR',
  commodityGuid: null,
  balance: toUnits(balance),
  txCount: 1,
  children: []
});

const budget = (accountName: string, pacingPercentage: number, delta: number): BudgetActualRow => ({
  guid: `budget-${accountName}`,
  accountGuid: `exp-${accountName}`,
  accountName,
  accountDescription: null,
  accountCode: null,
  accountType: 'EXPENSE',
  budgetAmount: toUnits(1200),
  actualAmount: toUnits(500 - delta),
  remaining: toUnits(700 + delta),
  percentage: 40,
  rolloverBalance: ZERO_UNITS,
  expectedYtd: toUnits(500),
  pacingPercentage,
  delta: toUnits(delta),
  elapsedMonths: 5,
  effectiveTotal: toUnits(1200)
});

const schedule = (guid: string, name: string, nextDueDate: string | null): Schedule => ({
  guid,
  name,
  frequency: 'monthly',
  intervalMult: 1,
  startDate: '2020-01-01',
  endDate: null,
  maxOccurrences: null,
  occurrencesPosted: 3,
  skippedCount: 0,
  nextDueDate,
  active: true,
  description: name,
  num: null,
  notes: null,
  payee: null,
  splits: [],
  previewAmount: toUnits(80),
  autoPost: false,
  spreadTotal: false,
  createdAt: '2020-01-01T00:00:00Z'
});

test('shows the net worth chart with the full range by default', async ({ page }) => {
  await mockBackend(page, {
    ...OVERVIEW,
    fetch_net_worth_trend: [point('2024-01-31', 60, 0), point('2024-02-29', 45, 40)]
  });
  await page.goto('/');

  await expect(page.getByText('Net worth over time')).toBeVisible();
  const ranges = page.getByRole('group', { name: 'Chart date range' });
  await expect(ranges.getByRole('button')).toHaveText(['1Y', '5Y', 'All']);
  await expect(ranges.getByRole('button', { name: 'Show all dates' })).toHaveAttribute(
    'aria-pressed',
    'true'
  );
});

test('shows an empty state before the first transaction', async ({ page }) => {
  await mockBackend(page, { ...OVERVIEW, fetch_net_worth_trend: [] });
  await page.goto('/');

  await expect(
    page.getByText('Your net worth story starts with the first transaction.')
  ).toBeVisible();
});

test('offers a retry when the trend fails to load', async ({ page }) => {
  await mockBackend(page, OVERVIEW);
  await page.goto('/');

  const alert = page.getByRole('alert').filter({ hasText: 'fetch_net_worth_trend' });
  await expect(alert.getByText('unmocked command: fetch_net_worth_trend')).toBeVisible();
  await expect(alert.getByRole('button', { name: 'Retry' })).toBeVisible();
  await expect(page.getByText('Net worth over time')).toHaveCount(0);
});

test('links the month cards to their reports for the same period', async ({ page }) => {
  await mockBackend(page, { ...OVERVIEW, fetch_net_worth_trend: [] });
  await page.goto('/');

  const spending = page.getByRole('link', {
    name: 'Spending this month, open the spending report'
  });
  await expect(spending).toHaveAttribute('href', /\/reports\/spending\?from=\d{4}-\d{2}-01&to=/);
  await expect(
    page.getByRole('link', { name: 'Net worth, open the balance sheet' })
  ).toHaveAttribute('href', '/reports/balance-sheet');
});

test('reloads the book on focus after another device replaced it', async ({ page }) => {
  const summary = OVERVIEW.fetch_home_data!.summary!;
  await mockBackend(page, {
    ...OVERVIEW,
    fetch_net_worth_trend: [],
    get_book_settings: bookSettings(),
    reload_changed_book: {
      hasData: true,
      bookGeneration: 0,
      summary,
      settings: bookSettings(),
      bookHolder: null
    }
  });
  await page.goto('/');
  await expect(page.getByText('Your net worth story starts')).toBeVisible();

  await page.evaluate(() => window.dispatchEvent(new Event('focus')));
  await expect(page.getByText('This book was updated on another device. Reloaded.')).toBeVisible();
});

test('shows each month card against the previous period', async ({ page }) => {
  await mockBackend(page, {
    ...OVERVIEW,
    fetch_net_worth_trend: [],
    fetch_pnl_report: pnlReport({
      totalIncome: toUnits(1200),
      totalIncomePrev: toUnits(1000),
      totalExpenses: toUnits(700),
      totalExpensesPrev: toUnits(500),
      totalTaxes: toUnits(100),
      totalTaxesPrev: toUnits(0),
      totalSpending: toUnits(600),
      totalSpendingPrev: toUnits(500),
      netIncome: toUnits(500),
      netIncomePrev: toUnits(500)
    })
  });
  await page.goto('/');

  const income = page
    .getByRole('link', { name: 'Income this month, open cash flow' })
    .locator('..');
  await expect(income.getByText('+20.0%')).toHaveClass(/text-success/);
  await expect(income).toContainText('+20.0% · +€200.00 vs last month');
  // More spending is the bad direction, and taxes aren't spending.
  const spending = page
    .getByRole('link', { name: 'Spending this month, open the spending report' })
    .locator('..');
  await expect(spending.getByText('+20.0%')).toHaveClass(/text-destructive/);
});

test('compares net worth with the end of last month', async ({ page }) => {
  const lastMonth = new Date();
  lastMonth.setDate(0);
  const end = `${lastMonth.getFullYear()}-${String(lastMonth.getMonth() + 1).padStart(2, '0')}-${String(lastMonth.getDate()).padStart(2, '0')}`;
  await mockBackend(page, {
    ...OVERVIEW,
    fetch_net_worth_trend: [point(end, 4, 0), point('2999-01-01', 5, 0)]
  });
  await page.goto('/');

  const card = page.getByRole('link', { name: 'Net worth, open the balance sheet' }).locator('..');
  await expect(card.getByText('+25.0%')).toBeVisible();
  await expect(card).toContainText('+25.0% · +€1.00 since');
});

test('lists assets and liabilities with links to each account', async ({ page }) => {
  await mockBackend(page, {
    ...OVERVIEW,
    fetch_net_worth_trend: [],
    fetch_accounts: accountsResult({
      trees: [
        account('a-checking', 'Checking', 'BANK', 1250),
        account('a-card', 'Visa', 'CREDIT', 300),
        account('a-salary', 'Salary', 'INCOME', 9000)
      ]
    })
  });
  await page.goto('/');

  await expect(page.getByRole('link', { name: 'Checking' })).toHaveAttribute(
    'href',
    '/accounts/a-checking'
  );
  await expect(page.getByRole('region', { name: 'Liabilities' })).toContainText('€300.00');
  await expect(page.getByRole('link', { name: 'Salary' })).toHaveCount(0);
  await expect(page.getByRole('link', { name: 'All accounts' })).toHaveAttribute(
    'href',
    '/accounts'
  );
});

test('shows the budgets furthest ahead of pace', async ({ page }) => {
  await mockBackend(page, {
    ...OVERVIEW,
    fetch_net_worth_trend: [],
    fetch_budget_vs_actual: [budget('Dining', 130, -150), budget('Groceries', 90, 50)]
  });
  await page.goto('/');

  await expect(page.getByRole('link', { name: 'Dining' })).toHaveAttribute(
    'href',
    /\/budgets\/exp-Dining\?year=\d{4}/
  );
  await expect(page.getByText('€150.00 ahead of pace')).toBeVisible();
  await expect(page.getByRole('link', { name: 'Groceries' })).toHaveCount(0);
});

test('says when every budget is on pace, or none is set', async ({ page }) => {
  await mockBackend(page, {
    ...OVERVIEW,
    fetch_net_worth_trend: [],
    fetch_budget_vs_actual: [budget('Groceries', 90, 50)]
  });
  await page.goto('/');
  await expect(page.getByText('Every budget is on pace this year.')).toBeVisible();

  await mockBackend(page, { ...OVERVIEW, fetch_net_worth_trend: [] });
  await page.reload();
  await expect(page.getByText(/No budgets for \d{4}/)).toBeVisible();
});

test('lists due and upcoming schedules and posts a due one', async ({ page }) => {
  await mockBackend(page, {
    ...OVERVIEW,
    fetch_net_worth_trend: [],
    fetch_schedules: [
      schedule('s-later', 'Insurance', '2999-02-01'),
      schedule('s-power', 'Power', '2020-03-01'),
      schedule('s-done', 'Sofa', null)
    ],
    post_schedule_occurrence: 'tx-posted'
  });
  await page.goto('/');

  await expect(page.getByRole('link', { name: 'Power' })).toHaveAttribute(
    'href',
    '/scheduled/s-power/edit'
  );
  await expect(page.getByText(/Overdue since/)).toBeVisible();
  await expect(page.getByRole('link', { name: 'Insurance' })).toBeVisible();
  await expect(page.getByRole('link', { name: 'Sofa' })).toHaveCount(0);
  await expect(page.getByRole('button', { name: 'Post Insurance' })).toHaveCount(0);

  await page.getByRole('button', { name: 'Post Power' }).click();
  await expect(page.getByText('Posted “Power”')).toBeVisible();
});

test('offers no Post in a read-only book', async ({ page }) => {
  const summary = OVERVIEW.fetch_home_data!.summary!;
  await mockBackend(page, {
    ...OVERVIEW,
    fetch_home_data: { hasData: true, bookGeneration: 0, summary: { ...summary, readOnly: true } },
    fetch_net_worth_trend: [],
    fetch_schedules: [schedule('s-power', 'Power', '2020-03-01')]
  });
  await page.goto('/');

  await expect(page.getByText('Power', { exact: true })).toBeVisible();
  await expect(page.getByRole('link', { name: 'Power' })).toHaveCount(0);
  await expect(page.getByRole('button', { name: 'Post Power' })).toHaveCount(0);
});

test('each card offers a retry when it fails to load', async ({ page }) => {
  const { fetch_accounts, fetch_budget_vs_actual, fetch_schedules, ...rest } = OVERVIEW;
  void fetch_accounts;
  void fetch_budget_vs_actual;
  void fetch_schedules;
  await mockBackend(page, { ...rest, fetch_net_worth_trend: [] });
  await page.goto('/');

  for (const command of ['fetch_accounts', 'fetch_budget_vs_actual', 'fetch_schedules']) {
    const alert = page.getByRole('alert').filter({ hasText: command });
    await expect(alert.getByRole('button', { name: 'Retry' })).toBeVisible();
  }
});
