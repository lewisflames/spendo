import { beforeEach, describe, expect, it } from 'vitest';
import { appSettings } from '$lib/stores/settings.svelte';
import { DATE_RANGE_PRESETS, dateRangeLabel, matchDateRangePreset } from './date-range-presets';

const TODAY = '2026-03-15';

function preset(id: string) {
  const p = DATE_RANGE_PRESETS.find((p) => p.id === id);
  if (!p) throw new Error(id);
  return p;
}

describe('DATE_RANGE_PRESETS', () => {
  it('spans whole months around today', () => {
    expect(preset('thisMonth').range(TODAY)).toEqual({ from: '2026-03-01', to: '2026-03-31' });
    expect(preset('lastMonth').range(TODAY)).toEqual({ from: '2026-02-01', to: '2026-02-28' });
    expect(preset('thisYear').range(TODAY)).toEqual({ from: '2026-01-01', to: '2026-12-31' });
    expect(preset('last12Months').range(TODAY)).toEqual({
      from: '2025-04-01',
      to: '2026-03-31'
    });
  });

  it('crosses the year boundary in January', () => {
    expect(preset('lastMonth').range('2026-01-31')).toEqual({
      from: '2025-12-01',
      to: '2025-12-31'
    });
    expect(preset('last12Months').range('2026-01-31')).toEqual({
      from: '2025-02-01',
      to: '2026-01-31'
    });
  });

  it('knows leap years', () => {
    expect(preset('lastMonth').range('2024-03-31')).toEqual({
      from: '2024-02-01',
      to: '2024-02-29'
    });
  });

  it('respects fiscalYearStartMonth for This year', () => {
    expect(preset('thisYear').range('2026-03-15', 4)).toEqual({
      from: '2025-04-01',
      to: '2026-03-31'
    });
    expect(preset('thisYear').range('2026-04-01', 4)).toEqual({
      from: '2026-04-01',
      to: '2027-03-31'
    });
    expect(dateRangeLabel({ from: '2025-04-01', to: '2026-03-31' }, '2026-03-15', 4)).toBe(
      'This year'
    );
  });
});

describe('matchDateRangePreset', () => {
  it('names a range only when both ends match', () => {
    expect(matchDateRangePreset({ from: '2026-03-01', to: '2026-03-31' }, TODAY)?.id).toBe(
      'thisMonth'
    );
    expect(matchDateRangePreset({ from: '2026-03-01', to: '2026-03-30' }, TODAY)).toBeNull();
    expect(matchDateRangePreset({ from: '2026-03-01', to: '' }, TODAY)).toBeNull();
    expect(matchDateRangePreset({ from: '', to: '' }, TODAY)).toBeNull();
  });
});

describe('dateRangeLabel', () => {
  beforeEach(() => {
    appSettings.value = { ...appSettings.value, locale: 'en-US' };
  });

  it('says "Any date" with no bounds and a preset name when one matches', () => {
    expect(dateRangeLabel({ from: '', to: '' }, TODAY)).toBe('Any date');
    expect(dateRangeLabel({ from: '2026-01-01', to: '2026-12-31' }, TODAY)).toBe('This year');
  });

  it('shows open-ended ranges, as links can set only one side', () => {
    expect(dateRangeLabel({ from: '2026-01-05', to: '' }, TODAY)).toBe('From Jan 5, 2026');
    expect(dateRangeLabel({ from: '', to: '2026-03-03' }, TODAY)).toBe('Until Mar 3, 2026');
  });

  it('drops the repeated year within one year', () => {
    expect(dateRangeLabel({ from: '2026-01-05', to: '2026-03-03' }, TODAY)).toBe(
      'Jan 5 – Mar 3, 2026'
    );
    expect(dateRangeLabel({ from: '2025-12-05', to: '2026-03-03' }, TODAY)).toBe(
      'Dec 5, 2025 – Mar 3, 2026'
    );
    expect(dateRangeLabel({ from: '2026-01-05', to: '2026-01-05' }, TODAY)).toBe('Jan 5, 2026');
  });
});
