<script lang="ts">
  import { KPI_GRID } from '$lib/components/shared/kpi-grid';
  import TrendingUp from '@lucide/svelte/icons/trending-up';
  import TrendingDown from '@lucide/svelte/icons/trending-down';
  import HandCoins from '@lucide/svelte/icons/hand-coins';
  import Coins from '@lucide/svelte/icons/coins';
  import KpiCard from '$lib/components/shared/kpi-card.svelte';
  import { formatSessionCurrency as fmt } from '$lib/utils/format.svelte';
  import type { PortfolioHolding } from '$lib/tauri';

  let { holding: h }: { holding: PortfolioHolding } = $props();
</script>

<!-- KPI summary cards -->
<div class={KPI_GRID[4]}>
  <KpiCard title="Market value">
    {#snippet icon()}
      <TrendingUp aria-hidden="true" class="size-4 text-muted-foreground" />
    {/snippet}
    {#snippet value()}
      {fmt(h.marketValue)}
    {/snippet}
  </KpiCard>
  <KpiCard title="Unrealized gain" tone="result" result={h.unrealizedGain}>
    {#snippet icon()}
      {#if h.unrealizedGain !== null && h.unrealizedGain < 0}
        <TrendingDown aria-hidden="true" class="size-4 text-destructive" />
      {:else}
        <TrendingUp
          aria-hidden="true"
          class="size-4 {h.unrealizedGain === null ? 'text-muted-foreground' : 'text-success'}"
        />
      {/if}
    {/snippet}
  </KpiCard>
  <KpiCard title="All-time realized gain" tone="result" result={h.realizedGain}>
    {#snippet icon()}
      <HandCoins aria-hidden="true" class="size-4 text-muted-foreground" />
    {/snippet}
  </KpiCard>
  <KpiCard title="All-time dividends">
    {#snippet icon()}
      <Coins aria-hidden="true" class="size-4 text-muted-foreground" />
    {/snippet}
    {#snippet value()}
      {fmt(h.dividends)}
    {/snippet}
  </KpiCard>
</div>
