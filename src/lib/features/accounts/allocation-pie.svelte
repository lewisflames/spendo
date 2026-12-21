<script lang="ts">
  import { tooltip as attachTooltip } from '$lib/attachments/tooltip';
  import * as Card from '$lib/components/ui/card';
  import * as Chart from '$lib/components/ui/chart';
  import { Skeleton } from '$lib/components/ui/skeleton';
  import { cn } from '$lib/utils';
  import { formatAllocPct, formatCurrency } from '$lib/utils/format.svelte';
  import { PieChart } from 'layerchart/svg';
  import ChartTooltipRow from '$lib/components/ui/chart/chart-tooltip-row.svelte';

  export interface AllocationDatum {
    key: string;
    label: string;
    /** Optional compact label for the legend (e.g. ticker mnemonic); tooltips keep `label`. */
    shortLabel?: string;
    value: number;
    color: string;
    /** Share of the total as `0-100`, for the tooltip. Null hides the pct. */
    sharePct?: number | null;
  }

  let {
    data,
    title = 'Allocation',
    description,
    currency,
    centerLabel,
    centerValue,
    loading = false,
    emptyMessage = 'Nothing here yet.',
    onSelect
  }: {
    data: AllocationDatum[];
    title?: string;
    description?: string;
    /** When set, the tooltip shows each slice’s amount as well as its share. */
    currency?: string;
    centerLabel?: string | null;
    centerValue?: string | null;
    loading?: boolean;
    emptyMessage?: string;
    /** Called with the datum key when a pie arc is clicked (e.g. drill-down). */
    onSelect?: (key: string) => void;
  } = $props();

  let chartConfig: Chart.ChartConfig = $derived.by(() => {
    const cfg: Chart.ChartConfig = {};
    for (const d of data) {
      cfg[d.key] = { label: d.label };
    }
    return cfg;
  });

  const LEGEND_LIMIT = 6;
  let legendItems = $derived(data.slice(0, LEGEND_LIMIT));
  let legendExtra = $derived(Math.max(0, data.length - LEGEND_LIMIT));
  let dataByKey = $derived(new Map(data.map((d) => [d.key, d])));
</script>

<Card.Root class="flex h-full flex-col justify-between">
  <Card.Header>
    <Card.Title class="text-sm font-semibold tracking-tight">{title}</Card.Title>
    {#if description}
      <Card.Description class="text-xs">{description}</Card.Description>
    {/if}
  </Card.Header>
  <Card.Content class="flex flex-1 flex-col justify-between gap-3">
    {#if loading}
      <div class="flex h-52 items-center justify-center">
        <Skeleton class="size-44 rounded-full" />
      </div>
      <ul
        aria-hidden="true"
        class="grid grid-cols-2 gap-x-3 gap-y-1 border-t border-border-subtle pt-2.5"
      >
        {#each [0, 1, 2, 3, 4, 5] as i (i)}
          <li class="flex items-center justify-between gap-1.5">
            <Skeleton class="h-4 w-20" />
            <Skeleton class="h-4 w-9" />
          </li>
        {/each}
      </ul>
    {:else if data.length === 0}
      <div
        class="flex min-h-56 items-center justify-center py-6 text-center text-sm text-muted-foreground"
      >
        {emptyMessage}
      </div>
    {:else}
      <div class="relative">
        <Chart.Container config={chartConfig} class="aspect-auto h-52 w-full">
          <PieChart
            {data}
            key="key"
            label="label"
            value="value"
            innerRadius={0.68}
            cornerRadius={3}
            padAngle={0.025}
            c="color"
            onArcClick={onSelect ? (_, detail) => onSelect?.(String(detail.data.key)) : undefined}
          >
            {#snippet tooltip()}
              <Chart.Tooltip hideLabel>
                {#snippet formatter({ item })}
                  {@const datum = dataByKey.get(String(item.key))}
                  <ChartTooltipRow
                    color={item.color as string}
                    label={datum?.label ?? String(item.label ?? item.key)}
                    value={[
                      currency && datum ? formatCurrency(datum.value, currency) : null,
                      datum?.sharePct != null ? formatAllocPct(datum.sharePct) : null
                    ]
                      .filter(Boolean)
                      .join(' · ') || undefined}
                  />
                {/snippet}
              </Chart.Tooltip>
            {/snippet}
          </PieChart>
        </Chart.Container>
        {#if centerLabel || centerValue}
          <div class="pointer-events-none absolute inset-0 flex items-center justify-center">
            <div class="text-center">
              {#if centerLabel}
                <div class="text-[11px] text-muted-foreground">{centerLabel}</div>
              {/if}
              {#if centerValue}
                <div class="font-mono text-base font-semibold tracking-tight tabular-nums">
                  {centerValue}
                </div>
              {/if}
            </div>
          </div>
        {/if}
      </div>
      {#if legendItems.length > 0}
        <ul
          class="grid grid-cols-2 gap-x-3 gap-y-1 border-t border-border-subtle pt-2.5 text-xs text-muted-foreground"
        >
          {#each legendItems as item (item.key)}
            {@const legendText = item.shortLabel ?? item.label}
            {@const hasDistinctFullLabel = !!item.shortLabel && item.shortLabel !== item.label}
            <li class="flex min-w-0 items-center justify-between gap-1.5">
              <span class="flex min-w-0 items-center gap-1.5">
                <span
                  aria-hidden="true"
                  class="size-2 shrink-0 rounded-full"
                  style:background-color={item.color}
                ></span>
                <span
                  class={cn('truncate', item.shortLabel && 'font-mono text-[11px]')}
                  {@attach attachTooltip(
                    item.label,
                    hasDistinctFullLabel ? undefined : { truncated: true }
                  )}>{legendText}</span
                >
              </span>
              {#if item.sharePct != null}
                <span class="shrink-0 font-mono text-[11px] tabular-nums">
                  {formatAllocPct(item.sharePct)}
                </span>
              {/if}
            </li>
          {/each}
          {#if legendExtra > 0}
            <li class="col-span-2 text-[11px] text-muted-foreground">+{legendExtra} more</li>
          {/if}
        </ul>
      {/if}
    {/if}
  </Card.Content>
</Card.Root>
