<script lang="ts">
  import * as Popover from '$lib/components/ui/popover';
  import { Button } from '$lib/components/ui/button';
  import { ChevronLeft, ChevronRight, ListFilter } from '@lucide/svelte';
  import type { ToolbarFilter } from './types';

  let { filters }: { filters: ToolbarFilter[] } = $props();

  let open = $state(false);
  let chosenKey = $state<string | null>(null);
  let chosen = $derived(filters.find((f) => f.key === chosenKey) ?? null);

  // Every open starts at the list of kinds.
  $effect(() => {
    if (!open) chosenKey = null;
  });
</script>

<!-- Offers the filters that are off; picking a kind swaps in its picker. -->
<Popover.Root bind:open>
  <Popover.Trigger>
    {#snippet child({ props })}
      <Button {...props} variant="outline">
        <ListFilter aria-hidden="true" class="text-muted-foreground" />
        Filter
      </Button>
    {/snippet}
  </Popover.Trigger>
  <Popover.Content class="w-64 p-0" align="start">
    {#if chosen?.picker}
      <div class="flex items-center gap-1 border-b p-1">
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
      {@render chosen.picker(() => (open = false))}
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
