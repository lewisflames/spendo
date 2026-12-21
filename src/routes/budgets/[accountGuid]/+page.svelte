<script lang="ts">
  import { PAGE_META } from '$lib/features/nav/page-meta';
  import { page } from '$app/state';
  import { goto } from '$app/navigation';
  import { resolve } from '$app/paths';
  import { dbSession, dbBootstrapping } from '$lib/stores/db.svelte';
  import { sessionCurrency } from '$lib/utils/format.svelte';
  import { fetchBudgetDetail, fetchBudgetDateRange } from '$lib/tauri';
  import { loadAccountList } from '$lib/stores/catalog.svelte';
  import { ZERO_UNITS } from '$lib/utils/units';
  import { useAsyncData } from '$lib/hooks/use-async-data.svelte';
  import { useUrlParams, yearParam } from '$lib/hooks/use-url-params.svelte';
  import Pencil from '@lucide/svelte/icons/pencil';
  import PiggyBank from '@lucide/svelte/icons/piggy-bank';
  import Plus from '@lucide/svelte/icons/plus';
  import { toast } from '$lib/components/ui/sonner';
  import PageHeader from '$lib/components/layout/page-header.svelte';
  import DimWrapper from '$lib/components/shared/dim-wrapper.svelte';
  import ErrorCard from '$lib/components/shared/error-card.svelte';
  import EmptyState from '$lib/components/shared/empty-state.svelte';
  import PageSkeleton from '$lib/components/shared/page-skeleton.svelte';
  import BudgetEntryDialog from '$lib/features/budgets/budget-entry-dialog.svelte';
  import BudgetSummaryCards from '$lib/features/budgets/budget-summary-cards.svelte';
  import BudgetMonthlyTable from '$lib/features/budgets/budget-monthly-table.svelte';
  import BudgetYearStepper from '$lib/features/budgets/budget-year-stepper.svelte';
  import { accountNameMap } from '$lib/features/budgets/budget-utils';
  import { useBudgetYear } from '$lib/hooks/use-budget-year.svelte';
  import WriteButton from '$lib/components/shared/write-button.svelte';
  import BookGate from '$lib/components/shared/book-gate.svelte';

  let accountGuid = $derived(page.params.accountGuid);

  // Detail view extends one year beyond the latest transaction so next year’s
  // budget can be planned ahead (mirrors BudgetYearDialog).
  const by = useBudgetYear(() => dateRange, { plusOne: true });

  // URL-param restore must be set up before useAsyncData so the first fetch
  // already uses the year from the URL.
  useUrlParams([
    yearParam(
      'year',
      () => by.yearSel,
      (v) => (by.yearSel = v)
    )
  ]);

  const metaRes = useAsyncData({
    enabled: () => !!dbSession.value,
    cacheKey: () => 'budgets:meta',
    fetch: async () => {
      const [range, accounts] = await Promise.all([fetchBudgetDateRange(), loadAccountList()]);
      return { range, accounts };
    },
    onSuccess: () => by.clampSelection(),
    label: 'We couldn’t load your accounts'
  });

  const res = useAsyncData({
    enabled: () => !!dbSession.value && !!accountGuid,
    cacheKey: () => (accountGuid ? `budget-detail:${accountGuid}:${by.year}` : null),
    fetch: () => {
      const g = accountGuid;
      if (!g) return Promise.reject(new Error('No account selected'));
      return fetchBudgetDetail(g, by.year);
    },
    label: 'We couldn’t load this budget'
  });

  // Previous data is kept by useAsyncData while refetching: keep the prior
  // year visible (dimmed) while stepping years on the same account so the page
  // doesn't tear down to a skeleton, then once settled only accept a matching
  // year so years without a budget fall through to EmptyState.
  let detail = $derived(
    res.data &&
      res.data.budget.accountGuid === accountGuid &&
      (res.data.budget.year === by.year || res.loading)
      ? res.data
      : null
  );
  let dateRange = $derived(metaRes.data?.range ?? null);
  let accountsData = $derived(metaRes.data?.accounts ?? null);

  // A missing budget row surfaces as a backend "No budget for …" error.
  // Treat that as an empty state so a year without a target shows the
  // consistent EmptyState instead of an ErrorCard; genuine failures still
  // use ErrorCard. Uses the shared not-found helper with the other details.
  let isMissing = $derived(!res.loading && detail === null && res.errorKind === 'notFound');

  let showEditDialog = $state(false);

  let budget = $derived(detail?.budget ?? null);
  let summary = $derived(detail?.summary ?? null);
  let monthlyEntries = $derived(detail?.monthlyEntries ?? []);
  let currency = $derived(sessionCurrency());

  // Account display name for years without a budget row (resolved via accounts).
  let accountNames = $derived(accountNameMap(accountsData?.trees));

  let accountName = $derived(
    budget?.accountName ?? (accountGuid ? accountNames[accountGuid] : undefined) ?? 'Budget'
  );
  let accountDescription = $derived(budget?.accountDescription ?? null);

  function handleSaveSuccess(message = 'Annual budget saved') {
    toast.success(message);
  }

  function handleDeleteSuccess() {
    toast.success('Budget deleted');
    // The viewed year no longer has a budget — back to the list.
    // eslint-disable-next-line svelte/no-navigation-without-resolve
    void goto(resolve('/budgets') + `?year=${by.year}`);
  }
</script>

<svelte:head>
  <title>{accountName} · Spendo</title>
  <meta name="description" content="Yearly budget for this account" />
</svelte:head>

<BookGate title="Budget" description="Yearly budget for this account">
  <div class="page-stack">
    <PageHeader
      title={accountName}
      description={accountDescription ?? 'Yearly budget for this account'}
      breadcrumbs={[{ label: PAGE_META.budgets.title, href: resolve('/budgets') }]}
    >
      <BudgetYearStepper
        bind:yearSel={by.yearSel}
        yearOptions={by.yearOptions}
        atMin={by.atMin}
        atMax={by.atMax}
        onPrev={() => by.shiftYear(-1)}
        onNext={() => by.shiftYear(1)}
      />
      <WriteButton
        onclick={() => (showEditDialog = true)}
        disabled={detail === null && res.loading}
      >
        <Pencil aria-hidden="true" class="size-4" />
        {detail ? 'Edit budget' : 'Set budget'}
      </WriteButton>
    </PageHeader>

    {#if metaRes.error}
      <ErrorCard message={metaRes.error} onRetry={() => metaRes.reload()} />
    {/if}
    {#if res.error && detail !== null}
      <ErrorCard message={res.error} onRetry={() => res.reload()} />
    {/if}
    {#if detail !== null && summary !== null}
      <DimWrapper active={res.loading} class="flex flex-col gap-(--page-gap)">
        <BudgetSummaryCards {summary} annualTarget={detail.budget.amount} {currency} />
        <BudgetMonthlyTable
          entries={monthlyEntries}
          elapsedMonths={summary.elapsedMonths}
          {currency}
        />
      </DimWrapper>
    {:else if res.loading || dbBootstrapping.value}
      <PageSkeleton variant="budget-detail" />
    {:else if isMissing || !res.error}
      <EmptyState
        card
        title="No budget for {by.year}"
        description="This account has no budget for the selected year. Years without a budget stay empty."
      >
        {#snippet icon()}
          <PiggyBank aria-hidden="true" class="text-muted-foreground" />
        {/snippet}
        {#snippet action()}
          <WriteButton onclick={() => (showEditDialog = true)}>
            <Plus aria-hidden="true" class="size-4" />
            Set budget
          </WriteButton>
        {/snippet}
      </EmptyState>
    {:else}
      <ErrorCard message={res.error} onRetry={() => res.reload()} />
    {/if}
  </div>
</BookGate>

{#if accountGuid}
  {@const currentYearDetail = detail && detail.budget.year === by.year ? detail : null}
  <BudgetEntryDialog
    bind:open={showEditDialog}
    {accountGuid}
    year={currentYearDetail?.budget.year ?? by.year}
    amount={currentYearDetail?.budget.amount ?? ZERO_UNITS}
    exists={currentYearDetail !== null}
    {currency}
    {accountName}
    onSave={handleSaveSuccess}
    onDelete={handleDeleteSuccess}
  />
{/if}
