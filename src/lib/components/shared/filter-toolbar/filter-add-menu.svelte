<script lang="ts">
  import * as Popover from '$lib/components/ui/popover';
  import { Button } from '$lib/components/ui/button';
  import ChevronLeft from '@lucide/svelte/icons/chevron-left';
  import ChevronRight from '@lucide/svelte/icons/chevron-right';
  import ListFilter from '@lucide/svelte/icons/list-filter';
  import type { ToolbarFilter } from './types';

  let {
    filters,
    onPick
  }: {
    filters: ToolbarFilter[];
    /** After a pick, with the filter's key (its chip takes focus from here). */
    onPick: (key: string) => void;
  } = $props();

  let open = $state(false);
  let picked = false;
  let chosenKey = $state<string | null>(null);
  let chosen = $derived(filters.find((f) => f.key === chosenKey) ?? null);

  // Plain function, not a closure over `chosen`: snippet arguments are read
  // lazily, and a pick turns the filter on, which drops it from `filters`.
  function done() {
    if (chosenKey === null) return;
    const key = chosenKey;
    picked = true;
    open = false;
    onPick(key);
  }

  // Every open starts at the list of kinds.
  $effect(() => {
    if (!open) chosenKey = null;
  });
</script>

<!-- Offers the filters that are off; picking a kind swaps in its picker. -->
<Popover.Root bind:open>
  <Popover.Trigger>
    {#snippet child({ props })}
      <Button {...props} variant="outline" class="bg-card text-xs font-medium">
        <ListFilter aria-hidden="true" class="size-3.5 text-muted-foreground" />
        Filter
      </Button>
    {/snippet}
  </Popover.Trigger>
  <Popover.Content
    class="w-64 p-0"
    align="start"
    onCloseAutoFocus={(e) => {
      // The new chip has focus; don't pull it back to Filter.
      if (picked) e.preventDefault();
      picked = false;
    }}
  >
    {#if chosen?.picker}
      <div class="flex items-center gap-1 border-b border-border-subtle p-1">
        <Button
          variant="ghost"
          size="icon-sm"
          aria-label="Back to filters"
          onclick={() => (chosenKey = null)}
        >
          <ChevronLeft aria-hidden="true" />
        </Button>
        <span class="text-sm font-medium">{chosen.label}</span>
      </div>
      {@render chosen.picker(done)}
    {:else}
      <div class="flex flex-col p-1" role="group" aria-label="Filter by">
        {#each filters as f (f.key)}
          <Button
            variant="ghost"
            class="justify-between font-normal"
            onclick={() => (chosenKey = f.key)}
          >
            {f.label}
            <ChevronRight aria-hidden="true" class="text-muted-foreground" />
          </Button>
        {/each}
      </div>
    {/if}
  </Popover.Content>
</Popover.Root>
