import { SvelteMap } from 'svelte/reactivity';
import { activeBookPath } from '$lib/stores/db.svelte';
import { useResetPageOnChange } from '$lib/hooks/use-page-reset.svelte';
import type { BulkAction, BulkTarget, Filters, TagRef, TransactionRow } from '$lib/tauri';
import {
  pageSelectionState,
  rangeRows,
  selectionAccounts,
  selectionTags,
  sharedPayee
} from './bulk-edit';

export interface BulkSelectionOptions {
  getRows: () => TransactionRow[];
  getTotal: () => number;
  getFilters: () => Filters;
}

/**
 * Multi-page row selection and lazy bulk-edit dialog state for `/transactions`.
 * Dialog-only derivations stay idle while `bulkOpen` is false.
 */
export function useBulkSelection({ getRows, getTotal, getFilters }: BulkSelectionOptions) {
  // Selected rows keep their loaded data so the dialog can offer the accounts
  // they post to, across pages. "All matching" reaches rows never loaded, so
  // it targets the filters instead.
  const selected = new SvelteMap<string, TransactionRow>();
  let allMatching = $state(false);
  /** Last toggled row: the shift-click range anchor. Not reactive on purpose. */
  let anchor: string | null = null;
  let bulkKind = $state<BulkAction['kind']>('moveSplits');
  let bulkOpen = $state(false);

  const hasSelection = $derived(allMatching || selected.size > 0);
  const count = $derived(allMatching ? getTotal() : selected.size);
  const pageFullySelected = $derived(pageSelectionState(selected, getRows()) === 'all');

  function clear() {
    selected.clear();
    allMatching = false;
    anchor = null;
  }

  // A different query or book makes the selection meaningless.
  useResetPageOnChange(() => JSON.stringify(getFilters()), clear);
  useResetPageOnChange(() => activeBookPath.value, clear);

  function toggleRow(txn: TransactionRow, next: boolean) {
    allMatching = false;
    if (next) selected.set(txn.guid, txn);
    else selected.delete(txn.guid);
    anchor = txn.guid;
  }

  function togglePage(next: boolean) {
    allMatching = false;
    for (const txn of getRows()) {
      if (next) selected.set(txn.guid, txn);
      else selected.delete(txn.guid);
    }
  }

  function selectRange(guid: string) {
    allMatching = false;
    for (const txn of rangeRows(getRows(), anchor, guid)) selected.set(txn.guid, txn);
    anchor = guid;
  }

  function open(kind: BulkAction['kind']) {
    bulkKind = kind;
    bulkOpen = true;
  }

  // Dialog-only derivations: skip scanning selected rows until the dialog opens.
  const target = $derived.by<BulkTarget>(() => {
    if (!bulkOpen) return { kind: 'guids', guids: [] };
    if (allMatching) {
      const f = getFilters();
      return {
        kind: 'matching',
        filters: Object.keys(f).length > 0 ? f : null,
        expectedCount: getTotal()
      };
    }
    return { kind: 'guids', guids: [...selected.keys()] };
  });

  const selectionAccountGuids = $derived<string[]>(
    bulkOpen ? selectionAccounts(selected.values()).map((a) => a.guid) : []
  );

  const selectionTagList = $derived<TagRef[]>(bulkOpen ? selectionTags(selected.values()) : []);

  const sharedDescription = $derived.by(() => {
    if (!bulkOpen || allMatching) return '';
    let first: string | null = null;
    for (const row of selected.values()) {
      const next = row.description ?? '';
      if (first === null) first = next;
      else if (first !== next) return '';
    }
    return first ?? '';
  });

  const defaultPayee = $derived(bulkOpen && !allMatching ? sharedPayee(selected.values()) : '');

  return {
    selected,
    get allMatching() {
      return allMatching;
    },
    set allMatching(value: boolean) {
      allMatching = value;
    },
    get bulkKind() {
      return bulkKind;
    },
    get bulkOpen() {
      return bulkOpen;
    },
    set bulkOpen(value: boolean) {
      bulkOpen = value;
    },
    get hasSelection() {
      return hasSelection;
    },
    get count() {
      return count;
    },
    get pageFullySelected() {
      return pageFullySelected;
    },
    get target() {
      return target;
    },
    get selectionAccountGuids() {
      return selectionAccountGuids;
    },
    get selectionTagList() {
      return selectionTagList;
    },
    get sharedDescription() {
      return sharedDescription;
    },
    get defaultPayee() {
      return defaultPayee;
    },
    clear,
    toggleRow,
    togglePage,
    selectRange,
    open
  };
}
