import { describe, expect, it } from 'vitest';
import { rangeSlice, selectionState } from './selection';

const rows = [{ id: 'a' }, { id: 'b' }, { id: 'c' }, { id: 'd' }];
const getId = (r: { id: string }) => r.id;

describe('selectionState', () => {
  it('reports none for empty rows or empty selection', () => {
    expect(selectionState(new Set<string>(), [], getId)).toBe('none');
    expect(selectionState(new Set<string>(), rows, getId)).toBe('none');
    expect(selectionState(new Map<string, number>(), rows, getId)).toBe('none');
  });

  it('reports some when a proper subset is selected', () => {
    expect(selectionState(new Set(['b']), rows, getId)).toBe('some');
    expect(
      selectionState(
        new Map([
          ['a', 1],
          ['d', 2]
        ]),
        rows,
        getId
      )
    ).toBe('some');
  });

  it('reports all when every visible row is selected (ignoring off-list keys)', () => {
    expect(selectionState(new Set(['a', 'b', 'c', 'd', 'extra']), rows, getId)).toBe('all');
    expect(selectionState(new Map(rows.map((r) => [r.id, r])), rows, getId)).toBe('all');
  });
});

describe('rangeSlice', () => {
  it('returns the inclusive slice in list order in either direction', () => {
    expect(rangeSlice(rows, 'b', 'd', getId).map(getId)).toEqual(['b', 'c', 'd']);
    expect(rangeSlice(rows, 'd', 'b', getId).map(getId)).toEqual(['b', 'c', 'd']);
    expect(rangeSlice(rows, 'c', 'c', getId).map(getId)).toEqual(['c']);
  });

  it('falls back to the target row when anchor is null or absent', () => {
    expect(rangeSlice(rows, null, 'c', getId).map(getId)).toEqual(['c']);
    expect(rangeSlice(rows, 'missing', 'c', getId).map(getId)).toEqual(['c']);
  });

  it('returns empty when the target key is absent', () => {
    expect(rangeSlice(rows, 'a', 'missing', getId)).toEqual([]);
  });
});
