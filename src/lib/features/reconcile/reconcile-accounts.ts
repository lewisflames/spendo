import type { AccountNode, ReconcileAccountSummary } from '$lib/tauri';
import { keepDuplicateParentPaths } from '$lib/features/accounts/account-picker-utils';
import { isReconcilable } from './math';
import { ZERO_UNITS, type Units } from '$lib/utils/units';

export interface ReconcileAccountStats {
  /** Splits still 'n' (never cleared) in the visibility window. */
  unreconciledCount: number;
  /** Splits saved as 'c' (progress not yet finished). */
  clearedCount: number;
  /** Signed display total of the 'n' splits, in the account's commodity. */
  unclearedTotal: Units;
  /** False for an asset account never reconciled in Spendo (a device being
   * depreciated): its uncleared splits aren't work to do. */
  countsUncleared: boolean;
  lastReconciledDate: string | null;
}

const EMPTY_STATS: ReconcileAccountStats = {
  unreconciledCount: 0,
  clearedCount: 0,
  unclearedTotal: ZERO_UNITS,
  countsUncleared: true,
  lastReconciledDate: null
};

export interface ReconcilableAccount {
  guid: string;
  /** Full display path, e.g. `Assets › Checking`. */
  label: string;
  /** Leaf account name, e.g. `Checking`. */
  display: string;
  /** Ancestor display path; set only when `display` is shared by several rows. */
  parentPath: string | null;
  name: string;
  description: string | null;
  code: string | null;
  commodity: string | null;
  accountType: string;
  balance: Units;
  txCount: number;
  stats: ReconcileAccountStats;
}

/** Whether an account has something to reconcile, or saved progress to finish. */
export function needsAttention({ stats }: ReconcilableAccount): boolean {
  return (stats.countsUncleared && stats.unreconciledCount > 0) || stats.clearedCount > 0;
}

/** Flatten account trees to reconcilable accounts (cash-like, non-placeholder)
 * with leaf account names, sorted by full path, merging per-account reconcile
 * progress from `fetchReconcileSummaries`. */
export function flattenReconcilableAccounts(
  trees: AccountNode[] | null | undefined,
  summaries: readonly ReconcileAccountSummary[] = []
): ReconcilableAccount[] {
  if (!trees) return [];
  const statsByGuid = new Map(summaries.map((s) => [s.accountGuid, s]));
  const out: ReconcilableAccount[] = [];
  function walk(nodes: AccountNode[], ancestors: string[]) {
    for (const n of nodes) {
      const display = n.name;
      const path = [...ancestors, display];
      if (isReconcilable(n.accountType, n.placeholder)) {
        const summary = statsByGuid.get(n.guid);
        out.push({
          guid: n.guid,
          label: path.join(' › '),
          display,
          parentPath: path.slice(0, -1).join(' › ') || null,
          name: n.name,
          description: n.description,
          code: n.code,
          commodity: n.commodity,
          accountType: n.accountType,
          balance: n.balance,
          txCount: n.txCount,
          stats: summary
            ? {
                unreconciledCount: summary.unreconciledCount,
                clearedCount: summary.clearedCount,
                unclearedTotal: summary.unclearedTotal,
                countsUncleared: summary.countsUncleared,
                lastReconciledDate: summary.lastReconciledDate
              }
            : EMPTY_STATS
        });
      }
      if (n.children.length > 0) walk(n.children, path);
    }
  }
  walk(trees, []);
  keepDuplicateParentPaths(out);
  out.sort((a, b) => a.label.localeCompare(b.label));
  return out;
}
