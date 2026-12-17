<script lang="ts" module>
  /** A payee or tag with its usage: what `fetch_payees`/`fetch_tags` send. */
  export interface NamedItem {
    guid: string;
    name: string;
    transactionCount: number;
    lastUsed: string | null;
  }
</script>

<script lang="ts">
  import { untrack, type Component, type Snippet } from 'svelte';
  import { tooltip } from '$lib/attachments/tooltip';
  import * as Table from '$lib/components/ui/table';
  import { Button } from '$lib/components/ui/button';
  import { Input } from '$lib/components/ui/input';
  import PageHeader from '$lib/components/layout/page-header.svelte';
  import BookGate from '$lib/components/shared/book-gate.svelte';
  import DimWrapper from '$lib/components/shared/dim-wrapper.svelte';
  import EmptyState from '$lib/components/shared/empty-state.svelte';
  import ErrorCard from '$lib/components/shared/error-card.svelte';
  import FilterBar from '$lib/components/shared/filter-bar.svelte';
  import FilterClearButton from '$lib/components/shared/filter-clear-button.svelte';
  import FilteredEmptyState from '$lib/components/shared/filtered-empty-state.svelte';
  import { PaginationNav } from '$lib/components/shared/pagination-nav';
  import { SearchInput } from '$lib/components/shared/search-input';
  import TableShell from '$lib/components/shared/table-shell.svelte';
  import TableSkeleton from '$lib/components/shared/table-skeleton.svelte';
  import { toast } from '$lib/components/ui/sonner';
  import { useAsyncData } from '$lib/hooks/use-async-data.svelte';
  import { useDebouncedSearch } from '$lib/hooks/use-debounced-search.svelte';
  import { useResetPageOnChange } from '$lib/hooks/use-page-reset.svelte';
  import { debouncedSearchParam, pageParam, useUrlParams } from '$lib/hooks/use-url-params.svelte';
  import { appSettings, applyPageSize } from '$lib/stores/settings.svelte';
  import { dbBootstrapping, dbSession } from '$lib/stores/db.svelte';
  import { errMsg } from '$lib/utils/error';
  import { formatDate, formatNumber, plural } from '$lib/utils/format.svelte';
  import { Check, Pencil, Trash2, X } from '@lucide/svelte';
  import { foldForSearch } from '$lib/utils/search';
  import { bookWritable } from '$lib/features/book/read-only';

  let {
    meta,
    noun,
    icon: Icon,
    fetch,
    rename,
    remove,
    normalize,
    nameError,
    maxLength,
    listHref,
    emptyTitle,
    emptyDescription,
    deleteHint,
    intro
  }: {
    meta: { title: string; description: string };
    /** Lowercase singular, e.g. `payee`. */
    noun: string;
    icon: Component;
    fetch: () => Promise<NamedItem[]>;
    rename: (guid: string, name: string) => Promise<unknown>;
    remove: (guid: string) => Promise<unknown>;
    normalize: (raw: string) => string;
    /** Why a normalized name can't be saved, or `null`. */
    nameError: (name: string) => string | null;
    maxLength: number;
    /** The transactions list filtered to one item (already resolved). */
    listHref: (guid: string) => string;
    emptyTitle: string;
    emptyDescription: string;
    deleteHint: string;
    /** Shown above the list, e.g. a preference that belongs with it. */
    intro?: Snippet;
  } = $props();

  // Renaming and deleting write: a read-only book lists the items only.
  const writable = $derived(bookWritable());
  const Noun = $derived(noun.charAt(0).toUpperCase() + noun.slice(1));

  let searchInput = $state('');
  const search = useDebouncedSearch(() => searchInput);
  let page = $state(1);

  useUrlParams([
    debouncedSearchParam(
      'q',
      () => search.value || null,
      (v) => {
        searchInput = v;
        search.set(v);
      }
    ),
    pageParam(
      'page',
      () => page,
      (p) => (page = p)
    )
  ]);
  useResetPageOnChange(
    () => search.value,
    () => (page = 1)
  );

  const res = useAsyncData({
    enabled: () => !!dbSession.value,
    fetch: () => fetch(),
    // Each page passes a fixed noun.
    label: untrack(() => `We couldn’t load your ${noun}s`)
  });
  const items = $derived(res.data ?? []);

  const shown = $derived.by(() => {
    const q = foldForSearch(search.value.trim());
    return q ? items.filter((item) => foldForSearch(item.name).includes(q)) : items;
  });

  const pageSize = $derived(appSettings.value.pageSize);
  const totalPages = $derived(Math.max(1, Math.ceil(shown.length / pageSize)));
  const pageItems = $derived(shown.slice((page - 1) * pageSize, page * pageSize));

  // Clamp once the data is in, so a deep link to a page that shrank lands on the last one.
  $effect(() => {
    if (res.data && page > totalPages) page = totalPages;
  });

  let editingGuid = $state<string | null>(null);
  let draft = $state('');
  let busyGuid = $state<string | null>(null);
  let confirmDeleteGuid = $state<string | null>(null);

  const draftError = $derived.by(() => {
    if (!editingGuid) return null;
    const name = normalize(draft);
    return name ? nameError(name) : `${Noun}s need a name`;
  });
  // Renaming onto another item's name merges the two; say so before saving.
  const mergeTarget = $derived.by(() => {
    if (!editingGuid) return null;
    const lower = normalize(draft).toLowerCase();
    return items.find((i) => i.guid !== editingGuid && i.name.toLowerCase() === lower) ?? null;
  });

  function clearSearch() {
    searchInput = '';
    search.set('');
  }

  function startEdit(item: NamedItem) {
    editingGuid = item.guid;
    draft = item.name;
    confirmDeleteGuid = null;
  }

  async function saveEdit(item: NamedItem) {
    if (busyGuid || draftError) return;
    const name = normalize(draft);
    if (name === item.name) {
      editingGuid = null;
      return;
    }
    busyGuid = item.guid;
    try {
      await rename(item.guid, name);
      toast.success(mergeTarget ? `Merged into ${mergeTarget.name}` : `${Noun} renamed`);
      editingGuid = null;
    } catch (e: unknown) {
      toast.error(errMsg(e, `We couldn’t rename this ${noun}`));
    } finally {
      busyGuid = null;
    }
  }

  async function handleDelete(item: NamedItem) {
    if (busyGuid) return;
    if (confirmDeleteGuid !== item.guid) {
      confirmDeleteGuid = item.guid;
      return;
    }
    busyGuid = item.guid;
    try {
      await remove(item.guid);
      confirmDeleteGuid = null;
      toast.success(`${Noun} deleted`);
    } catch (e: unknown) {
      toast.error(errMsg(e, `We couldn’t delete this ${noun}`));
    } finally {
      busyGuid = null;
    }
  }
</script>

<svelte:head>
  <title>{meta.title} · Spendo</title>
  <meta name="description" content={meta.description} />
</svelte:head>

<BookGate title={meta.title} description={meta.description}>
  <div class="page-stack">
    <PageHeader
      title={meta.title}
      description={res.data
        ? `${meta.description} · ${plural(items.length, noun)}`
        : meta.description}
    />

    {@render intro?.()}

    {#if (res.loading || dbBootstrapping.value) && !res.data}
      <TableSkeleton />
    {:else if res.data}
      {#if res.error}
        <ErrorCard message={res.error} onRetry={() => res.reload()} />
      {/if}
      {#if items.length === 0}
        <EmptyState card title={emptyTitle} description={emptyDescription}>
          {#snippet icon()}
            <Icon aria-hidden="true" class="text-muted-foreground" />
          {/snippet}
        </EmptyState>
      {:else}
        <FilterBar>
          <SearchInput
            id="{noun}s-search"
            label="Search {noun}s"
            placeholder="Search {noun}s…"
            bind:value={searchInput}
            class="grow basis-48"
          />
          {#if search.value}
            <FilterClearButton onclick={clearSearch} />
          {/if}
        </FilterBar>

        {#if shown.length === 0}
          <FilteredEmptyState title="No matching {noun}s" onClear={clearSearch} />
        {:else}
          <DimWrapper active={res.loading} class="flex flex-col gap-4">
            <TableShell>
              <Table.Header>
                <Table.Row>
                  <Table.Head>{Noun}</Table.Head>
                  <Table.Head class="text-right">Transactions</Table.Head>
                  <Table.Head>Last used</Table.Head>
                  {#if writable}
                    <Table.Head><span class="sr-only">Actions</span></Table.Head>
                  {/if}
                </Table.Row>
              </Table.Header>
              <Table.Body>
                {#each pageItems as item (item.guid)}
                  <Table.Row>
                    {#if editingGuid === item.guid}
                      <Table.Cell colspan={3}>
                        <form
                          id="rename-{item.guid}"
                          class="flex max-w-md flex-col gap-1"
                          onsubmit={(e) => {
                            e.preventDefault();
                            void saveEdit(item);
                          }}
                        >
                          <Input
                            bind:value={draft}
                            aria-label="{Noun} name"
                            maxlength={maxLength + 10}
                            aria-invalid={draftError ? true : undefined}
                            class="h-8"
                            autofocus
                            onkeydown={(e) => {
                              if (e.key === 'Escape') editingGuid = null;
                            }}
                          />
                          {#if draftError}
                            <p role="alert" class="text-xs text-destructive">{draftError}</p>
                          {:else if mergeTarget}
                            <p class="text-xs text-muted-foreground">
                              Saving merges this {noun} into {mergeTarget.name}.
                            </p>
                          {/if}
                        </form>
                      </Table.Cell>
                      <Table.Cell class="w-0 align-top">
                        <div class="flex items-center justify-end gap-0.5">
                          <Button
                            type="submit"
                            form="rename-{item.guid}"
                            variant="ghost"
                            size="icon-sm"
                            aria-label="Save {noun} name"
                            disabled={!!draftError || busyGuid !== null}
                          >
                            <Check aria-hidden="true" class="size-4" />
                          </Button>
                          <Button
                            type="button"
                            variant="ghost"
                            size="icon-sm"
                            aria-label="Cancel renaming"
                            onclick={() => (editingGuid = null)}
                          >
                            <X aria-hidden="true" class="size-4" />
                          </Button>
                        </div>
                      </Table.Cell>
                    {:else}
                      <Table.Cell class="w-full max-w-0">
                        <!-- eslint-disable svelte/no-navigation-without-resolve -- listHref resolves the path -->
                        <a
                          href={listHref(item.guid)}
                          class="block truncate font-medium hover:underline focus-visible:outline-2 focus-visible:outline-ring"
                          {@attach tooltip(item.name, { truncated: true })}
                        >
                          {item.name}
                        </a>
                        <!-- eslint-enable svelte/no-navigation-without-resolve -->
                      </Table.Cell>
                      <Table.Cell class="text-right tabular-nums">
                        {formatNumber(item.transactionCount)}
                      </Table.Cell>
                      <Table.Cell class="whitespace-nowrap text-muted-foreground">
                        {item.lastUsed ? formatDate(item.lastUsed) : 'Never'}
                      </Table.Cell>
                      {#if writable}
                        <Table.Cell class="w-0">
                          <div class="flex items-center justify-end gap-0.5">
                            <Button
                              variant="ghost"
                              size="icon-sm"
                              aria-label="Rename {noun} {item.name}"
                              {@attach tooltip('Rename')}
                              disabled={busyGuid !== null}
                              onclick={() => startEdit(item)}
                            >
                              <Pencil aria-hidden="true" class="size-4" />
                            </Button>
                            {#if confirmDeleteGuid === item.guid}
                              <Button
                                variant="destructive"
                                size="sm"
                                onclick={() => void handleDelete(item)}
                                disabled={busyGuid !== null}
                              >
                                {busyGuid === item.guid ? 'Deleting…' : 'Confirm delete'}
                              </Button>
                              <Button
                                variant="ghost"
                                size="sm"
                                onclick={() => (confirmDeleteGuid = null)}
                                disabled={busyGuid !== null}
                              >
                                Cancel
                              </Button>
                            {:else}
                              <Button
                                variant="ghost"
                                size="icon-sm"
                                class="text-destructive hover:text-destructive"
                                aria-label="Delete {noun} {item.name}"
                                {@attach tooltip(deleteHint)}
                                disabled={busyGuid !== null}
                                onclick={() => void handleDelete(item)}
                              >
                                <Trash2 aria-hidden="true" class="size-4" />
                              </Button>
                            {/if}
                          </div>
                        </Table.Cell>
                      {/if}
                    {/if}
                  </Table.Row>
                {/each}
              </Table.Body>
            </TableShell>
            <PaginationNav
              bind:page
              {totalPages}
              totalItems={shown.length}
              {pageSize}
              onPageSizeChange={(size) => applyPageSize(size, (v) => (page = v))}
            />
          </DimWrapper>
        {/if}
      {/if}
    {:else if res.error}
      <ErrorCard message={res.error} onRetry={() => res.reload()} />
    {/if}
  </div>
</BookGate>
