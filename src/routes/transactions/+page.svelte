<script lang="ts">
  import { untrack } from 'svelte';
  import ErrorCard from '$lib/components/shared/error-card.svelte';
  import DimWrapper from '$lib/components/shared/dim-wrapper.svelte';
  import { fetchTransactions, type BulkAction, type BulkEditResult } from '$lib/tauri';
  import {
    loadAccountList,
    loadPayees,
    loadTags,
    pickerAccountsCache
  } from '$lib/stores/catalog.svelte';
  import { dbBootstrapping, dbSession } from '$lib/stores/db.svelte';
  import { appSettings, applyPageSize } from '$lib/stores/settings.svelte';
  import TransactionFilters from '$lib/features/transactions/transaction-filters.svelte';
  import TransactionTable, {
    TRANSACTION_COLUMNS,
    TRANSACTION_DEFAULT_COLUMNS
  } from '$lib/features/transactions/transaction-table.svelte';
  import TransactionHeatmap from '$lib/features/transactions/transaction-heatmap.svelte';
  import BulkEditBar from '$lib/features/transactions/bulk-edit-bar.svelte';
  import BulkEditDialog from '$lib/features/transactions/bulk-edit-dialog.svelte';
  import { bulkResultMessage } from '$lib/features/transactions/bulk-edit';
  import { useBulkSelection } from '$lib/features/transactions/use-bulk-selection.svelte';
  import { toast } from '$lib/components/ui/sonner';
  import { toastUndoable } from '$lib/features/undo/undo-actions';
  import Activity from '@lucide/svelte/icons/activity';
  import Plus from '@lucide/svelte/icons/plus';
  import ArrowLeftRight from '@lucide/svelte/icons/arrow-left-right';
  import { resolve } from '$app/paths';
  import { Button } from '$lib/components/ui/button';
  import { PaginationNav } from '$lib/components/shared/pagination-nav';
  import PageHeader from '$lib/components/layout/page-header.svelte';
  import PageSkeleton from '$lib/components/shared/page-skeleton.svelte';
  import WriteButton from '$lib/components/shared/write-button.svelte';
  import { bookWritable } from '$lib/features/book/read-only';
  import BookGate from '$lib/components/shared/book-gate.svelte';
  import EmptyState from '$lib/components/shared/empty-state.svelte';
  import EmptyBookPrompt from '$lib/components/shared/empty-book-prompt.svelte';
  import FilteredEmptyState from '$lib/components/shared/filtered-empty-state.svelte';
  import { ColumnsMenu } from '$lib/components/shared/columns-menu';
  import { tooltip } from '$lib/attachments/tooltip';
  import { cn } from '$lib/utils';
  import { useDebouncedSearch } from '$lib/hooks/use-debounced-search.svelte';
  import { isBoolean, usePersistedState } from '$lib/hooks/use-persisted-state.svelte';
  import {
    useUrlParams,
    pageParam,
    debouncedSearchParam,
    dateParam,
    guidParam
  } from '$lib/hooks/use-url-params.svelte';
  import { useAsyncData } from '$lib/hooks/use-async-data.svelte';
  import { useColumnVisibility } from '$lib/hooks/use-column-visibility.svelte';
  import { useResetPageOnChange } from '$lib/hooks/use-page-reset.svelte';
  import { useTableSort } from '$lib/hooks/use-table-sort.svelte';
  import { plural, sessionCurrency } from '$lib/utils/format.svelte';
  import { PAGE_META } from '$lib/features/nav/page-meta';
  import type { TransactionColumnId } from '$lib/features/transactions/transaction-table.svelte';

  const meta = PAGE_META.transactions;

  let pageSize = $derived(appSettings.value.pageSize);

  let page = $state(1);
  // Explicit page changes bump `pageSeq`; clamping `page` to a fetched result's
  // page updates the UI and URL without triggering a redundant refetch.
  let pageSeq = $state(0);

  function setPage(next: number) {
    if (next === page) return;
    page = next;
    pageSeq += 1;
  }

  const sort = useTableSort<'date' | 'description' | 'amount'>(
    { sortBy: 'date', sortDir: 'desc' },
    ['date', 'amount']
  );
  let sortBy = $derived(sort.sortBy);
  let sortDir = $derived(sort.sortDir);

  let searchInput = $state('');
  let dateFrom = $state('');
  let dateTo = $state('');
  let tagGuid = $state('');
  let payeeGuid = $state('');
  let accountGuid = $state('');
  let categoryGuid = $state('');

  let search = useDebouncedSearch(() => searchInput);

  /** Clear filters, from the toolbar or the empty state; commits the empty search at once. */
  function clearFilters() {
    searchInput = '';
    search.set('');
    dateFrom = '';
    dateTo = '';
    tagGuid = '';
    payeeGuid = '';
    accountGuid = '';
    categoryGuid = '';
  }

  const cols = useColumnVisibility<TransactionColumnId>(
    TRANSACTION_DEFAULT_COLUMNS,
    'cols:transactions'
  );
  let visibleColumns = $derived(cols.visibleColumns);

  // Don’t leave an invisible sort in effect: prefer the still-visible date,
  // else the always-visible description.
  const SORT_FALLBACKS = ['date', 'description', 'amount'] as const;
  function handleHideColumn(id: TransactionColumnId) {
    if (id !== sortBy) return;
    const next = SORT_FALLBACKS.find(
      (key) => key !== id && (key === 'description' || cols.isVisible(key))
    );
    sort.toggle(next ?? 'description');
  }

  useUrlParams([
    pageParam('page', () => page, setPage),
    debouncedSearchParam(
      'q',
      () => search.value || null,
      (v) => {
        searchInput = v;
        search.set(v);
      }
    ),
    dateParam(
      'from',
      () => dateFrom || null,
      (v) => (dateFrom = v ?? '')
    ),
    dateParam(
      'to',
      () => dateTo || null,
      (v) => (dateTo = v ?? '')
    ),
    // Tag pages and badges link here with `?tag=<guid>`, payee cells and
    // Settings with `?payee=<guid>`. Account and category take in sub-accounts.
    guidParam(
      'tag',
      () => tagGuid,
      (v) => (tagGuid = v)
    ),
    guidParam(
      'payee',
      () => payeeGuid,
      (v) => (payeeGuid = v)
    ),
    guidParam(
      'account',
      () => accountGuid,
      (v) => (accountGuid = v)
    ),
    guidParam(
      'category',
      () => categoryGuid,
      (v) => (categoryGuid = v)
    )
  ]);

  let filters = $derived({
    ...(search.value ? { search: search.value } : {}),
    ...(dateFrom ? { dateFrom } : {}),
    ...(dateTo ? { dateTo } : {}),
    ...(tagGuid ? { tagGuid } : {}),
    ...(payeeGuid ? { payeeGuid } : {}),
    ...(accountGuid ? { accountGuid } : {}),
    ...(categoryGuid ? { categoryGuid } : {})
  });

  let currency = $derived(sessionCurrency());

  // Reset to page 1 whenever the query shape changes. Runs before the fetch
  // effect in the same flush, so the fetch sees the reset page immediately.
  useResetPageOnChange(
    () => JSON.stringify({ filters, sortBy, sortDir }),
    () => {
      page = 1;
    }
  );

  const res = useAsyncData({
    enabled: () => !!dbSession.value,
    cacheKey: () => {
      void pageSeq;
      return `transactions:${untrack(() => page)}:${pageSize}:${sortBy}:${sortDir}:${JSON.stringify(filters)}`;
    },
    fetch: async () => {
      void pageSeq;
      const requested = untrack(() => page);
      let r = await fetchTransactions(requested, pageSize, filters, sortBy, sortDir);
      if (r.page !== requested) {
        // Backend already clamped the out-of-range page and returned its rows.
        page = r.page;
      } else if (requested > r.totalPages) {
        // Unclamped fallback: snap back to the last valid page without
        // re-triggering the effect.
        page = r.totalPages;
        r = await fetchTransactions(r.totalPages, pageSize, filters, sortBy, sortDir);
      }
      return r;
    },
    label: 'We couldn’t load your transactions'
  });

  // Tags for the filter and the bulk dialog; refreshed via book-mutated after writes.
  const tagsRes = useAsyncData({
    enabled: () => !!dbSession.value,
    cacheKey: () => 'catalog:tags',
    fetch: loadTags,
    label: 'We couldn’t load your tags'
  });
  let allTags = $derived(tagsRes.data ?? []);

  let rows = $derived(res.data?.transactions ?? []);
  let total = $derived(res.data?.total ?? 0);
  // Selecting only leads to bulk edits, so a read-only book offers neither.
  let writable = $derived(bookWritable());

  const bulk = useBulkSelection({
    getRows: () => rows,
    getTotal: () => total,
    getFilters: () => filters
  });

  // Payees are only needed when filtering by a payee chip or opening Bulk edit.
  const payeesRes = useAsyncData({
    enabled: () => !!dbSession.value && (payeeGuid !== '' || bulk.bulkOpen),
    cacheKey: () => (payeeGuid !== '' || bulk.bulkOpen ? 'catalog:payees' : null),
    fetch: loadPayees,
    label: 'We couldn’t load your payees'
  });
  let allPayees = $derived(payeesRes.data ?? []);

  // Accounts for the account and category filters and the bulk dialog.
  useAsyncData({
    enabled: () => !!dbSession.value,
    cacheKey: () => 'catalog:accounts',
    fetch: loadAccountList,
    label: 'We couldn’t load your accounts'
  });
  let pickerAccounts = $derived(pickerAccountsCache.value);

  // Starts collapsed so the list opens near the top of the page; expanding is
  // remembered per viewer and skips the full-scan heatmap query while closed.
  const heatmapCollapsed = usePersistedState('heatmap:collapsed', true, isBoolean);

  function handleBulkDone(kind: BulkAction['kind'], result: BulkEditResult) {
    const message = bulkResultMessage(kind, result);
    if (result.changed > 0) toastUndoable(message, result.undo);
    else toast.info(message);
    bulk.clear();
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
        ? `${meta.description} · ${plural(res.data.total, 'transaction')}`
        : meta.description}
    >
      <Button
        variant="outline"
        size="sm"
        class={cn(
          'text-xs',
          heatmapCollapsed.value
            ? 'bg-card'
            : 'border-primary/25 bg-primary-soft text-primary-text hover:bg-primary-soft hover:text-primary-text dark:border-primary/30 dark:bg-primary-soft dark:hover:bg-primary-soft'
        )}
        aria-expanded={!heatmapCollapsed.value}
        aria-controls="txn-activity-heatmap"
        aria-label={heatmapCollapsed.value ? 'Show activity' : 'Hide activity'}
        {@attach tooltip(heatmapCollapsed.value ? 'Show activity' : 'Hide activity')}
        onclick={() => (heatmapCollapsed.value = !heatmapCollapsed.value)}
      >
        <Activity
          aria-hidden="true"
          class={cn(
            'size-3.5',
            heatmapCollapsed.value ? 'text-muted-foreground' : 'text-primary-text'
          )}
        />
        <span>Activity</span>
      </Button>
      {#if dbSession.value}
        <WriteButton size="sm" href={resolve('/transactions/new')}>
          <Plus aria-hidden="true" class="size-3.5" />
          New transaction
        </WriteButton>
      {/if}
    </PageHeader>

    <TransactionFilters
      bind:search={searchInput}
      bind:dateFrom
      bind:dateTo
      bind:tagGuid
      tags={allTags}
      bind:payeeGuid
      payees={allPayees}
      bind:accountGuid
      bind:categoryGuid
      accounts={pickerAccounts}
      onClear={clearFilters}
    >
      {#snippet extra()}
        <ColumnsMenu columns={TRANSACTION_COLUMNS} {cols} onHide={handleHideColumn} />
      {/snippet}
    </TransactionFilters>

    {#if !heatmapCollapsed.value}
      <TransactionHeatmap id="txn-activity-heatmap" {filters} />
    {/if}

    {#if (res.loading || dbBootstrapping.value) && !res.data}
      <!-- Pagination placeholder holds its height so nothing jumps on first load. -->
      <PageSkeleton variant="transactions" />
    {:else if res.data}
      {#if res.error}
        <ErrorCard message={res.error} onRetry={() => res.reload()} />
      {/if}
      {#if res.data.transactions.length === 0}
        {@const isFiltered = Object.keys(filters).length > 0}
        {#if isFiltered}
          <FilteredEmptyState title="No matching transactions" onClear={clearFilters} />
        {:else if dbSession.value?.summary.totalAccounts === 0}
          <EmptyBookPrompt />
        {:else}
          <EmptyState
            card
            title="No transactions yet"
            description="Record your first one. It takes a few seconds."
          >
            {#snippet icon()}
              <ArrowLeftRight aria-hidden="true" class="text-muted-foreground" />
            {/snippet}
            {#snippet action()}
              <WriteButton href={resolve('/transactions/new')}>
                <Plus aria-hidden="true" class="size-4" />
                New transaction
              </WriteButton>
            {/snippet}
          </EmptyState>
        {/if}
      {:else}
        <!-- Keep the previous table visible (dimmed) during refetches so the
             page doesn’t jump and pagination stays in place. -->
        <DimWrapper active={res.loading} class="flex flex-col gap-4">
          <TransactionTable
            transactions={res.data.transactions}
            {currency}
            {sortBy}
            {sortDir}
            onSort={sort.toggle}
            {visibleColumns}
            selected={writable ? bulk.selected : null}
            onToggle={bulk.toggleRow}
            onToggleAll={bulk.togglePage}
            onRangeSelect={bulk.selectRange}
          />
          <PaginationNav
            bind:page={() => page, setPage}
            totalPages={res.data.totalPages}
            totalItems={res.data.total}
            pageSize={appSettings.value.pageSize}
            onPageSizeChange={(size) => applyPageSize(size, setPage)}
          />
        </DimWrapper>
        <!-- Below the table and sticky to the viewport bottom: showing it never
             pushes the rows the user is clicking. -->
        {#if bulk.hasSelection && writable}
          <BulkEditBar
            count={bulk.selected.size}
            {total}
            pageFullySelected={bulk.pageFullySelected}
            allMatching={bulk.allMatching}
            onSelectAllMatching={() => (bulk.allMatching = true)}
            onClear={bulk.clear}
            onAction={bulk.open}
          />
        {/if}
      {/if}
    {:else if res.error}
      <ErrorCard message={res.error} onRetry={() => res.reload()} />
    {/if}
  </div>
</BookGate>

{#if bulk.bulkOpen}
  <BulkEditDialog
    bind:open={bulk.bulkOpen}
    kind={bulk.bulkKind}
    target={bulk.target}
    count={bulk.count}
    accounts={pickerAccounts}
    selectionAccountGuids={bulk.selectionAccountGuids}
    anySource={bulk.allMatching}
    defaultDescription={bulk.sharedDescription}
    selectionTagList={bulk.selectionTagList}
    {allTags}
    defaultPayee={bulk.defaultPayee}
    {allPayees}
    onDone={handleBulkDone}
  />
{/if}
