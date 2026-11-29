import type { SplitDetail, SplitInput } from '$lib/tauri';

/** Stored precision of split values and quantities (`VALUE_DENOM`,
 * `QUANTITY_DENOM` in `transactions.rs`). */
const VALUE_SCALE = 10_000;
const QUANTITY_SCALE = 100_000_000;

export function isLockedSplit(split: Pick<SplitDetail, 'reconcileState'>): boolean {
  return split.reconcileState === 'c' || split.reconcileState === 'y';
}

/**
 * Cleared or reconciled splits a save would reset to New: removed ones, and
 * those whose account, amount or share count changed. Mirrors
 * `plan_split_changes` in `transactions.rs`: inputs match stored splits by
 * GUID (the first input wins), and a split without a quantity stores its
 * amount as one. Header, memo and unlocked-split edits return none.
 */
export function unreconciledBySave(stored: SplitDetail[], inputs: SplitInput[]): SplitDetail[] {
  return stored.filter((split) => {
    if (!isLockedSplit(split)) return false;
    const input = inputs.find((i) => i.guid === split.guid);
    if (!input) return true;
    const sameValue =
      Math.round(input.amount * VALUE_SCALE) === Math.round(split.amount * VALUE_SCALE);
    const sameQuantity =
      Math.round((input.quantity ?? input.amount) * QUANTITY_SCALE) ===
      Math.round(split.quantity * QUANTITY_SCALE);
    return input.accountGuid !== split.accountGuid || !sameValue || !sameQuantity;
  });
}
