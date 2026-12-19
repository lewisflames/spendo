<script lang="ts">
  import * as Table from '$lib/components/ui/table';
  import type { Snippet } from 'svelte';

  let { children }: { children: Snippet } = $props();
</script>

<div
  class="overflow-auto rounded-xl border border-border bg-card shadow-xs dark:shadow-[0_1px_2px_rgba(0,0,0,0.3),inset_0_1px_0_rgba(255,255,255,0.04)] [&_tbody_td]:px-4 [&_tfoot_td]:px-4 [&_thead_th]:px-4 [&_thead_th]:py-2.5"
>
  <Table.Root class="border-collapse">{@render children()}</Table.Root>
</div>
