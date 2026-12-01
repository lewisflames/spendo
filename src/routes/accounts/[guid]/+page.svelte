<script lang="ts">
  import { page } from '$app/state';
  import { goto } from '$app/navigation';
  import { resolve } from '$app/paths';
  import { ArrowLeftRight, Pencil, Plus, CircleCheck } from '@lucide/svelte';
  import { toast } from '$lib/components/ui/sonner';
  import { Button } from '$lib/components/ui/button';
  import AccountDialog, { type AccountInitial } from '$lib/features/accounts/account-dialog.svelte';
  import { dbBootstrapping, dbSession, refreshSession } from '$lib/stores/db.svelte';
  import { refreshNav } from '$lib/stores/nav.svelte';
  import { appSettings, applyPageSize } from '$lib/stores/settings.svelte';
  import {
    bookSettings,
    loadBookSettings,
    saveBookSetting
  } from '$lib/stores/book-settings.svelte';
  import { errMsg } from '$lib/utils/error';
  import { fetchAccountDetail } from '$lib/tauri';
  import { clampZero, sessionCurrency } from '$lib/utils/format.svelte';
  import { fromUnits, ZERO_UNITS } from '$lib/utils/units';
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
  import PageHeaderSkeleton from '$lib/components/shared/page-header-skeleton.svelte';
  import * as Card from '$lib/components/ui/card';
  import { Skeleton } from '$lib/components/ui/skeleton';
  import KpiCardRow from '$lib/components/shared/kpi-card-row.svelte';
  import BalanceTrendChart from '$lib/features/accounts/balance-trend-chart.svelte';
  import BalancePie from '$lib/features/accounts/balance-pie.svelte';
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

  useUrlParams([
    pageParam(
      'page',
      () => pg,
      (p) => (pg = p)
    ),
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

  // Reset query state on account switch and page 1 on sort change. Runs
  // before the fetch effect in the same flush, so the fetch sees the reset
  // page immediately.
  useResetPageOnChange(
    () => guid ?? '',
    () => {
      pg = 1;
      searchInput = '';
      search.set('');
      dateFrom = '';
      dateTo = '';
    }
  );
  useResetPageOnChange(
    () => `${sortBy}|${sortDir}`,
    () => {
      pg = 1;
    }
  );

  const res = useAsyncData({
    enabled: () => !!dbSession.value && !!guid,
    fetch: () => {
      const g = guid;
      if (!g) return Promise.reject(new Error('No account selected'));
      return fetchAccountDetail(
        g,
        pg,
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
    const a = res.data?.account;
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
  // always, the inline row where two value-only splits are enough.
  let writable = $derived(!!dbSession.value && !dbSession.value.summary.readOnly);
  let canAdd = $derived(writable && !!res.data && !res.data.account.placeholder);
  let inlineAccount = $derived(
    writable && res.data && canEnterInline(res.data.account) ? res.data.account : null
  );
  // Bumped after each inline save so the balance chart refetches with the
  // register.
  let revision = $state(0);

  function handleAdded() {
    revision += 1;
    res.reload();
    void refreshNav();
  }

  // Direct children come with the detail payload — no second full-tree fetch.
  let subAccounts = $derived(res.data?.account.childAccounts ?? []);

  let currentBalance = $derived(res.data?.account.balance ?? ZERO_UNITS);

  let subtreeNode = $derived(res.data?.subtree ?? null);
  let parentInfo = $derived(res.data?.parent ?? null);
  let hasPieData = $derived(
    !!subtreeNode &&
      subtreeNode.children.some((c) => Math.abs(clampZero(fromUnits(c.balance))) >= 0.005)
  );

  // Charts loading gate: while the detail payload hasn’t arrived we reserve
  // both chart slots (assuming the pie exists) so the trend chart settling
  // before/after the pie data never changes the grid shape mid-paint.
  let chartsLoading = $derived((res.loading || dbBootstrapping.value) && !res.data);
  let showPie = $derived(!chartsLoading && hasPieData);

  let breadcrumbs = $derived([
    { label: PAGE_META.accounts.title, href: resolve('/accounts') },
    ...(parentInfo
      ? [{ label: parentInfo.name, href: resolve('/accounts/[guid]', { guid: parentInfo.guid }) }]
      : [])
  ]);

  $effect(() => {
    if (dbSession.value) loadBookSettings().catch(() => {});
  });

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
    const a = res.data?.account;
    if (!a || !guid) return [];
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
  <title>{res.data ? `${res.data.account.name} · Spendo` : 'Account · Spendo'}</title>
  <meta name="description" content="What’s come and gone for this account." />
</svelte:head>

{#snippet entryRow()}
  {#if inlineAccount}
    {#key inlineAccount.guid}
      <RegisterEntryRow account={inlineAccount} onAdded={handleAdded} />
    {/key}
  {/if}
{/snippet}

<BookGate title="Account" description={PAGE_META.accounts.description}>
  <div class="page-stack">
    {#if (res.loading || dbBootstrapping.value) && !res.data}
      <PageHeaderSkeleton />
    {:else if res.data}
      <AccountDetailHeader account={res.data.account} summary={res.data.summary} {breadcrumbs}>
        {#if dbSession.value}
          <Button variant="outline" onclick={() => (editOpen = true)}>
            <Pencil aria-hidden="true" class="size-4" />
            Edit
          </Button>
          {#if canAdd}
            <!-- eslint-disable svelte/no-navigation-without-resolve -- newTransactionHref resolves the path -->
            <Button href={newTransactionHref({ accountGuid: res.data.account.guid })}>
              <Plus aria-hidden="true" class="size-4" />
              Add transaction
            </Button>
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
            guid={res.data.account.guid}
            initial={editInitial}
            onSaved={() => {
              res.reload();
              refreshSession();
              toast.success('Account updated');
            }}
            onDeleted={() => {
              toast.success('Account deleted');
              if (res.data?.parent) void openAccount(res.data.parent.guid);
              else void goto(resolve('/accounts'));
            }}
            onError={(msg) => toast.error(msg)}
          />
          <AccountDialog
            bind:open={createOpen}
            mode="create"
            parentPreset={res.data.account.guid}
            onSaved={() => {
              res.reload();
              refreshSession();
              toast.success('Account created');
            }}
            onError={(msg) => toast.error(msg)}
          />
        {/key}
      {/if}
    {/if}

    {#if (res.loading || dbBootstrapping.value) && !res.data}
      <KpiCardRow />
    {:else if res.data}
      <AccountKpiCards summary={res.data.summary} {currentBalance} />
    {/if}

    {#if isTransit}
      <TransitCheckCard version={res.data} />
    {/if}

    <!-- Balance over time + composition. The grid keeps its shape across the
      detail fetch: the pie slot is reserved with a skeleton while loading,
      and the trend chart instance is never remounted by the loading/settle
      transition, so independent fetch timing can’t shift layout. -->
    {#if guid}
      <div class="grid grid-cols-1 gap-6 @3xl:grid-cols-3">
        <div class={showPie || chartsLoading ? '@3xl:col-span-2' : '@3xl:col-span-3'}>
          {#if dbSession.value}
            <BalanceTrendChart {guid} accountType={res.data?.account.accountType} {revision} />
          {:else}
            <Card.Root>
              <Card.Header>
                <Skeleton class="h-6 w-40" />
                <Skeleton class="h-4 w-56" />
              </Card.Header>
              <Card.Content>
                <Skeleton class="h-72 w-full" />
              </Card.Content>
            </Card.Root>
          {/if}
        </div>
        {#if showPie}
          <BalancePie node={subtreeNode} parent={parentInfo} {currency} loading={res.loading} />
        {:else if chartsLoading}
          <BalancePie node={null} parent={null} {currency} loading={true} />
        {/if}
      </div>
    {/if}

    <!-- Sub-accounts -->
    {#if subAccounts.length > 0}
      <AccountTable rows={subAccounts} showType nameHeader="Subaccount" />
    {/if}

    <AccountLedger
      data={res.data}
      loading={res.loading}
      error={res.error}
      bind:searchInput
      bind:dateFrom
      bind:dateTo
      searchText={search.value}
      {sortBy}
      {sortDir}
      onSort={(key) => sort.toggle(key)}
      {currency}
      bind:page={pg}
      onPageSizeChange={(size) => applyPageSize(size, (v) => (pg = v))}
      onRetry={() => res.reload()}
      entry={inlineAccount ? entryRow : undefined}
    />
  </div>
</BookGate>
