import type { Snippet } from 'svelte';

/**
 * One filter in a `FilterToolbar`. While on (`value` set) it shows as a chip
 * ("Tag: Groceries ×"); while off, the toolbar's Filter menu offers it when it
 * has a `picker`. Pages build these from their own state, so a new kind
 * (account, category…) is one more entry, not a toolbar change.
 */
export interface ToolbarFilter {
  /** Stable key, unique within the toolbar (e.g. `tag`). */
  key: string;
  /** The kind's name, sentence case: "Tag", "Payee", "Amount". */
  label: string;
  /** Name of the selected value; `null` while the filter is off. */
  value: string | null;
  /** Turns the filter off. */
  clear: () => void;
  /**
   * Picks a value, rendered in a popover; call `done` after a pick to close
   * it. Without one the filter is only set from elsewhere (a link, a click
   * in the table) and only its chip shows.
   */
  picker?: Snippet<[done: () => void]>;
}
