import { describe, expect, it } from 'vitest';
import type { ProfitLossReport, ProfitLossRow } from '$lib/tauri';
import { toUnits } from '$lib/utils/units';
import { changePct, parsePnlSection, pnlSections, savingsRate, takeHome } from './pnl-utils';

describe('changePct', () => {
  it('returns null when both periods are zero', () => {
    expect(changePct(0, 0)).toBeNull();
  });

  it('reports 100% for a new account with no prior balance', () => {
    expect(changePct(50, 0)).toBe(100);
    expect(changePct(-50, 0)).toBe(100);
  });

  it('computes relative change otherwise', () => {
    expect(changePct(150, 100)).toBeCloseTo(50);
    expect(changePct(50, 100)).toBeCloseTo(-50);
    expect(changePct(-150, -100)).toBeCloseTo(50);
  });
});

describe('savingsRate', () => {
  it('is null without a positive take-home', () => {
    expect(savingsRate(0, -50)).toBeNull();
    expect(savingsRate(-10, -50)).toBeNull();
  });

  it('is net over take-home, negative when overspending', () => {
    expect(savingsRate(1000, 250)).toBeCloseTo(25);
    expect(savingsRate(1000, -200)).toBeCloseTo(-20);
  });
});

describe('pnlSections', () => {
  const row = (accountGuid: string, current: number, previous: number): ProfitLossRow => ({
    accountGuid,
    accountName: accountGuid,
    accountDescription: null,
    accountCode: null,
    indent: 0,
    currentAmount: toUnits(current),
    previousAmount: toUnits(previous),
    changePct: null
  });
  const salary = row('salary', 3000, 3000);
  const food = row('food', 900, 2600);
  const irpf = row('irpf', 600, 500);
  const split: ProfitLossReport = {
    dateFrom: '2024-02-01',
    dateTo: '2024-02-29',
    prevDateFrom: '2024-01-01',
    prevDateTo: '2024-01-31',
    reportCurrency: 'EUR',
    incomeRows: [salary],
    incomeRootGuid: 'salary',
    totalIncome: toUnits(3000),
    totalIncomePrev: toUnits(3000),
    expenseRows: [food, irpf],
    expenseRootGuid: 'food',
    totalExpenses: toUnits(1500),
    totalExpensesPrev: toUnits(3100),
    totalTaxes: toUnits(600),
    totalTaxesPrev: toUnits(500),
    totalSpending: toUnits(900),
    totalSpendingPrev: toUnits(2600),
    taxSplit: { taxRows: [irpf], spendingRows: [food] },
    netIncome: toUnits(1500),
    netIncomePrev: toUnits(-100),
    netIncomeChangePct: null,
    missingFx: []
  };

  it('keeps income against expenses in a book without tax accounts', () => {
    const plain = {
      ...split,
      totalTaxes: toUnits(0),
      totalTaxesPrev: toUnits(0),
      taxSplit: null
    };
    const sections = pnlSections(plain);
    expect(sections.map((s) => s.label)).toEqual(['Income', 'Expenses']);
    expect(sections[1].rows.map((r) => r.node.row.accountGuid)).toEqual(['food', 'irpf']);
    expect(sections[1].totals).toMatchObject([
      { label: 'Total expenses', guid: 'food', current: toUnits(1500), result: false }
    ]);
    expect(takeHome(plain)).toBe(plain.totalIncome);
  });

  it('closes taxes with take-home and spending with net income', () => {
    const [income, taxes, spending] = pnlSections(split);
    expect([income, taxes, spending].map((s) => s.label)).toEqual(['Income', 'Taxes', 'Spending']);
    expect(taxes.rows.map((r) => r.node.row.accountGuid)).toEqual(['irpf']);
    expect(taxes.totals).toMatchObject([
      { label: 'Total taxes', current: toUnits(600), changePct: 20 },
      { label: 'Take-home', current: toUnits(2400), previous: toUnits(2500), changePct: -4 }
    ]);
    expect(spending.rows.map((r) => r.node.row.accountGuid)).toEqual(['food']);
    expect(spending.totals).toMatchObject([
      { label: 'Total spending', current: toUnits(900), previous: toUnits(2600) },
      { label: 'Net income', current: toUnits(1500), result: true }
    ]);
  });

  it('reads a recovery from a negative net as an improvement', () => {
    const net = pnlSections(split)[2].totals[1];
    expect(net.changePct).toBe(1600);
    expect(net.positiveGood).toBe(true);
  });
});

describe('parsePnlSection', () => {
  it('accepts known sections only', () => {
    expect(parsePnlSection('taxes')).toBe('taxes');
    expect(parsePnlSection('spending')).toBeNull();
    expect(parsePnlSection(null)).toBeNull();
  });
});
