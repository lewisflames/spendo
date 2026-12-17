import { describe, expect, it } from 'vitest';
import { kpiChange } from './kpi-change';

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
