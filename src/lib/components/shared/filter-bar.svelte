<script lang="ts">
  import type { Snippet } from 'svelte';

  let {
    children,
    extra,
    label
  }: {
    children: Snippet;
    /** Optional trailing controls (e.g. a columns toggle), right-aligned. */
    extra?: Snippet;
    /** Names the bar as a search landmark (e.g. "Filter transactions"). */
    label?: string;
  } = $props();
</script>

<!-- Controls wrap inside the left zone; `extra` keeps the first row's right edge. -->
<div class="flex items-start gap-2" role={label ? 'search' : undefined} aria-label={label}>
  <div class="flex min-w-0 flex-1 flex-wrap items-center gap-2">
    {@render children()}
  </div>
  {#if extra}
    <div class="flex shrink-0 items-center gap-2">{@render extra()}</div>
  {/if}
</div>
