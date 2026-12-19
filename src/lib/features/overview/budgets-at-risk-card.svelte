<script lang="ts">
  import { resolve } from '$app/paths';
  import ArrowRight from '@lucide/svelte/icons/arrow-right';
  import Gauge from '@lucide/svelte/icons/gauge';
  import * as Card from '$lib/components/ui/card';
  import { Button } from '$lib/components/ui/button';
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
    fetch: () => fetchBudgetVsActual(year),
    label: 'We couldn’t load your budgets'
  });

  let atRisk = $derived(res.data ? budgetsAtRisk(res.data, ROWS) : []);
  const fmt = (amount: Units) => formatSessionCurrency(fromUnits(amount));
</script>

{#if res.error && !res.data}
  <ErrorCard message={res.error} onRetry={() => res.reload()} />
{:else}
  <Card.Root>
    <IconCardHeader title="Budgets at risk">
      {#snippet icon()}
        <Gauge aria-hidden="true" class="size-4 text-muted-foreground" />
      {/snippet}
      {#snippet action()}
        <Button
          variant="ghost"
          size="sm"
          class="text-muted-foreground hover:text-foreground"
          href={resolve('/budgets')}
        >
          All budgets
          <ArrowRight aria-hidden="true" class="size-3.5" />
        </Button>
      {/snippet}
    </IconCardHeader>
    <Card.Content class="text-sm">
      {#if !res.data}
        <div class="flex flex-col gap-3" aria-hidden="true">
          {#each [0, 1, 2] as row (row)}
            <Skeleton class="h-4 w-full" />
          {/each}
        </div>
      {:else if res.data.length === 0}
        <p class="text-muted-foreground">
          No budgets for {year}. Set one on Budgets to see which categories run ahead.
        </p>
      {:else if atRisk.length === 0}
        <p class="text-muted-foreground">Every budget is on pace this year. Nicely done.</p>
      {:else}
        <ul class="flex flex-col divide-y divide-border/60">
          {#each atRisk as row (row.guid)}
            <li
              class="flex flex-wrap items-center justify-between gap-x-3 gap-y-1 py-2 first:pt-0 last:pb-0"
            >
              <div class="flex min-w-0 flex-col">
                <a
                  href="{resolve('/budgets/[accountGuid]', {
                    accountGuid: row.accountGuid
                  })}?year={year}"
                  class="truncate font-medium underline-offset-2 hover:underline focus-visible:underline"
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
