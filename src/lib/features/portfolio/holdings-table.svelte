<script lang="ts">
  import { tooltip } from '$lib/attachments/tooltip';
  import * as Table from '$lib/components/ui/table';
  import { Badge } from '$lib/components/ui/badge';
  import { resolve } from '$app/paths';
  import Amount from '$lib/components/shared/amount.svelte';
  import TableShell from '$lib/components/shared/table-shell.svelte';
  import TableSkeleton from '$lib/components/shared/table-skeleton.svelte';
  import ToolbarSkeleton from '$lib/components/shared/toolbar-skeleton.svelte';
  import EmptyState from '$lib/components/shared/empty-state.svelte';
  import FilteredEmptyState from '$lib/components/shared/filtered-empty-state.svelte';
  import SortHead from '$lib/components/shared/sort-head.svelte';
  import NavRow from '$lib/components/shared/nav-row.svelte';
  import { ColumnsMenu } from '$lib/components/shared/columns-menu';
  import { SearchInput } from '$lib/components/shared/search-input';
  import FilterBar from '$lib/components/shared/filter-bar.svelte';
  import FilterClearButton from '$lib/components/shared/filter-clear-button.svelte';
  import { Button } from '$lib/components/ui/button';
  import Plus from '@lucide/svelte/icons/plus';
  import TrendingUp from '@lucide/svelte/icons/trending-up';
  import type { PortfolioHolding } from '$lib/tauri';
  import { STALE_PRICE_DAYS, priceStaleDays } from './price-utils';
  import { openHolding } from '$lib/utils/navigation';
  import { openAccountDialog } from '$lib/features/accounts/account-dialog-state.svelte';
  import { useDebouncedSearch } from '$lib/hooks/use-debounced-search.svelte';
  import { useTableSort } from '$lib/hooks/use-table-sort.svelte';
  import { useColumnVisibility } from '$lib/hooks/use-column-visibility.svelte';
  import { useUrlParams, debouncedSearchParam } from '$lib/hooks/use-url-params.svelte';
  import { computeRebalance, TRADE_DUST } from './rebalance';
  import {
    HOLDING_COLUMNS,
    HOLDING_DEFAULT_COLUMNS,
    HOLDING_DESC_FIRST,
    HOLDING_NARROW_HIDDEN,
    filterHoldings,
    sortHoldings,
    sumHoldingTotals,
    type HoldingColumnId,
    type HoldingSortKey
  } from './holdings-columns';
  import EmptyValue from '$lib/components/shared/empty-value.svelte';
  import {
    clampPctZero,
    formatCurrency,
    formatDate,
    resultColor,
    fmtPct,
    formatShares,
    formatAllocPct
  } from '$lib/utils/format.svelte';

  let {
    holdings = [] as PortfolioHolding[],
    currency,
    targets,
    loading = false
  }: {
    holdings: PortfolioHolding[];
    currency: string;
    targets: ReadonlyMap<string, number>;
    loading?: boolean;
  } = $props();

  let sort = useTableSort<HoldingSortKey>(
    { sortBy: 'marketValue', sortDir: 'desc' },
    HOLDING_DESC_FIRST
  );
  let sortBy = $derived(sort.sortBy);
  let sortDir = $derived(sort.sortDir);

  const cols = useColumnVisibility<HoldingColumnId>(HOLDING_DEFAULT_COLUMNS, 'cols:holdings');
  let visibleColumns = $derived(cols.visibleColumns);

  let searchInput = $state('');
  let search = useDebouncedSearch(() => searchInput);

  useUrlParams([
    debouncedSearchParam(
      'q',
      () => search.value || null,
      (v) => {
        searchInput = v;
        search.set(v);
      }
    )
  ]);

  let filteredHoldings = $derived(filterHoldings(holdings, search.value));

  let result = $derived(computeRebalance(holdings, targets));
  let rebalanceByGuid = $derived(new Map(result.rows.map((r) => [r.commodityGuid, r])));

  let skeletonCols = $derived(visibleColumns.length + 1);

  // Hiding the active sort column would leave an invisible sort in effect;
  // fall back to the always-visible name column.
  function handleHideColumn(id: HoldingColumnId) {
    if (sortBy === id) sort.toggle('name');
  }

  let sortedHoldings = $derived(sortHoldings(filteredHoldings, sortBy, sortDir, rebalanceByGuid));
  let totals = $derived(sumHoldingTotals(filteredHoldings, rebalanceByGuid));

  function fmt(n: number): string {
    return formatCurrency(n, currency);
  }
</script>

{#if loading}
  <!-- Same wrapper as the loaded toolbar + table so neither pops in late. -->
  <div class="flex flex-col gap-4">
    <ToolbarSkeleton />
    <TableSkeleton cols={skeletonCols} rows={4} />
  </div>
{:else if holdings.length === 0}
  <EmptyState
    card
    title="No investments yet"
    description="Once your book holds investments, they’ll land here."
  >
    {#snippet icon()}
      <TrendingUp aria-hidden="true" class="text-muted-foreground" />
    {/snippet}
    {#snippet action()}
      <Button variant="outline" onclick={openAccountDialog}>
        <Plus aria-hidden="true" class="size-4" />
        New account
      </Button>
    {/snippet}
  </EmptyState>
{:else}
  <!-- One wrapper so the page-level flex gap doesn’t open up between toolbar and table. -->
  <div class="flex flex-col gap-4">
    <FilterBar>
      {#snippet extra()}
        <ColumnsMenu columns={HOLDING_COLUMNS} {cols} onHide={handleHideColumn} />
      {/snippet}
      <SearchInput
        id="holdings-search"
        label="Search holdings"
        placeholder="Search by name or ticker…"
        bind:value={searchInput}
        class="grow basis-48"
      />
      {#if search.value}
        <FilterClearButton
          onclick={() => {
            searchInput = '';
            search.set('');
          }}
        />
      {/if}
    </FilterBar>
    {#if filteredHoldings.length === 0}
      <FilteredEmptyState
        title="No matching holdings"
        onClear={() => {
          searchInput = '';
          search.set('');
        }}
      />
    {:else}
      <TableShell>
        <Table.Header>
          <Table.Row class="bg-muted/75">
            <SortHead
              label="Holding"
              class="w-full max-w-0 min-w-28"
              active={sortBy === 'name'}
              dir={sortDir}
              onclick={() => sort.toggle('name')}
            />
            {#each HOLDING_COLUMNS as col (col.id)}
              {#if cols.isVisible(col.id)}
                <SortHead
                  label={col.label}
                  active={sortBy === col.id}
                  dir={sortDir}
                  onclick={() => sort.toggle(col.id)}
                  align="right"
                  class={HOLDING_NARROW_HIDDEN[col.id]}
                />
              {/if}
            {/each}
          </Table.Row>
        </Table.Header>
        <Table.Body>
          {#each sortedHoldings as h (h.commodityGuid)}
            {@const isClosed = h.shares === 0 && h.accounts.length > 0}
            {@const isWatchOnly = h.shares === 0 && h.accounts.length === 0}
            {@const rebalance = rebalanceByGuid.get(h.commodityGuid)}
            <NavRow
              onNavigate={() => openHolding(h.commodityGuid)}
              class={isClosed || isWatchOnly
                ? 'cursor-pointer text-muted-foreground hover:bg-muted/50'
                : 'cursor-pointer hover:bg-muted/50'}
            >
              <Table.Cell class="max-w-0 py-2.5">
                <!-- Real link for keyboard/AT users; the row click stays as a
                 convenience target for pointer input. -->
                <a
                  href={resolve('/portfolio/[holding]', { holding: h.commodityGuid })}
                  class="flex flex-col gap-0.5 focus-visible:outline-2 focus-visible:outline-ring"
                >
                  <span class="flex min-w-0 items-center gap-2 font-medium">
                    <span
                      class="truncate"
                      {@attach tooltip(h.fullName ?? h.mnemonic, { truncated: true })}
                      >{h.fullName ?? h.mnemonic}</span
                    >
                    {#if isClosed}
                      <Badge variant="outline" class="shrink-0 text-[10px] leading-none"
                        >Closed</Badge
                      >
                    {:else if isWatchOnly}
                      <Badge variant="outline" class="shrink-0 text-[10px] leading-none"
                        >Not held</Badge
                      >
                    {/if}
                  </span>
                  <span class="truncate text-xs text-muted-foreground">{h.mnemonic}</span>
                </a>
              </Table.Cell>
              {#if cols.isVisible('shares')}
                <Table.Cell class="py-2.5 text-right tabular-nums"
                  >{formatShares(h.shares)}</Table.Cell
                >
              {/if}
              {#if cols.isVisible('avgCost')}
                <Table.Cell class="py-2.5 text-right">
                  {#if h.shares > 0}
                    <Amount value={h.avgCostPerShare} format={fmt} weight="normal" />
                  {:else}
                    <EmptyValue />
                  {/if}
                </Table.Cell>
              {/if}
              {#if cols.isVisible('price')}
                <Table.Cell class="py-2.5 text-right {HOLDING_NARROW_HIDDEN.price}">
                  {#if h.price !== null}
                    {@const stale =
                      h.priceDate !== null && priceStaleDays(h.priceDate) > STALE_PRICE_DAYS}
                    <span
                      class={stale ? 'text-warning-text' : ''}
                      {@attach tooltip(h.priceDate === null ? undefined : formatDate(h.priceDate))}
                    >
                      <Amount value={h.price} format={fmt} weight="normal" />
                    </span>
                  {:else}
                    <EmptyValue />
                  {/if}
                </Table.Cell>
              {/if}
              {#if cols.isVisible('marketValue')}
                <Table.Cell class="py-2.5 text-right">
                  <Amount value={h.marketValue} format={fmt} />
                </Table.Cell>
              {/if}
              {#if cols.isVisible('costBasis')}
                <Table.Cell class="py-2.5 text-right">
                  <Amount value={h.costBasis} format={fmt} weight="normal" />
                </Table.Cell>
              {/if}
              {#if cols.isVisible('openBasis')}
                <Table.Cell class="py-2.5 text-right">
                  <Amount value={h.openCostBasis} format={fmt} weight="normal" />
                </Table.Cell>
              {/if}
              {#if cols.isVisible('unrealized')}
                <Table.Cell class="py-2.5 text-right">
                  {#if h.unrealizedGain !== null}
                    <Amount value={h.unrealizedGain} format={fmt} tone weight="normal" />
                  {:else}
                    <EmptyValue />
                  {/if}
                </Table.Cell>
              {/if}
              {#if cols.isVisible('realized')}
                <Table.Cell class="py-2.5 text-right {HOLDING_NARROW_HIDDEN.realized}">
                  <Amount value={h.realizedGain} format={fmt} tone weight="normal" />
                </Table.Cell>
              {/if}
              {#if cols.isVisible('dividends')}
                <Table.Cell class="py-2.5 text-right">
                  <Amount value={h.dividends} format={fmt} weight="normal" />
                </Table.Cell>
              {/if}
              {#if cols.isVisible('totalReturn')}
                <Table.Cell class="py-2.5 text-right">
                  {#if h.totalReturn !== null}
                    <Amount value={h.totalReturn} format={fmt} tone weight="normal" />
                  {:else}
                    <EmptyValue />
                  {/if}
                </Table.Cell>
              {/if}
              {#if cols.isVisible('gainLoss')}
                <Table.Cell class="py-2.5 text-right">
                  <Amount value={h.gainLoss} format={fmt} tone weight="normal" />
                </Table.Cell>
              {/if}
              {#if cols.isVisible('xirr')}
                <Table.Cell
                  class="py-2.5 text-right tabular-nums {h.xirr !== null
                    ? resultColor(clampPctZero(h.xirr))
                    : 'text-muted-foreground'}"
                >
                  {fmtPct(h.xirr)}
                </Table.Cell>
              {/if}
              {#if cols.isVisible('alloc')}
                <Table.Cell class="py-2.5 text-right tabular-nums">
                  {formatAllocPct(h.allocationPct)}
                </Table.Cell>
              {/if}
              {#if cols.isVisible('target')}
                <Table.Cell class="py-2.5 text-right tabular-nums {HOLDING_NARROW_HIDDEN.target}">
                  {#if rebalance && rebalance.targetPct > 0}
                    {formatAllocPct(rebalance.targetPct)}
                  {:else}
                    <EmptyValue />
                  {/if}
                </Table.Cell>
              {/if}
              {#if cols.isVisible('buy')}
                <Table.Cell class="py-2.5 text-right tabular-nums {HOLDING_NARROW_HIDDEN.buy}">
                  {#if rebalance && rebalance.buyAmount >= TRADE_DUST}
                    <Amount value={rebalance.buyAmount} format={fmt} />
                    {#if rebalance.buyShares !== null}
                      <span class="block text-xs text-muted-foreground"
                        >≈ {formatShares(rebalance.buyShares)} shares</span
                      >
                    {/if}
                  {:else}
                    <EmptyValue />
                  {/if}
                </Table.Cell>
              {/if}
            </NavRow>
          {/each}
        </Table.Body>
        <Table.Footer>
          <Table.Row class="border-t bg-muted/50 font-semibold">
            <Table.Cell class="py-2.5 text-xs font-semibold tracking-wider uppercase"
              >Total</Table.Cell
            >
            {#each HOLDING_COLUMNS as col (col.id)}
              {#if cols.isVisible(col.id)}
                <Table.Cell
                  class="py-2.5 text-right tabular-nums {HOLDING_NARROW_HIDDEN[col.id] ?? ''}"
                >
                  {#if col.id === 'marketValue'}
                    <Amount value={totals.marketValue} format={fmt} weight="semibold" />
                  {:else if col.id === 'costBasis'}
                    <Amount value={totals.costBasis} format={fmt} weight="semibold" />
                  {:else if col.id === 'openBasis'}
                    <Amount value={totals.openBasis} format={fmt} weight="semibold" />
                  {:else if col.id === 'unrealized'}
                    <Amount value={totals.unrealized} format={fmt} tone weight="semibold" />
                  {:else if col.id === 'realized'}
                    <Amount value={totals.realized} format={fmt} tone weight="semibold" />
                  {:else if col.id === 'dividends'}
                    <Amount value={totals.dividends} format={fmt} weight="semibold" />
                  {:else if col.id === 'totalReturn'}
                    <Amount value={totals.totalReturn} format={fmt} tone weight="semibold" />
                  {:else if col.id === 'gainLoss'}
                    <Amount value={totals.gainLoss} format={fmt} tone weight="semibold" />
                  {:else if col.id === 'xirr'}
                    <!-- Rates don’t sum: the portfolio XIRR lives on the KPI card. -->
                    <EmptyValue />
                  {:else if col.id === 'alloc'}
                    {formatAllocPct(totals.alloc)}
                  {:else if col.id === 'target'}
                    {#if totals.targetPct > 0}
                      {formatAllocPct(totals.targetPct)}
                    {:else}
                      <EmptyValue />
                    {/if}
                  {:else if col.id === 'buy'}
                    {#if totals.targetPct > 0}
                      <Amount value={totals.buyAmount} format={fmt} weight="semibold" />
                    {:else}
                      <EmptyValue />
                    {/if}
                  {/if}
                </Table.Cell>
              {/if}
            {/each}
          </Table.Row>
        </Table.Footer>
      </TableShell>
    {/if}
  </div>
{/if}
