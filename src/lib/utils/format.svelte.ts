import { appSettings } from '$lib/stores/settings.svelte';
import { dbSession } from '$lib/stores/db.svelte';
import type { Decimal } from '$lib/utils/units';

/* eslint-disable svelte/prefer-svelte-reactivity -- Date instances are ephemeral, locale read at call time */

/**
 * Fast-path single-string-keyed Intl formatter caches eliminating
 * `JSON.stringify(opts)` on every table cell. Entries live for the session
 * (locale/currency sets are tiny).
 */
const currencyFormatCache = new Map<string, Intl.NumberFormat>();
const numberFormatDefaultCache = new Map<string, Intl.NumberFormat>();
const pct1FormatCache = new Map<string, Intl.NumberFormat>();
const sharesFormatCache = new Map<string, Intl.NumberFormat>();
const intFormatCache = new Map<string, Intl.NumberFormat>();
const bytes1FormatCache = new Map<string, Intl.NumberFormat>();
const defaultDateFormatCache = new Map<string, Intl.DateTimeFormat>();
const dateTimeFormatCache = new Map<string, Intl.DateTimeFormat>();
const relativeTimeFormatCache = new Map<string, Intl.RelativeTimeFormat>();

const DEFAULT_DATE_OPTS: Intl.DateTimeFormatOptions = {
  month: 'short',
  day: 'numeric',
  year: 'numeric'
};

function cachedDefaultNumberFormat(locale: string): Intl.NumberFormat {
  let fmt = numberFormatDefaultCache.get(locale);
  if (!fmt) {
    fmt = new Intl.NumberFormat(locale);
    numberFormatDefaultCache.set(locale, fmt);
  }
  return fmt;
}

function cachedPct1Format(locale: string): Intl.NumberFormat {
  let fmt = pct1FormatCache.get(locale);
  if (!fmt) {
    fmt = new Intl.NumberFormat(locale, {
      minimumFractionDigits: 1,
      maximumFractionDigits: 1
    });
    pct1FormatCache.set(locale, fmt);
  }
  return fmt;
}

function cachedSharesFormat(locale: string): Intl.NumberFormat {
  let fmt = sharesFormatCache.get(locale);
  if (!fmt) {
    fmt = new Intl.NumberFormat(locale, {
      minimumFractionDigits: 2,
      maximumFractionDigits: 2
    });
    sharesFormatCache.set(locale, fmt);
  }
  return fmt;
}

function cachedIntFormat(locale: string): Intl.NumberFormat {
  let fmt = intFormatCache.get(locale);
  if (!fmt) {
    fmt = new Intl.NumberFormat(locale, { maximumFractionDigits: 0 });
    intFormatCache.set(locale, fmt);
  }
  return fmt;
}

function cachedBytes1Format(locale: string): Intl.NumberFormat {
  let fmt = bytes1FormatCache.get(locale);
  if (!fmt) {
    fmt = new Intl.NumberFormat(locale, { maximumFractionDigits: 1 });
    bytes1FormatCache.set(locale, fmt);
  }
  return fmt;
}

function cachedCurrencyFormat(locale: string, currency: string): Intl.NumberFormat {
  const key = `${locale}|${currency}`;
  let fmt = currencyFormatCache.get(key);
  if (!fmt) {
    try {
      fmt = new Intl.NumberFormat(locale, { style: 'currency', currency });
    } catch {
      // A book without a usable ISO code (e.g. the "Unknown" fallback) makes
      // Intl throw; degrade to a plain 2-decimal number instead of crashing.
      fmt = cachedSharesFormat(locale);
    }
    currencyFormatCache.set(key, fmt);
  }
  return fmt;
}

function cachedDefaultDateFormat(locale: string): Intl.DateTimeFormat {
  let fmt = defaultDateFormatCache.get(locale);
  if (!fmt) {
    fmt = new Intl.DateTimeFormat(locale, DEFAULT_DATE_OPTS);
    defaultDateFormatCache.set(locale, fmt);
  }
  return fmt;
}

function cachedDateTimeFormat(
  locale: string,
  opts: Intl.DateTimeFormatOptions
): Intl.DateTimeFormat {
  const key = `${locale}|${JSON.stringify(opts)}`;
  let fmt = dateTimeFormatCache.get(key);
  if (!fmt) {
    fmt = new Intl.DateTimeFormat(locale, opts);
    dateTimeFormatCache.set(key, fmt);
  }
  return fmt;
}

function cachedRelativeTimeFormat(locale: string): Intl.RelativeTimeFormat {
  let fmt = relativeTimeFormatCache.get(locale);
  if (!fmt) {
    fmt = new Intl.RelativeTimeFormat(locale, { numeric: 'auto' });
    relativeTimeFormatCache.set(locale, fmt);
  }
  return fmt;
}

/**
 * Text colour for a result: net income, a gain or loss, a variance, over or
 * under budget. Balances, totals, income and spending stay neutral, so never
 * call this for them. Zero is neutral (it has no sign to show), and the
 * coloured text must carry its sign: format it with `withSign` or a
 * `formatSigned…` helper.
 */
export function resultColor(value: number, positiveGood = true): string {
  if (!(value > 0) && !(value < 0)) return '';
  return value > 0 === positiveGood ? 'text-success' : 'text-destructive';
}

/** Prefix a positive value's formatted text with '+' (negatives already carry '-'). */
export function withSign(text: string, n: number): string {
  return n > 0 && !text.startsWith('+') ? `+${text}` : text;
}

/** Snap sub-tenth percent dust (e.g. -0.04%) to clean zero so 0.0% never carries a sign or tint. */
export function clampPctZero(n: number): number {
  return Math.abs(n) < 0.05 ? 0 : n;
}

export function fmtPct(n: number | null | undefined): string {
  if (n === null || n === undefined) return EMPTY_DASH;
  const v = clampPctZero(n);
  // `changePct` is on a 0–100 scale, so render via number formatting (not
  // `style: 'percent'`) to keep one decimal with locale-aware separators
  // and percent placement (e.g. `12,3 %` in fr-FR).
  const formatted = cachedPct1Format(appSettings.value.locale).format(v);
  return withSign(`${formatted}%`, v);
}

/** Snap float dust (e.g. -0.004 from FX math) to a clean zero for display. */
export function clampZero(n: Decimal): number {
  return Math.abs(n) < 0.005 ? 0 : n;
}

/** '+' or '-' on every non-zero amount; float dust prints as a plain zero. */
export function formatSignedCurrency(n: Decimal, currency: string): string {
  const v = clampZero(n);
  return withSign(formatCurrency(v, currency), v);
}

/** Signed variant in the report currency (P&L variances, gain/loss). */
export function formatSignedSessionCurrency(n: Decimal): string {
  return formatSignedCurrency(n, sessionCurrency());
}

export function formatNumber(n: Decimal): string {
  return cachedDefaultNumberFormat(appSettings.value.locale).format(n);
}

/** Shares/quantities with exactly 2 fraction digits, locale-aware. */
export function formatShares(n: Decimal): string {
  return cachedSharesFormat(appSettings.value.locale).format(n);
}

/** Allocation-style percent (1 decimal, no sign prefix). */
export function formatAllocPct(n: number): string {
  const v = clampPctZero(n);
  const formatted = cachedPct1Format(appSettings.value.locale).format(v);
  return `${formatted}%`;
}

export function formatCurrency(n: Decimal, currency: string): string {
  return cachedCurrencyFormat(appSettings.value.locale, currency).format(n);
}

const currentSessionCurrency = $derived.by(() => {
  const currency = dbSession.value?.summary.currency;
  return currency && /^[A-Za-z]{3}$/.test(currency) ? currency : 'EUR';
});

/** The report currency of the imported book, or EUR before any import. */
export function sessionCurrency(): string {
  return currentSessionCurrency;
}

export function formatSessionCurrency(n: Decimal): string {
  return formatCurrency(n, sessionCurrency());
}

function parseDigits(s: string, start: number, len: number): number {
  let n = 0;
  for (let i = 0; i < len; i++) {
    const c = s.charCodeAt(start + i) - 48;
    if (c < 0 || c > 9) return -1;
    n = n * 10 + c;
  }
  return n;
}

/**
 * Parse date-only strings (`YYYY-MM-DD`) as local dates. The ES spec parses
 * them as UTC midnight, which renders as the previous day west of UTC.
 * Also accepts `YYYY-MM` (first of month, local) for trend charts. Values
 * that start with a date but carry a non-ISO time (`2024-01-15 10:30:00`)
 * are pinned to their date portion as local midnight so parsing never
 * depends on engine-lenient handling; full ISO-8601 `T` timestamps keep
 * their instant semantics.
 */
export function parseLocalDate(date: string | Date): Date {
  if (typeof date === 'string') {
    const len = date.length;
    if (
      len >= 10 &&
      date.charCodeAt(4) === 45 &&
      date.charCodeAt(7) === 45 &&
      (len === 10 || date.charCodeAt(10) !== 84)
    ) {
      const y = parseDigits(date, 0, 4);
      const m = parseDigits(date, 5, 2);
      const d = parseDigits(date, 8, 2);
      if (y >= 100 && m >= 1 && m <= 12 && d >= 1 && d <= 31) {
        return new Date(y, m - 1, d);
      }
      if (y >= 0 && m >= 0 && d >= 0) {
        return new Date(`${date.slice(0, 10)}T00:00:00`);
      }
    }
    if (len === 7 && date.charCodeAt(4) === 45) {
      const y = parseDigits(date, 0, 4);
      const m = parseDigits(date, 5, 2);
      if (y >= 100 && m >= 1 && m <= 12) {
        return new Date(y, m - 1, 1);
      }
      if (y >= 0 && m >= 0) {
        return new Date(`${date}-01T00:00:00`);
      }
    }
  }
  return new Date(date);
}

/** Display placeholder for missing values; keeps table layout stable. */
export const EMPTY_DASH = '—';

/** Calendar year of an ISO date string without UTC-shift risk. */
export function yearOf(isoDate: string): number {
  const year = Number.parseInt(isoDate.slice(0, 4), 10);
  if (Number.isInteger(year)) return year;
  return parseLocalDate(isoDate).getFullYear();
}

export function formatDate(date: string | Date, opts?: Intl.DateTimeFormatOptions): string {
  const d = parseLocalDate(date);
  if (Number.isNaN(d.getTime())) {
    // Importers can store unparseable source dates verbatim; show them
    // as-is rather than crashing or rendering "Invalid Date".
    return typeof date === 'string' && date !== '' ? date : EMPTY_DASH;
  }
  const locale = appSettings.value.locale;
  const fmt = opts ? cachedDateTimeFormat(locale, opts) : cachedDefaultDateFormat(locale);
  return fmt.format(d);
}

const RELATIVE_TIME_UNITS: readonly (readonly [Intl.RelativeTimeFormatUnit, number])[] = [
  ['year', 365 * 24 * 60 * 60 * 1000],
  ['month', 30 * 24 * 60 * 60 * 1000],
  ['day', 24 * 60 * 60 * 1000],
  ['hour', 60 * 60 * 1000],
  ['minute', 60 * 1000]
];

/**
 * Elapsed time since a unix-seconds instant, e.g. "2 days ago" (localized,
 * `numeric: 'auto'`). Sub-minute differences collapse to "just now".
 */
export function formatRelativeTime(epochSeconds: number, now = Date.now()): string {
  const diffMs = epochSeconds * 1000 - now;
  for (const [unit, unitMs] of RELATIVE_TIME_UNITS) {
    if (Math.abs(diffMs) >= unitMs) {
      return cachedRelativeTimeFormat(appSettings.value.locale).format(
        Math.round(diffMs / unitMs),
        unit
      );
    }
  }
  return 'just now';
}

/** Integer axis/tick label in the app locale (thousands separators, no decimals). */
export function formatInteger(n: number): string {
  return cachedIntFormat(appSettings.value.locale).format(n);
}

/**
 * Human-readable byte size in binary units, e.g. "512 B", "1.5 MB" (one
 * decimal from KB up). Attachment lists only — never used for money.
 */
export function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes < 0) return EMPTY_DASH;
  if (bytes < 1024) return `${formatInteger(bytes)} B`;
  const units = ['KB', 'MB', 'GB', 'TB'];
  let value = bytes;
  let unit = -1;
  do {
    value /= 1024;
    unit += 1;
  } while (value >= 1024 && unit < units.length - 1);
  const formatted = cachedBytes1Format(appSettings.value.locale).format(value);
  return `${formatted} ${units[unit]}`;
}

/** English pluralization for counts, e.g. `plural(3, 'account')` -> "3 accounts". */
export function plural(n: number, word: string): string {
  return `${formatNumber(n)} ${n === 1 ? word : `${word}s`}`;
}

/**
 * Label for a bounded date range, e.g. "Jan 5 – Mar 12, 2024". Em-dash
 * placeholders keep the layout stable when either bound is missing.
 */
export function formatDateRange(from?: string | null, to?: string | null): string {
  const start = from ? formatDate(from) : EMPTY_DASH;
  const end = to ? formatDate(to) : EMPTY_DASH;
  return `${start} – ${end}`;
}
