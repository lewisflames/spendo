<script lang="ts">
  import * as Card from '$lib/components/ui/card';
  import { Skeleton } from '$lib/components/ui/skeleton';
  import ChartSkeleton from '$lib/components/shared/chart-skeleton.svelte';
  import KpiCard from '$lib/components/shared/kpi-card.svelte';
  import KpiCardRow from '$lib/components/shared/kpi-card-row.svelte';
  import { KPI_GRID } from '$lib/components/shared/kpi-grid';
  import PageHeaderSkeleton from '$lib/components/shared/page-header-skeleton.svelte';
  import TableSkeleton from '$lib/components/shared/table-skeleton.svelte';
  import ToolbarSkeleton from '$lib/components/shared/toolbar-skeleton.svelte';

  /**
   * Full-page loading placeholder. Each variant mirrors the loaded layout of
   * its page(s) so first paint doesn’t jump when data arrives. Keep counts in
   * sync with the loaded grids/tables they stand in for, and keep header /
   * toolbar placeholders out of variants whose pages render their own real
   * chrome above the skeleton.
   */
  let {
    variant
  }: {
    variant:
      | 'welcome'
      | 'overview'
      | 'balance-sheet'
      | 'transactions'
      | 'transaction-detail'
      | 'form'
      | 'budgets'
      | 'budget-detail'
      | 'pnl'
      | 'portfolio'
      | 'holding'
      | 'scheduled'
      | 'reconcile'
      | 'reconcile-detail'
      | 'tax';
  } = $props();
</script>

{#if variant === 'welcome'}
  <div class="relative grid flex-1 bg-card @3xl:grid-cols-12">
    <aside
      class="flex flex-col justify-between gap-8 border-b border-border bg-background p-6 @3xl:col-span-5 @3xl:border-r @3xl:border-b-0 @3xl:p-10"
    >
      <div class="flex flex-col gap-6">
        <div class="flex items-center gap-3">
          <Skeleton class="size-10 rounded-[10px]" />
          <Skeleton class="h-6 w-20" />
        </div>
        <div class="flex flex-col gap-2.5">
          <Skeleton class="h-8 w-64 max-w-full" />
          <Skeleton class="h-4 w-full max-w-sm" />
          <Skeleton class="h-4 w-3/4 max-w-xs" />
        </div>
        <div class="hidden flex-col gap-3.5 pt-2 @3xl:flex">
          {#each [0, 1, 2] as i (i)}
            <div class="flex items-start gap-3">
              <Skeleton class="mt-0.5 size-7 shrink-0 rounded-lg" />
              <div class="flex flex-1 flex-col gap-1">
                <Skeleton class="h-4 w-44" />
                <Skeleton class="h-3.5 w-56" />
              </div>
            </div>
          {/each}
        </div>
      </div>
      <Skeleton class="mt-auto h-4 w-28" />
    </aside>
    <section
      class="@container flex flex-col justify-center bg-card p-6 @3xl:col-span-7 @3xl:p-10 @5xl:p-12"
    >
      <div class="mx-auto flex w-full max-w-md flex-col gap-6">
        <Skeleton class="h-6 w-32" />
        <div class="grid grid-cols-1 gap-3 @sm:grid-cols-2">
          <Skeleton class="h-24 w-full rounded-xl" />
          <Skeleton class="h-24 w-full rounded-xl" />
        </div>
      </div>
    </section>
  </div>
{:else if variant === 'overview'}
  <div class="page-stack">
    <PageHeaderSkeleton actions={false} />
    <div class={KPI_GRID[4]}>
      {#each [0, 1, 2, 3] as i (i)}
        <KpiCard loading reserveChange />
      {/each}
    </div>
    <div class="grid grid-cols-1 items-stretch gap-(--page-gap) @4xl:grid-cols-12">
      <div class="flex min-w-0 flex-col @4xl:col-span-8 [&>*]:flex-1">
        <ChartSkeleton withFilters filterCount={3} />
      </div>
      <div class="min-w-0 @4xl:col-span-4">
        <Card.Root class="flex h-full flex-col gap-0 py-0">
          <Card.Header class="border-b border-border-subtle py-3">
            <Skeleton class="h-5 w-24" />
          </Card.Header>
          <Card.Content class="flex flex-1 flex-col gap-3 p-3">
            {#each [0, 1] as section (section)}
              <div class="flex flex-col gap-1.5 py-1">
                <div class="flex items-center justify-between gap-3 px-2 py-0.5">
                  <Skeleton class="h-3.5 w-16" />
                  <Skeleton class="h-3.5 w-20" />
                </div>
                {#each [0, 1, 2, 3] as row (row)}
                  <div class="flex items-center justify-between gap-3 px-2 py-1">
                    <Skeleton class="h-4 w-28" />
                    <Skeleton class="h-4 w-20" />
                  </div>
                {/each}
              </div>
            {/each}
          </Card.Content>
        </Card.Root>
      </div>
    </div>
    <div class="grid grid-cols-1 items-stretch gap-(--page-gap) @3xl:grid-cols-2">
      {#each [0, 1] as card (card)}
        <Card.Root class="flex h-full flex-col gap-0 py-0">
          <Card.Header class="border-b border-border-subtle py-3">
            <Skeleton class="h-5 w-32" />
          </Card.Header>
          <Card.Content class="flex-1 p-0">
            <div class="divide-y divide-border-subtle">
              {#each [0, 1, 2, 3] as row (row)}
                <div class="flex items-center justify-between gap-3 px-4 py-2.5">
                  <div class="flex flex-col gap-1">
                    <Skeleton class="h-4 w-28" />
                    <Skeleton class="h-3.5 w-36" />
                  </div>
                  <Skeleton class="h-4 w-20" />
                </div>
              {/each}
            </div>
          </Card.Content>
        </Card.Root>
      {/each}
    </div>
    <section class="flex flex-col gap-3">
      <div class="flex items-center justify-between gap-2">
        <Skeleton class="h-5 w-36" />
        <Skeleton class="h-4 w-16" />
      </div>
      <TableSkeleton cols={4} rows={8} />
    </section>
  </div>
{:else if variant === 'balance-sheet'}
  <!-- Two statement columns; each line mirrors an account row with its amount. -->
  <div class="grid grid-cols-1 gap-(--page-gap) @5xl:grid-cols-2">
    {#each [0, 1] as col (col)}
      <Card.Root>
        <Card.Header>
          <Skeleton class="h-4 w-28" />
        </Card.Header>
        <Card.Content class="flex flex-col gap-3">
          {#each [0, 1, 2, 3, 4, 5, 6] as row (row)}
            <div class="flex items-center justify-between gap-4">
              <Skeleton class="h-4 w-40" />
              <Skeleton class="h-4 w-20" />
            </div>
          {/each}
        </Card.Content>
      </Card.Root>
    {/each}
  </div>
{:else if variant === 'transactions'}
  <div class="flex flex-col gap-4">
    <TableSkeleton cols={6} />
    <div class="flex items-center justify-between">
      <Skeleton class="h-5 w-32" />
      <div class="flex items-center gap-2">
        <Skeleton class="h-8 w-24" />
        <Skeleton class="h-8 w-16" />
      </div>
    </div>
  </div>
{:else if variant === 'transaction-detail'}
  <PageHeaderSkeleton />
  <Skeleton class="h-16 w-full rounded-lg" />
  <TableSkeleton cols={5} rows={3} />
{:else if variant === 'budgets'}
  <KpiCardRow count={3} />
  <ToolbarSkeleton />
  <TableSkeleton cols={7} rows={4} />
{:else if variant === 'budget-detail'}
  <KpiCardRow count={4} />
  <TableSkeleton cols={6} rows={12} />
{:else if variant === 'pnl'}
  <KpiCardRow count={4} />
  <ChartSkeleton />
  <TableSkeleton cols={5} rows={6} />
{:else if variant === 'portfolio'}
  <!-- The holdings table renders its own skeleton via HoldingsTable loading. -->
  <KpiCardRow count={4} />
  <!-- Matches the loaded performance + allocation layout. -->
  <div class="grid grid-cols-1 gap-(--page-gap) @3xl:grid-cols-3">
    <ChartSkeleton class="@3xl:col-span-2" withFilters />
    <ChartSkeleton withLegend />
  </div>
{:else if variant === 'holding'}
  <PageHeaderSkeleton />
  <KpiCardRow count={4} />
  <div class="grid grid-cols-1 gap-(--page-gap) @5xl:grid-cols-2">
    <ChartSkeleton withFilters />
    <ChartSkeleton withFilters />
  </div>
  <TableSkeleton cols={6} rows={3} />
  <div class="flex flex-col gap-4">
    <div class="flex flex-wrap items-center justify-between gap-2">
      <Skeleton class="h-8 w-72 rounded-lg" />
      <Skeleton class="h-8 w-24" />
    </div>
    <TableSkeleton cols={5} rows={4} />
  </div>
{:else if variant === 'scheduled'}
  <TableSkeleton cols={7} rows={4} />
{:else if variant === 'reconcile'}
  <TableSkeleton cols={7} rows={8} />
{:else if variant === 'reconcile-detail'}
  <KpiCardRow count={4} />
  <Card.Root>
    <Card.Header class="border-b border-border-subtle pb-3">
      <Skeleton class="h-5 w-24" />
      <Skeleton class="h-4 w-96 max-w-full" />
    </Card.Header>
    <Card.Content class="flex flex-col gap-4">
      <div class="grid grid-cols-1 gap-4 @xl:grid-cols-2">
        <div class="flex flex-col gap-1.5">
          <Skeleton class="h-4 w-24" />
          <Skeleton class="h-8 w-full" />
        </div>
        <div class="flex flex-col gap-1.5">
          <Skeleton class="h-4 w-24" />
          <Skeleton class="h-8 w-full" />
        </div>
      </div>
      <Skeleton class="h-5 w-72 max-w-full" />
      <div class="flex flex-wrap items-center gap-3 border-t border-border-subtle pt-4">
        <Skeleton class="h-7 w-40" />
        <Skeleton class="h-4 w-80 max-w-full" />
      </div>
    </Card.Content>
  </Card.Root>
  <div class="flex flex-col gap-4">
    <ToolbarSkeleton withAction={false} />
    <TableSkeleton cols={6} rows={8} />
  </div>
{:else if variant === 'tax'}
  <KpiCardRow count={4} />
  <div class="grid grid-cols-1 items-start gap-(--page-gap) @4xl:grid-cols-[2fr_1fr]">
    <TableSkeleton cols={2} rows={10} />
    <div class="flex flex-col gap-(--page-gap)">
      <Card.Root>
        <Card.Header>
          <Skeleton class="h-5 w-36" />
          <Skeleton class="h-4 w-48" />
        </Card.Header>
        <Card.Content class="flex flex-col gap-2.5">
          <Skeleton class="h-4 w-full" />
          <Skeleton class="h-4 w-3/4" />
        </Card.Content>
      </Card.Root>
      <Card.Root>
        <Card.Header>
          <Skeleton class="h-5 w-36" />
          <Skeleton class="h-4 w-56" />
        </Card.Header>
        <Card.Content class="flex flex-col gap-3">
          <div class="flex items-center justify-between gap-3">
            <Skeleton class="h-4 w-12" />
            <Skeleton class="h-8 w-44" />
          </div>
          <Skeleton class="h-4 w-full" />
        </Card.Content>
      </Card.Root>
    </div>
  </div>
{:else if variant === 'form'}
  <PageHeaderSkeleton />
  <div class="flex flex-wrap items-center justify-between gap-2">
    <Skeleton class="h-8 w-72 rounded-lg" />
    <Skeleton class="h-4 w-48" />
  </div>
  <Card.Root>
    <Card.Header class="border-b border-border-subtle pb-3">
      <Skeleton class="h-5 w-24" />
    </Card.Header>
    <Card.Content class="flex flex-col gap-4">
      <div class="grid grid-cols-1 gap-4 @xl:grid-cols-[minmax(0,1fr)_11rem]">
        <Skeleton class="h-14 w-full" />
        <Skeleton class="h-14 w-full" />
      </div>
      <Skeleton class="h-16 w-full" />
      <div class="grid grid-cols-1 gap-4 @xl:grid-cols-[minmax(0,1fr)_11rem]">
        <Skeleton class="h-14 w-full" />
        <Skeleton class="h-14 w-full" />
      </div>
      <Skeleton class="h-14 w-full" />
    </Card.Content>
  </Card.Root>
  <Card.Root>
    <Card.Header>
      <Skeleton class="h-5 w-28" />
      <Skeleton class="h-4 w-64" />
    </Card.Header>
    <Card.Content>
      <Skeleton class="h-18 w-full rounded-lg" />
    </Card.Content>
  </Card.Root>
{/if}
