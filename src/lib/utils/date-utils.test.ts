import { describe, expect, it } from 'vitest';
import { bookSettings, resetBookSettings } from '$lib/stores/book-settings.svelte';
import {
  calendarDateToStr,
  computePrevRange,
  daysInMonth,
  getMonthRange,
  getMonthRangeSpan,
  getPnlPeriodRange,
  getPnlPresets,
  getQuarterRange,
  getYearRange,
  isFutureDate,
  isIsoDate,
  last12MonthsRange,
  monthName,
  PNL_PRESETS,
  todayStr
} from './date-utils.svelte';

describe('todayStr', () => {
  it('emits a local YYYY-MM-DD date', () => {
    const now = new Date();
    const expected = `${now.getFullYear()}-${String(now.getMonth() + 1).padStart(2, '0')}-${String(now.getDate()).padStart(2, '0')}`;
    expect(todayStr()).toBe(expected);
  });
});

describe('isIsoDate', () => {
  it('accepts real ISO dates including leap day', () => {
    expect(isIsoDate('2024-02-29')).toBe(true);
    expect(isIsoDate('2023-12-31')).toBe(true);
  });

  it('rejects impossible or misformatted dates', () => {
    expect(isIsoDate('2024-02-30')).toBe(false);
    expect(isIsoDate('2023-02-29')).toBe(false);
    expect(isIsoDate('2024-2-01')).toBe(false);
    expect(isIsoDate('2024-13-01')).toBe(false);
    expect(isIsoDate('')).toBe(false);
  });
});

describe('isFutureDate', () => {
  it('compares the date against local today', () => {
    expect(isFutureDate('2000-01-01')).toBe(false);
    expect(isFutureDate(todayStr())).toBe(false);
    expect(isFutureDate('2999-01-01')).toBe(true);
  });
});

describe('daysInMonth', () => {
  it('is leap-year aware', () => {
    expect(daysInMonth(2024, 2)).toBe(29);
    expect(daysInMonth(2023, 2)).toBe(28);
    expect(daysInMonth(2024, 4)).toBe(30);
    expect(daysInMonth(2024, 1)).toBe(31);
  });
});

describe('calendar ranges', () => {
  it('covers the full year', () => {
    const { start, end } = getYearRange(2024);
    expect(calendarDateToStr(start)).toBe('2024-01-01');
    expect(calendarDateToStr(end)).toBe('2024-12-31');
  });

  it('covers the full quarter', () => {
    const { start, end } = getQuarterRange(2024, 2);
    expect(calendarDateToStr(start)).toBe('2024-04-01');
    expect(calendarDateToStr(end)).toBe('2024-06-30');
  });

  it('clamps out-of-range quarters and months', () => {
    expect(calendarDateToStr(getQuarterRange(2024, 0).start)).toBe('2024-01-01');
    expect(calendarDateToStr(getQuarterRange(2024, 9).end)).toBe('2024-12-31');
    expect(calendarDateToStr(getMonthRange(2024, 0).start)).toBe('2024-01-01');
    expect(calendarDateToStr(getMonthRange(2024, 13).end)).toBe('2024-12-31');
  });

  it('covers the full leap February', () => {
    const { start, end } = getMonthRange(2024, 2);
    expect(calendarDateToStr(start)).toBe('2024-02-01');
    expect(calendarDateToStr(end)).toBe('2024-02-29');
  });

  it('spans whole months within a year', () => {
    const { start, end } = getMonthRangeSpan(2024, 3, 2024, 6);
    expect(calendarDateToStr(start)).toBe('2024-03-01');
    expect(calendarDateToStr(end)).toBe('2024-06-30');
  });

  it('spans a single month when both ends match', () => {
    const { start, end } = getMonthRangeSpan(2024, 5, 2024, 5);
    expect(calendarDateToStr(start)).toBe('2024-05-01');
    expect(calendarDateToStr(end)).toBe('2024-05-31');
  });

  it('normalizes reversed month order', () => {
    const { start, end } = getMonthRangeSpan(2024, 9, 2024, 4);
    expect(calendarDateToStr(start)).toBe('2024-04-01');
    expect(calendarDateToStr(end)).toBe('2024-09-30');
  });

  it('spans across years in either direction', () => {
    const forward = getMonthRangeSpan(2024, 11, 2025, 2);
    expect(calendarDateToStr(forward.start)).toBe('2024-11-01');
    expect(calendarDateToStr(forward.end)).toBe('2025-02-28');
    const reversed = getMonthRangeSpan(2025, 2, 2024, 11);
    expect(calendarDateToStr(reversed.start)).toBe('2024-11-01');
    expect(calendarDateToStr(reversed.end)).toBe('2025-02-28');
  });

  it('ends leap February correctly in a span', () => {
    const { start, end } = getMonthRangeSpan(2024, 1, 2024, 2);
    expect(calendarDateToStr(start)).toBe('2024-01-01');
    expect(calendarDateToStr(end)).toBe('2024-02-29');
  });
});

describe('computePrevRange', () => {
  it('returns the same-length window immediately before', () => {
    expect(computePrevRange('2024-01-01', '2024-01-31')).toEqual({
      prevFrom: '2023-12-01',
      prevTo: '2023-12-31'
    });
  });

  it('handles single-day ranges', () => {
    expect(computePrevRange('2024-03-15', '2024-03-15')).toEqual({
      prevFrom: '2024-03-14',
      prevTo: '2024-03-14'
    });
  });

  it('maps whole years to the whole previous year', () => {
    expect(computePrevRange('2026-01-01', '2026-12-31')).toEqual({
      prevFrom: '2025-01-01',
      prevTo: '2025-12-31'
    });
  });

  it('is leap-safe for whole years across leap boundaries', () => {
    expect(computePrevRange('2024-01-01', '2024-12-31')).toEqual({
      prevFrom: '2023-01-01',
      prevTo: '2023-12-31'
    });
    expect(computePrevRange('2025-01-01', '2025-12-31')).toEqual({
      prevFrom: '2024-01-01',
      prevTo: '2024-12-31'
    });
  });
});

describe('PNL_PRESETS', () => {
  it('offers This year as a full calendar year by default', () => {
    resetBookSettings();
    const preset = PNL_PRESETS.find((p) => p.label === 'This year');
    expect(preset).toBeDefined();
    const year = new Date().getFullYear();
    const { start, end } = preset!.getRange();
    expect(calendarDateToStr(start)).toBe(`${year}-01-01`);
    expect(calendarDateToStr(end)).toBe(`${year}-12-31`);
  });

  it('respects fiscalYearStartMonth from book settings and explicit overrides', () => {
    const expected = getPnlPeriodRange('this_year', 4);
    const explicit = getPnlPresets(4)
      .find((p) => p.label === 'This year')!
      .getRange();
    expect(calendarDateToStr(explicit.start)).toBe(calendarDateToStr(expected.start));
    expect(calendarDateToStr(explicit.end)).toBe(calendarDateToStr(expected.end));

    try {
      bookSettings.value = { ...bookSettings.value, fiscalYearStartMonth: 4 };
      const dynamic = PNL_PRESETS.find((p) => p.label === 'This year')!.getRange();
      expect(calendarDateToStr(dynamic.start)).toBe(calendarDateToStr(expected.start));
      expect(calendarDateToStr(dynamic.end)).toBe(calendarDateToStr(expected.end));
    } finally {
      resetBookSettings();
    }
  });
});

describe('getPnlPeriodRange', () => {
  it('resolves a January fiscal year as the calendar year', () => {
    const year = new Date().getFullYear();
    const { start, end } = getPnlPeriodRange('this_year', 1);
    expect(start.toString()).toBe(`${year}-01-01`);
    expect(end.toString()).toBe(`${year}-12-31`);
  });

  it('wraps non-January fiscal years around today', () => {
    const { start, end } = getPnlPeriodRange('this_year', 4);
    const today = todayStr();
    expect(start.day).toBe(1);
    expect(end.day).toBe(daysInMonth(end.year, end.month));
    expect((end.year - start.year) * 12 + (end.month - start.month)).toBe(11);
    expect(start.toString() <= today && today <= end.toString()).toBe(true);
  });

  it('starts in the previous calendar year when today precedes the fiscal start', () => {
    const now = new Date();
    const thisMonth = now.getMonth() + 1;
    const fyStart = (thisMonth % 12) + 1;
    const expectedYear = fyStart === 1 ? now.getFullYear() : now.getFullYear() - 1;
    expect(getPnlPeriodRange('this_year', fyStart).start.toString()).toBe(
      `${expectedYear}-${String(fyStart).padStart(2, '0')}-01`
    );
  });

  it('clamps invalid fiscal starts (0 → January, 99 → December)', () => {
    const year = new Date().getFullYear();
    expect(getPnlPeriodRange('this_year', 0).start.toString()).toBe(`${year}-01-01`);
    expect(getPnlPeriodRange('this_year', 99).start.month).toBe(12);
  });

  it('resolves month and quarter presets to calendar units', () => {
    const now = new Date();
    const year = now.getFullYear();
    const month = now.getMonth() + 1;
    const monthRange = getPnlPeriodRange('this_month', 1);
    expect(monthRange.start.toString()).toBe(`${year}-${String(month).padStart(2, '0')}-01`);
    expect(monthRange.end.toString()).toBe(
      `${year}-${String(month).padStart(2, '0')}-${daysInMonth(year, month)}`
    );
    const quarterRange = getPnlPeriodRange('this_quarter', 1);
    const quarterStartMonth = Math.floor(now.getMonth() / 3) * 3 + 1;
    expect(quarterRange.start.toString()).toBe(
      `${year}-${String(quarterStartMonth).padStart(2, '0')}-01`
    );
  });
});

describe('last12MonthsRange', () => {
  it('spans twelve complete calendar months ending last month', () => {
    const { start, end } = last12MonthsRange();
    expect(start.day).toBe(1);
    expect(end.day).toBe(daysInMonth(end.year, end.month));
    const monthDistance = (end.year - start.year) * 12 + (end.month - start.month);
    expect(monthDistance).toBe(11);
  });
});

describe('monthName', () => {
  it('returns cached localized month names per locale', () => {
    expect(monthName(1, 'en-US')).toBe('January');
    expect(monthName(12, 'en-US')).toBe('December');
    expect(monthName(1, 'en-US')).toBe('January');
    expect(monthName(1, 'es-ES').toLowerCase()).toBe('enero');
  });
});
