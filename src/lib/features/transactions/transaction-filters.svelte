<script lang="ts">
  import {
    FilterOptions,
    FilterToolbar,
    type ToolbarFilter
  } from '$lib/components/shared/filter-toolbar';
  import { Button } from '$lib/components/ui/button';
  import ListFilter from '@lucide/svelte/icons/list-filter';
  import type { Snippet } from 'svelte';
  import type { PayeeSummary, TagSummary } from '$lib/tauri';
  import type { PickerAccount } from '$lib/features/accounts/account-picker-utils';
  import { isCategory } from './simple-entry';

  let {
    search = $bindable(''),
    dateFrom = $bindable(''),
    dateTo = $bindable(''),
    tagGuid = $bindable(''),
    tags = undefined,
    payeeGuid = $bindable(''),
    payees = [],
    accountGuid = $bindable(''),
    categoryGuid = $bindable(''),
    accounts = undefined,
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

  let hasFilterKinds = $derived(tags !== undefined || accounts !== undefined);
  let tagList = $derived(tags ?? []);
  let accountList = $derived(accounts ?? []);

  let tagOptions = $derived(tagList.map((t) => ({ value: t.guid, label: t.name })));

  const toOption = (a: PickerAccount) => ({ value: a.guid, label: a.label, keywords: [a.display] });
  let accountOptions = $derived(accountList.filter((a) => !isCategory(a)).map(toOption));
  let categoryOptions = $derived(accountList.filter(isCategory).map(toOption));

  /** The chip's name: the leaf, or the whole path when another account shares it. */
  function accountName(guid: string, unknown: string): string {
    const account = accountList.find((a) => a.guid === guid);
    if (!account) return unknown;
    return account.parentPath ? account.label : account.display;
  }

  let filters = $derived.by(() => {
    const list: ToolbarFilter[] = [];
    if (tagList.length > 0 || tagGuid) {
      list.push({
        key: 'tag',
        label: 'Tag',
        value: tagGuid ? (tagList.find((t) => t.guid === tagGuid)?.name ?? 'Unknown tag') : null,
        clear: () => (tagGuid = ''),
        picker: tagOptions.length > 0 ? tagPicker : undefined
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

  // While the catalog is still loading on pages that offer filters, render a
  // matching disabled Filter button so SearchInput keeps its final width.
  let hasOfferedFilters = $derived(filters.some((f) => f.value === null && f.picker));
  let showDisabledFilter = $derived(
    hasFilterKinds &&
      tagList.length === 0 &&
      accountList.length === 0 &&
      !hasOfferedFilters &&
      !tagGuid &&
      !accountGuid &&
      !categoryGuid
  );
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

{#snippet toolbarExtra()}
  {#if showDisabledFilter}
    <Button variant="outline" disabled class="bg-card text-xs font-medium">
      <ListFilter aria-hidden="true" class="size-3.5 text-muted-foreground" />
      Filter
    </Button>
  {/if}
  {@render extra?.()}
{/snippet}

<FilterToolbar
  label="Filter transactions"
  bind:search
  searchLabel="Search description, payee, notes, memo, number"
  searchPlaceholder="Search transactions…"
  bind:dateFrom
  bind:dateTo
  {filters}
  extra={showDisabledFilter || extra ? toolbarExtra : undefined}
  {onClear}
  {idPrefix}
/>
