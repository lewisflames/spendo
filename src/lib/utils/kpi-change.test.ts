import { describe, expect, it } from 'vitest';
import { kpiChange, previousMonthToDate } from './kpi-change';

describe('kpiChange', () => {
  it('gives the difference and its share of the previous value', () => {
    expect(kpiChange(120, 100, 'vs previous')).toEqual({
      difference: 20,
      pct: 20,
      label: 'vs previous'
    });
  });

  it('measures the percentage against the size of a negative previous value', () => {
    expect(kpiChange(-50, -100, 'x').pct).toBe(50);
  });

  it('has no percentage when the previous value was zero', () => {
    expect(kpiChange(30, 0, 'x')).toMatchObject({ difference: 30, pct: null });
  });
});

describe('previousMonthToDate', () => {
  it('takes the same days of last month', () => {
    expect(previousMonthToDate('2026-10-20')).toEqual({ from: '2026-09-01', to: '2026-09-20' });
  });

  it('clamps to a shorter month and crosses the year', () => {
    expect(previousMonthToDate('2026-03-31')).toEqual({ from: '2026-02-01', to: '2026-02-28' });
    expect(previousMonthToDate('2024-03-30')).toEqual({ from: '2024-02-01', to: '2024-02-29' });
    expect(previousMonthToDate('2026-01-15')).toEqual({ from: '2025-12-01', to: '2025-12-15' });
  });
});
