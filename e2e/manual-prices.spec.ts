import type { Page } from '@playwright/test';
import { accountListResult, type BackendMocks, expect, mockBackend, test } from './fixtures';

const HOLDING = {
  commodityGuid: 'c-fund',
  mnemonic: 'PENSION',
  fullName: 'Pension plan',
  namespace: 'FUND',
  shares: 10,
  costBasis: 1000,
  openCostBasis: 1000,
  marketValue: 1250,
  avgCostPerShare: 100,
  gainLoss: 250,
  unrealizedGain: 250,
  realizedGain: 0,
  dividends: 0,
  totalReturn: 250,
  basisWarning: null,
  xirr: null,
  allocationPct: 100,
  price: 125,
  prevPrice: 120,
  priceDate: '2024-06-01',
  accounts: []
};

type HoldingOverview = NonNullable<BackendMocks['fetch_holding_overview']>;

function mocks(detail: Partial<HoldingOverview>, readOnly = false): BackendMocks {
  return {
    fetch_active_book: { path: '/tmp/test.spendo' },
    fetch_home_data: {
      hasData: true,
      bookGeneration: 0,
      summary: {
        currency: 'EUR',
        totalAccounts: 3,
        totalTransactions: 2,
        earliestDate: '2024-01-10',
        latestDate: '2024-06-01',
        netWorth: 1250,
        readOnly,
        minWriterVersion: readOnly ? 7 : null
      }
    },
    fetch_nav_badges: { dueSchedules: 0, unclearedTransactions: 0 },
    fetch_symbol_overrides: [],
    fetch_holding_overview: {
      holding: HOLDING,
      dividendHistory: [],
      dividendAccounts: [],
      openLots: [],
      priceHistory: [],
      manualPricesOnly: false,
      valueTrend: [],
      ...detail
    },
    fetch_holding_transactions: {
      transactions: [],
      total: 0,
      page: 1,
      pageSize: 25,
      totalPages: 1
    },
    fetch_account_list: accountListResult({ trees: [] }),
    save_manual_price: {
      guid: 'c-fund-2024-06-02-manual',
      date: '2024-06-02',
      price: 12.5,
      currency: 'EUR',
      source: 'manual'
    },
    delete_manual_price: null,
    set_manual_prices_only: null
  };
}

const PRICED: Partial<HoldingOverview> = {
  priceHistory: [
    { guid: 'c-fund-2024-05-31', date: '2024-05-31', price: 120, currency: 'EUR', source: 'yahoo' },
    {
      guid: 'c-fund-2024-06-01-manual',
      date: '2024-06-01',
      price: 125,
      currency: 'EUR',
      source: 'manual'
    }
  ]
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

async function openPrices(page: Page, backend: BackendMocks) {
  await mockBackend(page, backend);
  await recordCalls(page);
  await page.goto('/portfolio/c-fund');
  await page.getByRole('tab', { name: 'Prices' }).click();
}

test('adds a price by hand to a holding without prices', async ({ page }) => {
  await openPrices(page, mocks({}));
  const panel = page.getByRole('tabpanel');
  await expect(panel.getByText('Set the Yahoo symbol and hit refresh')).toBeVisible();
  await panel.getByRole('button', { name: 'Add price' }).click();

  const dialog = page.getByRole('dialog');
  await expect(dialog.getByRole('heading', { name: 'Add price' })).toBeVisible();
  await dialog.getByLabel('Price').fill('12.5.0');
  await dialog.getByRole('button', { name: 'Add price' }).click();
  await expect(dialog.getByText('Enter the price as a number, like 12.34')).toBeVisible();
  expect(await callsTo(page, 'save_manual_price')).toHaveLength(0);

  await dialog.getByLabel('Price').fill('12,5');
  await dialog.getByRole('button', { name: 'Add price' }).click();
  await expect(dialog).toBeHidden();
  const [save] = await callsTo(page, 'save_manual_price');
  expect(save.args.input).toMatchObject({ commodityGuid: 'c-fund', guid: null, price: '12,5' });
  expect((save.args.input as { date: string }).date).toMatch(/^\d{4}-\d{2}-\d{2}$/);
  await expect(page.getByText('Price added')).toBeVisible();
});

test('edits and deletes only manual prices', async ({ page }) => {
  await openPrices(page, mocks(PRICED));
  const panel = page.getByRole('tabpanel');
  await expect(panel.getByRole('cell', { name: 'Manual' })).toBeVisible();
  await expect(panel.getByRole('cell', { name: 'Yahoo Finance' })).toBeVisible();
  const edit = panel.getByRole('button', { name: /^Edit price for/ });
  await expect(edit).toHaveCount(1);
  await edit.click();

  const dialog = page.getByRole('dialog');
  await expect(dialog.getByRole('heading', { name: 'Edit price' })).toBeVisible();
  await expect(dialog.getByLabel('Price')).toHaveValue('125');
  await dialog.getByRole('button', { name: 'Delete' }).click();
  await dialog.getByRole('button', { name: 'Confirm delete' }).click();
  await expect(dialog).toBeHidden();
  const [del] = await callsTo(page, 'delete_manual_price');
  expect(del.args).toEqual({ guid: 'c-fund-2024-06-01-manual' });
});

test('marks a holding as priced by hand only', async ({ page }) => {
  await openPrices(page, mocks(PRICED));
  await page.getByRole('switch').click();
  await expect(page.getByText('Refresh will skip this holding')).toBeVisible();
  const [call] = await callsTo(page, 'set_manual_prices_only');
  expect(call.args).toEqual({ commodityGuid: 'c-fund', manualOnly: true });
});

test('a failed toggle leaves the switch as the book has it', async ({ page }) => {
  const backend = mocks(PRICED);
  delete backend.set_manual_prices_only;
  await openPrices(page, backend);
  await page.getByRole('switch').click();
  await expect(page.getByText('unmocked command: set_manual_prices_only')).toBeVisible();
  await expect(page.getByRole('switch')).not.toBeChecked();
});

test('a read-only book shows prices without changing them', async ({ page }) => {
  await openPrices(page, mocks(PRICED, true));
  const panel = page.getByRole('tabpanel');
  await expect(panel.getByRole('cell', { name: 'Manual' })).toBeVisible();
  await expect(page.getByRole('button', { name: 'Add price' })).toHaveCount(0);
  await expect(panel.getByRole('button', { name: /^Edit price for/ })).toHaveCount(0);
  await expect(page.getByRole('switch')).toBeDisabled();
});
