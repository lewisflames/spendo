<script lang="ts">
  import { resolve } from '$app/paths';
  import type { Snippet } from 'svelte';
  import Lock from '@lucide/svelte/icons/lock';
  import { Button } from '$lib/components/ui/button';

  // Shown while the open book was saved by a newer Spendo that this one can't
  // write (`DataSummary.minWriterVersion`): the backend opened it read-only
  // and refuses writes.
  let { minWriterVersion = null, extra }: { minWriterVersion?: number | null; extra?: Snippet } =
    $props();
</script>

<div
  role="status"
  class="flex flex-wrap items-center gap-x-3 gap-y-2 rounded-lg border border-warning/40 bg-warning/10 px-3.5 py-2 text-sm"
>
  <Lock aria-hidden="true" class="size-4 shrink-0 text-warning" />
  <p class="min-w-0 flex-1">
    <span class="font-medium">Read-only.</span>
    A newer Spendo saved this book; update to edit it{minWriterVersion !== null
      ? ` (book format ${minWriterVersion})`
      : ''}
  </p>
  <div class="flex items-center gap-1.5">
    <Button variant="outline" size="sm" href={resolve('/about')}>Check for updates</Button>
    {@render extra?.()}
  </div>
</div>
