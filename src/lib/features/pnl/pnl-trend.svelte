<script lang="ts" module>
  import { parseLocalDate } from '$lib/utils/format.svelte';

  /** A month in decimals, the scale the chart plots. */
  type ChartPoint = { month: string; income: number; expenses: number; net: number };

  const getX = (d: ChartPoint) => parseLocalDate(d.month);
  const SERIES = [
    { key: 'income', label: 'Income', color: 'var(--color-success)' },
    { key: 'expenses', label: 'Expenses', color: 'var(--color-destructive)' }
  ];
  const TOOLTIP_TOTALS = [{ label: 'Net', compute: (d: ChartPoint) => d.net }];
</script>

<script lang="ts">
  import TimeSeriesChart from '$lib/components/shared/time-series-chart.svelte';
  import { sessionCurrency } from '$lib/utils/format.svelte';
  import type { PnlTrendPoint } from '$lib/tauri';
  import { fromUnits, subUnits } from '$lib/utils/units';

  let {
    data,
    loading,
    description = 'Month by month, for the period you picked'
  }: { data: PnlTrendPoint[]; loading: boolean; description?: string } = $props();

  let currency = $derived(sessionCurrency());
  let points = $derived<ChartPoint[]>(
    data.map((d) => ({
      month: d.month,
      income: fromUnits(d.income),
      expenses: fromUnits(d.expenses),
      net: fromUnits(subUnits(d.income, d.expenses))
    }))
  );
</script>

<TimeSeriesChart
  title="Income vs expenses"
  {description}
  {loading}
  emptyMessage="Quiet stretch. Nothing earned or spent here."
  data={points}
  {getX}
  series={SERIES}
  {currency}
  tooltipTotals={TOOLTIP_TOTALS}
  variant="bar"
  showRangeFilter={false}
/>
