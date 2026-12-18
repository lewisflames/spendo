import { untrack } from 'svelte';
import type { DateRange } from 'bits-ui';
import { page } from '$app/state';
import { dbSession } from '$lib/stores/db.svelte';
import {
  bookSettings,
  bookSettingsLoaded,
  loadBookSettings
} from '$lib/stores/book-settings.svelte';
import { getPnlPeriodRange, isIsoDate, last12MonthsRange } from '$lib/utils/date-utils.svelte';

function hasValidUrlDate(sp: URLSearchParams): boolean {
  const from = sp.get('from');
  const to = sp.get('to');
  return Boolean((from && isIsoDate(from)) || (to && isIsoDate(to)));
}

/**
 * Applies the book's default report period (FY-aware) once on first load
 * when the URL carries no explicit valid dates. Explicit `?from`/`?to` always
 * win; later user picks never get clobbered. Call after `useReportDateRange`.
 */
export function useBookDefaultPeriod(range: {
  get value(): DateRange;
  set value(v: DateRange);
  get dateFrom(): string;
  get dateTo(): string;
}): void {
  let applied = false;
  $effect(() => {
    if (!dbSession.value || applied) return;
    // Already settled from explicit URL dates or preloaded book settings.
    if (
      untrack(() => hasValidUrlDate(page.url.searchParams)) ||
      untrack(() => Boolean(range.dateFrom && range.dateTo))
    ) {
      applied = true;
      return;
    }
    // Preloaded settings already finished before this effect ran: apply
    // synchronously in the same flush so report queries fire once.
    if (untrack(() => bookSettingsLoaded.value)) {
      applied = true;
      const settings = untrack(() => bookSettings.value);
      const { start, end } = getPnlPeriodRange(
        settings.defaultPnlPeriod,
        settings.fiscalYearStartMonth
      );
      range.value = { start, end };
      return;
    }
    // Snapshot the initial range: if the user picks a period while settings
    // load, the snapshot differs and the default is skipped (the URL guard
    // alone loses the race because goto() updates the URL asynchronously).
    const rangeAtStart = untrack(() => `${range.dateFrom}|${range.dateTo}`);
    let cancelled = false;
    loadBookSettings()
      .then((settings) => {
        if (cancelled || applied) return;
        applied = true;
        if (
          hasValidUrlDate(page.url.searchParams) ||
          `${range.dateFrom}|${range.dateTo}` !== rangeAtStart
        ) {
          return;
        }
        const { start, end } = getPnlPeriodRange(
          settings.defaultPnlPeriod,
          settings.fiscalYearStartMonth
        );
        range.value = { start, end };
      })
      .catch(() => {
        if (cancelled || applied) return;
        applied = true;
        if (
          !hasValidUrlDate(page.url.searchParams) &&
          `${range.dateFrom}|${range.dateTo}` === rangeAtStart &&
          (!range.dateFrom || !range.dateTo)
        ) {
          range.value = last12MonthsRange();
        }
      });
    return () => {
      cancelled = true;
    };
  });
}
