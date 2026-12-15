<script lang="ts">
  import { tick } from 'svelte';
  import { Input } from '$lib/components/ui/input';
  import { AccountPicker } from '$lib/components/shared/account-picker';
  import type { PickerAccount } from '$lib/features/accounts/account-picker-utils';
  import type { SimpleErrors, SimpleKind } from './simple-entry';

  /**
   * Simple mode's amount and accounts: an unsigned amount, the account the
   * money moves through and its category (or a transfer's two accounts).
   * The form turns them into the two signed splits.
   */
  let {
    kind,
    amount = $bindable(''),
    accountGuid = $bindable(''),
    otherGuid = $bindable(''),
    accountOptions,
    otherOptions,
    commodity,
    loading,
    errors,
    showErrors
  }: {
    kind: SimpleKind;
    amount?: string;
    accountGuid?: string;
    otherGuid?: string;
    accountOptions: PickerAccount[];
    otherOptions: PickerAccount[];
    /** Shown with the amount once an account is picked. */
    commodity: string | null;
    loading: boolean;
    errors: SimpleErrors;
    showErrors: boolean;
  } = $props();

  const LABELS: Record<SimpleKind, { account: string; other: string; otherPlaceholder: string }> = {
    expense: { account: 'Paid from', other: 'Category', otherPlaceholder: 'Pick a category' },
    income: { account: 'Paid into', other: 'Category', otherPlaceholder: 'Pick a category' },
    transfer: { account: 'From', other: 'To', otherPlaceholder: 'Pick an account' }
  };

  let labels = $derived(LABELS[kind]);

  function focusOther() {
    void tick().then(() => document.getElementById('tx-other')?.focus());
  }
</script>

<div class="grid grid-cols-1 gap-4 @xl:grid-cols-[10rem_minmax(0,1fr)_minmax(0,1fr)]">
  <div class="flex flex-col gap-1.5">
    <label for="tx-amount" class="text-sm font-medium">
      Amount{commodity ? ` (${commodity})` : ''}
    </label>
    <Input
      id="tx-amount"
      bind:value={amount}
      placeholder="0.00"
      inputmode="decimal"
      autocomplete="off"
      class="text-right tabular-nums"
      aria-invalid={showErrors && !!errors.amount}
      aria-describedby={showErrors && errors.amount ? 'tx-amount-error' : undefined}
    />
    {#if showErrors && errors.amount}
      <p id="tx-amount-error" class="text-xs text-destructive">{errors.amount}</p>
    {/if}
  </div>
  <div class="flex flex-col gap-1.5">
    <label for="tx-account" class="text-sm font-medium">{labels.account}</label>
    <AccountPicker
      id="tx-account"
      bind:value={accountGuid}
      options={accountOptions}
      placeholder={loading ? 'Loading accounts…' : 'Pick an account'}
      invalid={showErrors && !!errors.account}
      describedBy={showErrors && errors.account ? 'tx-account-error' : undefined}
      onSelect={focusOther}
    />
    {#if showErrors && errors.account}
      <p id="tx-account-error" class="text-xs text-destructive">{errors.account}</p>
    {/if}
  </div>
  <div class="flex flex-col gap-1.5">
    <label for="tx-other" class="text-sm font-medium">{labels.other}</label>
    <AccountPicker
      id="tx-other"
      bind:value={otherGuid}
      options={otherOptions}
      placeholder={loading ? 'Loading accounts…' : labels.otherPlaceholder}
      invalid={showErrors && !!errors.other}
      describedBy={showErrors && errors.other ? 'tx-other-error' : undefined}
    />
    {#if showErrors && errors.other}
      <p id="tx-other-error" class="text-xs text-destructive">{errors.other}</p>
    {/if}
  </div>
</div>
