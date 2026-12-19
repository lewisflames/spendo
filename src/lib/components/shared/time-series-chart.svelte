<script lang="ts" module>
  const ALL_RANGES = ['1M', '3M', '6M', '1Y', '5Y', 'All'] as const;
  export type ChartRange = (typeof ALL_RANGES)[number];

  const CHART_PADDING = { top: 0, right: 10, bottom: 20, left: 50 };
  const RANGE_MS: Record<Exclude<ChartRange, 'All'>, number> = {
    '1M': 30 * 24 * 60 * 60 * 1000,
    '3M': 90 * 24 * 60 * 60 * 1000,
    '6M': 180 * 24 * 60 * 60 * 1000,
    '1Y': 365 * 24 * 60 * 60 * 1000,
    '5Y': 5 * 365 * 24 * 60 * 60 * 1000
  };
</script>

<script lang="ts" generics="T">
  import * as Card from '$lib/components/ui/card';
  import * as Chart from '$lib/components/ui/chart';
  import ChartTooltipRow from '$lib/components/ui/chart/chart-tooltip-row.svelte';
  import { Skeleton } from '$lib/components/ui/skeleton';
  import { Area, AreaChart, BarChart, LinearGradient } from 'layerchart';
  import {
    formatCurrency,
    formatDate,
    formatInteger,
    formatNumber
  } from '$lib/utils/format.svelte';
  import { curveStepAfter } from 'd3-shape';
  import type { Snippet } from 'svelte';

  interface TimeSeriesSeries {
    key: string;
    label: string;
    color: string;
    /**
     * Area variant only: `line` draws the series without a fill, for values
     * read against another series (cost basis over market value) or whose
     * baseline isn't zero (a price), where a fill would exaggerate moves.
     */
    kind?: 'area' | 'line';
  }

  /** Derived row shown under the series rows in the tooltip (e.g. Gain/Loss). */
  type TimeSeriesTooltipTotal = {
    label: string;
    compute: (d: T) => number;
    color?: string;
  };

  let {
    title,
    description = '',
    loading,
    emptyMessage,
    data,
    getX,
    series,
    yField,
    currency,
    tooltipTotals,
    variant = 'area',
    stacked = false,
    showRangeFilter = true,
    ranges = ALL_RANGES,
    footer,
    action
  }: {
    title: string;
    description?: string;
    loading: boolean;
    emptyMessage: string;
    data: T[];
    getX: (d: T) => Date;
    series: TimeSeriesSeries[];
    yField?: string;
    currency: string;
    tooltipTotals?: TimeSeriesTooltipTotal[];
    variant?: 'area' | 'bar';
    /** Bar variant only: stack the series instead of grouping them. */
    stacked?: boolean;
    showRangeFilter?: boolean;
    /** Range buttons to offer; coarse (e.g. monthly) series drop the short ones. */
    ranges?: readonly ChartRange[];
    /** Rendered under the chart, e.g. a legend. */
    footer?: Snippet;
    /** Rendered at the end of the header, after the range buttons (e.g. a collapse toggle). */
    action?: Snippet;
  } = $props();

  const uid = $props.id();
  const gradientPrefix = `ts-area-${uid.replace(/[^a-zA-Z0-9_-]/g, '')}`;

  let dateRange = $state<ChartRange>('All');

  let rangeThreshold = $derived.by(() => {
    if (dateRange === 'All') return 0;
    return Date.now() - RANGE_MS[dateRange];
  });

  // Precompute each point's Date and timestamp once in O(N), sort oldest-first
  // by numeric timestamp (step curves and lines join points in data order), and
  // keep a WeakMap so LayerChart's `x` accessor is an O(1) lookup on hover.
  let parsedData = $derived.by(() => {
    const cache = new WeakMap<object, Date>();
    const items = data.map((raw) => {
      const date = getX(raw);
      if (raw !== null && typeof raw === 'object') cache.set(raw as object, date);
      return { raw, date, time: date.getTime() };
    });
    items.sort((a, b) => a.time - b.time);
    return { items, cache };
  });

  let filteredEntries = $derived(
    showRangeFilter && dateRange !== 'All'
      ? parsedData.items.filter((e) => e.time >= rangeThreshold)
      : parsedData.items
  );

  let filteredData = $derived(filteredEntries.map((e) => e.raw));

  function cachedGetX(d: T): Date {
    if (d !== null && typeof d === 'object') {
      const cached = parsedData.cache.get(d as object);
      if (cached) return cached;
    }
    return getX(d);
  }

  let visibleSeries = $derived.by(() => {
    const filtered = series.filter((s) =>
      filteredData.some((d) => {
        const v = (d as Record<string, unknown>)[s.key];
        return typeof v === 'number' && v !== 0;
      })
    );
    return filtered.length > 0 ? filtered : series;
  });

  let lineSeriesKeys = $derived(
    new Set(visibleSeries.filter((s) => s.kind === 'line').map((s) => s.key))
  );

  // A line chart has no fill to anchor it, so its extremes get some air
  // instead of running along the frame.
  let linesOnly = $derived(visibleSeries.every((s) => s.kind === 'line'));

  const chartConfig = $derived(
    Object.fromEntries(visibleSeries.map((s) => [s.key, { label: s.label, color: s.color }]))
  );

  let chartSeries = $derived(
    visibleSeries.map((s) => ({ key: s.key, label: s.label, color: s.color }))
  );

  // Locale-aware axis ticks: layerchart defaults to English month names, so
  // format explicitly with the app locale (cached formatters). d3 picks the
  // tick interval from the span and the width (days, weeks, months, years),
  // so each tick is labelled by what it falls on rather than one format for
  // the whole axis, which would repeat "Sept 2026" on weekly ticks: the 1st
  // of a month reads "Mon Year" (e.g. Jan 2024 / janv. 2024), any other day
  // "Day Mon". Sub-day ticks (two prices a day apart) stay unlabelled, since
  // their day already has a label. Y shows grouped integers while the
  // tooltip carries the full currency amount.
  function xTickFormatter(v: unknown): string {
    const d = v instanceof Date ? v : new Date(v as string | number);
    if (Number.isNaN(d.getTime())) return `${v ?? ''}`;
    // Against the day's own start, not hour 0: where DST skips midnight a
    // day starts at 01:00.
    if (d.getTime() !== new Date(d.getFullYear(), d.getMonth(), d.getDate()).getTime()) return '';
    return d.getDate() === 1
      ? formatDate(d, { month: 'short', year: 'numeric' })
      : formatDate(d, { day: 'numeric', month: 'short' });
  }
  // Bar charts label every band, so "Mon Year" on each one collides; show the
  // year only on the first bar and on each January.
  function xBarTickFormatter(v: unknown): string {
    const d = v instanceof Date ? v : new Date(v as string | number);
    if (Number.isNaN(d.getTime())) return `${v ?? ''}`;
    const first = filteredEntries.length > 0 ? filteredEntries[0].date : null;
    const isFirst =
      first !== null &&
      first.getFullYear() === d.getFullYear() &&
      first.getMonth() === d.getMonth();
    return d.getMonth() === 0 || isFirst
      ? formatDate(d, { month: 'short', year: 'numeric' })
      : formatDate(d, { month: 'short' });
  }
  function yTickFormatter(v: unknown): string {
    if (typeof v !== 'number' || !Number.isFinite(v)) return `${v ?? ''}`;
    // Keep axis labels honest for low-priced series (e.g. a price of 4.25):
    // only round to integers once the magnitude makes fractions noise.
    return Math.abs(v) >= 100 ? formatInteger(v) : formatNumber(v);
  }

  function formatTooltipLabel(v: unknown): string {
    return formatDate(v as string | Date);
  }

  function formatTooltipValue(v: unknown): string {
    return formatCurrency(v as number, currency);
  }

  const barChartProps = {
    // layerchart outlines bars in black; a card-coloured edge separates
    // stacked segments. Leave `rounded` to BarChart so grouped bars round
    // their outer edge and stacked bars round only the top segment per row.
    bars: { stroke: 'var(--color-card)', radius: 3 },
    xAxis: { format: xBarTickFormatter },
    yAxis: { format: yTickFormatter }
  };

  const areaChartProps = {
    // d3 snaps the tick count to a time interval and has nothing
    // between 3 months and a year, so ticks can land at half the
    // spacing: 140px keeps "Mon Year" labels (~52px) evenly apart.
    // Occlusion is the fallback for long month names; it measures
    // at `fontSize`, which must match the container's text-xs
    // (layerchart assumes 10px).
    xAxis: {
      format: xTickFormatter,
      tickSpacing: 140,
      tickOcclusion: { padding: 8 },
      tickLabelProps: { fontSize: 12 }
    },
    yAxis: { format: yTickFormatter }
  };

  let rangeOptions = $derived(ranges.map((value) => ({ value, label: value })));
</script>

{#snippet tooltipFooter({ data }: { data: unknown })}
  {#each tooltipTotals ?? [] as total (total.label)}
    <ChartTooltipRow
      label={total.label}
      value={formatCurrency(total.compute(data as T), currency)}
      color={total.color}
    />
  {/each}
{/snippet}

<Card.Root>
  <Card.Header>
    <div class="flex flex-col gap-3 @xl:flex-row @xl:items-start @xl:justify-between @xl:gap-4">
      <div class="flex min-w-0 flex-col gap-1">
        <Card.Title class="truncate">{title}</Card.Title>
        {#if description}
          <Card.Description>{description}</Card.Description>
        {/if}
      </div>
      <div class="flex items-start gap-2">
        {#if showRangeFilter}
          <div
            class="inline-flex flex-wrap items-center gap-0.5 rounded-lg border border-border/60 bg-muted p-0.5"
            role="group"
            aria-label="Chart date range"
          >
            {#each rangeOptions as opt (opt.value)}
              <button
                type="button"
                class="rounded-md px-2 py-1 text-xs font-medium transition-colors focus-visible:outline-2 focus-visible:outline-ring {dateRange ===
                opt.value
                  ? 'bg-card text-foreground shadow-xs'
                  : 'text-muted-foreground hover:text-foreground'}"
                aria-pressed={dateRange === opt.value}
                aria-label={opt.value === 'All' ? 'Show all dates' : `Show last ${opt.value}`}
                onclick={() => (dateRange = opt.value)}
              >
                {opt.label}
              </button>
            {/each}
          </div>
        {/if}
        {@render action?.()}
      </div>
    </div>
  </Card.Header>
  <Card.Content>
    {#if loading}
      <div class="flex items-center justify-center">
        <Skeleton class="h-72 w-full" />
      </div>
    {:else if filteredData.length === 0}
      <div
        class="flex min-h-72 items-center justify-center py-6 text-center text-sm text-muted-foreground"
      >
        {emptyMessage}
      </div>
    {:else}
      <Chart.Container
        config={chartConfig satisfies Chart.ChartConfig}
        class="aspect-auto h-72 w-full"
      >
        {#if variant === 'bar'}
          <BarChart
            data={filteredData}
            x={cachedGetX}
            y={yField}
            seriesLayout={stacked ? 'stack' : 'group'}
            yNice={false}
            axis
            series={chartSeries}
            padding={CHART_PADDING}
            bandPadding={0.4}
            groupPadding={0.15}
            props={barChartProps}
          >
            {#snippet tooltip()}
              <Chart.Tooltip
                labelFormatter={formatTooltipLabel}
                valueFormatter={formatTooltipValue}
                footer={tooltipTotals ? tooltipFooter : undefined}
              />
            {/snippet}
          </BarChart>
        {:else}
          <AreaChart
            data={filteredData}
            x={cachedGetX}
            y={yField}
            seriesLayout="overlap"
            yBaseline={null}
            yNice={false}
            yPadding={linesOnly ? [12, 12] : undefined}
            axis
            series={chartSeries}
            padding={CHART_PADDING}
            props={areaChartProps}
          >
            {#snippet marks({ context })}
              {#each context.series.visibleSeries as s, i (s.key)}
                {#if lineSeriesKeys.has(s.key)}
                  <!-- Later series draw on top, so a line reads over an earlier area. -->
                  <Area
                    seriesKey={s.key}
                    curve={curveStepAfter}
                    fillOpacity={0}
                    line={{ stroke: s.color, strokeWidth: 2 }}
                  />
                {:else}
                  <LinearGradient
                    id={`${gradientPrefix}-${i}-${s.key.replace(/[^a-zA-Z0-9_-]/g, '_')}`}
                    vertical
                  >
                    {#snippet stopsContent()}
                      <stop offset="0%" stop-color={s.color} stop-opacity={0.24} />
                      <stop offset="100%" stop-color={s.color} stop-opacity={0} />
                    {/snippet}
                    {#snippet children({ gradient })}
                      <Area
                        seriesKey={s.key}
                        curve={curveStepAfter}
                        fill={gradient}
                        line={{ stroke: s.color, strokeWidth: 2 }}
                      />
                    {/snippet}
                  </LinearGradient>
                {/if}
              {/each}
            {/snippet}
            {#snippet tooltip()}
              <Chart.Tooltip
                labelFormatter={formatTooltipLabel}
                valueFormatter={formatTooltipValue}
                footer={tooltipTotals ? tooltipFooter : undefined}
              />
            {/snippet}
          </AreaChart>
        {/if}
      </Chart.Container>
      {@render footer?.()}
    {/if}
  </Card.Content>
</Card.Root>
