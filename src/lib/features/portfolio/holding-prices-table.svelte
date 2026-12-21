<script lang="ts" module>
  export type PriceColumnId = 'price' | 'change' | 'source';

  export const PRICE_COLUMNS: { id: PriceColumnId; label: string }[] = [
    { id: 'price', label: 'Price' },
    { id: 'change', label: 'Change' },
    { id: 'source', label: 'Source' }
  ];

  export const PRICE_DEFAULT_COLUMNS: PriceColumnId[] = ['price', 'change', 'source'];
</script>

<script lang="ts">
  import * as Table from '$lib/components/ui/table';
  import { useResetPageOnChange } from '$lib/hooks/use-page-reset.svelte';
  import Pencil from '@lucide/svelte/icons/pencil';
  import Plus from '@lucide/svelte/icons/plus';
  import TrendingUp from '@lucide/svelte/icons/trending-up';
  import { Button } from '$lib/components/ui/button';
  import Amount from '$lib/components/shared/amount.svelte';
  import TableShell from '$lib/components/shared/table-shell.svelte';
  import EmptyState from '$lib/components/shared/empty-state.svelte';
  import EmptyValue from '$lib/components/shared/empty-value.svelte';
  import { PaginationNav } from '$lib/components/shared/pagination-nav';
  import { appSettings, applyPageSize } from '$lib/stores/settings.svelte';
  import type { ColumnVisibility } from '$lib/hooks/use-column-visibility.svelte';
  import {
    clampPctZero,
    resultColor,
    formatCurrency,
    formatDate,
    fmtPct
  } from '$lib/utils/format.svelte';
  import type { PriceHistoryEntry } from '$lib/tauri';
  import { dayChangePct, priceSourceLabel } from '$lib/features/portfolio/price-utils';
  import { tooltip } from '$lib/attachments/tooltip';

  let {
    priceHistory,
    priceCurrency,
    cols,
    manualOnly = false,
    onAdd,
    onEdit
  }: {
    priceHistory: PriceHistoryEntry[];
    priceCurrency: string;
    cols: ColumnVisibility<PriceColumnId>;
    /** Priced by hand only, so the empty state doesn’t point at Yahoo. */
    manualOnly?: boolean;
    /** Add a manual price; omitted on a read-only book. */
    onAdd?: () => void;
    /** Edit a manual price; omitted on a read-only book. */
    onEdit?: (entry: PriceHistoryEntry) => void;
  } = $props();

  interface PriceRow extends PriceHistoryEntry {
    /** Day-over-day change in percent (0–100 scale); null for the oldest entry. */
    changePct: number | null;
  }

  /** Chronological (asc) pass to compute change, then newest-first for display. */
  let rowsDesc = $derived.by((): PriceRow[] => {
    const asc = [...priceHistory].sort((a, b) => (a.date < b.date ? -1 : a.date > b.date ? 1 : 0));
    const withChange: PriceRow[] = asc.map((e, i) => {
      if (i === 0) return { ...e, changePct: null };
      return {
        ...e,
        changePct: dayChangePct({ price: e.price, prevPrice: asc[i - 1].price })
      };
    });
    return withChange.reverse();
  });

  let total = $derived(rowsDesc.length);
  let pageSize = $derived(appSettings.value.pageSize);
  let totalPages = $derived(Math.max(1, Math.ceil(total / pageSize)));
  let page = $state(1);

  // Clamp back into range when the history shrinks or the page size grows.
  $effect(() => {
    if (page > totalPages) page = totalPages;
  });
  // New data (e.g. after a price refresh or holding switch) starts back on
  // page 1. Keyed on the array reference (not `.length`) so a same-length
  // data swap still resets.
  useResetPageOnChange(
    () => priceHistory,
    () => {
      page = 1;
    }
  );

  let pageRows = $derived(rowsDesc.slice((page - 1) * pageSize, page * pageSize));
  let fmtPrice = $derived((n: number) => formatCurrency(n, priceCurrency));
</script>

<!-- Price history -->
{#if total === 0}
  <EmptyState
    card
    title="No prices yet"
    description={manualOnly
      ? 'Add a price by hand to value this holding.'
      : 'Set the Yahoo symbol and hit refresh, or add a price by hand.'}
  >
    {#snippet icon()}
      <TrendingUp aria-hidden="true" class="text-muted-foreground" />
    {/snippet}
    {#snippet action()}
      {#if onAdd}
        <Button variant="outline" onclick={onAdd}>
          <Plus aria-hidden="true" class="size-4" />
          Add price
        </Button>
      {/if}
    {/snippet}
  </EmptyState>
{:else}
  <div class="flex flex-col gap-4">
    <TableShell>
      <Table.Header>
        <Table.Row>
          <Table.Head class="text-muted-foreground">Date</Table.Head>
          {#if cols.isVisible('price')}
            <Table.Head class="text-right text-muted-foreground">Price</Table.Head>
          {/if}
          {#if cols.isVisible('change')}
            <Table.Head class="text-right text-muted-foreground">Change</Table.Head>
          {/if}
          {#if cols.isVisible('source')}
            <Table.Head class="text-muted-foreground">Source</Table.Head>
          {/if}
          {#if onEdit}
            <Table.Head class="w-10"><span class="sr-only">Actions</span></Table.Head>
          {/if}
        </Table.Row>
      </Table.Header>
      <Table.Body>
        {#each pageRows as row (row.guid)}
          <Table.Row>
            <Table.Cell
              class="font-mono text-xs whitespace-nowrap text-muted-foreground tabular-nums"
            >
              {formatDate(row.date)}
            </Table.Cell>
            {#if cols.isVisible('price')}
              <Table.Cell class="text-right">
                <Amount value={row.price} format={fmtPrice} />
              </Table.Cell>
            {/if}
            {#if cols.isVisible('change')}
              <Table.Cell
                class="text-right font-mono text-xs tabular-nums {row.changePct === null
                  ? 'text-muted-foreground'
                  : resultColor(clampPctZero(row.changePct))}"
              >
                {#if row.changePct === null}
                  <EmptyValue />
                {:else}
                  {fmtPct(row.changePct)}
                {/if}
              </Table.Cell>
            {/if}
            {#if cols.isVisible('source')}
              {@const source = priceSourceLabel(row.source)}
              <Table.Cell class="whitespace-nowrap text-muted-foreground">
                {#if source === null}
                  <span
                    {@attach tooltip('Not recorded for prices fetched before Spendo kept track')}
                    ><EmptyValue /></span
                  >
                {:else}
                  {source}
                {/if}
              </Table.Cell>
            {/if}
            {#if onEdit}
              <Table.Cell class="py-1 text-right">
                {#if row.source === 'manual'}
                  <Button
                    variant="ghost"
                    size="icon"
                    class="size-8"
                    aria-label="Edit price for {formatDate(row.date)}"
                    onclick={() => onEdit(row)}
                  >
                    <Pencil aria-hidden="true" class="size-4" />
                  </Button>
                {/if}
              </Table.Cell>
            {/if}
          </Table.Row>
        {/each}
      </Table.Body>
    </TableShell>
    <PaginationNav
      bind:page
      {totalPages}
      totalItems={total}
      {pageSize}
      onPageSizeChange={(size) => applyPageSize(size, (v) => (page = v))}
    />
  </div>
{/if}
