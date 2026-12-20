<script lang="ts" module>
  import type { Snippet } from 'svelte';

  /** One notice above every page; `render` gets the "+N more" toggle to place
   * among its actions when it is the top one, else nothing. */
  export interface LayoutNotice {
    id: string;
    render: Snippet<[Snippet | undefined]>;
  }
</script>

<script lang="ts">
  import ChevronUp from '@lucide/svelte/icons/chevron-up';
  import { Button } from '$lib/components/ui/button';
  import { tooltip } from '$lib/attachments/tooltip';
  import { plural } from '$lib/utils/format.svelte';

  // The layout's notices (read-only, sync conflict copy, journal ignore) share
  // one area: the most severe, first in `notices`, shows in full, the rest
  // wait behind "+N more" in its row so the page title stays near the top.
  // Each notice keeps its own actions and dismissal; dismissing the top one
  // moves the next up.
  let { notices }: { notices: LayoutNotice[] } = $props();

  const listId = 'layout-notices';
  let expanded = $state(false);
  let more = $derived(notices.length - 1);
  let open = $derived(expanded && more > 0);
  // Down to one notice: a later second one starts collapsed again.
  $effect(() => {
    if (more <= 0) expanded = false;
  });
  let shown = $derived(open ? notices : notices.slice(0, 1));
</script>

{#snippet toggle()}
  {#if open}
    <Button
      variant="ghost"
      size="sm"
      aria-expanded="true"
      aria-controls={listId}
      onclick={() => (expanded = false)}
    >
      <ChevronUp aria-hidden="true" />
      Show less
    </Button>
  {:else}
    <Button
      variant="ghost"
      size="sm"
      aria-expanded="false"
      aria-controls={listId}
      onclick={() => (expanded = true)}
      {@attach tooltip(`Show ${plural(more, 'more notice')}`)}
    >
      +{more} more
    </Button>
  {/if}
{/snippet}

{#if notices.length > 0}
  <div id={listId} class="mb-(--page-gap) flex flex-col gap-2">
    {#each shown as notice, i (notice.id)}
      {@render notice.render(i === 0 && more > 0 ? toggle : undefined)}
    {/each}
  </div>
{/if}
