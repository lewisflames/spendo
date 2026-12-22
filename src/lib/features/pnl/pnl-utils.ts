import type { ProfitLossReport, ProfitLossRow } from '$lib/tauri';
import { buildTree, flattenAll } from '$lib/features/reports/report-tree';
import { kpiChange } from '$lib/utils/kpi-change';
import { fromUnits, subUnits, type Units } from '$lib/utils/units';
import type { PnLTreeNode } from './pnl-types';

/** Change pct, kept in sync with the backend `pnl_change_pct` (reports.rs):
 * null when both zero, otherwise relative change; a new account with no
 * prior balance reports 100%. */
export function changePct(current: number, previous: number): number | null {
  if (previous !== 0) return ((current - previous) / previous) * 100;
  if (current !== 0) return 100;
  return null;
}

/** Share of take-home kept (net ÷ take-home, 0–100 scale); null without a
 * positive take-home, where a rate is meaningless. Negative when spending
 * exceeds it. */
export function savingsRate(takeHome: number, net: number): number | null {
  return takeHome > 0 ? (net / takeHome) * 100 : null;
}

type PnlTotals = Pick<ProfitLossReport, 'totalIncome' | 'totalTaxes'>;

/** Income after taxes: all of it in a book without tax accounts. */
export function takeHome(report: PnlTotals): Units {
  return subUnits(report.totalIncome, report.totalTaxes);
}

const SECTION_KEYS = ['income', 'taxes', 'expenses'] as const;
export type PnlSectionKey = (typeof SECTION_KEYS)[number];

/** A `?section=` value, or null when it names no section. */
export function parsePnlSection(value: string | null): PnlSectionKey | null {
  return SECTION_KEYS.find((key) => key === value) ?? null;
}

/** A closing row under a section's accounts. */
export interface PnlTotalRow {
  label: string;
  /** Account the row opens, if it stands for one. */
  guid: string | null;
  current: Units;
  previous: Units;
  changePct: number | null;
  positiveGood: boolean;
  /** Net income: signed and tinted, unlike the plain totals. */
  result: boolean;
}

export interface PnlSection {
  key: PnlSectionKey;
  label: string;
  rows: { node: PnLTreeNode; depth: number }[];
  /** Whether a higher amount than last period is good. */
  positiveGood: boolean;
  totals: PnlTotalRow[];
  emptyMessage: string;
}

const accountRows = (rows: ProfitLossRow[]) => flattenAll(buildTree(rows));

/**
 * The statement's tabs: income and expenses, or income, taxes and spending in
 * a book with tax accounts. There each step closes with what is left after it
 * (take-home, then net income).
 */
export function pnlSections(report: ProfitLossReport): PnlSection[] {
  const total = (
    label: string,
    current: Units,
    previous: Units,
    positiveGood: boolean,
    guid: string | null = null
  ): PnlTotalRow => ({
    label,
    guid,
    current,
    previous,
    changePct: changePct(current, previous),
    positiveGood,
    result: false
  });
  // What is left can be negative, so its change is relative to the size of
  // the previous amount: a smaller loss reads as an improvement.
  const left = (label: string, current: Units, previous: Units, result: boolean): PnlTotalRow => ({
    ...total(label, current, previous, true),
    changePct: kpiChange(fromUnits(current), fromUnits(previous), '').pct,
    result
  });

  const income: PnlSection = {
    key: 'income',
    label: 'Income',
    rows: accountRows(report.incomeRows),
    positiveGood: true,
    totals: [
      total('Total income', report.totalIncome, report.totalIncomePrev, true, report.incomeRootGuid)
    ],
    emptyMessage: 'Nothing earned in this stretch.'
  };
  const nothingSpent = 'Nothing spent in this stretch.';
  if (!report.taxSplit) {
    return [
      income,
      {
        key: 'expenses',
        label: 'Expenses',
        rows: accountRows(report.expenseRows),
        positiveGood: false,
        totals: [
          total(
            'Total expenses',
            report.totalExpenses,
            report.totalExpensesPrev,
            false,
            report.expenseRootGuid
          )
        ],
        emptyMessage: nothingSpent
      }
    ];
  }
  return [
    income,
    {
      key: 'taxes',
      label: 'Taxes',
      rows: accountRows(report.taxSplit.taxRows),
      positiveGood: false,
      totals: [
        total('Total taxes', report.totalTaxes, report.totalTaxesPrev, false),
        left(
          'Take-home',
          takeHome(report),
          subUnits(report.totalIncomePrev, report.totalTaxesPrev),
          false
        )
      ],
      emptyMessage: 'No taxes in this stretch.'
    },
    {
      key: 'expenses',
      label: 'Spending',
      rows: accountRows(report.taxSplit.spendingRows),
      positiveGood: false,
      totals: [
        total('Total spending', report.totalSpending, report.totalSpendingPrev, false),
        left('Net income', report.netIncome, report.netIncomePrev, true)
      ],
      emptyMessage: nothingSpent
    }
  ];
}
