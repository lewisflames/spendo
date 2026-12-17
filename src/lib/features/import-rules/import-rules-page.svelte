<script lang="ts">
  import { tooltip } from '$lib/attachments/tooltip';
  import * as Table from '$lib/components/ui/table';
  import { Badge } from '$lib/components/ui/badge';
  import { Button } from '$lib/components/ui/button';
  import WriteButton from '$lib/components/shared/write-button.svelte';
  import { bookWritable } from '$lib/features/book/read-only';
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
  import AccountLabel from '$lib/features/accounts/account-label.svelte';
  import { flattenAccountsForPicker } from '$lib/features/accounts/account-picker-utils';
  import { PAGE_META } from '$lib/features/nav/page-meta';
  import { useAsyncData } from '$lib/hooks/use-async-data.svelte';
  import { useDebouncedSearch } from '$lib/hooks/use-debounced-search.svelte';
  import { useResetPageOnChange } from '$lib/hooks/use-page-reset.svelte';
  import { debouncedSearchParam, pageParam, useUrlParams } from '$lib/hooks/use-url-params.svelte';
  import { dbBootstrapping, dbSession } from '$lib/stores/db.svelte';
  import { appSettings, applyPageSize } from '$lib/stores/settings.svelte';
  import {
    deleteImportRule,
    fetchAccounts,
    fetchImportRules,
    moveImportRule,
    type ImportRule
  } from '$lib/tauri';
  import { errMsg } from '$lib/utils/error';
  import { plural } from '$lib/utils/format.svelte';
  import { foldForSearch, matchesFolded } from '$lib/utils/search';
  import { ArrowDown, ArrowUp, ListFilter, Pencil, Plus, Trash2 } from '@lucide/svelte';
  import ImportRuleDialog from './import-rule-dialog.svelte';
  import { ruleListHref } from './import-rule-utils';

  const meta = PAGE_META.importRules;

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

  const rulesRes = useAsyncData({
    enabled: () => !!dbSession.value,
    fetch: fetchImportRules,
    label: 'We couldn’t load your import rules'
  });
  const accountsRes = useAsyncData({
    enabled: () => !!dbSession.value,
    fetch: fetchAccounts,
    label: 'We couldn’t load your accounts'
  });

  const rules = $derived(rulesRes.data ?? []);
  const pickerOptions = $derived(
    flattenAccountsForPicker(accountsRes.data?.trees, { hidePlaceholders: true })
  );
  const accountTypes = $derived(
    new Map(flattenAccountsForPicker(accountsRes.data?.trees).map((a) => [a.guid, a.accountType]))
  );

  const searching = $derived(search.value.trim() !== '');
  const shown = $derived.by(() => {
    const q = foldForSearch(search.value.trim());
    if (!q) return rules;
    return rules.filter((r) => matchesFolded(r.pattern, q) || matchesFolded(r.accountName, q));
  });

  const pageSize = $derived(appSettings.value.pageSize);
  const totalPages = $derived(Math.max(1, Math.ceil(shown.length / pageSize)));
  const pageRules = $derived(shown.slice((page - 1) * pageSize, page * pageSize));

  $effect(() => {
    if (rulesRes.data && page > totalPages) page = totalPages;
  });

  let dialogOpen = $state(false);
  let editingRule = $state<ImportRule | null>(null);
  let movingId = $state<number | null>(null);
  let deletingId = $state<number | null>(null);
  let confirmDeleteId = $state<number | null>(null);
  const busy = $derived(movingId !== null || deletingId !== null);

  function clearSearch() {
    searchInput = '';
    search.set('');
  }

  // Rules live in the book: a read-only one lists them without the edits.
  const writable = $derived(bookWritable());

  function openCreate() {
    editingRule = null;
    dialogOpen = true;
  }

  function openEdit(rule: ImportRule) {
    editingRule = rule;
    dialogOpen = true;
  }

  /** Position in the full priority order, whatever page or search shows it. */
  const rank = (rule: ImportRule) => rules.findIndex((r) => r.id === rule.id);

  async function moveRule(rule: ImportRule, direction: -1 | 1) {
    if (busy || searching) return;
    const index = rank(rule);
    if (index < 0 || !rules[index + direction]) return;
    movingId = rule.id;
    try {
      // One transactional backend swap: a half-applied pair can no longer
      // leave both rules at the same priority.
      await moveImportRule(rule.id, direction);
      // Follow the rule onto the next page when it crosses the edge.
      page = Math.floor((index + direction) / pageSize) + 1;
      rulesRes.reload();
    } catch (e: unknown) {
      toast.error(errMsg(e, 'We couldn’t reorder your rules'));
    } finally {
      movingId = null;
    }
  }

  async function handleDelete(rule: ImportRule) {
    if (deletingId !== null) return;
    if (confirmDeleteId !== rule.id) {
      confirmDeleteId = rule.id;
      return;
    }
    deletingId = rule.id;
    try {
      await deleteImportRule(rule.id);
      confirmDeleteId = null;
      rulesRes.reload();
      toast.success('Import rule deleted');
    } catch (e: unknown) {
      toast.error(errMsg(e, 'We couldn’t delete this rule'));
    } finally {
      deletingId = null;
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
      description={rulesRes.data
        ? `${meta.description} · ${plural(rules.length, 'rule')}`
        : meta.description}
    >
      {#if dbSession.value}
        <WriteButton onclick={openCreate}>
          <Plus aria-hidden="true" class="size-4" />
          Add rule
        </WriteButton>
      {/if}
    </PageHeader>

    <p class="text-sm text-muted-foreground">
      When an imported row’s description matches a rule, it goes straight to that category; the
      first match from the top wins. Rows no rule matches fall back to the account picked while
      mapping the CSV.
    </p>

    {#if accountsRes.error}
      <ErrorCard message={accountsRes.error} onRetry={() => accountsRes.reload()} />
    {/if}

    {#if (rulesRes.loading || dbBootstrapping.value) && !rulesRes.data}
      <TableSkeleton cols={4} />
    {:else if rulesRes.data}
      {#if rulesRes.error}
        <ErrorCard message={rulesRes.error} onRetry={() => rulesRes.reload()} />
      {/if}
      {#if rules.length === 0}
        <EmptyState
          card
          title="No import rules"
          description="Tell Spendo where to file rows whose description matches some text."
        >
          {#snippet icon()}
            <ListFilter aria-hidden="true" class="text-muted-foreground" />
          {/snippet}
          {#snippet action()}
            <WriteButton onclick={openCreate}>
              <Plus aria-hidden="true" class="size-4" />
              Add rule
            </WriteButton>
          {/snippet}
        </EmptyState>
      {:else}
        <FilterBar>
          <SearchInput
            id="import-rules-search"
            label="Search import rules"
            placeholder="Search rules or categories…"
            bind:value={searchInput}
            class="grow basis-48"
          />
          {#if search.value}
            <FilterClearButton onclick={clearSearch} />
          {/if}
        </FilterBar>

        {#if shown.length === 0}
          <FilteredEmptyState title="No matching rules" onClear={clearSearch} />
        {:else}
          <DimWrapper active={rulesRes.loading} class="flex flex-col gap-4">
            <TableShell>
              <Table.Header>
                <Table.Row>
                  <Table.Head class="text-right">#</Table.Head>
                  <Table.Head>Pattern</Table.Head>
                  <Table.Head>Match</Table.Head>
                  <Table.Head>Category</Table.Head>
                  {#if writable}
                    <Table.Head><span class="sr-only">Actions</span></Table.Head>
                  {/if}
                </Table.Row>
              </Table.Header>
              <Table.Body>
                {#each pageRules as rule (rule.id)}
                  {@const index = rank(rule)}
                  <Table.Row>
                    <Table.Cell class="w-0 text-right text-muted-foreground tabular-nums">
                      {index + 1}
                    </Table.Cell>
                    <Table.Cell class="w-1/2 max-w-0">
                      <span
                        class="block truncate font-medium"
                        {@attach tooltip(rule.pattern, { truncated: true })}
                      >
                        {rule.pattern}
                      </span>
                    </Table.Cell>
                    <Table.Cell class="whitespace-nowrap">
                      <Badge variant="outline">
                        {rule.matchType === 'equals' ? 'Exact match' : 'Contains'}
                      </Badge>
                    </Table.Cell>
                    <Table.Cell class="w-1/2 max-w-0">
                      <!-- eslint-disable svelte/no-navigation-without-resolve -- ruleListHref resolves the path -->
                      <a
                        href={ruleListHref(rule.accountGuid, accountTypes.get(rule.accountGuid))}
                        class="block truncate hover:underline focus-visible:outline-2 focus-visible:outline-ring"
                        aria-label="Transactions in {rule.accountName}"
                      >
                        <AccountLabel
                          name={rule.accountName}
                          description={rule.accountDescription}
                          code={rule.accountCode}
                        />
                      </a>
                      <!-- eslint-enable svelte/no-navigation-without-resolve -->
                    </Table.Cell>
                    {#if writable}
                      <Table.Cell class="w-0">
                        <div class="flex items-center justify-end gap-0.5">
                          <Button
                            variant="ghost"
                            size="icon-sm"
                            aria-label="Move rule up"
                            {@attach tooltip(searching ? 'Clear the search to reorder' : 'Move up')}
                            disabled={searching || index === 0 || busy}
                            onclick={() => void moveRule(rule, -1)}
                          >
                            <ArrowUp aria-hidden="true" class="size-4" />
                          </Button>
                          <Button
                            variant="ghost"
                            size="icon-sm"
                            aria-label="Move rule down"
                            {@attach tooltip(
                              searching ? 'Clear the search to reorder' : 'Move down'
                            )}
                            disabled={searching || index === rules.length - 1 || busy}
                            onclick={() => void moveRule(rule, 1)}
                          >
                            <ArrowDown aria-hidden="true" class="size-4" />
                          </Button>
                          <Button
                            variant="ghost"
                            size="icon-sm"
                            aria-label="Edit import rule"
                            {@attach tooltip('Edit')}
                            disabled={deletingId !== null}
                            onclick={() => openEdit(rule)}
                          >
                            <Pencil aria-hidden="true" class="size-4" />
                          </Button>
                          {#if confirmDeleteId === rule.id}
                            <Button
                              variant="destructive"
                              size="sm"
                              onclick={() => void handleDelete(rule)}
                              disabled={deletingId !== null}
                            >
                              {deletingId === rule.id ? 'Deleting…' : 'Confirm delete'}
                            </Button>
                            <Button
                              variant="ghost"
                              size="sm"
                              onclick={() => (confirmDeleteId = null)}
                              disabled={deletingId !== null}
                            >
                              Cancel
                            </Button>
                          {:else}
                            <Button
                              variant="ghost"
                              size="icon-sm"
                              class="text-destructive hover:text-destructive"
                              aria-label="Delete import rule"
                              {@attach tooltip('Delete')}
                              disabled={deletingId !== null}
                              onclick={() => void handleDelete(rule)}
                            >
                              <Trash2 aria-hidden="true" class="size-4" />
                            </Button>
                          {/if}
                        </div>
                      </Table.Cell>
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
    {:else if rulesRes.error}
      <ErrorCard message={rulesRes.error} onRetry={() => rulesRes.reload()} />
    {/if}
  </div>
</BookGate>

<ImportRuleDialog
  bind:open={dialogOpen}
  options={pickerOptions}
  rule={editingRule}
  nextPriority={rules.reduce((max, rule) => Math.max(max, rule.priority), 0) + 1}
  onSaved={() => rulesRes.reload()}
/>
