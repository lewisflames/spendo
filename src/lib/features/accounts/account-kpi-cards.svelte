<script lang="ts">
  import { KPI_GRID, KPI_GRID_SHORT_4 } from '$lib/components/shared/kpi-grid';
  import { resolve } from '$app/paths';
  import ArrowDownLeft from '@lucide/svelte/icons/arrow-down-left';
  import ArrowUpRight from '@lucide/svelte/icons/arrow-up-right';
  import CircleCheck from '@lucide/svelte/icons/circle-check';
  import Wallet from '@lucide/svelte/icons/wallet';
  import KpiCard from '$lib/components/shared/kpi-card.svelte';
  import { clampZero, formatDate, formatSessionCurrency as fmt } from '$lib/utils/format.svelte';
  import type { AccountSummary } from '$lib/tauri';
  import { fromUnits, type Units } from '$lib/utils/units';

  /**
   * Figures for now and this month: the balance, the cleared balance where the
   * account can be reconciled, and this calendar month's money in and out.
   */
  let {
    guid,
    summary,
    currentBalance
  }: { guid: string; summary: AccountSummary; currentBalance: Units } = $props();

  let cleared = $derived(summary.clearedBalance);
</script>

<div class={cleared === null ? KPI_GRID[3] : KPI_GRID_SHORT_4}>
  <KpiCard title="Balance" value={fmt(clampZero(fromUnits(currentBalance)))}>
    {#snippet icon()}
      <Wallet aria-hidden="true" class="size-4 text-muted-foreground" />
    {/snippet}
  </KpiCard>
  {#if cleared !== null}
    <KpiCard
      title="Cleared balance"
      href={resolve('/reconcile/[guid]', { guid })}
      linkLabel="Cleared balance, open reconcile"
    >
      {#snippet icon()}
        <CircleCheck aria-hidden="true" class="size-4 text-muted-foreground" />
      {/snippet}
      {#snippet value()}
        <p>{fmt(clampZero(fromUnits(cleared)))}</p>
        <p class="mt-1 text-xs font-normal tracking-normal text-muted-foreground">
          {summary.lastReconciledDate
            ? `Reconciled through ${formatDate(summary.lastReconciledDate)}`
            : 'Never reconciled'}
        </p>
      {/snippet}
    </KpiCard>
  {/if}
  <KpiCard title="In this month" value={fmt(clampZero(fromUnits(summary.monthIn)))}>
    {#snippet icon()}
      <ArrowDownLeft aria-hidden="true" class="size-4 text-muted-foreground" />
    {/snippet}
  </KpiCard>
  <KpiCard title="Out this month" value={fmt(clampZero(fromUnits(summary.monthOut)))}>
    {#snippet icon()}
      <ArrowUpRight aria-hidden="true" class="size-4 text-muted-foreground" />
    {/snippet}
  </KpiCard>
</div>
