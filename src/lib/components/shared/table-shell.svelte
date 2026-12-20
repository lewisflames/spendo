<script lang="ts">
  import * as Table from '$lib/components/ui/table';
  import type { Snippet } from 'svelte';

  let { children }: { children: Snippet } = $props();
</script>

<div
  class="overflow-auto rounded-xl border border-border bg-card shadow-2xs [&_tbody_td]:px-4 [&_tbody_tr]:border-border-subtle [&_tfoot_td]:px-4 [&_tfoot_tr]:border-border [&_tfoot_tr]:bg-background [&_tfoot_tr]:hover:bg-background [&_thead_th]:h-9 [&_thead_th]:px-4 [&_thead_th]:py-2 [&_thead_th]:text-xs [&_thead_th]:font-medium [&_thead_tr]:border-border [&_thead_tr]:bg-background [&_thead_tr]:hover:bg-background"
>
  <Table.Root class="border-collapse">{@render children()}</Table.Root>
</div>
