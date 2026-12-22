import { toUnits } from '../src/lib/utils/units';
import { expect, mockBackend, pnlReport, test, type BackendMocks } from './fixtures';

const BASE: BackendMocks = {
  fetch_active_book: { path: '/tmp/test.spendo' },
  fetch_home_data: {
    hasData: true,
    bookGeneration: 0,
    summary: {
      currency: 'EUR',
      totalAccounts: 4,
      totalTransactions: 3,
      earliestDate: '2024-01-05',
      latestDate: '2024-02-20',
      netWorth: 1500,
      readOnly: false,
      minWriterVersion: null
    }
  },
  fetch_nav_badges: { dueSchedules: 0, unclearedTransactions: 0 },
  fetch_pnl_trend: []
};

const row = (accountGuid: string, accountName: string, current: number) => ({
  accountGuid,
  accountName,
  accountDescription: null,
  accountCode: null,
  indent: 0,
  currentAmount: toUnits(current),
  previousAmount: toUnits(0),
  changePct: 100
});

const SALARY = row('salary', 'Salary', 3000);
const FOOD = row('food', 'Food', 900);
const INCOME_TAX = row('irpf', 'Income tax', 600);

const REPORT = pnlReport({
  incomeRows: [SALARY],
  totalIncome: toUnits(3000),
  expenseRows: [FOOD, INCOME_TAX],
  totalExpenses: toUnits(1500),
  totalSpending: toUnits(1500),
  netIncome: toUnits(1500)
});

const SPLIT = {
  ...REPORT,
  totalTaxes: toUnits(600),
  totalSpending: toUnits(900),
  taxSplit: { taxRows: [INCOME_TAX], spendingRows: [FOOD] }
};

const URL = '/reports/pnl?from=2024-01-01&to=2024-01-31';

test('sets taxes apart from spending, with take-home in between', async ({ page }) => {
  await mockBackend(page, { ...BASE, fetch_pnl_report: SPLIT });
  await page.goto(URL);

  const card = (title: string) => page.locator('[data-slot="kpi-card"]').filter({ hasText: title });
  await expect(card('Take-home')).toContainText('€2,400.00');
  // 1,500 kept of 2,400, not of the 3,000 earned.
  await expect(card('Savings rate')).toContainText('62.5%');
  await expect(card('Previous period')).toHaveCount(0);

  await page.getByRole('tab', { name: 'Taxes' }).click();
  await expect(page).toHaveURL(/section=taxes/);
  await expect(page.getByRole('row', { name: /Income tax/ })).toBeVisible();
  await expect(page.getByRole('row', { name: /Food/ })).toHaveCount(0);
  await expect(page.getByRole('row', { name: /Take-home/ })).toContainText('€2,400.00');

  await page.getByRole('tab', { name: 'Spending' }).click();
  await expect(page.getByRole('row', { name: /Income tax/ })).toHaveCount(0);
  await expect(page.getByRole('row', { name: /Total spending/ })).toContainText('€900.00');
  await expect(page.getByRole('row', { name: /Net income/ })).toContainText('+€1,500.00');
});

test('opens on the section the link asks for', async ({ page }) => {
  await mockBackend(page, { ...BASE, fetch_pnl_report: SPLIT });
  await page.goto(`${URL}&section=taxes`);

  await expect(page.getByRole('tab', { name: 'Taxes' })).toHaveAttribute('aria-selected', 'true');
  await expect(page.getByRole('row', { name: /Income tax/ })).toBeVisible();
});

test('keeps income against expenses without tax accounts', async ({ page }) => {
  await mockBackend(page, { ...BASE, fetch_pnl_report: REPORT });
  await page.goto(`${URL}&section=taxes`);

  await expect(page.getByRole('tab')).toHaveText(['Income', 'Expenses']);
  await expect(page.getByRole('tab', { name: 'Income' })).toHaveAttribute('aria-selected', 'true');
  await expect(page.getByText('Previous period').first()).toBeVisible();
  await expect(page.getByText('Take-home')).toHaveCount(0);

  await page.getByRole('tab', { name: 'Expenses' }).click();
  await expect(page.getByRole('row', { name: /Total expenses/ })).toContainText('€1,500.00');
});
