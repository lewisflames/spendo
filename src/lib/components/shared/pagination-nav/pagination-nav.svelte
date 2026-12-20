<script lang="ts">
  import { Button } from '$lib/components/ui/button';
  import * as Select from '$lib/components/ui/select';
  import { PAGE_SIZE_OPTIONS } from '$lib/stores/settings.svelte';
  import { formatNumber } from '$lib/utils/format.svelte';
  import ArrowLeft from '@lucide/svelte/icons/arrow-left';
  import ArrowRight from '@lucide/svelte/icons/arrow-right';

  let {
    page = $bindable(1),
    totalPages = 1,
    pageSize,
    totalItems,
    onPageSizeChange
  }: {
    page?: number;
    totalPages?: number;
    pageSize?: number;
    /** Total row count across all pages; renders "Showing X–Y of Z" instead of "Page X of Y". */
    totalItems?: number;
    onPageSizeChange?: (size: number) => void;
  } = $props();

  const hasPageSize = $derived(pageSize !== undefined && !!onPageSizeChange);

  const rangeLabel = $derived.by(() => {
    if (totalItems === undefined || pageSize === undefined) return null;
    if (totalItems === 0) return 'Showing 0 of 0';
    const from = (page - 1) * pageSize + 1;
    const to = Math.min(page * pageSize, totalItems);
    return `Showing ${formatNumber(from)}–${formatNumber(to)} of ${formatNumber(totalItems)}`;
  });
</script>

<div class="flex flex-wrap items-center justify-between gap-2 pt-0.5 text-xs">
  <p class="text-muted-foreground tabular-nums">
    {#if rangeLabel}
      {rangeLabel}
    {:else}
      Page {page} of {totalPages}
    {/if}
  </p>
  <div class="flex items-center gap-2">
    {#if hasPageSize}
      <p class="text-muted-foreground">Rows per page</p>
      <Select.Root
        type="single"
        value={String(pageSize)}
        onValueChange={(v) => onPageSizeChange?.(Number(v))}
        items={PAGE_SIZE_OPTIONS.map((opt) => ({ value: String(opt), label: String(opt) }))}
      >
        <Select.Trigger
          size="sm"
          class="h-7 w-16 bg-card font-mono text-xs tabular-nums"
          aria-label="Rows per page: {pageSize}"
        >
          <Select.Value />
        </Select.Trigger>
        <Select.Content>
          {#each PAGE_SIZE_OPTIONS as opt (opt)}
            <Select.Item value={String(opt)} label={String(opt)}>{opt}</Select.Item>
          {/each}
        </Select.Content>
      </Select.Root>
    {/if}
    {#if rangeLabel && totalPages > 1}
      <span class="hidden font-mono text-muted-foreground tabular-nums @lg:inline">
        Page {page} / {totalPages}
      </span>
    {/if}
    <div class="flex items-center gap-1.5">
      <Button
        variant="outline"
        size="sm"
        class="bg-card text-xs"
        disabled={page <= 1}
        onclick={() => page--}
      >
        <ArrowLeft aria-hidden="true" class="size-3.5" />
        Previous
      </Button>
      <Button
        variant="outline"
        size="sm"
        class="bg-card text-xs"
        disabled={page >= totalPages}
        onclick={() => page++}
      >
        Next
        <ArrowRight aria-hidden="true" class="size-3.5" />
      </Button>
    </div>
  </div>
</div>
