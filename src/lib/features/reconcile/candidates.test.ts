import { describe, expect, it } from 'vitest';
import { toUnits } from '$lib/utils/units';
import type { ReconcileCandidate } from '$lib/tauri';
import {
  carryMarks,
  filterAndSortCandidates,
  hasPendingReconcileUpdates,
  pendingReconcileUpdates,
  type CandidateFilter
} from './candidates';

function candidate(
  splitGuid: string,
  postDate: string,
  amount: number,
  extra: Partial<ReconcileCandidate> = {}
): ReconcileCandidate {
  return {
    splitGuid,
    txGuid: `tx-${splitGuid}`,
    postDate,
    description: null,
    num: null,
    memo: null,
    amount: toUnits(amount),
    reconcileState: 'n',
    counterAccounts: [],
    ...extra
  };
}

const rows = [
  candidate('b', '2026-01-02', -40, { description: 'Groceries', memo: 'weekly' }),
  candidate('a', '2026-01-02', 12.5, { description: 'refund' }),
  candidate('c', '2026-01-01', 1000, { description: 'Salary', num: '1001' })
];

const base: CandidateFilter = {
  query: '',
  queryAmount: null,
  amountFilter: null,
  sortBy: 'date',
  sortDir: 'asc'
};

const guids = (list: ReconcileCandidate[]) => list.map((c) => c.splitGuid);

describe('filterAndSortCandidates', () => {
  it('sorts by date then split guid, in either direction', () => {
    expect(guids(filterAndSortCandidates(rows, base))).toEqual(['c', 'a', 'b']);
    expect(guids(filterAndSortCandidates(rows, { ...base, sortDir: 'desc' }))).toEqual([
      'b',
      'a',
      'c'
    ]);
  });

  it('sorts by amount and case-insensitive description', () => {
    expect(guids(filterAndSortCandidates(rows, { ...base, sortBy: 'amount' }))).toEqual([
      'b',
      'a',
      'c'
    ]);
    expect(guids(filterAndSortCandidates(rows, { ...base, sortBy: 'description' }))).toEqual([
      'b',
      'a',
      'c'
    ]);
  });

  it('matches text in description, number or memo, or a typed amount', () => {
    expect(guids(filterAndSortCandidates(rows, { ...base, query: 'WEEK' }))).toEqual(['b']);
    expect(guids(filterAndSortCandidates(rows, { ...base, query: '1001' }))).toEqual(['c']);
    expect(
      guids(filterAndSortCandidates(rows, { ...base, query: '12.50', queryAmount: toUnits(12.5) }))
    ).toEqual(['a']);
  });

  it('applies the amount filter exactly', () => {
    expect(guids(filterAndSortCandidates(rows, { ...base, amountFilter: toUnits(-40) }))).toEqual([
      'b'
    ]);
    expect(filterAndSortCandidates(rows, { ...base, amountFilter: toUnits(-40.0001) })).toEqual([]);
  });

  it('does not reorder its input', () => {
    filterAndSortCandidates(rows, base);
    expect(guids(rows)).toEqual(['b', 'a', 'c']);
  });
});

describe('pendingReconcileUpdates', () => {
  it('lists only rows whose checked state differs from the stored state', () => {
    const stored = [
      candidate('x', '2026-01-01', 1, { reconcileState: 'c' }),
      candidate('y', '2026-01-01', 2),
      candidate('z', '2026-01-01', 3, { reconcileState: 'c' })
    ];
    expect(pendingReconcileUpdates(stored, new Set(['x', 'y']))).toEqual([
      { splitGuid: 'y', state: 'c' },
      { splitGuid: 'z', state: 'n' }
    ]);
    expect(pendingReconcileUpdates(stored, new Set(['x', 'z']))).toEqual([]);
    expect(hasPendingReconcileUpdates(stored, new Set(['x', 'y']))).toBe(true);
    expect(hasPendingReconcileUpdates(stored, new Set(['x', 'z']))).toBe(false);
    expect(hasPendingReconcileUpdates([], new Set())).toBe(false);
  });
});

describe('carryMarks', () => {
  const cleared = { reconcileState: 'c' } as const;

  it('seeds from the stored states without an earlier load', () => {
    const after = [candidate('a', '2026-01-01', 1), candidate('b', '2026-01-02', 2, cleared)];
    // `checked` still holds another statement's ticks.
    expect(carryMarks([], after, new Set(['a']))).toEqual(['b']);
  });

  it('keeps unsaved ticks and unticks', () => {
    const list = [candidate('a', '2026-01-01', 1), candidate('b', '2026-01-02', 2, cleared)];
    expect(carryMarks(list, list, new Set(['a']))).toEqual(['a']);
  });

  it('follows a stored state that changed under an untouched row', () => {
    const before = [candidate('a', '2026-01-01', 1), candidate('b', '2026-01-02', 2, cleared)];
    const after = [candidate('a', '2026-01-01', 1, cleared), candidate('b', '2026-01-02', 2)];
    expect(carryMarks(before, after, new Set(['b']))).toEqual(['a']);
  });

  it('takes new rows as stored and drops the ones that left', () => {
    const before = [candidate('gone', '2026-01-01', 1)];
    const after = [candidate('n', '2026-01-03', 3), candidate('c', '2026-01-04', 4, cleared)];
    expect(carryMarks(before, after, new Set(['gone']))).toEqual(['c']);
  });

  it('matches the stored states after a save', () => {
    const before = [candidate('a', '2026-01-01', 1), candidate('b', '2026-01-02', 2, cleared)];
    const after = [candidate('a', '2026-01-01', 1, cleared), candidate('b', '2026-01-02', 2)];
    const checked = new Set(carryMarks(before, after, new Set(['a'])));
    expect(pendingReconcileUpdates(after, checked)).toEqual([]);
  });
});
