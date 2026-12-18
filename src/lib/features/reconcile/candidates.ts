/** Pure candidate-list helpers for the reconcile page (tested, no Svelte state). */
import type { ReconcileCandidate } from '$lib/tauri';
import type { Units } from '$lib/utils/units';

export type CandidateSortKey = 'date' | 'description' | 'amount';

export interface CandidateFilter {
  /** Free-text query over description, number and memo (case-insensitive). */
  query: string;
  /** `query` parsed as an amount, so typing a figure also matches amounts. */
  queryAmount: Units | null;
  /** Exact-amount filter (e.g. "find the difference"). */
  amountFilter: Units | null;
  sortBy: CandidateSortKey;
  sortDir: 'asc' | 'desc';
}

/** Visible candidates in display order; date ties break on split guid. */
export function filterAndSortCandidates(
  candidates: readonly ReconcileCandidate[],
  { query, queryAmount, amountFilter, sortBy, sortDir }: CandidateFilter
): ReconcileCandidate[] {
  const q = query.trim().toLowerCase();
  const sorted = candidates.filter((c) => {
    if (amountFilter !== null && c.amount !== amountFilter) return false;
    if (!q) return true;
    const textMatch = [c.description, c.num, c.memo].some((f) => f?.toLowerCase().includes(q));
    const amountMatch = queryAmount !== null && c.amount === queryAmount;
    return textMatch || amountMatch;
  });
  const dir = sortDir === 'asc' ? 1 : -1;
  sorted.sort((a, b) => {
    if (sortBy === 'amount') return (a.amount - b.amount || 0) * dir;
    if (sortBy === 'description')
      return (
        (a.description ?? '').localeCompare(b.description ?? '', undefined, {
          sensitivity: 'base'
        }) * dir
      );
    if (a.postDate !== b.postDate) return (a.postDate < b.postDate ? -1 : 1) * dir;
    return (a.splitGuid < b.splitGuid ? -1 : 1) * dir;
  });
  return sorted;
}

/** Whether any candidate's checked state differs from its stored reconcile state. */
export function hasPendingReconcileUpdates(
  candidates: readonly ReconcileCandidate[],
  checked: Pick<Set<string>, 'has'>
): boolean {
  return candidates.some((c) => (checked.has(c.splitGuid) ? 'c' : 'n') !== c.reconcileState);
}

/** Reconcile-state changes needed to make the stored states match `checked`. */
export function pendingReconcileUpdates(
  candidates: readonly ReconcileCandidate[],
  checked: Pick<Set<string>, 'has'>
): { splitGuid: string; state: string }[] {
  return candidates
    .filter((c) => (checked.has(c.splitGuid) ? 'c' : 'n') !== c.reconcileState)
    .map((c) => ({ splitGuid: c.splitGuid, state: checked.has(c.splitGuid) ? 'c' : 'n' }));
}

/**
 * Ticked splits after the same statement was refetched: a tick the user
 * changed since `before` was loaded stays, every other row follows its stored
 * state, so a background refresh never loses unsaved marks nor hides a change
 * made elsewhere. With no `before` the stored states seed the ticks.
 */
export function carryMarks(
  before: readonly ReconcileCandidate[],
  after: readonly ReconcileCandidate[],
  checked: Pick<Set<string>, 'has'>
): string[] {
  const stored = new Map(before.map((c) => [c.splitGuid, c.reconcileState === 'c']));
  return after
    .filter((c) => {
      const was = stored.get(c.splitGuid);
      const ticked = checked.has(c.splitGuid);
      const unsaved = was !== undefined && ticked !== was;
      return unsaved ? ticked : c.reconcileState === 'c';
    })
    .map((c) => c.splitGuid);
}
