<script lang="ts">
  import { Button } from '$lib/components/ui/button';
  import ArrowRightLeft from '@lucide/svelte/icons/arrow-right-left';
  import PencilLine from '@lucide/svelte/icons/pencil-line';
  import Store from '@lucide/svelte/icons/store';
  import Tag from '@lucide/svelte/icons/tag';
  import Trash2 from '@lucide/svelte/icons/trash';
  import X from '@lucide/svelte/icons/x';
  import { plural } from '$lib/utils/format.svelte';
  import type { BulkAction } from '$lib/tauri';

  let {
    count,
    total,
    pageFullySelected,
    allMatching,
    onSelectAllMatching,
    onClear,
    onAction
  }: {
    count: number;
    /** Every transaction matching the current filters. */
    total: number;
    pageFullySelected: boolean;
    allMatching: boolean;
    onSelectAllMatching: () => void;
    onClear: () => void;
    onAction: (kind: BulkAction['kind']) => void;
  } = $props();
  const ACTION_CLASS =
    'h-7 rounded-md px-2 text-xs font-medium text-background hover:bg-background/15 hover:text-background dark:hover:bg-background/15';
</script>

<div
  role="toolbar"
  aria-label="Bulk actions"
  class="sticky bottom-4 z-20 mx-auto flex w-fit max-w-full flex-wrap items-center gap-1.5 rounded-xl border border-background/15 bg-foreground px-3 py-1.5 text-xs text-background shadow-lg"
>
  <p class="px-1 font-medium tabular-nums" aria-live="polite">
    {allMatching ? `All ${plural(total, 'transaction')} selected` : `${count} selected`}
  </p>
  {#if pageFullySelected && !allMatching && total > count}
    <Button
      variant="link"
      size="sm"
      class="h-auto px-1 text-xs font-medium text-background underline underline-offset-2 hover:text-background/80"
      onclick={onSelectAllMatching}
    >
      Select all {plural(total, 'matching transaction')}
    </Button>
  {/if}
  <span aria-hidden="true" class="mx-0.5 hidden h-4 w-px bg-background/20 sm:inline-block"></span>
  <div class="flex flex-wrap items-center gap-0.5">
    <Button variant="ghost" size="sm" class={ACTION_CLASS} onclick={() => onAction('moveSplits')}>
      <ArrowRightLeft aria-hidden="true" />
      Move
    </Button>
    <Button
      variant="ghost"
      size="sm"
      class={ACTION_CLASS}
      onclick={() => onAction('setDescription')}
    >
      <PencilLine aria-hidden="true" />
      Rename
    </Button>
    <Button variant="ghost" size="sm" class={ACTION_CLASS} onclick={() => onAction('setPayee')}>
      <Store aria-hidden="true" />
      Payee
    </Button>
    <Button variant="ghost" size="sm" class={ACTION_CLASS} onclick={() => onAction('addTag')}>
      <Tag aria-hidden="true" />
      Tag
    </Button>
    <Button
      variant="ghost"
      size="sm"
      class="h-7 rounded-md px-2 text-xs font-medium text-[oklch(0.78_0.16_22)] hover:bg-background/15 hover:text-[oklch(0.84_0.16_22)] dark:text-[oklch(0.48_0.20_22)] dark:hover:bg-background/15 dark:hover:text-[oklch(0.42_0.20_22)]"
      onclick={() => onAction('delete')}
    >
      <Trash2 aria-hidden="true" />
      Delete
    </Button>
    <span aria-hidden="true" class="mx-0.5 h-4 w-px bg-background/20"></span>
    <Button
      variant="ghost"
      size="icon-sm"
      class="size-7 rounded-md text-background/80 hover:bg-background/15 hover:text-background dark:hover:bg-background/15"
      aria-label="Clear selection"
      onclick={onClear}
    >
      <X aria-hidden="true" class="size-3.5" />
    </Button>
  </div>
</div>
