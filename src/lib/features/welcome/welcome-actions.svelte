<script lang="ts">
  import FolderOpen from '@lucide/svelte/icons/folder-open';
  import FolderPlus from '@lucide/svelte/icons/folder-plus';
  import LoaderCircle from '@lucide/svelte/icons/loader-circle';
  import { Button } from '$lib/components/ui/button';
  import Kbd from '$lib/components/shared/kbd.svelte';
  import { modKeyLabel } from '$lib/utils/platform';

  let {
    busy,
    onNew,
    onOpen
  }: {
    busy: 'new' | 'open' | null;
    onNew: () => void;
    onOpen: () => void;
  } = $props();

  const modKey = modKeyLabel();

  let newButton = $state<HTMLElement | null>(null);
  let didFocus = false;

  // Focus New once on mount; never steal focus later.
  $effect(() => {
    if (!didFocus && newButton) {
      didFocus = true;
      newButton.focus();
    }
  });
</script>

<div class="grid grid-cols-1 gap-2.5 @sm:grid-cols-2">
  <Button
    size="lg"
    class="h-10 justify-center rounded-xl text-[13px] shadow-2xs"
    disabled={busy !== null}
    aria-busy={busy === 'new'}
    aria-keyshortcuts="Meta+N Control+N"
    bind:ref={newButton}
    onclick={onNew}
  >
    {#if busy === 'new'}
      <LoaderCircle aria-hidden="true" class="size-4 animate-spin" />
    {:else}
      <FolderPlus aria-hidden="true" class="size-4" />
    {/if}
    {busy === 'new' ? 'Creating…' : 'New book…'}
    <Kbd
      class="border-primary-foreground/25 bg-transparent px-1.5 py-0.5 leading-none font-normal text-primary-foreground"
    >
      {modKey}+N
    </Kbd>
  </Button>

  <Button
    size="lg"
    variant="outline"
    class="h-10 justify-center rounded-xl text-[13px] shadow-2xs"
    disabled={busy !== null}
    aria-busy={busy === 'open'}
    aria-keyshortcuts="Meta+O Control+O"
    onclick={onOpen}
  >
    {#if busy === 'open'}
      <LoaderCircle aria-hidden="true" class="size-4 animate-spin" />
    {:else}
      <FolderOpen aria-hidden="true" class="size-4" />
    {/if}
    {busy === 'open' ? 'Opening…' : 'Open book…'}
    <Kbd class="border-border-subtle bg-muted px-1.5 py-0.5 leading-none font-normal"
      >{modKey}+O</Kbd
    >
  </Button>
</div>
