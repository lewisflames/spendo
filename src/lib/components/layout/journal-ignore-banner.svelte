<script lang="ts">
  import type { Snippet } from 'svelte';
  import { openUrl } from '@tauri-apps/plugin-opener';
  import Copy from '@lucide/svelte/icons/copy';
  import TriangleAlert from '@lucide/svelte/icons/triangle-alert';
  import X from '@lucide/svelte/icons/x';
  import { Button } from '$lib/components/ui/button';
  import { toast } from '$lib/components/ui/sonner';
  import { tooltip } from '$lib/attachments/tooltip';
  import { errMsg } from '$lib/utils/error';
  import type { JournalIgnoreWarning } from '$lib/tauri';

  // Syncthing's `.stignore` doesn't ignore the book's rollback journal: a
  // journal synced without its book can roll another version's pages onto
  // it. The line goes into the file by hand; nothing here edits it.
  let {
    warning,
    ondismiss,
    extra
  }: { warning: JournalIgnoreWarning; ondismiss: () => void; extra?: Snippet } = $props();

  const README_URL = 'https://github.com/lewisflames/spendo#keeping-a-book-in-a-synced-folder';

  async function copyLine() {
    try {
      await navigator.clipboard.writeText(warning.line);
      toast.success('Line copied');
    } catch (e: unknown) {
      toast.error(errMsg(e, 'We couldn’t copy that line'));
    }
  }

  function learnMore() {
    // Native opener; a failure is non-fatal, the fix is on screen.
    void openUrl(README_URL).catch(() => {});
  }
</script>

<div
  role="status"
  class="flex flex-wrap items-center gap-x-3 gap-y-2 rounded-lg border border-warning/40 bg-warning/10 px-3.5 py-2 text-sm"
>
  <TriangleAlert aria-hidden="true" class="size-4 shrink-0 text-warning" />
  <p class="min-w-0 flex-1">
    <span class="font-medium">Syncthing may sync this book’s journal.</span>
    Add
    <code class="rounded bg-muted px-1 py-0.5 font-mono text-xs">{warning.line}</code>
    to <span class="break-all" {@attach tooltip(warning.ignoreFile)}>.stignore</span> so a half-finished
    save never reaches another device
  </p>
  <div class="flex items-center gap-1.5">
    <Button variant="outline" size="sm" onclick={() => void copyLine()}>
      <Copy aria-hidden="true" />
      Copy line
    </Button>
    <Button variant="ghost" size="sm" onclick={learnMore}>Learn more</Button>
    {@render extra?.()}
    <Button variant="ghost" size="icon-sm" aria-label="Dismiss" onclick={ondismiss}>
      <X aria-hidden="true" class="size-4" />
    </Button>
  </div>
</div>
