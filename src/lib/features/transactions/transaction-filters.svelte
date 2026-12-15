<script lang="ts">
  import {
    FilterOptions,
    FilterToolbar,
    type ToolbarFilter
  } from '$lib/components/shared/filter-toolbar';
  import type { Snippet } from 'svelte';
  import type { PayeeSummary, TagSummary } from '$lib/tauri';

  let {
    search = $bindable(''),
    dateFrom = $bindable(''),
    dateTo = $bindable(''),
    tagGuid = $bindable(''),
    tags = [],
    payeeGuid = $bindable(''),
    payees = [],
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
    /** Optional trailing controls (e.g. a columns toggle), right-aligned. */
    extra?: Snippet;
    /** Runs after Clear filters (e.g. to commit the debounced search at once). */
    onClear?: () => void;
    /** Prefix for input IDs so multiple filter bars can mount on one page. */
    idPrefix?: string;
  } = $props();

  let tagOptions = $derived(tags.map((t) => ({ value: t.guid, label: t.name })));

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
