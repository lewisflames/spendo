<script lang="ts">
  import { toast } from '$lib/components/ui/sonner';
  import { tooltip } from '$lib/attachments/tooltip';
  import type { UndoEntry } from '$lib/tauri';
  import { UNDO_HINT, undoLastChange } from './undo-actions';

  let { entry, toastId }: { entry: UndoEntry; toastId: string } = $props();

  let busy = $state(false);

  async function onclick() {
    if (busy) return;
    busy = true;
    toast.dismiss(toastId);
    await undoLastChange(entry.id);
    busy = false;
  }
</script>

<!-- `data-button` takes sonner's own action button styling. -->
<button type="button" data-button="" disabled={busy} {onclick} {@attach tooltip(UNDO_HINT)}>
  Undo
</button>
