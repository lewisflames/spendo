<script lang="ts">
  import { MediaQuery } from 'svelte/reactivity';
  import { appSettings } from '$lib/stores/settings.svelte';
  import { cn, type WithElementRef } from '$lib/utils.js';
  import type { HTMLAttributes } from 'svelte/elements';
  import { chartColorVars } from './chart-style.svelte';
  import { setChartContext, type ChartConfig } from './chart-utils.js';

  const uid = $props.id();

  let {
    ref = $bindable(null),
    id = uid,
    class: className,
    style,
    children,
    config,
    ...restProps
  }: WithElementRef<HTMLAttributes<HTMLElement>> & {
    config: ChartConfig;
  } = $props();

  const chartId = $derived(`chart-${id || uid.replace(/:/g, '')}`);
  const prefersDark = new MediaQuery('(prefers-color-scheme: dark)');
  const activeTheme = $derived<'light' | 'dark'>(
    appSettings.value.theme === 'system'
      ? prefersDark.current
        ? 'dark'
        : 'light'
      : appSettings.value.theme
  );
  const inlineStyle = $derived.by(() => {
    const vars = chartColorVars(config, activeTheme);
    if (!vars) return style || undefined;
    return style ? `${vars}; ${style}` : vars;
  });

  setChartContext({
    get config() {
      return config;
    }
  });
</script>

<div
  bind:this={ref}
  data-chart={chartId}
  data-slot="chart"
  style={inlineStyle}
  class={cn(
    'flex aspect-video justify-center overflow-visible text-xs',
    // Overrides
    //
    // Stroke around dots/marks when hovering
    '[&_.lc-highlight-point]:stroke-card [&_.lc-highlight-point]:[stroke-width:1.5]',
    // override the default stroke color of lines
    '[&_.lc-line]:stroke-border/60',

    // Subtle dashed hairline horizontal gridlines
    '[&_.lc-grid-y-rule]:stroke-border [&_.lc-grid-y-rule]:[stroke-width:1] [&_.lc-grid-y-rule]:[stroke-dasharray:3_3]',
    '[&_.lc-grid-y-end-rule]:stroke-border [&_.lc-grid-y-end-rule]:[stroke-width:1] [&_.lc-grid-y-end-rule]:[stroke-dasharray:3_3]',

    // Subtle dashed vertical crosshair on hover
    '[&_.lc-highlight-line]:stroke-border [&_.lc-highlight-line]:[stroke-width:1] [&_.lc-highlight-line]:[stroke-dasharray:3_3]',

    // by default, when you hover a point on a stacked series chart, it will drop the opacity
    // of the other series, this overrides that
    '[&_.lc-area-path]:opacity-100 [&_.lc-highlight-line]:opacity-100 [&_.lc-highlight-point]:opacity-100 [&_.lc-spline-path]:opacity-100 [&_.lc-text]:text-xs [&_.lc-text-svg]:overflow-visible',

    // We don't want the little tick lines between the axis labels and the chart, so we remove
    // the stroke. The alternative is to manually disable `tickMarks` on the x/y axis of every
    // chart.
    '[&_.lc-axis-tick]:stroke-0',

    // We don't want to display the rule on the x/y axis, as there is already going to be
    // a grid line there and rule ends up overlapping the marks because it is rendered after
    // the marks
    '[&_.lc-rule-x-line:not(.lc-grid-x-rule)]:stroke-0 [&_.lc-rule-y-line:not(.lc-grid-y-rule)]:stroke-0',
    '[&_.lc-grid-x-radial-circle]:stroke-border [&_.lc-grid-x-radial-line]:stroke-border',
    '[&_.lc-grid-y-radial-circle]:stroke-border [&_.lc-grid-y-radial-line]:stroke-border',

    // Legend adjustments
    '[&_.lc-legend-swatch-button]:items-center [&_.lc-legend-swatch-button]:gap-1.5',
    '[&_.lc-legend-swatch-group]:items-center [&_.lc-legend-swatch-group]:gap-4',
    '[&_.lc-legend-swatch]:size-2.5 [&_.lc-legend-swatch]:rounded-[2px]',

    // Labels
    '[&_.lc-labels-text:not([fill])]:fill-foreground [&_text]:stroke-transparent',

    // Monospace tabular tick labels on the x/y axes (11px matches tickOcclusion fontSize)
    '[&_.lc-axis-tick-label]:fill-muted-foreground [&_.lc-axis-tick-label]:font-mono [&_.lc-axis-tick-label]:text-[11px] [&_.lc-axis-tick-label]:font-normal [&_.lc-axis-tick-label]:tabular-nums',
    '[&_.lc-tooltip-rects-g]:fill-transparent',
    '[&_.lc-layout-svg-g]:fill-transparent',
    '[&_.lc-root-container]:w-full',
    className
  )}
  {...restProps}
>
  {@render children?.()}
</div>
