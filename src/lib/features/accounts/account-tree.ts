import type { AccountNode, AccountsResult, ProfitLossReport } from '$lib/tauri';
import { formatDateRange } from '$lib/utils/format.svelte';
import { CATEGORY_LABEL_PLURAL, nodeCategory } from './account-types';
import { subtreeTotal } from '$lib/features/reports/balance-sheet';
import { sumUnits, ZERO_UNITS, type Units } from '$lib/utils/units';

/** Sections of the accounts page, in chart-of-accounts order. */
const TREE_CATEGORIES = ['ASSET', 'LIABILITY', 'EQUITY', 'INCOME', 'EXPENSE'] as const;

/** Sections that show activity over a period instead of an all-time balance. */
const PERIOD_CATEGORIES: ReadonlySet<string> = new Set(['INCOME', 'EXPENSE']);

/**
 * Income and expense totals for one period, from the Cash flow report: each
 * account's amount already includes its sub-accounts. Accounts with no
 * activity in the period are missing and count as zero.
 */
export interface PeriodTotals {
  /** Shown next to the section name, e.g. "Jan 1, 2026 – Dec 16, 2026". */
  label: string;
  amounts: ReadonlyMap<string, Units>;
  totalIncome: Units;
  totalExpenses: Units;
}

/**
 * Period totals from a Cash flow report over `from`–`to`, labelled up to
 * `today` when the period runs past it (nothing later is counted yet).
 */
export function periodTotals(report: ProfitLossReport, today: string): PeriodTotals {
  const amounts = new Map<string, Units>();
  for (const row of [...report.incomeRows, ...report.expenseRows]) {
    amounts.set(row.accountGuid, row.currentAmount);
  }
  const end = report.dateTo < today ? report.dateTo : today;
  return {
    label: formatDateRange(report.dateFrom, end),
    amounts,
    totalIncome: report.totalIncome,
    totalExpenses: report.totalExpenses
  };
}

export interface AccountTreeSection {
  category: string;
  label: string;
  /** Top-level accounts; a placeholder category root is skipped (the section names it). */
  roots: AccountNode[];
  total: Units;
  /** Per-account amounts for the period (income and expenses); balances when absent. */
  periodAmounts?: ReadonlyMap<string, Units>;
}

export interface AccountTreeRow {
  node: AccountNode;
  depth: number;
  hasChildren: boolean;
  expanded: boolean;
  /**
   * Placeholder-aware subtree total, matching the balance sheet; for income
   * and expenses, the period's amount when the section has one.
   */
  total: Units;
  /** Transactions in the account and its sub-accounts. */
  count: number;
}

/**
 * Transactions in an account and its sub-accounts. A placeholder already
 * carries its children's counts from the backend; any other account adds
 * them to its own. A transaction between two sub-accounts counts in each.
 */
export function subtreeTxCount(node: AccountNode): number {
  if (node.placeholder) return node.txCount;
  return node.children.reduce((n, child) => n + subtreeTxCount(child), node.txCount);
}

/**
 * The page's sections. With `period`, income and expenses show that period's
 * amounts (labelled with it); without, their all-time balances, labelled so.
 */
export function buildAccountSections(
  data: AccountsResult,
  period?: PeriodTotals | null
): AccountTreeSection[] {
  return TREE_CATEGORIES.map((category): AccountTreeSection => {
    const trees = data.trees.filter((tree) => nodeCategory(tree.accountType) === category);
    const name = CATEGORY_LABEL_PLURAL[category] ?? category;
    const roots = trees.flatMap((tree) => (tree.placeholder ? tree.children : [tree]));
    if (period && PERIOD_CATEGORIES.has(category)) {
      return {
        category,
        label: `${name} · ${period.label}`,
        roots,
        total: category === 'INCOME' ? period.totalIncome : period.totalExpenses,
        periodAmounts: period.amounts
      };
    }
    return {
      category,
      label: PERIOD_CATEGORIES.has(category) ? `${name} · all time` : name,
      roots,
      total: sumUnits(trees.map(subtreeTotal))
    };
  }).filter((section) => section.roots.length > 0);
}

function matches(node: AccountNode, query: string): boolean {
  const q = query.toLowerCase();
  return (
    node.name.toLowerCase().includes(q) ||
    (node.code?.toLowerCase().includes(q) ?? false) ||
    (node.description?.toLowerCase().includes(q) ?? false)
  );
}

function subtreeMatches(node: AccountNode, query: string): boolean {
  return matches(node, query) || node.children.some((child) => subtreeMatches(child, query));
}

/**
 * Visible rows, depth first. With a search query, every account on the path
 * to a match is shown expanded; otherwise children follow `expanded`.
 * `periodAmounts` (a section's) replaces balances with the period's amounts.
 */
export function visibleAccountRows(
  roots: AccountNode[],
  expanded: ReadonlySet<string>,
  query = '',
  periodAmounts?: ReadonlyMap<string, Units>
): AccountTreeRow[] {
  const rows: AccountTreeRow[] = [];
  const walk = (nodes: AccountNode[], depth: number) => {
    for (const node of nodes) {
      if (query && !subtreeMatches(node, query)) continue;
      const hasChildren = node.children.length > 0;
      const isExpanded = hasChildren && (query ? true : expanded.has(node.guid));
      rows.push({
        node,
        depth,
        hasChildren,
        expanded: isExpanded,
        total: periodAmounts ? (periodAmounts.get(node.guid) ?? ZERO_UNITS) : subtreeTotal(node),
        count: subtreeTxCount(node)
      });
      if (isExpanded) walk(node.children, depth + 1);
    }
  };
  walk(roots, 0);
  return rows;
}

/** Every account GUID with children (for "Expand all"). */
export function parentGuids(nodes: AccountNode[]): string[] {
  return nodes.flatMap((node) =>
    node.children.length > 0 ? [node.guid, ...parentGuids(node.children)] : []
  );
}
