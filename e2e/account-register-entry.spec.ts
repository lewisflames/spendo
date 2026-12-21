import type { Page } from '@playwright/test';
import { ZERO_UNITS } from '../src/lib/utils/units';
import {
  accountListResult,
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
  post_due_schedules: { posted: 0, failed: [] },
  fetch_account_list: accountListResult({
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
  fetch_account_overview: {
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
    summary: {
      totalTransactions: 0,
      monthIn: ZERO_UNITS,
      monthOut: ZERO_UNITS,
      clearedBalance: ZERO_UNITS,
      lastReconciledDate: null
    },
    subtree: null,
    parent: null
  },
  fetch_account_transactions: {
    transactions: [],
    total: 0,
    page: 1,
    pageSize: 25,
    totalPages: 1
  },
  create_transaction: 'new-guid'
};

type Call = { cmd: string; args: Record<string, unknown> };

/** Record every IPC call in `window.__calls` and emit `book-mutated` on writes
 * the way `db::with_conn` does in the desktop shell. */
async function recordCalls(page: Page) {
  await page.addInitScript(() => {
    type Internals = {
      invoke: (cmd: string, args: Record<string, unknown>) => Promise<unknown>;
      runCallback: (id: number, data: unknown) => void;
    };
    const internals = (window as unknown as Record<string, Internals>).__TAURI_INTERNALS__;
    const invoke = internals.invoke;
    const calls: { cmd: string; args: unknown }[] = [];
    const listeners: Record<string, number[]> = {};
    Object.assign(window, { isTauri: true, __calls: calls, __listeners: listeners });
    internals.invoke = async (cmd, args) => {
      calls.push({ cmd, args });
      if (cmd === 'plugin:event|listen') {
        (listeners[args.event as string] ??= []).push(args.handler as number);
        return args.handler;
      }
      if (cmd.startsWith('plugin:')) return null;
      const result = await invoke(cmd, args);
      if (cmd === 'create_transaction') {
        for (const id of listeners['book-mutated'] ?? []) {
          internals.runCallback(id, {
            event: 'book-mutated',
            id: 0,
            payload: { bookGeneration: 0, domains: ['transactions', 'tags', 'payees'] }
          });
        }
      }
      return result;
    };
  });
}

function callsTo(page: Page, cmd: string): Promise<Call[]> {
  return page.evaluate(
    (cmd) => (window as unknown as { __calls: Call[] }).__calls.filter((c) => c.cmd === cmd),
    cmd
  );
}

/**
 * A day relative to today, as the row sends it (`iso`) and shows it (`label`,
 * the default en-IE format). The clock stays real: a frozen one stops the
 * category search from taking Enter. Labels come from the page, so they use
 * the browser's own date formatting and clock.
 */
async function day(page: Page, offset: number): Promise<{ iso: string; label: string }> {
  return page.evaluate((offset) => {
    const d = new Date();
    d.setDate(d.getDate() + offset);
    const pad = (n: number) => String(n).padStart(2, '0');
    return {
      iso: `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`,
      label: new Intl.DateTimeFormat('en-IE', {
        month: 'short',
        day: 'numeric',
        year: 'numeric'
      }).format(d)
    };
  }, offset);
}

async function openRegister(page: Page) {
  await mockBackend(page, BOOK);
  await recordCalls(page);
  await page.goto('/accounts/bank');
  await expect
    .poll(() =>
      page.evaluate(
        () =>
          (window as unknown as { __listeners: Record<string, number[]> }).__listeners[
            'book-mutated'
          ]?.length
      )
    )
    .toBe(1);
  const row = page.getByRole('group', { name: 'New transaction' });
  await expect(row).toBeVisible();
  return row;
}

test('several transactions go in from the keyboard alone', async ({ page }) => {
  const row = await openRegister(page);
  const date = row.getByLabel('Date');
  const payee = row.getByRole('combobox', { name: 'Payee' });
  const amount = row.getByLabel(/^Amount/);

  // The date is a picker button: arrows step it a day, never past today.
  await date.focus();
  await expect(date).toContainText((await day(page, 0)).label);
  await page.keyboard.press('ArrowUp');
  await expect(date).toContainText((await day(page, 0)).label);
  await page.keyboard.press('ArrowDown');
  await expect(date).toContainText((await day(page, -1)).label);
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
    postDate: (await day(page, -1)).iso,
    payee: 'Market',
    splits: [
      { accountGuid: 'bank', amount: -125_000 },
      { accountGuid: 'food', amount: 125_000 }
    ]
  });

  // The next row starts at the date, kept from the last one; the rest is clear.
  await expect(date).toBeFocused();
  await expect(date).toContainText((await day(page, -1)).label);
  await expect(payee).toHaveValue('');
  await expect(amount).toHaveValue('');
  await expect(row.getByRole('status')).toHaveText('Added 1 transaction');
  // The register refetched, so its running balance includes the new row.
  await expect.poll(async () => (await callsTo(page, 'fetch_account_transactions')).length).toBe(2);

  await page.keyboard.press('ArrowDown');
  await expect(date).toContainText((await day(page, -2)).label);
  await page.keyboard.press('Tab');
  await page.keyboard.press('Tab');
  await page.keyboard.type('sal');
  await expect(page.getByRole('option', { name: /Salary/ })).toBeVisible();
  await page.keyboard.press('Enter');
  await expect(amount).toBeFocused();
  await page.keyboard.type('2000');
  await page.keyboard.press('Enter');

  await expect.poll(async () => (await callsTo(page, 'create_transaction')).length).toBe(2);
  expect((await callsTo(page, 'create_transaction'))[1].args.input).toMatchObject({
    postDate: (await day(page, -2)).iso,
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

test('Enter on the date opens its calendar, and a picked day sticks', async ({ page }) => {
  const row = await openRegister(page);
  const date = row.getByLabel('Date');
  await date.focus();
  await page.keyboard.press('Enter');
  await expect(date).toHaveAttribute('aria-expanded', 'true');
  const calendar = page.locator('[data-slot="popover-content"]');
  await expect(calendar).toBeVisible();
  const dayCell = (iso: string) => calendar.locator(`[data-bits-day][data-value="${iso}"]`);
  // The calendar opens on the row's date; days after today can't be picked.
  await expect(dayCell((await day(page, 0)).iso)).toHaveAttribute('data-selected', '');
  if (await dayCell((await day(page, 1)).iso).count()) {
    await expect(dayCell((await day(page, 1)).iso)).toHaveAttribute('aria-disabled', 'true');
  }
  // Yesterday may sit in last month's page of the calendar.
  if (!(await dayCell((await day(page, -1)).iso).isVisible())) {
    await calendar.getByRole('button', { name: /previous/i }).click();
  }
  await dayCell((await day(page, -1)).iso).click();
  await expect(calendar).toBeHidden();
  await expect(date).toContainText((await day(page, -1)).label);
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
  await row.getByLabel('Date').press('ArrowDown');
  await row.getByRole('combobox', { name: 'Payee' }).fill('Market');
  await row.getByRole('combobox', { name: 'Category' }).click();
  await page.getByRole('option', { name: /Groceries/ }).click();
  await row.getByLabel(/^Amount/).fill('-4.25');
  await row.getByRole('link', { name: 'More…' }).click();

  await expect(page.getByRole('heading', { name: 'New transaction' })).toBeVisible();
  await expect(page).toHaveURL(/account=bank/);
  await expect(page.getByRole('combobox', { name: 'Payee' })).toHaveValue('Market');
  await expect(page.getByRole('link', { name: 'Bank' })).toBeVisible();
  await expect(page.locator('#tx-date')).toContainText((await day(page, -1)).label);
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
