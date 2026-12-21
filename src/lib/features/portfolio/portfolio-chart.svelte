<script lang="ts" module>
  import { parseLocalDate } from '$lib/utils/format.svelte';
  import type { PortfolioValuePoint } from '$lib/tauri';

  const getX = (d: PortfolioValuePoint) => parseLocalDate(d.date);
  const SERIES = [
    { key: 'marketValue', label: 'Market value', color: 'var(--color-success)' },
    {
      key: 'costBasis',
      label: 'Cost basis',
      color: 'var(--color-muted-foreground)',
      kind: 'line' as const,
      dashed: true
    }
  ];
  const TOOLTIP_TOTALS = [
    {
      label: 'Gain / loss',
      compute: (d: PortfolioValuePoint) => d.marketValue - d.costBasis
    }
  ];
</script>

<script lang="ts">
  import TimeSeriesChart from '$lib/components/shared/time-series-chart.svelte';
  import { sessionCurrency } from '$lib/utils/format.svelte';

  let { data, loading }: { data: PortfolioValuePoint[]; loading: boolean } = $props();

  let currency = $derived(sessionCurrency());
</script>

<TimeSeriesChart
  title="Portfolio performance"
  description="What it’s worth versus what you paid, over time"
  {loading}
  emptyMessage="Not enough history to chart yet."
  {data}
  {getX}
  series={SERIES}
  {currency}
  tooltipTotals={TOOLTIP_TOTALS}
/>
