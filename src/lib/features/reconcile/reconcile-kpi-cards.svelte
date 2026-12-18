<script lang="ts">
  import { KPI_GRID } from '$lib/components/shared/kpi-grid';
  import { tooltip } from '$lib/attachments/tooltip';
  import CircleCheck from '@lucide/svelte/icons/circle-check';
  import Scale from '@lucide/svelte/icons/scale';
  import Target from '@lucide/svelte/icons/target';
  import Wallet from '@lucide/svelte/icons/wallet';
  import KpiCard from '$lib/components/shared/kpi-card.svelte';
  import { EMPTY_DASH, formatCurrency, withSign } from '$lib/utils/format.svelte';
  import { fromUnits, type Units } from '$lib/utils/units';

  let {
    currency,
    startingBalance,
    cleared,
    target,
    difference,
    balanced,
    onFindDifference
  }: {
    currency: string;
    startingBalance: Units;
    cleared: Units;
    target: Units;
    /** `null` while the ending balance is empty or invalid. */
    difference: Units | null;
    balanced: boolean;
    onFindDifference: () => void;
  } = $props();

  const fmt = (units: Units) => formatCurrency(fromUnits(units), currency);
  // The difference is coloured (settled or not), so it carries its sign.
  const fmtDifference = (units: Units) => withSign(fmt(units), fromUnits(units));
</script>

<div class={KPI_GRID[4]}>
  <KpiCard title="Starting (reconciled)" value={fmt(startingBalance)}>
    {#snippet icon()}
      <Wallet aria-hidden="true" class="size-4 text-muted-foreground" />
    {/snippet}
  </KpiCard>
  <KpiCard title="Cleared" value={fmt(cleared)}>
    {#snippet icon()}
      <CircleCheck aria-hidden="true" class="size-4 text-muted-foreground" />
    {/snippet}
  </KpiCard>
  <KpiCard title="Target" value={fmt(target)}>
    {#snippet icon()}
      <Target aria-hidden="true" class="size-4 text-muted-foreground" />
    {/snippet}
  </KpiCard>
  <!-- No colour without a usable ending balance. Any non-zero difference is a
       mismatch, so it reads as a warning whatever its sign. -->
  <KpiCard title="Difference" tone="status" settled={difference === null ? null : balanced}>
    {#snippet icon()}
      <Scale aria-hidden="true" class="size-4 text-muted-foreground" />
    {/snippet}
    {#snippet value()}
      <span aria-live="polite">
        {#if difference === null}
          {EMPTY_DASH}
        {:else if !balanced}
          <button
            type="button"
            class="rounded-sm underline decoration-dotted underline-offset-4 hover:text-foreground focus-visible:outline-2 focus-visible:outline-ring"
            {@attach tooltip('Show the candidates matching this amount')}
            onclick={onFindDifference}
          >
            {fmtDifference(difference)}
          </button>
        {:else}
          {fmtDifference(difference)}
        {/if}
      </span>
    {/snippet}
  </KpiCard>
</div>
