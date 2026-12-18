import { today } from '$lib/utils/date-utils.svelte';
import { readReconcileDraft, removeReconcileDraft, writeReconcileDraft } from './reconcile-draft';

export interface ReconcileDraftOptions {
  guid: () => string | undefined;
  getEndingBalance: () => string;
  setEndingBalance: (value: string) => void;
  getStatementDate: () => string;
  setStatementDate: (value: string) => void;
  /** True when an explicit `?statement=` query param was given in the URL. */
  hasUrlStatement: () => boolean;
}

/**
 * Persist the reconcile page's ending balance and statement date per account in
 * localStorage so reloads or back-navigation don't drop them.
 */
export function useReconcileDraft({
  guid,
  getEndingBalance,
  setEndingBalance,
  getStatementDate,
  setStatementDate,
  hasUrlStatement
}: ReconcileDraftOptions) {
  let draftFor = $state<string | null>(null);

  $effect(() => {
    const g = guid();
    if (!g || draftFor === g) return;
    draftFor = g;
    const draft = readReconcileDraft(g);
    if (!draft) return;
    setEndingBalance(draft.endingBalance);
    // A `statement` URL param was shared/bookmarked explicitly, so it wins.
    if (draft.statementDate && !hasUrlStatement()) {
      setStatementDate(draft.statementDate);
    }
  });

  $effect(() => {
    const g = draftFor;
    const balance = getEndingBalance();
    const date = getStatementDate();
    if (!g) return;
    // Don't litter storage with pristine accounts.
    if (balance.trim() === '' && date === today.value) {
      removeReconcileDraft(g);
      return;
    }
    writeReconcileDraft(g, { endingBalance: balance, statementDate: date });
  });

  function clear(g: string) {
    removeReconcileDraft(g);
    // Reset to the pristine form before releasing the key: the read effect would
    // otherwise re-seed `draftFor` and the write effect would immediately save
    // the still-populated inputs back to storage.
    setEndingBalance('');
    setStatementDate(today.value);
    draftFor = g;
  }

  return { clear };
}
