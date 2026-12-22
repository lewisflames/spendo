<script lang="ts">
  import * as Table from '$lib/components/ui/table';
  import { resolve } from '$app/paths';
  import { clampPctZero, fmtPct, formatDateRange, resultColor } from '$lib/utils/format.svelte';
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
  import { parsePnlSection, pnlSections, type PnlSectionKey, type PnlTotalRow } from './pnl-utils';

  let {
    loading,
    error,
    onRetry,
    pnlData,
    picked = $bindable(null)
  }: {
    loading: boolean;
    error: string | null;
    onRetry?: () => void;
    pnlData: ProfitLossReport | null;
    /** The section the user chose; `null` shows the first one with activity. */
    picked?: PnlSectionKey | null;
  } = $props();

  // Backend convention (src-tauri/src/reports.rs): income and expense totals
  // are both positive; net = income - expenses.
  let sections = $derived(pnlData ? pnlSections(pnlData) : []);
  let section = $derived(
    sections.find((s) => s.key === picked) ??
      sections.find((s) => s.rows.length > 0) ??
      sections.at(0) ??
      null
  );
</script>

{#snippet numericCells(
  current: Units,
  previous: Units,
  pct: number | null,
  positiveGood: boolean,
  currentWeight: 'medium' | 'semibold',
  detailWeight: 'normal' | 'semibold',
  result = false
)}
  {@const variance = subUnits(current, previous)}
  {@const isZeroVariance = variance === 0}
  {@const isZeroPct = pct === null || pct === 0}
  <Table.Cell class="text-right">
    <Amount units={current} weight={currentWeight} tone={result} />
  </Table.Cell>
  <Table.Cell class="text-right text-muted-foreground">
    <Amount units={previous} weight={detailWeight} />
  </Table.Cell>
  <Table.Cell
    class={cn(
      'text-right whitespace-nowrap tabular-nums',
      isZeroVariance && 'text-muted-foreground'
    )}
  >
    {#if isZeroVariance}
      <EmptyValue />
    {:else}
      <Amount units={variance} tone {positiveGood} weight={detailWeight} />
    {/if}
  </Table.Cell>
  <Table.Cell
    class={cn(
      'text-right whitespace-nowrap tabular-nums',
      !isZeroPct && pct !== null
        ? resultColor(clampPctZero(pct), positiveGood)
        : 'text-muted-foreground'
    )}
  >
    {#if isZeroPct}
      <EmptyValue />
    {:else}
      {fmtPct(pct)}
    {/if}
  </Table.Cell>
{/snippet}

{#snippet pnlRows(rows: { node: PnLTreeNode; depth: number }[], positiveGood: boolean)}
  {#each rows as item (item.node.row.accountGuid)}
    {@const row = item.node.row}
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
      {@render numericCells(
        row.currentAmount,
        row.previousAmount,
        row.changePct,
        positiveGood,
        'medium',
        'normal'
      )}
    </NavRow>
  {/each}
{/snippet}

{#snippet totalRow({
  label,
  guid,
  current,
  previous,
  changePct,
  positiveGood,
  result
}: PnlTotalRow)}
  <NavRow
    onNavigate={guid !== null ? () => openAccount(guid) : null}
    class={guid !== null
      ? 'cursor-pointer border-t bg-muted/50 font-semibold hover:bg-muted/50'
      : 'border-t bg-muted/50 font-semibold'}
  >
    <Table.Cell class="text-xs font-semibold tracking-wider uppercase">
      {#if guid !== null}
        <a
          href={resolve('/accounts/[guid]', { guid })}
          class="focus-visible:outline-2 focus-visible:outline-ring">{label}</a
        >
      {:else}
        {label}
      {/if}
    </Table.Cell>
    {@render numericCells(
      current,
      previous,
      changePct,
      positiveGood,
      'semibold',
      'semibold',
      result
    )}
  </NavRow>
{/snippet}

{#if !pnlData && !loading && !error}
  <EmptyState
    card
    title="Pick a stretch of time"
    description="Choose dates above and your income and spending will show up here."
  />
{:else}
  {#if section}
    <Tabs.Root bind:value={() => section?.key ?? '', (key) => (picked = parsePnlSection(key))}>
      <Tabs.List aria-label="Cash flow section">
        {#each sections as s (s.key)}
          <Tabs.Trigger value={s.key}>{s.label}</Tabs.Trigger>
        {/each}
      </Tabs.List>
    </Tabs.Root>
  {/if}
  <ReportTable
    {loading}
    {error}
    {onRetry}
    hasData={pnlData !== null}
    isEmpty={section !== null && section.rows.length === 0}
    emptyMessage={section?.emptyMessage ?? ''}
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
    {#if section}
      {@render pnlRows(section.rows, section.positiveGood)}
      {#each section.totals as row (row.label)}
        {@render totalRow(row)}
      {/each}
    {/if}
  </ReportTable>
{/if}
