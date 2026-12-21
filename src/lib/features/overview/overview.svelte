<script lang="ts">
  import { KPI_GRID } from '$lib/components/shared/kpi-grid';
  import { resolve } from '$app/paths';
  import ArrowRight from '@lucide/svelte/icons/arrow-right';
  import Scale from '@lucide/svelte/icons/scale';
  import TrendingDown from '@lucide/svelte/icons/trending-down';
  import TrendingUp from '@lucide/svelte/icons/trending-up';
  import Wallet from '@lucide/svelte/icons/wallet';
  import PageHeader from '$lib/components/layout/page-header.svelte';
  import ChartSkeleton from '$lib/components/shared/chart-skeleton.svelte';
  import ErrorCard from '$lib/components/shared/error-card.svelte';
  import KpiCard from '$lib/components/shared/kpi-card.svelte';
  import TableSkeleton from '$lib/components/shared/table-skeleton.svelte';
  import EmptyBookPrompt from '$lib/components/shared/empty-book-prompt.svelte';
  import { Skeleton } from '$lib/components/ui/skeleton';
  import AccountsCard from '$lib/features/overview/accounts-card.svelte';
  import BudgetsAtRiskCard from '$lib/features/overview/budgets-at-risk-card.svelte';
  import UpcomingCard from '$lib/features/overview/upcoming-card.svelte';
  import TransactionTable from '$lib/features/transactions/transaction-table.svelte';
  import { PAGE_META } from '$lib/features/nav/page-meta';
  import { useAsyncData } from '$lib/hooks/use-async-data.svelte';
  import { dbSession } from '$lib/stores/db.svelte';
  import { navBadges } from '$lib/stores/nav.svelte';
  import { bookWritable } from '$lib/features/book/read-only';
  import { fetchNetWorthTrend, fetchPnlReport, fetchTransactions } from '$lib/tauri';
  import { today as sharedToday } from '$lib/utils/date-utils.svelte';
  import { modKeyLabel } from '$lib/utils/platform';
  import { kpiChange, previousMonthToDate } from '$lib/utils/kpi-change';
  import { fromUnits } from '$lib/utils/units';
  import { tooltip } from '$lib/attachments/tooltip';
  import {
    clampZero,
    formatDate,
    formatNumber,
    formatSessionCurrency as fmt,
    plural,
    sessionCurrency
  } from '$lib/utils/format.svelte';

  const meta = PAGE_META.overview;
  const modKey = modKeyLabel();
  const RECENT_COUNT = 8;
  const netWorthChartPromise = import('$lib/features/overview/net-worth-chart.svelte');
  const PILL_CLASS =
    'flex h-7 items-center gap-1.5 rounded-lg border border-border bg-card px-2.5 text-xs font-medium shadow-2xs transition-colors hover:bg-muted/60 focus-visible:ring-2 focus-visible:ring-ring focus-visible:outline-none';

  let today = $derived(sharedToday.value);
  let monthStart = $derived(`${today.slice(0, 7)}-01`);
  let year = $derived(Number(today.slice(0, 4)));

  // The month cards open their report for the same stretch (query-only suffix).
  let monthQuery = $derived(`?from=${monthStart}&to=${today}`);
  let pnlMonthHref = $derived(resolve('/reports/pnl') + monthQuery);
  let spendingMonthHref = $derived(resolve('/reports/spending') + monthQuery);

  let currency = $derived(sessionCurrency());
  let summary = $derived(dbSession.value?.summary ?? null);

  const month = useAsyncData({
    enabled: () => !!dbSession.value,
    cacheKey: () => `overview:month:${monthStart}:${today}`,
    fetch: () => {
      const prev = previousMonthToDate(today);
      return fetchPnlReport(monthStart, today, prev.from, prev.to);
    },
    label: 'We couldn’t load this month’s totals'
  });

  const netWorth = useAsyncData({
    enabled: () => !!dbSession.value,
    cacheKey: () => 'net-worth-trend',
    fetch: fetchNetWorthTrend,
    label: 'We couldn’t load that chart'
  });

  const recent = useAsyncData({
    enabled: () => !!dbSession.value,
    cacheKey: () => `transactions:1:${RECENT_COUNT}:date:desc:{}`,
    fetch: () => fetchTransactions(1, RECENT_COUNT, {}, 'date', 'desc'),
    label: 'We couldn’t load recent transactions'
  });

  // Reconciling is a write: a read-only book shows no pill. Due schedules
  // show in the Upcoming card, which leaves out Post there.
  let writable = $derived(bookWritable());
  let uncleared = $derived(writable ? navBadges.value.unclearedTransactions : 0);

  let monthLoading = $derived(month.loading && !month.data);

  // Month-over-month deltas: the month cards against the same days of last
  // month, net worth against the end of last month.
  const VS_PREVIOUS = 'vs last month';
  let monthChanges = $derived.by(() => {
    const m = month.data;
    if (!m) return null;
    return {
      income: kpiChange(fromUnits(m.totalIncome), fromUnits(m.totalIncomePrev), VS_PREVIOUS),
      spending: kpiChange(fromUnits(m.totalExpenses), fromUnits(m.totalExpensesPrev), VS_PREVIOUS),
      net: kpiChange(fromUnits(m.netIncome), fromUnits(m.netIncomePrev), VS_PREVIOUS)
    };
  });
  let netWorthChange = $derived.by(() => {
    const before = netWorth.data?.findLast((point) => point.date < monthStart);
    if (!summary || !before) return null;
    return kpiChange(summary.netWorth, before.netWorth, `since ${formatDate(before.date)}`);
  });
</script>

<div class="page-stack">
  <!-- Needs-attention pills sit in the header's action slot and only appear
       when there is something to do. -->
  <PageHeader title={meta.title}>
    {#if uncleared > 0}
      {@const hint = `Reconcile ${plural(uncleared, 'uncleared transaction')}`}
      <a href={resolve('/reconcile')} class={PILL_CLASS} aria-label={hint} {@attach tooltip(hint)}>
        <span aria-hidden="true" class="size-1.5 shrink-0 rounded-full bg-warning"></span>
        <span class="tabular-nums">{formatNumber(uncleared)} uncleared</span>
        <ArrowRight aria-hidden="true" class="size-3 text-muted-foreground" />
      </a>
    {/if}
  </PageHeader>

  {#if summary && summary.totalAccounts === 0}
    <EmptyBookPrompt />
  {:else}
    {#if month.error}
      <ErrorCard message={month.error} onRetry={() => month.reload()} />
    {/if}

    <div class={KPI_GRID[4]}>
      <KpiCard
        title="Net worth"
        value={summary ? fmt(clampZero(summary.netWorth)) : undefined}
        loading={!summary}
        href={resolve('/reports/balance-sheet')}
        linkLabel="Net worth, open the balance sheet"
        change={netWorthChange}
        reserveChange
      >
        {#snippet icon()}
          <Wallet aria-hidden="true" class="size-4 text-muted-foreground" />
        {/snippet}
      </KpiCard>
      <KpiCard
        title="Income this month"
        value={month.data ? fmt(clampZero(fromUnits(month.data.totalIncome))) : undefined}
        loading={monthLoading}
        href={pnlMonthHref}
        linkLabel="Income this month, open cash flow"
        change={monthChanges?.income}
        reserveChange
      >
        {#snippet icon()}
          <TrendingUp aria-hidden="true" class="size-4 text-muted-foreground" />
        {/snippet}
      </KpiCard>
      <KpiCard
        title="Spending this month"
        value={month.data ? fmt(clampZero(fromUnits(month.data.totalExpenses))) : undefined}
        loading={monthLoading}
        href={spendingMonthHref}
        linkLabel="Spending this month, open the spending report"
        change={monthChanges?.spending}
        positiveGood={false}
        reserveChange
      >
        {#snippet icon()}
          <TrendingDown aria-hidden="true" class="size-4 text-muted-foreground" />
        {/snippet}
      </KpiCard>
      <KpiCard
        title="Net this month"
        tone="result"
        result={month.data ? fromUnits(month.data.netIncome) : null}
        loading={monthLoading}
        href={pnlMonthHref}
        linkLabel="Net this month, open cash flow"
        change={monthChanges?.net}
        reserveChange
      >
        {#snippet icon()}
          <Scale aria-hidden="true" class="size-4 text-muted-foreground" />
        {/snippet}
      </KpiCard>
    </div>

    <div class="grid grid-cols-1 items-stretch gap-(--page-gap) @4xl:grid-cols-12">
      <div class="flex min-w-0 flex-col @4xl:col-span-8 [&>*]:flex-1">
        {#if netWorth.error && !netWorth.data}
          <ErrorCard message={netWorth.error} onRetry={() => netWorth.reload()} />
        {:else}
          {#await netWorthChartPromise}
            <ChartSkeleton withFilters filterCount={3} />
          {:then { default: NetWorthChart }}
            <NetWorthChart
              data={netWorth.data ?? []}
              loading={netWorth.loading && !netWorth.data}
            />
          {/await}
        {/if}
      </div>
      <div class="min-w-0 @4xl:col-span-4">
        <AccountsCard />
      </div>
    </div>

    <div class="grid grid-cols-1 items-stretch gap-(--page-gap) @3xl:grid-cols-2">
      <BudgetsAtRiskCard {year} />
      <UpcomingCard {today} />
    </div>

    <section class="flex flex-col gap-3" aria-labelledby="recent-heading">
      <div class="flex items-center justify-between gap-2">
        <h2 id="recent-heading" class="text-sm font-semibold tracking-tight">
          Recent transactions
        </h2>
        <a
          href={resolve('/transactions')}
          class="inline-flex items-center gap-1 text-xs font-medium text-primary-text underline-offset-2 hover:underline focus-visible:outline-2 focus-visible:outline-ring"
        >
          View all
          <ArrowRight aria-hidden="true" class="size-3" />
        </a>
      </div>
      {#if recent.loading && !recent.data}
        <TableSkeleton cols={4} rows={RECENT_COUNT} />
        <Skeleton class="h-4 w-48" />
      {:else if recent.error && !recent.data}
        <ErrorCard message={recent.error} onRetry={() => recent.reload()} />
      {:else if recent.data && recent.data.transactions.length > 0}
        <TransactionTable
          transactions={recent.data.transactions}
          {currency}
          visibleColumns={['date', 'payee', 'amount']}
        />
        <p class="text-xs text-muted-foreground">
          Showing the latest {Math.min(RECENT_COUNT, recent.data.total)} of {plural(
            recent.data.total,
            'transaction'
          )}
        </p>
      {:else if recent.data}
        <p class="text-sm text-muted-foreground">
          {#if writable}
            No transactions yet. Add one with New transaction in the sidebar, or press {modKey}+K.
          {:else}
            No transactions yet.
          {/if}
        </p>
      {/if}
    </section>
  {/if}
</div>
