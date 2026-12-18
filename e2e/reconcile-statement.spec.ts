import type { Page } from '@playwright/test';
import { toUnits } from '../src/lib/utils/units';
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

type ReconcileInfo = NonNullable<BackendMocks['fetch_reconcile_info']>;
type Candidate = ReconcileInfo['candidates'][number];

const candidate = (
  splitGuid: string,
  postDate: string,
  description: string,
  amount: number
): Candidate => ({
  splitGuid,
  txGuid: `tx-${splitGuid}`,
  postDate,
  description,
  num: null,
  memo: null,
  amount: toUnits(amount),
  reconcileState: 'n',
  counterAccounts: []
});

/** March in the book: rent and salary are on the statement (salary two days
 * off), the café isn't, and the statement's grocer isn't in the book yet. */
const INFO: ReconcileInfo = {
  accountGuid: 'bank',
  accountName: 'Checking',
  accountDescription: null,
  accountType: 'BANK',
  commodity: 'EUR',
  statementDate: '2026-03-31',
  startingBalance: toUnits(2000),
  candidates: [
    candidate('s-rent', '2026-03-01', 'Rent', -800),
    candidate('s-salary', '2026-03-05', 'Salary', 2000),
    candidate('s-cafe', '2026-03-10', 'Café', -4.5)
  ],
  lastReconciledDate: '2026-02-28',
  lastReconciledCount: 3
};

/** What the reload after creating the grocer returns. */
const INFO_AFTER_CREATE: ReconcileInfo = {
  ...INFO,
  candidates: [...INFO.candidates, candidate('s-grocer', '2026-03-15', 'GROCER 123', -25.3)]
};

const row = (
  key: number,
  postDate: string,
  description: string,
  amount: number,
  balance: number
) => ({
  key,
  postDate,
  description,
  amount: toUnits(amount),
  balance: toUnits(balance),
  error: null
});

const BOOK: BackendMocks = {
  fetch_active_book: { path: '/tmp/test.spendo' },
  fetch_home_data: {
    hasData: true,
    bookGeneration: 0,
    summary: {
      currency: 'EUR',
      totalAccounts: 3,
      totalTransactions: 3,
      earliestDate: '2026-03-01',
      latestDate: '2026-03-10',
      netWorth: 0,
      readOnly: false,
      minWriterVersion: null
    }
  },
  fetch_nav_badges: { dueSchedules: 0, unclearedTransactions: 3 },
  get_book_settings: bookSettings(),
  fetch_account_list: accountListResult({
    trees: [
      account('bank', 'Checking', 'BANK'),
      account('food', 'Groceries', 'EXPENSE'),
      account('salary', 'Salary', 'INCOME')
    ],
    totalAccounts: 3
  }),
  fetch_payees: [],
  fetch_tags: [],
  fetch_reconcile_info: INFO,
  fetch_reconcile_summaries: [],
  csv_detect: {
    encoding: 'utf-8',
    delimiter: ',',
    hasHeader: true,
    headers: ['Date', 'Description', 'Amount', 'Balance'],
    columnCount: 4,
    rowCount: 3,
    sampleRows: [['01/03/2026', 'RENT MARCH', '-800.00', '1200.00']],
    filename: 'march.csv',
    sha256: 'abc',
    signature: 'sig',
    preset: null
  },
  // Newest first, like many banks export.
  parse_statement_csv: {
    filename: 'march.csv',
    rows: [
      row(0, '2026-03-15', 'GROCER 123', -25.3, 3174.7),
      row(1, '2026-03-03', 'ACME SALARY', 2000, 3200),
      row(2, '2026-03-01', 'RENT MARCH', -800, 1200)
    ]
  },
  create_transaction: 'tx-grocer',
  finish_reconciliation: {
    reconciledCount: 3,
    startingBalance: toUnits(2000),
    endingBalance: toUnits(3174.7),
    statementFileCount: 2
  },
  fetch_reconcile_statements: { pending: [], finished: [] }
};

const statementFile = (guid: string, filename: string, mimeType = 'application/pdf') => ({
  guid,
  filename,
  mimeType,
  byteSize: 2048,
  createdAt: '2026-02-03T10:00:00Z'
});

type Call = { cmd: string; args: Record<string, unknown> };

/**
 * Run as the desktop app would: `isTauri()` holds, event listeners register
 * through `plugin:event|listen` (other plugin calls answer null), every call
 * is recorded, and the reconcile reload after a create sees the new split.
 */
async function desktopShell(page: Page, afterCreate: ReconcileInfo) {
  await page.addInitScript((afterCreate: ReconcileInfo) => {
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
      if (cmd === 'fetch_reconcile_info' && calls.some((c) => c.cmd === 'create_transaction'))
        return structuredClone(afterCreate);
      const result = await invoke(cmd, args);
      if (cmd === 'create_transaction') {
        for (const id of listeners['book-mutated'] ?? []) {
          internals.runCallback(id, {
            event: 'book-mutated',
            id: 0,
            payload: { bookGeneration: 0 }
          });
        }
      }
      return result;
    };
  }, afterCreate);
}

/** Drop files on the window, the way Tauri reports an OS file drop. */
async function dropFiles(page: Page, paths: string[]) {
  await page.evaluate((paths) => {
    const w = window as unknown as {
      __listeners: Record<string, number[]>;
      __TAURI_INTERNALS__: { runCallback: (id: number, data: unknown) => void };
    };
    for (const event of ['tauri://drag-enter', 'tauri://drag-drop']) {
      for (const id of w.__listeners[event] ?? []) {
        w.__TAURI_INTERNALS__.runCallback(id, {
          event,
          id: 0,
          payload: { paths, position: { x: 10, y: 10 } }
        });
      }
    }
  }, paths);
}

function callsTo(page: Page, cmd: string): Promise<Call[]> {
  return page.evaluate(
    (cmd) => (window as unknown as { __calls: Call[] }).__calls.filter((c) => c.cmd === cmd),
    cmd
  );
}

test('a dropped statement ticks matches, creates the missing row and finishes', async ({
  page
}) => {
  await mockBackend(page, BOOK);
  await desktopShell(page, INFO_AFTER_CREATE);
  await page.goto('/reconcile/bank');
  await expect(page.getByRole('heading', { name: 'Reconcile Checking' })).toBeVisible();
  await expect
    .poll(async () => (await callsTo(page, 'plugin:event|listen')).length)
    .toBeGreaterThan(0);

  // Drop → the columns dialog (no saved mapping yet) with the guessed columns.
  await dropFiles(page, ['/home/me/Downloads/march.csv']);
  const columns = page.getByRole('dialog', { name: 'Statement columns' });
  await expect(columns).toBeVisible();
  await columns.getByRole('button', { name: 'Match statement' }).click();
  await expect(columns).toBeHidden();

  const parse = (await callsTo(page, 'parse_statement_csv'))[0];
  expect(parse.args.input).toMatchObject({
    path: '/home/me/Downloads/march.csv',
    fileSha256: 'abc',
    mapping: { dateCol: 0, descCol: 1, amountCol: 2, balanceCol: 3 },
    rememberForAccount: 'bank'
  });

  // Match: the balance column fills the ending balance and date; rent and
  // salary are ticked, the grocer and the café are each on one side only.
  const match = page.getByRole('region', { name: 'Statement match' });
  await expect(match).toBeVisible();
  await expect(page.getByLabel('Ending balance')).toHaveValue(/^3174\.70?$/);
  await expect(page).toHaveURL(/statement=2026-03-15/);
  await expect(page.getByRole('checkbox', { name: 'Mark Rent cleared' })).toBeChecked();
  await expect(page.getByRole('checkbox', { name: 'Mark Salary cleared' })).toBeChecked();
  await expect(page.getByRole('checkbox', { name: 'Mark Café cleared' })).not.toBeChecked();
  const missing = match.getByRole('region', { name: /On the statement, not in the book/ });
  await expect(missing.getByRole('row')).toHaveCount(1);
  const bookOnly = match.getByRole('region', { name: /In the book, not on the statement/ });
  await expect(bookOnly.getByRole('row', { name: /Café/ })).toBeVisible();

  // Create the missing grocer from the statement row.
  await missing.getByRole('button', { name: 'Create GROCER 123' }).click();
  const create = page.getByRole('dialog', { name: 'Create from the statement' });
  await expect(create.getByRole('combobox', { name: 'Description' })).toHaveValue('GROCER 123');
  await expect(create.getByRole('textbox', { name: /^Amount/ })).toHaveValue('25.3');
  await create.getByRole('combobox', { name: 'Category' }).click();
  await page.getByRole('option', { name: /Groceries/ }).click();
  await create.getByRole('button', { name: 'Create transaction' }).click();
  await expect(create).toBeHidden();

  const created = (await callsTo(page, 'create_transaction'))[0];
  expect(created.args.input).toMatchObject({
    postDate: '2026-03-15',
    description: 'GROCER 123',
    splits: [
      { accountGuid: 'bank', amount: toUnits(-25.3) },
      { accountGuid: 'food', amount: toUnits(25.3) }
    ]
  });

  // The reload brings the new split in, matched and ticked; the difference is zero.
  await expect(page.getByRole('checkbox', { name: 'Mark GROCER 123 cleared' })).toBeChecked();
  await expect(page.getByRole('checkbox', { name: 'Mark Rent cleared' })).toBeChecked();
  await expect(missing.getByRole('row')).toHaveCount(0);

  // Finish keeps the matched CSV by default; a PDF dropped on the dialog
  // joins it, anything else is skipped.
  await page.getByRole('button', { name: 'Finish reconciliation' }).click();
  const confirm = page.getByRole('dialog', { name: 'Finish reconciliation?' });
  await expect(confirm.getByText('march.csv')).toBeVisible();
  await dropFiles(page, ['/home/me/Downloads/march.pdf', '/home/me/Downloads/notes.docx']);
  await expect(confirm.getByText('march.pdf')).toBeVisible();
  await expect(confirm.getByText('notes.docx')).toHaveCount(0);
  await expect(confirm.getByText('2 files will be kept')).toBeVisible();

  // Finish sends exactly the three matched splits and both files.
  await confirm.getByRole('button', { name: 'Finish reconciliation' }).click();
  await expect.poll(async () => (await callsTo(page, 'finish_reconciliation')).length).toBe(1);
  const finish = (await callsTo(page, 'finish_reconciliation'))[0];
  const input = finish.args.input as {
    endingBalance: number;
    updates: { splitGuid: string }[];
    statementPaths: string[];
  };
  expect(input.endingBalance).toBe(toUnits(3174.7));
  expect(input.updates.map((u) => u.splitGuid).sort()).toEqual(['s-grocer', 's-rent', 's-salary']);
  expect(input.statementPaths).toEqual([
    '/home/me/Downloads/march.csv',
    '/home/me/Downloads/march.pdf'
  ]);
  await expect(page.getByText('Reconciled 3 splits and kept 2 statement files')).toBeVisible();
});

test('finished statements list their files, open and delete them', async ({ page }) => {
  await mockBackend(page, {
    ...BOOK,
    fetch_reconcile_statements: {
      pending: [statementFile('f-waiting', 'february.csv', 'text/csv')],
      finished: [
        {
          guid: 'batch-jan',
          finishedAt: '2026-02-03T10:00:00Z',
          throughDate: '2026-01-31',
          splitCount: 9,
          files: [statementFile('f-jan', 'january.pdf')]
        }
      ]
    },
    open_reconcile_statement_file: null,
    delete_reconcile_statement_file: null
  });
  await desktopShell(page, INFO_AFTER_CREATE);
  await page.goto('/reconcile/bank');

  const history = page.getByRole('region', { name: 'Finished statements' });
  await expect(history.getByText('Through')).toBeVisible();
  await expect(history.getByText('9 splits')).toBeVisible();
  await expect(history.getByText('Waiting for Finish')).toBeVisible();

  await history.getByRole('button', { name: 'january.pdf', exact: true }).click();
  await expect
    .poll(async () => (await callsTo(page, 'open_reconcile_statement_file')).length)
    .toBe(1);
  expect((await callsTo(page, 'open_reconcile_statement_file'))[0].args).toEqual({ guid: 'f-jan' });

  await history.getByRole('button', { name: 'Delete january.pdf' }).click();
  await history.getByRole('button', { name: 'Delete', exact: true }).click();
  await expect
    .poll(async () => (await callsTo(page, 'delete_reconcile_statement_file')).length)
    .toBe(1);
  expect((await callsTo(page, 'delete_reconcile_statement_file'))[0].args).toEqual({
    guid: 'f-jan'
  });
});

test('a read-only book still lists and opens finished statements', async ({ page }) => {
  await mockBackend(page, {
    ...BOOK,
    fetch_home_data: {
      hasData: true,
      bookGeneration: 0,
      summary: {
        currency: 'EUR',
        totalAccounts: 3,
        totalTransactions: 3,
        earliestDate: '2026-03-01',
        latestDate: '2026-03-10',
        netWorth: 0,
        readOnly: true,
        minWriterVersion: 9
      }
    },
    fetch_book_holder: null,
    fetch_reconcile_statements: {
      pending: [],
      finished: [
        {
          guid: 'batch-jan',
          finishedAt: '2026-02-03T10:00:00Z',
          throughDate: '2026-01-31',
          splitCount: 9,
          files: [statementFile('f-jan', 'january.pdf')]
        }
      ]
    },
    open_reconcile_statement_file: null
  });
  await desktopShell(page, INFO_AFTER_CREATE);
  await page.goto('/reconcile/bank');

  await expect(page.getByText('This book is read-only')).toBeVisible();
  const history = page.getByRole('region', { name: 'Finished statements' });
  await history.getByRole('button', { name: 'january.pdf', exact: true }).click();
  await expect
    .poll(async () => (await callsTo(page, 'open_reconcile_statement_file')).length)
    .toBe(1);
  await expect(history.getByRole('button', { name: /^Delete/ })).toHaveCount(0);
  await expect(history.getByRole('button', { name: /^Add file/ })).toHaveCount(0);
});
