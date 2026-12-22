import { describe, expect, it } from 'vitest';
import { toUnits as u } from '$lib/utils/units';
import type { AccountNode, AccountsResult } from '$lib/tauri';
import type { ProfitLossReport } from '$lib/tauri';
import {
  buildAccountSections,
  parentGuids,
  periodTotals,
  subtreeTxCount,
  visibleAccountRows
} from './account-tree';

function node(guid: string, accountType: string, children: AccountNode[] = [], balance = 0) {
  return {
    guid,
    name: guid,
    accountType,
    code: null,
    description: null,
    placeholder: false,
    commodity: null,
    commodityGuid: null,
    balance: u(balance),
    txCount: 0,
    children
  } satisfies AccountNode;
}

const checking = node('Checking', 'BANK', [], 100);
const savings = node('Savings', 'BANK', [], 50);
const bank = node('Bank', 'ASSET', [checking, savings]);
const assetsRoot = { ...node('Assets', 'ASSET', [bank], 150), placeholder: true };
const groceries = node('Groceries', 'EXPENSE', [], 20);

const data = {
  trees: [assetsRoot, groceries],
  byType: {},
  totalAccounts: 5,
  reportCurrency: 'EUR',
  retainedEarnings: u(0),
  unrealizedGains: u(0),
  balanceCheck: u(0),
  missingFx: [],
  missingPrices: []
} satisfies AccountsResult;

describe('buildAccountSections', () => {
  it('skips placeholder category roots and orders sections', () => {
    const sections = buildAccountSections(data);
    expect(sections.map((s) => s.category)).toEqual(['ASSET', 'EXPENSE']);
    expect(sections[0].roots.map((r) => r.guid)).toEqual(['Bank']);
    expect(sections[0].total).toBe(u(150));
  });
});

describe('subtreeTxCount', () => {
  const withCount = (n: AccountNode, txCount: number) => ({ ...n, txCount });

  it('adds sub-accounts to a parent that holds splits of its own', () => {
    const parent = withCount(
      node('Bank', 'ASSET', [withCount(checking, 12), withCount(savings, 3)]),
      2
    );
    expect(subtreeTxCount(parent)).toBe(17);
    expect(visibleAccountRows([parent], new Set()).map((r) => r.count)).toEqual([17]);
  });

  it("takes a placeholder's count as the backend rolled it up", () => {
    const parent = {
      ...withCount(node('Bank', 'ASSET', [withCount(checking, 12), withCount(savings, 3)]), 15),
      placeholder: true
    };
    expect(subtreeTxCount(parent)).toBe(15);
  });
});

describe('period totals', () => {
  const salary = node('Salary', 'INCOME', [], 90000);
  const incomeRoot = { ...node('Income', 'INCOME', [salary], 90000), placeholder: true };
  const report = {
    dateFrom: '2026-01-01',
    dateTo: '2026-12-31',
    prevDateFrom: '2025-01-01',
    prevDateTo: '2025-12-31',
    reportCurrency: 'EUR',
    incomeRows: [
      {
        accountGuid: 'Salary',
        accountName: 'Salary',
        accountDescription: null,
        accountCode: null,
        indent: 0,
        currentAmount: u(30000),
        previousAmount: u(0),
        changePct: null
      }
    ],
    incomeRootGuid: null,
    totalIncome: u(30000),
    totalIncomePrev: u(0),
    expenseRows: [],
    expenseRootGuid: null,
    totalExpenses: u(0),
    totalExpensesPrev: u(0),
    totalTaxes: u(0),
    totalTaxesPrev: u(0),
    totalSpending: u(0),
    totalSpendingPrev: u(0),
    taxSplit: null,
    netIncome: u(30000),
    netIncomePrev: u(0),
    netIncomeChangePct: null,
    missingFx: []
  } satisfies ProfitLossReport;
  const withIncome = { ...data, trees: [assetsRoot, incomeRoot, groceries] };

  it('shows the period for income and expenses, balances elsewhere', () => {
    const period = periodTotals(report, '2026-12-16');
    const sections = buildAccountSections(withIncome, period);
    const income = sections.find((s) => s.category === 'INCOME')!;
    expect(income.label).toBe(`Income · ${period.label}`);
    expect(income.total).toBe(u(30000));
    expect(visibleAccountRows(income.roots, new Set(), '', income.periodAmounts)[0].total).toBe(
      u(30000)
    );
    // No activity in the period is zero, not the all-time balance.
    const expenses = sections.find((s) => s.category === 'EXPENSE')!;
    expect(visibleAccountRows(expenses.roots, new Set(), '', expenses.periodAmounts)[0].total).toBe(
      u(0)
    );
    expect(sections[0]).toMatchObject({ label: 'Assets', total: u(150) });
  });

  it('labels the period up to today, not past it', () => {
    expect(periodTotals(report, '2026-12-16').label).toBe(
      periodTotals({ ...report, dateTo: '2026-12-16' }, '2027-01-01').label
    );
  });

  it('labels all-time balances when there is no period', () => {
    const labels = buildAccountSections(withIncome).map((s) => s.label);
    expect(labels).toEqual(['Assets', 'Income · all time', 'Expenses · all time']);
  });
});

describe('visibleAccountRows', () => {
  it('shows children only for expanded parents', () => {
    expect(visibleAccountRows([bank], new Set()).map((r) => r.node.guid)).toEqual(['Bank']);
    const rows = visibleAccountRows([bank], new Set(['Bank']));
    expect(rows.map((r) => [r.node.guid, r.depth])).toEqual([
      ['Bank', 0],
      ['Checking', 1],
      ['Savings', 1]
    ]);
    expect(rows[0].total).toBe(u(150));
  });

  it('expands the path to search matches and hides the rest', () => {
    const rows = visibleAccountRows([bank], new Set(), 'sav');
    expect(rows.map((r) => r.node.guid)).toEqual(['Bank', 'Savings']);
  });

  it('computes deep mixed placeholder and non-placeholder totals and counts in O(N) consistently', () => {
    const leafA = { ...node('LeafA', 'BANK', [], 30), txCount: 4 };
    const leafB = { ...node('LeafB', 'BANK', [], 70), txCount: 6 };
    const placeholderMid = {
      ...node('PlaceholderMid', 'ASSET', [leafA, leafB], 100),
      placeholder: true,
      txCount: 10
    };
    const sibling = { ...node('Sibling', 'BANK', [], 25), txCount: 2, code: '1100' };
    const top = { ...node('Top', 'ASSET', [placeholderMid, sibling], 5), txCount: 1 };
    const roots = [top];

    const expandedAll = new Set(['Top', 'PlaceholderMid']);
    // Call twice on the same root array to exercise the WeakMap cache.
    const first = visibleAccountRows(roots, expandedAll);
    const second = visibleAccountRows(roots, expandedAll);
    expect(first).toEqual(second);
    expect(first.map((r) => [r.node.guid, r.total, r.count])).toEqual([
      ['Top', u(130), 13],
      ['PlaceholderMid', u(100), 10],
      ['LeafA', u(30), 4],
      ['LeafB', u(70), 6],
      ['Sibling', u(25), 2]
    ]);

    // Bottom-up search matches parent + only matching descendants (and matches codes).
    const byParent = visibleAccountRows(roots, new Set(), 'top');
    expect(byParent.map((r) => r.node.guid)).toEqual(['Top']);
    const byCode = visibleAccountRows(roots, new Set(), '1100');
    expect(byCode.map((r) => r.node.guid)).toEqual(['Top', 'Sibling']);
  });

  it('lists parent guids for expand all', () => {
    expect(parentGuids([assetsRoot])).toEqual(['Assets', 'Bank']);
  });
});
