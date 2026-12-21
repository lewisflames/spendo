<script lang="ts">
  import { PAGE_META } from '$lib/features/nav/page-meta';
  import { goto } from '$app/navigation';
  import { resolve } from '$app/paths';
  import { page } from '$app/state';
  import { toast } from '$lib/components/ui/sonner';
  import TransactionForm from '$lib/features/transactions/transaction-form.svelte';
  import BookGate from '$lib/components/shared/book-gate.svelte';
  import PageSkeleton from '$lib/components/shared/page-skeleton.svelte';
  import ErrorCard from '$lib/components/shared/error-card.svelte';
  import { dbSession } from '$lib/stores/db.svelte';
  import { loadAccountList } from '$lib/stores/catalog.svelte';
  import { fetchHoldingMeta, fetchTransaction } from '$lib/tauri';
  import { parseRegisterPrefill, prefillSplits } from '$lib/features/accounts/register-entry';
  import { openAccount, openTransaction } from '$lib/utils/navigation';
  import { todayStr } from '$lib/utils/date-utils.svelte';
  import { ZERO_UNITS } from '$lib/utils/units';
  import { useAsyncData } from '$lib/hooks/use-async-data.svelte';

  let duplicateGuid = $derived(page.url.searchParams.get('duplicate'));
  /** Holding (commodity GUID) to record a dividend for. */
  let dividendGuid = $derived(duplicateGuid ? null : page.url.searchParams.get('dividend'));

  /** Started from an account page: that account (and whatever its entry row
   * held) is set. */
  let registerPrefill = $derived(
    duplicateGuid || dividendGuid ? null : parseRegisterPrefill(page.url.searchParams)
  );

  const dupRes = useAsyncData({
    enabled: () => !!dbSession.value && !!duplicateGuid,
    fetch: () => {
      const id = duplicateGuid;
      if (!id) return Promise.reject(new Error('No transaction selected'));
      return fetchTransaction(id);
    },
    label: 'We couldn’t load this transaction'
  });

  // Duplicates start from today’s date with no attachments; the user edits
  // before anything is created.
  let template = $derived(
    dupRes.data?.transaction
      ? { ...dupRes.data.transaction, postDate: todayStr(), attachmentCount: 0 }
      : null
  );

  const dividendRes = useAsyncData({
    enabled: () => !!dbSession.value && !!dividendGuid,
    cacheKey: () => (dividendGuid ? `holding-meta:${dividendGuid}` : null),
    fetch: () => {
      const g = dividendGuid;
      if (!g) return Promise.reject(new Error('No holding selected'));
      return fetchHoldingMeta(g);
    },
    label: 'We couldn’t load this holding'
  });

  // Dividend shape: a zero split on the holding's account (largest
  // position first) ties the payment to it; the income side defaults to the
  // first linked dividend account.
  let dividendPrefill = $derived.by(() => {
    const d = dividendRes.data;
    if (!d || d.commodityGuid !== dividendGuid) return null;
    const account = [...d.accounts].sort((a, b) => b.shares - a.shares)[0];
    return {
      commodityGuid: d.commodityGuid,
      mnemonic: d.mnemonic,
      description: `${d.mnemonic} dividend`,
      splits: [
        ...(account
          ? [{ accountGuid: account.accountGuid, amount: ZERO_UNITS, memo: 'Dividend' }]
          : []),
        { accountGuid: d.dividendAccounts[0]?.accountGuid ?? '' },
        { accountGuid: '' }
      ]
    };
  });

  // Only for the breadcrumb: shares the cached account list with the form.
  const accountsRes = useAsyncData({
    enabled: () => !!dbSession.value && !!registerPrefill,
    cacheKey: () => (registerPrefill ? 'catalog:accounts' : null),
    fetch: loadAccountList,
    label: 'We couldn’t load your accounts'
  });

  let registerAccountName = $derived.by(() => {
    const g = registerPrefill?.accountGuid;
    const stack = [...(accountsRes.data?.trees ?? [])];
    while (stack.length > 0) {
      const node = stack.pop();
      if (!node) break;
      if (node.guid === g) return node.name;
      stack.push(...node.children);
    }
    return null;
  });

  let formPrefill = $derived(
    registerPrefill
      ? {
          postDate: registerPrefill.postDate,
          payee: registerPrefill.payee,
          splits: prefillSplits(registerPrefill)
        }
      : null
  );
  let registerPrefillKey = $derived(registerPrefill ? JSON.stringify(registerPrefill) : '');

  // Back to the register, where the new row shows with its running balance.
  function handleSavedToAccount(accountGuid: string) {
    toast.success('Transaction created');
    void openAccount(accountGuid, { replaceState: true });
  }

  function handleSaved(guid: string) {
    toast.success('Transaction created');
    void openTransaction(guid, { replaceState: true });
  }

  function handleSavedAndNew() {
    toast.success('Transaction created');
  }
</script>

<svelte:head>
  <title
    >{duplicateGuid
      ? 'Duplicate transaction'
      : dividendGuid
        ? 'Record dividend'
        : 'New transaction'} · Spendo</title
  >
  <meta name="description" content="Record an expense, an income or a transfer." />
</svelte:head>

<BookGate
  writes
  title={duplicateGuid ? 'Duplicate transaction' : 'New transaction'}
  description={duplicateGuid
    ? 'Copy a transaction and its splits'
    : 'Record an expense, an income or a transfer'}
>
  <div class="page-form page-stack">
    {#if duplicateGuid}
      {#if dupRes.loading && !dupRes.data}
        <PageSkeleton variant="form" />
      {:else if template}
        {#if dupRes.error}
          <ErrorCard message={dupRes.error} onRetry={() => dupRes.reload()} />
        {/if}
        {#key template.guid}
          <TransactionForm
            mode="create"
            title="Duplicate transaction"
            headerDescription="Change what differs, then save"
            breadcrumbs={[{ label: PAGE_META.transactions.title, href: resolve('/transactions') }]}
            saveLabel="Create duplicate"
            initial={template}
            onSaved={handleSaved}
            onSavedAndNew={handleSavedAndNew}
            onCancel={() => void goto(resolve('/transactions'))}
          />
        {/key}
      {:else}
        {#if dupRes.error}
          <ErrorCard message={dupRes.error} onRetry={() => dupRes.reload()} />
        {:else}
          <PageSkeleton variant="form" />
        {/if}
      {/if}
    {:else if dividendGuid}
      {#if dividendPrefill}
        {@const prefill = dividendPrefill}
        {#if dividendRes.error}
          <ErrorCard message={dividendRes.error} onRetry={() => dividendRes.reload()} />
        {/if}
        {#key prefill.commodityGuid}
          <TransactionForm
            mode="create"
            title="Record dividend"
            headerDescription="Keep the zero split on {prefill.mnemonic} so the payment counts as its dividend."
            breadcrumbs={[
              { label: PAGE_META.portfolio.title, href: resolve('/portfolio') },
              {
                label: prefill.mnemonic,
                href: resolve('/portfolio/[holding]', { holding: dividendGuid })
              }
            ]}
            {prefill}
            startMode="split"
            onSaved={handleSaved}
            onCancel={() =>
              void goto(resolve('/portfolio/[holding]', { holding: dividendGuid ?? '' }))}
          />
        {/key}
      {:else if dividendRes.error}
        <ErrorCard message={dividendRes.error} onRetry={() => dividendRes.reload()} />
      {:else}
        <PageSkeleton variant="form" />
      {/if}
    {:else if registerPrefill && formPrefill}
      {@const accountGuid = registerPrefill.accountGuid}
      {#key registerPrefillKey}
        <TransactionForm
          mode="create"
          title="New transaction"
          headerDescription="An expense, an income or a transfer between accounts"
          breadcrumbs={[
            { label: PAGE_META.accounts.title, href: resolve('/accounts') },
            ...(registerAccountName
              ? [
                  {
                    label: registerAccountName,
                    href: resolve('/accounts/[guid]', { guid: accountGuid })
                  }
                ]
              : [])
          ]}
          prefill={formPrefill}
          onSaved={() => handleSavedToAccount(accountGuid)}
          onSavedAndNew={handleSavedAndNew}
          onCancel={() => void openAccount(accountGuid)}
        />
      {/key}
    {:else}
      <TransactionForm
        mode="create"
        title="New transaction"
        headerDescription="An expense, an income or a transfer between accounts"
        breadcrumbs={[{ label: PAGE_META.transactions.title, href: resolve('/transactions') }]}
        onSaved={handleSaved}
        onSavedAndNew={handleSavedAndNew}
        onCancel={() => void goto(resolve('/transactions'))}
      />
    {/if}
  </div>
</BookGate>
