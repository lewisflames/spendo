<script lang="ts">
  import { tooltip } from '$lib/attachments/tooltip';
  import * as Popover from '$lib/components/ui/popover';
  import ChevronDown from '@lucide/svelte/icons/chevron-down';
  import X from '@lucide/svelte/icons/x';
  import type { ToolbarFilter } from './types';

  let {
    filter,
    id
  }: {
    filter: ToolbarFilter & { value: string };
    /** Id of the chip's first button (the picker, else the remove button). */
    id: string;
  } = $props();

  let open = $state(false);
</script>

<!-- Two sibling buttons (change, remove), never one inside the other. -->
<div
  role="group"
  aria-label="{filter.label} filter"
  class="inline-flex h-8 max-w-64 min-w-0 items-center rounded-lg border border-primary/25 bg-primary-soft text-xs font-medium text-primary-text"
>
  {#if filter.picker}
    <Popover.Root bind:open>
      <Popover.Trigger
        {id}
        class="inline-flex h-full min-w-0 items-center gap-1 rounded-l-lg pr-1 pl-2.5 transition-colors outline-none hover:bg-primary/10 focus-visible:ring-3 focus-visible:ring-ring/50"
      >
        <span class="font-normal">{filter.label}:</span>
        <span class="truncate" {@attach tooltip(filter.value, { truncated: true })}>
          {filter.value}
        </span>
        <ChevronDown aria-hidden="true" class="size-3.5 shrink-0 opacity-75" />
      </Popover.Trigger>
      <Popover.Content class="w-64 p-0" align="start">
        {@render filter.picker(() => (open = false))}
      </Popover.Content>
    </Popover.Root>
  {:else}
    <span class="inline-flex min-w-0 items-center gap-1 pr-1 pl-2.5">
      <span class="font-normal">{filter.label}:</span>
      <span class="truncate" {@attach tooltip(filter.value, { truncated: true })}>
        {filter.value}
      </span>
    </span>
  {/if}
  <button
    type="button"
    id={filter.picker ? undefined : id}
    class="mr-0.5 shrink-0 rounded-md p-1 transition-colors outline-none hover:bg-primary/10 focus-visible:ring-3 focus-visible:ring-ring/50"
    aria-label="Stop filtering by {filter.value}"
    {@attach tooltip('Remove filter')}
    onclick={() => filter.clear()}
  >
    <X aria-hidden="true" class="size-3.5" />
  </button>
</div>
