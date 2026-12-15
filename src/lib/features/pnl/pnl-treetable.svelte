<script lang="ts">
  import * as Table from '$lib/components/ui/table';
  import { resolve } from '$app/paths';
  import {
    formatSignedSessionCurrency,
    fmtPct,
    formatDateRange,
    resultColor
  } from '$lib/utils/format.svelte';
  import { subUnits, type Units } from '$lib/utils/units';
  import Amount from '$lib/components/shared/amount.svelte';
  import NavRow from '$lib/components/shared/nav-row.svelte';
  import EmptyValue from '$lib/components/shared/empty-value.svelte';
  import { cn } from '$lib/utils';
  import { openAccount } from '$lib/utils/navigation';
  import ReportTable from '$lib/features/reports/report-table.svelte';
  import ReportAccountCell from '$lib/features/reports/report-account-cell.svelte';
  import EmptyState from '$lib/components/shared/empty-state.svelte';
  import * as Tabs from '$lib/components/ui/tabs';
  import type { ProfitLossReport } from '$lib/tauri';
  import type { PnLTreeNode } from './pnl-types';
  import { changePct } from './pnl-utils';

  let {
    loading,
    error,
    onRetry,
    pnlData,
    visibleIncomeRows,
    visibleExpenseRows
  }: {
    loading: boolean;
    error: string | null;
    onRetry?: () => void;
    pnlData: ProfitLossReport | null;
    visibleIncomeRows: { node: PnLTreeNode; depth: number }[];
    visibleExpenseRows: { node: PnLTreeNode; depth: number }[];
  } = $props();

  // Backend convention (src-tauri/src/reports.rs): income and expense totals
  // are both positive; net = income - expenses.
  let section = $state<'income' | 'expenses'>('income');

  let isIncomeEmpty = $derived(pnlData !== null && pnlData.incomeRows.length === 0);
  let isExpensesEmpty = $derived(pnlData !== null && pnlData.expenseRows.length === 0);
  let isEmpty = $derived(section === 'income' ? isIncomeEmpty : isExpensesEmpty);

  // Default to the first non-empty side when a new report arrives so users
  // don’t land on an empty tab when only the other side has activity.
  let lastPnlData = $state<ProfitLossReport | null>(null);
  $effect(() => {
    if (pnlData && pnlData !== lastPnlData) {
      lastPnlData = pnlData;
      if (pnlData.incomeRows.length === 0 && pnlData.expenseRows.length > 0) {
        section = 'expenses';
      } else if (pnlData.expenseRows.length === 0 && pnlData.incomeRows.length > 0) {
        section = 'income';
      }
    }
  });
</script>

{#snippet pnlRows(rows: { node: PnLTreeNode; depth: number }[], positiveGood: boolean)}
  {#each rows as item (item.node.row.accountGuid)}
    {@const row = item.node.row}
    {@const variance = subUnits(row.currentAmount, row.previousAmount)}
    {@const isZeroVariance = variance === 0}
    {@const isZeroPct = row.changePct === null || row.changePct === 0}
    <NavRow
      onNavigate={() => openAccount(row.accountGuid)}
      class="cursor-pointer hover:bg-muted/50"
    >
      <ReportAccountCell
        depth={item.depth}
        guid={row.accountGuid}
        name={row.accountName}
        description={row.accountDescription}
        code={row.accountCode}
      />
      <Table.Cell class="py-2.5 text-right">
        <Amount units={row.currentAmount} />
      </Table.Cell>
      <Table.Cell class="py-2.5 text-right text-muted-foreground">
        <Amount units={row.previousAmount} weight="normal" />
      </Table.Cell>
      <Table.Cell
        class={'py-2.5 text-right whitespace-nowrap tabular-nums ' +
          (!isZeroVariance ? resultColor(variance, positiveGood) : 'text-muted-foreground')}
      >
        {#if isZeroVariance}
          <EmptyValue />
        {:else}
          <Amount units={variance} format={formatSignedSessionCurrency} weight="normal" />
        {/if}
      </Table.Cell>
      <Table.Cell
        class={'py-2.5 text-right whitespace-nowrap tabular-nums ' +
          (!isZeroPct && row.changePct !== null
            ? resultColor(row.changePct, positiveGood)
            : 'text-muted-foreground')}
      >
        {#if isZeroPct}
          <EmptyValue />
        {:else}
          {fmtPct(row.changePct)}
        {/if}
      </Table.Cell>
    </NavRow>
  {/each}
{/snippet}

{#snippet totalRow(
  label: string,
  guid: string | null,
  current: Units,
  previous: Units,
  positiveGood: boolean,
  footer = false
)}
  {@const variance = subUnits(current, previous)}
  {@const pct = changePct(current, previous)}
  {@const isZeroVariance = variance === 0}
  {@const isZeroPct = pct === null || pct === 0}
  <NavRow
    onNavigate={guid !== null ? () => openAccount(guid) : null}
    class={footer
      ? guid !== null
        ? 'cursor-pointer border-t bg-muted/50 font-semibold hover:bg-muted/50'
        : 'border-t bg-muted/50 font-semibold'
      : guid !== null
        ? 'cursor-pointer border-t border-b bg-muted/50 font-semibold hover:bg-muted/50'
        : 'border-t bg-muted/50 font-semibold'}
  >
    <Table.Cell class="py-2.5 text-xs font-semibold tracking-wider uppercase">
      {#if guid !== null}
        <a
          href={resolve('/accounts/[guid]', { guid })}
          class="focus-visible:outline-2 focus-visible:outline-ring">{label}</a
        >
      {:else}
        {label}
      {/if}
    </Table.Cell>
    <Table.Cell class="py-2.5 text-right">
      <Amount units={current} weight="semibold" />
    </Table.Cell>
    <Table.Cell class="py-2.5 text-right text-muted-foreground">
      <Amount units={previous} weight="semibold" />
    </Table.Cell>
    <Table.Cell
      class={cn(
        'py-2.5 text-right whitespace-nowrap tabular-nums',
        !isZeroVariance ? resultColor(variance, positiveGood) : 'text-muted-foreground'
      )}
    >
      {#if isZeroVariance}
        <EmptyValue />
      {:else}
        <Amount units={variance} format={formatSignedSessionCurrency} weight="semibold" />
      {/if}
    </Table.Cell>
    <Table.Cell
      class={cn(
        'py-2.5 text-right whitespace-nowrap tabular-nums',
        !isZeroPct && pct !== null ? resultColor(pct, positiveGood) : 'text-muted-foreground'
      )}
    >
      {#if isZeroPct}
        <EmptyValue />
      {:else}
        {fmtPct(pct)}
      {/if}
    </Table.Cell>
  </NavRow>
{/snippet}

{#if !pnlData && !loading && !error}
  <EmptyState
    card
    title="Pick a stretch of time"
    description="Choose dates above and your income and spending will show up here."
  />
{:else}
  {#if pnlData}
    <Tabs.Root bind:value={section}>
      <Tabs.List aria-label="Cash flow section">
        <Tabs.Trigger value="income">Income</Tabs.Trigger>
        <Tabs.Trigger value="expenses">Expenses</Tabs.Trigger>
      </Tabs.List>
    </Tabs.Root>
  {/if}
  <ReportTable
    {loading}
    {error}
    {onRetry}
    hasData={pnlData !== null}
    {isEmpty}
    emptyMessage={section === 'income'
      ? 'Nothing earned in this stretch.'
      : 'Nothing spent in this stretch.'}
    skeletonCols={5}
  >
    {#snippet header()}
      <Table.Header>
        <Table.Row class="bg-muted/75">
          <Table.Head class="w-[30%] text-muted-foreground">Account</Table.Head>
          <Table.Head class="text-right whitespace-nowrap text-muted-foreground">
            Current period
            <span class="block text-xs font-normal text-muted-foreground">
              {formatDateRange(pnlData?.dateFrom, pnlData?.dateTo)}
            </span>
          </Table.Head>
          <Table.Head class="text-right whitespace-nowrap text-muted-foreground">
            Previous period
            <span class="block text-xs font-normal text-muted-foreground">
              {formatDateRange(pnlData?.prevDateFrom, pnlData?.prevDateTo)}
            </span>
          </Table.Head>
          <Table.Head class="text-right whitespace-nowrap text-muted-foreground"
            >Difference</Table.Head
          >
          <Table.Head class="text-right whitespace-nowrap text-muted-foreground">Change</Table.Head>
        </Table.Row>
      </Table.Header>
    {/snippet}
    {#if pnlData && section === 'income'}
      {@render pnlRows(visibleIncomeRows, true)}
      {@render totalRow(
        'Total income',
        pnlData.incomeRootGuid,
        pnlData.totalIncome,
        pnlData.totalIncomePrev,
        true,
        true
      )}
    {/if}
    {#if pnlData && section === 'expenses'}
      {@render pnlRows(visibleExpenseRows, false)}
      {@render totalRow(
        'Total expenses',
        pnlData.expenseRootGuid,
        pnlData.totalExpenses,
        pnlData.totalExpensesPrev,
        false,
        true
      )}
    {/if}
  </ReportTable>
{/if}
