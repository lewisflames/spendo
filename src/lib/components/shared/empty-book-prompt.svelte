<script lang="ts">
  import EmptyState from '$lib/components/shared/empty-state.svelte';
  import { Button } from '$lib/components/ui/button';
  import { resolve } from '$app/paths';
  import FileUp from '@lucide/svelte/icons/file-up';
  import Settings from '@lucide/svelte/icons/settings';
  import { modKeyLabel } from '$lib/utils/platform';
  import { readOnlyReason } from '$lib/features/book/read-only';

  const modKey = modKeyLabel();
  // Also shown with no book open (BookGate), which isn't read-only.
  let readOnly = $derived(readOnlyReason() !== null);
</script>

<EmptyState
  card
  title="This book is empty"
  description={!readOnly
    ? `Bring in a bank CSV from the book menu at the bottom of the sidebar, or press ${modKey}+K and search for “import”. Imported transactions will show up here.`
    : 'It’s read-only here, so nothing can be imported into it.'}
>
  {#snippet icon()}
    <FileUp aria-hidden="true" class="text-muted-foreground" />
  {/snippet}
  {#snippet action()}
    <Button variant="outline" href={resolve('/settings')}>
      <Settings aria-hidden="true" class="size-4" />
      Settings
    </Button>
  {/snippet}
</EmptyState>
