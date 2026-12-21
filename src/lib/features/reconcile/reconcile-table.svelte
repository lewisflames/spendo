<script lang="ts">
  import Amount from '$lib/components/shared/amount.svelte';
  import { tooltip } from '$lib/attachments/tooltip';
  import { resolve } from '$app/paths';
  import * as Table from '$lib/components/ui/table';
  import { Badge } from '$lib/components/ui/badge';
  import { Checkbox } from '$lib/components/ui/checkbox';
  import TableShell from '$lib/components/shared/table-shell.svelte';
  import SortHead from '$lib/components/shared/sort-head.svelte';
  import EmptyValue from '$lib/components/shared/empty-value.svelte';
  import NavRow from '$lib/components/shared/nav-row.svelte';
  import { formatDate as fmtDate, formatSignedCurrency } from '$lib/utils/format.svelte';
  import { selectionState } from '$lib/features/reconcile/math';
  import { statusFor } from '$lib/utils/reconcile';
  import { STATUS_VARIANT } from '$lib/utils/status';
  import type { ReconcileCandidate, TxSortKey } from '$lib/tauri';

  let {
    rows,
    checked,
    currency,
    duplicates,
    sortBy,
    sortDir,
    onSort,
    onToggle,
    onToggleAll,
    onRangeSelect
  }: {
    rows: ReconcileCandidate[];
    checked: Set<string>;
    currency: string;
    duplicates: Set<string>;
    sortBy: TxSortKey | null;
    sortDir: 'asc' | 'desc';
    onSort: (key: TxSortKey) => void;
    onToggle: (splitGuid: string, next: boolean) => void;
    onToggleAll: (next: boolean) => void;
    onRangeSelect: (splitGuid: string) => void;
  } = $props();

  const VIRTUAL_THRESHOLD = 80;
  const OVERSCAN = 15;
  const DEFAULT_ROW_HEIGHT = 40;

  let select = $derived(selectionState(checked, rows));
  let headerLabel = $derived(
    select === 'all'
      ? `Unmark all ${rows.length} filtered transactions`
      : `Mark all ${rows.length} filtered transactions cleared`
  );
  let fmtAmount = $derived((n: number) => formatSignedCurrency(n, currency));

  let tableWrapper = $state<HTMLDivElement | null>(null);
  let virtualized = $derived(rows.length > VIRTUAL_THRESHOLD);
  let scrollTop = $state(0);
  let viewportHeight = $state(800);
  let tableTopOffset = $state(0);

  $effect(() => {
    if (!virtualized) return;
    const scroller = document.getElementById('main-content');
    const wrapper = tableWrapper;
    if (!scroller || !wrapper) return;

    let rafId = 0;
    const measure = () => {
      rafId = 0;
      const scrollerRect = scroller.getBoundingClientRect();
      const tbody = wrapper.querySelector('tbody');
      const targetRect = (tbody ?? wrapper).getBoundingClientRect();
      scrollTop = scroller.scrollTop;
      viewportHeight = scroller.clientHeight || 800;
      tableTopOffset = targetRect.top - scrollerRect.top + scroller.scrollTop;
    };

    const schedule = () => {
      if (rafId) return;
      rafId = requestAnimationFrame(measure);
    };

    measure();
    scroller.addEventListener('scroll', schedule, { passive: true });
    window.addEventListener('resize', schedule, { passive: true });
    const ro = typeof ResizeObserver !== 'undefined' ? new ResizeObserver(schedule) : null;
    ro?.observe(scroller);
    return () => {
      if (rafId) cancelAnimationFrame(rafId);
      scroller.removeEventListener('scroll', schedule);
      window.removeEventListener('resize', schedule);
      ro?.disconnect();
    };
  });

  let visibleRange = $derived.by(() => {
    const total = rows.length;
    if (total <= VIRTUAL_THRESHOLD) {
      return { start: 0, end: total, topPad: 0, bottomPad: 0 };
    }
    const relTop = Math.max(0, scrollTop - tableTopOffset);
    const start = Math.max(0, Math.floor(relTop / DEFAULT_ROW_HEIGHT) - OVERSCAN);
    const visibleCount = Math.ceil(viewportHeight / DEFAULT_ROW_HEIGHT);
    const end = Math.min(total, start + visibleCount + OVERSCAN * 2);
    return {
      start,
      end,
      topPad: start * DEFAULT_ROW_HEIGHT,
      bottomPad: Math.max(0, (total - end) * DEFAULT_ROW_HEIGHT)
    };
  });

  let visibleRows = $derived(virtualized ? rows.slice(visibleRange.start, visibleRange.end) : rows);
</script>

<div bind:this={tableWrapper}>
  <TableShell>
    <Table.Header>
      <Table.Row>
        <Table.Head class="w-10 text-muted-foreground">
          <Checkbox
            checked={select === 'all'}
            indeterminate={select === 'some'}
            disabled={rows.length === 0}
            aria-label={headerLabel}
            onCheckedChange={(v) => onToggleAll(v === true)}
          />
        </Table.Head>
        <SortHead
          label="Date"
          active={sortBy === 'date'}
          dir={sortDir}
          onclick={() => onSort('date')}
        />
        <SortHead
          label="Description"
          active={sortBy === 'description'}
          dir={sortDir}
          onclick={() => onSort('description')}
        />
        <Table.Head class="hidden text-muted-foreground @2xl:table-cell">Counter account</Table.Head
        >
        <Table.Head class="text-muted-foreground">Status</Table.Head>
        <SortHead
          label="Amount"
          active={sortBy === 'amount'}
          dir={sortDir}
          onclick={() => onSort('amount')}
          align="right"
        />
      </Table.Row>
    </Table.Header>
    <Table.Body>
      {#if visibleRange.topPad > 0}
        <tr aria-hidden="true">
          <td colspan="5" class="border-0 p-0" style:height="{visibleRange.topPad}px"></td>
          <td class="hidden border-0 p-0 @2xl:table-cell"></td>
        </tr>
      {/if}
      {#each visibleRows as row (row.splitGuid)}
        {@const isChecked = checked.has(row.splitGuid)}
        {@const isDuplicate = duplicates.has(row.splitGuid)}
        {@const status = statusFor(isChecked ? 'c' : 'n')}
        <NavRow
          class={isChecked ? 'cursor-pointer bg-primary-soft/60 hover:bg-primary-soft' : undefined}
          onclickcapture={(e) => {
            // Capture before anything inside the row acts: shift-click marks a
            // contiguous range from the last selection, on any cell.
            if (e.shiftKey) {
              e.preventDefault();
              e.stopPropagation();
              onRangeSelect(row.splitGuid);
            }
          }}
          onNavigate={() => onToggle(row.splitGuid, !isChecked)}
        >
          <Table.Cell {@attach tooltip('Click to toggle · Shift-click for a range')}>
            <Checkbox
              checked={isChecked}
              aria-label="Mark {row.description ?? row.postDate} cleared"
              onCheckedChange={(v) => onToggle(row.splitGuid, v === true)}
            />
          </Table.Cell>
          <Table.Cell
            class="font-mono text-xs whitespace-nowrap text-muted-foreground tabular-nums"
          >
            {fmtDate(row.postDate)}
          </Table.Cell>
          <Table.Cell class="max-w-md font-medium">
            <a
              href={resolve('/transactions/[guid]', { guid: row.txGuid })}
              {@attach tooltip('Open transaction', { truncated: true })}
              class="block truncate focus-visible:outline-2 focus-visible:outline-ring"
            >
              {#if row.num}<span class="mr-1 text-muted-foreground">#{row.num}</span>{/if}
              {#if row.description}
                {row.description}
              {:else}
                <EmptyValue />
              {/if}
            </a>
            {#if row.memo}
              <p
                class="truncate text-xs font-normal text-muted-foreground"
                {@attach tooltip(row.memo, { truncated: true })}
              >
                {row.memo}
              </p>
            {/if}
          </Table.Cell>
          <Table.Cell
            class="hidden max-w-40 truncate text-sm text-muted-foreground @2xl:table-cell"
          >
            {#if row.counterAccounts.length > 0}
              <span {@attach tooltip(row.counterAccounts.join(', '))}
                >{row.counterAccounts.join(', ')}</span
              >
            {:else}
              <EmptyValue />
            {/if}
          </Table.Cell>
          <Table.Cell>
            <div class="flex flex-wrap items-center gap-1">
              <Badge variant={STATUS_VARIANT[status.tone]}>{status.label}</Badge>
              {#if isDuplicate}
                <Badge
                  variant={STATUS_VARIANT.warning}
                  {@attach tooltip(
                    'Shares a date and amount with another candidate — check for a duplicate import'
                  )}
                >
                  Duplicate?
                </Badge>
              {/if}
            </div>
          </Table.Cell>
          <Table.Cell class="text-right">
            <Amount units={row.amount} format={fmtAmount} tone />
          </Table.Cell>
        </NavRow>
      {/each}
      {#if visibleRange.bottomPad > 0}
        <tr aria-hidden="true">
          <td colspan="5" class="border-0 p-0" style:height="{visibleRange.bottomPad}px"></td>
          <td class="hidden border-0 p-0 @2xl:table-cell"></td>
        </tr>
      {/if}
    </Table.Body>
  </TableShell>
</div>
