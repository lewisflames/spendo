<script lang="ts">
  import * as Tooltip from '$lib/components/ui/tooltip';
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
  let pctClass = $derived(size === 'md' ? 'text-sm tabular-nums' : 'text-xs tabular-nums');
  // Ahead of pace is a warning (`paceColor`), never the red of over budget.
</script>

{#if tooltip}
  <Tooltip.Root>
    <Tooltip.Trigger>
      {#snippet child({ props })}
        <span {...props} class="flex items-center gap-2">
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
      {/snippet}
    </Tooltip.Trigger>
    <Tooltip.Content>
      <p>
        {fmt(actualAmount)} spent of {fmt(expectedYtd)} expected
        {#if delta >= 0}
          ({fmt(delta)} under)
        {:else}
          ({fmt(negUnits(delta))} over)
        {/if}
      </p>
    </Tooltip.Content>
  </Tooltip.Root>
{:else}
  <span class="flex items-center gap-2">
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
{/if}
