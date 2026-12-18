<script lang="ts">
  import { PAGE_META } from '$lib/features/nav/page-meta';
  import { page } from '$app/state';
  import { goto } from '$app/navigation';
  import { resolve } from '$app/paths';
  import ArrowLeft from '@lucide/svelte/icons/arrow-left';
  import Receipt from '@lucide/svelte/icons/receipt';
  import { Button } from '$lib/components/ui/button';
  import { dbBootstrapping, dbSession } from '$lib/stores/db.svelte';
  import { fetchTransaction, type UndoEntry } from '$lib/tauri';
  import { toastUndoable } from '$lib/features/undo/undo-actions';
  import TransactionForm from '$lib/features/transactions/transaction-form.svelte';
  import ErrorCard from '$lib/components/shared/error-card.svelte';
  import BookGate from '$lib/components/shared/book-gate.svelte';
  import PageSkeleton from '$lib/components/shared/page-skeleton.svelte';
  import EmptyState from '$lib/components/shared/empty-state.svelte';
  import { useAsyncData } from '$lib/hooks/use-async-data.svelte';

  let guid = $derived(page.params.guid);

  const res = useAsyncData({
    enabled: () => !!dbSession.value && !!guid,
    fetch: () => {
      const id = guid;
      if (!id) return Promise.reject(new Error('No transaction selected'));
      return fetchTransaction(id);
    },
    label: 'We couldn’t load this transaction'
  });

  let detail = $derived(res.data?.transaction ?? null);

  function goBack() {
    if (detail) {
      void goto(resolve('/transactions/[guid]', { guid: detail.guid }), { replaceState: true });
      return;
    }
    void goto(resolve('/transactions'));
  }

  /** Batch editing: Previous / Save & next swap the edit page in place. */
  function openEdit(next: string) {
    void goto(resolve('/transactions/[guid]/edit', { guid: next }), { replaceState: true });
  }

  function handleSaved(_guid: string, undo?: UndoEntry | null) {
    toastUndoable('Transaction updated', undo);
    goBack();
  }

  function handleSavedAndNext(next: string, undo?: UndoEntry | null) {
    toastUndoable('Transaction updated', undo);
    openEdit(next);
  }

  function handleDeleted(undo: UndoEntry | null) {
    toastUndoable('Transaction deleted', undo);
    void goto(resolve('/transactions'));
  }

  function handleDuplicate() {
    if (!detail) return;
    // Query strings can’t go through `resolve()` — same pattern as budgets.
    // eslint-disable-next-line svelte/no-navigation-without-resolve
    void goto(resolve('/transactions/new') + `?duplicate=${encodeURIComponent(detail.guid)}`);
  }
</script>

<svelte:head>
  <title>
    {detail ? `Edit ${detail.description || 'transaction'} · Spendo` : 'Edit transaction · Spendo'}
  </title>
  <meta name="description" content="Edit transaction details and splits." />
</svelte:head>

<BookGate writes title="Edit transaction" description="Change its details, amount or accounts">
  <div class="page-form page-stack">
    {#if (res.loading || dbBootstrapping.value) && !res.data}
      <PageSkeleton variant="form" />
    {:else if detail}
      {#if res.error}
        <ErrorCard message={res.error} onRetry={() => res.reload()} />
      {/if}
      {#key detail.guid}
        <TransactionForm
          mode="edit"
          guid={detail.guid}
          title="Edit transaction"
          headerDescription="Change its details, amount or accounts"
          breadcrumbs={[
            { label: PAGE_META.transactions.title, href: resolve('/transactions') },
            {
              label: detail.description || 'Transaction',
              href: resolve('/transactions/[guid]', { guid: detail.guid })
            }
          ]}
          initial={detail}
          prevGuid={res.data?.prevGuid ?? null}
          nextGuid={res.data?.nextGuid ?? null}
          onSaved={handleSaved}
          onSavedAndNext={handleSavedAndNext}
          onNavigateTo={openEdit}
          onDeleted={handleDeleted}
          onCancel={goBack}
          onDuplicate={handleDuplicate}
        />
      {/key}
    {:else if res.error}
      <ErrorCard message={res.error} onRetry={() => res.reload()} />
    {:else}
      <EmptyState
        card
        title="That transaction is gone"
        description="No transaction exists with this ID. It may have been removed by a re-import."
      >
        {#snippet icon()}
          <Receipt aria-hidden="true" class="text-muted-foreground" />
        {/snippet}
        {#snippet action()}
          <Button variant="outline" href={resolve('/transactions')}>
            <ArrowLeft aria-hidden="true" class="size-4" />
            Transactions
          </Button>
        {/snippet}
      </EmptyState>
    {/if}
  </div>
</BookGate>
