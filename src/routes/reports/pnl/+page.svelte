<script lang="ts">
  import { KPI_GRID } from '$lib/components/shared/kpi-grid';
  import { resolve } from '$app/paths';
  import { PAGE_META } from '$lib/features/nav/page-meta';
  import { dbBootstrapping, dbSession } from '$lib/stores/db.svelte';
  import { bookSettings, bookSettingsLoaded } from '$lib/stores/book-settings.svelte';
  import { fetchPnlReport, fetchPnlTrend } from '$lib/tauri';
  import {
    clampZero,
    formatSessionCurrency,
    formatAllocPct,
    EMPTY_DASH
  } from '$lib/utils/format.svelte';
  import ArrowLeftRight from '@lucide/svelte/icons/arrow-left-right';
  import HandCoins from '@lucide/svelte/icons/hand-coins';
  import History from '@lucide/svelte/icons/rotate-ccw-clock';
  import PiggyBank from '@lucide/svelte/icons/piggy-bank';
  import TrendingDown from '@lucide/svelte/icons/trending-down';
  import TrendingUp from '@lucide/svelte/icons/trending-up';
  import PageHeader from '$lib/components/layout/page-header.svelte';
  import KpiCard from '$lib/components/shared/kpi-card.svelte';
  import PageSkeleton from '$lib/components/shared/page-skeleton.svelte';
  import DimWrapper from '$lib/components/shared/dim-wrapper.svelte';
  import BookGate from '$lib/components/shared/book-gate.svelte';
  import PnlTreetable from '$lib/features/pnl/pnl-treetable.svelte';
  import PnlTrend from '$lib/features/pnl/pnl-trend.svelte';
  import MissingFxWarning from '$lib/features/reports/missing-fx-warning.svelte';
  import ErrorCard from '$lib/components/shared/error-card.svelte';
  import { useAsyncData } from '$lib/hooks/use-async-data.svelte';
  import { useReportDateRange } from '$lib/hooks/use-report-date-range.svelte';
  import { useBookDefaultPeriod } from '$lib/hooks/use-book-default-period.svelte';
  import { useUrlParams } from '$lib/hooks/use-url-params.svelte';
  import { computePrevRange, getPnlPresets } from '$lib/utils/date-utils.svelte';
  import { ReportPeriodPicker as DateRangePicker } from '$lib/components/shared/report-period-picker';
  import {
    parsePnlSection,
    savingsRate,
    takeHome,
    type PnlSectionKey
  } from '$lib/features/pnl/pnl-utils';
  import { fromUnits, subUnits } from '$lib/utils/units';

  const meta = PAGE_META.pnl;

  // Shared period state + URL-param restore; must precede useAsyncData so the
  // first fetch already uses values from the URL.
  const range = useReportDateRange();

  useBookDefaultPeriod(range);
  let presets = $derived(getPnlPresets(bookSettings.value.fiscalYearStartMonth));

  // The section the user picked (or a link asked for, like Spending's taxes).
  let section = $state<PnlSectionKey | null>(null);
  useUrlParams([
    {
      key: 'section',
      get: () => section,
      apply: (v) => (section = parsePnlSection(v)),
      replace: true
    }
  ]);

  const res = useAsyncData({
    enabled: () => !!dbSession.value && !!range.dateFrom && !!range.dateTo && range.rangeValid,
    cacheKey: () =>
      range.dateFrom && range.dateTo && range.rangeValid
        ? `pnl:${range.dateFrom}:${range.dateTo}`
        : null,
    fetch: () => {
      const { prevFrom, prevTo } = computePrevRange(range.dateFrom, range.dateTo);
      return fetchPnlReport(range.dateFrom, range.dateTo, prevFrom, prevTo);
    },
    label: 'We couldn’t load this report'
  });

  let pnlData = $derived(res.data);

  const trend = useAsyncData({
    enabled: () => !!dbSession.value && !!range.dateFrom && !!range.dateTo && range.rangeValid,
    cacheKey: () =>
      range.dateFrom && range.dateTo && range.rangeValid
        ? `pnl-trend:${range.dateFrom}:${range.dateTo}`
        : null,
    fetch: () => fetchPnlTrend(range.dateFrom, range.dateTo),
    label: 'We couldn’t load that chart'
  });

  let trendData = $derived(trend.data);
  let trendLoading = $derived(trend.loading);
  let trendError = $derived(trend.error);
  let waitingPeriod = $derived(
    !!dbSession.value && !bookSettingsLoaded.value && (!range.dateFrom || !range.dateTo)
  );

  const fmt = formatSessionCurrency;

  // A book with tax accounts shows taxes apart from spending, with what's left
  // in between (take-home); any other book keeps income against expenses.
  let splitTaxes = $derived(!!pnlData?.taxSplit);
  let takeHomeUnits = $derived(pnlData ? takeHome(pnlData) : null);

  // Previous-period net income + variance come straight from the backend so
  // the header cards can never drift from row math (same `pnl_change_pct`).
  let prevNetIncome = $derived(pnlData ? pnlData.netIncomePrev : null);
  let netVariance = $derived(
    pnlData && prevNetIncome !== null ? subUnits(pnlData.netIncome, prevNetIncome) : null
  );
  let isZeroVariance = $derived(netVariance === null || netVariance === 0);
  let rate = $derived(
    pnlData && takeHomeUnits !== null ? savingsRate(takeHomeUnits, pnlData.netIncome) : null
  );
</script>

<svelte:head>
  <title>{meta.title} · Spendo</title>
  <meta name="description" content={meta.description} />
</svelte:head>

{#snippet savingsRateCard()}
  <KpiCard
    title="Savings rate"
    tone="result"
    result={rate}
    format={formatAllocPct}
    loading={!pnlData && (res.loading || dbBootstrapping.value)}
  >
    {#snippet icon()}
      <PiggyBank aria-hidden="true" class="size-4 text-muted-foreground" />
    {/snippet}
  </KpiCard>
{/snippet}

<BookGate title={meta.title} description={meta.description}>
  <div class="page-stack">
    <PageHeader title={meta.title} description={meta.description}>
      <DateRangePicker bind:value={range.value} {presets} defaultLabel="Select period" />
    </PageHeader>

    {#if !range.rangeValid}
      <ErrorCard
        message="Start date must not be after end date. Adjust the period to generate the report."
      />
    {/if}
    {#if !pnlData && (res.loading || dbBootstrapping.value || waitingPeriod) && range.rangeValid && !res.error}
      <PageSkeleton variant="pnl" />
    {:else}
      <!-- Net income KPI summary cards -->
      <DimWrapper active={res.loading} class={KPI_GRID[4]}>
        <!-- With taxes apart, take-home and its savings rate come first; the
             previous net income stays in the Spending section's last row. -->
        {#if splitTaxes && takeHomeUnits !== null}
          <KpiCard title="Take-home" value={fmt(clampZero(fromUnits(takeHomeUnits)))}>
            {#snippet icon()}
              <HandCoins aria-hidden="true" class="size-4 text-muted-foreground" />
            {/snippet}
          </KpiCard>
          {@render savingsRateCard()}
        {/if}
        <KpiCard
          title="Net income"
          tone="result"
          result={pnlData ? fromUnits(pnlData.netIncome) : null}
          loading={!pnlData && (res.loading || dbBootstrapping.value)}
        >
          {#snippet icon()}
            <ArrowLeftRight aria-hidden="true" class="size-4 text-muted-foreground" />
          {/snippet}
        </KpiCard>
        {#if !splitTaxes}
          {@render savingsRateCard()}
          <KpiCard
            title="Previous period"
            value={pnlData && prevNetIncome !== null ? fmt(fromUnits(prevNetIncome)) : EMPTY_DASH}
            loading={!pnlData && (res.loading || dbBootstrapping.value)}
          >
            {#snippet icon()}
              <History aria-hidden="true" class="size-4 text-muted-foreground" />
            {/snippet}
          </KpiCard>
        {/if}
        <KpiCard
          title="Difference"
          tone="result"
          result={pnlData && netVariance !== null && !isZeroVariance
            ? fromUnits(netVariance)
            : null}
          loading={!pnlData && (res.loading || dbBootstrapping.value)}
        >
          {#snippet icon()}
            {#if pnlData && netVariance !== null && !isZeroVariance}
              {#if netVariance >= 0}
                <TrendingUp aria-hidden="true" class="size-4 text-success" />
              {:else}
                <TrendingDown aria-hidden="true" class="size-4 text-destructive" />
              {/if}
            {:else}
              <TrendingUp aria-hidden="true" class="size-4 text-muted-foreground" />
            {/if}
          {/snippet}
        </KpiCard>
      </DimWrapper>
      {#if pnlData}
        <MissingFxWarning missing={pnlData.missingFx} reportCurrency={pnlData.reportCurrency} />
      {/if}
      {#if trendData}
        {#if trendError}
          <ErrorCard message={trendError} onRetry={() => trend.reload()} />
        {/if}
        <DimWrapper active={trendLoading}>
          <PnlTrend data={trendData} loading={false} {splitTaxes} />
        </DimWrapper>
      {:else if trendError}
        <ErrorCard message={trendError} onRetry={() => trend.reload()} />
      {:else}
        <PnlTrend data={[]} loading {splitTaxes} />
      {/if}

      <PnlTreetable
        loading={res.loading || dbBootstrapping.value}
        error={res.error}
        onRetry={() => res.reload()}
        {pnlData}
        bind:picked={section}
      />

      {#if pnlData && !res.error}
        <DimWrapper active={res.loading}>
          <p class="text-xs text-muted-foreground">
            Amounts converted to {pnlData.reportCurrency || 'report currency'} at month-end rates.
            {#if splitTaxes}
              Savings rate is net income as a share of take-home. Taxes count when they’re paid; the
              <a
                href={resolve('/reports/tax')}
                class="text-primary-text underline underline-offset-2 focus-visible:outline-2 focus-visible:outline-ring"
                >Tax summary</a
              > counts an annual return for the year before.
            {/if}
          </p>
        </DimWrapper>
      {/if}
    {/if}
  </div>
</BookGate>
