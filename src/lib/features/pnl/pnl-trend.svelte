<script lang="ts" module>
  import { parseLocalDate } from '$lib/utils/format.svelte';

  /** A month in decimals, the scale the chart plots. */
  type ChartPoint = {
    month: string;
    income: number;
    taxes: number;
    /** All expenses, or only spending once taxes have their own bars. */
    expenses: number;
    takeHome: number;
    net: number;
  };

  const getX = (d: ChartPoint) => parseLocalDate(d.month);
  const INCOME = { key: 'income', label: 'Income', color: 'var(--color-success)' };
  const EXPENSES = { key: 'expenses', label: 'Expenses', color: 'var(--color-destructive)' };
  const SERIES = [INCOME, EXPENSES];
  // Blue sits between the green and the red, which look alike without red-green
  // vision; keep this order.
  const SPLIT_SERIES = [
    INCOME,
    { key: 'taxes', label: 'Taxes', color: 'var(--series-1)' },
    { ...EXPENSES, label: 'Spending' }
  ];
  const NET = { label: 'Net', compute: (d: ChartPoint) => d.net };
  const TOOLTIP_TOTALS = [NET];
  const SPLIT_TOOLTIP_TOTALS = [
    { label: 'Take-home', compute: (d: ChartPoint) => d.takeHome },
    NET
  ];
</script>

<script lang="ts">
  import TimeSeriesChart from '$lib/components/shared/time-series-chart.svelte';
  import { sessionCurrency } from '$lib/utils/format.svelte';
  import type { PnlTrendPoint } from '$lib/tauri';
  import { fromUnits, subUnits } from '$lib/utils/units';

  let {
    data,
    loading,
    splitTaxes = false,
    description = 'Month by month, for the period you picked'
  }: {
    data: PnlTrendPoint[];
    loading: boolean;
    /** Draws taxes apart from spending (a book with tax accounts). */
    splitTaxes?: boolean;
    description?: string;
  } = $props();

  let currency = $derived(sessionCurrency());
  let points = $derived<ChartPoint[]>(
    data.map((d) => ({
      month: d.month,
      income: fromUnits(d.income),
      taxes: fromUnits(d.taxes),
      expenses: fromUnits(splitTaxes ? subUnits(d.expenses, d.taxes) : d.expenses),
      takeHome: fromUnits(subUnits(d.income, d.taxes)),
      net: fromUnits(subUnits(d.income, d.expenses))
    }))
  );
</script>

{#snippet legend()}
  <ul
    class="mt-3 flex flex-wrap gap-x-4 gap-y-1.5 border-t border-border-subtle pt-3 text-xs text-muted-foreground"
  >
    {#each SPLIT_SERIES as s (s.key)}
      <li class="flex items-center gap-1.5">
        <span
          aria-hidden="true"
          class="size-2.5 shrink-0 rounded-[3px]"
          style:background-color={s.color}
        ></span>
        {s.label}
      </li>
    {/each}
  </ul>
{/snippet}

<TimeSeriesChart
  title={splitTaxes ? 'Income, taxes and spending' : 'Income vs expenses'}
  {description}
  {loading}
  emptyMessage="Quiet stretch. Nothing earned or spent here."
  data={points}
  {getX}
  series={splitTaxes ? SPLIT_SERIES : SERIES}
  {currency}
  tooltipTotals={splitTaxes ? SPLIT_TOOLTIP_TOTALS : TOOLTIP_TOTALS}
  variant="bar"
  showRangeFilter={false}
  footer={splitTaxes ? legend : undefined}
/>
