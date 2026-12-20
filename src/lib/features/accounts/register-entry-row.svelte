<script lang="ts">
  import { tick } from 'svelte';
  import { tooltip } from '$lib/attachments/tooltip';
  import { Input } from '$lib/components/ui/input';
  import { DatePicker } from '$lib/components/shared/date-picker';
  import { Button } from '$lib/components/ui/button';
  import { AccountPicker } from '$lib/components/shared/account-picker';
  import Kbd from '$lib/components/shared/kbd.svelte';
  import DescriptionCombobox from '$lib/features/transactions/description-combobox.svelte';
  import { parseAmount } from '$lib/components/shared/split-editor';
  import { flattenAccountsForPicker } from '$lib/features/accounts/account-picker-utils';
  import {
    MAX_PAYEE_LEN,
    normalizePayeeName,
    payeeNameError,
    payeeOptions
  } from '$lib/features/payees/payee-utils';
  import {
    categoryOptions,
    newTransactionHref,
    registerSplits,
    registerSplitValue,
    shiftDate,
    type RegisterAccount
  } from './register-entry';
  import { createTransaction } from '$lib/tauri';
  import { loadAccountList, loadPayees } from '$lib/stores/catalog.svelte';
  import { dbSession } from '$lib/stores/db.svelte';
  import { useAsyncData } from '$lib/hooks/use-async-data.svelte';
  import { errMsg } from '$lib/utils/error';
  import { plural } from '$lib/utils/format.svelte';
  import { isIsoDate, today as sharedToday, todayStr } from '$lib/utils/date-utils.svelte';

  /**
   * One-line entry at the top of an account register: date, payee, category
   * and amount make a two-split transaction. Enter saves and starts the next
   * row (keeping the date), Esc clears it; More… carries what's typed into the
   * full form.
   */
  let {
    account,
    onAdded = undefined
  }: {
    account: RegisterAccount;
    /** Optional hook after each save (`book-mutated` handles refetching). */
    onAdded?: () => void;
  } = $props();

  const ID = 'register-entry';

  let date = $state(todayStr());
  let payee = $state('');
  let category = $state('');
  let amount = $state('');
  let saving = $state(false);
  let showErrors = $state(false);
  let formError = $state('');
  let added = $state(0);

  const accountsRes = useAsyncData({
    enabled: () => !!dbSession.value,
    fetch: loadAccountList,
    label: 'We couldn’t load your accounts'
  });
  const payeesRes = useAsyncData({
    enabled: () => !!dbSession.value,
    fetch: loadPayees,
    label: 'We couldn’t load your payees'
  });

  let options = $derived(
    categoryOptions(
      flattenAccountsForPicker(accountsRes.data?.trees, { hidePlaceholders: true }),
      account
    )
  );
  let payeeSuggestions = $derived(payeeOptions(payeesRes.data ?? []));

  let today = $derived(sharedToday.value);
  let payeeName = $derived(normalizePayeeName(payee));
  let units = $derived(parseAmount(amount));

  let dateError = $derived.by(() => {
    if (!isIsoDate(date)) return 'Pick a date';
    if (date > today) return 'Pick today or earlier. Balances only include past dates';
    return '';
  });
  let payeeError = $derived(payeeNameError(payeeName) ?? '');
  let categoryError = $derived(
    options.some((o) => o.guid === category) ? '' : 'Pick a category or account'
  );
  let amountError = $derived(
    units === null ? 'Enter an amount' : units === 0 ? 'Enter an amount other than zero' : ''
  );
  let firstError = $derived(dateError || payeeError || categoryError || amountError);

  let moreHref = $derived(
    newTransactionHref({
      accountGuid: account.guid,
      ...(isIsoDate(date) ? { postDate: date } : {}),
      ...(payeeName ? { payee: payeeName } : {}),
      ...(category ? { categoryGuid: category } : {}),
      ...(units !== null ? { amount: registerSplitValue(account.accountType, units) } : {})
    })
  );

  function focus(id: string, select = false) {
    void tick().then(() => {
      const el = document.getElementById(`${ID}-${id}`);
      el?.focus();
      if (select && el instanceof HTMLInputElement) el.select();
    });
  }

  function focusFirstError() {
    if (dateError) focus('date');
    else if (payeeError) focus('payee');
    else if (categoryError) focus('category');
    else focus('amount');
  }

  /** Clear everything but the date, which a statement usually repeats. */
  function clear() {
    payee = '';
    category = '';
    amount = '';
    showErrors = false;
    formError = '';
    focus('date', true);
  }

  async function save() {
    if (saving) return;
    showErrors = true;
    formError = '';
    if (firstError || units === null) {
      focusFirstError();
      return;
    }
    saving = true;
    try {
      await createTransaction({
        postDate: date,
        description: null,
        num: null,
        payee: payeeName || null,
        tags: [],
        splits: registerSplits(account, category, units)
      });
    } catch (e: unknown) {
      formError = errMsg(e, 'We couldn’t add this transaction');
      saving = false;
      return;
    }
    saving = false;
    added += 1;
    onAdded?.();
    clear();
  }

  function handleKeydown(e: KeyboardEvent) {
    // Open suggestion lists handle their own Enter and Escape.
    if (e.defaultPrevented || e.isComposing) return;
    const target = e.target as HTMLElement | null;
    if (target?.id === `${ID}-date` && (e.key === 'ArrowUp' || e.key === 'ArrowDown')) {
      // The date button steps a day at a time; its calendar opens on Enter.
      e.preventDefault();
      const base = isIsoDate(date) ? date : today;
      date = shiftDate(base, e.key === 'ArrowUp' ? 1 : -1, today);
    } else if (e.key === 'Enter') {
      // Buttons (the category picker, Add, More…) keep their own Enter.
      if (target?.closest('button, a')) return;
      e.preventDefault();
      void save();
    } else if (e.key === 'Escape') {
      e.preventDefault();
      clear();
    }
  }
</script>

<!-- Enter and Esc act for the fields inside. -->
<!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
<div
  role="group"
  aria-label="New transaction"
  class="flex flex-col gap-2 rounded-xl border border-border bg-card p-3 text-card-foreground shadow-2xs"
  onkeydown={handleKeydown}
>
  <div class="grid grid-cols-2 gap-2 @3xl:grid-cols-[9.5rem_minmax(0,1fr)_minmax(0,1fr)_9rem_auto]">
    <div class="flex flex-col gap-1">
      <label for="{ID}-date" class="text-xs font-medium text-muted-foreground">Date</label>
      <DatePicker
        id="{ID}-date"
        bind:value={date}
        max={today}
        invalid={showErrors && !!dateError}
      />
    </div>
    <div class="flex flex-col gap-1">
      <label for="{ID}-payee" class="text-xs font-medium text-muted-foreground">Payee</label>
      <DescriptionCombobox
        id="{ID}-payee"
        bind:value={payee}
        options={payeeSuggestions}
        placeholder="Optional"
        maxlength={MAX_PAYEE_LEN + 20}
        invalid={showErrors && !!payeeError}
      />
    </div>
    <div class="flex flex-col gap-1">
      <label for="{ID}-category" class="text-xs font-medium text-muted-foreground">Category</label>
      <AccountPicker
        id="{ID}-category"
        bind:value={category}
        {options}
        placeholder={accountsRes.loading && !accountsRes.data ? 'Loading…' : 'Type to search'}
        invalid={showErrors && !!categoryError}
        onSelect={() => focus('amount')}
      />
    </div>
    <div class="flex flex-col gap-1">
      <label for="{ID}-amount" class="text-xs font-medium text-muted-foreground">
        Amount{account.commodity ? ` (${account.commodity})` : ''}
      </label>
      <Input
        id="{ID}-amount"
        bind:value={amount}
        placeholder="-12.50"
        inputmode="decimal"
        autocomplete="off"
        class="text-right font-mono tabular-nums"
        aria-invalid={showErrors && !!amountError}
        {@attach tooltip('Signed like the Amount column: negative lowers this balance')}
      />
    </div>
    <div class="col-span-2 flex items-end gap-2 @3xl:col-span-1">
      <Button type="button" onclick={() => void save()} disabled={saving}>
        {saving ? 'Adding…' : 'Add'}
      </Button>
      <!-- eslint-disable svelte/no-navigation-without-resolve -- newTransactionHref resolves the path -->
      <Button
        variant="ghost"
        href={moreHref}
        {@attach tooltip('Open the full form with what’s typed here')}
      >
        More…
      </Button>
      <!-- eslint-enable svelte/no-navigation-without-resolve -->
    </div>
  </div>
  <div class="flex flex-wrap items-center justify-between gap-x-4 gap-y-1 text-xs">
    {#if formError}
      <p role="alert" class="text-destructive">{formError}</p>
    {:else if showErrors && firstError}
      <p role="alert" class="text-destructive">{firstError}</p>
    {:else}
      <p role="status" class="text-muted-foreground">
        {added > 0 ? `Added ${plural(added, 'transaction')}` : ''}
      </p>
    {/if}
    <p class="text-muted-foreground">
      <Kbd>Enter</Kbd> adds · <Kbd>Esc</Kbd> clears · <Kbd>↑</Kbd>
      <Kbd>↓</Kbd> change the date
    </p>
  </div>
</div>
