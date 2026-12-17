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
