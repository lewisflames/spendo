import type { Page } from '@playwright/test';
import { toUnits, ZERO_UNITS } from '../src/lib/utils/units';
import { accountsResult, type BackendMocks, expect, mockBackend, test } from './fixtures';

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

/** An open book with two accounts and nothing due. */
const OPEN_BOOK: BackendMocks = {
  fetch_active_book: { path: '/tmp/test.spendo' },
  fetch_home_data: {
    hasData: true,
    bookGeneration: 0,
    summary: {
      currency: 'EUR',
      totalAccounts: 2,
      totalTransactions: 0,
      earliestDate: null,
      latestDate: null,
      netWorth: 0,
      readOnly: false,
      minWriterVersion: null
    }
  },
  fetch_nav_badges: { dueSchedules: 0, unclearedTransactions: 0 },
  fetch_accounts: accountsResult({
    trees: [account('bank', 'Bank', 'BANK'), account('food', 'Groceries', 'EXPENSE')],
    byType: {},
    totalAccounts: 2,
    reportCurrency: 'EUR',
    retainedEarnings: ZERO_UNITS,
    unrealizedGains: ZERO_UNITS
  })
};

const RECIPES = Array.from({ length: 8 }, (_, i) => ({
  description: `Groceries shop ${i}`,
  splits: [
    { accountGuid: 'food', amount: '10', quantity: '', showQuantity: false, memo: '' },
    { accountGuid: 'bank', amount: '-10', quantity: '', showQuantity: false, memo: '' }
  ]
}));

async function openNewTransaction(page: Page) {
  await mockBackend(page, OPEN_BOOK);
  await page.addInitScript((recipes) => {
    localStorage.setItem('tx-recent-recipes', JSON.stringify(recipes));
  }, RECIPES);
  await page.goto('/transactions/new');
  await expect(page.getByRole('heading', { name: 'New transaction' })).toBeVisible();
  return page.getByRole('combobox', { name: 'Description' });
}

test('arrow keys move through description suggestions', async ({ page }) => {
  const input = await openNewTransaction(page);
  await input.pressSequentially('gro');
  const options = page.getByRole('option');
  await expect(options).toHaveCount(8);

  await input.press('ArrowDown');
  await expect(options.nth(0)).toHaveAttribute('aria-selected', 'true');
  for (let i = 0; i < 6; i++) await input.press('ArrowDown');
  await expect(options.nth(6)).toHaveAttribute('aria-selected', 'true');
  await expect(options.nth(6)).toBeInViewport();

  await input.press('Enter');
  await expect(input).toHaveValue('Groceries shop 6');
  await expect(options).toHaveCount(0);
});

test('typing a description alone does not flag the untouched splits', async ({ page }) => {
  const input = await openNewTransaction(page);
  await input.pressSequentially('Coffee');
  await expect(page.getByText('Add an amount to every split.')).toBeHidden();
  await expect(page.getByText(/choose an account/)).toHaveCount(0);
});

test('tags typed or picked are saved with the transaction', async ({ page }) => {
  await mockBackend(page, {
    ...OPEN_BOOK,
    fetch_tags: [{ guid: 'g-trip', name: 'Summer trip', transactionCount: 3, lastUsed: null }],
    create_transaction: 'new-guid'
  });
  await page.addInitScript((recipes) => {
    localStorage.setItem('tx-recent-recipes', JSON.stringify(recipes));
    type Invoke = (cmd: string, args: unknown) => Promise<unknown>;
    const internals = (window as unknown as Record<string, { invoke: Invoke }>).__TAURI_INTERNALS__;
    const invoke = internals.invoke;
    const calls: { cmd: string; args: unknown }[] = [];
    Object.assign(window, { __calls: calls });
    internals.invoke = (cmd: string, args: unknown) => {
      calls.push({ cmd, args });
      return invoke(cmd, args);
    };
  }, RECIPES);
  await page.goto('/transactions/new');

  const description = page.getByRole('combobox', { name: 'Description' });
  await description.fill('Groceries shop 0');
  await page.getByRole('option', { name: /Groceries shop 0/ }).click();

  const tags = page.getByRole('combobox', { name: 'Tags' });
  await tags.fill('work,');
  await tags.fill('summ');
  await tags.press('ArrowDown');
  await tags.press('Enter');
  await expect(page.getByRole('button', { name: 'Remove tag work' })).toBeVisible();
  await expect(page.getByRole('button', { name: 'Remove tag Summer trip' })).toBeVisible();
  await tags.press('Backspace');
  await expect(page.getByRole('button', { name: 'Remove tag Summer trip' })).toHaveCount(0);
  await tags.fill('Summer trip');
  await tags.press('Enter');

  await page.getByRole('button', { name: 'Create transaction' }).click();
  await expect
    .poll(() =>
      page.evaluate(
        () =>
          (
            window as unknown as { __calls: { cmd: string; args: { input: { tags: string[] } } }[] }
          ).__calls.find((c) => c.cmd === 'create_transaction')?.args.input.tags
      )
    )
    .toEqual(['work', 'Summer trip']);
});

test('a remembered description fills its payee, which is saved', async ({ page }) => {
  await mockBackend(page, {
    ...OPEN_BOOK,
    fetch_payees: [{ guid: 'p-auvasa', name: 'Auvasa', transactionCount: 35, lastUsed: null }],
    create_transaction: 'new-guid'
  });
  await page.addInitScript(
    (recipe) => {
      localStorage.setItem('tx-recent-recipes', JSON.stringify([recipe]));
      type Invoke = (cmd: string, args: unknown) => Promise<unknown>;
      const internals = (window as unknown as Record<string, { invoke: Invoke }>)
        .__TAURI_INTERNALS__;
      const invoke = internals.invoke;
      const calls: { cmd: string; args: unknown }[] = [];
      Object.assign(window, { __calls: calls });
      internals.invoke = (cmd: string, args: unknown) => {
        calls.push({ cmd, args });
        return invoke(cmd, args);
      };
    },
    { ...RECIPES[0], description: 'Bus pass top-up', payee: 'Auvasa' }
  );
  await page.goto('/transactions/new');

  await page.getByRole('combobox', { name: 'Description' }).fill('Bus pass');
  await page.getByRole('option', { name: /Bus pass top-up/ }).click();
  await expect(page.getByRole('combobox', { name: 'Payee' })).toHaveValue('Auvasa');

  await page.getByRole('button', { name: 'Create transaction' }).click();
  await expect
    .poll(() =>
      page.evaluate(
        () =>
          (
            window as unknown as { __calls: { cmd: string; args: { input: { payee: string } } }[] }
          ).__calls.find((c) => c.cmd === 'create_transaction')?.args.input.payee
      )
    )
    .toBe('Auvasa');
});

const split = (
  guid: string,
  accountGuid: string,
  accountName: string,
  amount: number,
  reconcileState: string
) => ({
  guid,
  accountGuid,
  accountName,
  amount: toUnits(amount),
  quantity: null,
  commodity: 'EUR',
  memo: null,
  reconcileState,
  accountDescription: null,
  accountCode: null
});

/** A transaction whose bank side a statement reconciled. */
const RECONCILED_TX = {
  guid: 'tx-1',
  postDate: '2024-03-01',
  description: 'Weekly shop',
  num: null,
  notes: null,
  totalAmount: toUnits(42.1),
  attachmentCount: 0,
  tags: [],
  payee: null,
  splits: [
    split('s-bank', 'bank', 'Bank', -42.1, 'y'),
    split('s-food', 'food', 'Groceries', 42.1, 'n')
  ]
};

type UpdateCall = {
  cmd: string;
  args: {
    input: { description: string | null; unreconcile?: boolean; splits: { guid?: string }[] };
  };
};

async function openReconciledEdit(page: Page) {
  await mockBackend(page, {
    ...OPEN_BOOK,
    fetch_transaction: { transaction: RECONCILED_TX, prevGuid: null, nextGuid: null },
    update_transaction: null
  });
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
  await page.goto('/transactions/tx-1/edit');
  await expect(page.getByRole('heading', { name: 'Edit transaction' })).toBeVisible();
}

const updateCall = (page: Page) =>
  page.evaluate(() =>
    (window as unknown as { __calls: UpdateCall[] }).__calls.find(
      (c) => c.cmd === 'update_transaction'
    )
  );

test('renaming a reconciled transaction saves without asking to unreconcile', async ({ page }) => {
  await openReconciledEdit(page);
  await page.getByRole('combobox', { name: 'Description' }).fill('Corner shop');
  await page.getByRole('button', { name: 'Save changes' }).click();

  await expect
    .poll(async () => (await updateCall(page))?.args.input.description)
    .toBe('Corner shop');
  const call = await updateCall(page);
  expect(call?.args.input.unreconcile).toBe(false);
  expect(call?.args.input.splits.map((s) => s.guid)).toEqual(['s-bank', 's-food']);
  await expect(page.getByRole('heading', { name: 'Save and unreconcile?' })).toHaveCount(0);
});

test('changing a reconciled split amount asks to unreconcile first', async ({ page }) => {
  await openReconciledEdit(page);
  await page.getByRole('textbox', { name: /Bank amount/ }).fill('-40');
  await page.getByRole('textbox', { name: /Groceries amount/ }).fill('40');
  await page.getByRole('button', { name: 'Save changes' }).click();

  const dialog = page.getByRole('dialog', { name: 'Save and unreconcile?' });
  await expect(dialog).toContainText('1 cleared or reconciled split');
  expect(await updateCall(page)).toBeUndefined();
  await dialog.getByRole('button', { name: 'Save anyway' }).click();
  await expect.poll(async () => (await updateCall(page))?.args.input.unreconcile).toBe(true);
});

const AUVASA = { guid: 'p-auvasa', name: 'Auvasa', transactionCount: 35, lastUsed: '2024-11-12' };

/** Auvasa's last transaction: 12.50 from the bank to groceries. */
const AUVASA_TEMPLATE = {
  transactionGuid: 'tx-last',
  postDate: '2024-11-12',
  splits: [
    { accountGuid: 'food', amount: toUnits(12.5), quantity: null },
    { accountGuid: 'bank', amount: toUnits(-12.5), quantity: null }
  ]
};

/** A book with Auvasa, counting `fetch_payee_template` calls in `window.__templateCalls`. */
async function mockPayeeBook(page: Page, extra: BackendMocks = {}) {
  await mockBackend(page, {
    ...OPEN_BOOK,
    fetch_payees: [AUVASA],
    fetch_payee_template: AUVASA_TEMPLATE,
    ...extra
  });
  // After mockBackend, which replaces the IPC internals.
  await page.addInitScript(() => {
    type Invoke = (cmd: string, args: unknown) => Promise<unknown>;
    const internals = (window as unknown as Record<string, { invoke: Invoke }>).__TAURI_INTERNALS__;
    const invoke = internals.invoke;
    const w = window as unknown as { __templateCalls: number };
    w.__templateCalls = 0;
    internals.invoke = (cmd: string, args: unknown) => {
      if (cmd === 'fetch_payee_template') w.__templateCalls += 1;
      return invoke(cmd, args);
    };
  });
}

const templateCalls = (page: Page) =>
  page.evaluate(() => (window as unknown as { __templateCalls: number }).__templateCalls);

async function openNewWithPayees(page: Page) {
  await page.goto('/transactions/new');
  await expect(page.getByRole('heading', { name: 'New transaction' })).toBeVisible();
}

async function pickAuvasa(page: Page) {
  await page.getByRole('combobox', { name: 'Payee' }).fill('Auv');
  await page.getByRole('option', { name: /Auvasa/ }).click();
  await expect(page.getByRole('combobox', { name: 'Payee' })).toHaveValue('Auvasa');
}

test('picking a payee fills a new transaction from its last one, and Clear undoes it', async ({
  page
}) => {
  await mockPayeeBook(page);
  await openNewWithPayees(page);

  await pickAuvasa(page);
  await expect(page.getByRole('textbox', { name: 'Groceries amount' })).toHaveValue('12.5');
  await expect(page.getByRole('textbox', { name: 'Bank amount' })).toHaveValue('-12.5');
  const note = page.getByRole('status').filter({ hasText: 'Splits filled from' });
  await expect(note).toContainText('12 Nov 2024');

  await note.getByRole('button', { name: 'Clear' }).click();
  await expect(note).toHaveCount(0);
  await expect(page.getByRole('textbox', { name: 'Split 1 amount' })).toHaveValue('');
  await expect(page.getByRole('textbox', { name: 'Split 2 amount' })).toHaveValue('');
  await expect(page.getByRole('combobox', { name: 'Payee' })).toHaveValue('Auvasa');
});

test('a payee never overwrites splits the user has edited', async ({ page }) => {
  await mockPayeeBook(page);
  await openNewWithPayees(page);

  await page.getByRole('textbox', { name: 'Split 1 amount' }).fill('3');
  await pickAuvasa(page);
  await expect(page.getByRole('textbox', { name: 'Split 1 amount' })).toHaveValue('3');
  await expect(page.getByText('Splits filled from')).toHaveCount(0);
  expect(await templateCalls(page)).toBe(0);
});

test('editing a filled split hides Clear', async ({ page }) => {
  await mockPayeeBook(page);
  await openNewWithPayees(page);

  await pickAuvasa(page);
  const amount = page.getByRole('textbox', { name: 'Groceries amount' });
  await expect(amount).toHaveValue('12.5');
  await amount.fill('14');
  await expect(page.getByText('Splits filled from')).toHaveCount(0);
});

test('picking a payee while editing fills nothing', async ({ page }) => {
  await mockPayeeBook(page, {
    fetch_transaction: { transaction: RECONCILED_TX, prevGuid: null, nextGuid: null }
  });
  await page.goto('/transactions/tx-1/edit');
  await expect(page.getByRole('heading', { name: 'Edit transaction' })).toBeVisible();

  await pickAuvasa(page);
  await expect(page.getByRole('textbox', { name: 'Bank amount' })).toHaveValue('-42.1');
  expect(await templateCalls(page)).toBe(0);
});

test('the payee fill can be turned off', async ({ page }) => {
  await mockPayeeBook(page);
  await page.addInitScript(() => {
    localStorage.setItem('spendo-settings', JSON.stringify({ fillFromPayee: false }));
  });
  await openNewWithPayees(page);

  await pickAuvasa(page);
  await expect(page.getByRole('textbox', { name: 'Split 1 amount' })).toHaveValue('');
  expect(await templateCalls(page)).toBe(0);
});
