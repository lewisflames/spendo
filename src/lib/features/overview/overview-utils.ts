import type { AccountNode, AccountsResult } from '$lib/tauri';
import { CATEGORY_LABEL_PLURAL, nodeCategory } from '$lib/features/accounts/account-types';
import { subtreeTotal } from '$lib/features/reports/balance-sheet';
import { sumUnits, type Units } from '$lib/utils/units';

export interface BalanceRow {
  node: AccountNode;
  /** Placeholder-aware subtree total, as the accounts page and balance sheet show it. */
  total: Units;
}

export interface BalanceSection {
  category: 'ASSET' | 'LIABILITY';
  label: string;
  total: Units;
  /** The largest accounts, at most the limit. */
  rows: BalanceRow[];
  /** Accounts with a balance left out of `rows`. */
  more: number;
}

/**
 * The accounts that hold money in one section: placeholders are opened up
 * (they only group), any other account stands for its whole subtree.
 */
function holdingAccounts(nodes: AccountNode[]): BalanceRow[] {
  return nodes.flatMap((node) =>
    node.placeholder ? holdingAccounts(node.children) : [{ node, total: subtreeTotal(node) }]
  );
}

/**
 * Assets and liabilities for the Overview: each section's total (as on the
 * accounts page) and its largest accounts with a non-zero balance. Sections
 * without accounts are left out.
 */
export function balanceSections(data: AccountsResult, limit: number): BalanceSection[] {
  return (['ASSET', 'LIABILITY'] as const).flatMap((category) => {
    const trees = data.trees.filter((tree) => nodeCategory(tree.accountType) === category);
    if (trees.length === 0) return [];
    const held = holdingAccounts(trees)
      .filter((row) => row.total !== 0)
      .sort(
        (a, b) => Math.abs(b.total) - Math.abs(a.total) || a.node.name.localeCompare(b.node.name)
      );
    return [
      {
        category,
        label: CATEGORY_LABEL_PLURAL[category],
        total: sumUnits(trees.map(subtreeTotal)),
        rows: held.slice(0, limit),
        more: Math.max(0, held.length - limit)
      }
    ];
  });
}
