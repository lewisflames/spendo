<script lang="ts">
  import { PAGE_META } from '$lib/features/nav/page-meta';
  import Plus from '@lucide/svelte/icons/plus';
  import Scale from '@lucide/svelte/icons/scale';
  import { dbSession, dbBootstrapping } from '$lib/stores/db.svelte';
  import { fetchAccounts, fetchReconcileSummaries } from '$lib/tauri';
  import { plural } from '$lib/utils/format.svelte';
  import WriteButton from '$lib/components/shared/write-button.svelte';
  import BookGate from '$lib/components/shared/book-gate.svelte';
  import PageHeader from '$lib/components/layout/page-header.svelte';
  import PageSkeleton from '$lib/components/shared/page-skeleton.svelte';
  import ErrorCard from '$lib/components/shared/error-card.svelte';
  import DimWrapper from '$lib/components/shared/dim-wrapper.svelte';
  import EmptyState from '$lib/components/shared/empty-state.svelte';
  import FilteredEmptyState from '$lib/components/shared/filtered-empty-state.svelte';
  import { FilterToolbar } from '$lib/components/shared/filter-toolbar';
  import { useDebouncedSearch } from '$lib/hooks/use-debounced-search.svelte';
  import { useUrlParams, debouncedSearchParam } from '$lib/hooks/use-url-params.svelte';
  import { useAsyncData } from '$lib/hooks/use-async-data.svelte';
  import ReconcileAccountTable from '$lib/features/reconcile/reconcile-account-table.svelte';
  import { flattenReconcilableAccounts } from '$lib/features/reconcile/reconcile-accounts';
  import { openAccountDialog } from '$lib/features/accounts/account-dialog-state.svelte';
  import { accountTypeLabel } from '$lib/features/accounts/account-types';

  const meta = PAGE_META.reconcile;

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
    cacheKey: () => 'reconcile:index',
    fetch: async () => {
      const [accounts, summaries] = await Promise.all([fetchAccounts(), fetchReconcileSummaries()]);
      return { accounts, summaries };
    },
    label: 'We couldn’t load your accounts'
  });

  let rows = $derived(
    flattenReconcilableAccounts(res.data?.accounts.trees, res.data?.summaries ?? [])
  );
  let filtered = $derived.by(() => {
    const q = search.value.trim().toLowerCase();
    if (!q) return rows;
    return rows.filter(
      (r) =>
        r.label.toLowerCase().includes(q) ||
        accountTypeLabel(r.accountType).toLowerCase().includes(q) ||
        (r.code?.toLowerCase().includes(q) ?? false)
    );
  });
  // Accounts with something to do (or saved progress) — the rest are quiet.
  let attentionCount = $derived(
    filtered.filter((r) => r.stats.unreconciledCount > 0 || r.stats.clearedCount > 0).length
  );

  let description = $derived.by(() => {
    if (!res.data) return meta.description;
    const base = `${meta.description} · ${plural(filtered.length, 'account')} you can reconcile`;
    if (search.value || attentionCount === 0) return base;
    return `${base} · ${plural(attentionCount, 'account')} needing attention`;
  });
</script>

<svelte:head>
  <title>{meta.title} · Spendo</title>
  <meta name="description" content={meta.description} />
</svelte:head>

<BookGate title={meta.title} description={meta.description}>
  <div class="page-stack">
    <PageHeader title={meta.title} {description}></PageHeader>

    <FilterToolbar
      label="Filter accounts"
      idPrefix="reconcile-account"
      searchLabel="Search accounts"
      searchPlaceholder="Search accounts…"
      bind:search={searchInput}
      onClear={() => search.set('')}
    />

    {#if (res.loading || dbBootstrapping.value) && !res.data}
      <PageSkeleton variant="reconcile" />
    {:else if res.data}
      {#if res.error}
        <ErrorCard message={res.error} onRetry={() => res.reload()} />
      {/if}
      {#if filtered.length === 0}
        {#if search.value}
          <FilteredEmptyState
            title="No matching accounts"
            onClear={() => {
              searchInput = '';
              search.set('');
            }}
          />
        {:else}
          <EmptyState
            card
            title="Nothing to reconcile yet"
            description="Your cash, bank and credit accounts will land here once you’ve added them."
          >
            {#snippet icon()}
              <Scale aria-hidden="true" class="text-muted-foreground" />
            {/snippet}
            {#snippet action()}
              <WriteButton variant="outline" onclick={openAccountDialog}>
                <Plus aria-hidden="true" class="size-4" />
                New account
              </WriteButton>
            {/snippet}
          </EmptyState>
        {/if}
      {:else}
        <DimWrapper active={res.loading}>
          <ReconcileAccountTable rows={filtered} />
        </DimWrapper>
      {/if}
    {:else if res.error}
      <ErrorCard message={res.error} onRetry={() => res.reload()} />
    {/if}
  </div>
</BookGate>
