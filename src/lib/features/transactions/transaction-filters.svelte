<script lang="ts">
  import {
    FilterOptions,
    FilterToolbar,
    type ToolbarFilter
  } from '$lib/components/shared/filter-toolbar';
  import type { Snippet } from 'svelte';
  import type { PayeeSummary, TagSummary } from '$lib/tauri';
  import type { PickerAccount } from '$lib/features/accounts/account-picker-utils';
  import { isCategory } from './simple-entry';

  let {
    search = $bindable(''),
    dateFrom = $bindable(''),
    dateTo = $bindable(''),
    tagGuid = $bindable(''),
    tags = [],
    payeeGuid = $bindable(''),
    payees = [],
    accountGuid = $bindable(''),
    categoryGuid = $bindable(''),
    accounts = [],
    extra = undefined,
    onClear = undefined,
    idPrefix = 'txn'
  }: {
    search?: string;
    dateFrom?: string;
    dateTo?: string;
    /** Selected tag; '' = any. */
    tagGuid?: string;
    /** The book's tags; the tag filter is offered only when there are some. */
    tags?: TagSummary[];
    /** Selected payee; '' = any. Set from payee links, shown as a removable chip. */
    payeeGuid?: string;
    /** The book's payees, to name the selected one. */
    payees?: PayeeSummary[];
    /** Selected account (sub-accounts included); '' = any. */
    accountGuid?: string;
    /** Selected income or expense account (sub-accounts included); '' = any. */
    categoryGuid?: string;
    /** The book's accounts; the account and category filters are offered only with some. */
    accounts?: PickerAccount[];
    /** Optional trailing controls (e.g. a columns toggle), right-aligned. */
    extra?: Snippet;
    /** Runs after Clear filters (e.g. to commit the debounced search at once). */
    onClear?: () => void;
    /** Prefix for input IDs so multiple filter bars can mount on one page. */
    idPrefix?: string;
  } = $props();

  let tagOptions = $derived(tags.map((t) => ({ value: t.guid, label: t.name })));

  const toOption = (a: PickerAccount) => ({ value: a.guid, label: a.label, keywords: [a.display] });
  let accountOptions = $derived(accounts.filter((a) => !isCategory(a)).map(toOption));
  let categoryOptions = $derived(accounts.filter(isCategory).map(toOption));

  /** The chip's name: the leaf, or the whole path when another account shares it. */
  function accountName(guid: string, unknown: string): string {
    const account = accounts.find((a) => a.guid === guid);
    if (!account) return unknown;
    return account.parentPath ? account.label : account.display;
  }

  let filters = $derived.by(() => {
    const list: ToolbarFilter[] = [];
    if (tags.length > 0 || tagGuid) {
      list.push({
        key: 'tag',
        label: 'Tag',
        value: tagGuid ? (tags.find((t) => t.guid === tagGuid)?.name ?? 'Unknown tag') : null,
        clear: () => (tagGuid = ''),
        picker: tagPicker
      });
    }
    if (accountOptions.length > 0 || accountGuid) {
      list.push({
        key: 'account',
        label: 'Account',
        value: accountGuid ? accountName(accountGuid, 'Unknown account') : null,
        clear: () => (accountGuid = ''),
        picker: accountOptions.length > 0 ? accountPicker : undefined
      });
    }
    if (categoryOptions.length > 0 || categoryGuid) {
      list.push({
        key: 'category',
        label: 'Category',
        value: categoryGuid ? accountName(categoryGuid, 'Unknown category') : null,
        clear: () => (categoryGuid = ''),
        picker: categoryOptions.length > 0 ? categoryPicker : undefined
      });
    }
    list.push({
      key: 'payee',
      label: 'Payee',
      value: payeeGuid ? (payees.find((p) => p.guid === payeeGuid)?.name ?? 'Unknown payee') : null,
      clear: () => (payeeGuid = '')
    });
    return list;
  });
</script>

{#snippet tagPicker(done: () => void)}
  <FilterOptions
    options={tagOptions}
    selected={tagGuid}
    label="Search tags"
    placeholder="Search tags…"
    onSelect={(guid) => {
      tagGuid = guid;
      done();
    }}
  />
{/snippet}

{#snippet accountPicker(done: () => void)}
  <FilterOptions
    options={accountOptions}
    selected={accountGuid}
    label="Search accounts"
    placeholder="Search accounts…"
    onSelect={(guid) => {
      accountGuid = guid;
      done();
    }}
  />
{/snippet}

{#snippet categoryPicker(done: () => void)}
  <FilterOptions
    options={categoryOptions}
    selected={categoryGuid}
    label="Search categories"
    placeholder="Search categories…"
    onSelect={(guid) => {
      categoryGuid = guid;
      done();
    }}
  />
{/snippet}

<FilterToolbar
  label="Filter transactions"
  bind:search
  searchLabel="Search description, payee, notes, memo, number"
  searchPlaceholder="Search transactions…"
  bind:dateFrom
  bind:dateTo
  {filters}
  {extra}
  {onClear}
  {idPrefix}
/>
