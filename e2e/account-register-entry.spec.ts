import type { Page } from '@playwright/test';
import { ZERO_UNITS } from '../src/lib/utils/units';
import {
  accountsResult,
  type BackendMocks,
  bookSettings,
  expect,
  mockBackend,
  test
} from './fixtures';

const account = (guid: string, name: string, accountType: string) => ({
  guid,
  name,
  accountType,
  code: null,
  description: null,
  placeholder: false,
  commodity: 'EUR',
  commodityGuid: 'eur',
  balance: ZERO_UNITS,
  txCount: 0,
  children: []
});

/** A bank account with an empty register, plus two categories. */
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
  get_book_settings: bookSettings(),
  fetch_accounts: accountsResult({
    trees: [
      account('bank', 'Bank', 'BANK'),
      account('food', 'Groceries', 'EXPENSE'),
      account('salary', 'Salary', 'INCOME')
    ],
    totalAccounts: 3
  }),
  fetch_payees: [],
  fetch_tags: [],
  fetch_account_balance_trend: [],
  fetch_account_detail: {
    account: {
      guid: 'bank',
      name: 'Bank',
      accountType: 'BANK',
      code: null,
      description: null,
      placeholder: false,
      commodity: 'EUR',
      commodityGuid: 'eur',
      parentGuid: null,
      balance: ZERO_UNITS,
      descendantsCount: 0,
      childAccounts: []
    },
    summary: { totalTransactions: 0, totalIncome: ZERO_UNITS, totalExpenses: ZERO_UNITS },
    transactions: [],
    total: 0,
    page: 1,
    pageSize: 25,
    totalPages: 1,
    subtree: null,
    parent: null
  },
  create_transaction: 'new-guid'
};

type Call = { cmd: string; args: Record<string, unknown> };

/** Record every IPC call in `window.__calls`. */
async function recordCalls(page: Page) {
  await page.addInitScript(() => {
    type Invoke = (cmd: string, args: unknown) => Promise<unknown>;
    const internals = (window as unknown as Record<string, { invoke: Invoke }>).__TAURI_INTERNALS__;
    const invoke = internals.invoke;
    const calls: { cmd: string; args: unknown }[] = [];
    Object.assign(window, { __calls: calls });
    internals.invoke = (cmd: string, args: unknown) => {
      calls.push({ cmd, args });
      return invoke(cmd, args);
    };
  });
}

function callsTo(page: Page, cmd: string): Promise<Call[]> {
  return page.evaluate(
    (cmd) => (window as unknown as { __calls: Call[] }).__calls.filter((c) => c.cmd === cmd),
    cmd
  );
}

async function openRegister(page: Page) {
  await mockBackend(page, BOOK);
  await recordCalls(page);
  await page.goto('/accounts/bank');
  const row = page.getByRole('group', { name: 'New transaction' });
  await expect(row).toBeVisible();
  return row;
}

test('several transactions go in from the keyboard alone', async ({ page }) => {
  const row = await openRegister(page);
  const date = row.getByLabel('Date');
  const payee = row.getByRole('combobox', { name: 'Payee' });
  const amount = row.getByLabel(/^Amount/);

  await date.click();
  await date.fill('2024-03-05');
  await page.keyboard.press('Tab');
  await expect(payee).toBeFocused();
  await page.keyboard.type('Market');
  await page.keyboard.press('Tab');
  // Typing on the category opens its search; Enter picks the match.
  await page.keyboard.type('groc');
  await expect(page.getByRole('option', { name: /Groceries/ })).toBeVisible();
  await page.keyboard.press('Enter');
  await expect(amount).toBeFocused();
  await page.keyboard.type('-12.50');
  await page.keyboard.press('Enter');

  await expect.poll(async () => (await callsTo(page, 'create_transaction')).length).toBe(1);
  expect((await callsTo(page, 'create_transaction'))[0].args.input).toMatchObject({
    postDate: '2024-03-05',
    payee: 'Market',
    splits: [
      { accountGuid: 'bank', amount: -125_000 },
      { accountGuid: 'food', amount: 125_000 }
    ]
  });

  // The next row starts at the date, kept from the last one; the rest is clear.
  await expect(date).toBeFocused();
  await expect(date).toHaveValue('2024-03-05');
  await expect(payee).toHaveValue('');
  await expect(amount).toHaveValue('');
  await expect(row.getByRole('status')).toHaveText('Added 1 transaction');
  // The register refetched, so its running balance includes the new row.
  await expect.poll(async () => (await callsTo(page, 'fetch_account_detail')).length).toBe(2);

  await page.keyboard.press('ArrowDown');
  await expect(date).toHaveValue('2024-03-04');
  await page.keyboard.press('Tab');
  await page.keyboard.press('Tab');
  await page.keyboard.type('sal');
  await expect(page.getByRole('option', { name: /Salary/ })).toBeVisible();
  await page.keyboard.press('Enter');
  await page.keyboard.type('2000');
  await page.keyboard.press('Enter');

  await expect.poll(async () => (await callsTo(page, 'create_transaction')).length).toBe(2);
  expect((await callsTo(page, 'create_transaction'))[1].args.input).toMatchObject({
    postDate: '2024-03-04',
    payee: null,
    splits: [
      { accountGuid: 'bank', amount: 20_000_000 },
      { accountGuid: 'salary', amount: -20_000_000 }
    ]
  });
  await expect(row.getByRole('status')).toHaveText('Added 2 transactions');
});

test('Enter without a category points at it instead of saving', async ({ page }) => {
  const row = await openRegister(page);
  const amount = row.getByLabel(/^Amount/);
  await amount.fill('5');
  await amount.press('Enter');

  await expect(row.getByRole('alert')).toHaveText('Pick a category or account');
  await expect(row.getByRole('combobox', { name: 'Category' })).toBeFocused();
  expect(await callsTo(page, 'create_transaction')).toHaveLength(0);
});

test('Esc clears the row and returns to the date', async ({ page }) => {
  const row = await openRegister(page);
  const payee = row.getByRole('combobox', { name: 'Payee' });
  const amount = row.getByLabel(/^Amount/);
  await payee.fill('Market');
  await amount.fill('-3');
  await amount.press('Escape');

  await expect(payee).toHaveValue('');
  await expect(amount).toHaveValue('');
  await expect(row.getByLabel('Date')).toBeFocused();
});

test('More… opens the full form with what was typed', async ({ page }) => {
  const row = await openRegister(page);
  await row.getByLabel('Date').fill('2024-03-05');
  await row.getByRole('combobox', { name: 'Payee' }).fill('Market');
  await row.getByRole('combobox', { name: 'Category' }).click();
  await page.getByRole('option', { name: /Groceries/ }).click();
  await row.getByLabel(/^Amount/).fill('-4.25');
  await row.getByRole('link', { name: 'More…' }).click();

  await expect(page.getByRole('heading', { name: 'New transaction' })).toBeVisible();
  await expect(page).toHaveURL(/account=bank/);
  await expect(page.getByRole('combobox', { name: 'Payee' })).toHaveValue('Market');
  await expect(page.getByRole('link', { name: 'Bank' })).toBeVisible();
  await expect(page.locator('#tx-date')).toContainText(/2024/);
  // The register's signed amount reads as an expense from the account.
  await expect(page.getByRole('tab', { name: 'Expense' })).toHaveAttribute('aria-selected', 'true');
  await expect(page.getByRole('textbox', { name: /^Amount/ })).toHaveValue('4.25');
  await expect(page.getByRole('combobox', { name: 'Paid from' })).toContainText('Bank');
  await expect(page.getByRole('combobox', { name: 'Category' })).toContainText('Groceries');
});

test('Add transaction opens the form with the account set', async ({ page }) => {
  await openRegister(page);
  await page.getByRole('link', { name: 'Add transaction' }).click();

  await expect(page.getByRole('heading', { name: 'New transaction' })).toBeVisible();
  await expect(page).toHaveURL(/\/transactions\/new\?account=bank$/);
  await expect(page.getByRole('combobox', { name: 'Paid from' })).toContainText('Bank');
  await expect(page.getByRole('textbox', { name: /^Amount/ })).toHaveValue('');
});
