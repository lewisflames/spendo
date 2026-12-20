<script lang="ts">
  import { tick, type Snippet } from 'svelte';
  import FilterBar from '$lib/components/shared/filter-bar.svelte';
  import { Button } from '$lib/components/ui/button';
  import X from '@lucide/svelte/icons/x';
  import { SearchInput } from '$lib/components/shared/search-input';
  import DateRangeFilter from './date-range-filter.svelte';
  import FilterAddMenu from './filter-add-menu.svelte';
  import FilterChip from './filter-chip.svelte';
  import type { ToolbarFilter } from './types';

  let {
    label,
    search = $bindable(''),
    searchLabel,
    searchPlaceholder,
    dateFrom = $bindable(),
    dateTo = $bindable(),
    filters = [],
    extra = undefined,
    onClear = undefined,
    idPrefix
  }: {
    /** Names the toolbar (a search landmark), e.g. "Filter transactions". */
    label: string;
    /** The search field's text (the page debounces it). */
    search?: string;
    /** Accessible name of the search field. */
    searchLabel: string;
    searchPlaceholder: string;
    /**
     * Date bounds (`YYYY-MM-DD`, '' = open). Bind both to show the date
     * range control; leave both out for a toolbar without one.
     */
    dateFrom?: string;
    dateTo?: string;
    /** Filters shown as chips while on and offered in the Filter menu while off. */
    filters?: ToolbarFilter[];
    /** Trailing controls (e.g. Columns), right-aligned. */
    extra?: Snippet;
    /** Runs after Clear filters has emptied the search, dates and filters. */
    onClear?: () => void;
    /** Ids: `<prefix>-search`, plus the date range's (see DateRangeFilter). */
    idPrefix: string;
  } = $props();

  let hasDates = $derived(dateFrom !== undefined && dateTo !== undefined);
  let activeFilters = $derived(
    filters.filter((f): f is ToolbarFilter & { value: string } => f.value !== null)
  );
  let offeredFilters = $derived(filters.filter((f) => f.value === null && f.picker));
  let hasFilters = $derived(!!(search || dateFrom || dateTo || activeFilters.length > 0));

  const chipId = (key: string) => `${idPrefix}-filter-${key}`;

  // The Filter menu (and its trigger, once nothing is left to offer) goes
  // away on a pick: focus moves to the chip that took its place.
  async function focusChip(key: string) {
    await tick();
    document.getElementById(chipId(key))?.focus();
  }

  function clearAll() {
    search = '';
    if (hasDates) {
      dateFrom = '';
      dateTo = '';
    }
    for (const f of activeFilters) f.clear();
    onClear?.();
  }
</script>

<!-- One row: search, dates, filter chips, Filter menu, Clear, then `extra` on the right. -->
<FilterBar {extra} {label}>
  <SearchInput
    id="{idPrefix}-search"
    label={searchLabel}
    placeholder={searchPlaceholder}
    bind:value={search}
    class="min-w-40 flex-1 basis-48"
  />
  {#if hasDates}
    <DateRangeFilter bind:from={dateFrom} bind:to={dateTo} {idPrefix} />
  {/if}
  {#each activeFilters as filter (filter.key)}
    <FilterChip {filter} id={chipId(filter.key)} />
  {/each}
  {#if offeredFilters.length > 0}
    <FilterAddMenu filters={offeredFilters} onPick={focusChip} />
  {/if}
  {#if hasFilters}
    <!-- "Clear" alone saves a row when every filter is on; the name says what. -->
    <Button
      variant="ghost"
      class="text-xs text-muted-foreground hover:text-foreground"
      aria-label="Clear filters"
      onclick={clearAll}
    >
      <X aria-hidden="true" class="size-3.5" />
      Clear
    </Button>
  {/if}
</FilterBar>
