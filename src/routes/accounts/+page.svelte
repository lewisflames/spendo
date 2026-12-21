<script lang="ts">
  import ChevronsDownUp from '@lucide/svelte/icons/chevrons-down-up';
  import ChevronsUpDown from '@lucide/svelte/icons/chevrons-up-down';
  import Landmark from '@lucide/svelte/icons/landmark';
  import Plus from '@lucide/svelte/icons/plus';
  import { Button } from '$lib/components/ui/button';
  import PageHeader from '$lib/components/layout/page-header.svelte';
  import WriteButton from '$lib/components/shared/write-button.svelte';
  import BookGate from '$lib/components/shared/book-gate.svelte';
  import DimWrapper from '$lib/components/shared/dim-wrapper.svelte';
  import EmptyState from '$lib/components/shared/empty-state.svelte';
  import ErrorCard from '$lib/components/shared/error-card.svelte';
  import FilterBar from '$lib/components/shared/filter-bar.svelte';
  import FilterClearButton from '$lib/components/shared/filter-clear-button.svelte';
  import FilteredEmptyState from '$lib/components/shared/filtered-empty-state.svelte';
  import { SearchInput } from '$lib/components/shared/search-input';
  import TableSkeleton from '$lib/components/shared/table-skeleton.svelte';
  import ToolbarSkeleton from '$lib/components/shared/toolbar-skeleton.svelte';
  import AccountTreeTable from '$lib/features/accounts/account-tree-table.svelte';
  import {
    buildAccountSections,
    parentGuids,
    periodTotals,
    visibleAccountRows
  } from '$lib/features/accounts/account-tree';
  import { openAccountDialog } from '$lib/features/accounts/account-dialog-state.svelte';
  import { PAGE_META } from '$lib/features/nav/page-meta';
  import { useAsyncData } from '$lib/hooks/use-async-data.svelte';
  import { useDebouncedSearch } from '$lib/hooks/use-debounced-search.svelte';
  import { debouncedSearchParam, useUrlParams } from '$lib/hooks/use-url-params.svelte';
  import { isStringArray, usePersistedState } from '$lib/hooks/use-persisted-state.svelte';
  import {
    bookSettings,
    bookSettingsLoaded,
    loadBookSettings
  } from '$lib/stores/book-settings.svelte';
  import { dbBootstrapping, dbSession } from '$lib/stores/db.svelte';
  import { fetchAccounts, fetchPnlReport } from '$lib/tauri';
  import { getPnlPeriodRange, todayStr } from '$lib/utils/date-utils.svelte';
  import { plural } from '$lib/utils/format.svelte';

  const meta = PAGE_META.accounts;

  let searchInput = $state('');
  let search = useDebouncedSearch(() => searchInput);

  useUrlParams([
    debouncedSearchParam(
      'q',
      () => search.value || null,
      (v) => {
        searchInput = v;
        search.set(v);
      }
    )
  ]);

  const res = useAsyncData({
    enabled: () => !!dbSession.value,
    cacheKey: () => 'accounts',
    fetch: fetchAccounts,
    label: 'We couldn’t load your accounts'
  });

  // Income and expenses show this (fiscal) year, as the Cash flow report counts it.
  const period = useAsyncData({
    enabled: () => !!dbSession.value,
    cacheKey: () =>
      bookSettingsLoaded.value
        ? `accounts:period:${bookSettings.value.fiscalYearStartMonth}`
        : null,
    fetch: async () => {
      const settings = await loadBookSettings();
      const { start, end } = getPnlPeriodRange('this_year', settings.fiscalYearStartMonth);
      const report = await fetchPnlReport(start.toString(), end.toString());
      return periodTotals(report, todayStr());
    },
    label: 'We couldn’t load this year’s income and expenses'
  });

  const expandedStore = usePersistedState<string[]>('tree:accounts', [], isStringArray);
  let expanded = $derived(new Set(expandedStore.value));

  let sections = $derived(res.data ? buildAccountSections(res.data, period.data) : []);
  let allParents = $derived(sections.flatMap((s) => parentGuids(s.roots)));
  let allExpanded = $derived(allParents.length > 0 && allParents.every((g) => expanded.has(g)));
  let renderedSections = $derived(
    sections
      .map((section) => ({
        section,
        rows: visibleAccountRows(section.roots, expanded, search.value, section.periodAmounts)
      }))
      .filter((entry) => entry.rows.length > 0)
  );
  let hasMatches = $derived(renderedSections.length > 0);

  function toggle(guid: string) {
    const current = expandedStore.value;
    expandedStore.value = current.includes(guid)
      ? current.filter((g) => g !== guid)
      : [...current, guid];
  }

  function clearSearch() {
    searchInput = '';
    search.set('');
  }
</script>

<svelte:head>
  <title>{meta.title} · Spendo</title>
  <meta name="description" content={meta.description} />
</svelte:head>

<BookGate title={meta.title} description={meta.description}>
  <div class="page-stack">
    <PageHeader
      title={meta.title}
      description={res.data
        ? `${meta.description} · ${plural(res.data.totalAccounts, 'account')}`
        : meta.description}
    >
      {#if dbSession.value}
        <WriteButton onclick={openAccountDialog}>
          <Plus aria-hidden="true" class="size-4" />
          New account
        </WriteButton>
      {/if}
    </PageHeader>

    {#if (res.loading || dbBootstrapping.value) && !res.data}
      <ToolbarSkeleton />
      <TableSkeleton cols={3} rows={8} />
    {:else if res.data}
      {#if res.error}
        <ErrorCard message={res.error} onRetry={() => res.reload()} />
      {/if}
      {#if period.error}
        <ErrorCard message={period.error} onRetry={() => period.reload()} />
      {/if}
      {#if sections.length === 0}
        <EmptyState
          card
          title="No accounts yet"
          description="Add your bank, card and spending accounts to get started."
        >
          {#snippet icon()}
            <Landmark aria-hidden="true" class="text-muted-foreground" />
          {/snippet}
          {#snippet action()}
            <WriteButton onclick={openAccountDialog}>
              <Plus aria-hidden="true" class="size-4" />
              New account
            </WriteButton>
          {/snippet}
        </EmptyState>
      {:else}
        <FilterBar>
          <SearchInput
            id="accounts-search"
            label="Search accounts"
            placeholder="Search accounts…"
            bind:value={searchInput}
            class="grow basis-48"
          />
          {#if search.value}
            <FilterClearButton onclick={clearSearch} />
          {/if}
          {#snippet extra()}
            <Button
              variant="outline"
              disabled={!!search.value || allParents.length === 0}
              onclick={() => (expandedStore.value = allExpanded ? [] : allParents)}
            >
              {#if allExpanded}
                <ChevronsDownUp aria-hidden="true" class="size-4" />
                Collapse all
              {:else}
                <ChevronsUpDown aria-hidden="true" class="size-4" />
                Expand all
              {/if}
            </Button>
          {/snippet}
        </FilterBar>

        {#if hasMatches}
          <DimWrapper active={res.loading || period.loading}>
            <AccountTreeTable
              sections={renderedSections}
              query={search.value}
              reportCurrency={res.data.reportCurrency}
              onToggle={toggle}
            />
          </DimWrapper>
        {:else}
          <FilteredEmptyState title="No matching accounts" onClear={clearSearch} />
        {/if}
      {/if}
    {:else if res.error}
      <ErrorCard message={res.error} onRetry={() => res.reload()} />
    {/if}
  </div>
</BookGate>
