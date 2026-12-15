<script lang="ts">
  import { resolve } from '$app/paths';
  import { Badge } from '$lib/components/ui/badge';
  import { tooltip } from '$lib/attachments/tooltip';
  import { plural } from '$lib/utils/format.svelte';
  import { cn } from '$lib/utils';
  import type { TagRef } from '$lib/tauri';

  /** A transaction's tags. Linked badges open the transactions list filtered to that tag. */
  let {
    tags,
    linked = true,
    limit = undefined,
    class: className = undefined
  }: {
    tags: TagRef[];
    linked?: boolean;
    /** Show at most this many on one line; the rest fold into a "+N" badge. */
    limit?: number;
    class?: string;
  } = $props();

  let shown = $derived(limit === undefined ? tags : tags.slice(0, limit));
  let hidden = $derived(tags.slice(shown.length));

  // Query strings can't go through `resolve()`.
  const listHref = (guid: string) => `${resolve('/transactions')}?tag=${encodeURIComponent(guid)}`;
</script>

{#if tags.length > 0}
  <span
    class={cn(
      'flex items-center gap-1',
      limit === undefined ? 'flex-wrap' : 'flex-nowrap',
      className
    )}
  >
    {#each shown as tag (tag.guid)}
      {#if linked}
        <!-- eslint-disable-next-line svelte/no-navigation-without-resolve -->
        <Badge variant="secondary" class="max-w-40 font-normal" href={listHref(tag.guid)}>
          <span class="truncate">{tag.name}</span>
        </Badge>
      {:else}
        <Badge variant="secondary" class="max-w-40 font-normal">
          <span class="truncate">{tag.name}</span>
        </Badge>
      {/if}
    {/each}
    {#if hidden.length > 0}
      {@const names = hidden.map((t) => t.name).join(', ')}
      <Badge variant="outline" class="font-normal" {@attach tooltip(names)}>
        <span aria-hidden="true">+{hidden.length}</span>
        <span class="sr-only">and {plural(hidden.length, 'more tag')}: {names}</span>
      </Badge>
    {/if}
  </span>
{/if}
