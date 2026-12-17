/** A KPI's move against the previous period, as the Spending report's Change card shows it. */
export interface KpiChange {
  /** Current minus previous. */
  difference: number;
  /** `difference` as a percentage of the previous value; `null` when that was zero. */
  pct: number | null;
  /** What it compares with, e.g. "vs previous". */
  label: string;
}

/** The change from `previous` to `current` (decimals, so convert `Units` first). */
export function kpiChange(current: number, previous: number, label: string): KpiChange {
  const difference = current - previous;
  const pct = previous === 0 ? null : (difference / Math.abs(previous)) * 100;
  return { difference, pct, label };
}

/**
 * The same days of last month as the month to date ending `today`
 * (`YYYY-MM-DD`): its 1st through the same day, clamped to the month's last
 * day (March 31 compares with February 1–28).
 */
export function previousMonthToDate(today: string): { from: string; to: string } {
  const [y, m, d] = today.slice(0, 10).split('-').map(Number);
  const year = m === 1 ? y - 1 : y;
  const month = m === 1 ? 12 : m - 1;
  const last = new Date(year, month, 0).getDate();
  const prefix = `${year}-${String(month).padStart(2, '0')}`;
  return { from: `${prefix}-01`, to: `${prefix}-${String(Math.min(d, last)).padStart(2, '0')}` };
}
