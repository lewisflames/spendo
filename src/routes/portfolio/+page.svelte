<script lang="ts">
  import { KPI_GRID } from '$lib/components/shared/kpi-grid';
  import { resolve } from '$app/paths';
  import { tooltip } from '$lib/attachments/tooltip';
  import { PAGE_META } from '$lib/features/nav/page-meta';
  import HandCoins from '@lucide/svelte/icons/hand-coins';
  import TrendingDown from '@lucide/svelte/icons/trending-down';
  import TrendingUp from '@lucide/svelte/icons/trending-up';
  import RefreshCw from '@lucide/svelte/icons/refresh-cw';
  import Pencil from '@lucide/svelte/icons/pencil';
  import { SvelteMap } from 'svelte/reactivity';
  import { dbBootstrapping, dbSession, activeBookPath, bookRevision } from '$lib/stores/db.svelte';
  import { fetchPortfolioData, fetchAllocationTargets } from '$lib/tauri';
  import {
    sessionCurrency,
    formatSessionCurrency,
    fmtPct,
    formatAllocPct,
    formatDate,
    plural
  } from '$lib/utils/format.svelte';
  import PageHeader from '$lib/components/layout/page-header.svelte';
  import KpiCard from '$lib/components/shared/kpi-card.svelte';
  import PageSkeleton from '$lib/components/shared/page-skeleton.svelte';
  import WriteButton from '$lib/components/shared/write-button.svelte';
  import { bookWritable } from '$lib/features/book/read-only';
  import BookGate from '$lib/components/shared/book-gate.svelte';
  import DimWrapper from '$lib/components/shared/dim-wrapper.svelte';
  import ErrorCard from '$lib/components/shared/error-card.svelte';
  import MissingFxWarning from '$lib/features/reports/missing-fx-warning.svelte';
  import { Button } from '$lib/components/ui/button';
  import PortfolioChart from '$lib/features/portfolio/portfolio-chart.svelte';
  import HoldingsTable from '$lib/features/portfolio/holdings-table.svelte';
  import RebalanceTargetsDialog from '$lib/features/portfolio/rebalance-targets-dialog.svelte';
  import AllocationPie from '$lib/features/accounts/allocation-pie.svelte';
  import { holdingLabel } from '$lib/features/portfolio/price-utils';
  import { createPriceRefresh } from '$lib/features/portfolio/use-price-refresh.svelte';
  import { loadBookSettings } from '$lib/stores/book-settings.svelte';
  import { openHolding } from '$lib/utils/navigation';
  import { useAsyncData } from '$lib/hooks/use-async-data.svelte';

  const meta = PAGE_META.portfolio;

  const res = useAsyncData({
    enabled: () => !!dbSession.value,
    cacheKey: () => 'portfolio',
    fetch: fetchPortfolioData,
    label: 'We couldn’t load your portfolio'
  });

  /** Saved allocation targets; the single source of truth for the rebalance columns. */
  const savedTargets = new SvelteMap<string, number>();
  let targetsOpen = $state(false);

  // Clear previous book’s targets immediately on book switch/close instead of
  // leaving them on screen until the new book’s targets finish loading.
  $effect(() => {
    void bookRevision.value;
    void activeBookPath.value;
    savedTargets.clear();
  });

  const targetsRes = useAsyncData({
    enabled: () => !!dbSession.value,
    cacheKey: () => 'portfolio:targets',
    fetch: fetchAllocationTargets,
    label: 'We couldn’t load your targets',
    onSuccess: (rows) => {
      savedTargets.clear();
      for (const row of rows) savedTargets.set(row.commodityGuid, row.targetPct);
    }
  });

  let eligibleHoldings = $derived(
    (res.data?.holdings ?? []).filter(
      (h) => h.accounts.length > 0 && h.price !== null && h.price > 0
    )
  );

  // Saving targets replaces the whole set, so never open the dialog before
  // the saved targets are known (a failed load would otherwise wipe them).
  let canEditTargets = $derived(
    !res.loading && !targetsRes.loading && !targetsRes.error && eligibleHoldings.length > 0
  );

  let currency = $derived(sessionCurrency());

  const priceRefresh = createPriceRefresh();
  // Book-scoped auto-refresh: once per book per page mount. Keyed by the active
  // book path (switching books keeps this page mounted), not by mount alone.
  // When enabled, fetch if cached prices are missing or older than a day (and
  // there is something to price). Manual refresh stays in the header button.
  let autoRefreshBook = $state<string | null>(null);
  // Refreshing writes prices, so a read-only book neither refreshes on its
  // own nor offers the button.
  let writable = $derived(bookWritable());

  $effect(() => {
    if (!dbSession.value || !writable || res.loading || !res.data) return;
    const book = activeBookPath.value;
    if (autoRefreshBook === book) return;
    autoRefreshBook = book;
    if (res.data.holdings.length === 0) return;
    loadBookSettings()
      .then((settings) => {
        if (settings.priceAutoRefresh !== 'on_startup' || priceRefresh.refreshing) return;
        const last = res.data?.lastRefreshed;
        const age = last ? Date.now() - new Date(last).getTime() : Number.POSITIVE_INFINITY;
        if (!Number.isFinite(age) || age > 24 * 3600 * 1000) void priceRefresh.refresh();
      })
      .catch(() => {});
  });

  let portfolioColors = [
    'var(--color-chart-1)',
    'var(--color-chart-2)',
    'var(--color-chart-3)',
    'var(--color-chart-4)',
    'var(--color-chart-5)'
  ];

  function holdingColor(index: number): string {
    return portfolioColors[index % portfolioColors.length];
  }

  let pieData = $derived.by(() => {
    if (!res.data) return [];
    const total = res.data.holdings.reduce((s, h) => s + Math.max(h.marketValue, 0), 0);
    return res.data.holdings.map((h, i) => ({
      key: h.commodityGuid,
      label: holdingLabel(h),
      shortLabel: h.mnemonic,
      value: Math.max(h.marketValue, 0),
      color: holdingColor(i),
      sharePct: total > 0 ? (Math.max(h.marketValue, 0) / total) * 100 : null
    }));
  });

  let netWorthSharePct = $derived.by(() => {
    const netWorth = dbSession.value?.summary.netWorth ?? 0;
    if (netWorth <= 0 || !res.data) return null;
    return (res.data.totalMarketValue / netWorth) * 100;
  });

  let headerDescription = $derived.by(() => {
    let desc: string = meta.description;
    if (res.data) {
      desc += ` · ${plural(res.data.holdings.length, 'holding')}`;
    }
    const lastRefreshed = res.data?.lastRefreshed;
    if (lastRefreshed) {
      desc += ` · Prices updated ${formatDate(lastRefreshed, {
        dateStyle: 'medium',
        timeStyle: 'short'
      })}`;
    }
    return desc;
  });

  const fmt = formatSessionCurrency;
</script>

<svelte:head>
  <title>{meta.title} · Spendo</title>
  <meta name="description" content={meta.description} />
</svelte:head>

<BookGate title={meta.title} description={meta.description}>
  <div class="page-stack">
    <PageHeader title={meta.title} description={headerDescription}>
      {#if writable}
        <Button
          variant="outline"
          onclick={() => (targetsOpen = true)}
          disabled={!canEditTargets}
          {@attach tooltip(
            eligibleHoldings.length === 0 ? 'No priced investment holdings to rebalance' : undefined
          )}
        >
          <Pencil aria-hidden="true" class="size-4" />
          Edit targets
        </Button>
      {/if}
      {#if dbSession.value}
        <WriteButton
          variant="outline"
          onclick={() => void priceRefresh.refresh()}
          disabled={res.loading || priceRefresh.refreshing}
        >
          <RefreshCw
            aria-hidden="true"
            class="size-4 {priceRefresh.refreshing ? 'animate-spin' : ''}"
          />
          <span class="inline-grid [&>*]:col-start-1 [&>*]:row-start-1">
            <span
              class={priceRefresh.refreshing ? 'invisible' : undefined}
              aria-hidden={priceRefresh.refreshing || undefined}>Refresh prices</span
            >
            <span
              class={priceRefresh.refreshing ? undefined : 'invisible'}
              aria-hidden={!priceRefresh.refreshing || undefined}>Refreshing…</span
            >
          </span>
        </WriteButton>
      {/if}
    </PageHeader>

    {#if targetsRes.error}
      <ErrorCard message={targetsRes.error} onRetry={() => targetsRes.reload()} />
    {/if}

    <RebalanceTargetsDialog
      bind:open={targetsOpen}
      holdings={res.data?.holdings ?? []}
      {currency}
      targets={savedTargets}
      onSaved={(next) => {
        savedTargets.clear();
        for (const [commodityGuid, targetPct] of next) savedTargets.set(commodityGuid, targetPct);
      }}
    />

    {#if dbBootstrapping.value || (res.loading && !res.data)}
      <PageSkeleton variant="portfolio" />
      <HoldingsTable loading {currency} holdings={[]} targets={savedTargets} />
    {:else if res.data}
      {@const d = res.data}
      {@const guidByMnemonic = new Map(d.holdings.map((h) => [h.mnemonic, h.commodityGuid]))}
      {#if res.error}
        <ErrorCard message={res.error} onRetry={() => res.reload()} />
      {/if}

      <MissingFxWarning priceErrors={priceRefresh.errors} holdingGuidByMnemonic={guidByMnemonic} />

      <DimWrapper active={res.loading} class="flex flex-col gap-(--page-gap)">
        {#if d.holdings.length > 0}
          <!-- KPI summary cards -->
          <div class={KPI_GRID[4]}>
            <KpiCard title="Market value" value={fmt(d.totalMarketValue)}>
              {#snippet icon()}
                <TrendingUp aria-hidden="true" class="size-4 text-muted-foreground" />
              {/snippet}
            </KpiCard>
            <KpiCard title="Total return" tone="result" result={d.totalReturn}>
              {#snippet icon()}
                {#if d.totalReturn >= 0}
                  <TrendingUp aria-hidden="true" class="size-4 text-success" />
                {:else}
                  <TrendingDown aria-hidden="true" class="size-4 text-destructive" />
                {/if}
              {/snippet}
            </KpiCard>
            <KpiCard
              title="All-time dividends"
              value={fmt(d.totalDividends)}
              href={resolve('/portfolio/gains')}
              linkLabel="All-time dividends, open dividends by year"
            >
              {#snippet icon()}
                <HandCoins aria-hidden="true" class="size-4 text-muted-foreground" />
              {/snippet}
            </KpiCard>
            <KpiCard title="XIRR" tone="result" result={d.totalXirr} format={fmtPct}>
              {#snippet icon()}
                {#if d.totalXirr !== null && d.totalXirr < 0}
                  <TrendingDown aria-hidden="true" class="size-4 text-destructive" />
                {:else}
                  <TrendingUp
                    aria-hidden="true"
                    class="size-4 {d.totalXirr !== null ? 'text-success' : 'text-muted-foreground'}"
                  />
                {/if}
              {/snippet}
            </KpiCard>
          </div>

          <!-- Performance + allocation -->
          <div class="grid grid-cols-1 gap-(--page-gap) @3xl:grid-cols-3">
            <div class="@3xl:col-span-2">
              <PortfolioChart data={d.valueTrend} loading={false} />
            </div>

            <!-- Allocation pie chart -->
            <div class="@3xl:col-span-1">
              <AllocationPie
                data={pieData}
                title="Allocation"
                description="By market value"
                {currency}
                centerLabel={netWorthSharePct != null ? 'of net worth' : null}
                centerValue={netWorthSharePct != null ? formatAllocPct(netWorthSharePct) : null}
                onSelect={(key) => openHolding(key)}
              />
            </div>
          </div>
        {/if}

        <HoldingsTable holdings={d.holdings} {currency} targets={savedTargets} />
      </DimWrapper>
    {:else if res.error}
      <ErrorCard message={res.error} onRetry={() => res.reload()} />
    {/if}
  </div>
</BookGate>
