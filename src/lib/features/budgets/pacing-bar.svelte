<script lang="ts">
  import { tooltip as attachTooltip } from '$lib/attachments/tooltip';
  import { Progress } from '$lib/components/ui/progress';
  import { formatAllocPct } from '$lib/utils/format.svelte';
  import { cn } from '$lib/utils';
  import { negUnits, type Units } from '$lib/utils/units';

  let {
    pacingPercentage,
    actualAmount,
    expectedYtd,
    delta,
    fmt,
    size = 'sm',
    tooltip = true
  }: {
    pacingPercentage: number;
    actualAmount: Units;
    expectedYtd: Units;
    delta: Units;
    fmt: (amount: Units) => string;
    size?: 'sm' | 'md';
    tooltip?: boolean;
  } = $props();

  let barClass = $derived(size === 'md' ? 'h-2 flex-1' : 'h-1.5 w-20');
  let pctClass = $derived(
    size === 'md' ? 'font-mono text-sm tabular-nums' : 'font-mono text-xs tabular-nums'
  );
  let hint = $derived(
    tooltip
      ? `${fmt(actualAmount)} spent of ${fmt(expectedYtd)} expected (${
          delta >= 0 ? `${fmt(delta)} under` : `${fmt(negUnits(delta))} over`
        })`
      : undefined
  );
  // Ahead of pace is a warning (`paceColor`), never the red of over budget.
</script>

<span class="flex items-center gap-2" {@attach attachTooltip(hint)}>
  <Progress
    aria-label="Budget pacing"
    value={Math.min(100, Math.max(0, pacingPercentage))}
    max={100}
    class={cn(
      barClass,
      pacingPercentage > 100 && 'bg-warning/20 **:data-[slot=progress-indicator]:bg-warning'
    )}
  />
  <span
    class={cn(
      pctClass,
      pacingPercentage > 100 ? 'font-medium text-warning-text' : 'text-muted-foreground'
    )}>{formatAllocPct(Math.max(0, pacingPercentage))}</span
  >
</span>
