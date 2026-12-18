import type { AccountTreeNode } from '$lib/features/accounts/account-picker-utils';
import type { BudgetActualRow, BudgetDateRange } from '$lib/tauri';
import { yearOf } from '$lib/utils/format.svelte';
import { sumUnits, toUnits, UNIT_SCALE, type Units } from '$lib/utils/units';

export interface YearOption {
  value: string;
  label: string;
}

/** Build a contiguous year dropdown from an inclusive [min,max] range. */
export function buildYearOptions(minYear: number, maxYear: number): YearOption[] {
  return Array.from({ length: maxYear - minYear + 1 }, (_, i) => {
    const y = minYear + i;
    return { value: String(y), label: String(y) };
  });
}

/** Fallback dropdown when the book has no transaction dates yet. */
export function fallbackYearOptions(centerYear?: number, radius = 20): YearOption[] {
  const thisYear = centerYear ?? new Date().getFullYear();
  return Array.from({ length: radius + 6 }, (_, i) => {
    const y = thisYear - radius + i;
    return { value: String(y), label: String(y) };
  });
}

export function clampYear(y: number, minYear: number | null, maxYear: number | null): number {
  if (minYear !== null && y < minYear) return minYear;
  if (maxYear !== null && y > maxYear) return maxYear;
  return y;
}

/** Transaction-range bounds as years. `plusOne` extends max by a year for planning next year’s budget. */
export function budgetYearBounds(
  dateRange: BudgetDateRange | null,
  plusOne = false
): { minYear: number | null; maxYear: number | null } {
  const minYear = dateRange?.earliestDate ? yearOf(dateRange.earliestDate) : null;
  const rawMax = dateRange?.latestDate ? yearOf(dateRange.latestDate) : null;
  const maxYear = rawMax !== null && plusOne ? rawMax + 1 : rawMax;
  return { minYear, maxYear };
}

export function flattenExpenseAccounts(
  nodes: readonly AccountTreeNode[]
): { guid: string; name: string; description: string | null; code: string | null }[] {
  const result: { guid: string; name: string; description: string | null; code: string | null }[] =
    [];
  function walk(list: readonly AccountTreeNode[]) {
    for (const n of list) {
      if (!n.placeholder && n.accountType === 'EXPENSE') {
        result.push({ guid: n.guid, name: n.name, description: n.description, code: n.code });
      }
      if (n.children.length > 0) walk(n.children);
    }
  }
  walk(nodes);
  return result;
}

/** Full account path per guid, e.g. `['Expenses','Food']`. */
export function accountPathMap(
  trees: readonly AccountTreeNode[] | undefined
): Record<string, string[]> {
  const map: Record<string, string[]> = {};
  if (!trees) return map;
  function walk(nodes: readonly AccountTreeNode[], ancestors: string[]) {
    for (const n of nodes) {
      const path = [...ancestors, n.name];
      map[n.guid] = path;
      walk(n.children, path);
    }
  }
  walk(trees, []);
  return map;
}

/** Account name per guid. */
export function accountNameMap(
  trees: readonly AccountTreeNode[] | undefined
): Record<string, string> {
  const map: Record<string, string> = {};
  if (!trees) return map;
  function walk(nodes: readonly AccountTreeNode[]) {
    for (const n of nodes) {
      map[n.guid] = n.name;
      walk(n.children);
    }
  }
  walk(trees);
  return map;
}

/** Why a typed annual target can't be saved, or `''`. Budgets are stored in
 * whole cents (`budgets.rs`), so a sub-cent amount is refused, not rounded. */
export function budgetAmountError(amount: number): string {
  if (!(amount > 0)) return 'Enter an amount above zero';
  if (toUnits(amount) % (UNIT_SCALE / 100) !== 0) return 'Budgets can’t go below a cent';
  return '';
}

/** A twelfth of an annual budget, rounded to the unit. */
export function monthlyBudget(annual: Units): Units {
  return Math.round(annual / 12) as Units;
}

export interface BudgetTotals {
  budgetAmount: Units;
  monthlyAmount: Units;
  rolloverBalance: Units;
  actualAmount: Units;
  expectedYtd: Units;
  delta: Units;
  remaining: Units;
  /** Weighted across rows: spent ÷ expected. Mirrors the backend’s guard. */
  pacingPercentage: number;
  /** Uniform per year; 0 for an empty selection. */
  elapsedMonths: number;
}

/** Aggregate a table selection into footer totals. */
export function budgetTotals(rows: BudgetActualRow[]): BudgetTotals {
  const sum = (pick: (row: BudgetActualRow) => Units) => sumUnits(rows.map(pick));
  const budgetAmount = sum((r) => r.budgetAmount);
  const actualAmount = sum((r) => r.actualAmount);
  const expectedYtd = sum((r) => r.expectedYtd);
  return {
    budgetAmount,
    monthlyAmount: monthlyBudget(budgetAmount),
    rolloverBalance: sum((r) => r.rolloverBalance),
    actualAmount,
    expectedYtd,
    delta: sum((r) => r.delta),
    remaining: sum((r) => r.remaining),
    pacingPercentage: expectedYtd > 0 ? (Math.max(0, actualAmount) / expectedYtd) * 100 : 0,
    elapsedMonths: rows[0]?.elapsedMonths ?? 0
  };
}

/**
 * Colour for the pace columns (Ahead / behind, Pacing): spending ahead of the
 * prorated budget is a warning, not a loss. Red stays for Remaining, which
 * is over the whole budget, so one row never shows red beside green about
 * the same budget. On or behind pace stays neutral.
 */
export function paceColor(delta: number): string {
  return delta < 0 ? 'text-warning-text' : '';
}

/**
 * Budgets spending ahead of their prorated pace (`delta` below zero, the
 * warning `paceColor` shows), furthest ahead first, at most `limit`.
 */
export function budgetsAtRisk(rows: BudgetActualRow[], limit: number): BudgetActualRow[] {
  return rows
    .filter((row) => row.delta < 0)
    .sort((a, b) => b.pacingPercentage - a.pacingPercentage || a.delta - b.delta)
    .slice(0, limit);
}
