<script lang="ts">
  import { resolve } from '$app/paths';
  import ArrowRight from '@lucide/svelte/icons/arrow-right';
  import Gauge from '@lucide/svelte/icons/gauge';
  import * as Card from '$lib/components/ui/card';
  import { Skeleton } from '$lib/components/ui/skeleton';
  import ErrorCard from '$lib/components/shared/error-card.svelte';
  import IconCardHeader from '$lib/components/shared/icon-card-header.svelte';
  import PacingBar from '$lib/features/budgets/pacing-bar.svelte';
  import { budgetsAtRisk } from '$lib/features/budgets/budget-utils';
  import { useAsyncData } from '$lib/hooks/use-async-data.svelte';
  import { dbSession } from '$lib/stores/db.svelte';
  import { fetchBudgetVsActual } from '$lib/tauri';
  import { formatSessionCurrency } from '$lib/utils/format.svelte';
  import { fromUnits, negUnits, type Units } from '$lib/utils/units';

  /** Budgets listed at most. */
  const ROWS = 4;

  let { year }: { year: number } = $props();

  const res = useAsyncData({
    enabled: () => !!dbSession.value,
    cacheKey: () => `budgets:${year}`,
    fetch: () => fetchBudgetVsActual(year),
    label: 'We couldn’t load your budgets'
  });

  let atRisk = $derived(res.data ? budgetsAtRisk(res.data, ROWS) : []);
  const fmt = (amount: Units) => formatSessionCurrency(fromUnits(amount));
</script>

{#if res.error && !res.data}
  <ErrorCard message={res.error} onRetry={() => res.reload()} />
{:else}
  <Card.Root class="flex h-full flex-col gap-0 py-0">
    <IconCardHeader title="Budgets at risk" class="py-3">
      {#snippet icon()}
        <Gauge aria-hidden="true" class="size-4 text-muted-foreground" />
      {/snippet}
      {#snippet action()}
        <a
          href={resolve('/budgets')}
          class="inline-flex items-center gap-1 text-xs font-medium text-primary-text underline-offset-2 hover:underline focus-visible:outline-2 focus-visible:outline-ring"
        >
          All budgets
          <ArrowRight aria-hidden="true" class="size-3" />
        </a>
      {/snippet}
    </IconCardHeader>
    <Card.Content class="flex-1 p-0 text-sm">
      {#if !res.data}
        <div class="min-h-40 divide-y divide-border-subtle" aria-hidden="true">
          {#each [0, 1, 2] as row (row)}
            <div class="flex items-center justify-between gap-3 px-4 py-2.5">
              <div class="flex flex-col gap-1">
                <Skeleton class="h-4 w-28" />
                <Skeleton class="h-3.5 w-36" />
              </div>
              <Skeleton class="h-3 w-28" />
            </div>
          {/each}
        </div>
      {:else if res.data.length === 0}
        <p class="p-4 text-muted-foreground">
          No budgets for {year}. Set one on Budgets to see which categories run ahead.
        </p>
      {:else if atRisk.length === 0}
        <p class="p-4 text-muted-foreground">Every budget is on pace this year. Nicely done.</p>
      {:else}
        <ul class="divide-y divide-border-subtle">
          {#each atRisk as row (row.guid)}
            <li
              class="flex flex-wrap items-center justify-between gap-x-3 gap-y-1 px-4 py-2.5 transition-colors hover:bg-muted/40"
            >
              <div class="flex min-w-0 flex-col">
                <a
                  href="{resolve('/budgets/[accountGuid]', {
                    accountGuid: row.accountGuid
                  })}?year={year}"
                  class="truncate text-[13px] font-medium underline-offset-2 hover:underline focus-visible:underline"
                  >{row.accountName}</a
                >
                <span class="text-xs text-warning-text tabular-nums"
                  >{fmt(negUnits(row.delta))} ahead of pace</span
                >
              </div>
              <PacingBar
                pacingPercentage={row.pacingPercentage}
                actualAmount={row.actualAmount}
                expectedYtd={row.expectedYtd}
                delta={row.delta}
                {fmt}
              />
            </li>
          {/each}
        </ul>
      {/if}
    </Card.Content>
  </Card.Root>
{/if}
