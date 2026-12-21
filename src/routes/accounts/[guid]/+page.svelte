<script lang="ts">
  import { untrack } from 'svelte';
  import { page } from '$app/state';
  import { goto } from '$app/navigation';
  import { resolve } from '$app/paths';
  import ArrowLeftRight from '@lucide/svelte/icons/arrow-left-right';
  import ChevronDown from '@lucide/svelte/icons/chevron-down';
  import Pencil from '@lucide/svelte/icons/pencil';
  import Plus from '@lucide/svelte/icons/plus';
  import CircleCheck from '@lucide/svelte/icons/circle-check';
  import { tooltip } from '$lib/attachments/tooltip';
  import { cn } from '$lib/utils';
  import { isBoolean, usePersistedState } from '$lib/hooks/use-persisted-state.svelte';
  import { toast } from '$lib/components/ui/sonner';
  import { Button } from '$lib/components/ui/button';
  import AccountDialog, { type AccountInitial } from '$lib/features/accounts/account-dialog.svelte';
  import { dbBootstrapping, dbSession } from '$lib/stores/db.svelte';
  import { appSettings, applyPageSize } from '$lib/stores/settings.svelte';
  import {
    bookSettings,
    loadBookSettings,
    saveBookSetting
  } from '$lib/stores/book-settings.svelte';
  import { errMsg } from '$lib/utils/error';
  import { fetchAccountOverview, fetchAccountTransactions } from '$lib/tauri';
  import { clampZero, sessionCurrency } from '$lib/utils/format.svelte';
  import { fromUnits, ZERO_UNITS } from '$lib/utils/units';
  import WriteButton from '$lib/components/shared/write-button.svelte';
  import { bookWritable } from '$lib/features/book/read-only';
  import BookGate from '$lib/components/shared/book-gate.svelte';
  import { useDebouncedSearch } from '$lib/hooks/use-debounced-search.svelte';
  import {
    useUrlParams,
    pageParam,
    debouncedSearchParam,
    dateParam
  } from '$lib/hooks/use-url-params.svelte';
  import { useAsyncData } from '$lib/hooks/use-async-data.svelte';
  import { useResetPageOnChange } from '$lib/hooks/use-page-reset.svelte';
  import { useTableSort } from '$lib/hooks/use-table-sort.svelte';
  import ErrorCard from '$lib/components/shared/error-card.svelte';
  import PageHeaderSkeleton from '$lib/components/shared/page-header-skeleton.svelte';
  import ChartSkeleton from '$lib/components/shared/chart-skeleton.svelte';
  import TableSkeleton from '$lib/components/shared/table-skeleton.svelte';
  import ToolbarSkeleton from '$lib/components/shared/toolbar-skeleton.svelte';
  import KpiCard from '$lib/components/shared/kpi-card.svelte';
  import { KPI_GRID_SHORT_4 } from '$lib/components/shared/kpi-grid';
  import * as Card from '$lib/components/ui/card';
  import { Skeleton } from '$lib/components/ui/skeleton';
  import AccountTable from '$lib/features/accounts/account-table.svelte';
  import AccountDetailHeader from '$lib/features/accounts/account-detail-header.svelte';
  import AccountKpiCards from '$lib/features/accounts/account-kpi-cards.svelte';
  import AccountLedger from '$lib/features/accounts/account-ledger.svelte';
  import TransitCheckCard from '$lib/features/accounts/transit-check-card.svelte';
  import RegisterEntryRow from '$lib/features/accounts/register-entry-row.svelte';
  import { canEnterInline, newTransactionHref } from '$lib/features/accounts/register-entry';
  import { isReconcilable } from '$lib/features/reconcile/math';
  import { openAccount } from '$lib/utils/navigation';
  import OverflowMenu, { type OverflowAction } from '$lib/components/shared/overflow-menu.svelte';
  import { PAGE_META } from '$lib/features/nav/page-meta';

  let guid = $derived(page.params.guid);
  let pageSize = $derived(appSettings.value.pageSize);
  // `pg`, not `page`: the $app/state `page` import above owns that name.
  let pg = $state(1);
  // Explicit page changes bump `pageSeq`; clamping `pg` to `result.page` updates
  // pagination and the URL without triggering a redundant refetch.
  let pageSeq = $state(0);

  function setPage(next: number) {
    if (next === pg) return;
    pg = next;
    pageSeq += 1;
  }
  const sort = useTableSort<'date' | 'description' | 'amount'>(
    { sortBy: 'date', sortDir: 'desc' },
    ['date', 'amount']
  );
  let sortBy = $derived(sort.sortBy);
  let sortDir = $derived(sort.sortDir);

  let currency = $derived(sessionCurrency());

  // Filter state + URL-param restore must be set up before useAsyncData so the
  // first fetch already uses values from the URL.
  let searchInput = $state('');
  let dateFrom = $state('');
  let dateTo = $state('');

  let search = useDebouncedSearch(() => searchInput);

  function clearFilters() {
    searchInput = '';
    search.set('');
    dateFrom = '';
    dateTo = '';
  }

  useUrlParams([
    pageParam('page', () => pg, setPage),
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
    )
  ]);

  // Reset query state on account switch and page 1 on filter or sort change.
  // Runs before the fetch effect in the same flush, so the fetch sees page 1 immediately.
  useResetPageOnChange(
    () => guid ?? '',
    () => {
      pg = 1;
      clearFilters();
    }
  );
  useResetPageOnChange(
    () => JSON.stringify({ sortBy, sortDir, search: search.value, dateFrom, dateTo }),
    () => {
      pg = 1;
    }
  );

  const overviewRes = useAsyncData({
    enabled: () => !!dbSession.value && !!guid,
    cacheKey: () => (guid ? `account-overview:${guid}` : null),
    fetch: () => {
      const g = guid;
      if (!g) return Promise.reject(new Error('No account selected'));
      return fetchAccountOverview(g);
    },
    label: 'We couldn’t load this account'
  });

  const txRes = useAsyncData({
    enabled: () => !!dbSession.value && !!guid,
    cacheKey: () => {
      if (!guid) return null;
      void pageSeq;
      const requestedPage = untrack(() => pg);
      return `account-tx:${guid}:${requestedPage}:${pageSize}:${dateFrom}:${dateTo}:${search.value}:${sortBy}:${sortDir}`;
    },
    fetch: () => {
      const g = guid;
      if (!g) return Promise.reject(new Error('No account selected'));
      void pageSeq;
      const requestedPage = untrack(() => pg);
      return fetchAccountTransactions(
        g,
        requestedPage,
        pageSize,
        dateFrom || undefined,
        dateTo || undefined,
        search.value || undefined,
        sortBy,
        sortDir
      );
    },
    label: 'We couldn’t load this account’s transactions',
    onSuccess: (result) => {
      pg = result.page;
    }
  });

  let editOpen = $state(false);
  let createOpen = $state(false);

  let editInitial = $derived.by((): AccountInitial | null => {
    const a = overviewRes.data?.account;
    if (!a) return null;
    return {
      name: a.name,
      accountType: a.accountType,
      parentGuid: a.parentGuid,
      code: a.code,
      description: a.description,
      commodityGuid: a.commodityGuid,
      placeholder: a.placeholder
    };
  });

  // A writable book can add to any non-placeholder account: the full form
  // always, the inline row where two value-only splits are enough. A
  // read-only one keeps Add transaction, disabled, and hides the rest.
  let writable = $derived(bookWritable());
  let canAdd = $derived(!!overviewRes.data && !overviewRes.data.account.placeholder);
  let inlineAccount = $derived(
    writable && overviewRes.data && canEnterInline(overviewRes.data.account)
      ? overviewRes.data.account
      : null
  );
  // Direct children come with the overview payload — no second full-tree fetch.
  let subAccounts = $derived(overviewRes.data?.account.childAccounts ?? []);

  let currentBalance = $derived(overviewRes.data?.account.balance ?? ZERO_UNITS);

  let subtreeNode = $derived(overviewRes.data?.subtree ?? null);
  let parentInfo = $derived(overviewRes.data?.parent ?? null);
  let hasPieData = $derived(
    !!subtreeNode &&
      subtreeNode.children.some((c) => Math.abs(clampZero(fromUnits(c.balance))) >= 0.005)
  );

  let loadingInitial = $derived(
    (overviewRes.loading || dbBootstrapping.value) && !overviewRes.data
  );
  let showPie = $derived(!loadingInitial && hasPieData);

  let breadcrumbs = $derived([
    { label: PAGE_META.accounts.title, href: resolve('/accounts') },
    ...(parentInfo
      ? [{ label: parentInfo.name, href: resolve('/accounts/[guid]', { guid: parentInfo.guid }) }]
      : [])
  ]);

  $effect(() => {
    if (dbSession.value) loadBookSettings().catch(() => {});
  });

  // The charts start collapsed so the register opens near the top of the
  // page; expanding is remembered per viewer, and a collapsed chart isn’t
  // fetched.
  const chartsCollapsed = usePersistedState('account-charts:collapsed', true, isBoolean);

  // The book’s clearing account gets the unmatched-transfers check.
  let isTransit = $derived(!!guid && bookSettings.value.transitAccount === guid);

  async function toggleTransit() {
    if (!guid) return;
    const tracking = !isTransit;
    try {
      await saveBookSetting('transitAccount', tracking ? guid : '');
      toast.success(tracking ? 'Tracking unmatched transfers' : 'Stopped tracking transfers');
    } catch (e: unknown) {
      toast.error(errMsg(e, 'We couldn’t change transfer tracking'));
    }
  }

  let moreActions = $derived.by((): OverflowAction[] => {
    const a = overviewRes.data?.account;
    if (!a || !guid || !writable) return [];
    return [
      ...(isReconcilable(a.accountType, a.placeholder)
        ? [{ label: 'Reconcile', icon: CircleCheck, href: resolve('/reconcile/[guid]', { guid }) }]
        : []),
      ...(!a.placeholder
        ? [
            {
              label: isTransit ? 'Stop tracking transfers' : 'Track unmatched transfers',
              icon: ArrowLeftRight,
              onSelect: () => void toggleTransit()
            }
          ]
        : []),
      { label: 'New sub-account', icon: Plus, onSelect: () => (createOpen = true) }
    ];
  });
</script>

<svelte:head>
  <title
    >{overviewRes.data ? `${overviewRes.data.account.name} · Spendo` : 'Account · Spendo'}</title
  >
  <meta name="description" content="What’s come and gone for this account." />
</svelte:head>

{#snippet entryRow()}
  {#if inlineAccount}
    {#key inlineAccount.guid}
      <RegisterEntryRow account={inlineAccount} />
    {/key}
  {:else if (dbBootstrapping.value || writable) && loadingInitial}
    <div
      aria-hidden="true"
      class="flex flex-col gap-2 rounded-xl border border-border bg-card p-3 shadow-2xs"
    >
      <div
        class="grid grid-cols-2 gap-2 @3xl:grid-cols-[9.5rem_minmax(0,1fr)_minmax(0,1fr)_9rem_auto]"
      >
        {#each [0, 1, 2, 3] as i (i)}
          <div class="flex flex-col gap-1">
            <Skeleton class="h-4 w-16" />
            <Skeleton class="h-8 w-full" />
          </div>
        {/each}
        <div class="col-span-2 flex items-end gap-2 @3xl:col-span-1">
          <Skeleton class="h-8 w-14" />
          <Skeleton class="h-8 w-16" />
        </div>
      </div>
      <div class="flex items-center justify-between gap-4">
        <Skeleton class="h-4 w-24" />
        <Skeleton class="h-4 w-56" />
      </div>
    </div>
  {/if}
{/snippet}

{#snippet chartsToggle()}
  {@const label = chartsCollapsed.value ? 'Show charts' : 'Hide charts'}
  <Button
    variant="ghost"
    size="icon-sm"
    class="text-muted-foreground"
    aria-expanded={!chartsCollapsed.value}
    aria-label={label}
    {@attach tooltip(label)}
    onclick={() => (chartsCollapsed.value = !chartsCollapsed.value)}
  >
    <ChevronDown
      aria-hidden="true"
      class={cn('size-4 transition-transform duration-150', chartsCollapsed.value && '-rotate-90')}
    />
  </Button>
{/snippet}

<BookGate title="Account" description={PAGE_META.accounts.description}>
  <div class="page-stack">
    {#if (overviewRes.loading || dbBootstrapping.value) && !overviewRes.data}
      <PageHeaderSkeleton />
    {:else if overviewRes.data}
      <AccountDetailHeader
        account={overviewRes.data.account}
        summary={overviewRes.data.summary}
        {breadcrumbs}
      >
        {#if dbSession.value}
          {#if writable}
            <Button variant="outline" onclick={() => (editOpen = true)}>
              <Pencil aria-hidden="true" class="size-4" />
              Edit
            </Button>
          {/if}
          {#if canAdd}
            <!-- eslint-disable svelte/no-navigation-without-resolve -- newTransactionHref resolves the path -->
            <WriteButton href={newTransactionHref({ accountGuid: overviewRes.data.account.guid })}>
              <Plus aria-hidden="true" class="size-4" />
              Add transaction
            </WriteButton>
            <!-- eslint-enable svelte/no-navigation-without-resolve -->
          {/if}
          <OverflowMenu actions={moreActions} />
        {/if}
      </AccountDetailHeader>
      {#if guid}
        {#key guid}
          <AccountDialog
            bind:open={editOpen}
            mode="edit"
            guid={overviewRes.data.account.guid}
            initial={editInitial}
            onSaved={() => {
              toast.success('Account updated');
            }}
            onDeleted={() => {
              toast.success('Account deleted');
              if (overviewRes.data?.parent) void openAccount(overviewRes.data.parent.guid);
              else void goto(resolve('/accounts'));
            }}
            onError={(msg) => toast.error(msg)}
          />
          <AccountDialog
            bind:open={createOpen}
            mode="create"
            parentPreset={overviewRes.data.account.guid}
            onSaved={() => {
              toast.success('Account created');
            }}
            onError={(msg) => toast.error(msg)}
          />
        {/key}
      {/if}
    {/if}

    {#if loadingInitial}
      <div class={KPI_GRID_SHORT_4}>
        <KpiCard loading />
        <KpiCard loading reserveChange />
        <KpiCard loading />
        <KpiCard loading />
      </div>
      {#if guid && chartsCollapsed.value}
        <Card.Root class="gap-0 py-3">
          <Card.Header>
            <Skeleton class="h-5 w-36" />
            <div
              data-slot="card-action"
              class="col-start-2 row-span-2 row-start-1 self-start justify-self-end"
            >
              <Skeleton class="size-8 rounded-md" />
            </div>
          </Card.Header>
        </Card.Root>
      {:else if guid}
        <ChartSkeleton withFilters />
      {/if}
      <ToolbarSkeleton withAction={false} />
      {@render entryRow()}
      <TableSkeleton cols={7} rows={5} />
    {:else}
      {#if overviewRes.error}
        <ErrorCard message={overviewRes.error} onRetry={() => overviewRes.reload()} />
      {/if}
      {#if overviewRes.data}
        <AccountKpiCards
          guid={overviewRes.data.account.guid}
          summary={overviewRes.data.summary}
          {currentBalance}
        />
      {/if}

      {#if isTransit}
        <TransitCheckCard />
      {/if}

      <!-- Balance over time + composition (charts are dynamically imported only when expanded). -->
      {#if guid && chartsCollapsed.value}
        <Card.Root class="gap-0 py-3">
          <Card.Header>
            <Card.Title>Balance over time</Card.Title>
            <div
              data-slot="card-action"
              class="col-start-2 row-span-2 row-start-1 self-start justify-self-end"
            >
              {@render chartsToggle()}
            </div>
          </Card.Header>
        </Card.Root>
      {:else if guid}
        <div class="grid grid-cols-1 gap-(--page-gap) @3xl:grid-cols-3">
          <div class={showPie ? '@3xl:col-span-2' : '@3xl:col-span-3'}>
            {#if dbSession.value}
              {#await import('$lib/features/accounts/balance-trend-chart.svelte')}
                <ChartSkeleton withFilters />
              {:then { default: BalanceTrendChart }}
                <BalanceTrendChart
                  {guid}
                  accountType={overviewRes.data?.account.accountType}
                  action={chartsToggle}
                />
              {/await}
            {:else}
              <ChartSkeleton withFilters />
            {/if}
          </div>
          {#if showPie}
            {#await import('$lib/features/accounts/balance-pie.svelte')}
              <ChartSkeleton withLegend />
            {:then { default: BalancePie }}
              <BalancePie
                node={subtreeNode}
                parent={parentInfo}
                {currency}
                loading={overviewRes.loading}
              />
            {/await}
          {/if}
        </div>
      {/if}

      <!-- Sub-accounts -->
      {#if subAccounts.length > 0}
        <AccountTable rows={subAccounts} showType nameHeader="Subaccount" />
      {/if}

      <AccountLedger
        data={txRes.data}
        loading={txRes.loading}
        error={txRes.error}
        bind:searchInput
        bind:dateFrom
        bind:dateTo
        searchText={search.value}
        {sortBy}
        {sortDir}
        onSort={(key) => sort.toggle(key)}
        {currency}
        bind:page={() => pg, setPage}
        onPageSizeChange={(size) => applyPageSize(size, setPage)}
        onRetry={() => txRes.reload()}
        onClear={clearFilters}
        entry={inlineAccount ? entryRow : undefined}
      />
    {/if}
  </div>
</BookGate>
