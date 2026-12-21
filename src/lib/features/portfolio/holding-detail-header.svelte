<script lang="ts">
  import type { Snippet } from 'svelte';
  import WriteButton from '$lib/components/shared/write-button.svelte';
  import { bookWritable } from '$lib/features/book/read-only';
  import Coins from '@lucide/svelte/icons/coins';
  import HandCoins from '@lucide/svelte/icons/hand-coins';
  import Pencil from '@lucide/svelte/icons/pencil';
  import RefreshCw from '@lucide/svelte/icons/refresh-cw';
  import PageHeader, { type Breadcrumb } from '$lib/components/layout/page-header.svelte';
  import OverflowMenu from '$lib/components/shared/overflow-menu.svelte';
  import type { PortfolioHolding } from '$lib/tauri';

  let {
    holding,
    name,
    refreshing,
    onRefresh,
    onEditSymbol,
    onEditDividends,
    onRecordDividend,
    breadcrumbs = [],
    children = undefined
  }: {
    holding: PortfolioHolding;
    name: string;
    refreshing: boolean;
    onRefresh: () => void;
    onEditSymbol: () => void;
    onEditDividends: () => void;
    onRecordDividend: () => void;
    breadcrumbs?: Breadcrumb[];
    children?: Snippet;
  } = $props();

  let writable = $derived(bookWritable());

  let positionLabel = $derived(
    holding.shares !== 0 ? null : holding.accounts.length > 0 ? 'Closed' : 'Not held'
  );
</script>

<PageHeader title={name} {breadcrumbs}>
  {#snippet description()}
    {holding.mnemonic} · {holding.namespace}{#if positionLabel}
      · {positionLabel}{/if}
  {/snippet}
  {#if children}
    {@render children()}
  {/if}
  <WriteButton variant="outline" onclick={onRefresh} disabled={refreshing}>
    <RefreshCw aria-hidden="true" class="size-4 {refreshing ? 'animate-spin' : ''}" />
    <span class="inline-grid [&>*]:col-start-1 [&>*]:row-start-1">
      <span class={refreshing ? 'invisible' : undefined} aria-hidden={refreshing || undefined}
        >Refresh prices</span
      >
      <span class={refreshing ? undefined : 'invisible'} aria-hidden={!refreshing || undefined}
        >Refreshing…</span
      >
    </span>
  </WriteButton>
  <!-- Each of these writes: a read-only book has no menu. -->
  <OverflowMenu
    actions={writable
      ? [
          { label: 'Edit Yahoo symbol', icon: Pencil, onSelect: onEditSymbol },
          {
            label: 'Record dividend',
            icon: Coins,
            onSelect: onRecordDividend
          },
          { label: 'Dividend accounts', icon: HandCoins, onSelect: onEditDividends }
        ]
      : []}
  />
</PageHeader>
