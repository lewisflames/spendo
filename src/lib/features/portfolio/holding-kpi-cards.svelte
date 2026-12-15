<script lang="ts">
  import { TrendingUp, TrendingDown, HandCoins, Coins } from '@lucide/svelte';
  import KpiCard from '$lib/components/shared/kpi-card.svelte';
  import { formatSessionCurrency as fmt } from '$lib/utils/format.svelte';
  import type { PortfolioHolding } from '$lib/tauri';

  let { holding: h }: { holding: PortfolioHolding } = $props();
</script>

<!-- KPI summary cards -->
<div class="grid grid-cols-1 gap-6 @xl:grid-cols-2 @4xl:grid-cols-4">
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
