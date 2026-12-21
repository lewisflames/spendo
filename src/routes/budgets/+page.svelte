<script lang="ts">
  import { KPI_GRID } from '$lib/components/shared/kpi-grid';
  import { PAGE_META } from '$lib/features/nav/page-meta';
  import { SearchInput } from '$lib/components/shared/search-input';
  import FilterBar from '$lib/components/shared/filter-bar.svelte';
  import FilterClearButton from '$lib/components/shared/filter-clear-button.svelte';
  import { dbSession } from '$lib/stores/db.svelte';
  import {
    sessionCurrency,
    formatSessionCurrency,
    clampZero,
    plural,
    yearOf
  } from '$lib/utils/format.svelte';
  import { fetchBudgetVsActual, fetchBudgetDateRange } from '$lib/tauri';
  import type { BudgetActualRow } from '$lib/tauri';
  import { loadAccountList } from '$lib/stores/catalog.svelte';
  import { fromUnits, sumUnits, type Units } from '$lib/utils/units';
  import { openBudget } from '$lib/utils/navigation';
  import { useUrlParams, yearParam, debouncedSearchParam } from '$lib/hooks/use-url-params.svelte';
  import { useDebouncedSearch } from '$lib/hooks/use-debounced-search.svelte';
  import { useAsyncData } from '$lib/hooks/use-async-data.svelte';
  import Plus from '@lucide/svelte/icons/plus';
  import PiggyBank from '@lucide/svelte/icons/piggy-bank';
  import Wallet from '@lucide/svelte/icons/wallet';
  import TrendingDown from '@lucide/svelte/icons/trending-down';
  import { toast } from '$lib/components/ui/sonner';
  import WriteButton from '$lib/components/shared/write-button.svelte';
  import BookGate from '$lib/components/shared/book-gate.svelte';
  import PageHeader from '$lib/components/layout/page-header.svelte';
  import KpiCard from '$lib/components/shared/kpi-card.svelte';
  import PageSkeleton from '$lib/components/shared/page-skeleton.svelte';
  import BudgetYearDialog from '$lib/features/budgets/budget-year-dialog.svelte';
  import BudgetYearStepper from '$lib/features/budgets/budget-year-stepper.svelte';
  import { accountPathMap, clampYear } from '$lib/features/budgets/budget-utils';
  import { useBudgetYear } from '$lib/hooks/use-budget-year.svelte';
  import DimWrapper from '$lib/components/shared/dim-wrapper.svelte';
  import ErrorCard from '$lib/components/shared/error-card.svelte';
  import { ColumnsMenu } from '$lib/components/shared/columns-menu';
  import { useColumnVisibility } from '$lib/hooks/use-column-visibility.svelte';
  import BudgetsTable, {
    BUDGET_COLUMNS,
    BUDGET_DEFAULT_COLUMNS
  } from '$lib/features/budgets/budgets-table.svelte';

  const meta = PAGE_META.budgets;

  const budgetCols = useColumnVisibility(BUDGET_DEFAULT_COLUMNS, 'cols:budgets');

  let showAddDialog = $state(false);

  let searchInput = $state('');
  let search = useDebouncedSearch(() => searchInput);

  // Instantiated before the URL restore below (which reads the selection);
  // seed the initial year from the session's date bounds so historical books
  // don't fetch the current year and then immediately double-fetch after clamp.
  const by = useBudgetYear(() => dateRange);
  const seededYear = (() => {
    const currentYear = new Date().getFullYear();
    const summary = dbSession.value?.summary;
    if (!summary) return String(currentYear);
    const minYear = summary.earliestDate ? yearOf(summary.earliestDate) : null;
    // Match `fetch_budget_date_range_inner`: the upper bound never drops below
    // the current year so a new year before its first transaction still opens
    // on the current year instead of stranding the user in the previous year.
    const maxYear = summary.latestDate
      ? Math.max(yearOf(summary.latestDate), currentYear)
      : currentYear;
    return String(clampYear(currentYear, minYear, maxYear));
  })();
  by.yearSel = seededYear;

  // URL params are applied before the fetch is set up so the first load
  // already uses values from the URL.
  useUrlParams([
    yearParam(
      'year',
      () => by.yearSel,
      (v) => (by.yearSel = v),
      1900,
      2200,
      seededYear
    ),
    debouncedSearchParam(
      'q',
      () => search.value || null,
      (v) => {
        searchInput = v;
        search.set(v);
      }
    )
  ]);

  const metaRes = useAsyncData({
    enabled: () => !!dbSession.value,
    cacheKey: () => 'budgets:meta',
    fetch: async () => {
      const [accounts, range] = await Promise.all([loadAccountList(), fetchBudgetDateRange()]);
      return { accounts, range };
    },
    // Keep the selection within the transaction date range once the range
    // (and the URL-driven selection) is known.
    onSuccess: () => by.clampSelection(),
    label: 'We couldn’t load your accounts'
  });

  const res = useAsyncData({
    enabled: () => !!dbSession.value,
    cacheKey: () => `budgets:${by.year}`,
    fetch: () => fetchBudgetVsActual(by.year),
    label: 'We couldn’t load your budgets'
  });

  // Only accounts with a budget for the selected year are listed.
  let rows = $derived(res.data ?? null);
  let accountsData = $derived(metaRes.data?.accounts ?? null);
  let dateRange = $derived(metaRes.data?.range ?? null);

  let formError = $state<string | null>(null);
  // Dim during refetches only; the initial load shows the skeleton instead.
  let yearLoading = $derived(res.loading && res.data !== null);

  // Exact sums, turned into decimals once for the KPI cards.
  const total = (pick: (row: BudgetActualRow) => Units) =>
    fromUnits(sumUnits((rows ?? []).map(pick)));
  let totalEffective = $derived(total((r) => r.effectiveTotal));
  let totalSpent = $derived(total((r) => r.actualAmount));
  let totalRemaining = $derived(total((r) => r.remaining));

  let accountPaths = $derived(accountPathMap(accountsData?.trees));

  let filteredRows = $derived.by(() => {
    if (!rows) return [];
    return rows
      .filter((r) => {
        if (!search.value) return true;
        const path = accountPaths[r.accountGuid]?.join(' ') ?? r.accountName;
        return path.toLowerCase().includes(search.value.toLowerCase());
      })
      .sort((a, b) => a.accountName.localeCompare(b.accountName));
  });

  let hasBudgets = $derived(rows !== null && rows.length > 0);

  function handleSaveSuccess(accountGuid: string, createdYear: number) {
    formError = null;
    toast.success('Budget saved');
    void openBudget(accountGuid, createdYear);
  }

  let currency = $derived(sessionCurrency());
  const fmt = formatSessionCurrency;
</script>

<svelte:head>
  <title>{meta.title} · Spendo</title>
  <meta name="description" content={meta.description} />
</svelte:head>

<BookGate title={meta.title} description={meta.description}>
  <div class="page-stack">
    <PageHeader
      title={meta.title}
      description={rows !== null
        ? `${meta.description} · ${plural(rows.length, 'budget')}`
        : meta.description}
    >
      <BudgetYearStepper
        bind:yearSel={by.yearSel}
        yearOptions={by.yearOptions}
        atMin={by.atMin}
        atMax={by.atMax}
        onPrev={() => by.shiftYear(-1)}
        onNext={() => by.shiftYear(1)}
      />
      {#if dbSession.value}
        <WriteButton
          onclick={() => {
            showAddDialog = true;
          }}
        >
          <Plus aria-hidden="true" class="size-4" />
          New budget
        </WriteButton>
      {/if}
    </PageHeader>

    {#if formError}
      <ErrorCard message={formError} />
    {/if}
    {#if metaRes.error}
      <ErrorCard message={metaRes.error} onRetry={() => metaRes.reload()} />
    {/if}
    {#if res.error}
      <ErrorCard message={res.error} onRetry={() => res.reload()} />
    {/if}

    <!-- KPI summary cards -->
    {#if rows === null && !res.error}
      <PageSkeleton variant="budgets" />
    {:else if rows !== null}
      <DimWrapper active={yearLoading} class={KPI_GRID[3]}>
        <KpiCard title="Effective budget" value={fmt(clampZero(totalEffective))}>
          {#snippet icon()}
            <Wallet aria-hidden="true" class="size-4 text-muted-foreground" />
          {/snippet}
        </KpiCard>
        <KpiCard title="Spent" value={fmt(clampZero(totalSpent))}>
          {#snippet icon()}
            <TrendingDown aria-hidden="true" class="size-4 text-muted-foreground" />
          {/snippet}
        </KpiCard>
        <KpiCard title="Remaining" tone="result" result={totalRemaining}>
          {#snippet icon()}
            <PiggyBank aria-hidden="true" class="size-4 text-muted-foreground" />
          {/snippet}
        </KpiCard>
      </DimWrapper>
    {/if}

    {#if rows !== null && rows.length > 0}
      <FilterBar>
        {#snippet extra()}
          <ColumnsMenu columns={BUDGET_COLUMNS} cols={budgetCols} />
        {/snippet}
        <SearchInput
          id="budgets-search"
          label="Search budgets"
          placeholder="Search budgets…"
          bind:value={searchInput}
          class="grow basis-48"
        />
        {#if search.value}
          <FilterClearButton
            onclick={() => {
              searchInput = '';
              search.set('');
            }}
          />
        {/if}
      </FilterBar>
    {/if}

    {#if rows !== null}
      <DimWrapper active={yearLoading}>
        <BudgetsTable
          rows={rows !== null ? filteredRows : null}
          {hasBudgets}
          {currency}
          year={by.year}
          cols={budgetCols}
          onAddClick={() => {
            showAddDialog = true;
          }}
          onClearSearch={() => {
            searchInput = '';
            search.set('');
          }}
        />
      </DimWrapper>
    {/if}
  </div>
</BookGate>

<BudgetYearDialog
  bind:open={showAddDialog}
  {accountsData}
  {currency}
  {dateRange}
  initialYear={by.year}
  onSave={handleSaveSuccess}
  onError={(msg) => (formError = msg)}
/>
