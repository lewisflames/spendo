<script lang="ts" module>
  import { parseLocalDate } from '$lib/utils/format.svelte';
  import type { PortfolioValuePoint, PriceHistoryEntry } from '$lib/tauri';

  const getPriceX = (d: PriceHistoryEntry) => parseLocalDate(d.date);
  const PRICE_SERIES = [
    { key: 'price', label: 'Price', color: 'var(--color-chart-1)', kind: 'line' as const }
  ];
  const getValueX = (d: PortfolioValuePoint) => parseLocalDate(d.date);
  const VALUE_SERIES = [
    { key: 'marketValue', label: 'Market value', color: 'var(--color-success)' },
    {
      key: 'costBasis',
      label: 'Cost basis',
      color: 'var(--color-muted-foreground)',
      kind: 'line' as const
    }
  ];
  const VALUE_TOOLTIP_TOTALS = [
    {
      label: 'Gain / loss',
      compute: (d: PortfolioValuePoint) => d.marketValue - d.costBasis
    }
  ];
</script>

<script lang="ts">
  import { untrack } from 'svelte';
  import { PAGE_META } from '$lib/features/nav/page-meta';
  import { page } from '$app/state';
  import { goto } from '$app/navigation';
  import { resolve } from '$app/paths';
  import { Button } from '$lib/components/ui/button';
  import * as Tabs from '$lib/components/ui/tabs';
  import ArrowLeft from '@lucide/svelte/icons/arrow-left';
  import Plus from '@lucide/svelte/icons/plus';
  import TrendingUp from '@lucide/svelte/icons/trending-up';
  import TriangleAlert from '@lucide/svelte/icons/triangle-alert';
  import { Switch } from '$lib/components/ui/switch';
  import { tooltip } from '$lib/attachments/tooltip';
  import { dbBootstrapping, dbSession } from '$lib/stores/db.svelte';
  import { appSettings, applyPageSize } from '$lib/stores/settings.svelte';
  import {
    fetchHoldingOverview,
    fetchHoldingTransactions,
    fetchSymbolOverrides,
    setManualPricesOnly
  } from '$lib/tauri';
  import { toast } from '$lib/components/ui/sonner';
  import { errMsg } from '$lib/utils/error';
  import SymbolOverrideDialog from '$lib/features/portfolio/symbol-override-dialog.svelte';
  import ManualPriceDialog from '$lib/features/portfolio/manual-price-dialog.svelte';
  import DividendLinksDialog from '$lib/features/portfolio/dividend-links-dialog.svelte';
  import HoldingDividendsTable from '$lib/features/portfolio/holding-dividends-table.svelte';
  import HoldingLotsTable from '$lib/features/portfolio/holding-lots-table.svelte';
  import { sessionCurrency, formatCurrency } from '$lib/utils/format.svelte';
  import TimeSeriesChart from '$lib/components/shared/time-series-chart.svelte';
  import { ColumnsMenu } from '$lib/components/shared/columns-menu';
  import { useColumnVisibility } from '$lib/hooks/use-column-visibility.svelte';
  import PageSkeleton from '$lib/components/shared/page-skeleton.svelte';
  import TableSkeleton from '$lib/components/shared/table-skeleton.svelte';
  import { bookWritable } from '$lib/features/book/read-only';
  import BookGate from '$lib/components/shared/book-gate.svelte';
  import DimWrapper from '$lib/components/shared/dim-wrapper.svelte';
  import ErrorCard from '$lib/components/shared/error-card.svelte';
  import EmptyState from '$lib/components/shared/empty-state.svelte';
  import { useAsyncData } from '$lib/hooks/use-async-data.svelte';
  import { useResetPageOnChange } from '$lib/hooks/use-page-reset.svelte';
  import { useUrlParams, pageParam } from '$lib/hooks/use-url-params.svelte';
  import { holdingLabel, range52w } from '$lib/features/portfolio/price-utils';
  import { createPriceRefresh } from '$lib/features/portfolio/use-price-refresh.svelte';
  import HoldingDetailHeader from '$lib/features/portfolio/holding-detail-header.svelte';
  import HoldingKpiCards from '$lib/features/portfolio/holding-kpi-cards.svelte';
  import HoldingAccountsTable from '$lib/features/portfolio/holding-accounts-table.svelte';
  import HoldingActivityTable, {
    ACTIVITY_COLUMNS,
    ACTIVITY_DEFAULT_COLUMNS
  } from '$lib/features/portfolio/holding-activity-table.svelte';
  import HoldingPricesTable, {
    PRICE_COLUMNS,
    PRICE_DEFAULT_COLUMNS
  } from '$lib/features/portfolio/holding-prices-table.svelte';

  let holdingGuid = $derived(page.params.holding);

  let pageSize = $derived(appSettings.value.pageSize);
  // `pg`, not `page`: the $app/state `page` import above owns that name.
  let pg = $state(1);
  // Monotonic trigger for user/URL/reset page changes so clamping `pg` to the
  // already-returned `result.page` updates UI & URL without a second fetch.
  let pageSeq = $state(0);

  function setPage(p: number) {
    if (p === pg) return;
    pg = p;
    pageSeq += 1;
  }

  useUrlParams([pageParam('page', () => pg, setPage)]);

  // Reset to page 1 on holding switch. Runs before the fetch effect in the
  // same flush, so the fetch sees the reset page immediately.
  useResetPageOnChange(
    () => holdingGuid,
    () => {
      setPage(1);
      symbolDialogPending = false;
    }
  );

  const overviewRes = useAsyncData({
    enabled: () => !!dbSession.value && !!holdingGuid,
    cacheKey: () => (holdingGuid ? `holding-overview:${holdingGuid}` : null),
    fetch: () => {
      const g = holdingGuid;
      if (!g) return Promise.reject(new Error('No holding selected'));
      return fetchHoldingOverview(g);
    },
    label: 'We couldn’t load this holding'
  });

  const txRes = useAsyncData({
    enabled: () => !!dbSession.value && !!holdingGuid,
    cacheKey: () => {
      if (!holdingGuid) return null;
      void pageSeq;
      return `holding-tx:${holdingGuid}:${untrack(() => pg)}:${pageSize}`;
    },
    fetch: () => {
      const g = holdingGuid;
      if (!g) return Promise.reject(new Error('No holding selected'));
      void pageSeq;
      return fetchHoldingTransactions(
        g,
        untrack(() => pg),
        pageSize
      );
    },
    label: 'We couldn’t load this holding’s activity',
    onSuccess: (result) => {
      // The backend clamps out-of-range pages; snap back to the valid page
      // without bumping `pageSeq` (we already have `result.page` in hand).
      if (pg !== result.page) pg = result.page;
    }
  });

  let notFound = $derived(overviewRes.data === null && overviewRes.errorKind === 'notFound');

  let holding = $derived(overviewRes.data?.holding ?? null);
  let name = $derived(holding ? holdingLabel(holding) : 'Holding');

  let symbolDialogOpen = $state(false);
  let symbolDialogPending = $state(false);
  let symbolOverridesRequested = $state(false);
  let dividendsDialogOpen = $state(false);
  let priceDialogOpen = $state(false);
  /** The manual price being edited; null while adding one. */
  let editingPrice = $state<PriceHistoryEntry | null>(null);

  const overridesRes = useAsyncData({
    enabled: () => !!dbSession.value && symbolOverridesRequested,
    cacheKey: () => (symbolOverridesRequested ? 'portfolio:symbol-overrides' : null),
    fetch: fetchSymbolOverrides,
    label: 'We couldn’t load your symbols'
  });

  $effect(() => {
    if (!symbolDialogPending) return;
    if (overridesRes.data !== null || overridesRes.error !== null) {
      symbolDialogPending = false;
      symbolDialogOpen = true;
    }
  });

  let overrideSymbol = $derived(
    overridesRes.data?.find((o) => o.commodityGuid === holdingGuid)?.symbol ?? null
  );

  let writable = $derived(bookWritable());

  function openPriceDialog(entry: PriceHistoryEntry | null) {
    editingPrice = entry;
    priceDialogOpen = true;
  }

  let savingManualOnly = $state(false);
  async function toggleManualOnly(manualOnly: boolean) {
    const guid = holdingGuid;
    if (!guid || savingManualOnly) return;
    savingManualOnly = true;
    try {
      await setManualPricesOnly(guid, manualOnly);
      toast.success(
        manualOnly ? 'Refresh will skip this holding' : 'Refresh will look this holding up again'
      );
    } catch (e: unknown) {
      toast.error(errMsg(e, 'We couldn’t change how this holding is priced'));
    } finally {
      savingManualOnly = false;
    }
  }

  const priceRefresh = createPriceRefresh();

  /** Activity/Prices tab selection (local; activity pagination owns the URL). */
  let tab = $state('activity');

  const activityCols = useColumnVisibility(ACTIVITY_DEFAULT_COLUMNS, 'cols:holding-activity');
  const priceCols = useColumnVisibility(PRICE_DEFAULT_COLUMNS, 'cols:holding-prices');

  function recordDividend(commodityGuid: string) {
    // Query strings can’t go through `resolve()` — same pattern as Duplicate.
    // eslint-disable-next-line svelte/no-navigation-without-resolve
    void goto(resolve('/transactions/new') + `?dividend=${encodeURIComponent(commodityGuid)}`);
  }

  async function handleSymbolSave() {
    toast.success('Symbol saved. Refreshing prices');
    await priceRefresh.refresh();
  }
  let currency = $derived(sessionCurrency());
  // Price history is stored in its original quote currency, so the chart and
  // its range stats are labeled in that currency rather than the report one.
  // Totals and per-share amounts stay in the report currency (see Option A).
  let priceCurrency = $derived(overviewRes.data?.priceHistory[0]?.currency ?? currency);
  // Quote-currency 52W range, shown on the Price history chart instead of a KPI.
  let priceRange = $derived(range52w(overviewRes.data?.priceHistory));
  let priceHistoryDescription = $derived(
    priceRange
      ? `Per-share price, quoted in ${priceCurrency} · 52W ${formatCurrency(priceRange.low, priceCurrency)} – ${formatCurrency(priceRange.high, priceCurrency)}`
      : `Per-share price, quoted in ${priceCurrency}`
  );
</script>

<svelte:head>
  <title>{name} · Spendo</title>
  <meta name="description" content="Price history, value trend and accounts" />
</svelte:head>

<BookGate title="Holding" description="Price history, value trend and accounts">
  {#if dbBootstrapping.value || (overviewRes.loading && !overviewRes.data && !overviewRes.error)}
    <div class="page-stack">
      <PageSkeleton variant="holding" />
    </div>
  {:else if overviewRes.data}
    {@const holding = overviewRes.data.holding}

    <div class="page-stack">
      {#if overviewRes.error}
        <ErrorCard message={overviewRes.error} onRetry={() => overviewRes.reload()} />
      {/if}
      {#if overridesRes.error}
        <ErrorCard message={overridesRes.error} onRetry={() => overridesRes.reload()} />
      {/if}
      <HoldingDetailHeader
        {holding}
        {name}
        refreshing={priceRefresh.refreshing}
        onRefresh={() => void priceRefresh.refresh()}
        onEditSymbol={() => {
          symbolOverridesRequested = true;
          if (overridesRes.data !== null || overridesRes.error !== null) {
            symbolDialogOpen = true;
          } else {
            symbolDialogPending = true;
          }
        }}
        onEditDividends={() => (dividendsDialogOpen = true)}
        onRecordDividend={() => recordDividend(holding.commodityGuid)}
        breadcrumbs={[{ label: PAGE_META.portfolio.title, href: resolve('/portfolio') }]}
      />

      {#if holding.basisWarning}
        <div
          role="alert"
          class="flex items-start gap-2.5 rounded-lg border border-warning/40 bg-warning/10 px-3.5 py-2.5 text-sm"
        >
          <TriangleAlert aria-hidden="true" class="mt-0.5 size-4 shrink-0 text-warning" />
          <p class="text-muted-foreground">
            <span class="font-medium text-foreground">Cost basis is incomplete.</span>
            {holding.basisWarning}, so realized gains may read high.
          </p>
        </div>
      {/if}

      <!-- KPI summary cards -->
      <HoldingKpiCards {holding} />

      {#key holdingGuid}
        <SymbolOverrideDialog
          bind:open={symbolDialogOpen}
          commodityGuid={holdingGuid ?? ''}
          mnemonic={holding.mnemonic}
          currentSymbol={overrideSymbol}
          onSave={() => void handleSymbolSave()}
        />
        <ManualPriceDialog
          bind:open={priceDialogOpen}
          commodityGuid={holdingGuid ?? ''}
          mnemonic={holding.mnemonic}
          currency={priceCurrency}
          entry={editingPrice}
          priceHistory={overviewRes.data.priceHistory}
          onSaved={() => {
            toast.success(editingPrice ? 'Price saved' : 'Price added');
          }}
          onDeleted={() => {
            toast.success('Price deleted');
          }}
        />
        <DividendLinksDialog
          bind:open={dividendsDialogOpen}
          commodityGuid={holdingGuid ?? ''}
          mnemonic={holding.mnemonic}
          linked={overviewRes.data.dividendAccounts}
          onSave={() => {
            toast.success('Dividend accounts saved');
          }}
        />
      {/key}

      <!-- Charts (previous data stays visible, dimmed, while refetching) -->
      <DimWrapper
        active={overviewRes.loading}
        class="grid grid-cols-1 gap-(--page-gap) @5xl:grid-cols-2"
      >
        <TimeSeriesChart
          title="Price history"
          description={priceHistoryDescription}
          loading={false}
          emptyMessage="No prices yet. Set the Yahoo symbol and refresh, or add a price on the Prices tab."
          data={overviewRes.data.priceHistory}
          getX={getPriceX}
          yField="price"
          series={PRICE_SERIES}
          currency={priceCurrency}
        />
        <TimeSeriesChart
          title="Value trend"
          description="Market value vs cost basis over time"
          loading={false}
          emptyMessage="No performance data available."
          data={overviewRes.data.valueTrend}
          getX={getValueX}
          series={VALUE_SERIES}
          {currency}
          tooltipTotals={VALUE_TOOLTIP_TOTALS}
        />
      </DimWrapper>

      <!-- Accounts holding this security -->
      <HoldingAccountsTable {holding} {currency} />

      <!-- Activity / prices (tabbed to overlap; one toolbar row for both) -->
      <Tabs.Root bind:value={tab} class="flex flex-col gap-4">
        <div class="flex flex-wrap items-center justify-between gap-2">
          <Tabs.List aria-label="Holding data">
            <Tabs.Trigger value="activity">Activity</Tabs.Trigger>
            <Tabs.Trigger value="lots">Lots</Tabs.Trigger>
            <Tabs.Trigger value="prices">Prices</Tabs.Trigger>
            <Tabs.Trigger value="dividends">Dividends</Tabs.Trigger>
          </Tabs.List>
          <div class="flex items-center gap-2">
            {#if tab === 'activity'}
              <ColumnsMenu columns={ACTIVITY_COLUMNS} cols={activityCols} />
            {:else if tab === 'prices'}
              <label
                class="flex items-center gap-2 text-sm text-muted-foreground"
                {@attach tooltip('Refresh skips this holding instead of looking it up')}
              >
                <Switch
                  size="sm"
                  bind:checked={
                    () => overviewRes.data?.manualPricesOnly ?? false,
                    (v) => void toggleManualOnly(v)
                  }
                  disabled={!writable || savingManualOnly}
                />
                Manual prices only
              </label>
              {#if writable}
                <Button variant="outline" size="sm" onclick={() => openPriceDialog(null)}>
                  <Plus aria-hidden="true" class="size-4" />
                  Add price
                </Button>
              {/if}
              <ColumnsMenu columns={PRICE_COLUMNS} cols={priceCols} />
            {/if}
          </div>
        </div>
        <Tabs.Content value="activity">
          {#if txRes.loading && !txRes.data}
            <TableSkeleton cols={activityCols.visibleColumns.length + 2} rows={5} />
          {:else if txRes.data}
            {#if txRes.error}
              <ErrorCard message={txRes.error} onRetry={() => txRes.reload()} />
            {/if}
            <HoldingActivityTable
              transactions={txRes.data.transactions}
              {currency}
              cols={activityCols}
              loading={txRes.loading}
              bind:page={() => pg, setPage}
              total={txRes.data.total}
              totalPages={txRes.data.totalPages}
              onPageSizeChange={(size) => applyPageSize(size, setPage)}
            />
          {:else if txRes.error}
            <ErrorCard message={txRes.error} onRetry={() => txRes.reload()} />
          {/if}
        </Tabs.Content>
        <Tabs.Content value="lots">
          <HoldingLotsTable lots={overviewRes.data.openLots} />
        </Tabs.Content>
        <Tabs.Content value="prices">
          <HoldingPricesTable
            priceHistory={overviewRes.data.priceHistory}
            {priceCurrency}
            cols={priceCols}
            manualOnly={overviewRes.data.manualPricesOnly}
            onAdd={writable ? () => openPriceDialog(null) : undefined}
            onEdit={writable ? (entry) => openPriceDialog(entry) : undefined}
          />
        </Tabs.Content>
        <Tabs.Content value="dividends">
          <HoldingDividendsTable dividends={overviewRes.data.dividendHistory} />
        </Tabs.Content>
      </Tabs.Root>
    </div>
  {:else if notFound}
    <EmptyState
      card
      title="Can’t find that holding"
      description="It may have been sold, or never made it into this book."
    >
      {#snippet icon()}
        <TrendingUp aria-hidden="true" class="text-muted-foreground" />
      {/snippet}
      {#snippet action()}
        <Button variant="outline" href={resolve('/portfolio')}>
          <ArrowLeft aria-hidden="true" class="size-4" />
          Portfolio
        </Button>
      {/snippet}
    </EmptyState>
  {:else if overviewRes.error}
    <ErrorCard message={overviewRes.error} onRetry={() => overviewRes.reload()} />
  {/if}
</BookGate>
