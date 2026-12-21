<script lang="ts" module>
  export type TransactionColumnId =
    'date' | 'payee' | 'num' | 'accounts' | 'amount' | 'transfer' | 'status' | 'runningBalance';

  export const TRANSACTION_COLUMNS: { id: TransactionColumnId; label: string }[] = [
    { id: 'date', label: 'Date' },
    { id: 'payee', label: 'Payee' },
    { id: 'num', label: 'Number' },
    { id: 'accounts', label: 'Accounts' },
    { id: 'amount', label: 'Amount' }
  ];

  export const TRANSACTION_DEFAULT_COLUMNS: TransactionColumnId[] = [
    'date',
    'payee',
    'accounts',
    'amount'
  ];
</script>

<script lang="ts">
  import Amount from '$lib/components/shared/amount.svelte';
  import { tooltip } from '$lib/attachments/tooltip';
  import { resolve } from '$app/paths';
  import * as Table from '$lib/components/ui/table';
  import { Badge } from '$lib/components/ui/badge';
  import { Checkbox } from '$lib/components/ui/checkbox';
  import { formatDate as fmtDate, formatSignedCurrency } from '$lib/utils/format.svelte';
  import TableShell from '$lib/components/shared/table-shell.svelte';
  import SortHead from '$lib/components/shared/sort-head.svelte';
  import NavRow from '$lib/components/shared/nav-row.svelte';
  import EmptyValue from '$lib/components/shared/empty-value.svelte';
  import { openTransaction } from '$lib/utils/navigation';
  import { statusFor } from '$lib/utils/reconcile';
  import TagBadges from '$lib/features/tags/tag-badges.svelte';
  import { payeeListHref } from '$lib/features/payees/payee-utils';
  import { pageSelectionState } from './bulk-edit';
  import { accountFlow, accountFlowText } from './account-flow';
  import ArrowRight from '@lucide/svelte/icons/arrow-right';
  import CircleCheck from '@lucide/svelte/icons/circle-check';
  import CircleDot from '@lucide/svelte/icons/circle-dot';
  import type { DetailTransaction, TransactionRow, TxSortKey } from '$lib/tauri';
  import type { AccountFlow } from './account-flow';
  import { fromUnits } from '$lib/utils/units';
  import { cn } from '$lib/utils';

  let {
    transactions = [],
    currency = 'EUR',
    sortBy = null,
    sortDir = 'desc',
    onSort,
    variant = 'all',
    visibleColumns,
    selected = null,
    onToggle,
    onToggleAll,
    onRangeSelect
  }: {
    transactions?: TransactionRow[] | DetailTransaction[];
    currency?: string;
    sortBy?: TxSortKey | null;
    sortDir?: 'asc' | 'desc';
    /** Direction handling lives with the caller’s sort state; just report the key. */
    onSort?: (key: TxSortKey) => void;
    /** `account` adds Transfer/Status/Amount/Balance columns for the ledger view. */
    variant?: 'all' | 'account';
    /** Every column is visible when omitted. */
    visibleColumns?: TransactionColumnId[];
    /** Bulk-edit selection (all-transactions table); adds a checkbox column when set. */
    selected?: Pick<Map<string, unknown>, 'has'> | null;
    onToggle?: (txn: TransactionRow, next: boolean) => void;
    onToggleAll?: (next: boolean) => void;
    /** Shift-click on any cell: select from the last toggled row to this one. */
    onRangeSelect?: (guid: string) => void;
  } = $props();

  let selectable = $derived(variant === 'all' && !!selected);
  let headerState = $derived(selected ? pageSelectionState(selected, transactions) : 'none');

  function isDetail(txn: TransactionRow | DetailTransaction): txn is DetailTransaction {
    return variant === 'account' && 'counterAccounts' in txn;
  }

  function isVisible(id: TransactionColumnId): boolean {
    return visibleColumns ? visibleColumns.includes(id) : true;
  }

  function totalOf(txn: TransactionRow | DetailTransaction): number {
    return fromUnits(isDetail(txn) ? txn.amount : (txn as TransactionRow).totalAmount);
  }

  // Date is fixed in the account ledger; only the all-transactions table can hide it.
  let showDate = $derived(variant !== 'all' || isVisible('date'));
  // Inline `#num` under the description is redundant once that column is shown.
  let showInlineNum = $derived(variant !== 'all' || !isVisible('num'));

  /** Tags fit on the description's line: a couple, then "+N". */
  const INLINE_TAGS = 2;

  // The text columns share what the date and amounts leave, and truncate:
  // `max-w-0` lets a cell shrink below its text in an auto-layout table, and
  // the minimums still fit Amount in at the 900 px window with the sidebar open.
  // The ledger has a running balance too, so there Payee and Transfer drop out
  // of a column that narrow (`e2e/window-widths.spec.ts`).
  const WIDTH = {
    all: {
      payee: 'w-[17%] max-w-0 min-w-20',
      description: 'w-[40%] max-w-0 min-w-24',
      accounts: 'w-[33%] max-w-0 min-w-24'
    },
    account: {
      payee: 'hidden w-[20%] max-w-0 min-w-20 @2xl:table-cell',
      description: 'w-[50%] max-w-0 min-w-24',
      transfer: 'hidden w-[30%] max-w-0 min-w-20 @2xl:table-cell'
    }
  };
  let payeeWidth = $derived(WIDTH[variant].payee);
  let fmtAmount = $derived((n: number) => formatSignedCurrency(n, currency));
</script>

{#snippet multiValue(values: string[])}
  {#if values.length === 0}
    <EmptyValue />
  {:else}
    <div class="flex items-center gap-1">
      <span class="min-w-0 truncate">{values[0]}</span>
      {#if values.length > 1}
        <Badge variant="outline" class="shrink-0 text-[10px] leading-none"
          >+{values.length - 1} more</Badge
        >
      {/if}
    </div>
  {/if}
{/snippet}

{#snippet flowCell(flow: AccountFlow)}
  {#if flow.kind === 'none'}
    <EmptyValue />
  {:else if flow.kind === 'single'}
    <span class="block truncate" {@attach tooltip(flow.account, { truncated: true })}
      >{flow.account}</span
    >
  {:else if flow.kind === 'flow'}
    <!-- Reads "Card → Groceries"; the arrow is spoken as "to". -->
    <div class="flex min-w-0 items-center gap-1" {@attach tooltip(accountFlowText(flow))}>
      <span class="min-w-0 truncate">{flow.from}</span>
      <ArrowRight aria-hidden="true" class="size-3.5 shrink-0" />
      <span class="sr-only">to</span>
      <span class="min-w-0 truncate">{flow.to}</span>
    </div>
  {:else}
    <span {@attach tooltip(flow.accounts.join(', '))}>
      <Badge variant="muted" class="font-normal">Split</Badge>
      <span class="sr-only">: {flow.accounts.join(', ')}</span>
    </span>
  {/if}
{/snippet}

{#snippet statusMarker(state: string | null)}
  <!-- New rows stay blank: the normal state is the quiet one. -->
  {#if state === 'y' || state === 'c'}
    {@const status = statusFor(state)}
    <span class="inline-flex align-middle" {@attach tooltip(status.label)}>
      {#if state === 'y'}
        <CircleCheck aria-hidden="true" class="size-4 text-muted-foreground" />
      {:else}
        <CircleDot aria-hidden="true" class="size-4 text-warning" />
      {/if}
      <span class="sr-only">{status.label}</span>
    </span>
  {/if}
{/snippet}

<TableShell>
  <Table.Header>
    <Table.Row>
      {#if selectable}
        <Table.Head class="w-10 text-muted-foreground">
          <Checkbox
            checked={headerState === 'all'}
            indeterminate={headerState === 'some'}
            aria-label={headerState === 'all'
              ? 'Deselect the transactions on this page'
              : 'Select the transactions on this page'}
            onCheckedChange={(v) => onToggleAll?.(v === true)}
          />
        </Table.Head>
      {/if}
      {#if showDate}
        <SortHead
          label="Date"
          active={sortBy === 'date'}
          dir={sortDir}
          onclick={onSort ? () => onSort('date') : undefined}
        />
      {/if}
      {#if isVisible('payee')}
        <Table.Head class={cn('text-muted-foreground', payeeWidth)}>Payee</Table.Head>
      {/if}
      <SortHead
        label="Description"
        class={WIDTH[variant].description}
        active={sortBy === 'description'}
        dir={sortDir}
        onclick={onSort ? () => onSort('description') : undefined}
      />
      {#if variant === 'all'}
        {#if isVisible('num')}
          <Table.Head class="text-muted-foreground">Number</Table.Head>
        {/if}
        {#if isVisible('accounts')}
          <Table.Head class="text-muted-foreground">Accounts</Table.Head>
        {/if}
        {#if isVisible('amount')}
          <SortHead
            label="Amount"
            active={sortBy === 'amount'}
            dir={sortDir}
            onclick={onSort ? () => onSort('amount') : undefined}
            align="right"
          />
        {/if}
      {:else}
        {#if isVisible('transfer')}
          <Table.Head class={cn('text-muted-foreground', WIDTH.account.transfer)}
            >Transfer</Table.Head
          >
        {/if}
        {#if isVisible('status')}
          <Table.Head class="w-8 px-0 text-center text-muted-foreground">
            <span class="sr-only">Status</span>
          </Table.Head>
        {/if}
        {#if isVisible('amount')}
          <SortHead
            label="Amount"
            active={sortBy === 'amount'}
            dir={sortDir}
            onclick={onSort ? () => onSort('amount') : undefined}
            align="right"
          />
        {/if}
        {#if isVisible('runningBalance')}
          <Table.Head class="text-right text-muted-foreground">Balance</Table.Head>
        {/if}
      {/if}
    </Table.Row>
  </Table.Header>
  <Table.Body>
    {#each transactions as txn (txn.guid)}
      {@const isSelected = selectable && !!selected?.has(txn.guid)}
      <NavRow
        onNavigate={() => openTransaction(txn.guid)}
        onclickcapture={selectable
          ? (e) => {
              // Capture before the row navigates or the checkbox toggles:
              // shift-click selects a contiguous range, on any cell.
              if (!e.shiftKey) return;
              e.preventDefault();
              e.stopPropagation();
              onRangeSelect?.(txn.guid);
            }
          : null}
        class={isSelected ? 'cursor-pointer bg-primary-soft/75 hover:bg-primary-soft' : undefined}
      >
        {#if selectable}
          <!-- The label fills the cell so a near-miss toggles instead of
               opening the row (the row-click guard ignores labels). -->
          <Table.Cell class="w-10 py-0">
            <label
              class="flex cursor-pointer items-center py-(--row-py)"
              {@attach tooltip('Shift-click for a range')}
            >
              <Checkbox
                checked={isSelected}
                aria-label="Select {txn.description ?? fmtDate(txn.postDate)}"
                onCheckedChange={(v) => onToggle?.(txn as TransactionRow, v === true)}
              />
            </label>
          </Table.Cell>
        {/if}
        {#if showDate}
          <Table.Cell
            class="font-mono text-xs whitespace-nowrap text-muted-foreground tabular-nums"
          >
            {fmtDate(txn.postDate)}
          </Table.Cell>
        {/if}
        {#if isVisible('payee')}
          <Table.Cell class={cn('text-muted-foreground', payeeWidth)}>
            {#if txn.payee}
              <!-- Opens the list filtered to this payee; the row click ignores links. -->
              <!-- eslint-disable svelte/no-navigation-without-resolve -- payeeListHref resolves the path -->
              <a
                class="block truncate hover:text-foreground hover:underline focus-visible:outline-2 focus-visible:outline-ring"
                href={payeeListHref(txn.payee.guid)}
                {@attach tooltip(`Show only ${txn.payee.name}`)}
              >
                {txn.payee.name}
              </a>
              <!-- eslint-enable svelte/no-navigation-without-resolve -->
            {:else}
              <EmptyValue />
            {/if}
          </Table.Cell>
        {/if}
        <Table.Cell class={cn('font-medium', WIDTH[variant].description)}>
          <!-- Tags sit on the description's line so every row keeps one height;
               a narrow cell leaves them to the transaction page. -->
          <div class="@container flex min-w-0 items-center gap-2">
            <!-- Accessible link target for keyboard/middle-click; the row click
                   is a convenience shortcut. Its event must keep bubbling so
                   SvelteKit’s router can intercept it. -->
            <a
              class="block min-w-0 truncate focus-visible:outline-2 focus-visible:outline-ring"
              href={resolve('/transactions/[guid]', { guid: txn.guid })}
              {@attach tooltip(txn.description ?? undefined, { truncated: true })}
            >
              {#if txn.num && showInlineNum}<span class="mr-1 text-muted-foreground"
                  >#{txn.num}</span
                >{/if}
              {#if txn.description}
                {txn.description}
              {:else}
                <EmptyValue />
              {/if}
            </a>
            {#if 'tags' in txn && txn.tags.length > 0}
              <TagBadges
                tags={txn.tags}
                limit={INLINE_TAGS}
                class="hidden shrink-0 @[13rem]:flex [&_a]:max-w-28"
              />
            {/if}
          </div>
          {#if txn.notes}
            <p
              class="truncate text-xs font-normal text-muted-foreground"
              {@attach tooltip(txn.notes, { truncated: true })}
            >
              {txn.notes}
            </p>
          {/if}
        </Table.Cell>
        {#if variant === 'all'}
          {#if isVisible('num')}
            <Table.Cell
              class="font-mono text-xs whitespace-nowrap text-muted-foreground tabular-nums"
            >
              {#if txn.num}
                {txn.num}
              {:else}
                <EmptyValue />
              {/if}
            </Table.Cell>
          {/if}
          {#if isVisible('accounts')}
            {@const flow = accountFlow(txn.splits)}
            <Table.Cell class={cn('text-muted-foreground', WIDTH.all.accounts)}>
              {@render flowCell(flow)}
            </Table.Cell>
          {/if}
          {#if isVisible('amount')}
            <Table.Cell class="text-right">
              <Amount value={totalOf(txn)} format={fmtAmount} />
            </Table.Cell>
          {/if}
        {:else if isDetail(txn)}
          {#if isVisible('transfer')}
            <Table.Cell
              class={cn('text-muted-foreground', WIDTH.account.transfer)}
              {@attach tooltip(txn.counterAccounts.join(', '))}
            >
              {@render multiValue(txn.counterAccounts)}
            </Table.Cell>
          {/if}
          {#if isVisible('status')}
            <Table.Cell class="w-8 px-0 text-center">
              {@render statusMarker(txn.reconcileState)}
            </Table.Cell>
          {/if}
          {#if isVisible('amount')}
            <Table.Cell class="text-right">
              <Amount units={txn.amount} format={fmtAmount} />
            </Table.Cell>
          {/if}
          {#if isVisible('runningBalance')}
            <Table.Cell class="text-right">
              <Amount units={txn.runningBalance} />
            </Table.Cell>
          {/if}
        {/if}
      </NavRow>
    {/each}
  </Table.Body>
</TableShell>
