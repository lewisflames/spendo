<script lang="ts">
  import { MonitorSmartphone } from '@lucide/svelte';
  import { Button } from '$lib/components/ui/button';
  import { takeOverActiveBook } from '$lib/features/book/book-actions';
  import { formatHolderSince } from '$lib/features/book/book-holder-utils';
  import type { BookHolder } from '$lib/tauri';

  // Shown while another device holds the open book (device presence): the
  // backend opened it read-only so the two devices don't overwrite each
  // other through the sync tool. Take over makes it writable here; the other
  // device switches to read-only when it next gets focus.
  let { holder }: { holder: BookHolder } = $props();

  let busy = $state(false);

  async function takeOver() {
    busy = true;
    try {
      await takeOverActiveBook();
    } finally {
      busy = false;
    }
  }
</script>

<div
  role="status"
  class="mb-(--page-gap) flex flex-wrap items-center gap-x-3 gap-y-2 rounded-lg border border-warning/40 bg-warning/10 px-3.5 py-2.5 text-sm"
>
  <MonitorSmartphone aria-hidden="true" class="size-4 shrink-0 text-warning" />
  <p class="min-w-0 flex-1">
    <span class="font-medium">Read-only.</span>
    Open on {holder.deviceName} since {formatHolderSince(holder.since)}
  </p>
  <Button variant="outline" size="sm" disabled={busy} onclick={takeOver}>Take over</Button>
</div>
