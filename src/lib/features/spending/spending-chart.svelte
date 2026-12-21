<script lang="ts" module>
  import { parseLocalDate } from '$lib/utils/format.svelte';
  import type { SpendingChartRow } from './spending-utils';

  const getX = (d: SpendingChartRow) => parseLocalDate(d.month);
</script>

<script lang="ts">
  import TimeSeriesChart from '$lib/components/shared/time-series-chart.svelte';
  import { Skeleton } from '$lib/components/ui/skeleton';
  import { sessionCurrency } from '$lib/utils/format.svelte';
  import type { SpendingReport } from '$lib/tauri';
  import { buildSpendingRows, type SpendingSeries } from './spending-utils';

  let {
    report,
    series,
    loading
  }: { report: SpendingReport | null; series: SpendingSeries[]; loading: boolean } = $props();

  let currency = $derived(sessionCurrency());
  let rows = $derived(report && series.length > 0 ? buildSpendingRows(report, series) : []);
  let chartSeries = $derived(series.map((s) => ({ key: s.key, label: s.label, color: s.color })));
  let tooltipTotals = $derived([
    {
      label: 'Total',
      compute: (d: SpendingChartRow) => series.reduce((sum, s) => sum + (Number(d[s.key]) || 0), 0)
    }
  ]);
</script>

{#snippet legend()}
  {#if loading}
    <ul
      aria-hidden="true"
      class="mt-3 flex flex-wrap gap-x-4 gap-y-1.5 border-t border-border-subtle pt-3"
    >
      {#each [0, 1, 2, 3, 4] as i (i)}
        <li class="flex items-center gap-1.5">
          <Skeleton class="size-2.5 rounded-[3px]" />
          <Skeleton class="h-4 w-20" />
        </li>
      {/each}
    </ul>
  {:else if series.length > 1}
    <ul
      class="mt-3 flex flex-wrap gap-x-4 gap-y-1.5 border-t border-border-subtle pt-3 text-xs text-muted-foreground"
    >
      {#each series as s (s.key)}
        <li class="flex min-w-0 items-center gap-1.5">
          <span
            aria-hidden="true"
            class="size-2.5 shrink-0 rounded-[3px]"
            style:background-color={s.color}
          ></span>
          <span class="truncate">{s.label}</span>
        </li>
      {/each}
    </ul>
  {/if}
{/snippet}

<TimeSeriesChart
  title="Spending by month"
  description="Each bar split by category"
  {loading}
  emptyMessage="Nothing spent in this period. Your wallet says thanks."
  data={rows}
  {getX}
  series={chartSeries}
  {currency}
  {tooltipTotals}
  variant="bar"
  stacked
  showRangeFilter={false}
  footer={legend}
/>
