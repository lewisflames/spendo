import type { Page } from '@playwright/test';
import type { CommandResults } from '../src/lib/tauri';
import { toUnits, ZERO_UNITS } from '../src/lib/utils/units';
import {
  accountListResult,
  type BackendMocks,
  bookSettings,
  expect,
  mockBackend,
  test
} from './fixtures';

/** The generation the mocked session is in; an older one is another book. */
const GENERATION = 4;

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

const home = (totalTransactions: number): CommandResults['fetch_home_data'] => ({
  hasData: true,
  bookGeneration: GENERATION,
  summary: {
    currency: 'EUR',
    totalAccounts: 3,
    totalTransactions,
    earliestDate: '2024-01-01',
    latestDate: '2024-02-29',
    netWorth: 0,
    readOnly: false,
    minWriterVersion: null
  }
});

type TransactionsResult = CommandResults['fetch_transactions'];

const transaction = (guid: string, description: string): TransactionsResult['transactions'][0] => ({
  guid,
  postDate: '2024-01-03',
  description,
  num: null,
  notes: null,
  totalAmount: toUnits(-10),
  tags: [],
  payee: null,
  splits: [
    {
      guid: `${guid}-a`,
      accountGuid: 'food',
      accountName: 'Groceries',
      amount: toUnits(10),
      memo: null
    },
    {
      guid: `${guid}-b`,
      accountGuid: 'bank',
      accountName: 'Bank',
      amount: toUnits(-10),
      memo: null
    }
  ]
});

/** Enough rows to scroll. */
const ledger = (first: string): TransactionsResult => ({
  transactions: [
    transaction('t0', first),
    ...Array.from({ length: 39 }, (_, i) => transaction(`t${i + 1}`, `Purchase ${i + 1}`))
  ],
  total: 40,
  page: 1,
  pageSize: 50,
  totalPages: 1
});

type ReconcileInfo = CommandResults['fetch_reconcile_info'];

const candidate = (
  splitGuid: string,
  description: string,
  reconcileState: string
): ReconcileInfo['candidates'][0] => ({
  splitGuid,
  txGuid: `tx-${splitGuid}`,
  postDate: '2024-01-03',
  description,
  num: null,
  memo: null,
  amount: toUnits(-10),
  reconcileState,
  counterAccounts: []
});

const reconcileInfo = (candidates: ReconcileInfo['candidates']): ReconcileInfo => ({
  accountGuid: 'bank',
  accountName: 'Bank',
  accountDescription: null,
  accountType: 'BANK',
  commodity: 'EUR',
  statementDate: '2024-01-31',
  startingBalance: ZERO_UNITS,
  candidates,
  lastReconciledDate: null,
  lastReconciledCount: 0
});

const BOOK: BackendMocks = {
  fetch_active_book: { path: '/tmp/test.spendo' },
  fetch_home_data: home(40),
  fetch_nav_badges: { dueSchedules: 0, unclearedTransactions: 0 },
  get_book_settings: bookSettings(),
  post_due_schedules: { posted: 0, failed: [] },
  fetch_account_list: accountListResult({
    trees: [account('bank', 'Bank', 'BANK'), account('food', 'Groceries', 'EXPENSE')],
    totalAccounts: 2
  }),
  fetch_payees: [],
  fetch_tags: [],
  fetch_transaction_heatmap: [],
  fetch_transactions: ledger('Corner shop'),
  fetch_reconcile_info: reconcileInfo([
    candidate('s-rent', 'Rent', 'n'),
    candidate('s-cafe', 'Café', 'n'),
    candidate('s-power', 'Power', 'c')
  ]),
  fetch_reconcile_statements: { pending: [], finished: [] },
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
  }
};

type Shell = {
  __calls: string[];
  __answers: Record<string, unknown>;
  __listeners: Record<string, number[]>;
  __TAURI_INTERNALS__: {
    invoke: (cmd: string, args: Record<string, unknown>) => Promise<unknown>;
    runCallback: (id: number, data: unknown) => void;
  };
};

/**
 * Open `path` as the desktop app would: event listeners register through
 * `plugin:event|listen`, calls are counted, and `write` can change answers.
 */
async function openPage(page: Page, path: string, mocks: BackendMocks = {}) {
  await mockBackend(page, { ...BOOK, ...mocks });
  await page.addInitScript(() => {
    const w = window as unknown as Shell;
    const invoke = w.__TAURI_INTERNALS__.invoke;
    Object.assign(window, { isTauri: true, __calls: [], __answers: {}, __listeners: {} });
    w.__TAURI_INTERNALS__.invoke = async (cmd, args) => {
      w.__calls.push(cmd);
      if (cmd === 'plugin:event|listen') {
        (w.__listeners[args.event as string] ??= []).push(args.handler as number);
        return args.handler;
      }
      if (cmd.startsWith('plugin:')) return null;
      if (Object.hasOwn(w.__answers, cmd)) {
        // Long enough for a loading state to render, as with a real backend.
        await new Promise((done) => setTimeout(done, 50));
        return structuredClone(w.__answers[cmd]);
      }
      return invoke(cmd, args);
    };
  });
  await page.goto(path);
  await expect
    .poll(() =>
      page.evaluate(() => (window as unknown as Shell).__listeners['book-mutated']?.length)
    )
    .toBe(1);
}

/** Something wrote to the book: what reads answer from now on, then the event
 * `db::with_conn` emits (several for several commands). */
async function write(
  page: Page,
  answers: BackendMocks,
  generation = GENERATION,
  events = 1,
  domains?: string[]
) {
  await page.evaluate(
    ({ answers, generation, events, domains }) => {
      const w = window as unknown as Shell;
      Object.assign(w.__answers, answers);
      for (let i = 0; i < events; i += 1) {
        for (const id of w.__listeners['book-mutated'] ?? []) {
          w.__TAURI_INTERNALS__.runCallback(id, {
            event: 'book-mutated',
            id: 0,
            payload: { bookGeneration: generation, ...(domains ? { domains } : {}) }
          });
        }
      }
    },
    { answers, generation, events, domains }
  );
}

const count = (page: Page, cmd: string) =>
  page.evaluate((cmd) => (window as unknown as Shell).__calls.filter((c) => c === cmd).length, cmd);

/** Wait until no command has run for a while, then forget the calls so far. */
async function settled(page: Page) {
  let last = -1;
  await expect(async () => {
    const now = await page.evaluate(() => (window as unknown as Shell).__calls.length);
    const quiet = now === last;
    last = now;
    expect(quiet).toBe(true);
  }).toPass({ intervals: [400] });
}

async function resetCalls(page: Page) {
  await settled(page);
  await page.evaluate(() => ((window as unknown as Shell).__calls.length = 0));
}

test('a write refreshes the page, the summary and the badges once, then stays quiet', async ({
  page
}) => {
  await openPage(page, '/transactions');
  await expect(page.getByRole('link', { name: 'Corner shop' })).toBeVisible();
  await expect(page.getByText('EUR · 40 transactions')).toBeVisible();
  // The heatmap starts collapsed and reads nothing until it is shown.
  await page.getByRole('button', { name: 'Show activity' }).click();
  await resetCalls(page);

  // Three commands in a row count as one change.
  await write(
    page,
    {
      fetch_transactions: ledger('Corner shop, renamed'),
      fetch_home_data: home(41),
      fetch_nav_badges: { dueSchedules: 2, unclearedTransactions: 0 }
    },
    GENERATION,
    3
  );
  await expect(page.getByRole('link', { name: 'Corner shop, renamed' })).toBeVisible();
  await expect(page.getByText('EUR · 41 transactions')).toBeVisible();

  // The new summary, or a read, must not set off another round. Payees load
  // lazily on `/transactions` only when filtering by payee or bulk editing.
  await settled(page);
  for (const cmd of [
    'fetch_transactions',
    'fetch_transaction_heatmap',
    'fetch_account_list',
    'fetch_tags',
    'fetch_home_data',
    'fetch_nav_badges'
  ]) {
    expect(await count(page, cmd), cmd).toBe(1);
  }
  expect(await count(page, 'fetch_payees'), 'fetch_payees').toBe(0);
});

test('non-summary domain writes keep account catalog hot and skip session refresh', async ({
  page
}) => {
  await openPage(page, '/transactions');
  await expect(page.getByRole('link', { name: 'Corner shop' })).toBeVisible();
  await resetCalls(page);

  await write(page, {}, GENERATION, 1, ['reconcile']);
  await expect.poll(() => count(page, 'fetch_transactions')).toBe(1);
  await settled(page);
  expect(await count(page, 'fetch_home_data')).toBe(0);
  expect(await count(page, 'fetch_account_list')).toBe(0);
  expect(await count(page, 'fetch_tags')).toBe(0);
});

test('a write to a book that is no longer open is ignored', async ({ page }) => {
  await openPage(page, '/transactions');
  await expect(page.getByRole('link', { name: 'Corner shop' })).toBeVisible();
  await resetCalls(page);

  await write(page, { fetch_transactions: ledger('Other book') }, GENERATION - 1);
  await settled(page);
  expect(await page.evaluate(() => (window as unknown as Shell).__calls)).toEqual([]);
  await expect(page.getByRole('link', { name: 'Corner shop' })).toBeVisible();
});

test('selected rows and the scroll position survive a refresh', async ({ page }) => {
  await openPage(page, '/transactions');
  await page.getByRole('checkbox', { name: /Purchase 30\b/ }).click();
  const toolbar = page.getByRole('toolbar', { name: 'Bulk actions' });
  await expect(toolbar).toContainText('1 selected');
  const main = page.locator('#main-content');
  const top = await main.evaluate((el) => el.scrollTop);
  expect(top).toBeGreaterThan(0);

  await write(page, { fetch_transactions: ledger('Corner shop, renamed') });
  await expect(page.getByRole('link', { name: 'Corner shop, renamed' })).toBeAttached();
  await expect(toolbar).toContainText('1 selected');
  await expect(page.getByRole('checkbox', { name: /Purchase 30\b/ })).toBeChecked();
  expect(await main.evaluate((el) => el.scrollTop)).toBe(top);
});

test('unsaved ticks survive a refresh on the reconcile page', async ({ page }) => {
  await openPage(page, '/reconcile/bank?statement=2024-01-31');
  const mark = (name: string) => page.getByRole('checkbox', { name: `Mark ${name} cleared` });
  await page.getByLabel('Ending balance').fill('-20');
  await mark('Rent').click();
  await mark('Power').click();
  await expect(mark('Rent')).toBeChecked();
  await expect(mark('Power')).not.toBeChecked();
  await expect(mark('Café')).not.toBeChecked();

  // Elsewhere: the café was cleared and a new transaction posted.
  await write(page, {
    fetch_reconcile_info: reconcileInfo([
      candidate('s-rent', 'Rent', 'n'),
      candidate('s-cafe', 'Café', 'c'),
      candidate('s-power', 'Power', 'c'),
      candidate('s-gym', 'Gym', 'n')
    ])
  });
  await expect(mark('Gym')).not.toBeChecked();
  await expect(mark('Rent')).toBeChecked();
  await expect(mark('Power')).not.toBeChecked();
  await expect(mark('Café')).toBeChecked();
  // The refetch doesn't dim the table (`inert`), which would drop the focus.
  await expect(mark('Power')).toBeFocused();
  await expect(page.getByLabel('Ending balance')).toHaveValue('-20');

  // A second refresh compares with the refetched rows, not the first load.
  await resetCalls(page);
  await write(page, {});
  await expect.poll(() => count(page, 'fetch_reconcile_info')).toBe(1);
  await settled(page);
  await expect(mark('Rent')).toBeChecked();
  await expect(mark('Power')).not.toBeChecked();
});

test('an open transaction form keeps what was typed', async ({ page }) => {
  await openPage(page, '/transactions/new');
  const description = page.getByRole('combobox', { name: 'Description' });
  await description.fill('Half-typed');
  await page.getByRole('combobox', { name: 'Payee' }).fill('Someone new');
  await resetCalls(page);

  await write(page, {
    fetch_payees: [{ guid: 'p', name: 'Gadis', transactionCount: 1, lastUsed: '2024-01-03' }]
  });
  await expect.poll(() => count(page, 'fetch_payees')).toBe(1);
  await settled(page);
  await expect(description).toHaveValue('Half-typed');
  await expect(page.getByRole('combobox', { name: 'Payee' })).toHaveValue('Someone new');
});

test('an edit form keeps its changes when its transaction is refetched', async ({ page }) => {
  const detail = (description: string): CommandResults['fetch_transaction'] => ({
    transaction: {
      ...transaction('t0', description),
      attachmentCount: 0,
      splits: transaction('t0', description).splits.map((s) => ({
        ...s,
        accountDescription: null,
        accountCode: null,
        accountType: s.accountGuid === 'bank' ? 'BANK' : 'EXPENSE',
        commodity: 'EUR',
        quantity: null,
        reconcileState: 'n'
      }))
    },
    prevGuid: null,
    nextGuid: null
  });
  await openPage(page, '/transactions/t0/edit', {
    fetch_transaction: detail('Corner shop'),
    fetch_attachments: []
  });
  const description = page.getByRole('combobox', { name: 'Description' });
  await expect(description).toHaveValue('Corner shop');
  await description.fill('My edit');
  await resetCalls(page);

  await write(page, { fetch_transaction: detail('Renamed elsewhere') });
  await expect.poll(() => count(page, 'fetch_transaction')).toBe(1);
  await settled(page);
  await expect(description).toHaveValue('My edit');
  await expect(description).toBeFocused();
});

test('an open dialog and the register entry row keep what was typed', async ({ page }) => {
  await openPage(page, '/accounts/bank');
  const entry = page.getByRole('group', { name: 'New transaction' });
  const amount = entry.getByLabel(/^Amount/);
  await entry.getByRole('combobox', { name: 'Payee' }).fill('Market');
  await amount.fill('-12.50');
  await resetCalls(page);

  await write(page, {});
  await expect.poll(() => count(page, 'fetch_account_transactions')).toBe(1);
  await expect.poll(() => count(page, 'fetch_account_overview')).toBe(1);
  await settled(page);
  await expect(amount).toHaveValue('-12.50');
  await expect(amount).toBeFocused();
  await expect(entry.getByRole('combobox', { name: 'Payee' })).toHaveValue('Market');

  await page.getByRole('button', { name: 'Edit', exact: true }).click();
  const dialog = page.getByRole('dialog');
  await dialog.getByLabel('Name').fill('Renamed');
  await resetCalls(page);
  await write(page, {});
  await expect.poll(() => count(page, 'fetch_account_transactions')).toBe(1);
  await expect.poll(() => count(page, 'fetch_account_overview')).toBe(1);
  await settled(page);
  await expect(dialog.getByLabel('Name')).toHaveValue('Renamed');
});
