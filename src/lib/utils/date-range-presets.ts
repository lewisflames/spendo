import { parseDate, type CalendarDate } from '@internationalized/date';
import { formatDate } from '$lib/utils/format.svelte';

/** An inclusive `YYYY-MM-DD` range; '' leaves that side open. */
export interface DateRangeValue {
  from: string;
  to: string;
}

export interface DateRangePreset {
  id: 'thisMonth' | 'lastMonth' | 'thisYear' | 'last12Months';
  label: string;
  /** The range for the local `today` (`YYYY-MM-DD`). */
  range: (today: string) => DateRangeValue;
}

function monthStart(d: CalendarDate): CalendarDate {
  return d.set({ day: 1 });
}

function monthEnd(d: CalendarDate): CalendarDate {
  return d.set({ day: 1 }).add({ months: 1 }).subtract({ days: 1 });
}

function span(start: CalendarDate, end: CalendarDate): DateRangeValue {
  return { from: start.toString(), to: end.toString() };
}

/**
 * Presets for list filters. Every range is whole months, so a preset stays
 * recognised all month. "Last 12 months" includes the current month: a list
 * filter that hid this month's transactions would look empty (the reports'
 * preset of the same name ends last month because their buckets are closed
 * months).
 */
export const DATE_RANGE_PRESETS: DateRangePreset[] = [
  {
    id: 'thisMonth',
    label: 'This month',
    range: (today) => {
      const d = parseDate(today);
      return span(monthStart(d), monthEnd(d));
    }
  },
  {
    id: 'lastMonth',
    label: 'Last month',
    range: (today) => {
      const d = monthStart(parseDate(today)).subtract({ months: 1 });
      return span(d, monthEnd(d));
    }
  },
  {
    id: 'thisYear',
    label: 'This year',
    range: (today) => {
      const d = parseDate(today);
      return span(d.set({ month: 1, day: 1 }), d.set({ month: 12, day: 31 }));
    }
  },
  {
    id: 'last12Months',
    label: 'Last 12 months',
    range: (today) => {
      const d = parseDate(today);
      return span(monthStart(d).subtract({ months: 11 }), monthEnd(d));
    }
  }
];

/** The preset whose range is exactly `from`–`to` today, if any. */
export function matchDateRangePreset(
  { from, to }: DateRangeValue,
  today: string
): DateRangePreset | null {
  if (!from || !to) return null;
  return (
    DATE_RANGE_PRESETS.find((p) => {
      const r = p.range(today);
      return r.from === from && r.to === to;
    }) ?? null
  );
}

const DAY_MONTH: Intl.DateTimeFormatOptions = { month: 'short', day: 'numeric' };
const DAY_MONTH_YEAR: Intl.DateTimeFormatOptions = { ...DAY_MONTH, year: 'numeric' };

/**
 * What the date filter's button says: "Any date", a preset's name, or the
 * dates ("Jan 5 – Mar 3, 2026", "From Jan 5, 2026", "Until Mar 3, 2026").
 */
export function dateRangeLabel(value: DateRangeValue, today: string): string {
  const { from, to } = value;
  if (!from && !to) return 'Any date';
  const preset = matchDateRangePreset(value, today);
  if (preset) return preset.label;
  if (!to) return `From ${formatDate(from, DAY_MONTH_YEAR)}`;
  if (!from) return `Until ${formatDate(to, DAY_MONTH_YEAR)}`;
  if (from === to) return formatDate(from, DAY_MONTH_YEAR);
  const sameYear = from.slice(0, 4) === to.slice(0, 4);
  return `${formatDate(from, sameYear ? DAY_MONTH : DAY_MONTH_YEAR)} – ${formatDate(to, DAY_MONTH_YEAR)}`;
}
