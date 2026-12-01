<script lang="ts">
  import * as Dialog from '$lib/components/ui/dialog';
  import TransactionForm from '$lib/features/transactions/transaction-form.svelte';
  import { registerSplitValue } from '$lib/features/accounts/register-entry';
  import { negUnits } from '$lib/utils/units';
  import type { StatementLine } from './statement-match';

  let {
    line = $bindable(),
    accountGuid,
    accountType,
    onCreated
  }: {
    /** The statement row being created; null keeps the dialog closed. */
    line: StatementLine | null;
    accountGuid: string;
    accountType: string;
    onCreated: (txGuid: string) => void;
  } = $props();

  let open = $derived(line !== null);

  // The statement's sign is the reconcile page's: credit-normal accounts
  // read negated, exactly like a register entry.
  let prefill = $derived.by(() => {
    if (!line) return null;
    const value = registerSplitValue(accountType, line.amount);
    return {
      postDate: line.postDate,
      description: line.description,
      splits: [
        { accountGuid, amount: value },
        { accountGuid: '', amount: negUnits(value) }
      ]
    };
  });
</script>

<Dialog.Root
  {open}
  onOpenChange={(next) => {
    if (!next) line = null;
  }}
>
  <!-- Typed splits would be lost to a stray click outside; Cancel and Escape close. -->
  <Dialog.Content
    class="max-h-[90vh] overflow-y-auto sm:max-w-3xl"
    interactOutsideBehavior="ignore"
    showCloseButton={false}
  >
    <Dialog.Title class="sr-only">Create from the statement</Dialog.Title>
    {#if prefill && line}
      {#key line.key}
        <TransactionForm
          mode="create"
          title="New transaction"
          headerDescription="From the statement. Pick the category, then save."
          {prefill}
          onSaved={(guid) => {
            line = null;
            onCreated(guid);
          }}
          onCancel={() => (line = null)}
        />
      {/key}
    {/if}
  </Dialog.Content>
</Dialog.Root>
