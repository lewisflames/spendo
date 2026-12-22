import type {
  AccountNode,
  DetailTransaction,
  SplitDetail,
  TransactionDetail
} from '../src/lib/tauri';
import { addUnits, negUnits, sumUnits, toUnits, ZERO_UNITS } from '../src/lib/utils/units';
import type { BackendMocks } from './fixtures';
import { DEMO_BOOK, SCHEDULES, TODAY } from './screenshots/demo-book';

/**
 * The demo book's answers for the pages the screenshots don't visit (details,
 * forms, dialogs, the import wizard). Figures only need to be plausible and
 * varied: overdue and paused schedules, cleared and reconciled splits, gains
 * and losses, rows that fail to import.
 */

/** Guids the detail routes open. */
export const DEMO = {
  account: 'acct-checking',
  transaction: 'tx-detail',
  schedule: SCHEDULES[0].guid,
  holding: 'cmdty-vwrl',
  budgetAccount: 'exp-groceries',
  conflictCopy: 'Household.sync-conflict-20261018-143022-ABCDEF7.spendo'
} as const;

const YEAR = Number(TODAY.slice(0, 4));

function findNode(guid: string, nodes: AccountNode[] = DEMO_BOOK.fetch_accounts.trees) {
  const stack = [...nodes];
  for (let node = stack.pop(); node; node = stack.pop()) {
    if (node.guid === guid) return node;
    stack.push(...node.children);
  }
  throw new Error(`No account ${guid} in the demo book`);
}

// ── Transaction detail ──

const split = (
  key: string,
  accountGuid: string,
  amount: number,
  reconcileState: string,
  memo: string | null = null
): SplitDetail => ({
  guid: `${DEMO.transaction}-${key}`,
  accountGuid,
  accountName: findNode(accountGuid).name,
  accountType: findNode(accountGuid).accountType,
  amount: toUnits(amount),
  quantity: null,
  commodity: 'EUR',
  memo,
  reconcileState,
  accountDescription: null,
  accountCode: null
});

const TRANSACTION: TransactionDetail = {
  guid: DEMO.transaction,
  postDate: '2026-10-08',
  description: 'Weekly groceries',
  num: '1042',
  notes: 'Split with the household account',
  splits: [
    split('a', 'acct-card', -112.7, 'y'),
    split('b', 'exp-groceries', 98.5, 'n', 'Food'),
    split('c', 'exp-shopping', 14.2, 'c', 'Kitchen towels')
  ],
  totalAmount: toUnits(-112.7),
  attachmentCount: 2,
  tags: [{ guid: 'tag-household', name: 'household' }],
  payee: { guid: 'payee-grocer', name: 'Daily Greens Market' }
};

// ── Account detail ──

function ledger(): DetailTransaction[] {
  const rows = [
    ['2026-10-17', 'Pay credit card', 'acct-card', -861.4, 'n'],
    ['2026-10-16', 'Monthly investment', 'acct-vwrl', -1000, 'c'],
    ['2026-10-15', 'Salary', 'inc-salary', 4850, 'y'],
    ['2026-10-02', 'Home and car insurance', 'exp-insurance', -68.4, 'y'],
    ['2026-10-01', 'Rent', 'exp-rent', -1350, 'y']
  ] as const;
  let balance = findNode(DEMO.account).balance;
  return rows.map(([postDate, description, counter, amount, reconcileState], i) => {
    const other = findNode(counter);
    const units = toUnits(amount);
    const row: DetailTransaction = {
      guid: `tx-ledger-${i}`,
      postDate,
      description,
      num: null,
      notes: null,
      payee: null,
      splits: [
        {
          guid: `tx-ledger-${i}-a`,
          accountGuid: DEMO.account,
          accountName: 'Checking',
          accountDescription: null,
          accountType: 'BANK',
          amount: units,
          memo: null
        },
        {
          guid: `tx-ledger-${i}-b`,
          accountGuid: counter,
          accountName: other.name,
          accountDescription: other.description,
          accountType: other.accountType,
          amount: negUnits(units),
          memo: null
        }
      ],
      counterAccounts: [other.name],
      amount: units,
      runningBalance: balance,
      reconcileState
    };
    balance = sumUnits([balance, negUnits(units)]);
    return row;
  });
}

// ── Reconcile ──

const candidate = (
  key: string,
  postDate: string,
  description: string,
  amount: number,
  reconcileState = 'n',
  counterAccounts: string[] = []
) => ({
  splitGuid: `rec-${key}`,
  txGuid: `tx-rec-${key}`,
  postDate,
  description,
  num: null,
  memo: null,
  amount: toUnits(amount),
  reconcileState,
  counterAccounts
});

// ── Holding ──

const HOLDING = (() => {
  const holding = DEMO_BOOK.fetch_portfolio_data.holdings.find(
    (h) => h.commodityGuid === DEMO.holding
  );
  if (!holding) throw new Error(`No holding ${DEMO.holding} in the demo book`);
  return holding;
})();

// ── Cash flow and spending with taxes apart ──

const PNL = DEMO_BOOK.fetch_pnl_report;
const TAX_ROWS = [
  { guid: 'exp-tax', name: 'Income tax', now: 812, before: 798.4 },
  { guid: 'exp-social', name: 'Social security', now: 308, before: 308 }
].map(({ guid, name, now, before }) => ({
  accountGuid: guid,
  accountName: name,
  accountDescription: null,
  accountCode: null,
  indent: 0,
  currentAmount: toUnits(now),
  previousAmount: toUnits(before),
  changePct: now === before ? 0 : 1.7
}));
const TAXES = sumUnits(TAX_ROWS.map((r) => r.currentAmount));
const TAXES_PREV = sumUnits(TAX_ROWS.map((r) => r.previousAmount));

/** The demo report with the salary booked gross: its taxes added on both sides. */
const pnlWithTaxes = {
  ...PNL,
  totalIncome: addUnits(PNL.totalIncome, TAXES),
  totalIncomePrev: addUnits(PNL.totalIncomePrev, TAXES_PREV),
  expenseRows: [...PNL.expenseRows, ...TAX_ROWS],
  totalExpenses: addUnits(PNL.totalExpenses, TAXES),
  totalExpensesPrev: addUnits(PNL.totalExpensesPrev, TAXES_PREV),
  totalTaxes: TAXES,
  totalTaxesPrev: TAXES_PREV,
  taxSplit: { taxRows: TAX_ROWS, spendingRows: PNL.expenseRows }
};

// ── Tax summary ──

const taxLine = (accountGuid: string, accountName: string, amount: number) => ({
  accountGuid,
  accountName,
  accountCode: null,
  amount: toUnits(amount)
});
const taxSection = (...lines: ReturnType<typeof taxLine>[]) => ({
  lines,
  total: sumUnits(lines.map((l) => l.amount))
});

// ── Budget detail ──

const MONTHLY_BUDGET = 550;
const GROCERIES = [560, 512, 548, 601, 534, 570, 498, 545, 552, 361];

// ── Sync conflict ──

const COPY = {
  path: `/home/alex/Documents/${DEMO.conflictCopy}`,
  fileName: DEMO.conflictCopy,
  savedAt: '2026-10-18T14:30:22',
  device: 'ABCDEF7'
};

const conflictTx = (guid: string, description: string, amount: number) => ({
  guid,
  postDate: '2026-10-18',
  description,
  payee: null,
  amount: toUnits(amount),
  accounts: ['Credit card', 'Groceries']
});

const SUMMARY = DEMO_BOOK.fetch_home_data.summary;
if (!SUMMARY) throw new Error('The demo book has no summary');

/** Every command the app's pages and dialogs read through, over `DEMO_BOOK`. */
export const DEMO_PAGES = {
  ...DEMO_BOOK,
  post_due_schedules: { posted: 0, failed: [] },
  search_global: {
    accounts: [
      {
        guid: 'exp-groceries',
        name: 'Groceries',
        fullPath: 'Expenses › Groceries',
        accountType: 'EXPENSE',
        code: null,
        description: null
      }
    ],
    transactions: [
      {
        guid: DEMO.transaction,
        postDate: '2026-10-08',
        description: 'Weekly groceries',
        num: '1042'
      }
    ],
    holdings: [],
    budgets: [{ accountGuid: 'exp-groceries', accountName: 'Groceries', year: YEAR }]
  },
  fetch_book_currencies: [{ guid: 'cmdty-eur', mnemonic: 'EUR' }],

  fetch_transaction: {
    transaction: TRANSACTION,
    prevGuid: 'tx-0001',
    nextGuid: null
  },
  fetch_attachments: [
    {
      guid: 'att-1',
      filename: 'receipt.pdf',
      mimeType: 'application/pdf',
      byteSize: 48213,
      createdAt: '2026-10-08T18:00:00Z'
    },
    {
      guid: 'att-2',
      filename: 'till.jpg',
      mimeType: 'image/jpeg',
      byteSize: 1482130,
      createdAt: '2026-10-08T18:01:00Z'
    }
  ],
  fetch_payee_template: null,

  fetch_account_overview: {
    account: {
      guid: DEMO.account,
      name: 'Checking',
      accountType: 'BANK',
      code: null,
      description: 'Everyday account',
      placeholder: false,
      commodity: 'EUR',
      commodityGuid: 'cmdty-eur',
      parentGuid: 'acct-current',
      balance: findNode(DEMO.account).balance,
      descendantsCount: 0,
      childAccounts: []
    },
    summary: {
      totalTransactions: 1214,
      // October's rows in `ledger()`.
      monthIn: toUnits(4850),
      monthOut: toUnits(3279.8),
      // The balance less the uncleared total `fetch_reconcile_summaries` reports.
      clearedBalance: sumUnits([findNode(DEMO.account).balance, toUnits(-2620.2)]),
      lastReconciledDate: '2026-09-30'
    },
    subtree: null,
    parent: {
      guid: 'acct-current',
      name: 'Current accounts',
      description: null,
      balance: findNode('acct-current').balance
    }
  },
  fetch_account_transactions: {
    transactions: ledger(),
    total: 1214,
    page: 1,
    pageSize: 25,
    totalPages: 49
  },
  fetch_account_balance_trend: DEMO_BOOK.fetch_net_worth_trend.map(({ date }, i) => ({
    date,
    balance: 3000 + ((i * 377) % 1900)
  })),
  fetch_transit_check: {
    accountGuid: DEMO.account,
    accountName: 'Checking',
    openLegs: [
      {
        txGuid: 'tx-transit',
        postDate: '2026-09-28',
        description: 'Transfer to savings',
        amount: toUnits(-250),
        counterAccount: 'Savings',
        daysOpen: 22
      }
    ],
    openTotal: toUnits(-250)
  },

  fetch_reconcile_summaries: [
    {
      accountGuid: 'acct-checking',
      unreconciledCount: 4,
      clearedCount: 1,
      unclearedTotal: toUnits(2620.2),
      countsUncleared: true,
      lastReconciledDate: '2026-09-30'
    },
    {
      accountGuid: 'acct-card',
      unreconciledCount: 0,
      clearedCount: 0,
      unclearedTotal: ZERO_UNITS,
      countsUncleared: true,
      lastReconciledDate: null
    }
  ],
  fetch_reconcile_info: {
    accountGuid: DEMO.account,
    accountName: 'Checking',
    accountDescription: null,
    accountType: 'BANK',
    commodity: 'EUR',
    statementDate: TODAY,
    startingBalance: toUnits(1500),
    candidates: [
      candidate('rent', '2026-10-01', 'Rent', -1350, 'c', ['Rent']),
      candidate('pass', '2026-10-01', 'Monthly pass', -49, 'n', ['Public transport']),
      candidate('salary', '2026-10-15', 'Salary', 4850, 'n', ['Salary']),
      candidate('card', '2026-10-17', 'Pay credit card', -861.4, 'n', ['Credit card'])
    ],
    lastReconciledDate: '2026-09-30',
    lastReconciledCount: 12
  },
  fetch_reconcile_statements: {
    pending: [],
    finished: [
      {
        guid: 'batch-sep',
        finishedAt: '2026-10-03T09:12:00Z',
        throughDate: '2026-09-30',
        splitCount: 12,
        files: [
          {
            guid: 'statement-sep-pdf',
            filename: 'checking-2026-09.pdf',
            mimeType: 'application/pdf',
            byteSize: 184_320,
            createdAt: '2026-10-03T09:12:00Z'
          }
        ]
      },
      {
        guid: 'batch-aug',
        finishedAt: '2026-09-02T18:40:00Z',
        throughDate: '2026-08-31',
        splitCount: 15,
        files: []
      }
    ]
  },

  fetch_schedule: SCHEDULES[0],

  fetch_budget_years: [YEAR - 1, YEAR],
  fetch_budget_detail: {
    budget: {
      guid: 'budget-groceries',
      accountGuid: DEMO.budgetAccount,
      accountName: 'Groceries',
      accountDescription: null,
      accountCode: null,
      accountType: 'EXPENSE',
      year: YEAR,
      amount: toUnits(MONTHLY_BUDGET * 12),
      createdAt: '2026-01-02T09:00:00Z'
    },
    summary: {
      budgetAmount: toUnits(MONTHLY_BUDGET * 12),
      rolloverBalance: toUnits(120),
      effectiveTotal: toUnits(MONTHLY_BUDGET * 12 + 120),
      actualAmount: toUnits(5281),
      expectedYtd: toUnits(MONTHLY_BUDGET * 10),
      remaining: toUnits(1439),
      percentage: 78.6,
      pacingPercentage: 96,
      delta: toUnits(219),
      elapsedMonths: 10
    },
    monthlyEntries: GROCERIES.map((actual, i) => {
      const cumulative = GROCERIES.slice(0, i + 1).reduce((a, b) => a + b, 0);
      const expected = MONTHLY_BUDGET * (i + 1);
      return {
        month: i + 1,
        actualAmount: toUnits(actual),
        cumulativeActual: toUnits(cumulative),
        cumulativeExpected: toUnits(expected),
        delta: toUnits(expected - cumulative),
        pacingPercentage: Math.round((cumulative / expected) * 1000) / 10
      };
    })
  },

  fetch_symbol_overrides: [
    {
      commodityGuid: DEMO.holding,
      mnemonic: 'VWRL',
      namespace: 'XAMS',
      fullName: HOLDING.fullName,
      symbol: 'VWRL.AS'
    }
  ],
  fetch_holding_overview: {
    holding: HOLDING,
    dividendHistory: [
      {
        txGuid: 'tx-div',
        postDate: '2026-09-25',
        description: 'VWRL dividend',
        amount: 186.4
      }
    ],
    dividendAccounts: [{ accountGuid: 'inc-dividends', accountName: 'Dividends' }],
    openLots: [
      {
        acquired: '2024-01-16',
        shares: 200,
        basis: 19800,
        marketValue: 25788,
        unrealizedGain: 5988
      },
      {
        acquired: '2026-10-16',
        shares: 110,
        basis: 14300,
        marketValue: 14183.4,
        unrealizedGain: -116.6
      }
    ],
    priceHistory: [
      {
        guid: 'p-3',
        date: TODAY,
        price: 128.94,
        currency: 'EUR',
        source: 'yahoo' as const
      },
      {
        guid: 'p-2',
        date: '2026-10-19',
        price: 128.11,
        currency: 'EUR',
        source: 'manual' as const
      },
      { guid: 'p-1', date: '2026-09-18', price: 124.5, currency: 'EUR', source: null }
    ],
    manualPricesOnly: false,
    valueTrend: DEMO_BOOK.fetch_portfolio_data.valueTrend
  },
  fetch_holding_transactions: {
    transactions: [
      {
        guid: 'tx-buy',
        postDate: '2026-10-16',
        description: 'Monthly investment',
        num: null,
        notes: null,
        accountName: 'VWRL',
        accountDescription: null,
        accountCode: null,
        sharesDelta: 7.8,
        valueDelta: 1000,
        runningShares: 310
      },
      {
        guid: 'tx-sell',
        postDate: '2026-05-04',
        description: 'Rebalance',
        num: null,
        notes: null,
        accountName: 'VWRL',
        accountDescription: null,
        accountCode: null,
        sharesDelta: -5,
        valueDelta: -610,
        runningShares: 302.2
      }
    ],
    total: 2,
    page: 1,
    pageSize: 25,
    totalPages: 1
  },
  fetch_holding_meta: {
    commodityGuid: HOLDING.commodityGuid,
    mnemonic: HOLDING.mnemonic,
    fullName: HOLDING.fullName,
    namespace: HOLDING.namespace,
    accounts: HOLDING.accounts.map(
      ({ accountGuid, accountName, accountDescription, accountCode, shares }) => ({
        accountGuid,
        accountName,
        accountDescription,
        accountCode,
        shares
      })
    ),
    dividendAccounts: [{ accountGuid: 'inc-dividends', accountName: 'Dividends' }]
  },
  fetch_realized_gains: {
    year: YEAR,
    rows: [
      {
        date: '2026-05-04',
        commodityGuid: DEMO.holding,
        mnemonic: 'VWRL',
        fullName: HOLDING.fullName,
        acquired: '2024-01-16',
        shares: 5,
        proceeds: 610,
        basis: 495,
        gain: 115
      },
      {
        date: '2026-03-12',
        commodityGuid: 'cmdty-aggh',
        mnemonic: 'AGGH',
        fullName: 'iShares Core Global Aggregate Bond UCITS ETF',
        acquired: null,
        shares: 100,
        proceeds: 512,
        basis: 540,
        gain: -28
      }
    ],
    totalProceeds: 1122,
    totalBasis: 1035,
    totalGains: 115,
    totalLosses: -28,
    netGain: 87,
    dividends: 559.2,
    years: [YEAR - 1, YEAR]
  },

  fetch_balance_sheet: {
    asOf: TODAY,
    current: DEMO_BOOK.fetch_accounts,
    compareTo: '2026-09-30',
    compare: DEMO_BOOK.fetch_accounts
  },
  fetch_pnl_report: pnlWithTaxes,
  fetch_pnl_trend: DEMO_BOOK.fetch_pnl_trend.map((p) => ({
    ...p,
    income: addUnits(p.income, TAXES),
    expenses: addUnits(p.expenses, TAXES),
    taxes: TAXES
  })),
  fetch_spending_report: { ...DEMO_BOOK.fetch_spending_report, excludedTaxes: TAXES },
  fetch_tax_roles: [
    { accountGuid: 'inc-salary', role: 'employment_income' as const },
    { accountGuid: 'inc-interest', role: 'savings_income' as const }
  ],
  fetch_tax_summary: {
    year: YEAR,
    years: [YEAR - 1, YEAR],
    reportCurrency: 'EUR',
    isPartial: true,
    settlementYear: YEAR + 1,
    costBasisMethod: 'fifo' as const,
    employmentIncome: taxSection(taxLine('inc-salary', 'Salary', 48500)),
    employmentWithholding: taxSection(taxLine('exp-tax', 'Income tax', 8120)),
    socialContributions: taxSection(taxLine('exp-social', 'Social security', 3080)),
    savingsIncome: taxSection(taxLine('inc-interest', 'Interest', 340)),
    savingsWithholding: taxSection(),
    settlement: taxSection(taxLine('exp-return', 'Annual return', -210)),
    exempt: taxSection(),
    realized: {
      gains: toUnits(115),
      losses: toUnits(-28),
      net: toUnits(87),
      disposals: 2
    },
    deductible: {
      tagGuid: 'tag-deductible',
      tagName: 'tax-deductible',
      total: toUnits(210.4),
      transactions: 9
    },
    untagged: [taxLine('inc-dividends', 'Dividends', 559.2)],
    grossIncome: toUnits(48927),
    incomeTax: toUnits(7910),
    effectiveRate: 0.1617,
    missingFx: []
  },

  fetch_import_rules: [
    {
      id: 1,
      priority: 10,
      matchType: 'contains' as const,
      pattern: 'GREENS',
      accountGuid: 'exp-groceries',
      accountName: 'Groceries',
      accountDescription: null,
      accountCode: null
    },
    {
      id: 2,
      priority: 20,
      matchType: 'equals' as const,
      pattern: 'METRO TRANSIT',
      accountGuid: 'exp-transit',
      accountName: 'Public transport',
      accountDescription: null,
      accountCode: null
    }
  ],
  fetch_backups: {
    folder: '/home/alex/.local/share/spendo/backups/Household',
    backups: [
      {
        fileName: '20261020T081200Z_daily.spendo',
        createdAt: '2026-10-20T08:12:00Z',
        reason: 'daily' as const,
        byteSize: 4218880
      },
      {
        fileName: '20261012T190501Z_manual.spendo',
        createdAt: '2026-10-12T19:05:01Z',
        reason: 'manual' as const,
        byteSize: 4190208
      }
    ],
    totalBytes: 8409088,
    attachmentBytes: 1835008
  },

  csv_detect: {
    encoding: 'utf-8',
    delimiter: ',',
    hasHeader: true,
    headers: ['Date', 'Description', 'Amount', 'Balance'],
    columnCount: 4,
    rowCount: 4,
    sampleRows: [
      ['01/10/2026', 'HARBOUR LANE LETTINGS', '-1350.00', '2150.00'],
      ['15/10/2026', 'NORTHWIND STUDIO', '4850.00', '7000.00']
    ],
    filename: 'october.csv',
    sha256: 'abc',
    signature: 'sig',
    preset: {
      signature: 'sig',
      name: 'october.csv',
      encoding: null,
      delimiter: ',',
      hasHeader: true,
      datePreference: 'dmy',
      mapping: { dateCol: 0, descCol: 1, amountCol: 2, balanceCol: 3 },
      targetAccountGuid: 'acct-checking',
      offsetAccountGuid: 'exp-shopping'
    }
  },
  csv_preview: {
    rows: [
      {
        key: 0,
        raw: ['01/10/2026', 'DAILY GREENS', '-86.35', ''],
        postDate: '2026-10-01',
        description: 'DAILY GREENS',
        amount: toUnits(-86.35),
        valid: true,
        duplicate: false,
        offsetAccountName: 'Groceries',
        ruleMatched: true,
        error: null
      },
      {
        key: 1,
        raw: ['15/10/2026', 'NORTHWIND STUDIO', '4850.00', ''],
        postDate: '2026-10-15',
        description: 'NORTHWIND STUDIO',
        amount: toUnits(4850),
        valid: true,
        duplicate: true,
        offsetAccountName: 'Shopping',
        ruleMatched: false,
        error: null
      },
      {
        key: 2,
        raw: ['someday', 'UNKNOWN', 'x', ''],
        postDate: null,
        description: 'UNKNOWN',
        amount: null,
        valid: false,
        duplicate: false,
        offsetAccountName: 'Shopping',
        ruleMatched: false,
        error: 'Unreadable date'
      }
    ],
    totalRows: 3,
    validCount: 2,
    duplicateCount: 1,
    errorCount: 1,
    minDate: '2026-10-01',
    maxDate: '2026-10-15'
  },
  parse_statement_csv: {
    filename: 'october.csv',
    rows: [
      {
        key: 0,
        postDate: '2026-10-17',
        description: 'CARD PAYMENT',
        amount: toUnits(-861.4),
        balance: toUnits(4089.6),
        error: null
      },
      {
        key: 1,
        postDate: '2026-10-16',
        description: 'CORNER BAKERY',
        amount: toUnits(-9.8),
        balance: toUnits(4951),
        error: null
      }
    ]
  },

  review_sync_conflict: {
    copy: COPY,
    onlyInCopy: [conflictTx('t-new', 'Farmers market', -32.5)],
    onlyInBook: [conflictTx('t-old', 'Bakery', -9.8)],
    changed: [
      {
        book: conflictTx('t-edit', 'Groceries', -40),
        copy: conflictTx('t-edit', 'Big groceries', -45),
        fields: ['description', 'splits']
      }
    ],
    unchanged: 3415
  }
} satisfies BackendMocks;

/** The demo book opened read-only, with every banner the layout can show. */
export const DEMO_READ_ONLY: BackendMocks = {
  ...DEMO_PAGES,
  fetch_home_data: {
    ...DEMO_PAGES.fetch_home_data,
    summary: { ...SUMMARY, readOnly: true, minWriterVersion: 9 }
  },
  list_sync_conflicts: [COPY],
  check_journal_ignore: {
    ignoreFile: '/home/alex/Documents/.stignore',
    line: 'Household.spendo-journal'
  }
};
