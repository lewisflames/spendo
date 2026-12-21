import { describe, expect, it } from 'vitest';
import { isFutureDate, isIsoDate, today, todayStr } from './date-strings.svelte';

describe('date-strings (zero-dep date helpers)', () => {
  it('todayStr returns local YYYY-MM-DD and matches reactive today.value', () => {
    const now = new Date();
    const expected = `${now.getFullYear()}-${String(now.getMonth() + 1).padStart(2, '0')}-${String(now.getDate()).padStart(2, '0')}`;
    expect(todayStr()).toBe(expected);
    expect(today.value).toBe(expected);
  });

  it('isIsoDate validates exact YYYY-MM-DD format and calendar round-trip', () => {
    expect(isIsoDate('2024-02-29')).toBe(true);
    expect(isIsoDate('2026-01-01')).toBe(true);
    expect(isIsoDate('2026-12-31')).toBe(true);

    expect(isIsoDate('2024-02-30')).toBe(false);
    expect(isIsoDate('2023-02-29')).toBe(false);
    expect(isIsoDate('2024-00-10')).toBe(false);
    expect(isIsoDate('2024-13-01')).toBe(false);
    expect(isIsoDate('2024-04-31')).toBe(false);
    expect(isIsoDate('2024-2-01')).toBe(false);
    expect(isIsoDate('2024-01-15T00:00:00Z')).toBe(false);
    expect(isIsoDate('')).toBe(false);
  });

  it('isFutureDate compares lexicographically against local today', () => {
    expect(isFutureDate('1999-12-31')).toBe(false);
    expect(isFutureDate(todayStr())).toBe(false);
    expect(isFutureDate('2999-01-01')).toBe(true);
  });
});
