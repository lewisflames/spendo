import { afterEach, describe, expect, it } from 'vitest';
import { dbSession } from '$lib/stores/db.svelte';
import { appSettings, resetSettings } from '$lib/stores/settings.svelte';
import {
  clampPctZero,
  clampZero,
  EMPTY_DASH,
  fmtPct,
  formatAllocPct,
  formatBytes,
  formatCurrency,
  formatDate,
  formatDateRange,
  formatInteger,
  formatNumber,
  formatRelativeTime,
  formatShares,
  parseLocalDate,
  plural,
  resultColor,
  sessionCurrency,
  withSign,
  yearOf
} from './format.svelte';

describe('resultColor', () => {
  it('leaves zero neutral, since it has no sign to show', () => {
    expect(resultColor(0)).toBe('');
    expect(resultColor(0, false)).toBe('');
    expect(resultColor(-0)).toBe('');
    expect(resultColor(Number.NaN)).toBe('');
  });

  it('flips with positiveGood', () => {
    expect(resultColor(5)).toBe('text-success');
    expect(resultColor(-5)).toBe('text-destructive');
    expect(resultColor(5, false)).toBe('text-destructive');
    expect(resultColor(-5, false)).toBe('text-success');
  });
});

describe('withSign', () => {
  it('adds a plus to positives only, once', () => {
    expect(withSign('€5.00', 5)).toBe('+€5.00');
    expect(withSign('+€5.00', 5)).toBe('+€5.00');
    expect(withSign('-€5.00', -5)).toBe('-€5.00');
    expect(withSign('€0.00', 0)).toBe('€0.00');
  });
});

describe('fmtPct', () => {
  it('formats with one decimal and an explicit sign on non-zero values', () => {
    expect(fmtPct(12.345)).toBe('+12.3%');
    expect(fmtPct(-4)).toBe('-4.0%');
    expect(fmtPct(0)).toBe('0.0%');
  });

  it('renders a dash for nullish input', () => {
    expect(fmtPct(null)).toBe(EMPTY_DASH);
    expect(fmtPct(undefined)).toBe(EMPTY_DASH);
  });

  it('clamps sub-tenth dust so 0.0% never carries a plus or minus sign', () => {
    expect(fmtPct(0.04)).toBe('0.0%');
    expect(fmtPct(-0.04)).toBe('0.0%');
    expect(fmtPct(-0)).toBe('0.0%');
    expect(fmtPct(0.05)).toBe('+0.1%');
    expect(fmtPct(-0.05)).toBe('-0.1%');
    expect(clampPctZero(0.04)).toBe(0);
    expect(clampPctZero(-0.04)).toBe(0);
    expect(resultColor(clampPctZero(0.04))).toBe('');
    expect(resultColor(clampPctZero(-0.04))).toBe('');
  });
});

describe('formatAllocPct', () => {
  it('formats percentages without a sign prefix and clamps negative zero dust', () => {
    expect(formatAllocPct(25.34)).toBe('25.3%');
    expect(formatAllocPct(0)).toBe('0.0%');
    expect(formatAllocPct(-0)).toBe('0.0%');
    expect(formatAllocPct(-0.04)).toBe('0.0%');
    expect(formatAllocPct(0.04)).toBe('0.0%');
    expect(formatAllocPct(-0.05)).toBe('-0.1%');
  });
});

describe('clampZero', () => {
  it('snaps float dust to zero', () => {
    expect(clampZero(-0.004)).toBe(0);
    expect(clampZero(0.0049)).toBe(0);
  });

  it('keeps real values', () => {
    expect(clampZero(0.005)).toBe(0.005);
    expect(clampZero(-3.5)).toBe(-3.5);
  });
});

describe('formatBytes', () => {
  it('formats binary units with a dash for invalid input', () => {
    expect(formatBytes(0)).toBe('0 B');
    expect(formatBytes(512)).toBe('512 B');
    expect(formatBytes(1536)).toBe('1.5 KB');
    expect(formatBytes(10 * 1024 * 1024)).toBe('10 MB');
    expect(formatBytes(-1)).toBe(EMPTY_DASH);
    expect(formatBytes(Number.NaN)).toBe(EMPTY_DASH);
  });
});

describe('formatCurrency', () => {
  it('falls back to a plain number for unusable currency codes', () => {
    for (const currency of ['Unknown', '']) {
      expect(() => formatCurrency(1, currency)).not.toThrow();
      expect(formatCurrency(1, currency).length).toBeGreaterThan(0);
    }
  });
});

describe('parseLocalDate', () => {
  it('parses date-only strings as local midnight, not UTC', () => {
    const d = parseLocalDate('2024-01-15');
    expect(d.getFullYear()).toBe(2024);
    expect(d.getMonth()).toBe(0);
    expect(d.getDate()).toBe(15);
    expect(d.getHours()).toBe(0);
  });

  it('accepts YYYY-MM as the first of the month', () => {
    const d = parseLocalDate('2024-02');
    expect(d.getFullYear()).toBe(2024);
    expect(d.getMonth()).toBe(1);
    expect(d.getDate()).toBe(1);
  });

  it('pins time-bearing strings to their date portion as local midnight', () => {
    const d = parseLocalDate('2024-01-15 10:30:00');
    expect(d.getFullYear()).toBe(2024);
    expect(d.getMonth()).toBe(0);
    expect(d.getDate()).toBe(15);
  });

  it('keeps full ISO-8601 timestamps as instants', () => {
    const iso = '2024-01-15T10:30:00.000Z';
    expect(parseLocalDate(iso).getTime()).toBe(new Date(iso).getTime());
  });

  it('passes Date instances through the constructor', () => {
    const src = new Date(2024, 5, 10, 12);
    expect(parseLocalDate(src).getTime()).toBe(src.getTime());
  });

  it('matches invalid-date and pre-100 year behavior on the fast path', () => {
    expect(Number.isNaN(parseLocalDate('2024-13-01').getTime())).toBe(true);
    expect(Number.isNaN(parseLocalDate('2024-00-10').getTime())).toBe(true);
    expect(Number.isNaN(parseLocalDate('2024-13').getTime())).toBe(true);
    expect(parseLocalDate('0050-01-01').getFullYear()).toBe(50);
  });
});

describe('sessionCurrency and fast-path Intl caches', () => {
  afterEach(() => {
    dbSession.value = null;
    resetSettings();
  });

  it('memoizes sessionCurrency and falls back to EUR for missing or invalid codes', () => {
    expect(sessionCurrency()).toBe('EUR');
    const summary = {
      currency: 'USD',
      totalAccounts: 1,
      totalTransactions: 0,
      earliestDate: null,
      latestDate: null,
      netWorth: 0,
      readOnly: false,
      minWriterVersion: null
    };
    dbSession.value = { bookGeneration: 1, summary };
    expect(sessionCurrency()).toBe('USD');
    dbSession.value = { bookGeneration: 1, summary: { ...summary } };
    expect(sessionCurrency()).toBe('USD');
    dbSession.value = {
      bookGeneration: 1,
      summary: { ...summary, currency: 'Unknown' }
    };
    expect(sessionCurrency()).toBe('EUR');
  });

  it('respects locale switches across fast-path number, share, integer, and currency caches', () => {
    appSettings.value = { ...appSettings.value, locale: 'en-US' };
    expect(formatNumber(1234.5)).toBe('1,234.5');
    expect(formatShares(12.5)).toBe('12.50');
    expect(formatInteger(1234.8)).toBe('1,235');
    expect(formatCurrency(12.5, 'USD')).toBe('$12.50');

    appSettings.value = { ...appSettings.value, locale: 'de-DE' };
    expect(formatNumber(1234.5)).toBe('1.234,5');
    expect(formatShares(12.5)).toBe('12,50');
    expect(formatInteger(1234.8)).toBe('1.235');
    expect(formatCurrency(12.5, 'EUR')).toContain('12,50');
  });
});

describe('formatDate', () => {
  it('returns unparseable strings verbatim', () => {
    expect(formatDate('not-a-date')).toBe('not-a-date');
  });

  it('renders a dash for empty input', () => {
    expect(formatDate('')).toBe(EMPTY_DASH);
  });

  it('formats time-bearing strings via their date portion', () => {
    expect(() => formatDate('2024-01-15 10:30:00')).not.toThrow();
    expect(formatDate('2024-01-15 10:30:00')).toContain('2024');
  });
});

describe('yearOf', () => {
  it('reads the year without UTC-shift risk', () => {
    expect(yearOf('2024-01-01')).toBe(2024);
    expect(yearOf('2023-12-31')).toBe(2023);
  });
});

describe('formatDateRange', () => {
  it('labels a bounded range with both years', () => {
    const label = formatDateRange('2024-01-05', '2024-03-12');
    expect(label).toContain('2024');
    expect(label).toContain('–');
  });

  it('keeps layout stable with dash placeholders', () => {
    expect(formatDateRange(null, null)).toBe(`${EMPTY_DASH} – ${EMPTY_DASH}`);
    expect(formatDateRange('2024-01-05', null)).toContain(EMPTY_DASH);
  });
});

describe('plural', () => {
  it('singularizes exactly one', () => {
    expect(plural(1, 'account')).toBe('1 account');
    expect(plural(0, 'account')).toBe('0 accounts');
    expect(plural(3, 'account')).toBe('3 accounts');
  });
});

describe('formatRelativeTime', () => {
  const now = Date.UTC(2026, 0, 15, 12, 0, 0);

  it('collapses sub-minute differences to "just now"', () => {
    expect(formatRelativeTime(now / 1000 - 30, now)).toBe('just now');
    expect(formatRelativeTime(now / 1000, now)).toBe('just now');
  });

  it('picks the coarsest matching unit', () => {
    expect(formatRelativeTime(now / 1000 - 120, now)).toBe('2 minutes ago');
    expect(formatRelativeTime(now / 1000 - 3 * 60 * 60, now)).toBe('3 hours ago');
    expect(formatRelativeTime(now / 1000 - 2 * 24 * 60 * 60, now)).toBe('2 days ago');
  });

  it('handles future timestamps', () => {
    expect(formatRelativeTime(now / 1000 + 2 * 60 * 60, now)).toBe('in 2 hours');
  });
});
