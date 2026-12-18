/** Tri-state of a select-all header checkbox over a list of rows. */
export type SelectionState = 'all' | 'some' | 'none';

/**
 * Tri-state of a header checkbox for `rows` against a `Set` or `Map` of
 * selected keys.
 */
export function selectionState<T, K>(
  selected: { has(key: K): boolean },
  rows: readonly T[],
  getKey: (row: T) => K
): SelectionState {
  if (rows.length === 0) return 'none';
  let count = 0;
  for (const row of rows) {
    if (selected.has(getKey(row))) count += 1;
  }
  if (count === 0) return 'none';
  return count === rows.length ? 'all' : 'some';
}

/**
 * Contiguous slice of `rows` from `fromKey` to `toKey` inclusive (in either
 * direction), preserving `rows` order. Falls back to `[toRow]` when `fromKey`
 * is null or missing from `rows`, and `[]` when `toKey` is not in `rows`.
 */
export function rangeSlice<T, K>(
  rows: readonly T[],
  fromKey: K | null,
  toKey: K,
  getKey: (row: T) => K
): T[] {
  const to = rows.findIndex((row) => getKey(row) === toKey);
  if (to === -1) return [];
  const from = fromKey === null ? -1 : rows.findIndex((row) => getKey(row) === fromKey);
  if (from === -1) return [rows[to]];
  const [start, end] = from <= to ? [from, to] : [to, from];
  return rows.slice(start, end + 1);
}
