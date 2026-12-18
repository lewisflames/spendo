import { CalendarDate } from '@internationalized/date';
import type { DateRange } from 'bits-ui';
import { page } from '$app/state';
import { bookSettings, bookSettingsLoaded } from '$lib/stores/book-settings.svelte';
import {
  calendarDateToStr,
  getPnlPeriodRange,
  isIsoDate,
  last12MonthsRange
} from '$lib/utils/date-utils.svelte';
import { useUrlParams } from './use-url-params.svelte';

function parseCalendarDate(value: string | null): CalendarDate | null {
  if (!value || !isIsoDate(value)) return null;
  const [y, m, d] = value.split('-').map(Number);
  return new CalendarDate(y, m, d);
}

function applyCalendarParam(
  getRange: () => DateRange,
  setRange: (range: DateRange) => void,
  value: string | null,
  side: 'start' | 'end'
) {
  const date = parseCalendarDate(value);
  if (!date) return;
  const current = getRange();
  setRange({
    start: side === 'start' ? date : (current?.start ?? date),
    end: side === 'end' ? date : (current?.end ?? date)
  });
}

function initialRange(): DateRange {
  const sp = page.url.searchParams;
  const urlStart = parseCalendarDate(sp.get('from'));
  const urlEnd = parseCalendarDate(sp.get('to'));
  if (urlStart || urlEnd) {
    const fallback = last12MonthsRange();
    return {
      start: urlStart ?? fallback.start,
      end: urlEnd ?? fallback.end
    };
  }
  if (bookSettingsLoaded.value) {
    return getPnlPeriodRange(
      bookSettings.value.defaultPnlPeriod,
      bookSettings.value.fiscalYearStartMonth
    );
  }
  // Leave unset until `useBookDefaultPeriod` applies the book's default period
  // so `useUrlParams` doesn't write `last_12_months` into the URL and report
  // queries don't double-fetch on cold start.
  return { start: undefined, end: undefined };
}

/**
 * Shared period state for the P&L and spending reports: calendar range bound
 * to `DateRangePicker`, `YYYY-MM-DD` derivations, inverted-range guard, and
 * `?from&?to` URL sync. Must be called at component top level before
 * `useAsyncData` so the first fetch already uses URL-restored dates.
 */
export function useReportDateRange(): {
  get value(): DateRange;
  set value(v: DateRange);
  get dateFrom(): string;
  get dateTo(): string;
  get rangeValid(): boolean;
} {
  let calendarRange = $state<DateRange>(initialRange());

  const dateFrom = $derived(
    calendarRange?.start ? calendarDateToStr(calendarRange.start as CalendarDate) : ''
  );
  const dateTo = $derived(
    calendarRange?.end ? calendarDateToStr(calendarRange.end as CalendarDate) : ''
  );
  // YYYY-MM-DD strings compare lexicographically; an inverted range would
  // silently yield zeros from the backend, so callers block the fetch.
  const rangeValid = $derived(!dateFrom || !dateTo || dateFrom <= dateTo);

  const getRange = () => calendarRange;
  const setRange = (range: DateRange) => {
    calendarRange = range;
  };

  useUrlParams([
    {
      key: 'from',
      get: () => dateFrom || null,
      apply: (v) => applyCalendarParam(getRange, setRange, v, 'start'),
      replace: true
    },
    {
      key: 'to',
      get: () => dateTo || null,
      apply: (v) => applyCalendarParam(getRange, setRange, v, 'end'),
      replace: true
    }
  ]);

  return {
    get value() {
      return calendarRange;
    },
    set value(v: DateRange) {
      calendarRange = v;
    },
    get dateFrom() {
      return dateFrom;
    },
    get dateTo() {
      return dateTo;
    },
    get rangeValid() {
      return rangeValid;
    }
  };
}
