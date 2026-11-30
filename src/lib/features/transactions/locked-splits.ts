import type { SplitDetail, SplitInput } from '$lib/tauri';
import { quantityFromUnits } from '$lib/utils/quantity';

export function isLockedSplit(split: Pick<SplitDetail, 'reconcileState'>): boolean {
  return split.reconcileState === 'c' || split.reconcileState === 'y';
}

/**
 * Cleared or reconciled splits a save would reset to New: removed ones, and
 * those whose account, amount or share count changed. Mirrors
 * `plan_split_changes` in `transactions.rs`: inputs match stored splits by
 * GUID (the first input wins), and a split without a quantity stores its
 * amount as one. Amounts and quantities are exact integers, compared with
 * `===`. Header, memo and unlocked-split edits return none.
 */
export function unreconciledBySave(stored: SplitDetail[], inputs: SplitInput[]): SplitDetail[] {
  return stored.filter((split) => {
    if (!isLockedSplit(split)) return false;
    const input = inputs.find((i) => i.guid === split.guid);
    if (!input) return true;
    const sameQuantity =
      (input.quantity ?? quantityFromUnits(input.amount)) ===
      (split.quantity ?? quantityFromUnits(split.amount));
    return (
      input.accountGuid !== split.accountGuid || input.amount !== split.amount || !sameQuantity
    );
  });
}
